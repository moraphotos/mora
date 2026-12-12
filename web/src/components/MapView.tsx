import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import L from "leaflet";
import { addProtocol, setWorkerUrl, type StyleSpecification } from "maplibre-gl";
import maplibreWorkerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url";
import "maplibre-gl/dist/maplibre-gl.css";
import "@maplibre/maplibre-gl-leaflet";
import { Protocol } from "pmtiles";
import { layers, namedFlavor } from "@protomaps/basemaps";
import { Camera, Check, Download, Expand, FolderPlus, Images, Loader2, MapPin, X } from "lucide-react";
import { ApiError, api, downloadUrl, formatPlace, media } from "../api";
import { MapPoint, idbGet, idbSet, memGet, memSet } from "../cache";
import { Album, Asset } from "../types";
import { useI18n } from "../i18n";
import { useTheme } from "../theme";
import { ErrorBanner, usePresence } from "../ui";

interface MapViewProps {
  onOpenAsset: (asset: Asset, list: Asset[]) => void;
  onOpenIds?: (ids: string[], index: number) => void;
  onToast?: (msg: string) => void;
}

/* ------------------------------------------------------------------ data */

const CACHE_KEY = "map:points:v1";
const PAGE = 48;
const MAX_PINS = 90;
const PIN = 52;

/* ------------------------------------------------------------------ basemap */

// Offline OSM basemap served by Mora from the NAS (`MORA_MAP_DIR` → `/maps`): Protomaps PMTiles + glyphs + sprites.
// MapLibre 6 looks for its worker next to its own module by default; point it at the copy Vite bundles.
setWorkerUrl(maplibreWorkerUrl);
addProtocol("pmtiles", new Protocol().tile);
const MAPS = `${location.origin}/maps`;

function basemapStyle(theme: "light" | "dark", lang: "zh" | "en"): StyleSpecification {
  return {
    version: 8,
    glyphs: `${MAPS}/fonts/{fontstack}/{range}.pbf`,
    sprite: `${MAPS}/sprites/v4/${theme}`,
    sources: {
      protomaps: {
        type: "vector",
        url: `pmtiles://${MAPS}/planet.pmtiles`,
        attribution: '<a href="https://protomaps.com">Protomaps</a> &copy; <a href="https://osm.org/copyright">OpenStreetMap</a>',
      },
    },
    layers: layers("protomaps", namedFlavor(theme), { lang: lang === "zh" ? "zh-Hans" : "en" }),
  };
}

/** Slim points from `/map/points`; older backends only have the full geotagged timeline. */
async function fetchMapPoints(): Promise<MapPoint[]> {
  try {
    return await api<MapPoint[]>("/map/points");
  } catch (e) {
    if (!(e instanceof ApiError) || e.status !== 404) throw e;
  }
  const assets = await api<Asset[]>("/timeline?geotagged=true");
  const out: MapPoint[] = [];
  for (const a of assets) {
    if (a.latitude === null || a.longitude === null) continue;
    const parts = a.rel_path.split("/");
    out.push({
      id: a.id,
      stack_id: a.stack_id,
      place_name: a.place_name,
      place_name_zh: a.place_name_zh,
      lat: a.latitude,
      lng: a.longitude,
      taken_at: a.taken_at,
      trip_folder: parts.length > 1 ? parts[0] : "",
      filename: parts[parts.length - 1],
      camera_model: a.camera_model,
      dominant_color: a.dominant_color,
    });
  }
  return out;
}

/* ------------------------------------------------------------------ clustering */

interface Projected {
  p: MapPoint;
  /** Web Mercator, normalized to [0, 1]. */
  mx: number;
  my: number;
}

interface Cluster {
  key: string;
  lat: number;
  lng: number;
  count: number;
  cover: MapPoint;
  points: MapPoint[];
  /** [minLat, minLng, maxLat, maxLng] — lng already shifted into the current view's world copy. */
  bounds: [number, number, number, number];
}

interface Acc extends Cluster {
  sx: number;
  sy: number;
  sLat: number;
  sLng: number;
}

function project(p: MapPoint): Projected {
  const lat = Math.max(-85.0511, Math.min(85.0511, p.lat));
  const s = Math.sin((lat * Math.PI) / 180);
  return {
    p,
    mx: (p.lng + 180) / 360,
    my: 0.5 - Math.log((1 + s) / (1 - s)) / (4 * Math.PI),
  };
}

const mod360 = (v: number) => ((v % 360) + 360) % 360;

/** Returns the point's lng shifted into the [west, east] window, or null when outside it. Handles the anti-meridian. */
function lngIn(lng: number, west: number, east: number): number | null {
  if (east - west >= 360) return lng;
  const shifted = west + mod360(lng - west);
  return shifted <= east ? shifted : null;
}

function mergeInto(a: Acc, b: Acc) {
  a.sx += b.sx;
  a.sy += b.sy;
  a.sLat += b.sLat;
  a.sLng += b.sLng;
  a.count += b.count;
  for (const p of b.points) a.points.push(p);
  a.bounds = [
    Math.min(a.bounds[0], b.bounds[0]),
    Math.min(a.bounds[1], b.bounds[1]),
    Math.max(a.bounds[2], b.bounds[2]),
    Math.max(a.bounds[3], b.bounds[3]),
  ];
}

interface ClusterResult {
  clusters: Cluster[];
  inView: MapPoint[];
}

/** Pixel-grid clustering over the padded viewport, then one greedy merge pass and a hard pin cap. */
function clusterView(proj: Projected[], map: L.Map): ClusterResult {
  const view = map.getBounds();
  const padded = view.pad(0.25);
  const zoom = Math.round(map.getZoom());
  const worldPx = 256 * 2 ** zoom;
  const cell = zoom >= 16 ? 44 : 68;
  const pS = padded.getSouth(), pN = padded.getNorth(), pW = padded.getWest(), pE = padded.getEast();
  const vS = view.getSouth(), vN = view.getNorth(), vW = view.getWest(), vE = view.getEast();

  const cells = new Map<string, Acc>();
  const inView: MapPoint[] = [];

  for (const q of proj) {
    const { p } = q;
    if (p.lat < pS || p.lat > pN) continue;
    const lng = lngIn(p.lng, pW, pE);
    if (lng === null) continue;
    if (p.lat >= vS && p.lat <= vN && lngIn(p.lng, vW, vE) !== null) inView.push(p);

    const x = (q.mx + (lng - p.lng) / 360) * worldPx;
    const y = q.my * worldPx;
    const key = `${zoom}:${Math.floor(x / cell)}:${Math.floor(y / cell)}`;
    const acc = cells.get(key);
    if (acc) {
      acc.sx += x;
      acc.sy += y;
      acc.sLat += p.lat;
      acc.sLng += lng;
      acc.count++;
      acc.points.push(p);
      const b = acc.bounds;
      if (p.lat < b[0]) b[0] = p.lat;
      if (lng < b[1]) b[1] = lng;
      if (p.lat > b[2]) b[2] = p.lat;
      if (lng > b[3]) b[3] = lng;
    } else {
      // Points arrive newest-first, so the first point in a cell is its cover.
      cells.set(key, {
        key, lat: 0, lng: 0, count: 1, cover: p, points: [p],
        bounds: [p.lat, lng, p.lat, lng],
        sx: x, sy: y, sLat: p.lat, sLng: lng,
      });
    }
  }

  // Merge neighbours that straddle a cell edge (largest first, so big clusters keep their key and cover).
  const sorted = [...cells.values()].sort((a, b) => b.count - a.count);
  const kept: Acc[] = [];
  for (const a of sorted) {
    const ax = a.sx / a.count, ay = a.sy / a.count;
    const near = kept.find((k) => Math.abs(k.sx / k.count - ax) < cell && Math.abs(k.sy / k.count - ay) < cell);
    if (near) mergeInto(near, a);
    else kept.push(a);
  }

  // Hard cap: fold the smallest clusters into their nearest kept pin so counts stay honest.
  if (kept.length > MAX_PINS) {
    kept.sort((a, b) => b.count - a.count);
    const rest = kept.splice(MAX_PINS);
    for (const r of rest) {
      const rx = r.sx / r.count, ry = r.sy / r.count;
      let best = kept[0], bestD = Infinity;
      for (const k of kept) {
        const d = (k.sx / k.count - rx) ** 2 + (k.sy / k.count - ry) ** 2;
        if (d < bestD) (bestD = d), (best = k);
      }
      mergeInto(best, r);
    }
  }

  for (const k of kept) {
    k.lat = k.sLat / k.count;
    k.lng = k.sLng / k.count;
  }
  return { clusters: kept, inView };
}

/* ------------------------------------------------------------------ pin markup */

const SAFE_COLOR = /^#[0-9a-f]{3,8}$/i;

function badgeText(n: number, locale: string) {
  if (n < 1000) return n.toLocaleString(locale);
  const k = n / 1000;
  return `${k >= 100 ? Math.round(k) : k.toFixed(1).replace(/\.0$/, "")}k`;
}

function pinIcon(c: Cluster, locale: string): L.DivIcon {
  const color = c.cover.dominant_color && SAFE_COLOR.test(c.cover.dominant_color) ? c.cover.dominant_color : "#222631";
  const badge =
    c.count > 1
      ? `<span class="pointer-events-none absolute -right-2 -top-2 min-w-[22px] rounded-full bg-accent px-1.5 py-[3px] text-center text-[11px] font-semibold leading-none text-white shadow-md ring-2 ring-white tabular-nums">${badgeText(c.count, locale)}</span>`
      : "";
  return L.divIcon({
    className: "mora-cluster-pin",
    iconSize: [PIN, PIN],
    iconAnchor: [PIN / 2, PIN / 2],
    html: `<div class="relative h-[52px] w-[52px] cursor-pointer transition-transform duration-150 ease-out hover:scale-[1.08]">
      <div class="h-full w-full overflow-hidden rounded-2xl border-[2.5px] border-white shadow-[0_6px_18px_rgba(15,18,35,0.35)]" style="background:${color}">
        <img src="${media.thumb(c.cover.id, 480)}" loading="lazy" decoding="async" draggable="false" alt="" class="block h-full w-full object-cover" />
      </div>${badge}
    </div>`,
  });
}

/* ------------------------------------------------------------------ helpers */

type DrawerState =
  | { kind: "view" }
  | { kind: "cluster"; title: string; points: MapPoint[] }
  | { kind: "trip"; title: string; points: MapPoint[] };

const byNewest = (a: MapPoint, b: MapPoint) =>
  a.taken_at === b.taken_at ? 0 : a.taken_at === null ? 1 : b.taken_at === null ? -1 : a.taken_at < b.taken_at ? 1 : -1;

function fmtDate(iso: string | null, locale: string) {
  if (!iso) return "";
  const d = new Date(iso);
  return isNaN(d.getTime()) ? "" : d.toLocaleDateString(locale, { year: "numeric", month: "short", day: "numeric" });
}

function dateRange(points: MapPoint[], locale: string) {
  let lo: string | null = null, hi: string | null = null;
  for (const p of points) {
    if (!p.taken_at) continue;
    if (!lo || p.taken_at < lo) lo = p.taken_at;
    if (!hi || p.taken_at > hi) hi = p.taken_at;
  }
  const a = fmtDate(lo, locale), b = fmtDate(hi, locale);
  return a === b ? a : `${a} – ${b}`;
}

function boundsOf(points: MapPoint[]): L.LatLngBounds | null {
  if (!points.length) return null;
  let s = 90, w = 180, n = -90, e = -180;
  for (const p of points) {
    if (p.lat < s) s = p.lat;
    if (p.lat > n) n = p.lat;
    if (p.lng < w) w = p.lng;
    if (p.lng > e) e = p.lng;
  }
  return L.latLngBounds([s, w], [n, e]);
}

/* ------------------------------------------------------------------ component */

export function MapView({ onOpenAsset, onOpenIds, onToast }: MapViewProps) {
  const { tr, lang, locale } = useI18n();
  const { resolved } = useTheme();

  const [points, setPoints] = useState<MapPoint[]>(() => memGet<MapPoint[]>(CACHE_KEY) ?? []);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [reloadKey, setReloadKey] = useState(0);
  const [selectedYear, setSelectedYear] = useState<string | null>(null);
  const [inView, setInView] = useState<MapPoint[]>([]);
  const [selected, setSelected] = useState<MapPoint | null>(null);
  const [drawer, setDrawer] = useState<DrawerState | null>(null);
  const [activeTrip, setActiveTrip] = useState<string | null>(null);
  const [localToast, setLocalToast] = useState<string | null>(null);
  const toastTimerRef = useRef<number | null>(null);

  const notify = useCallback(
    (msg: string) => {
      if (onToast) return onToast(msg);
      setLocalToast(msg);
      if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
      toastTimerRef.current = window.setTimeout(() => setLocalToast(null), 3200);
    },
    [onToast]
  );

  useEffect(() => {
    return () => {
      if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    };
  }, []);

  const mapElRef = useRef<HTMLDivElement | null>(null);
  const mapRef = useRef<L.Map | null>(null);
  const baseRef = useRef<L.MaplibreGL | null>(null);
  const layerRef = useRef<L.LayerGroup | null>(null);
  const pinsRef = useRef(new Map<string, { marker: L.Marker; cluster: Cluster }>());
  const projRef = useRef<Projected[]>([]);
  const fittedRef = useRef(false);
  const rafRef = useRef(0);
  const clickRef = useRef<(c: Cluster) => void>(() => {});
  const localeRef = useRef(locale);
  localeRef.current = locale;

  /* ---------- SWR load: memory → IndexedDB → network */
  useEffect(() => {
    let alive = true;
    let fresh = false;
    if (!memGet<MapPoint[]>(CACHE_KEY)) {
      idbGet<MapPoint[]>(CACHE_KEY).then((cached) => {
        if (alive && !fresh && cached?.length) setPoints(cached);
      });
    }
    fetchMapPoints()
      .then((next) => {
        if (!alive) return;
        fresh = true;
        setPoints(next);
        memSet(CACHE_KEY, next);
        idbSet(CACHE_KEY, next);
        setLoadError(null);
      })
      .catch((e: Error) => alive && setLoadError(e.message || "network"))
      .finally(() => alive && setLoading(false));
    return () => {
      alive = false;
    };
  }, [reloadKey]);

  /* ---------- derived data (newest first, so every filtered list stays sorted) */
  const sorted = useMemo(() => [...points].sort(byNewest), [points]);
  const years = useMemo(() => {
    const set = new Set<string>();
    for (const p of sorted) {
      const y = p.taken_at?.slice(0, 4);
      if (y && /^\d{4}$/.test(y)) set.add(y);
    }
    return [...set].sort((a, b) => (a < b ? 1 : -1));
  }, [sorted]);

  const filtered = useMemo(
    () => (selectedYear ? sorted.filter((p) => p.taken_at?.startsWith(selectedYear)) : sorted),
    [sorted, selectedYear]
  );
  const proj = useMemo(() => filtered.map(project), [filtered]);
  const allBounds = useMemo(() => boundsOf(filtered), [filtered]);

  const trips = useMemo(() => {
    const groups = new Map<string, MapPoint[]>();
    for (const p of filtered) {
      if (!p.trip_folder) continue;
      const g = groups.get(p.trip_folder);
      if (g) g.push(p);
      else groups.set(p.trip_folder, [p]);
    }
    return [...groups.entries()]
      .sort((a, b) => b[1].length - a[1].length)
      .slice(0, 20)
      .map(([name, pts]) => ({ name, points: pts }));
  }, [filtered]);

  /* ---------- open photos in the Lightbox */
  const openIds = useCallback(
    (ids: string[], index: number) => {
      if (onOpenIds) return onOpenIds(ids, index);
      // Legacy path: App only reads `.id` from these to build the Lightbox list.
      const stubs = ids.map((id) => ({ id }) as Asset);
      onOpenAsset(stubs[index], stubs);
    },
    [onOpenIds, onOpenAsset]
  );

  /* ---------- clustering + marker diffing */
  const recluster = useCallback(() => {
    cancelAnimationFrame(rafRef.current);
    rafRef.current = requestAnimationFrame(() => {
      const map = mapRef.current;
      const layer = layerRef.current;
      if (!map || !layer) return;
      const { clusters, inView: visible } = clusterView(projRef.current, map);
      const pins = pinsRef.current;
      const seen = new Set<string>();
      for (const c of clusters) {
        seen.add(c.key);
        const entry = pins.get(c.key);
        if (!entry) {
          const marker = L.marker([c.lat, c.lng], { icon: pinIcon(c, localeRef.current), riseOnHover: true, keyboard: false });
          const e = { marker, cluster: c };
          marker.on("click", () => clickRef.current(e.cluster));
          marker.addTo(layer);
          pins.set(c.key, e);
          continue;
        }
        if (entry.cluster.cover.id !== c.cover.id || entry.cluster.count !== c.count) {
          entry.marker.setIcon(pinIcon(c, localeRef.current));
        }
        const ll = entry.marker.getLatLng();
        if (ll.lat !== c.lat || ll.lng !== c.lng) entry.marker.setLatLng([c.lat, c.lng]);
        entry.cluster = c;
      }
      for (const [key, entry] of pins) {
        if (!seen.has(key)) {
          entry.marker.remove();
          pins.delete(key);
        }
      }
      setInView(visible);
    });
  }, []);

  clickRef.current = (c: Cluster) => {
    const map = mapRef.current;
    if (!map) return;
    if (c.count === 1) {
      setSelected(c.cover);
      return;
    }
    const zoom = map.getZoom();
    const [s, w, n, e] = c.bounds;
    const spread = n - s > 0.0004 || e - w > 0.0004;
    const bounds = L.latLngBounds([s, w], [n, e]);
    const maxZoom = Math.min(18, Math.round(zoom) + 3);
    const target = Math.min(maxZoom, map.getBoundsZoom(bounds, false, L.point(144, 144)));
    if (spread && zoom < 17 && target > zoom) {
      map.fitBounds(bounds, { padding: [72, 72], maxZoom, animate: true, duration: 0.55 });
      return;
    }
    setSelected(null);
    setActiveTrip(null);
    setDrawer({ kind: "cluster", title: c.cover.trip_folder || tr("此处照片", "Photos here"), points: [...c.points].sort(byNewest) });
  };

  /* ---------- map lifecycle */
  useEffect(() => {
    const el = mapElRef.current;
    if (!el) return;
    const map = L.map(el, {
      center: [20, 0],
      zoom: 2,
      minZoom: 2,
      maxZoom: 19,
      worldCopyJump: true,
      zoomControl: false,
      scrollWheelZoom: true,
    });
    L.control.zoom({ position: "topleft" }).addTo(map);
    // The basemap has true light & dark styles — skip the global dark-mode tile filter.
    const tilePane = map.getPane("tilePane");
    if (tilePane) tilePane.style.filter = "none";
    layerRef.current = L.layerGroup().addTo(map);
    map.on("moveend", recluster);
    map.on("click", () => setSelected(null));
    mapRef.current = map;
    const pins = pinsRef.current;
    return () => {
      cancelAnimationFrame(rafRef.current);
      map.remove();
      pins.clear();
      fittedRef.current = false;
      mapRef.current = null;
      layerRef.current = null;
      baseRef.current = null;
    };
  }, [recluster]);

  /* ---------- vector basemap, restyled in place on theme / language change */
  useEffect(() => {
    const map = mapRef.current;
    if (!map) return;
    const style = basemapStyle(resolved, lang);
    if (baseRef.current) baseRef.current.getMaplibreMap().setStyle(style);
    else baseRef.current = L.maplibreGL({ style }).addTo(map);
  }, [resolved, lang]);

  /* ---------- new data → recluster (and fit once) */
  useEffect(() => {
    projRef.current = proj;
    const map = mapRef.current;
    if (!map) return;
    if (!fittedRef.current && allBounds) {
      fittedRef.current = true;
      map.fitBounds(allBounds, { padding: [48, 48], maxZoom: 12, animate: false });
    }
    recluster();
  }, [proj, allBounds, recluster]);

  /* ---------- locale change → re-render badges */
  useEffect(() => {
    for (const { marker, cluster } of pinsRef.current.values()) marker.setIcon(pinIcon(cluster, locale));
  }, [locale]);

  /* ---------- actions */
  const fitAll = () => {
    if (!allBounds) return;
    setActiveTrip(null);
    mapRef.current?.fitBounds(allBounds, { padding: [48, 48], maxZoom: 12, animate: true, duration: 0.6 });
  };

  const jumpToTrip = (name: string, pts: MapPoint[]) => {
    const map = mapRef.current;
    const b = boundsOf(pts);
    if (!map || !b) return;
    const drawerW = (mapElRef.current?.clientWidth ?? 0) >= 640 ? 384 : 320;
    setActiveTrip(name);
    setSelected(null);
    setDrawer({ kind: "trip", title: name, points: pts });
    map.fitBounds(b, {
      paddingTopLeft: [56, 56],
      paddingBottomRight: [drawerW + 40, 56],
      maxZoom: 15,
      animate: true,
      duration: 0.7,
    });
  };

  const openViewDrawer = () => {
    setSelected(null);
    setActiveTrip(null);
    setDrawer({ kind: "view" });
  };

  // Drawer and floating card keep their last content while they animate out.
  const drawerPresence = usePresence(!!drawer, 170);
  const lastDrawer = useRef(drawer);
  if (drawer) lastDrawer.current = drawer;
  const shownDrawer = drawer ?? (drawerPresence.mounted ? lastDrawer.current : null);
  const cardPresence = usePresence(!!selected, 130);
  const lastSelected = useRef(selected);
  if (selected) lastSelected.current = selected;
  const card = selected ?? (cardPresence.mounted ? lastSelected.current : null);

  const drawerPoints = shownDrawer ? (shownDrawer.kind === "view" ? inView : shownDrawer.points) : [];
  const drawerTitle = shownDrawer
    ? shownDrawer.kind === "view"
      ? tr("当前视野照片", "Photos in view")
      : shownDrawer.kind === "cluster"
        ? formatPlace(drawerPoints.find(p => formatPlace(p, lang)) ?? {}, lang) || shownDrawer.title
        : shownDrawer.title
    : "";
  const fmt = (n: number) => n.toLocaleString(locale);

  return (
    <div className="space-y-3">
      {/* Header */}
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div className="min-w-0">
          <h1 className="text-xl font-semibold tracking-tight text-ink">{tr("地点", "Places")}</h1>
          <p className="mt-0.5 text-xs text-ink-3 tabular-nums">
            {tr(`${fmt(filtered.length)} 张带定位照片`, `${fmt(filtered.length)} geotagged photos`)}
            <span className="mx-1.5 text-hairline-strong">·</span>
            {tr(`视野内 ${fmt(inView.length)} 张`, `${fmt(inView.length)} in view`)}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {years.length > 1 && (
            <div
              role="group"
              aria-label={tr("按年份筛选", "Filter by year")}
              className="flex max-w-full items-center gap-1 overflow-x-auto rounded-xl border border-hairline bg-surface p-1 [scrollbar-width:none]"
            >
              <button
                type="button"
                onClick={() => {
                  setSelectedYear(null);
                  setActiveTrip(null);
                }}
                className={`shrink-0 rounded-lg px-2.5 py-1 text-xs font-medium transition ${
                  selectedYear === null ? "bg-ink text-canvas" : "text-ink-2 hover:bg-hover hover:text-ink"
                }`}
              >
                {tr("全部", "All")}
              </button>
              {years.map((y) => (
                <button
                  key={y}
                  type="button"
                  onClick={() => {
                    setSelectedYear((cur) => (cur === y ? null : y));
                    setActiveTrip(null);
                  }}
                  className={`shrink-0 rounded-lg px-2.5 py-1 text-xs font-medium tabular-nums transition ${
                    selectedYear === y ? "bg-ink text-canvas" : "text-ink-2 hover:bg-hover hover:text-ink"
                  }`}
                >
                  {y}
                </button>
              ))}
            </div>
          )}
          <button
            onClick={fitAll}
            disabled={!allBounds}
            className="flex items-center gap-1.5 rounded-xl border border-hairline bg-surface px-3 py-1.5 text-xs font-medium text-ink-2 shadow-xs transition hover:border-hairline-strong hover:text-ink disabled:opacity-40"
          >
            <Expand className="h-3.5 w-3.5" />
            {tr("适应全部", "Fit All")}
          </button>
        </div>
      </div>

      {/* Trip quick-jump chips */}
      {trips.length > 0 && (
        <div className="-mx-1 flex gap-1.5 overflow-x-auto px-1 pb-1 [scrollbar-width:none]">
          {trips.map((t) => (
            <button
              key={t.name}
              onClick={() => jumpToTrip(t.name, t.points)}
              className={`flex shrink-0 items-center gap-1.5 rounded-full border px-3 py-1 text-xs transition ${
                activeTrip === t.name
                  ? "border-accent/50 bg-accent-soft text-accent"
                  : "border-hairline bg-surface text-ink-2 hover:border-hairline-strong hover:text-ink"
              }`}
            >
              <span className="max-w-[160px] truncate font-medium">{t.name}</span>
              <span className="text-ink-3 tabular-nums">· {fmt(t.points.length)}</span>
            </button>
          ))}
        </div>
      )}

      {/* Map canvas */}
      <div className="relative h-[calc(100vh-14.5rem)] min-h-[500px] overflow-hidden rounded-2xl border border-hairline bg-surface-2 shadow-xs">
        <div ref={mapElRef} className="h-full w-full" />

        {points.length === 0 && loading && (
          <div className="absolute right-4 top-4 z-[500] flex items-center gap-1.5 rounded-full border border-hairline bg-surface/90 px-3 py-1.5 text-xs text-ink-2 shadow-sm backdrop-blur">
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
            {tr("正在加载地点…", "Loading places…")}
          </div>
        )}

        {loadError && (
          <div className="absolute inset-x-4 top-4 z-[650] mx-auto max-w-lg">
            <ErrorBanner
              className="bg-surface/95 shadow-lg backdrop-blur-md"
              message={points.length ? tr(`地点没能刷新：${loadError}`, `Couldn't refresh places: ${loadError}`) : loadError}
              retrying={loading}
              onRetry={() => {
                setLoading(true);
                setReloadKey((k) => k + 1);
              }}
            />
          </div>
        )}

        {points.length === 0 && !loading && !loadError && (
          <div className="pointer-events-none absolute inset-0 z-[450] flex items-center justify-center">
            <div className="rounded-2xl border border-hairline bg-surface/90 px-4 py-3 text-center text-xs text-ink-2 shadow-sm backdrop-blur">
              <MapPin className="mx-auto mb-1 h-4 w-4 text-ink-3" />
              {tr("还没有带 GPS 定位的照片", "No geotagged photos yet")}
            </div>
          </div>
        )}

        {/* Bottom-left: single-photo card + in-view pill */}
        <div className="pointer-events-none absolute bottom-4 left-4 z-[500] flex max-w-[calc(100%-2rem)] flex-col items-start gap-2">
          {card && (
            <div data-state={cardPresence.state} className="mora-dialog pointer-events-auto flex w-[22rem] max-w-full gap-3 rounded-2xl border border-hairline bg-surface/95 p-3 text-ink shadow-xl backdrop-blur-md">
              <button
                onClick={() => openIds([card.id], 0)}
                className="h-24 w-24 shrink-0 overflow-hidden rounded-xl"
                style={{ backgroundColor: card.dominant_color ?? "var(--bg-surface-2)" }}
              >
                <img
                  src={media.thumb(card.id, 480)}
                  alt={card.filename}
                  decoding="async"
                  className="h-full w-full object-cover transition-transform duration-200 hover:scale-105"
                />
              </button>
              <div className="flex min-w-0 flex-1 flex-col text-xs">
                <div className="flex items-start gap-1">
                  <div className="min-w-0 flex-1 truncate font-semibold">{card.filename}</div>
                  <button
                    onClick={() => setSelected(null)}
                    className="-mr-1 -mt-1 rounded-lg p-1 text-ink-3 transition hover:bg-hover hover:text-ink"
                    aria-label={tr("关闭", "Close")}
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                </div>
                <div className="mt-0.5 truncate text-[11px] text-ink-2">
                  {[formatPlace(card, lang) || card.trip_folder, fmtDate(card.taken_at, locale)].filter(Boolean).join(" · ")}
                </div>
                <div className="mt-0.5 flex items-center gap-1 text-[11px] text-ink-3 tabular-nums">
                  <MapPin className="h-3 w-3 shrink-0 text-danger" />
                  {card.lat.toFixed(5)}, {card.lng.toFixed(5)}
                </div>
                {card.camera_model && (
                  <div className="mt-0.5 flex items-center gap-1 truncate text-[11px] text-ink-3">
                    <Camera className="h-3 w-3 shrink-0" />
                    <span className="truncate">{card.camera_model}</span>
                  </div>
                )}
                <div className="mt-auto flex items-center gap-1.5 pt-2">
                  <button
                    onClick={() => openIds([card.id], 0)}
                    className="rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-white transition hover:opacity-90 active:scale-[0.98]"
                  >
                    {tr("查看大图", "View Photo")}
                  </button>
                  <button
                    onClick={() => downloadUrl(media.original(card.id), card.filename)}
                    title={tr("下载", "Download")}
                    aria-label={tr("下载", "Download")}
                    className="rounded-lg border border-hairline p-1.5 text-ink-2 transition hover:border-hairline-strong hover:text-ink"
                  >
                    <Download className="h-3.5 w-3.5" />
                  </button>
                </div>
              </div>
            </div>
          )}
          {points.length > 0 && (
            <button
              onClick={openViewDrawer}
              className="pointer-events-auto flex items-center gap-1.5 rounded-full border border-hairline bg-surface/95 px-3.5 py-2 text-xs font-medium text-ink shadow-lg backdrop-blur-md transition hover:border-hairline-strong"
            >
              <Images className="h-3.5 w-3.5 text-accent" />
              {tr("当前视野照片", "Photos in view")}
              <span className="rounded-full bg-accent-soft px-1.5 py-px text-[11px] text-accent tabular-nums">{fmt(inView.length)}</span>
            </button>
          )}
        </div>

        {shownDrawer && (
          <PhotoDrawer
            key={shownDrawer.kind === "view" ? "view" : `${shownDrawer.kind}:${shownDrawer.title}:${shownDrawer.points[0]?.id}:${shownDrawer.points.length}`}
            state={drawerPresence.state}
            title={drawerTitle}
            points={drawerPoints}
            onClose={() => {
              setDrawer(null);
              setActiveTrip(null);
            }}
            onOpen={(index) => openIds(drawerPoints.map((p) => p.id), index)}
            onToast={notify}
          />
        )}

        {localToast && (
          <div className="mora-toast fixed bottom-6 left-1/2 z-50 -translate-x-1/2 rounded-full bg-bar px-4 py-2 text-xs font-medium text-bar-fg shadow-xl ring-1 ring-white/10 backdrop-blur-md">
            {localToast}
          </div>
        )}
      </div>
    </div>
  );
}

/* ------------------------------------------------------------------ drawer */

function PhotoDrawer({
  title,
  points,
  state,
  onClose,
  onOpen,
  onToast,
}: {
  state: "open" | "closed";
  title: string;
  points: MapPoint[];
  onClose: () => void;
  onOpen: (index: number) => void;
  onToast: (msg: string) => void;
}) {
  const { tr, locale } = useI18n();
  const [shown, setShown] = useState(PAGE);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const range = useMemo(() => dateRange(points, locale), [points, locale]);
  const visible = points.slice(0, shown);

  async function saveAsAlbum() {
    if (saving || points.length === 0) return;
    setSaving(true);
    try {
      const asset_ids = [...new Set(points.map((p) => p.id))];
      const albumTitle = title.trim() || tr("地点相册", "Places Album");
      await api<Album>("/albums", { body: { title: albumTitle, asset_ids } });
      setSaved(true);
      onToast(tr(`已存为相册“${albumTitle}”`, `Saved as album “${albumTitle}”`));
      window.setTimeout(() => setSaved(false), 2500);
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setSaving(false);
    }
  }

  return (
    <aside data-state={state} className="mora-slide-right absolute inset-y-0 right-0 z-[600] flex w-80 flex-col border-l border-hairline bg-surface/95 shadow-2xl backdrop-blur-md sm:w-96">
      <header className="flex items-start gap-2 border-b border-hairline px-4 py-3">
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm font-semibold text-ink">{title}</div>
          <div className="mt-0.5 truncate text-[11px] text-ink-3 tabular-nums">
            {tr(`${points.length.toLocaleString(locale)} 张`, `${points.length.toLocaleString(locale)} photos`)}
            {range && ` · ${range}`}
          </div>
        </div>
        {points.length > 0 && (
          <button
            type="button"
            disabled={saving}
            onClick={saveAsAlbum}
            className="mora-mutate inline-flex shrink-0 items-center gap-1 rounded-lg border border-hairline bg-surface px-2.5 py-1.5 text-xs font-medium text-ink transition hover:bg-hover active:scale-[0.98] disabled:opacity-50"
          >
            {saving ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin text-accent" />
            ) : saved ? (
              <Check className="h-3.5 w-3.5 text-accent" />
            ) : (
              <FolderPlus className="h-3.5 w-3.5 text-ink-2" />
            )}
            {saved ? tr("已存", "Saved") : tr("存为相册", "Save as album")}
          </button>
        )}
        <button
          onClick={onClose}
          className="rounded-lg p-1.5 text-ink-3 transition hover:bg-hover hover:text-ink"
          aria-label={tr("关闭", "Close")}
        >
          <X className="h-4 w-4" />
        </button>
      </header>
      <div className="flex-1 overflow-y-auto p-2">
        {points.length === 0 ? (
          <div className="px-3 py-10 text-center text-xs text-ink-3">
            {tr("视野内没有照片，拖动或缩放地图试试", "No photos in view — pan or zoom the map")}
          </div>
        ) : (
          <div className="grid grid-cols-3 gap-1">
            {visible.map((p, i) => (
              <button
                key={p.id}
                onClick={() => onOpen(i)}
                title={p.filename}
                className="group aspect-square overflow-hidden rounded-lg"
                style={{ backgroundColor: p.dominant_color ?? "var(--bg-surface-2)" }}
              >
                <img
                  src={media.thumb(p.id, 480)}
                  alt={p.filename}
                  loading="lazy"
                  decoding="async"
                  className="h-full w-full object-cover transition-transform duration-200 group-hover:scale-105"
                />
              </button>
            ))}
          </div>
        )}
        {shown < points.length && (
          <button
            onClick={() => setShown((n) => n + PAGE)}
            className="mx-auto mt-3 mb-2 block rounded-full border border-hairline bg-surface px-4 py-1.5 text-xs font-medium text-ink-2 transition hover:border-hairline-strong hover:text-ink"
          >
            {tr(
              `加载更多（还有 ${(points.length - shown).toLocaleString(locale)} 张）`,
              `Load more (${(points.length - shown).toLocaleString(locale)} left)`
            )}
          </button>
        )}
      </div>
    </aside>
  );
}
