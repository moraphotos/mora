import { useSyncExternalStore } from "react";
import { api } from "./api";
import { ComputeNodeStatus, PluginRecord, Stage, StageSpec, UiControl } from "./types";

/* ------------------------------------------------------------------ stage catalog */

const slider = (key: string, label: string, min: number, max: number, def: number, step: number): UiControl => ({
  key, type: "slider", label, min, max, default: def, step,
});
const select = (key: string, label: string, values: string[], def: string): UiControl => ({
  key, type: "select", label, default: def,
  options: values.map((v) => ({ value: v, label: v.replace(/_/g, " ").replace(/\b\w/g, (c) => c.toUpperCase()) })),
});
const toggle = (key: string, label: string, def: boolean): UiControl => ({ key, type: "toggle", label, default: def });

/** Mirrors the GPU node's builtin stage specs; replaced by the live `/v1/manifest` when reachable. */
export const BUILTIN_STAGES: StageSpec[] = [
  {
    id: "geometry", name: "Crop & Rotate", kind: "builtin",
    controls: [
      { key: "rotate_deg", type: "select", label: "Rotate", default: "0", options: ["0", "90", "180", "270"].map((v) => ({ value: v, label: `${v}°` })) },
      slider("straighten", "Straighten (°)", -45, 45, 0, 0.1),
      toggle("flip_h", "Flip Horizontal", false),
      toggle("flip_v", "Flip Vertical", false),
      slider("crop_x", "Crop X", 0, 0.95, 0, 0.001),
      slider("crop_y", "Crop Y", 0, 0.95, 0, 0.001),
      slider("crop_w", "Crop Width", 0.05, 1, 1, 0.001),
      slider("crop_h", "Crop Height", 0.05, 1, 1, 0.001),
    ],
  },
  {
    id: "raw_develop", name: "RAW Develop", kind: "builtin",
    controls: [
      select("white_balance", "White Balance", ["camera", "daylight", "cloudy", "tungsten", "auto"], "camera"),
      slider("exposure_ev", "Exposure (EV)", -5, 5, 0, 0.05),
      slider("highlights", "Highlights", -100, 100, 0, 1),
      slider("shadows", "Shadows", -100, 100, 0, 1),
      slider("contrast", "Contrast", -100, 100, 0, 1),
      slider("saturation", "Saturation", -100, 100, 0, 1),
    ],
  },
  {
    id: "spektrafilm", name: "SpektraFilm", kind: "builtin",
    controls: [
      { key: "film_stock", type: "select", label: "Film Stock", default: "kodak_portra_400", options: [] },
      { key: "print_paper", type: "select", label: "Print Paper", default: "auto", options: [{ value: "auto", label: "Auto (film's target print)" }, { value: "direct_scan", label: "Direct film scan" }] },
      slider("exposure_ev", "Camera Exposure (EV)", -3, 3, 0, 0.1),
      toggle("auto_exposure", "Auto Exposure", true),
      slider("wb_temp_shift", "Temperature Shift", -100, 100, 0, 1),
      slider("wb_tint_shift", "Tint Shift", -100, 100, 0, 1),
      slider("halation", "Halation", 0, 2, 1, 0.05),
      slider("grain", "Grain", 0, 2, 1, 0.05),
      slider("pro_mist", "Black Pro-Mist", 0, 1.5, 0, 0.125),
      slider("dir_couplers", "DIR Couplers", 0, 2, 1, 0.05),
      slider("print_exposure", "Print Exposure", -2, 2, 0, 0.05),
    ],
  },
  {
    id: "cube_lut", name: "Cube LUT", kind: "builtin",
    controls: [
      { key: "lut_id", type: "select", label: "LUT", default: "", options: [{ value: "", label: "None" }] },
      slider("intensity", "Intensity", 0, 1, 1, 0.01),
    ],
  },
  {
    id: "film_frame", name: "Film Frame", kind: "builtin",
    controls: [
      select("style", "Style", ["35mm_sprocket", "gallery_white", "polaroid_classic", "minimal_exif_bar"], "35mm_sprocket"),
      slider("frame_number", "Frame Number", 1, 38, 1, 1),
      select("theme", "Bar Theme", ["light", "dark"], "light"),
      toggle("square", "Polaroid square crop", true),
    ],
  },
];

export const STAGE_LABEL: Record<string, string> = {
  geometry: "Crop & Rotate",
  raw_develop: "RAW 16-bit",
  spektrafilm: "SpektraFilm",
  cube_lut: "Cube LUT",
  film_frame: "Film Frame",
};

/** Used only until the GPU plugin's live stock list (all spektrafilm profiles) is known. */
export const FALLBACK_STOCKS = [
  "kodak_portra_160", "kodak_portra_400", "kodak_portra_800", "kodak_gold_200", "kodak_ultramax_400",
  "kodak_ektar_100", "kodak_vision3_500t", "kodak_kodachrome_64", "fujifilm_pro_400h", "fujifilm_xtra_400",
  "fujifilm_velvia_100",
].map((id) => ({ value: id, label: prettyStock(id) }));

export function prettyStock(id: string): string {
  return id
    .replace(/^kodak_/, "Kodak ")
    .replace(/^fujifilm_/, "Fuji ")
    .replace(/_/g, " ")
    .replace(/\b(\w)/g, (c) => c.toUpperCase())
    .replace(/(\d+)([a-z])\b/gi, (_, n, l) => `${n}${l.toUpperCase()}`);
}

export interface DarkroomCatalog {
  stages: StageSpec[];
  /** `slide` comes from the live manifest (positive / reversal stock). */
  stocks: { value: string; label: string; slide?: boolean }[];
  luts: { id: string; name: string; size?: number }[];
  live: boolean;
}

function fromPlugin(plugin: PluginRecord | null): DarkroomCatalog {
  const pluginControls = plugin?.ui_schema?.controls ?? [];
  const stockCtl = pluginControls.find((c) => c.key === "film_stock");
  const stocks = stockCtl?.options?.length ? stockCtl.options : FALLBACK_STOCKS;
  const stages = BUILTIN_STAGES.map((s) =>
    s.id === "spektrafilm"
      ? {
          ...s,
          controls: pluginControls.length > 1 ? pluginControls : s.controls.map((c) => (c.key === "film_stock" ? { ...c, options: stocks } : c)),
        }
      : { ...s }
  );
  return { stages, stocks, luts: [], live: false };
}

export const initialCatalog = (plugin: PluginRecord | null = null): DarkroomCatalog => fromPlugin(plugin);

/** Builtin catalog seeded from the registered plugin, upgraded with the GPU node's live manifest (custom filters, LUTs). */
export async function loadCatalog(plugin: PluginRecord | null, node: ComputeNodeStatus | null): Promise<DarkroomCatalog> {
  const base = fromPlugin(plugin);
  const luts = await api<{ luts: { id: string; name: string; size?: number }[] }>("/luts")
    .then((r) => r.luts ?? [])
    .catch(() => []);
  base.luts = luts;
  const lutStage = base.stages.find((s) => s.id === "cube_lut");
  if (lutStage) {
    lutStage.controls = lutStage.controls.map((c) =>
      c.key === "lut_id" ? { ...c, options: [{ value: "", label: "None" }, ...luts.map((l) => ({ value: l.id, label: l.name }))] } : c
    );
  }
  const applyManifest = (m: any): DarkroomCatalog | null => {
    const rawStages: StageSpec[] | undefined = m?.darkroom?.stages;
    if (!rawStages?.length) return null;
    const stages = rawStages.some((s) => s.id === "geometry") ? rawStages : [BUILTIN_STAGES[0], ...rawStages];
    const stocks =
      (m.darkroom.film_stocks as { id: string; name: string; slide?: boolean; type?: string }[] | undefined)?.map((f) => ({
        value: f.id,
        label: f.name,
        slide: !!f.slide || f.type === "positive",
      })) ?? base.stocks;
    return { stages, stocks, luts: m.darkroom.luts ?? luts, live: true };
  };
  try {
    const proxied = await api<any>("/darkroom/manifest");
    const parsed = applyManifest(proxied);
    if (parsed) return parsed;
  } catch {
    // Fallback to direct GPU endpoint if Core proxy is unavailable
  }
  const endpoint = plugin?.endpoint_url ?? node?.endpoint_url;
  if (!endpoint) return base;
  try {
    const ctrl = new AbortController();
    const t = setTimeout(() => ctrl.abort(), 2500);
    const res = await fetch(`${endpoint.replace(/\/$/, "")}/v1/manifest`, { signal: ctrl.signal });
    clearTimeout(t);
    if (!res.ok) return base;
    return applyManifest(await res.json()) ?? base;
  } catch {
    return base;
  }
}

export function defaultParams(spec: StageSpec | undefined): Record<string, unknown> {
  const p: Record<string, unknown> = {};
  for (const c of spec?.controls ?? []) if (c.default !== undefined) p[c.key] = c.default;
  return p;
}

/**
 * Default chain: Geometry (neutral) → RAW develop (neutral) → SpektraFilm → Cube LUT → Film Frame → custom filters.
 * Without a `stock` every look stage starts off, so a freshly opened photo is the untouched original.
 */
export function defaultStages(catalog: DarkroomCatalog, stock: string | null = null): Stage[] {
  const order = ["geometry", "raw_develop", "spektrafilm", "cube_lut", "film_frame"];
  const specs = [
    ...order.map((id) => catalog.stages.find((s) => s.id === id)).filter((s): s is StageSpec => !!s),
    ...catalog.stages.filter((s) => !order.includes(s.id)),
  ];
  return specs.map((s) => ({
    plugin: s.id,
    enabled: s.id === "raw_develop" || (s.id === "spektrafilm" && !!stock),
    params: s.id === "spektrafilm" && stock ? { ...defaultParams(s), film_stock: stock } : defaultParams(s),
  }));
}

/** True when geometry params are an identity no-op (no rotate, straighten, flip, or crop). */
export function isGeometryDefault(params: Record<string, unknown> | undefined): boolean {
  if (!params) return true;
  const rot = ((Math.round(Number(params.rotate_deg ?? 0)) % 360) + 360) % 360;
  const straighten = Number(params.straighten ?? 0);
  const flipH = !!params.flip_h;
  const flipV = !!params.flip_v;
  const cx = Number(params.crop_x ?? 0);
  const cy = Number(params.crop_y ?? 0);
  const cw = Number(params.crop_w ?? 1);
  const ch = Number(params.crop_h ?? 1);
  return rot === 0 && Math.abs(straighten) < 1e-4 && !flipH && !flipV && cx <= 1e-4 && cy <= 1e-4 && cw >= 1 - 1e-4 && ch >= 1 - 1e-4;
}

/** Merge a saved / extracted recipe onto the full default chain; no recipe → the original (no film). */
export function mergeStages(catalog: DarkroomCatalog, saved: unknown): Stage[] {
  const base = defaultStages(catalog, null);
  if (!Array.isArray(saved) || saved.length === 0) return base;
  const savedStages: Stage[] = saved
    .filter((s): s is { plugin: string; enabled?: boolean; params?: Record<string, unknown> } => !!s && typeof s === "object" && "plugin" in s)
    .map((s) => ({ plugin: s.plugin, enabled: s.enabled !== false, params: { ...(s.params ?? {}) } }));
  const seen = new Set(savedStages.map((s) => s.plugin));
  const filled = savedStages.map((s) => {
    const def = base.find((b) => b.plugin === s.plugin);
    return { ...s, params: { ...(def?.params ?? {}), ...s.params } };
  });
  const missing = base.filter((b) => !seen.has(b.plugin)).map((b) => ({ ...b, enabled: false }));
  const geoMissing = missing.filter((b) => b.plugin === "geometry");
  const restMissing = missing.filter((b) => b.plugin !== "geometry");
  return [...geoMissing, ...filled, ...restMissing];
}

/** True only when the chain changes the picture: geometry, a film, a LUT, a frame, a custom filter, or a moved RAW slider. */
export function hasActiveEdits(stages: Stage[], catalog: DarkroomCatalog): boolean {
  return stages.some((s) => {
    if (!s.enabled) return false;
    switch (s.plugin) {
      case "geometry":
        return !isGeometryDefault(s.params);
      case "spektrafilm":
      case "film_frame":
        return true;
      case "cube_lut":
        return !!s.params.lut_id;
      case "raw_develop": {
        const def = defaultParams(catalog.stages.find((x) => x.id === "raw_develop"));
        return Object.keys(def).some((k) => s.params[k] !== undefined && s.params[k] !== def[k]);
      }
      default:
        return true;
    }
  });
}

/** Rough family of a stock for the picker filters. */
export type StockKind = "negative" | "slide" | "cine";
export function stockKind(stock: { value: string; slide?: boolean }): StockKind {
  if (stock.slide || /velvia|provia|ektachrome|kodachrome|astia|e100|slide/i.test(stock.value)) return "slide";
  if (/vision|eterna|cine|\d{2,3}[td](_|$)/i.test(stock.value)) return "cine";
  return "negative";
}

export function filmStockOf(stages: Stage[]): string | null {
  const st = stages.find((s) => s.plugin === "spektrafilm" && s.enabled);
  return st ? String(st.params.film_stock ?? "kodak_portra_400") : null;
}

/** Only enabled stages go over the wire. */
export const activeStages = (stages: Stage[]) => stages.filter((s) => s.enabled);

/* ------------------------------------------------------------------ recipe clipboard (⌘C / ⌘V) */

let clip: { stages: Stage[]; label: string } | null = null;
const listeners = new Set<() => void>();

export const recipeClipboard = {
  get: () => clip,
  set(stages: Stage[], label: string) {
    clip = { stages: activeStages(stages), label };
    listeners.forEach((l) => l());
  },
  subscribe(l: () => void) {
    listeners.add(l);
    return () => listeners.delete(l);
  },
};

export function useRecipeClipboard() {
  return useSyncExternalStore(recipeClipboard.subscribe, recipeClipboard.get);
}

/** `POST /darkroom/extract-xmp` with a dropped Mora-exported JPEG → its pipeline stages. */
export async function extractRecipe(file: File): Promise<Stage[]> {
  const fd = new FormData();
  fd.append("file", file, file.name);
  const r = await api<{ recipe: { stages?: unknown } }>("/darkroom/extract-xmp", { method: "POST", body: fd });
  const stages = Array.isArray(r.recipe?.stages) ? (r.recipe.stages as Stage[]) : [];
  if (!stages.length) throw new Error("recipe has no stages");
  return stages.map((s) => ({ plugin: s.plugin, enabled: s.enabled !== false, params: s.params ?? {} }));
}

/** Copy a stack's darkroom recipe: the active recipe on the cover or any virtual copy. */
export async function recipeOfStack(stackId: string): Promise<{ stages: Stage[]; name: string } | null> {
  const st = await api<{ layers: { id: string; recipe: { stages?: Stage[]; name: string; is_active: boolean } | null; stack_role: string }[]; cover_asset_id: string | null }>(
    `/stacks/${stackId}`
  );
  const ordered = [...st.layers].sort((a, b) => Number(b.id === st.cover_asset_id) - Number(a.id === st.cover_asset_id));
  for (const l of ordered) {
    if (l.recipe?.stages && Array.isArray(l.recipe.stages) && l.recipe.stages.length) {
      return { stages: l.recipe.stages, name: l.recipe.name };
    }
  }
  return null;
}

/* ------------------------------------------------------------------ recipe-as-link (#recipe=…) */

/** Active stages → base64url JSON for `#recipe=`. */
export function encodeRecipe(stages: Stage[]): string {
  const bytes = new TextEncoder().encode(JSON.stringify(activeStages(stages)));
  let bin = "";
  bytes.forEach((b) => (bin += String.fromCharCode(b)));
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function decodeRecipe(b64: string): Stage[] | null {
  try {
    const bin = atob(b64.replace(/-/g, "+").replace(/_/g, "/"));
    const parsed = JSON.parse(new TextDecoder().decode(Uint8Array.from(bin, (c) => c.charCodeAt(0))));
    if (!Array.isArray(parsed)) return null;
    const stages = parsed
      .filter((s) => s && typeof s.plugin === "string")
      .map((s) => ({ plugin: s.plugin as string, enabled: s.enabled !== false, params: (s.params ?? {}) as Record<string, unknown> }));
    return stages.length ? stages : null;
  } catch {
    return null;
  }
}

/** Shareable link that reopens this photo in the darkroom with exactly this recipe. */
export function recipeLink(assetId: string, stages: Stage[]): string {
  return `${window.location.origin}/?photo=${encodeURIComponent(assetId)}#recipe=${encodeRecipe(stages)}`;
}

/** Deep link on app load: `?photo=<id>`, `?stock=<film id>`, `#recipe=<b64url>`. */
export interface DeepLink {
  photo: string | null;
  stock: string | null;
  stages: Stage[] | null;
}

export function readDeepLink(): DeepLink | null {
  const q = new URLSearchParams(window.location.search);
  const hash = window.location.hash.match(/recipe=([A-Za-z0-9_-]+)/);
  const link = { photo: q.get("photo"), stock: q.get("stock"), stages: hash ? decodeRecipe(hash[1]) : null };
  return link.stock || link.stages ? link : null;
}
