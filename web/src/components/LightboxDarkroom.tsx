import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Archive,
  ChevronLeft,
  ChevronRight,
  Columns2,
  Columns3,
  Copy,
  Download,
  Eye,
  EyeOff,
  Film,
  Heart,
  Info,
  Link2,
  Layers,
  LayoutGrid,
  Pin,
  Save,
  ScanSearch,
  Share2,
  SlidersHorizontal,
  Square,
  SunMedium,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { Album, Asset, ComputeNodeStatus, Stage, StackDetail, StackLayer, UiControl, formatCamera } from "../types";
import { api, apiBlob, downloadBlob, isTyping, media, RenderResult } from "../api";
import {
  DarkroomCatalog,
  FALLBACK_STOCKS,
  STAGE_LABEL,
  activeStages,
  defaultParams,
  extractRecipe,
  filmStockOf,
  mergeStages,
  prettyStock,
  recipeClipboard,
  recipeLink,
} from "../darkroom";
import { WebGLLutCanvas, preloadLut } from "./WebGLLutCanvas";
import { AssetInfoPanel } from "./AssetInfoPanel";
import { FaceBoxes } from "./FaceBoxes";

interface Props {
  ids: string[];
  index: number;
  onIndex: (i: number) => void;
  albums: Album[];
  activeUserId: string;
  catalog: DarkroomCatalog;
  onlineGpu: ComputeNodeStatus | null;
  onClose: () => void;
  onChanged: () => void;
  onDelete: (asset: Asset, scope: "stack" | "layer") => void;
  onLutsChanged: () => void;
  onJumpToEntity: (entityId: string) => void;
  onToast: (msg: string) => void;
  readOnly?: boolean;
  /** `?stock=` / `#recipe=` deep link: applied once, when the first photo's stack has loaded. */
  deepLink?: { stock: string | null; stages: Stage[] | null } | null;
}

type CompareView = "single" | "split2" | "split3";

function layerLabel(l: StackLayer): string {
  const ext = (l.rel_path.split(".").pop() ?? "").toUpperCase();
  switch (l.stack_role) {
    case "negative":
      return `RAW ${ext}`;
    case "camera":
      return l.media_type === "video" ? `Video ${ext}` : `Camera ${ext}`;
    case "edit":
      return "Lightroom Edit";
    case "recipe":
      return `${l.recipe?.name ?? "Film"} (Virtual Copy)`;
  }
}

/** Drag a vertical divider inside the compare box; value is 0..100. */
function Divider({ value, onChange, label }: { value: number; onChange: (v: number) => void; label?: string }) {
  return (
    <div
      className="absolute inset-y-0 z-20 w-6 -translate-x-1/2 cursor-ew-resize touch-none"
      style={{ left: `${value}%` }}
      onPointerDown={(e) => {
        e.stopPropagation();
        const box = (e.currentTarget.parentElement as HTMLElement).getBoundingClientRect();
        const el = e.currentTarget;
        el.setPointerCapture(e.pointerId);
        const move = (ev: PointerEvent) => onChange(Math.min(98, Math.max(2, ((ev.clientX - box.left) / box.width) * 100)));
        const up = () => {
          el.removeEventListener("pointermove", move);
          el.removeEventListener("pointerup", up);
        };
        el.addEventListener("pointermove", move);
        el.addEventListener("pointerup", up);
      }}
    >
      <div className="absolute inset-y-0 left-1/2 w-px -translate-x-1/2 bg-white/90 shadow-[0_0_8px_rgba(0,0,0,0.7)]" />
      <div className="absolute left-1/2 top-1/2 flex h-7 w-7 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full border border-white/70 bg-black/60 text-[10px] text-white backdrop-blur">
        ↔
      </div>
      {label && (
        <div className="absolute left-1/2 top-3 -translate-x-1/2 whitespace-nowrap rounded-full bg-black/60 px-2 py-0.5 text-[10px] text-white/90 backdrop-blur">
          {label}
        </div>
      )}
    </div>
  );
}

function Control({
  c,
  value,
  onLive,
  onCommit,
}: {
  c: UiControl;
  value: unknown;
  onLive: (v: unknown) => void;
  onCommit: (v?: unknown) => void;
}) {
  const v = value ?? c.default;
  return (
    <div className="space-y-1">
      <div className="flex items-center justify-between text-[11px]">
        <label className="text-white/70">{c.label}</label>
        {c.type === "slider" && (
          <button
            onDoubleClick={() => {
              onLive(c.default);
              onCommit(c.default);
            }}
            title="Double-click to reset"
            className="font-mono text-[10.5px] text-[#FFA563]"
          >
            {Number(v ?? 0).toFixed((c.step ?? 1) < 1 ? 2 : 0)}
          </button>
        )}
      </div>
      {c.type === "slider" && (
        <input
          type="range"
          min={c.min ?? 0}
          max={c.max ?? 1}
          step={c.step ?? 0.01}
          value={Number(v ?? 0)}
          onChange={(e) => onLive(Number(e.target.value))}
          onPointerUp={() => onCommit()}
          onKeyUp={() => onCommit()}
          className="mora-range w-full"
        />
      )}
      {c.type === "select" && (
        <select
          value={String(v ?? "")}
          onChange={(e) => {
            onLive(e.target.value);
            onCommit(e.target.value);
          }}
          className="w-full rounded-lg border border-white/12 bg-black/30 px-2.5 py-1.5 text-xs text-white"
        >
          {(c.options ?? []).map((o) => (
            <option key={o.value} value={o.value}>
              {o.label}
            </option>
          ))}
        </select>
      )}
      {c.type === "toggle" && (
        <button
          onClick={() => {
            onLive(!v);
            onCommit(!v);
          }}
          className={`relative h-5 w-9 rounded-full transition ${v ? "bg-[#8266FA]" : "bg-white/15"}`}
        >
          <span className={`absolute top-0.5 h-4 w-4 rounded-full bg-white transition-all ${v ? "left-[18px]" : "left-0.5"}`} />
        </button>
      )}
      {(c.type === "text" || c.type === "color") && (
        <input
          type={c.type === "color" ? "color" : "text"}
          value={String(v ?? "")}
          onChange={(e) => onLive(e.target.value)}
          onBlur={() => onCommit()}
          className="w-full rounded-lg border border-white/12 bg-black/30 px-2.5 py-1.5 text-xs"
        />
      )}
    </div>
  );
}

export function LightboxDarkroom({
  ids,
  index,
  onIndex,
  albums,
  activeUserId,
  catalog,
  onlineGpu,
  onClose,
  onChanged,
  onDelete,
  onLutsChanged,
  onJumpToEntity,
  onToast,
  readOnly = false,
  deepLink = null,
}: Props) {
  const id = ids[index];
  const [asset, setAsset] = useState<Asset | null>(null);
  const [stack, setStack] = useState<StackDetail | null>(null);
  const [layerId, setLayerId] = useState<string | null>(null);
  const [sidebar, setSidebar] = useState<"darkroom" | "info">("darkroom");
  const [stages, setStages] = useState<Stage[]>([]);
  const stagesRef = useRef<Stage[]>([]);
  const [selStage, setSelStage] = useState(1);
  const [hoverStock, setHoverStock] = useState<string | null>(null);
  const [view, setView] = useState<CompareView>("single");
  const [p1, setP1] = useState(33);
  const [p2, setP2] = useState(66);
  const [peekOriginal, setPeekOriginal] = useState(false);
  const [render, setRender] = useState<(RenderResult & { key: string }) | null>(null);
  const [rendering, setRendering] = useState(false);
  const [loupe, setLoupe] = useState(false);
  const [patch, setPatch] = useState<{ url: string; x: number; y: number; loading: boolean } | null>(null);
  const [sheet, setSheet] = useState<{ url: string; title: string; blob: Blob } | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  /** Natural aspect ratio of every image decoded so far, by URL. */
  const [sizes, setSizes] = useState<Record<string, number>>({});
  /** Preview URLs that failed to load; the source chain skips them. */
  const [failed, setFailed] = useState<Record<string, true>>({});
  const [loadedUrl, setLoadedUrl] = useState<string | null>(null);
  const [slowLoad, setSlowLoad] = useState(false);
  const [box, setBox] = useState({ w: 0, h: 0 });
  const stageRef = useRef<HTMLDivElement | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const lutInputRef = useRef<HTMLInputElement | null>(null);
  const deepLinkRef = useRef(deepLink);
  const [developed, setDeveloped] = useState(0);
  const [detectionsKey, setDetectionsKey] = useState(0);
  const [videoMode, setVideoMode] = useState<"direct" | "transcode" | "error">("direct");
  const [videoReady, setVideoReady] = useState(false);

  /* ---------------- load asset + stack */
  useEffect(() => {
    let alive = true;
    setRender(null);
    setPatch(null);
    setVideoMode("direct");
    setVideoReady(false);
    api<Asset>(`/assets/${id}`)
      .then(async (a) => {
        if (!alive) return;
        setAsset(a);
        setLayerId(a.id);
        const st = await api<StackDetail>(`/stacks/${a.stack_id}`).catch(() => null);
        if (alive) setStack(st);
      })
      .catch((e) => onToast(`Cannot open photo: ${e.message}`));
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id]);

  const layers = stack?.layers ?? [];
  const layer: Asset | null = layers.find((l) => l.id === layerId) ?? asset;
  const isVideo = layer?.media_type === "video";
  const rawLayer = layers.find((l) => l.stack_role === "negative");
  const editLayer = layers.find((l) => l.stack_role === "edit");
  const canThreeWay = !!rawLayer && !!editLayer;

  /** The physical file the darkroom develops for this view. */
  const develop = useMemo(() => {
    if (!layer) return { id, exact: false, sourceId: id };
    if (layer.stack_role === "negative" || layer.stack_role === "camera") return { id: layer.id, exact: true, sourceId: layer.id };
    return { id: layer.id, exact: false, sourceId: stack?.darkroom_source_asset_id ?? layer.id };
  }, [layer, stack, id]);

  /* ---------------- stages from the layer's recipe (virtual copy) or the stack's active recipe */
  useEffect(() => {
    if (!layer) return;
    const own = layers.find((l) => l.id === layer.id)?.recipe;
    const cover = layers.find((l) => l.id === stack?.cover_asset_id)?.recipe;
    const saved = own?.stages ?? (layer.stack_role !== "recipe" ? cover?.stages : undefined);
    let next = mergeStages(catalog, saved);
    const link = stack ? deepLinkRef.current : null;
    if (link) {
      deepLinkRef.current = null;
      if (link.stages) next = mergeStages(catalog, link.stages);
      else if (link.stock)
        next = next.map((s) => (s.plugin === "spektrafilm" ? { ...s, enabled: true, params: { ...s.params, film_stock: link.stock } } : s));
      setSidebar("darkroom");
    }
    setSelStage(Math.max(0, next.findIndex((s) => s.plugin === "spektrafilm")));
    setRender(null);
    setAll(next, (!!saved?.length || !!link) && !!onlineGpu && !isVideo);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [layer?.id, stack?.stack_id]);

  /* ---------------- preview source: best available URL, falling back on load errors */
  const darkroomOn = sidebar === "darkroom" && !isVideo;
  const placeholderUrl = layer ? media.thumb(layer.id, 480) : null;
  const sourceUrl = useMemo(() => {
    if (!layer) return null;
    const chain = [
      ...(darkroomOn ? [media.thumb(develop.sourceId, 1440)] : []),
      media.thumb(layer.id, 1440),
      media.thumb(layer.id, 480),
      media.original(layer.id),
    ];
    return chain.find((u) => !failed[u]) ?? null;
  }, [layer, darkroomOn, develop.sourceId, failed]);
  const hiResLoaded = !!sourceUrl && loadedUrl === sourceUrl;
  const onSourceSize = (w: number, h: number) =>
    sourceUrl && setSizes((m) => (m[sourceUrl] === w / h ? m : { ...m, [sourceUrl]: w / h }));
  const onSourceLoaded = () => setLoadedUrl(sourceUrl);
  const onSourceError = () => sourceUrl && setFailed((f) => ({ ...f, [sourceUrl]: true }));

  // Hi-res decode → cached placeholder → catalog dimensions → 3:2.
  const ratio =
    (sourceUrl && sizes[sourceUrl]) ||
    (placeholderUrl && sizes[placeholderUrl]) ||
    (layer?.width && layer?.height ? layer.width / layer.height : 1.5);

  useEffect(() => {
    setSlowLoad(false);
    if (hiResLoaded || !sourceUrl) return;
    const t = setTimeout(() => setSlowLoad(true), 300);
    return () => clearTimeout(t);
  }, [sourceUrl, hiResLoaded]);

  /* ---------------- fit the compare box into the stage (the stage only mounts once the asset is in) */
  const stageMounted = !!asset && !!layer;
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const fit = () => {
      if (el.clientWidth <= 0 || el.clientHeight <= 0) return;
      const W = el.clientWidth - 32;
      const H = el.clientHeight - 32;
      const w = Math.max(120, Math.floor(Math.min(W, H * ratio)));
      const h = Math.max(120, Math.floor(w / ratio));
      setBox((b) => (b.w === w && b.h === h ? b : { w, h }));
    };
    fit();
    const ro = new ResizeObserver(fit);
    ro.observe(el);
    return () => ro.disconnect();
  }, [ratio, stageMounted, isVideo]);

  /* ---------------- GPU pipeline (release-to-physics), stale requests aborted */
  const stagesKey = useCallback((s: Stage[]) => `${develop.id}:${JSON.stringify(activeStages(s))}`, [develop.id]);

  async function renderPipeline(s: Stage[] = stages) {
    if (!onlineGpu) return;
    abortRef.current?.abort();
    const ctrl = new AbortController();
    abortRef.current = ctrl;
    setRendering(true);
    try {
      const r = await apiBlob(
        "/darkroom/pipeline",
        { asset_id: develop.id, use_exact_asset: develop.exact, stages: activeStages(s), mode: "preview", max_dim: 1600, format: "webp" },
        ctrl.signal
      );
      setRender((prev) => {
        if (prev) URL.revokeObjectURL(prev.url);
        return { ...r, key: stagesKey(s) };
      });
      setDeveloped(Date.now());
    } catch (e) {
      if ((e as Error).name !== "AbortError") onToast(`Darkroom: ${(e as Error).message}`);
    } finally {
      if (abortRef.current === ctrl) setRendering(false);
    }
  }

  useEffect(() => () => abortRef.current?.abort(), []);

  useEffect(() => {
    if (!developed) return;
    const t = setTimeout(() => setDeveloped(0), 1500);
    return () => clearTimeout(t);
  }, [developed]);

  /** Single source of truth for stages; `develop` fires the GPU render (release-to-physics). */
  function setAll(next: Stage[], develop = false) {
    stagesRef.current = next;
    setStages(next);
    if (develop) renderPipeline(next);
  }

  const withParam = (list: Stage[], i: number, key: string, value: unknown) =>
    list.map((s, k) => (k === i ? { ...s, params: { ...s.params, [key]: value } } : s));

  const updateParam = (i: number, key: string, value: unknown) => setAll(withParam(stagesRef.current, i, key, value));

  const commit = (i?: number, key?: string, value?: unknown) =>
    setAll(i !== undefined && key ? withParam(stagesRef.current, i, key, value) : stagesRef.current, true);

  const mutateStages = (fn: (prev: Stage[]) => Stage[]) => setAll(fn(stagesRef.current), true);

  function chooseStock(stock: string) {
    mutateStages((prev) =>
      prev.map((s) => (s.plugin === "spektrafilm" ? { ...s, enabled: true, params: { ...s.params, film_stock: stock } } : s))
    );
    setHoverStock(null);
  }

  /* ---------------- live WebGL parameters */
  const filmStage = stages.find((s) => s.plugin === "spektrafilm" && s.enabled);
  const rawStage = stages.find((s) => s.plugin === "raw_develop" && s.enabled);
  const liveStock = hoverStock ?? filmStock(filmStage);
  const paper = String(filmStage?.params.print_paper ?? "auto");
  const lutUrl = liveStock
    ? `/api/v1/darkroom/preset-luts/${liveStock}${paper && paper !== "auto" ? `?print_paper=${encodeURIComponent(paper)}` : ""}`
    : null;
  const liveEv = Number(rawStage?.params.exposure_ev ?? 0) + Number(filmStage?.params.exposure_ev ?? 0);
  const liveContrast = Number(rawStage?.params.contrast ?? 0);
  const liveWarmth = Number(filmStage?.params.wb_temp_shift ?? 0);
  const gpuFresh = !!render && render.key === stagesKey(stages) && !hoverStock;

  function filmStock(s: Stage | undefined) {
    return s ? String(s.params.film_stock ?? "kodak_portra_400") : null;
  }

  /* ---------------- actions */
  const currentName = (asset?.rel_path.split("/").pop() ?? "photo").replace(/\.[^.]+$/, "");

  async function patchMeta(p: Record<string, unknown>, msg?: string) {
    if (!layer) return;
    const updated = await api<Asset>(`/assets/${layer.id}`, { method: "PATCH", body: { actor_user_id: activeUserId, ...p } });
    if (layer.id === asset?.id) setAsset(updated);
    setStack((st) => (st ? { ...st, layers: st.layers.map((l) => (l.id === updated.id ? { ...l, ...updated } : l)) } : st));
    if (msg) onToast(msg);
    onChanged();
  }

  async function pinCover() {
    if (!stack || !layer) return;
    const st = await api<StackDetail>(`/stacks/${stack.stack_id}/pin`, { body: { asset_id: layer.id } });
    setStack(st);
    onToast(`Pinned “${layerLabel(st.layers.find((l) => l.id === layer.id)!)}” as stack cover`);
    onChanged();
  }

  async function saveVirtualCopy() {
    if (!stack) return;
    setBusy("vc");
    try {
      const stock = filmStockOf(stages);
      const name = stock ? prettyStock(stock).replace(/^(Kodak|Fuji) /, "") : "Mora Film";
      const created = await api<Asset>(`/stacks/${stack.stack_id}/virtual-copy`, {
        body: {
          source_asset_id: develop.exact ? develop.id : undefined,
          name,
          stages: activeStages(stages),
          grain_seed: Number(filmStage?.params.grain_seed ?? 42) || 42,
        },
      });
      const st = await api<StackDetail>(`/stacks/${stack.stack_id}`);
      setStack(st);
      setLayerId(created.id);
      onToast(`Saved “${name}” as a Virtual Copy`);
      onChanged();
    } catch (e) {
      onToast(`Virtual copy failed: ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  }

  async function exportJpeg() {
    setBusy("export");
    try {
      const r = await apiBlob("/darkroom/pipeline", {
        asset_id: develop.id,
        use_exact_asset: develop.exact,
        stages: activeStages(stages),
        mode: "export",
      });
      URL.revokeObjectURL(r.url);
      downloadBlob(r.blob, `${currentName}_${filmStockOf(stages) ?? "mora"}.jpg`);
      onToast("Exported full-res JPEG with embedded Mora recipe (XMP)");
    } catch (e) {
      onToast(`Export failed: ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  }

  async function bakeCube() {
    setBusy("cube");
    try {
      const r = await apiBlob("/darkroom/bake-lut", { stages: activeStages(stages), format: "cube", size: 33 });
      URL.revokeObjectURL(r.url);
      downloadBlob(r.blob, `${filmStockOf(stages) ?? "mora"}_33.cube`);
      onToast("Baked 33³ .cube LUT");
    } catch (e) {
      onToast(`LUT bake failed: ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  }

  async function uploadCube(file: File) {
    const fd = new FormData();
    fd.append("file", file, file.name);
    try {
      const meta = await api<{ id: string; name: string }>("/luts", { method: "POST", body: fd });
      onToast(`Uploaded LUT “${meta.name}”`);
      onLutsChanged();
      mutateStages((prev) =>
        prev.map((s) => (s.plugin === "cube_lut" ? { ...s, enabled: true, params: { ...s.params, lut_id: meta.id } } : s))
      );
    } catch (e) {
      onToast(`LUT upload failed: ${(e as Error).message}`);
    }
  }

  async function showSheet(kind: "test_strip" | "contact") {
    setBusy(kind);
    try {
      const verified = catalog.stocks !== FALLBACK_STOCKS;
      const r =
        kind === "test_strip"
          ? await apiBlob("/darkroom/pipeline", {
              asset_id: develop.id,
              use_exact_asset: develop.exact,
              stages: activeStages(stages),
              mode: "test_strip",
              max_dim: 1800,
            })
          : await apiBlob("/darkroom/contact-sheet", {
              mode: "stock_compare",
              asset_id: develop.id,
              stages: activeStages(stages),
              stocks: verified ? catalog.stocks.map((s) => s.value) : [],
            });
      setSheet((prev) => {
        if (prev) URL.revokeObjectURL(prev.url);
        return {
          url: r.url,
          blob: r.blob,
          title: kind === "test_strip" ? "Enlarger Test Strip · −1 … +1 EV" : "All-Stock Contact Sheet",
        };
      });
    } catch (e) {
      onToast(`${kind === "test_strip" ? "Test strip" : "Contact sheet"} failed: ${(e as Error).message}`);
    } finally {
      setBusy(null);
    }
  }

  async function loupeAt(e: React.MouseEvent<HTMLDivElement>) {
    if (!loupe || isVideo) return;
    const r = e.currentTarget.getBoundingClientRect();
    const x = (e.clientX - r.left) / r.width;
    const y = (e.clientY - r.top) / r.height;
    setPatch((p) => ({ url: p?.url ?? "", x: e.clientX, y: e.clientY, loading: true }));
    try {
      const res = await apiBlob("/darkroom/pipeline", {
        asset_id: develop.id,
        use_exact_asset: develop.exact,
        stages: activeStages(stages),
        mode: "crop100",
        crop_x: x,
        crop_y: y,
        crop_size: 384,
        format: "webp",
      });
      setPatch((p) => {
        if (p?.url) URL.revokeObjectURL(p.url);
        return { url: res.url, x: e.clientX, y: e.clientY, loading: false };
      });
    } catch (err) {
      setPatch(null);
      onToast(`Loupe: ${(err as Error).message}`);
    }
  }

  async function shareLink() {
    if (!asset) return;
    const link = await api<{ token: string }>("/share-links", {
      body: {
        title: asset.rel_path.split("/").pop(),
        asset_id: asset.id,
        allow_download: true,
        expires_in_days: 14,
        created_by_user_id: activeUserId,
      },
    });
    const url = `${window.location.origin}/share/${link.token}`;
    navigator.clipboard?.writeText(url).catch(() => {});
    onToast(`Share link copied · ${url}`);
  }

  async function onDropFile(e: React.DragEvent) {
    e.preventDefault();
    const f = e.dataTransfer.files?.[0];
    if (!f) return;
    if (/\.cube$/i.test(f.name)) return uploadCube(f);
    try {
      const st = await extractRecipe(f);
      setAll(mergeStages(catalog, st), true);
      setSidebar("darkroom");
      onToast(`Stole the film recipe from ${f.name}`);
    } catch (err) {
      onToast(`No Mora recipe in ${f.name}: ${(err as Error).message}`);
    }
  }

  /* ---------------- keyboard */
  const goPrev = () => index > 0 && onIndex(index - 1);
  const goNext = () => index < ids.length - 1 && onIndex(index + 1);
  const flipLayer = (dir: 1 | -1) => {
    if (layers.length < 2 || !layer) return;
    const i = layers.findIndex((l) => l.id === layer.id);
    const next = layers[(i + dir + layers.length) % layers.length];
    setLayerId(next.id);
  };

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (isTyping(e)) return;
      const mod = e.metaKey || e.ctrlKey;
      const k = e.key;
      if (k === "Escape") {
        if (sheet) setSheet(null);
        else if (patch) setPatch(null);
        else onClose();
      } else if (k === "ArrowLeft") goPrev();
      else if (k === "ArrowRight") goNext();
      else if (k === "ArrowUp") {
        e.preventDefault();
        flipLayer(-1);
      } else if (k === "ArrowDown") {
        e.preventDefault();
        flipLayer(1);
      } else if (mod && k.toLowerCase() === "c") {
        if (window.getSelection()?.toString()) return;
        e.preventDefault();
        const stock = filmStockOf(stages);
        recipeClipboard.set(stages, stock ? prettyStock(stock) : "Mora recipe");
        onToast(`Copied recipe · ${stock ? prettyStock(stock) : "pipeline"} — select photos and press ⌘V`);
      } else if (mod && k.toLowerCase() === "v") {
        const clip = recipeClipboard.get();
        if (!clip) return;
        e.preventDefault();
        setAll(mergeStages(catalog, clip.stages), true);
        onToast(`Pasted recipe · ${clip.label}`);
      } else if (mod) {
        return;
      } else if (k === "Delete" || k === "Backspace") {
        if (asset && !readOnly) onDelete(layer && e.shiftKey ? layer : asset, e.shiftKey ? "layer" : "stack");
      } else if (k === " ") {
        e.preventDefault();
        setPeekOriginal(true);
      } else if (k.toLowerCase() === "d") setSidebar("darkroom");
      else if (k.toLowerCase() === "i") setSidebar("info");
      else if (k.toLowerCase() === "l") setLoupe((v) => !v);
      else if (k.toLowerCase() === "f" && layer && !readOnly) patchMeta({ is_favorite: !layer.is_favorite });
    }
    function onKeyUp(e: KeyboardEvent) {
      if (e.key === " ") setPeekOriginal(false);
    }
    window.addEventListener("keydown", onKey);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("keyup", onKeyUp);
    };
  });

  if (!asset || !layer) {
    return (
      <div className="fixed inset-0 z-50 flex items-center justify-center bg-[#0B0D14] text-xs text-white/50">
        Opening…
      </div>
    );
  }

  const showFilm = darkroomOn && !peekOriginal;
  const exif = [formatCamera(layer), layer.exif?.lens, layer.exif?.focal_length, layer.exif?.aperture, layer.exif?.shutter, layer.exif?.iso ? `ISO ${layer.exif.iso}` : null]
    .filter(Boolean)
    .join(" · ");
  const specs = catalog.stages;
  const selected = stages[selStage];
  const selectedSpec = specs.find((s) => s.id === selected?.plugin);
  const stockOptions = catalog.stocks;
  const effectiveView: CompareView = !darkroomOn ? "single" : view === "split3" && !canThreeWay ? "split2" : view;

  return (
    <div className="fixed inset-0 z-50 flex flex-col bg-[#0B0D14] text-white lg:flex-row">
      <div className="relative flex min-h-0 min-w-0 flex-1 flex-col">
        {/* Top bar */}
        <div className="flex items-center justify-between gap-3 px-4 py-2.5 text-xs">
          <div className="flex min-w-0 items-center gap-3">
            <button onClick={onClose} className="rounded-lg p-1.5 text-white/70 hover:bg-white/10 hover:text-white" title="Close (Esc)">
              <X className="h-4 w-4" />
            </button>
            <div className="min-w-0">
              <div className="truncate font-medium">{layer.rel_path.split("/").pop()}</div>
              <div className="truncate text-[11px] text-white/45">{exif || layer.trip_folder}</div>
            </div>
          </div>

          <div className="flex items-center gap-1">
            {darkroomOn && (
              <div className="mr-2 flex rounded-lg bg-white/8 p-0.5">
                {(
                  [
                    ["single", Square, "Single"],
                    ["split2", Columns2, "Split"],
                    ["split3", Columns3, "3-Way"],
                  ] as const
                ).map(([v, Icon, label]) => (
                  <button
                    key={v}
                    disabled={v === "split3" && !canThreeWay}
                    onClick={() => setView(v)}
                    title={v === "split3" && !canThreeWay ? "3-Way needs RAW + Lightroom edit layers" : label}
                    className={`inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] transition disabled:opacity-30 ${
                      effectiveView === v ? "bg-white/15 text-white" : "text-white/55 hover:text-white"
                    }`}
                  >
                    <Icon className="h-3.5 w-3.5" />
                    <span className="hidden xl:inline">{label}</span>
                  </button>
                ))}
                <button
                  onClick={() => {
                    setLoupe((v) => !v);
                    setPatch(null);
                  }}
                  title="100% grain & halation loupe (L)"
                  className={`inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] transition ${
                    loupe ? "bg-[#FFA563] text-[#171826]" : "text-white/55 hover:text-white"
                  }`}
                >
                  <ScanSearch className="h-3.5 w-3.5" />
                  <span className="hidden xl:inline">100% Loupe</span>
                </button>
              </div>
            )}
            <IconBtn mutate title="Favorite (F)" active={layer.is_favorite} onClick={() => patchMeta({ is_favorite: !layer.is_favorite })}>
              <Heart className="h-4 w-4" fill={layer.is_favorite ? "currentColor" : "none"} />
            </IconBtn>
            <IconBtn mutate title="Share link" onClick={shareLink}>
              <Share2 className="h-4 w-4" />
            </IconBtn>
            <a href={media.original(layer.id)} download className="rounded-lg p-2 text-white/65 transition hover:bg-white/10 hover:text-white" title="Download original">
              <Download className="h-4 w-4" />
            </a>
            <IconBtn
              mutate
              title={layer.is_archived ? "Unarchive" : "Archive"}
              onClick={() => patchMeta({ is_archived: !layer.is_archived }, layer.is_archived ? "Unarchived" : "Archived")}
            >
              <Archive className="h-4 w-4" />
            </IconBtn>
            <IconBtn mutate title="Move stack to Shared Trash (⌫) · ⇧⌫ this layer only" onClick={() => onDelete(asset, "stack")}>
              <Trash2 className="h-4 w-4" />
            </IconBtn>
          </div>
        </div>

        {/* Stage */}
        <div
          ref={stageRef}
          className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden"
          onDragOver={(e) => e.preventDefault()}
          onDrop={onDropFile}
        >
          {index > 0 && (
            <button onClick={goPrev} className="absolute left-3 z-30 rounded-full bg-black/40 p-2.5 text-white/80 backdrop-blur hover:bg-black/70" title="Previous (←)">
              <ChevronLeft className="h-5 w-5" />
            </button>
          )}
          {index < ids.length - 1 && (
            <button onClick={goNext} className="absolute right-3 z-30 rounded-full bg-black/40 p-2.5 text-white/80 backdrop-blur hover:bg-black/70" title="Next (→)">
              <ChevronRight className="h-5 w-5" />
            </button>
          )}

          {isVideo ? (
            <div className="relative flex max-h-full max-w-full items-center justify-center">
              <video
                key={`${layer.id}:${videoMode}`}
                controls
                playsInline
                autoPlay
                preload="auto"
                src={videoMode === "transcode" ? `${media.stream(layer.id)}?transcode=1` : media.stream(layer.id)}
                poster={media.thumb(layer.id, 480)}
                onCanPlay={() => setVideoReady(true)}
                onLoadedData={() => setVideoReady(true)}
                onError={() => {
                  if (videoMode === "direct") {
                    setVideoReady(false);
                    setVideoMode("transcode");
                  } else {
                    setVideoMode("error");
                  }
                }}
                className="max-h-[calc(100vh-140px)] max-w-full rounded-md bg-black"
              />
              {!videoReady && videoMode !== "error" && (
                <div className="pointer-events-none absolute bottom-14 left-1/2 -translate-x-1/2 rounded-full bg-black/75 px-3.5 py-1.5 text-xs text-white/90 backdrop-blur">
                  {videoMode === "transcode" ? "正在转码适配浏览器 (H.264)…" : "正在缓冲视频…"}
                </div>
              )}
              {videoMode === "error" && (
                <div className="absolute inset-0 flex flex-col items-center justify-center gap-3 rounded-md bg-black/80 p-6 text-center text-sm text-white/85">
                  <p>当前浏览器无法直接解码该视频格式</p>
                  <a
                    href={media.original(layer.id)}
                    download
                    className="rounded-lg bg-white/15 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-white/25"
                  >
                    下载原始视频
                  </a>
                </div>
              )}
            </div>
          ) : (
            <div
              className={`relative overflow-hidden rounded-[3px] shadow-[0_20px_80px_rgba(0,0,0,0.6)] ${loupe && darkroomOn ? "cursor-crosshair" : ""}`}
              style={{ width: box.w, height: box.h }}
              onClick={loupeAt}
            >
              {/* Instant placeholder: the 480px thumb is already warm from the timeline. */}
              {placeholderUrl && (
                <img
                  src={placeholderUrl}
                  alt=""
                  draggable={false}
                  onLoad={(e) => {
                    const r = e.currentTarget.naturalWidth / e.currentTarget.naturalHeight;
                    setSizes((m) => (m[placeholderUrl] === r ? m : { ...m, [placeholderUrl]: r }));
                  }}
                  className="absolute inset-0 h-full w-full object-contain transition-opacity duration-300"
                  style={{ opacity: hiResLoaded ? 0 : 1 }}
                />
              )}
              {slowLoad && sourceUrl && (
                <div className="pointer-events-none absolute left-1/2 top-3 z-10 -translate-x-1/2 rounded-full bg-black/60 px-3 py-1 text-[10.5px] text-white/85 backdrop-blur">
                  正在加载高清预览…
                </div>
              )}
              {!sourceUrl && (
                <div className="absolute inset-x-0 bottom-3 z-10 flex justify-center">
                  <a
                    href={media.original(layer.id)}
                    download
                    className="rounded-full bg-black/70 px-3 py-1 text-[10.5px] text-white/85 backdrop-blur hover:bg-black/85"
                  >
                    无法加载高清预览 · 下载原图
                  </a>
                </div>
              )}
              {darkroomOn ? (
                <>
                  {sourceUrl && (
                    <WebGLLutCanvas
                      imageUrl={sourceUrl}
                      lutUrl={showFilm ? lutUrl : null}
                      exposureEv={showFilm ? liveEv : 0}
                      contrast={showFilm ? liveContrast : 0}
                      warmth={showFilm ? liveWarmth : 0}
                      onImageSize={onSourceSize}
                      onLoad={onSourceLoaded}
                      onError={onSourceError}
                      className="absolute inset-0 h-full w-full"
                    />
                  )}
                  {render && showFilm && (
                    <img
                      key={render.url}
                      src={render.url}
                      alt=""
                      draggable={false}
                      className="mora-develop absolute inset-0 h-full w-full object-contain"
                      style={{ opacity: gpuFresh ? 1 : 0, transition: gpuFresh ? undefined : "none" }}
                    />
                  )}
                  {developed > 0 && gpuFresh && showFilm && (
                    <div
                      key={developed}
                      className="mora-developed-label pointer-events-none absolute right-3 top-3 z-10 rounded-full bg-black/50 px-2.5 py-0.5 text-[10px] tracking-wide text-white/85 backdrop-blur"
                    >
                      已显影 · 81-wavelength
                    </div>
                  )}
                  {effectiveView === "split3" && editLayer && (
                    <img
                      src={media.thumb(editLayer.id, 1440)}
                      alt="Lightroom edit"
                      draggable={false}
                      className="absolute inset-0 h-full w-full object-cover"
                      style={{ clipPath: `inset(0 ${100 - p2}% 0 0)` }}
                    />
                  )}
                  {effectiveView !== "single" && sourceUrl && (
                    <img
                      src={sourceUrl}
                      alt="Original"
                      draggable={false}
                      className="absolute inset-0 h-full w-full object-cover"
                      style={{ clipPath: `inset(0 ${100 - p1}% 0 0)` }}
                    />
                  )}
                  {effectiveView !== "single" && (
                    <>
                      <Divider value={p1} onChange={(v) => setP1(effectiveView === "split3" ? Math.min(v, p2 - 4) : v)} />
                      {effectiveView === "split3" && <Divider value={p2} onChange={(v) => setP2(Math.max(v, p1 + 4))} />}
                      <CompareLabel left="0%" text={rawLayer && develop.sourceId === rawLayer.id ? "RAW Negative" : "Original"} />
                      {effectiveView === "split3" && <CompareLabel left={`${p1}%`} text="Lightroom Edit" />}
                      <CompareLabel
                        left={`${effectiveView === "split3" ? p2 : p1}%`}
                        text={`Mora · ${prettyStock(liveStock ?? "film")}`}
                        accent
                      />
                    </>
                  )}
                </>
              ) : (
                <>
                  {sourceUrl && (
                    <img
                      key={sourceUrl}
                      src={sourceUrl}
                      alt=""
                      className="absolute inset-0 h-full w-full object-contain"
                      onLoad={(e) => {
                        onSourceSize(e.currentTarget.naturalWidth, e.currentTarget.naturalHeight);
                        onSourceLoaded();
                      }}
                      onError={onSourceError}
                    />
                  )}
                  <FaceBoxes assetId={layer.id} readOnly={readOnly} onChanged={() => setDetectionsKey((k) => k + 1)} onToast={onToast} />
                </>
              )}
            </div>
          )}

          {/* status pill */}
          {darkroomOn && !isVideo && (
            <div className="pointer-events-none absolute bottom-16 left-4 flex items-center gap-2 rounded-full bg-black/55 px-3 py-1 text-[10.5px] text-white/75 backdrop-blur">
              <span className={`h-1.5 w-1.5 rounded-full ${rendering ? "animate-pulse bg-[#FFA563]" : gpuFresh ? "bg-emerald-400" : "bg-sky-400"}`} />
              {peekOriginal
                ? "Original"
                : rendering
                  ? "GPU developing halation · grain · diffusion…"
                  : gpuFresh
                    ? `${render!.device} · ${render!.ms} ms${render!.cache ? ` · ${render!.cache}` : ""}`
                    : hoverStock
                      ? `WebGL preview · ${prettyStock(hoverStock)}`
                      : "WebGL live LUT · release to develop"}
            </div>
          )}

          {/* Layer strip */}
          {layers.length > 1 && (
            <div className="absolute bottom-4 left-1/2 z-30 flex max-w-[90%] -translate-x-1/2 items-center gap-1 overflow-x-auto rounded-full bg-black/55 p-1 text-[11px] backdrop-blur-md">
              <Layers className="ml-2 mr-1 h-3.5 w-3.5 shrink-0 text-white/45" />
              {layers.map((l) => (
                <button
                  key={l.id}
                  onClick={() => setLayerId(l.id)}
                  className={`inline-flex shrink-0 items-center gap-1 rounded-full px-2.5 py-1 transition ${
                    l.id === layer.id ? "bg-white text-[#171826]" : "text-white/70 hover:bg-white/10 hover:text-white"
                  }`}
                >
                  {l.id === stack?.cover_asset_id && <Pin className="h-2.5 w-2.5" />}
                  {layerLabel(l)}
                </button>
              ))}
              {layer.id !== stack?.cover_asset_id && (
                <button onClick={pinCover} className="ml-1 inline-flex shrink-0 items-center gap-1 rounded-full bg-[#4E60EC] px-2.5 py-1 font-medium">
                  <Pin className="h-3 w-3" /> Pin as Cover
                </button>
              )}
              <span className="mx-2 shrink-0 text-[10px] text-white/35">↑ ↓</span>
            </div>
          )}

          {/* 100% loupe patch */}
          {patch && (
            <div
              className="fixed z-40 overflow-hidden rounded-xl border border-white/25 bg-black shadow-2xl"
              style={{
                left: Math.min(window.innerWidth - 400, Math.max(8, patch.x + 16)),
                top: Math.min(window.innerHeight - 400, Math.max(8, patch.y - 192)),
                width: 384,
                height: 384,
              }}
            >
              {patch.url && <img src={patch.url} alt="100% crop" className="h-full w-full [image-rendering:pixelated]" />}
              <div className="absolute left-2 top-2 rounded-full bg-black/60 px-2 py-0.5 text-[10px]">
                {patch.loading ? "Developing 1:1…" : "100% · physical grain & halation"}
              </div>
              <button onClick={() => setPatch(null)} className="absolute right-2 top-2 rounded-full bg-black/60 p-1">
                <X className="h-3 w-3" />
              </button>
            </div>
          )}
        </div>
      </div>

      {/* Inspector */}
      <aside className="flex max-h-[45vh] w-full flex-col border-t border-white/8 bg-[#12141E] lg:max-h-none lg:w-[360px] lg:border-l lg:border-t-0">
        <div className="flex gap-1 border-b border-white/8 p-2">
          <TabBtn active={sidebar === "darkroom"} disabled={isVideo} onClick={() => setSidebar("darkroom")}>
            <SlidersHorizontal className="h-3.5 w-3.5 text-[#FFA563]" /> Darkroom
          </TabBtn>
          <TabBtn active={sidebar === "info" || isVideo} onClick={() => setSidebar("info")}>
            <Info className="h-3.5 w-3.5 text-[#8266FA]" /> Info
          </TabBtn>
        </div>

        {darkroomOn ? (
          <>
            {/* Pipeline stage chips */}
            <div className="border-b border-white/8 px-3 py-2.5">
              <div className="flex flex-wrap items-center gap-1">
                {stages.map((s, i) => {
                  const spec = specs.find((x) => x.id === s.plugin);
                  return (
                    <div key={s.plugin} className="flex items-center">
                      {i > 0 && <span className="px-0.5 text-[10px] text-white/25">→</span>}
                      <div
                        className={`group flex items-center rounded-lg border text-[10.5px] transition ${
                          i === selStage ? "border-[#FFA563]/70 bg-[#FFA563]/12" : "border-white/10 bg-white/[0.04] hover:border-white/25"
                        } ${s.enabled ? "" : "opacity-45"}`}
                      >
                        <button onClick={() => setSelStage(i)} className="py-1 pl-2 pr-1 font-medium">
                          {STAGE_LABEL[s.plugin] ?? spec?.name ?? s.plugin}
                        </button>
                        <button
                          onClick={() => mutateStages((prev) => prev.map((x, k) => (k === i ? { ...x, enabled: !x.enabled } : x)))}
                          className="px-1 text-white/50 hover:text-white"
                          title={s.enabled ? "Disable stage" : "Enable stage"}
                        >
                          {s.enabled ? <Eye className="h-3 w-3" /> : <EyeOff className="h-3 w-3" />}
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
              {selected && (
                <div className="mt-2 flex items-center justify-between text-[10.5px] text-white/40">
                  <span className="truncate">{selectedSpec?.description ?? selectedSpec?.name ?? selected.plugin}</span>
                  <span className="flex shrink-0 gap-0.5">
                    <MoveBtn disabled={selStage === 0} onClick={() => moveStage(-1)}>
                      ←
                    </MoveBtn>
                    <MoveBtn disabled={selStage === stages.length - 1} onClick={() => moveStage(1)}>
                      →
                    </MoveBtn>
                  </span>
                </div>
              )}
            </div>

            <div className="mora-scroll min-h-0 flex-1 space-y-4 overflow-y-auto px-4 py-3">
              {selected?.plugin === "spektrafilm" && (
                <div>
                  <div className="mb-1.5 flex items-center justify-between text-[10px] font-semibold uppercase tracking-wider text-white/40">
                    <span>Film Stock</span>
                    <span className="normal-case tracking-normal text-white/30">hover to preview</span>
                  </div>
                  <div className="grid grid-cols-2 gap-1" onMouseLeave={() => setHoverStock(null)}>
                    {stockOptions.map((o) => {
                      const activeStock = String(filmStage?.params.film_stock ?? "") === o.value;
                      return (
                        <button
                          key={o.value}
                          onMouseEnter={() => {
                            const url = `/api/v1/darkroom/preset-luts/${o.value}`;
                            preloadLut(url).catch(() => {});
                            setHoverStock(o.value);
                          }}
                          onClick={() => chooseStock(o.value)}
                          className={`truncate rounded-md px-2 py-1.5 text-left text-[11px] transition ${
                            activeStock ? "bg-[#FFA563] font-semibold text-[#171826]" : "bg-white/[0.05] text-white/80 hover:bg-white/12"
                          }`}
                        >
                          {o.label}
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

              {selected?.plugin === "cube_lut" && (
                <>
                  <input
                    ref={lutInputRef}
                    type="file"
                    accept=".cube"
                    className="hidden"
                    onChange={(e) => {
                      const f = e.target.files?.[0];
                      if (f) uploadCube(f);
                      e.target.value = "";
                    }}
                  />
                  <button
                    onClick={() => lutInputRef.current?.click()}
                    className="inline-flex w-full items-center justify-center gap-1.5 rounded-lg border border-dashed border-white/20 py-2 text-[11px] text-white/70 hover:bg-white/5"
                  >
                    <Upload className="h-3.5 w-3.5" /> Upload custom .cube LUT
                  </button>
                </>
              )}

              {(selectedSpec?.controls ?? [])
                .filter((c) => !(selected.plugin === "spektrafilm" && c.key === "film_stock"))
                .map((c) => (
                  <Control
                    key={c.key}
                    c={c}
                    value={selected.params[c.key]}
                    onLive={(v) => updateParam(selStage, c.key, v)}
                    onCommit={(v) => (v === undefined ? commit() : commit(selStage, c.key, v))}
                  />
                ))}
              {selected && !selected.enabled && (
                <button
                  onClick={() =>
                    mutateStages((prev) =>
                      prev.map((x, k) => (k === selStage ? { ...x, enabled: true, params: { ...defaultParams(selectedSpec), ...x.params } } : x))
                    )
                  }
                  className="w-full rounded-lg bg-white/8 py-1.5 text-[11px] text-white/70 hover:bg-white/14"
                >
                  Enable {selectedSpec?.name ?? selected.plugin}
                </button>
              )}

              <div className="grid grid-cols-2 gap-1.5 border-t border-white/8 pt-3">
                <ToolBtn busy={busy === "test_strip"} disabled={!onlineGpu} onClick={() => showSheet("test_strip")}>
                  <SunMedium className="h-3.5 w-3.5" /> Test Strip ±1 EV
                </ToolBtn>
                <ToolBtn mutate busy={busy === "contact"} disabled={!onlineGpu} onClick={() => showSheet("contact")}>
                  <LayoutGrid className="h-3.5 w-3.5" /> All-Stock Sheet
                </ToolBtn>
                <ToolBtn mutate busy={busy === "cube"} disabled={!onlineGpu} onClick={bakeCube}>
                  <Download className="h-3.5 w-3.5" /> Bake .cube
                </ToolBtn>
                <ToolBtn
                  onClick={() => {
                    const stock = filmStockOf(stages);
                    recipeClipboard.set(stages, stock ? prettyStock(stock) : "Mora recipe");
                    onToast("Copied recipe — select photos in the grid and press ⌘V");
                  }}
                >
                  <Copy className="h-3.5 w-3.5" /> Copy Recipe
                </ToolBtn>
                <ToolBtn
                  onClick={() => {
                    const url = recipeLink(layer.id, stages);
                    navigator.clipboard
                      ?.writeText(url)
                      .then(() => onToast("Recipe link copied — opens this photo with exactly this film"))
                      .catch(() => onToast(url));
                  }}
                >
                  <Link2 className="h-3.5 w-3.5" /> Copy Recipe Link
                </ToolBtn>
              </div>
            </div>

            <div className="grid grid-cols-2 gap-2 border-t border-white/8 p-3">
              <button
                disabled={busy === "vc" || !stack}
                onClick={saveVirtualCopy}
                className="mora-mutate inline-flex items-center justify-center gap-1.5 rounded-xl bg-white/8 py-2.5 text-xs font-medium hover:bg-white/14 disabled:opacity-40"
              >
                <Save className="h-3.5 w-3.5" />
                {busy === "vc" ? "Saving…" : "Virtual Copy"}
              </button>
              <button
                disabled={busy === "export" || !onlineGpu}
                onClick={exportJpeg}
                className="inline-flex items-center justify-center gap-1.5 rounded-xl bg-gradient-to-r from-[#FF6B63] via-[#8266FA] to-[#4E60EC] py-2.5 text-xs font-semibold disabled:opacity-40"
              >
                <Film className="h-3.5 w-3.5" />
                {busy === "export" ? "Developing…" : "Export JPEG"}
              </button>
            </div>
          </>
        ) : (
          <AssetInfoPanel
            asset={layer}
            detectionsKey={detectionsKey}
            albums={albums}
            onPatch={patchMeta}
            onJumpToEntity={(eid) => {
              onClose();
              onJumpToEntity(eid);
            }}
            onToast={onToast}
          />
        )}
      </aside>

      {sheet && (
        <div className="fixed inset-0 z-[60] flex flex-col bg-black/90 p-6 backdrop-blur" onClick={() => setSheet(null)}>
          <div className="mb-3 flex items-center justify-between text-xs" onClick={(e) => e.stopPropagation()}>
            <span className="font-semibold">{sheet.title}</span>
            <div className="flex gap-2">
              <button onClick={() => downloadBlob(sheet.blob, `${currentName}_${sheet.title.split(" ")[0].toLowerCase()}.webp`)} className="rounded-lg bg-white/10 px-3 py-1.5 hover:bg-white/20">
                Download
              </button>
              <button onClick={() => setSheet(null)} className="rounded-lg bg-white/10 p-1.5 hover:bg-white/20">
                <X className="h-4 w-4" />
              </button>
            </div>
          </div>
          <div className="flex min-h-0 flex-1 items-center justify-center">
            <img src={sheet.url} alt={sheet.title} className="max-h-full max-w-full object-contain" onClick={(e) => e.stopPropagation()} />
          </div>
        </div>
      )}
    </div>
  );

  function moveStage(dir: -1 | 1) {
    const j = selStage + dir;
    if (j < 0 || j >= stages.length) return;
    mutateStages((prev) => {
      const next = [...prev];
      [next[selStage], next[j]] = [next[j], next[selStage]];
      return next;
    });
    setSelStage(j);
  }
}

function IconBtn({
  children,
  onClick,
  title,
  active,
  mutate,
}: {
  children: React.ReactNode;
  onClick: () => void;
  title: string;
  active?: boolean;
  mutate?: boolean;
}) {
  return (
    <button
      onClick={onClick}
      title={title}
      className={`rounded-lg p-2 transition ${mutate ? "mora-mutate" : ""} ${active ? "text-[#FF6B63]" : "text-white/65 hover:bg-white/10 hover:text-white"}`}
    >
      {children}
    </button>
  );
}

function TabBtn({ children, onClick, active, disabled }: { children: React.ReactNode; onClick: () => void; active: boolean; disabled?: boolean }) {
  return (
    <button
      disabled={disabled}
      onClick={onClick}
      className={`flex flex-1 items-center justify-center gap-1.5 rounded-lg py-1.5 text-xs font-medium transition disabled:opacity-30 ${
        active ? "bg-white/10 text-white" : "text-white/50 hover:text-white"
      }`}
    >
      {children}
    </button>
  );
}

function MoveBtn({ children, onClick, disabled }: { children: React.ReactNode; onClick: () => void; disabled: boolean }) {
  return (
    <button disabled={disabled} onClick={onClick} className="rounded px-1.5 hover:bg-white/10 disabled:opacity-25" title="Reorder stage">
      {children}
    </button>
  );
}

function ToolBtn({
  children,
  onClick,
  busy,
  disabled,
  mutate,
}: {
  children: React.ReactNode;
  onClick: () => void;
  busy?: boolean;
  disabled?: boolean;
  mutate?: boolean;
}) {
  return (
    <button
      disabled={busy || disabled}
      onClick={onClick}
      className={`${mutate ? "mora-mutate " : ""}inline-flex items-center justify-center gap-1.5 rounded-lg bg-white/[0.05] px-2 py-2 text-[11px] text-white/80 transition hover:bg-white/12 disabled:opacity-35 ${busy ? "animate-pulse" : ""}`}
    >
      {children}
    </button>
  );
}

function CompareLabel({ left, text, accent }: { left: string; text: string; accent?: boolean }) {
  return (
    <div
      className={`pointer-events-none absolute bottom-3 z-10 ml-3 whitespace-nowrap rounded-full px-2.5 py-0.5 text-[10px] font-medium backdrop-blur ${
        accent ? "bg-[#8266FA]/80" : "bg-black/60"
      }`}
      style={{ left }}
    >
      {text}
    </div>
  );
}
