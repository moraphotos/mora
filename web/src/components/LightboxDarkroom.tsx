import { ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ClipboardPaste,
  Columns2,
  Columns3,
  Copy,
  Download,
  Ellipsis,
  Eye,
  EyeOff,
  Film,
  FlipHorizontal2,
  FlipVertical2,
  Heart,
  Info,
  LayoutGrid,
  Layers,
  Link2,
  Pin,
  Play,
  Redo2,
  RotateCcw,
  RotateCw,
  Save,
  ScanSearch,
  Share2,
  SlidersHorizontal,
  Square,
  Star,
  SunMedium,
  Trash2,
  Undo2,
  Upload,
  X,
} from "lucide-react";
import { Album, Asset, ComputeNodeStatus, Stage, StackDetail, StackLayer, TimelineItem, UiControl, formatCamera } from "../types";
import type { PlaySlides } from "./SlideshowModal";
import { api, apiBlob, formatPlace, downloadBlob, downloadUrl, isTyping, media, RenderResult } from "../api";
import {
  BUILTIN_STAGES,
  DarkroomCatalog,
  FALLBACK_STOCKS,
  StockKind,
  activeStages,
  defaultParams,
  defaultStages,
  extractRecipe,
  filmStockOf,
  hasActiveEdits,
  isGeometryDefault,
  mergeStages,
  prettyStock,
  recipeClipboard,
  recipeLink,
  stockKind,
  useRecipeClipboard,
} from "../darkroom";
import { useI18n } from "../i18n";
import { assetCache, fetchAssetCached, fetchStackCached, invalidateAsset, prefetchNeighbor, stackCache } from "../cache";
import { WebGLLutCanvas, preloadLut } from "./WebGLLutCanvas";
import { AssetInfoPanel } from "./AssetInfoPanel";
import { FaceBoxes } from "./FaceBoxes";
import { useDismiss, usePresence, useStageGestures } from "../ui";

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
  onPlay: PlaySlides;
  onJumpToPlace: (place: string) => void;
  onJumpToEntity: (entityId: string) => void;
  onJumpToAlbum?: (albumId: string) => void;
  onToast: (msg: string) => void;
  readOnly?: boolean;
  /** `?stock=` / `#recipe=` deep link: applied once, when the first photo's stack has loaded. */
  deepLink?: { stock: string | null; stages: Stage[] | null } | null;
  /** The grid row for an id, so the viewer can paint instantly before `/assets/{id}` returns. */
  getSeed?: (id: string) => TimelineItem | undefined;
  /** Mount state from the parent's `usePresence`, so closing fades out instead of cutting. */
  presence?: "open" | "closed";
}

/** A display-only `Asset` built from a timeline row; replaced by the real record as soon as it arrives. */
function seedAsset(s: TimelineItem): Asset {
  return {
    id: s.id,
    place_name: s.place_name,
    place_name_zh: s.place_name_zh,
    vault_id: s.vault_id ?? "",
    uploaded_by_user_id: "",
    rel_path: s.original_filename,
    mime_type: "",
    media_type: s.media_type,
    width: s.width,
    height: s.height,
    camera_make: null,
    camera_model: s.camera_model,
    exif: {},
    latitude: null,
    longitude: null,
    is_favorite: s.is_favorite,
    is_archived: false,
    rating: 0,
    caption: "",
    ocr_text: "",
    dominant_color: s.dominant_color,
    quality_score: null,
    is_blurry: false,
    vision_indexed_at: null,
    tags: [],
    has_recipe: s.has_recipe,
    taken_at: s.captured_at || null,
    trashed_at: null,
    trashed_by_user_id: null,
    trash_reason: null,
    created_at: s.captured_at,
    stack_id: s.stack_id,
    stack_role: s.stack_role,
    duration_ms: s.duration_ms,
    trip_folder: s.trip_folder,
    stack_count: s.stack_count,
    has_raw: s.has_raw,
    has_edit: s.has_edit,
  };
}

type CompareView = "single" | "split2" | "split3";
type Panel = "darkroom" | "info" | null;
type Tr = (zh: string, en: string) => string;

const BUILTIN_IDS = ["geometry", "raw_develop", "spektrafilm", "cube_lut", "film_frame"];

const CROP_PRESETS: { id: string; zh: string; en: string; ar: number | null }[] = [
  { id: "free", zh: "原比例", en: "Free", ar: null },
  { id: "1:1", zh: "1:1", en: "1:1", ar: 1 },
  { id: "4:3", zh: "4:3", en: "4:3", ar: 4 / 3 },
  { id: "3:2", zh: "3:2", en: "3:2", ar: 3 / 2 },
  { id: "16:9", zh: "16:9", en: "16:9", ar: 16 / 9 },
  { id: "4:5", zh: "4:5", en: "4:5", ar: 4 / 5 },
];

const cloneStages = (list: Stage[]): Stage[] => list.map((s) => ({ ...s, params: { ...s.params } }));
const stagesEqual = (a: Stage[], b: Stage[]): boolean => JSON.stringify(a) === JSON.stringify(b);

/* ------------------------------------------------------------------ copy */

/** Curated iconic stocks shown first, with a tonal bar and a one-line vibe. */
const CURATED: { id: string; zh: string; en: string; tone: [string, string, string] }[] = [
  { id: "kodak_portra_400", zh: "温润肤色", en: "Warm, flattering skin", tone: ["#E9C3A0", "#C99A7A", "#7E8F86"] },
  { id: "kodak_portra_160", zh: "细腻柔和", en: "Fine, soft pastels", tone: ["#EBD2BC", "#C7A991", "#8FA3A0"] },
  { id: "kodak_gold_200", zh: "金色暖阳", en: "Golden-hour nostalgia", tone: ["#F2C46B", "#D98F4E", "#6E7F5C"] },
  { id: "kodak_ektar_100", zh: "浓郁饱和", en: "Punchy, vivid color", tone: ["#E8503A", "#F2B33D", "#3C8DBC"] },
  { id: "fujifilm_pro_400h", zh: "清新粉绿", en: "Airy mint pastels", tone: ["#E7D3C8", "#CFE3D6", "#9CC3C0"] },
  { id: "fujifilm_velvia_100", zh: "风光反转片", en: "Saturated slide film", tone: ["#D9342B", "#2E9E5B", "#1F6FB2"] },
  { id: "kodak_vision3_500t", zh: "电影感夜景", en: "Cinematic tungsten night", tone: ["#E89A5A", "#3C7A8C", "#1E3A5F"] },
];

function toneFor(id: string): string[] {
  const c = CURATED.find((x) => x.id === id);
  if (c) return c.tone;
  let h = 0;
  for (const ch of id) h = (h * 31 + ch.charCodeAt(0)) % 360;
  return [`hsl(${h} 45% 72%)`, `hsl(${(h + 40) % 360} 38% 52%)`, `hsl(${(h + 190) % 360} 26% 38%)`];
}

const shortStock = (label: string) => label.replace(/^(Kodak|Fujifilm|Fuji|Ilford|CineStill|Agfa)\s+/i, "");

const ZH_LABEL: Record<string, string> = {
  white_balance: "白平衡",
  exposure_ev: "曝光",
  highlights: "高光",
  shadows: "阴影",
  contrast: "对比度",
  saturation: "饱和度",
  print_paper: "相纸",
  quality: "渲染质量",
  auto_exposure: "自动曝光",
  wb_temp_shift: "色温",
  wb_tint_shift: "色调偏移",
  halation: "高光光晕",
  grain: "胶片颗粒",
  grain_seed: "颗粒纹理样式",
  pro_mist: "黑柔滤镜",
  dir_couplers: "色彩串扰抑制",
  enlarger_y: "放大机黄滤 (CC)",
  enlarger_m: "放大机品滤 (CC)",
  print_exposure: "相纸曝光",
  preflash: "预曝光",
  developer_exhaustion: "显影液疲劳",
  lut_id: "LUT",
  intensity: "强度",
  style: "边框样式",
  frame_number: "帧号",
  theme: "底栏主题",
  square: "拍立得方形裁切",
};

const EN_LABEL: Record<string, string> = {
  exposure_ev: "Exposure (EV)",
  wb_temp_shift: "Warmth",
  grain: "Film Grain",
  print_exposure: "Print Exposure",
};

const ZH_OPTION: Record<string, string> = {
  camera: "机内",
  daylight: "日光",
  cloudy: "阴天",
  tungsten: "钨丝灯",
  auto: "自动",
  fast: "快速 (LUT)",
  full: "全光谱",
  light: "浅色",
  dark: "深色",
  direct_scan: "直接扫描底片",
};

const FRAME_STYLES: { value: string; zh: string; en: string }[] = [
  { value: "", zh: "无边框", en: "None" },
  { value: "35mm_sprocket", zh: "35mm 齿孔", en: "35mm Sprockets" },
  { value: "gallery_white", zh: "画廊白边", en: "Gallery White" },
  { value: "polaroid_classic", zh: "拍立得", en: "Polaroid" },
  { value: "minimal_exif_bar", zh: "EXIF 底栏", en: "EXIF Bar" },
];

const ctlLabel = (c: UiControl, tr: Tr) => tr(ZH_LABEL[c.key] ?? c.label, EN_LABEL[c.key] ?? c.label);
const optLabel = (o: { value: string; label: string }, tr: Tr) => tr(ZH_OPTION[o.value] ?? o.label, o.label);

function layerLabel(l: StackLayer, tr: Tr): string {
  const ext = (l.rel_path.split(".").pop() ?? "").toUpperCase();
  switch (l.stack_role) {
    case "negative":
      return `RAW ${ext}`;
    case "camera":
      return l.media_type === "video" ? tr(`视频 ${ext}`, `Video ${ext}`) : tr(`机内 ${ext}`, `Camera ${ext}`);
    case "edit":
      return tr("Lightroom 修图", "Lightroom Edit");
    case "recipe":
      return tr(`${l.recipe?.name ?? "胶片"}（虚拟副本）`, `${l.recipe?.name ?? "Film"} (Virtual Copy)`);
  }
}

const fileName = (a: { rel_path: string }) => a.rel_path.split("/").pop() ?? "photo";

/* ------------------------------------------------------------------ compare divider */

/** Drag a vertical divider inside the compare box; value is 0..100. */
function Divider({ value, onChange }: { value: number; onChange: (v: number) => void }) {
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
      <div className="absolute left-1/2 top-1/2 flex h-7 w-7 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full border border-white/70 bg-black/60 text-[11px] text-white backdrop-blur">
        ↔
      </div>
    </div>
  );
}

/* ------------------------------------------------------------------ drawer controls */

function Slider({
  label,
  value,
  min,
  max,
  step,
  def,
  onLive,
  onCommit,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  def: number;
  onLive: (v: number) => void;
  onCommit: (v?: number) => void;
}) {
  const { tr } = useI18n();
  const reset = () => {
    onLive(def);
    onCommit(def);
  };
  const digits = step < 0.1 ? 2 : step < 1 ? 1 : 0;
  const changed = value !== def;
  return (
    <div className="space-y-0.5">
      <div className="flex items-center justify-between text-[11.5px]" onDoubleClick={reset} title={tr("双击恢复默认", "Double-click to reset")}>
        <span className="select-none text-white/75">{label}</span>
        <span className={`select-none font-mono text-[11px] tabular-nums ${changed ? "text-darkroom-warm-soft" : "text-white/35"}`}>
          {min < 0 && value > 0 ? "+" : ""}
          {value.toFixed(digits)}
        </span>
      </div>
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        onChange={(e) => onLive(Number(e.target.value))}
        onPointerUp={() => onCommit()}
        onKeyUp={() => onCommit()}
        className="mora-range w-full"
      />
    </div>
  );
}

function Toggle({ on, onClick }: { on: boolean; onClick: () => void }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      onClick={onClick}
      className={`relative h-5 w-9 shrink-0 rounded-full transition-colors duration-150 ${on ? "bg-darkroom-warm" : "bg-white/15"}`}
    >
      <span className={`absolute left-0.5 top-0.5 h-4 w-4 rounded-full bg-white transition-transform duration-150 ease-out ${on ? "translate-x-4" : "translate-x-0"}`} />
    </button>
  );
}

const SELECT_CLS =
  "w-full rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1.5 text-xs text-white outline-none focus:border-white/25 [&>option]:bg-darkroom-panel";

/** Any stage control (slider / select / toggle / text), labelled in the active language. */
function ControlRow({ c, value, onLive, onCommit }: { c: UiControl; value: unknown; onLive: (v: unknown) => void; onCommit: (v?: unknown) => void }) {
  const { tr } = useI18n();
  const v = value ?? c.default;
  const label = ctlLabel(c, tr);
  if (c.type === "slider")
    return (
      <Slider
        label={label}
        value={Number(v ?? 0)}
        min={c.min ?? 0}
        max={c.max ?? 1}
        step={c.step ?? 0.01}
        def={Number(c.default ?? 0)}
        onLive={onLive}
        onCommit={onCommit}
      />
    );
  if (c.type === "toggle")
    return (
      <div className="flex items-center justify-between text-[11.5px]">
        <span className="text-white/75">{label}</span>
        <Toggle on={!!v} onClick={() => onCommit(!v)} />
      </div>
    );
  if (c.type === "select")
    return (
      <label className="block space-y-1 text-[11.5px]">
        <span className="text-white/75">{label}</span>
        <select value={String(v ?? "")} onChange={(e) => onCommit(e.target.value)} className={SELECT_CLS}>
          {(c.options ?? []).map((o) => (
            <option key={o.value} value={o.value}>
              {optLabel(o, tr)}
            </option>
          ))}
        </select>
      </label>
    );
  return (
    <label className="block space-y-1 text-[11.5px]">
      <span className="text-white/75">{label}</span>
      <input
        type={c.type === "color" ? "color" : "text"}
        value={String(v ?? "")}
        onChange={(e) => onLive(e.target.value)}
        onBlur={() => onCommit()}
        className={SELECT_CLS}
      />
    </label>
  );
}

function Accordion({ title, tag, children }: { title: string; tag?: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="border-t border-white/8">
      <button onClick={() => setOpen((v) => !v)} className="flex w-full items-center gap-2 px-4 py-3 text-left text-xs font-medium text-white/85 transition hover:bg-white/[0.03]">
        <ChevronDown className={`h-3.5 w-3.5 shrink-0 text-white/45 transition-transform duration-200 ${open ? "" : "-rotate-90"}`} />
        <span className="flex-1 truncate">{title}</span>
        {tag && <span className="max-w-[45%] truncate rounded-full bg-white/[0.06] px-2 py-0.5 text-[11px] font-normal text-white/55">{tag}</span>}
      </button>
      <div className={`grid transition-[grid-template-rows,opacity] duration-200 ease-[cubic-bezier(0.22,1,0.36,1)] ${open ? "grid-rows-[1fr] opacity-100" : "grid-rows-[0fr] opacity-0"}`}>
        <div className="overflow-hidden">
          <div className="space-y-3.5 px-4 pb-4 pt-0.5">{children}</div>
        </div>
      </div>
    </div>
  );
}

function SectionTitle({ children, right }: { children: ReactNode; right?: ReactNode }) {
  return (
    <div className="mb-2.5 flex items-center justify-between">
      <span className="text-xs font-medium text-white/60">{children}</span>
      {right}
    </div>
  );
}

/* ------------------------------------------------------------------ lightbox */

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
  onPlay,
  onJumpToPlace,
  onJumpToEntity,
  onJumpToAlbum,
  onToast,
  readOnly = false,
  deepLink = null,
  getSeed,
  presence = "open",
}: Props) {
  const { tr, locale, lang } = useI18n();
  const id = ids[index];
  const [assetState, setAsset] = useState<Asset | null>(null);
  const [stackState, setStack] = useState<StackDetail | null>(null);
  // Paint at once: the fetched record, else the cached one, else the grid row; only a cold deep link waits.
  const asset = useMemo<Asset | null>(() => {
    if (assetState?.id === id) return assetState;
    const cached = assetCache.get(id);
    if (cached) return cached;
    const seed = getSeed?.(id);
    return seed ? seedAsset(seed) : null;
  }, [assetState, id, getSeed]);
  const stack = useMemo<StackDetail | null>(() => {
    if (!asset) return null;
    if (stackState?.stack_id === asset.stack_id) return stackState;
    return stackCache.get(asset.stack_id) ?? null;
  }, [stackState, asset]);
  const [layerId, setLayerId] = useState<string | null>(null);
  /** No drawer by default: a pure full-bleed viewer. Only an explicit `?stock=` link opens the darkroom. */
  const [panel, setPanel] = useState<Panel>(() => (deepLink?.stock ? "darkroom" : null));
  const [menu, setMenu] = useState<"download" | "actions" | "share" | "export" | "more" | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const closeMenu = useCallback(() => setMenu(null), []);
  useDismiss(menuRef, !!menu, closeMenu);
  const [shareUrl, setShareUrl] = useState<string | null>(null);
  const [shareTitle, setShareTitle] = useState("");
  const [shareAllowDownload, setShareAllowDownload] = useState(true);
  const [shareExpiry, setShareExpiry] = useState<string>("30");
  const [exportMaxDim, setExportMaxDim] = useState<number>(0);
  const [exportFormat, setExportFormat] = useState<"jpeg" | "webp" | "png">("jpeg");
  const [exportQuality, setExportQuality] = useState<number>(92);
  const [stages, setStages] = useState<Stage[]>([]);
  const stagesRef = useRef<Stage[]>([]);
  const [undoStack, setUndoStack] = useState<Stage[][]>([]);
  const [redoStack, setRedoStack] = useState<Stage[][]>([]);
  const dragStartStagesRef = useRef<Stage[] | null>(null);
  const [hoverStock, setHoverStock] = useState<string | null>(null);
  /** The user has started working in the darkroom for this layer: preview the develop source in WebGL. */
  const [engaged, setEngaged] = useState(false);
  const [allStocks, setAllStocks] = useState(false);
  const [stockFilter, setStockFilter] = useState<"all" | StockKind>("all");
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
  const clip = useRecipeClipboard();

  /* ---------------- load asset + stack */
  useEffect(() => {
    let alive = true;
    setRender(null);
    setPatch(null);
    setMenu(null);
    setShareUrl(null);
    setVideoMode("direct");
    setVideoReady(false);
    setLayerId(id);
    // Known stack id (cache or grid row): fetch the stack alongside the asset instead of after it.
    const knownStack = (assetCache.get(id) ?? getSeed?.(id))?.stack_id;
    const early = knownStack ? fetchStackCached(knownStack) : null;
    fetchAssetCached(id)
      .then(async (a) => {
        if (!alive) return;
        setAsset(a);
        const st = await (early && a.stack_id === knownStack ? early : fetchStackCached(a.stack_id));
        if (alive) setStack(st);
      })
      .catch((e) => onToast(tr(`无法打开照片：${e.message}`, `Cannot open photo: ${e.message}`)));
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id]);

  // Once the index settles, warm the neighbours so ← / → flip to a ready 1440px preview.
  useEffect(() => {
    const t = setTimeout(() => {
      for (const k of [index + 1, index - 1, index + 2]) {
        const nid = ids[k];
        if (!nid) continue;
        const s = getSeed?.(nid);
        prefetchNeighbor(nid, s?.stack_id, s?.media_type === "video");
      }
    }, 80);
    return () => clearTimeout(t);
  }, [index, ids, getSeed]);

  const layers = stack?.layers ?? [];
  const layer: Asset | null = layers.find((l) => l.id === layerId) ?? asset;
  const isVideo = layer?.media_type === "video";
  const rawLayer = layers.find((l) => l.stack_role === "negative");
  const editLayer = layers.find((l) => l.stack_role === "edit");
  const coverLayer: Asset | null = layers.find((l) => l.id === stack?.cover_asset_id) ?? asset;
  const canThreeWay = !!rawLayer && !!editLayer;
  const darkroomOn = panel === "darkroom" && !isVideo;

  /** The physical file the darkroom develops for this view. */
  const develop = useMemo(() => {
    if (!layer) return { id, exact: false, sourceId: id };
    if (layer.stack_role === "negative" || layer.stack_role === "camera") return { id: layer.id, exact: true, sourceId: layer.id };
    return { id: layer.id, exact: false, sourceId: stack?.darkroom_source_asset_id ?? layer.id };
  }, [layer, stack, id]);

  /* ---------------- stages from the layer's recipe (virtual copy) or the stack's active recipe; never auto-develop */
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
      setPanel("darkroom");
    }
    abortRef.current?.abort();
    setRender(null);
    setEngaged(false);
    setHoverStock(null);
    setUndoStack([]);
    setRedoStack([]);
    dragStartStagesRef.current = null;
    setAll(next);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [layer?.id, stack?.stack_id]);

  const hasEdits = useMemo(() => hasActiveEdits(stages, catalog), [stages, catalog]);
  /** WebGL film preview runs only inside the darkroom, once there is something to show. */
  const useGl = darkroomOn && (hasEdits || !!hoverStock || engaged);

  /* ---------------- preview source: best available URL, falling back on load errors */
  const placeholderUrl = layer ? media.thumb(layer.id, 480) : null;
  const sourceUrl = useMemo(() => {
    if (!layer) return null;
    const chain = [
      // Only the working darkroom previews the develop source (e.g. the RAW negative); the viewer shows `layer` untouched.
      ...(useGl ? [media.thumb(develop.sourceId, 1440)] : []),
      media.thumb(layer.id, 1440),
      media.thumb(layer.id, 480),
      media.original(layer.id),
    ];
    return chain.find((u) => !failed[u]) ?? null;
  }, [layer, useGl, develop.sourceId, failed]);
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
  }, [ratio, stageMounted, isVideo, panel]);

  /* ---------------- GPU pipeline (release-to-physics), only in the darkroom with real edits; stale requests aborted */
  const stagesKey = useCallback((s: Stage[]) => `${develop.id}:${JSON.stringify(activeStages(s))}`, [develop.id]);

  async function renderPipeline(s: Stage[] = stagesRef.current) {
    if (!onlineGpu || !darkroomOn || !hasActiveEdits(s, catalog)) {
      abortRef.current?.abort();
      setRendering(false);
      return;
    }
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
      if ((e as Error).name !== "AbortError") onToast(tr(`暗房：${(e as Error).message}`, `Darkroom: ${(e as Error).message}`));
    } finally {
      if (abortRef.current === ctrl) setRendering(false);
    }
  }

  // Opening the darkroom on a photo that already carries a recipe develops it once; closing it cancels any render.
  useEffect(() => {
    if (!darkroomOn) {
      abortRef.current?.abort();
      setRendering(false);
      setLoupe(false);
      setPatch(null);
      setPeekOriginal(false);
      return;
    }
    const s = stagesRef.current;
    if (hasActiveEdits(s, catalog) && !(render && render.key === stagesKey(s))) renderPipeline(s);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [darkroomOn, develop.id, layer?.id, stack?.stack_id]);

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

  /** Push one snapshot onto the 30-step darkroom undo history (clears redo). */
  function pushUndo(prev: Stage[]) {
    const snap = cloneStages(prev);
    setUndoStack((s) => [...s.slice(-29), snap]);
    setRedoStack([]);
  }

  function undoDarkroom() {
    if (!undoStack.length) return;
    const prev = undoStack[undoStack.length - 1];
    const cur = cloneStages(stagesRef.current);
    setUndoStack((s) => s.slice(0, -1));
    setRedoStack((s) => [...s.slice(-29), cur]);
    dragStartStagesRef.current = null;
    setEngaged(hasActiveEdits(prev, catalog));
    setAll(prev, true);
  }

  function redoDarkroom() {
    if (!redoStack.length) return;
    const next = redoStack[redoStack.length - 1];
    const cur = cloneStages(stagesRef.current);
    setRedoStack((s) => s.slice(0, -1));
    setUndoStack((s) => [...s.slice(-29), cur]);
    dragStartStagesRef.current = null;
    setEngaged(hasActiveEdits(next, catalog));
    setAll(next, true);
  }

  /** Patch one stage by plugin id. Editing a RAW slider switches the RAW stage on. */
  function editStage(
    plugin: string,
    change: { enabled?: boolean; params?: Record<string, unknown> },
    develop: boolean,
    recordSnapshot = develop
  ) {
    const prev = dragStartStagesRef.current ?? stagesRef.current;
    setEngaged(true);
    const next = stagesRef.current.map((s) =>
      s.plugin === plugin
        ? {
            ...s,
            enabled: change.enabled ?? (plugin === "raw_develop" && change.params ? true : s.enabled),
            params: { ...s.params, ...(change.params ?? {}) },
          }
        : s
    );
    if (recordSnapshot) {
      dragStartStagesRef.current = null;
      if (!stagesEqual(prev, next)) pushUndo(prev);
    }
    setAll(next, develop);
  }

  const live = (plugin: string, key: string) => (v: unknown) => {
    if (!dragStartStagesRef.current) dragStartStagesRef.current = cloneStages(stagesRef.current);
    editStage(plugin, { params: { [key]: v } }, false, false);
  };
  const commit = (plugin: string, key: string) => (v?: unknown) => {
    if (v === undefined) {
      const start = dragStartStagesRef.current;
      dragStartStagesRef.current = null;
      if (start && !stagesEqual(start, stagesRef.current)) pushUndo(start);
      renderPipeline(stagesRef.current);
    } else {
      editStage(plugin, { params: { [key]: v } }, true, true);
    }
  };

  /** Patch lossless geometry params; auto-toggles enabled when non-default. */
  function updateGeometry(patchParams: Record<string, unknown>, develop: boolean) {
    if (!develop && !dragStartStagesRef.current) dragStartStagesRef.current = cloneStages(stagesRef.current);
    const curGeo = stagesRef.current.find((s) => s.plugin === "geometry");
    const nextParams = { ...(curGeo?.params ?? defaultParams(BUILTIN_STAGES[0])), ...patchParams };
    const enabled = !isGeometryDefault(nextParams);
    editStage("geometry", { enabled, params: nextParams }, develop, develop);
  }

  function commitGeometry() {
    const start = dragStartStagesRef.current;
    dragStartStagesRef.current = null;
    if (start && !stagesEqual(start, stagesRef.current)) pushUndo(start);
    renderPipeline(stagesRef.current);
  }

  function chooseStock(stock: string | null) {
    if (stock) editStage("spektrafilm", { enabled: true, params: { film_stock: stock } }, true);
    else {
      editStage("spektrafilm", { enabled: false }, true);
      setEngaged(false);
    }
    setHoverStock(null);
  }

  function resetAll() {
    const prev = stagesRef.current;
    const next = defaultStages(catalog, null);
    if (!stagesEqual(prev, next)) pushUndo(prev);
    dragStartStagesRef.current = null;
    abortRef.current?.abort();
    setRendering(false);
    setAll(next);
    setEngaged(false);
    setHoverStock(null);
    setView("single");
    setLoupe(false);
    setPatch(null);
    onToast(tr("已恢复原图", "Back to the original"));
  }

  /* ---------------- live WebGL & geometry parameters */
  const geoStage = stages.find((s) => s.plugin === "geometry");
  const geoRotate = ((Math.round(Number(geoStage?.params.rotate_deg ?? 0)) % 360) + 360) % 360;
  const geoStraighten = Number(geoStage?.params.straighten ?? 0);
  const geoFlipH = !!geoStage?.params.flip_h;
  const geoFlipV = !!geoStage?.params.flip_v;
  const geoCropX = Number(geoStage?.params.crop_x ?? 0);
  const geoCropY = Number(geoStage?.params.crop_y ?? 0);
  const geoCropW = Number(geoStage?.params.crop_w ?? 1);
  const geoCropH = Number(geoStage?.params.crop_h ?? 1);
  const geoCropped = geoCropW < 0.999 || geoCropH < 0.999 || geoCropX > 0.001 || geoCropY > 0.001;
  const geoActive = !!geoStage?.enabled && !isGeometryDefault(geoStage.params);
  const effRatio = geoRotate === 90 || geoRotate === 270 ? 1 / ratio : ratio;
  const filmStage = stages.find((s) => s.plugin === "spektrafilm" && s.enabled);
  const rawStage = stages.find((s) => s.plugin === "raw_develop");
  const rawOn = !!rawStage?.enabled;
  const lutStage = stages.find((s) => s.plugin === "cube_lut");
  const frameStage = stages.find((s) => s.plugin === "film_frame");
  const liveStock = hoverStock ?? (filmStage ? String(filmStage.params.film_stock ?? "kodak_portra_400") : null);
  const paper = String(filmStage?.params.print_paper ?? "auto");
  const lutUrlFor = (stock: string) =>
    `/api/v1/darkroom/preset-luts/${stock}${paper && paper !== "auto" ? `?print_paper=${encodeURIComponent(paper)}` : ""}`;
  const lutUrl = liveStock ? lutUrlFor(liveStock) : null;
  const liveEv = (rawOn ? Number(rawStage?.params.exposure_ev ?? 0) : 0) + Number(filmStage?.params.exposure_ev ?? 0);
  const liveContrast = rawOn ? Number(rawStage?.params.contrast ?? 0) : 0;
  const liveWarmth = Number(filmStage?.params.wb_temp_shift ?? 0);
  const gpuFresh = !!render && render.key === stagesKey(stages) && !hoverStock && hasEdits;

  const liveGeoStyle = useMemo<React.CSSProperties | undefined>(() => {
    if (!geoActive || gpuFresh || peekOriginal || !darkroomOn) return undefined;
    const rad = (Math.abs(geoStraighten) * Math.PI) / 180;
    const s = Math.abs(geoStraighten) >= 0.05 ? Math.cos(rad) + Math.max(effRatio, 1 / effRatio) * Math.sin(rad) : 1;
    const parts = [
      geoRotate + geoStraighten !== 0 ? `rotate(${geoRotate + geoStraighten}deg)` : "",
      s !== 1 ? `scale(${s.toFixed(3)})` : "",
      geoFlipH ? "scaleX(-1)" : "",
      geoFlipV ? "scaleY(-1)" : "",
    ].filter(Boolean);
    return {
      transform: parts.length ? parts.join(" ") : undefined,
      clipPath: geoCropped
        ? `inset(${(geoCropY * 100).toFixed(2)}% ${Math.max(0, (1 - geoCropX - geoCropW) * 100).toFixed(2)}% ${Math.max(0, (1 - geoCropY - geoCropH) * 100).toFixed(2)}% ${(geoCropX * 100).toFixed(2)}%)`
        : undefined,
    };
  }, [geoActive, gpuFresh, peekOriginal, darkroomOn, geoRotate, geoStraighten, geoFlipH, geoFlipV, geoCropped, geoCropX, geoCropY, geoCropW, geoCropH, effRatio]);

  /* ---------------- actions */
  const currentName = (asset?.rel_path.split("/").pop() ?? "photo").replace(/\.[^.]+$/, "");

  async function patchAsset(targetId: string, p: Record<string, unknown>, msg?: string) {
    // Optimistic update so star ratings / favorites react immediately.
    if (targetId === asset?.id && asset) setAsset({ ...asset, ...(p as Partial<Asset>) });
    if (stack) {
      setStack({
        ...stack,
        layers: stack.layers.map((l) => (l.id === targetId ? { ...l, ...(p as Partial<StackLayer>) } : l)),
      });
    }
    try {
      const updated = await api<Asset>(`/assets/${targetId}`, { method: "PATCH", body: { actor_user_id: activeUserId, ...p } });
      invalidateAsset(targetId, updated.stack_id);
      if (targetId === asset?.id) setAsset(updated);
      if (stack) setStack({ ...stack, layers: stack.layers.map((l) => (l.id === updated.id ? { ...l, ...updated } : l)) });
      if (msg) onToast(msg);
      onChanged();
    } catch (e) {
      onToast((e as Error).message);
    }
  }

  const patchMeta = async (p: Record<string, unknown>, msg?: string) => {
    if (layer) await patchAsset(layer.id, p, msg);
  };

  /** "Hide from timeline" = archive the stack cover (the row the timeline shows). */
  const hidden = !!coverLayer?.is_archived;
  function toggleHidden() {
    if (!coverLayer) return;
    patchAsset(
      coverLayer.id,
      { is_archived: !hidden },
      hidden ? tr("已恢复到时间线", "Back on the timeline") : tr("已从时间线隐藏，可在侧边栏“已隐藏”找回", "Hidden from timeline — find it in Hidden")
    );
  }

  function downloadLayer(l: Asset) {
    setMenu(null);
    downloadUrl(media.original(l.id), fileName(l));
    onToast(tr(`正在下载“${fileName(l)}”`, `Downloading “${fileName(l)}”`));
  }

  async function pinCover() {
    if (!stack || !layer || busy) return;
    setBusy("pin");
    try {
      const st = await api<StackDetail>(`/stacks/${stack.stack_id}/pin`, { body: { asset_id: layer.id } });
      invalidateAsset(layer.id, stack.stack_id);
      setStack(st);
      const pinned = st.layers.find((l) => l.id === layer.id);
      onToast(tr(`已将“${pinned ? layerLabel(pinned, tr) : ""}”设为封面`, `Pinned “${pinned ? layerLabel(pinned, tr) : ""}” as stack cover`));
      onChanged();
    } catch (e) {
      onToast(tr(`设为封面失败：${(e as Error).message}`, `Pin cover failed: ${(e as Error).message}`));
    } finally {
      setBusy(null);
    }
  }

  async function saveVirtualCopy() {
    if (!stack) return;
    setBusy("vc");
    try {
      const stock = filmStockOf(stages);
      const name = stock ? shortStock(prettyStock(stock)) : "Mora Film";
      const created = await api<Asset>(`/stacks/${stack.stack_id}/virtual-copy`, {
        body: {
          source_asset_id: develop.exact ? develop.id : undefined,
          name,
          stages: activeStages(stages),
          grain_seed: Number(filmStage?.params.grain_seed ?? 42) || 42,
        },
      });
      invalidateAsset(develop.id, stack.stack_id);
      const st = await fetchStackCached(stack.stack_id, true);
      if (st) setStack(st);
      setLayerId(created.id);
      onToast(tr(`已保存虚拟副本“${name}”`, `Saved “${name}” as a Virtual Copy`));
      onChanged();
    } catch (e) {
      onToast(tr(`保存虚拟副本失败：${(e as Error).message}`, `Virtual copy failed: ${(e as Error).message}`));
    } finally {
      setBusy(null);
    }
  }

  async function exportImage() {
    setBusy("export");
    setMenu(null);
    try {
      const body: Record<string, unknown> = {
        asset_id: develop.id,
        use_exact_asset: develop.exact,
        stages: activeStages(stages),
        mode: "export",
        max_dim: exportMaxDim,
        format: exportFormat,
      };
      if (exportFormat !== "png") {
        body.quality = exportQuality;
        body.jpeg_quality = exportQuality;
      }
      const r = await apiBlob("/darkroom/pipeline", body);
      URL.revokeObjectURL(r.url);
      const ext = exportFormat === "jpeg" ? "jpg" : exportFormat;
      downloadBlob(r.blob, `${currentName}_${filmStockOf(stages) ?? "mora"}.${ext}`);
      onToast(
        exportFormat === "jpeg"
          ? tr("已导出 JPEG（已保留调色配方）", "Exported JPEG with recipe")
          : tr(`已导出 ${ext.toUpperCase()}`, `Exported ${ext.toUpperCase()}`)
      );
    } catch (e) {
      onToast(tr(`导出失败：${(e as Error).message}`, `Export failed: ${(e as Error).message}`));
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
      onToast(tr("已导出 .cube LUT 文件", "Exported .cube LUT"));
    } catch (e) {
      onToast(tr(`LUT 导出失败：${(e as Error).message}`, `LUT bake failed: ${(e as Error).message}`));
    } finally {
      setBusy(null);
    }
  }

  async function uploadCube(file: File) {
    const fd = new FormData();
    fd.append("file", file, file.name);
    try {
      const meta = await api<{ id: string; name: string }>("/luts", { method: "POST", body: fd });
      onToast(tr(`已上传 LUT“${meta.name}”`, `Uploaded LUT “${meta.name}”`));
      onLutsChanged();
      setPanel("darkroom");
      editStage("cube_lut", { enabled: true, params: { lut_id: meta.id } }, true);
    } catch (e) {
      onToast(tr(`LUT 上传失败：${(e as Error).message}`, `LUT upload failed: ${(e as Error).message}`));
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
          title: kind === "test_strip" ? tr("放大机试条 · −1 … +1 EV", "Enlarger Test Strip · −1 … +1 EV") : tr("全胶片印样", "All-Stock Contact Sheet"),
        };
      });
    } catch (e) {
      onToast(
        kind === "test_strip"
          ? tr(`试条失败：${(e as Error).message}`, `Test strip failed: ${(e as Error).message}`)
          : tr(`印样失败：${(e as Error).message}`, `Contact sheet failed: ${(e as Error).message}`)
      );
    } finally {
      setBusy(null);
    }
  }

  async function loupeAt(e: React.MouseEvent<HTMLDivElement>) {
    if (!loupe || !useGl) return;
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
      onToast(tr(`放大镜：${(err as Error).message}`, `Loupe: ${(err as Error).message}`));
    }
  }

  async function createShareLink() {
    if (!asset || busy) return;
    setBusy("share");
    try {
      const link = await api<{ token: string }>("/share-links", {
        body: {
          title: shareTitle.trim() || fileName(asset),
          asset_id: asset.id,
          allow_download: shareAllowDownload,
          expires_in_days: shareExpiry ? Number(shareExpiry) : null,
          created_by_user_id: activeUserId,
        },
      });
      const url = `${window.location.origin}/share/${link.token}`;
      setShareUrl(url);
      navigator.clipboard?.writeText(url).catch(() => {});
      onToast(tr("分享链接已复制", "Share link copied"));
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  function copyRecipe() {
    const stock = filmStockOf(stages);
    recipeClipboard.set(stages, stock ? prettyStock(stock) : tr("Mora 配方", "Mora recipe"));
    setMenu(null);
    onToast(tr("已复制配方 · 在网格中选中照片按 ⌘V 粘贴", "Copied recipe — select photos in the grid and press ⌘V"));
  }

  function pasteRecipe() {
    const c = recipeClipboard.get();
    setMenu(null);
    if (!c) return;
    pushUndo(stagesRef.current);
    setPanel("darkroom");
    setEngaged(true);
    setAll(mergeStages(catalog, c.stages), true);
    onToast(tr(`已粘贴配方 · ${c.label}`, `Pasted recipe · ${c.label}`));
  }

  async function onDropFile(e: React.DragEvent) {
    e.preventDefault();
    const f = e.dataTransfer.files?.[0];
    if (!f) return;
    if (/\.cube$/i.test(f.name)) return uploadCube(f);
    try {
      const st = await extractRecipe(f);
      pushUndo(stagesRef.current);
      setPanel("darkroom");
      setEngaged(true);
      setAll(mergeStages(catalog, st), true);
      onToast(tr(`已套用 ${f.name} 的胶片配方`, `Applied film recipe from ${f.name}`));
    } catch (err) {
      onToast(tr(`${f.name} 里没有 Mora 配方：${(err as Error).message}`, `No Mora recipe in ${f.name}: ${(err as Error).message}`));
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
  const togglePanel = (p: "darkroom" | "info") => {
    if (p === "darkroom" && isVideo) return;
    setPanel((cur) => (cur === p ? null : p));
    setMenu(null);
  };

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (isTyping(e)) return;
      const mod = e.metaKey || e.ctrlKey;
      const k = e.key;
      if (k === "Escape") {
        if (sheet) setSheet(null);
        else if (patch) setPatch(null);
        else if (menu) setMenu(null);
        else if (panel) setPanel(null);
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
        if (!darkroomOn || window.getSelection()?.toString()) return;
        e.preventDefault();
        copyRecipe();
      } else if (mod && k.toLowerCase() === "v") {
        if (!recipeClipboard.get() || isVideo || readOnly) return;
        e.preventDefault();
        pasteRecipe();
      } else if (mod) {
        return;
      } else if (k === "Delete" || k === "Backspace") {
        if (asset && !readOnly) onDelete(layer && e.shiftKey ? layer : asset, e.shiftKey ? "layer" : "stack");
      } else if (k === " ") {
        if (!darkroomOn) return;
        e.preventDefault();
        setPeekOriginal(true);
      } else if (k.toLowerCase() === "h" && !readOnly) toggleHidden();
      else if (k.toLowerCase() === "d") togglePanel("darkroom");
      else if (k.toLowerCase() === "i") togglePanel("info");
      else if (k.toLowerCase() === "l") {
        if (darkroomOn && hasEdits) {
          setLoupe((v) => !v);
          setPatch(null);
        }
      } else if (k.toLowerCase() === "f" && layer && !readOnly) {
        patchMeta({ is_favorite: !layer.is_favorite });
      } else if (/^[0-5]$/.test(k) && layer && !readOnly) {
        const rating = Number(k);
        patchMeta(
          { rating },
          rating ? tr(`已标 ${rating} 星`, `Rated ${rating} star${rating > 1 ? "s" : ""}`) : tr("已清除评分", "Cleared rating")
        );
      }
    }
    function onKeyUp(e: KeyboardEvent) {
      if (e.key === " ") setPeekOriginal(false);
    }
    function onCaptureKey(e: KeyboardEvent) {
      if (!darkroomOn || isTyping(e) || (e.target as Element)?.closest?.("dialog")) return;
      const mod = e.metaKey || e.ctrlKey;
      if (!mod) return;
      const lower = e.key.toLowerCase();
      if (lower === "z") {
        e.preventDefault();
        if (e.shiftKey) redoDarkroom();
        else undoDarkroom();
      } else if (!e.shiftKey && lower === "y") {
        e.preventDefault();
        redoDarkroom();
      }
    }
    window.addEventListener("keydown", onCaptureKey, true);
    window.addEventListener("keydown", onKey);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onCaptureKey, true);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("keyup", onKeyUp);
    };
  });

  const singleView = !useGl || !hasEdits || view === "single";
  const gestures = useStageGestures({
    enabled: !!layer && !isVideo && singleView && !loupe,
    onSwipe: (dir) => (dir > 0 ? goNext() : goPrev()),
    resetKey: `${layer?.id}:${panel}`,
  });
  /** The drawer keeps its last content while it slides shut. */
  const drawerPanel: Panel = panel === "darkroom" && isVideo ? null : panel;
  const drawer = usePresence(!!drawerPanel, 180);
  const lastPanelRef = useRef<Panel>(drawerPanel);
  if (drawerPanel) lastPanelRef.current = drawerPanel;
  const shownPanel = drawer.mounted ? drawerPanel ?? lastPanelRef.current : null;
  const sheetPresence = usePresence(!!sheet, 140);
  const lastSheetRef = useRef(sheet);
  if (sheet) lastSheetRef.current = sheet;
  const shownSheet = sheet ?? (sheetPresence.mounted ? lastSheetRef.current : null);

  if (!asset || !layer) {
    return (
      <div data-state={presence} className="mora-backdrop fixed inset-0 z-50 flex items-center justify-center bg-darkroom-bg text-xs text-white/50">
        {tr("正在打开…", "Opening…")}
      </div>
    );
  }

  const showFilm = useGl && !peekOriginal;
  const takenAt = layer.taken_at ?? layer.exif?.date_original ?? null;
  const subtitle = [
    formatCamera(layer),
    formatPlace(layer, lang) || formatPlace(asset, lang),
    takenAt ? new Date(takenAt).toLocaleDateString(locale, { year: "numeric", month: "short", day: "numeric" }) : null,
  ]
    .filter(Boolean)
    .join(" · ");
  const effectiveView: CompareView = !useGl || !hasEdits ? "single" : view === "split3" && !canThreeWay ? "split2" : view;

  /* ---------------- drawer data */
  const specOf = (plugin: string) => catalog.stages.find((s) => s.id === plugin) ?? BUILTIN_STAGES.find((s) => s.id === plugin);
  const ctl = (plugin: string, key: string) => specOf(plugin)?.controls.find((c) => c.key === key);
  const num = (s: Stage | undefined, c: UiControl | undefined) => Number(s?.params[c?.key ?? ""] ?? c?.default ?? 0);

  const stocks = catalog.stocks;
  const curated = (() => {
    const picked = CURATED.map((c) => stocks.find((s) => s.value === c.id)).filter((s): s is (typeof stocks)[number] => !!s);
    return picked.length >= 3 ? picked : stocks.slice(0, 6);
  })();
  const filteredStocks = stockFilter === "all" ? stocks : stocks.filter((s) => stockKind(s) === stockFilter);
  const activeStockId = filmStage ? String(filmStage.params.film_stock ?? "") : null;
  const stockLabel = (sid: string) => stocks.find((s) => s.value === sid)?.label ?? prettyStock(sid);

  const expCtl = filmStage ? ctl("spektrafilm", "exposure_ev") : ctl("raw_develop", "exposure_ev");
  const expStage = filmStage ? filmStage : rawStage;
  const contrastCtl = ctl("raw_develop", "contrast");
  const warmCtl = ctl("spektrafilm", "wb_temp_shift");
  const grainCtl = ctl("spektrafilm", "grain");
  const halCtl = ctl("spektrafilm", "halation");

  const paperCtl = ctl("spektrafilm", "print_paper");
  const frameStyleCtl = ctl("film_frame", "style");
  const frameStyles = FRAME_STYLES.filter((f) => !f.value || !frameStyleCtl?.options?.length || frameStyleCtl.options.some((o) => o.value === f.value));
  const frameStyle = frameStage?.enabled ? String(frameStage.params.style ?? "35mm_sprocket") : "";
  const lutId = lutStage?.enabled ? String(lutStage.params.lut_id ?? "") : "";
  const lutName = catalog.luts.find((l) => l.id === lutId)?.name;

  const CORE_RAW = ["exposure_ev", "contrast"];
  const CORE_FILM = ["film_stock", "print_paper", "exposure_ev", "wb_temp_shift", "grain", "halation"];
  const proRaw = (specOf("raw_develop")?.controls ?? []).filter((c) => !CORE_RAW.includes(c.key));
  const proFilm = (specOf("spektrafilm")?.controls ?? []).filter((c) => !CORE_FILM.includes(c.key));
  const customSpecs = catalog.stages.filter((s) => !BUILTIN_IDS.includes(s.id));
  const changedCount = (() => {
    let n = 0;
    const count = (s: Stage | undefined, list: UiControl[]) => {
      if (!s?.enabled) return;
      for (const c of list) if (s.params[c.key] !== undefined && s.params[c.key] !== c.default) n++;
    };
    count(rawStage, proRaw);
    count(filmStage, proFilm);
    n += customSpecs.filter((cs) => stages.find((s) => s.plugin === cs.id)?.enabled).length;
    return n;
  })();

  const activeCropPreset = (() => {
    if (!geoCropped) return "free";
    const curAr = (geoCropW * effRatio) / Math.max(0.001, geoCropH);
    const match = CROP_PRESETS.find((p) => p.ar !== null && Math.abs(curAr - p.ar) / p.ar < 0.025);
    return match?.id ?? null;
  })();

  function applyCropPreset(ar: number | null) {
    if (ar === null) {
      updateGeometry({ crop_x: 0, crop_y: 0, crop_w: 1, crop_h: 1 }, true);
      return;
    }
    const round4 = (n: number) => Math.round(n * 10000) / 10000;
    let cw = 1;
    let ch = 1;
    let cx = 0;
    let cy = 0;
    if (effRatio > ar) {
      cw = round4(Math.max(0.05, Math.min(1, ar / effRatio)));
      cx = round4((1 - cw) / 2);
    } else {
      ch = round4(Math.max(0.05, Math.min(1, effRatio / ar)));
      cy = round4((1 - ch) / 2);
    }
    updateGeometry({ crop_x: cx, crop_y: cy, crop_w: cw, crop_h: ch }, true);
  }

  const geoTag =
    [
      geoRotate ? `${geoRotate}°` : null,
      Math.abs(geoStraighten) >= 0.05 ? `${geoStraighten > 0 ? "+" : ""}${geoStraighten.toFixed(1)}°` : null,
      geoFlipH || geoFlipV ? tr("翻转", "Flip") : null,
      geoCropped ? (activeCropPreset && activeCropPreset !== "free" ? activeCropPreset : tr("已裁剪", "Cropped")) : null,
    ]
      .filter(Boolean)
      .join(" · ") || tr("默认", "Default");

  const paperTag = paper !== "auto" ? optLabel(paperCtl?.options?.find((o) => o.value === paper) ?? { value: paper, label: paper }, tr) : null;
  const frameTag = frameStyle ? FRAME_STYLES.find((f) => f.value === frameStyle) : null;
  const paperFrameTag = [paperTag, frameTag ? tr(frameTag.zh, frameTag.en) : null].filter(Boolean).join(" · ") || tr("默认", "Default");

  const topBtn = "inline-flex items-center gap-1.5 rounded-lg px-2 py-1.5 text-xs text-white/75 transition hover:bg-white/10 hover:text-white active:scale-[0.98]";
  const menuCls = "mora-popover absolute right-0 top-full z-50 mt-1.5 min-w-[220px] rounded-xl border border-white/10 bg-darkroom-elevated p-1 text-xs text-white shadow-2xl";
  const menuItem = "flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-white/85 hover:bg-white/10 disabled:opacity-35";

  return (
    <div data-state={presence} className="mora-backdrop mora-safe-frame mora-lightbox fixed inset-0 z-50 flex flex-col bg-darkroom-bg text-white">
      {/* ---------------- Top bar */}
      <header className="relative z-40 flex shrink-0 items-center justify-between gap-3 border-b border-white/8 bg-darkroom-bg/90 px-3 py-2 backdrop-blur">
        <div className="flex min-w-0 items-center gap-2">
          <button onClick={onClose} className="rounded-lg p-1.5 text-white/70 hover:bg-white/10 hover:text-white" title={tr("返回 (Esc)", "Back (Esc)")}>
            <ArrowLeft className="h-4 w-4" />
          </button>
          <div className="min-w-0">
            <div className="truncate text-[13px] font-medium">{fileName(layer)}</div>
            {subtitle && <div className="truncate text-[11px] text-white/45">{subtitle}</div>}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-0.5">
          {/* Download stays one click away (a menu only when the stack has several files). */}
          <div ref={menu === "download" ? menuRef : undefined} className="relative">
            <button
              onClick={() => (layers.length > 1 ? setMenu((m) => (m === "download" ? null : "download")) : downloadLayer(layer))}
              className={topBtn}
              title={tr("下载原文件", "Download original")}
            >
              <Download className="h-4 w-4" />
              <span className="hidden lg:inline">{tr("下载", "Download")}</span>
              {layers.length > 1 && <ChevronDown className="h-3 w-3 text-white/40" />}
            </button>
            {menu === "download" && (
              <div className={menuCls}>
                <div className="px-2.5 pb-1 pt-1.5 text-[11px] text-white/40">{tr("下载这一组中的文件", "Download from this stack")}</div>
                {layers.map((l) => (
                  <button key={l.id} onClick={() => downloadLayer(l)} className={menuItem}>
                    <Download className="h-3.5 w-3.5 text-white/40" />
                    <span className="flex-1 truncate">{layerLabel(l, tr)}</span>
                    {l.id === layer.id && <span className="text-[11px] text-darkroom-warm-soft">{tr("当前", "Current")}</span>}
                  </button>
                ))}
              </div>
            )}
          </div>

          {layer.rating > 0 && (
            <span
              className="mr-1 hidden items-center gap-0.5 rounded-full bg-white/[0.07] px-2 py-1 text-[11px] font-medium text-darkroom-warm sm:inline-flex"
              title={tr(`${layer.rating} 星评分（按 1–5 修改，0 清除）`, `${layer.rating}-star rating (1–5 to rate, 0 to clear)`)}
            >
              {Array.from({ length: layer.rating }, (_, i) => (
                <Star key={i} className="h-3 w-3" fill="currentColor" />
              ))}
            </span>
          )}

          <button
            onClick={() => patchMeta({ is_favorite: !layer.is_favorite })}
            className={`mora-mutate rounded-lg p-2 transition hover:bg-white/10 active:scale-[0.96] ${layer.is_favorite ? "text-darkroom-danger" : "text-white/70 hover:text-white"}`}
            title={layer.is_favorite ? tr("取消收藏 (F)", "Unfavorite (F)") : tr("收藏 (F)", "Favorite (F)")}
          >
            <Heart className="h-4 w-4" fill={layer.is_favorite ? "currentColor" : "none"} />
          </button>

          <span className="mx-1.5 h-5 w-px bg-white/12" />

          <button
            onClick={() => togglePanel("info")}
            className={panel === "info" ? "inline-flex items-center gap-1.5 rounded-lg bg-white/12 px-2 py-1.5 text-xs text-white transition" : topBtn}
            title={tr("信息 (I)", "Info (I)")}
          >
            <Info className="h-4 w-4" />
            <span className="hidden lg:inline">{tr("信息", "Info")}</span>
          </button>
          {!isVideo && (
            <button
              onClick={() => togglePanel("darkroom")}
              className={`ml-1 inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-xs font-medium transition active:scale-[0.98] ${
                panel === "darkroom"
                  ? "border-darkroom-warm bg-darkroom-warm text-darkroom-ink"
                  : "border-darkroom-warm/40 bg-darkroom-warm/15 text-darkroom-warm-soft hover:bg-darkroom-warm/25"
              }`}
              title={tr("胶片暗房 (D)", "Film Darkroom (D)")}
            >
              <SlidersHorizontal className="h-4 w-4" />
              <span className="hidden sm:inline">{tr("暗房", "Darkroom")}</span>
            </button>
          )}

          <button className={topBtn} title={tr("幻灯片放映", "Slideshow")} aria-label={tr("幻灯片放映", "Slideshow")}
            onClick={() => {
              stageRef.current?.querySelector("video")?.pause();
              setMenu(null);
              onPlay(ids, index);
            }}>
            <Play size={16} />
          </button>
          {/* ··· Hide, Share, Delete */}
          <div ref={menu === "actions" || menu === "share" ? menuRef : undefined} className="mora-mutate relative ml-0.5">
            <button
              onClick={() => setMenu((m) => (m === "actions" || m === "share" ? null : "actions"))}
              className={`rounded-lg p-2 transition hover:bg-white/10 hover:text-white ${menu === "actions" || menu === "share" ? "bg-white/10 text-white" : "text-white/70"}`}
              title={tr("更多", "More")}
              aria-label={tr("更多", "More")}
            >
              <Ellipsis className="h-4 w-4" />
            </button>
            {menu === "actions" && (
              <div className={menuCls}>
                <button
                  onClick={() => {
                    setMenu(null);
                    toggleHidden();
                  }}
                  className={menuItem}
                >
                  {hidden ? <Eye className="h-3.5 w-3.5 text-white/45" /> : <EyeOff className="h-3.5 w-3.5 text-white/45" />}
                  <span className="flex-1">{hidden ? tr("恢复到时间线", "Show in timeline") : tr("从时间线隐藏", "Hide from timeline")}</span>
                  <span className="text-[11px] text-white/35">H</span>
                </button>
                <button
                  onClick={() => {
                    setShareTitle(fileName(asset));
                    setShareUrl(null);
                    setMenu("share");
                  }}
                  className={menuItem}
                >
                  <Share2 className="h-3.5 w-3.5 text-white/45" />
                  <span className="flex-1">{tr("创建分享链接…", "Share link…")}</span>
                </button>
                <div className="mx-1.5 my-1 h-px bg-white/8" />
                <button
                  onClick={() => {
                    setMenu(null);
                    onDelete(asset, "stack");
                  }}
                  className={`${menuItem} text-darkroom-danger`}
                >
                  <Trash2 className="h-3.5 w-3.5" />
                  <span className="flex-1">{tr("移入回收站", "Move to Trash")}</span>
                  <span className="text-[11px] text-white/35">⌫</span>
                </button>
                {layers.length > 1 && (
                  <button
                    onClick={() => {
                      setMenu(null);
                      onDelete(layer, "layer");
                    }}
                    className={`${menuItem} text-darkroom-danger`}
                  >
                    <Layers className="h-3.5 w-3.5" />
                    <span className="flex-1 truncate">{tr(`仅删除“${layerLabel(layers.find((l) => l.id === layer.id) ?? layers[0], tr)}”`, `Delete “${layerLabel(layers.find((l) => l.id === layer.id) ?? layers[0], tr)}” only`)}</span>
                    <span className="text-[11px] text-white/35">⇧⌫</span>
                  </button>
                )}
              </div>
            )}
            {menu === "share" && (
              <div className={`${menuCls} w-72 space-y-2.5 p-3`}>
                <div className="text-xs font-medium">{tr("分享这张照片", "Share this photo")}</div>
                {shareUrl ? (
                  <div className="space-y-2">
                    <div className="flex gap-1.5">
                      <input
                        readOnly
                        value={shareUrl}
                        onFocus={(e) => e.currentTarget.select()}
                        className="min-w-0 flex-1 rounded-lg border border-white/10 bg-white/[0.05] px-2 py-1.5 text-[11px] text-white/85 outline-none"
                      />
                      <button
                        onClick={() => navigator.clipboard?.writeText(shareUrl).then(() => onToast(tr("已复制", "Copied")))}
                        className="rounded-lg bg-white/12 px-2.5 text-xs font-medium hover:bg-white/20"
                      >
                        {tr("复制", "Copy")}
                      </button>
                    </div>
                    <button
                      onClick={() => setShareUrl(null)}
                      className="text-[11px] text-white/55 transition hover:text-white"
                    >
                      {tr("重新设置并生成", "Configure another link")}
                    </button>
                  </div>
                ) : (
                  <div className="space-y-2.5">
                    <label className="block space-y-1">
                      <span className="text-[11px] text-white/55">{tr("分享标题", "Title")}</span>
                      <input
                        value={shareTitle}
                        onChange={(e) => setShareTitle(e.target.value)}
                        placeholder={fileName(asset)}
                        className="w-full rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1.5 text-xs text-white placeholder-white/35 outline-none focus:border-white/25"
                      />
                    </label>
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-xs text-white/80">{tr("允许下载原图", "Allow original download")}</span>
                      <Toggle on={shareAllowDownload} onClick={() => setShareAllowDownload((v) => !v)} />
                    </div>
                    <label className="block space-y-1">
                      <span className="text-[11px] text-white/55">{tr("有效期", "Expires")}</span>
                      <select
                        value={shareExpiry}
                        onChange={(e) => setShareExpiry(e.target.value)}
                        className={SELECT_CLS}
                      >
                        <option value="7">{tr("7 天", "7 days")}</option>
                        <option value="30">{tr("30 天", "30 days")}</option>
                        <option value="90">{tr("90 天", "90 days")}</option>
                        <option value="">{tr("永久", "Never")}</option>
                      </select>
                    </label>
                    <button
                      disabled={busy === "share"}
                      onClick={createShareLink}
                      className="inline-flex w-full items-center justify-center gap-1.5 rounded-lg bg-darkroom-warm py-2 text-xs font-semibold text-darkroom-ink transition hover:bg-darkroom-warm-soft active:scale-[0.98] disabled:opacity-45"
                    >
                      <Link2 className="h-3.5 w-3.5" />
                      {busy === "share" ? tr("正在生成…", "Creating…") : tr("生成分享链接", "Create Link")}
                    </button>
                  </div>
                )}
              </div>
            )}
          </div>
        </div>
      </header>

      <div data-state={presence} className="mora-shell flex min-h-0 flex-1 flex-col lg:flex-row">
        {/* ---------------- Stage */}
        <div
          ref={stageRef}
          className={`relative flex min-h-0 min-w-0 flex-1 items-center justify-center overflow-hidden ${isVideo ? "" : "touch-none"}`}
          {...gestures.handlers}
          onDragOver={(e) => e.preventDefault()}
          onDrop={onDropFile}
        >
          {index > 0 && (
            <button onClick={goPrev} className="absolute left-3 z-30 rounded-full bg-black/40 p-2.5 text-white/80 backdrop-blur hover:bg-black/70" title={tr("上一张 (←)", "Previous (←)")}>
              <ChevronLeft className="h-5 w-5" />
            </button>
          )}
          {index < ids.length - 1 && (
            <button onClick={goNext} className="absolute right-3 z-30 rounded-full bg-black/40 p-2.5 text-white/80 backdrop-blur hover:bg-black/70" title={tr("下一张 (→)", "Next (→)")}>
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
                className="max-h-[calc(100vh-140px)] max-w-full rounded-lg bg-black"
              />
              {!videoReady && videoMode !== "error" && (
                <div className="pointer-events-none absolute bottom-14 left-1/2 -translate-x-1/2 rounded-full bg-black/75 px-3.5 py-1.5 text-xs text-white/90 backdrop-blur">
                  {videoMode === "transcode" ? tr("正在转换视频格式以适配当前浏览器…", "Converting video for playback…") : tr("正在缓冲视频…", "Buffering video…")}
                </div>
              )}
              {videoMode === "error" && (
                <div className="absolute inset-0 flex flex-col items-center justify-center gap-3 rounded-lg bg-black/80 p-6 text-center text-sm text-white/85">
                  <p>{tr("当前浏览器无法直接解码该视频格式", "This browser can't decode this video format")}</p>
                  <button onClick={() => downloadLayer(layer)} className="rounded-lg bg-white/15 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-white/25">
                    {tr("下载原始视频", "Download original video")}
                  </button>
                </div>
              )}
            </div>
          ) : (
            <div
              ref={gestures.bindTarget}
              className={`relative overflow-hidden rounded-[4px] shadow-[0_20px_80px_rgba(0,0,0,0.6)] transition-[width,height,transform] duration-200 ease-out ${loupe && useGl ? "cursor-crosshair" : ""}`}
              style={{ width: box.w, height: box.h, ...gestures.style }}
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
                <div className="pointer-events-none absolute left-1/2 top-3 z-10 -translate-x-1/2 rounded-full bg-black/60 px-3 py-1 text-[11px] text-white/85 backdrop-blur">
                  {tr("正在加载高清预览…", "Loading hi-res preview…")}
                </div>
              )}
              {!sourceUrl && (
                <div className="absolute inset-x-0 bottom-3 z-10 flex justify-center">
                  <button onClick={() => downloadLayer(layer)} className="rounded-full bg-black/70 px-3 py-1 text-[11px] text-white/85 backdrop-blur hover:bg-black/85">
                    {tr("无法加载高清预览 · 下载原图", "Preview unavailable · download original")}
                  </button>
                </div>
              )}
              {useGl ? (
                <>
                  {sourceUrl && (
                    <div className="absolute inset-0 h-full w-full transition-transform duration-75" style={liveGeoStyle}>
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
                    </div>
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
                  {effectiveView === "split3" && editLayer && (
                    <img
                      src={media.thumb(editLayer.id, 1440)}
                      alt=""
                      draggable={false}
                      className="absolute inset-0 h-full w-full object-cover"
                      style={{ clipPath: `inset(0 ${100 - p2}% 0 0)` }}
                    />
                  )}
                  {effectiveView !== "single" && sourceUrl && (
                    <img
                      src={sourceUrl}
                      alt=""
                      draggable={false}
                      className="absolute inset-0 h-full w-full object-cover"
                      style={{ clipPath: `inset(0 ${100 - p1}% 0 0)` }}
                    />
                  )}
                  {effectiveView !== "single" && (
                    <>
                      <Divider value={p1} onChange={(v) => setP1(effectiveView === "split3" ? Math.min(v, p2 - 4) : v)} />
                      {effectiveView === "split3" && <Divider value={p2} onChange={(v) => setP2(Math.max(v, p1 + 4))} />}
                      <CompareLabel left="0%" text={rawLayer && develop.sourceId === rawLayer.id ? tr("RAW 底片", "RAW Negative") : tr("原图", "Original")} />
                      {effectiveView === "split3" && <CompareLabel left={`${p1}%`} text={tr("Lightroom 修图", "Lightroom Edit")} />}
                      <CompareLabel left={`${effectiveView === "split3" ? p2 : p1}%`} text={`Mora · ${liveStock ? shortStock(stockLabel(liveStock)) : tr("调整", "Edit")}`} accent />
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
                      className={`absolute inset-0 h-full w-full object-contain transition-opacity duration-200 ease-out ${hiResLoaded ? "opacity-100" : "opacity-0"}`}
                      onLoad={(e) => {
                        onSourceSize(e.currentTarget.naturalWidth, e.currentTarget.naturalHeight);
                        onSourceLoaded();
                      }}
                      onError={onSourceError}
                    />
                  )}
                  {panel === "info" && (
                    <FaceBoxes assetId={layer.id} readOnly={readOnly} onChanged={() => setDetectionsKey((k) => k + 1)} onToast={onToast} />
                  )}
                </>
              )}
            </div>
          )}

          {/* Calm status pill: only shown while peeking original or actively refining */}
          {darkroomOn && (peekOriginal || rendering) && (
            <div className="pointer-events-none absolute bottom-16 left-4 rounded-full bg-black/60 px-3 py-1 text-[11px] text-white/85 backdrop-blur">
              {peekOriginal ? tr("原图", "Original") : tr("正在渲染细节…", "Refining…")}
            </div>
          )}

          {/* Compare + 1:1 loupe: a light floating pill on the canvas, out of the drawer header */}
          {darkroomOn && hasEdits && (
            <div
              className={`mora-popover absolute right-4 z-30 flex items-center gap-0.5 rounded-full bg-black/60 p-1 text-white shadow-lg ring-1 ring-white/10 backdrop-blur-md ${
                layers.length > 1 ? "bottom-16" : "bottom-4"
              }`}
            >
              {(
                [
                  ["single", Square, tr("单图", "Single")],
                  ["split2", Columns2, tr("分屏", "Split")],
                  ["split3", Columns3, tr("三屏", "3-Way")],
                ] as const
              ).map(([v, Icon, label]) => (
                <button
                  key={v}
                  disabled={v === "split3" && !canThreeWay}
                  onClick={() => setView(v)}
                  title={v === "split3" && !canThreeWay ? tr("三屏需要 RAW 和 Lightroom 修图两个图层", "3-Way needs RAW + Lightroom edit layers") : label}
                  aria-pressed={effectiveView === v}
                  className={`rounded-full p-1.5 transition disabled:opacity-25 ${effectiveView === v ? "bg-white/20 text-white" : "text-white/60 hover:text-white"}`}
                >
                  <Icon className="h-3.5 w-3.5" />
                </button>
              ))}
              <span className="mx-0.5 h-4 w-px bg-white/15" />
              <button
                onClick={() => {
                  setLoupe((v) => !v);
                  setPatch(null);
                }}
                aria-pressed={loupe}
                title={tr("1:1 放大镜：点击照片查看真实颗粒 (L)", "1:1 loupe: click the photo for physical grain (L)")}
                className={`inline-flex items-center gap-1 rounded-full px-2 py-1 text-[11px] font-semibold transition ${
                  loupe ? "bg-darkroom-warm text-darkroom-ink" : "text-white/70 hover:text-white"
                }`}
              >
                <ScanSearch className="h-3.5 w-3.5" />
                1:1
              </button>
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
                    l.id === layer.id ? "bg-white text-darkroom-ink" : "text-white/70 hover:bg-white/10 hover:text-white"
                  }`}
                >
                  {l.id === stack?.cover_asset_id && <Pin className="h-2.5 w-2.5" />}
                  {layerLabel(l, tr)}
                </button>
              ))}
              {layer.id !== stack?.cover_asset_id && (
                <button
                  disabled={busy === "pin"}
                  onClick={pinCover}
                  className="mora-mutate ml-1 inline-flex shrink-0 items-center gap-1 rounded-full bg-white/15 px-2.5 py-1 font-medium text-white transition hover:bg-white/25 disabled:opacity-45"
                >
                  <Pin className="h-3 w-3" /> {tr("设为封面", "Pin as Cover")}
                </button>
              )}
              <span className="mx-2 shrink-0 text-[11px] text-white/40">↑ ↓</span>
            </div>
          )}

          {/* 100% loupe patch */}
          {patch && (() => {
            const sz = Math.min(384, window.innerWidth - 24);
            return (
              <div
                className="fixed z-40 overflow-hidden rounded-xl border border-white/25 bg-black shadow-2xl"
                style={{
                  left: Math.min(window.innerWidth - sz - 12, Math.max(12, patch.x + 16)),
                  top: Math.min(window.innerHeight - sz - 12, Math.max(12, patch.y - sz / 2)),
                  width: sz,
                  height: sz,
                }}
              >
                {patch.url && <img src={patch.url} alt="" className="h-full w-full [image-rendering:pixelated]" />}
                <div className="absolute left-2 top-2 rounded-full bg-black/65 px-2.5 py-0.5 text-[11px] text-white/85">
                  {patch.loading ? tr("正在加载 100% 细节…", "Loading 100%…") : "100%"}
                </div>
                <button onClick={() => setPatch(null)} className="absolute right-2 top-2 rounded-full bg-black/65 p-1 text-white">
                  <X className="h-3 w-3" />
                </button>
              </div>
            );
          })()}
        </div>

        {/* ---------------- Info drawer */}
        {/* Drawers slide (width on desktop, up from the bottom on phones); the stage box glides with them. */}
        {shownPanel && (
          <div
            data-state={drawer.state}
            className="mora-drawer flex min-h-0 shrink-0 flex-col"
            style={{ "--drawer-w": shownPanel === "info" ? "340px" : "360px" } as React.CSSProperties}
          >
        {shownPanel === "info" && (
          <aside className="flex max-h-[50vh] w-full min-h-0 flex-1 flex-col border-t border-white/8 bg-darkroom-panel lg:max-h-none lg:w-[340px] lg:border-l lg:border-t-0">
            <div className="flex items-center justify-between border-b border-white/8 px-4 py-2.5">
              <span className="text-[13px] font-semibold">{tr("信息", "Info")}</span>
              <button onClick={() => setPanel(null)} className="rounded-lg p-1 text-white/50 hover:bg-white/10 hover:text-white" title={tr("关闭 (Esc)", "Close (Esc)")}>
                <X className="h-4 w-4" />
              </button>
            </div>
            <AssetInfoPanel
              onJumpToPlace={onJumpToPlace}
              asset={layer}
              detectionsKey={detectionsKey}
              albums={albums}
              onPatch={patchMeta}
              onJumpToEntity={(eid) => {
                onClose();
                onJumpToEntity(eid);
              }}
              onJumpToAlbum={
                onJumpToAlbum
                  ? (aid) => {
                      onClose();
                      onJumpToAlbum(aid);
                    }
                  : undefined
              }
              onToast={onToast}
            />
          </aside>
        )}

        {/* ---------------- Darkroom drawer */}
        {shownPanel === "darkroom" && (
          <aside className="flex max-h-[55vh] w-full min-h-0 flex-1 flex-col border-t border-white/8 bg-darkroom-panel lg:max-h-none lg:w-[360px] lg:border-l lg:border-t-0">
            {/* 1 · header */}
            <div className="flex items-center gap-1 border-b border-white/8 px-3 py-2.5">
              <Film className="ml-1 h-4 w-4 text-darkroom-warm" />
              <span className="mr-auto text-[13px] font-semibold">{tr("胶片暗房", "Film Darkroom")}</span>
              <button
                disabled={undoStack.length === 0}
                onClick={undoDarkroom}
                title={tr("撤销 (⌘Z)", "Undo (⌘Z)")}
                className="rounded-lg p-1 text-white/60 transition hover:bg-white/10 hover:text-white disabled:opacity-25"
              >
                <Undo2 className="h-3.5 w-3.5" />
              </button>
              <button
                disabled={redoStack.length === 0}
                onClick={redoDarkroom}
                title={tr("重做 (⇧⌘Z)", "Redo (⇧⌘Z)")}
                className="rounded-lg p-1 text-white/60 transition hover:bg-white/10 hover:text-white disabled:opacity-25"
              >
                <Redo2 className="h-3.5 w-3.5" />
              </button>
              <button
                disabled={!hasEdits}
                onClick={resetAll}
                title={tr("恢复原图并重置所有调整", "Back to the original, reset every slider")}
                className="inline-flex items-center gap-1 rounded-lg px-1.5 py-1 text-[11px] text-white/60 transition hover:bg-white/10 hover:text-white disabled:opacity-30"
              >
                <RotateCcw className="h-3.5 w-3.5" />
                {tr("重置", "Reset")}
              </button>
              <button onClick={() => setPanel(null)} className="rounded-lg p-1 text-white/50 hover:bg-white/10 hover:text-white" title={tr("关闭 (Esc)", "Close (Esc)")}>
                <X className="h-4 w-4" />
              </button>
            </div>

            <div className="mora-scroll min-h-0 flex-1 overflow-y-auto">
              {/* 2 · film stock */}
              <section className="px-4 pb-4 pt-3.5">
                <SectionTitle>{tr("胶片风格", "Film Stock")}</SectionTitle>
                <div className="grid grid-cols-2 gap-1.5" onMouseLeave={() => setHoverStock(null)}>
                  <button
                    onClick={() => chooseStock(null)}
                    onMouseEnter={() => setHoverStock(null)}
                    className={`rounded-xl border p-2 text-left transition ${
                      !filmStage ? "border-darkroom-warm/70 bg-darkroom-warm/12" : "border-white/8 bg-white/[0.03] hover:border-white/20"
                    }`}
                  >
                    <div className="mb-1.5 h-1.5 rounded-full bg-gradient-to-r from-white/10 via-white/30 to-white/10" />
                    <div className="flex items-center gap-1 text-xs font-medium">
                      {tr("原图", "Original")}
                      {!filmStage && <Check className="h-3 w-3 text-darkroom-warm" />}
                    </div>
                  </button>
                  {curated.map((s) => (
                    <StockCard
                      key={s.value}
                      name={shortStock(s.label)}
                      vibe={(() => {
                        const c = CURATED.find((x) => x.id === s.value);
                        return c ? tr(c.zh, c.en) : s.label;
                      })()}
                      tone={toneFor(s.value)}
                      active={activeStockId === s.value}
                      onHover={() => {
                        preloadLut(lutUrlFor(s.value)).catch(() => {});
                        setHoverStock(s.value);
                        setEngaged(true);
                      }}
                      onClick={() => chooseStock(s.value)}
                    />
                  ))}
                </div>

                <button
                  onClick={() => setAllStocks((v) => !v)}
                  className="mt-2 inline-flex w-full items-center justify-center gap-1 rounded-lg py-1.5 text-[11.5px] text-white/55 transition hover:bg-white/[0.05] hover:text-white"
                >
                  <ChevronDown className={`h-3.5 w-3.5 transition ${allStocks ? "rotate-180" : ""}`} />
                  {allStocks ? tr("收起", "Show less") : tr(`展开全部 ${stocks.length} 款胶片`, `All ${stocks.length} stocks`)}
                </button>

                {allStocks && (
                  <div className="mt-1.5 space-y-2">
                    <div className="flex flex-wrap gap-1">
                      {(
                        [
                          ["all", tr("全部", "All")],
                          ["negative", tr("彩色负片", "Negative")],
                          ["slide", tr("反转片", "Slide")],
                          ["cine", tr("电影卷", "Cine")],
                        ] as const
                      ).map(([k, label]) => (
                        <button
                          key={k}
                          onClick={() => setStockFilter(k)}
                          className={`rounded-full px-2.5 py-0.5 text-[11px] transition ${
                            stockFilter === k ? "bg-white text-darkroom-ink" : "bg-white/[0.06] text-white/60 hover:text-white"
                          }`}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                    <div className="grid grid-cols-2 gap-1" onMouseLeave={() => setHoverStock(null)}>
                      {filteredStocks.map((s) => {
                        const on = activeStockId === s.value;
                        const tone = toneFor(s.value);
                        return (
                          <button
                            key={s.value}
                            onMouseEnter={() => {
                              preloadLut(lutUrlFor(s.value)).catch(() => {});
                              setHoverStock(s.value);
                              setEngaged(true);
                            }}
                            onClick={() => chooseStock(s.value)}
                            className={`flex items-center gap-2 rounded-lg px-2 py-1.5 text-left text-[11.5px] transition ${
                              on ? "bg-darkroom-warm/15 text-darkroom-warm-soft ring-1 ring-darkroom-warm/60" : "text-white/75 hover:bg-white/[0.07] hover:text-white"
                            }`}
                          >
                            <span className="h-3 w-3 shrink-0 rounded-full" style={{ background: `linear-gradient(135deg, ${tone[0]}, ${tone[1]} 55%, ${tone[2]})` }} />
                            <span className="truncate">{shortStock(s.label)}</span>
                          </button>
                        );
                      })}
                      {filteredStocks.length === 0 && <div className="col-span-2 py-2 text-center text-[11px] text-white/35">{tr("没有这一类胶片", "No stocks in this family")}</div>}
                    </div>
                  </div>
                )}
              </section>

              {/* 3 · core sliders */}
              <section className="space-y-3 border-t border-white/8 px-4 pb-4 pt-3.5">
                <SectionTitle>{tr("基础调整", "Light & Tone")}</SectionTitle>
                {expCtl && (
                  <Slider
                    label={tr("曝光", "Exposure (EV)")}
                    value={num(expStage, expCtl)}
                    min={expCtl.min ?? -3}
                    max={expCtl.max ?? 3}
                    step={expCtl.step ?? 0.05}
                    def={Number(expCtl.default ?? 0)}
                    onLive={live(filmStage ? "spektrafilm" : "raw_develop", "exposure_ev")}
                    onCommit={commit(filmStage ? "spektrafilm" : "raw_develop", "exposure_ev")}
                  />
                )}
                {contrastCtl && (
                  <Slider
                    label={tr("对比度", "Contrast")}
                    value={num(rawStage, contrastCtl)}
                    min={contrastCtl.min ?? -100}
                    max={contrastCtl.max ?? 100}
                    step={contrastCtl.step ?? 1}
                    def={Number(contrastCtl.default ?? 0)}
                    onLive={live("raw_develop", "contrast")}
                    onCommit={commit("raw_develop", "contrast")}
                  />
                )}
                {filmStage ? (
                  <>
                    {warmCtl && (
                      <Slider
                        label={tr("色温", "Warmth")}
                        value={num(filmStage, warmCtl)}
                        min={warmCtl.min ?? -100}
                        max={warmCtl.max ?? 100}
                        step={warmCtl.step ?? 1}
                        def={Number(warmCtl.default ?? 0)}
                        onLive={live("spektrafilm", "wb_temp_shift")}
                        onCommit={commit("spektrafilm", "wb_temp_shift")}
                      />
                    )}
                    {grainCtl && (
                      <Slider
                        label={tr("胶片颗粒", "Film Grain")}
                        value={num(filmStage, grainCtl)}
                        min={grainCtl.min ?? 0}
                        max={grainCtl.max ?? 2}
                        step={grainCtl.step ?? 0.05}
                        def={Number(grainCtl.default ?? 1)}
                        onLive={live("spektrafilm", "grain")}
                        onCommit={commit("spektrafilm", "grain")}
                      />
                    )}
                    {halCtl && (
                      <Slider
                        label={tr("高光光晕", "Halation")}
                        value={num(filmStage, halCtl)}
                        min={halCtl.min ?? 0}
                        max={halCtl.max ?? 2}
                        step={halCtl.step ?? 0.05}
                        def={Number(halCtl.default ?? 1)}
                        onLive={live("spektrafilm", "halation")}
                        onCommit={commit("spektrafilm", "halation")}
                      />
                    )}
                  </>
                ) : (
                  <p className="text-[11px] text-white/45">{tr("选择胶片后可调色温、颗粒与光晕。", "Choose a film stock to adjust warmth, grain, and halation.")}</p>
                )}
              </section>

              {/* 4 · accordions */}
              <Accordion title={tr("裁剪与旋转", "Crop & Rotate")} tag={geoTag}>
                <div className="grid grid-cols-4 gap-1.5">
                  <button
                    type="button"
                    onClick={() => updateGeometry({ rotate_deg: String((geoRotate - 90 + 360) % 360) }, true)}
                    className="inline-flex items-center justify-center gap-1 rounded-lg bg-white/[0.06] py-1.5 text-xs text-white/80 transition hover:bg-white/12 hover:text-white active:scale-[0.98]"
                    title={tr("逆时针旋转 90°", "Rotate 90° left")}
                  >
                    <RotateCcw className="h-3.5 w-3.5" />
                    <span className="text-[11px]">-90°</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => updateGeometry({ rotate_deg: String((geoRotate + 90) % 360) }, true)}
                    className="inline-flex items-center justify-center gap-1 rounded-lg bg-white/[0.06] py-1.5 text-xs text-white/80 transition hover:bg-white/12 hover:text-white active:scale-[0.98]"
                    title={tr("顺时针旋转 90°", "Rotate 90° right")}
                  >
                    <RotateCw className="h-3.5 w-3.5" />
                    <span className="text-[11px]">+90°</span>
                  </button>
                  <button
                    type="button"
                    aria-pressed={geoFlipH}
                    onClick={() => updateGeometry({ flip_h: !geoFlipH }, true)}
                    className={`inline-flex items-center justify-center gap-1 rounded-lg py-1.5 text-xs transition active:scale-[0.98] ${
                      geoFlipH ? "bg-darkroom-warm/15 text-darkroom-warm-soft ring-1 ring-darkroom-warm/60" : "bg-white/[0.06] text-white/80 hover:bg-white/12 hover:text-white"
                    }`}
                    title={tr("水平翻转", "Flip horizontal")}
                  >
                    <FlipHorizontal2 className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    aria-pressed={geoFlipV}
                    onClick={() => updateGeometry({ flip_v: !geoFlipV }, true)}
                    className={`inline-flex items-center justify-center gap-1 rounded-lg py-1.5 text-xs transition active:scale-[0.98] ${
                      geoFlipV ? "bg-darkroom-warm/15 text-darkroom-warm-soft ring-1 ring-darkroom-warm/60" : "bg-white/[0.06] text-white/80 hover:bg-white/12 hover:text-white"
                    }`}
                    title={tr("垂直翻转", "Flip vertical")}
                  >
                    <FlipVertical2 className="h-3.5 w-3.5" />
                  </button>
                </div>

                <Slider
                  label={tr("水平校正 (°)", "Straighten (°)")}
                  value={geoStraighten}
                  min={-45}
                  max={45}
                  step={0.5}
                  def={0}
                  onLive={(v) => updateGeometry({ straighten: v }, false)}
                  onCommit={(v) => (v === undefined ? commitGeometry() : updateGeometry({ straighten: v }, true))}
                />

                <div className="space-y-1.5">
                  <div className="flex items-center justify-between">
                    <span className="text-[11.5px] text-white/75">{tr("裁剪比例", "Aspect Ratio")}</span>
                    {geoCropped && (
                      <button
                        type="button"
                        onClick={() => updateGeometry({ crop_x: 0, crop_y: 0, crop_w: 1, crop_h: 1 }, true)}
                        className="rounded-lg px-1.5 py-0.5 text-[11px] text-darkroom-warm-soft transition hover:bg-white/10"
                      >
                        {tr("还原裁剪", "Reset crop")}
                      </button>
                    )}
                  </div>
                  <div className="grid grid-cols-3 gap-1">
                    {CROP_PRESETS.map((p) => (
                      <button
                        key={p.id}
                        type="button"
                        onClick={() => applyCropPreset(p.ar)}
                        className={`rounded-lg px-2 py-1.5 text-xs transition ${
                          activeCropPreset === p.id
                            ? "bg-darkroom-warm/15 text-darkroom-warm-soft ring-1 ring-darkroom-warm/60"
                            : "bg-white/[0.05] text-white/75 hover:bg-white/10 hover:text-white"
                        }`}
                      >
                        {tr(p.zh, p.en)}
                      </button>
                    ))}
                  </div>
                </div>

                {geoCropW < 0.999 && (
                  <Slider
                    label={tr("水平构图位置", "Horizontal Offset")}
                    value={geoCropX}
                    min={0}
                    max={Math.max(0.005, Number((1 - geoCropW).toFixed(4)))}
                    step={0.005}
                    def={Number(((1 - geoCropW) / 2).toFixed(4))}
                    onLive={(v) => updateGeometry({ crop_x: v }, false)}
                    onCommit={(v) => (v === undefined ? commitGeometry() : updateGeometry({ crop_x: v }, true))}
                  />
                )}
                {geoCropH < 0.999 && (
                  <Slider
                    label={tr("垂直构图位置", "Vertical Offset")}
                    value={geoCropY}
                    min={0}
                    max={Math.max(0.005, Number((1 - geoCropH).toFixed(4)))}
                    step={0.005}
                    def={Number(((1 - geoCropH) / 2).toFixed(4))}
                    onLive={(v) => updateGeometry({ crop_y: v }, false)}
                    onCommit={(v) => (v === undefined ? commitGeometry() : updateGeometry({ crop_y: v }, true))}
                  />
                )}
              </Accordion>

              <Accordion title={tr("相纸与边框", "Paper & Frame")} tag={paperFrameTag}>
                {paperCtl && filmStage ? (
                  <ControlRow c={paperCtl} value={filmStage.params.print_paper} onLive={live("spektrafilm", "print_paper")} onCommit={commit("spektrafilm", "print_paper")} />
                ) : null}
                <div className="space-y-1.5">
                  <span className="text-[11.5px] text-white/75">{tr("边框样式", "Frame")}</span>
                  <div className="grid grid-cols-3 gap-1">
                    {frameStyles.map((f) => (
                      <button
                        key={f.value || "none"}
                        onClick={() =>
                          f.value
                            ? editStage("film_frame", { enabled: true, params: { style: f.value } }, true)
                            : editStage("film_frame", { enabled: false }, true)
                        }
                        className={`truncate rounded-lg px-1.5 py-1.5 text-[11px] transition ${
                          frameStyle === f.value ? "bg-darkroom-warm/15 text-darkroom-warm-soft ring-1 ring-darkroom-warm/60" : "bg-white/[0.05] text-white/70 hover:bg-white/10"
                        }`}
                      >
                        {tr(f.zh, f.en)}
                      </button>
                    ))}
                  </div>
                </div>
                {frameStage?.enabled &&
                  (specOf("film_frame")?.controls ?? [])
                    .filter((c) => c.key !== "style" && (c.key !== "square" || frameStyle === "polaroid_classic") && (c.key !== "theme" || frameStyle === "minimal_exif_bar"))
                    .map((c) => (
                      <ControlRow key={c.key} c={c} value={frameStage.params[c.key]} onLive={live("film_frame", c.key)} onCommit={commit("film_frame", c.key)} />
                    ))}
              </Accordion>

              <Accordion title={tr("自定义 .cube LUT", "Custom .cube LUT")} tag={lutName ?? tr("无", "None")}>
                <select
                  value={lutId}
                  onChange={(e) =>
                    e.target.value
                      ? editStage("cube_lut", { enabled: true, params: { lut_id: e.target.value } }, true)
                      : editStage("cube_lut", { enabled: false, params: { lut_id: "" } }, true)
                  }
                  className={SELECT_CLS}
                >
                  <option value="">{tr("无", "None")}</option>
                  {catalog.luts.map((l) => (
                    <option key={l.id} value={l.id}>
                      {l.name}
                    </option>
                  ))}
                </select>
                {lutId && ctl("cube_lut", "intensity") && (
                  <ControlRow c={ctl("cube_lut", "intensity")!} value={lutStage?.params.intensity} onLive={live("cube_lut", "intensity")} onCommit={commit("cube_lut", "intensity")} />
                )}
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
                  className="mora-mutate inline-flex w-full items-center justify-center gap-1.5 rounded-lg border border-dashed border-white/20 py-2 text-[11.5px] text-white/70 hover:bg-white/5"
                >
                  <Upload className="h-3.5 w-3.5" /> {tr("上传 .cube", "Upload .cube")}
                </button>
              </Accordion>

              <Accordion title={tr("专业光学与暗房工具", "Pro Optics & Lab")} tag={changedCount ? tr(`${changedCount} 项调整`, `${changedCount} changed`) : tr("默认", "Default")}>
                <div className="text-[11px] font-medium text-white/55">{tr("RAW 显影", "RAW Develop")}</div>
                {proRaw.map((c) => (
                  <ControlRow key={c.key} c={c} value={rawStage?.params[c.key]} onLive={live("raw_develop", c.key)} onCommit={commit("raw_develop", c.key)} />
                ))}
                {filmStage && (
                  <>
                    <div className="pt-1 text-[11px] font-medium text-white/55">{tr("胶片与放大机", "Film & Enlarger")}</div>
                    {proFilm.map((c) => (
                      <ControlRow key={c.key} c={c} value={filmStage.params[c.key]} onLive={live("spektrafilm", c.key)} onCommit={commit("spektrafilm", c.key)} />
                    ))}
                  </>
                )}
                {customSpecs.map((cs) => {
                  const st = stages.find((s) => s.plugin === cs.id);
                  return (
                    <div key={cs.id} className="space-y-3 rounded-xl bg-white/[0.03] p-3">
                      <div className="flex items-center justify-between gap-2">
                        <div className="min-w-0">
                          <div className="truncate text-[11.5px] font-medium">{cs.name}</div>
                          {cs.description && <div className="truncate text-[11px] text-white/40">{cs.description}</div>}
                        </div>
                        <Toggle on={!!st?.enabled} onClick={() => editStage(cs.id, { enabled: !st?.enabled, params: { ...defaultParams(cs), ...(st?.params ?? {}) } }, true)} />
                      </div>
                      {st?.enabled &&
                        cs.controls.map((c) => <ControlRow key={c.key} c={c} value={st.params[c.key]} onLive={live(cs.id, c.key)} onCommit={commit(cs.id, c.key)} />)}
                    </div>
                  );
                })}
                <div className="grid grid-cols-2 gap-1.5 border-t border-white/8 pt-3">
                  <ToolBtn busy={busy === "test_strip"} disabled={!onlineGpu} onClick={() => showSheet("test_strip")}>
                    <SunMedium className="h-3.5 w-3.5" /> {tr("试条 ±1 EV", "Test Strip ±1 EV")}
                  </ToolBtn>
                  <ToolBtn mutate busy={busy === "contact"} disabled={!onlineGpu} onClick={() => showSheet("contact")}>
                    <LayoutGrid className="h-3.5 w-3.5" /> {tr("全胶片印样", "All-Stock Sheet")}
                  </ToolBtn>
                  <ToolBtn mutate busy={busy === "cube"} disabled={!onlineGpu || !hasEdits} onClick={bakeCube}>
                    <Download className="h-3.5 w-3.5" /> {tr("导出 .cube", "Bake .cube")}
                  </ToolBtn>
                </div>
              </Accordion>
            </div>

            {/* 5 · sticky footer */}
            <div ref={menu === "more" || menu === "export" ? menuRef : undefined} className="relative flex items-center gap-2 border-t border-white/8 bg-darkroom-panel p-3">
              <button
                disabled={busy === "vc" || !stack || !hasEdits}
                onClick={saveVirtualCopy}
                title={hasEdits ? undefined : tr("先选择胶片或做一处调整", "Pick a film or make an adjustment first")}
                className="mora-mutate inline-flex flex-1 items-center justify-center gap-1.5 rounded-xl bg-darkroom-warm py-2.5 text-xs font-semibold text-darkroom-ink transition hover:bg-darkroom-warm-soft active:scale-[0.98] disabled:opacity-40"
              >
                <Save className="h-3.5 w-3.5" />
                {busy === "vc" ? tr("正在保存…", "Saving…") : tr("保存为虚拟副本", "Save Copy")}
              </button>
              <button
                disabled={busy === "export" || !onlineGpu}
                onClick={() => setMenu((m) => (m === "export" ? null : "export"))}
                title={onlineGpu ? undefined : tr("需要在线 GPU 节点", "Needs an online GPU node")}
                className={`inline-flex items-center justify-center gap-1.5 rounded-xl px-3.5 py-2.5 text-xs font-medium transition active:scale-[0.98] disabled:opacity-40 ${
                  menu === "export" ? "bg-white/20 text-white" : "bg-white/[0.08] text-white/90 hover:bg-white/[0.14]"
                }`}
              >
                <Download className="h-3.5 w-3.5" />
                {busy === "export" ? tr("显影中…", "Developing…") : tr("导出", "Export")}
              </button>
              <button
                onClick={() => setMenu((m) => (m === "more" ? null : "more"))}
                className="relative z-40 rounded-xl bg-white/[0.08] p-2.5 text-white/75 transition hover:bg-white/[0.14] hover:text-white"
                title={tr("更多", "More")}
              >
                <Ellipsis className="h-4 w-4" />
              </button>
              {menu === "export" && (
                <div className="mora-popover absolute bottom-full right-3 z-50 mb-1.5 w-72 space-y-3 rounded-xl border border-white/10 bg-darkroom-elevated p-3 text-xs text-white shadow-2xl">
                  <div className="font-medium text-white">{tr("导出选项", "Export Options")}</div>
                  <div className="space-y-1.5">
                    <div className="text-[11px] text-white/55">{tr("尺寸", "Size")}</div>
                    <div className="grid grid-cols-3 gap-1">
                      {(
                        [
                          [0, tr("原尺寸", "Full")],
                          [4096, "4096 px"],
                          [2048, "2048 px"],
                        ] as const
                      ).map(([dim, label]) => (
                        <button
                          key={dim}
                          type="button"
                          onClick={() => setExportMaxDim(dim)}
                          className={`rounded-lg py-1.5 text-xs transition ${
                            exportMaxDim === dim
                              ? "bg-darkroom-warm/15 text-darkroom-warm-soft ring-1 ring-darkroom-warm/60"
                              : "bg-white/[0.06] text-white/75 hover:bg-white/12 hover:text-white"
                          }`}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                  </div>
                  <div className="space-y-1.5">
                    <div className="text-[11px] text-white/55">{tr("格式", "Format")}</div>
                    <div className="grid grid-cols-3 gap-1">
                      {(
                        [
                          ["jpeg", "JPEG"],
                          ["webp", "WebP"],
                          ["png", "PNG"],
                        ] as const
                      ).map(([fmt, label]) => (
                        <button
                          key={fmt}
                          type="button"
                          onClick={() => setExportFormat(fmt)}
                          className={`rounded-lg py-1.5 text-xs transition ${
                            exportFormat === fmt
                              ? "bg-darkroom-warm/15 text-darkroom-warm-soft ring-1 ring-darkroom-warm/60"
                              : "bg-white/[0.06] text-white/75 hover:bg-white/12 hover:text-white"
                          }`}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                  </div>
                  {exportFormat !== "png" && (
                    <div className="space-y-1">
                      <div className="flex items-center justify-between text-[11px]">
                        <span className="text-white/55">{tr("画质", "Quality")}</span>
                        <span className="font-mono tabular-nums text-darkroom-warm-soft">{exportQuality}</span>
                      </div>
                      <input
                        type="range"
                        min={75}
                        max={100}
                        step={1}
                        value={exportQuality}
                        onChange={(e) => setExportQuality(Number(e.target.value))}
                        className="mora-range w-full"
                      />
                    </div>
                  )}
                  <button
                    type="button"
                    disabled={busy === "export"}
                    onClick={exportImage}
                    className="inline-flex w-full items-center justify-center gap-1.5 rounded-lg bg-darkroom-warm py-2 text-xs font-semibold text-darkroom-ink transition hover:bg-darkroom-warm-soft active:scale-[0.98] disabled:opacity-45"
                  >
                    <Download className="h-3.5 w-3.5" />
                    {busy === "export" ? tr("显影中…", "Developing…") : tr("开始导出", "Export")}
                  </button>
                </div>
              )}
              {menu === "more" && (
                <div className="mora-popover absolute bottom-full right-3 z-50 mb-1.5 min-w-[220px] rounded-xl border border-white/10 bg-darkroom-elevated p-1 text-xs shadow-2xl">
                  <button onClick={copyRecipe} className={menuItem}>
                    <Copy className="h-3.5 w-3.5 text-white/45" />
                    <span className="flex-1">{tr("复制配方", "Copy Recipe")}</span>
                    <span className="text-[11px] text-white/35">⌘C</span>
                  </button>
                  {clip && (
                    <button onClick={pasteRecipe} className={`mora-mutate ${menuItem}`}>
                      <ClipboardPaste className="h-3.5 w-3.5 text-white/45" />
                      <span className="flex-1 truncate">{tr(`粘贴配方 · ${clip.label}`, `Paste Recipe · ${clip.label}`)}</span>
                      <span className="text-[11px] text-white/35">⌘V</span>
                    </button>
                  )}
                  <button
                    onClick={() => {
                      setMenu(null);
                      const url = recipeLink(layer.id, stages);
                      navigator.clipboard
                        ?.writeText(url)
                        .then(() => onToast(tr("已复制配方链接", "Recipe link copied")))
                        .catch(() => onToast(url));
                    }}
                    className={menuItem}
                  >
                    <Link2 className="h-3.5 w-3.5 text-white/45" />
                    <span className="flex-1">{tr("复制配方链接", "Copy Recipe Link")}</span>
                  </button>
                </div>
              )}
            </div>
          </aside>
        )}
          </div>
        )}
      </div>

      {shownSheet && (
        <div data-state={sheetPresence.state} className="mora-backdrop fixed inset-0 z-[60] flex flex-col bg-black/90 p-6 backdrop-blur" onClick={() => setSheet(null)}>
          <div className="mb-3 flex items-center justify-between text-xs" onClick={(e) => e.stopPropagation()}>
            <span className="font-semibold">{shownSheet.title}</span>
            <div className="flex gap-2">
              <button
                onClick={() => downloadBlob(shownSheet.blob, `${currentName}_${shownSheet.title.split(" ")[0].toLowerCase()}.webp`)}
                className="rounded-lg bg-white/10 px-3 py-1.5 hover:bg-white/20"
              >
                {tr("下载", "Download")}
              </button>
              <button onClick={() => setSheet(null)} className="rounded-lg bg-white/10 p-1.5 hover:bg-white/20">
                <X className="h-4 w-4" />
              </button>
            </div>
          </div>
          <div className="flex min-h-0 flex-1 items-center justify-center">
            <img src={shownSheet.url} alt={shownSheet.title} className="max-h-full max-w-full object-contain" onClick={(e) => e.stopPropagation()} />
          </div>
        </div>
      )}
    </div>
  );
}

function StockCard({
  name,
  vibe,
  tone,
  active,
  onHover,
  onClick,
}: {
  name: string;
  vibe: string;
  tone: string[];
  active: boolean;
  onHover: () => void;
  onClick: () => void;
}) {
  return (
    <button
      onMouseEnter={onHover}
      onClick={onClick}
      className={`rounded-xl border p-2 text-left transition ${
        active ? "border-darkroom-warm/70 bg-darkroom-warm/12" : "border-white/8 bg-white/[0.03] hover:border-white/20 hover:bg-white/[0.06]"
      }`}
    >
      <div className="mb-1.5 flex h-1.5 overflow-hidden rounded-full">
        {tone.map((c, i) => (
          <span key={i} className="flex-1" style={{ background: c }} />
        ))}
      </div>
      <div className="flex items-center gap-1 truncate text-[12px] font-medium">
        <span className="truncate">{name}</span>
        {active && <Check className="h-3 w-3 shrink-0 text-darkroom-warm" />}
      </div>
      <div className="truncate text-[11px] text-white/45">{vibe}</div>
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
  children: ReactNode;
  onClick: () => void;
  busy?: boolean;
  disabled?: boolean;
  mutate?: boolean;
}) {
  return (
    <button
      disabled={busy || disabled}
      onClick={onClick}
      className={`${mutate ? "mora-mutate " : ""}inline-flex items-center justify-center gap-1.5 rounded-lg bg-white/[0.05] px-2 py-2 text-xs text-white/80 transition hover:bg-white/12 disabled:opacity-35 ${busy ? "animate-pulse" : ""}`}
    >
      {children}
    </button>
  );
}

function CompareLabel({ left, text, accent }: { left: string; text: string; accent?: boolean }) {
  return (
    <div
      className={`pointer-events-none absolute bottom-3 z-10 ml-3 whitespace-nowrap rounded-full px-2.5 py-0.5 text-[11px] font-medium backdrop-blur ${
        accent ? "bg-darkroom-warm/85 text-darkroom-ink" : "bg-black/60"
      }`}
      style={{ left }}
    >
      {text}
    </div>
  );
}
