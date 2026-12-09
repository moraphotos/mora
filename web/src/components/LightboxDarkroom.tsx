import { useCallback, useEffect, useState } from "react";
import {
  Archive,
  ChevronLeft,
  ChevronRight,
  Download,
  Film,
  Heart,
  Info,
  MapPin,
  RotateCcw,
  Save,
  Share2,
  SlidersHorizontal,
  Star,
  Tag,
  Trash2,
  X,
} from "lucide-react";
import {
  Album,
  Asset,
  AssetDetection,
  ComputeNodeStatus,
  PluginRecord,
  Recipe,
  formatCamera,
} from "../types";

interface LightboxDarkroomProps {
  asset: Asset;
  assetList: Asset[];
  albums: Album[];
  activeUserId: string;
  darkroomPlugin: PluginRecord | null;
  onlineGpu: ComputeNodeStatus | null;
  onClose: () => void;
  onSelectAsset: (next: Asset) => void;
  onAssetUpdated: (updated: Asset) => void;
  onTrashOrRestore: (asset: Asset) => Promise<void>;
  onJumpToEntity: (entityId: string) => void;
  onToast: (msg: string) => void;
}

const QUICK_FILM_LOOKS = [
  { label: "Portra 400", stock: "kodak_portra_400", paper: "kodak_endura_premier", halation: 1.0 },
  { label: "Portra 800", stock: "kodak_portra_800", paper: "kodak_portra_endura", halation: 1.3 },
  { label: "Gold 200", stock: "kodak_gold_200", paper: "kodak_endura_premier", ev: 0.2, halation: 1.1 },
  { label: "Ektar 100", stock: "kodak_ektar_100", paper: "kodak_endura_premier", halation: 0.8 },
  { label: "Vision3 500T", stock: "kodak_vision3_500t", paper: "kodak_2383", halation: 1.8 },
  { label: "Pro 400H", stock: "fujifilm_pro_400h", paper: "fujifilm_crystal_archive_typeii", halation: 0.9 },
  { label: "Velvia 100", stock: "fujifilm_velvia_100", paper: "direct_scan", halation: 0.7 },
  { label: "Kodachrome 64", stock: "kodak_kodachrome_64", paper: "direct_scan", halation: 0.8 },
];

export function LightboxDarkroom({
  asset,
  assetList,
  albums,
  activeUserId,
  darkroomPlugin,
  onlineGpu,
  onClose,
  onSelectAsset,
  onAssetUpdated,
  onTrashOrRestore,
  onJumpToEntity,
  onToast,
}: LightboxDarkroomProps) {
  const [sidebarMode, setSidebarMode] = useState<"darkroom" | "info">("darkroom");
  const [darkroomParams, setDarkroomParams] = useState<Record<string, unknown>>({});
  const [recipes, setRecipes] = useState<Recipe[]>([]);
  const [detections, setDetections] = useState<AssetDetection[]>([]);
  const [renderedUrl, setRenderedUrl] = useState<string | null>(null);
  const [rendering, setRendering] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [compareMode, setCompareMode] = useState<"film" | "split" | "original">("film");
  const [splitPercent, setSplitPercent] = useState<number>(50);
  const [renderMeta, setRenderMeta] = useState<{ device: string; ms: string; cache: string } | null>(
    null
  );

  // Info metadata editors
  const [captionDraft, setCaptionDraft] = useState(asset.caption);
  const [newTag, setNewTag] = useState("");
  const [selectedAlbumId, setSelectedAlbumId] = useState("");

  const currentIndex = assetList.findIndex((a) => a.id === asset.id);
  const hasPrev = currentIndex > 0;
  const hasNext = currentIndex >= 0 && currentIndex < assetList.length - 1;

  const goPrev = useCallback(() => {
    if (hasPrev) onSelectAsset(assetList[currentIndex - 1]);
  }, [hasPrev, assetList, currentIndex, onSelectAsset]);

  const goNext = useCallback(() => {
    if (hasNext) onSelectAsset(assetList[currentIndex + 1]);
  }, [hasNext, assetList, currentIndex, onSelectAsset]);

  // Reset per-asset state on navigation
  useEffect(() => {
    setCaptionDraft(asset.caption);
    setRenderMeta(null);
    setCompareMode("film");
    setRenderedUrl((prev) => {
      if (prev) URL.revokeObjectURL(prev);
      return null;
    });

    fetch(`/api/v1/assets/${asset.id}/recipes`)
      .then((r) => r.json())
      .then((recs: Recipe[]) => {
        setRecipes(recs);
        const active = recs.find((r) => r.is_active) ?? recs[0];
        if (active?.nodes[0]?.params) {
          setDarkroomParams(active.nodes[0].params);
        }
      })
      .catch(() => setRecipes([]));

    fetch(`/api/v1/assets/${asset.id}/detections`)
      .then((r) => r.json())
      .then(setDetections)
      .catch(() => setDetections([]));
  }, [asset.id, asset.caption]);

  // Seed default plugin params once
  useEffect(() => {
    if (!darkroomPlugin?.ui_schema?.controls) return;
    setDarkroomParams((prev) => {
      if (Object.keys(prev).length > 0) return prev;
      const d: Record<string, unknown> = {};
      for (const c of darkroomPlugin.ui_schema?.controls ?? []) {
        d[c.key] = c.default ?? "";
      }
      return d;
    });
  }, [darkroomPlugin]);

  // Keyboard shortcuts
  useEffect(() => {
    function onKeyDown(e: KeyboardEvent) {
      const target = e.target as HTMLElement | null;
      if (target && ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)) return;
      if (e.key === "Escape") onClose();
      else if (e.key === "ArrowLeft") goPrev();
      else if (e.key === "ArrowRight") goNext();
      else if (e.key.toLowerCase() === "d") setSidebarMode("darkroom");
      else if (e.key.toLowerCase() === "i") setSidebarMode("info");
      else if (e.key === " " && renderedUrl) {
        e.preventDefault();
        setCompareMode((m) => (m === "original" ? "film" : "original"));
      }
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onClose, goPrev, goNext, renderedUrl]);

  async function renderFilm(paramsOverride?: Record<string, unknown>) {
    const params = paramsOverride ?? darkroomParams;
    setRendering(true);
    try {
      const resp = await fetch(`/api/v1/assets/${asset.id}/darkroom/preview`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ params, max_edge: 1200, format: "webp" }),
      });
      if (!resp.ok) {
        const err = await resp.json().catch(() => ({ error: resp.statusText }));
        onToast(`Darkroom render error: ${err.error ?? resp.statusText}`);
        return;
      }
      const device = resp.headers.get("x-mora-compute-device") ?? "GPU";
      const ms = resp.headers.get("x-mora-elapsed-ms") ?? "?";
      const cache = resp.headers.get("x-mora-cache") ?? "MISS";
      const blob = await resp.blob();
      const nextUrl = URL.createObjectURL(blob);
      setRenderedUrl((prev) => {
        if (prev) URL.revokeObjectURL(prev);
        return nextUrl;
      });
      setRenderMeta({ device, ms, cache });
      setCompareMode((m) => (m === "original" ? "split" : m));
    } finally {
      setRendering(false);
    }
  }

  async function exportFullResFilm() {
    setExporting(true);
    try {
      const resp = await fetch(`/api/v1/assets/${asset.id}/darkroom/preview`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ params: darkroomParams, max_edge: 3200, format: "jpeg" }),
      });
      if (!resp.ok) {
        onToast("Full-res export failed");
        return;
      }
      const blob = await resp.blob();
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      const base = (asset.rel_path.split("/").pop() ?? "photo").replace(/\.[^.]+$/, "");
      a.href = url;
      a.download = `${base}_${String(darkroomParams.film_stock ?? "mora_film")}.jpg`;
      a.click();
      URL.revokeObjectURL(url);
      onToast("Downloaded full-resolution optical film JPEG");
    } finally {
      setExporting(false);
    }
  }

  async function saveRecipe() {
    if (!darkroomPlugin || !activeUserId) return;
    const stock = String(darkroomParams.film_stock ?? "film");
    const paper = String(darkroomParams.print_paper ?? "print");
    const name = `${stock} · ${paper}`;
    const res = await fetch(`/api/v1/assets/${asset.id}/recipes`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        name,
        created_by_user_id: activeUserId,
        is_active: true,
        nodes: [
          {
            id: "n1",
            plugin_id: darkroomPlugin.id,
            plugin_version: darkroomPlugin.version,
            enabled: true,
            params: darkroomParams,
          },
        ],
      }),
    });
    if (res.ok) {
      onToast(`Saved non-destructive recipe "${name}"`);
      const recs: Recipe[] = await fetch(`/api/v1/assets/${asset.id}/recipes`).then((r) =>
        r.json()
      );
      setRecipes(recs);
      onAssetUpdated({ ...asset, has_recipe: true });
    }
  }

  async function patchMetadata(patch: Record<string, unknown>, message?: string) {
    if (!activeUserId) return;
    const res = await fetch(`/api/v1/assets/${asset.id}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ actor_user_id: activeUserId, ...patch }),
    });
    if (res.ok) {
      const updated: Asset = await res.json();
      onAssetUpdated(updated);
      if (message) onToast(message);
    }
  }

  async function addTag() {
    const clean = newTag.trim().replace(/^#/, "").toLowerCase();
    if (!clean) return;
    const nextTags = Array.from(new Set([...asset.tags, clean]));
    setNewTag("");
    await patchMetadata({ tags: nextTags }, `Added #${clean}`);
  }

  async function removeTag(tag: string) {
    const nextTags = asset.tags.filter((t) => t !== tag);
    await patchMetadata({ tags: nextTags });
  }

  async function addToSelectedAlbum() {
    if (!selectedAlbumId) return;
    const res = await fetch(`/api/v1/albums/${selectedAlbumId}/assets`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ asset_ids: [asset.id] }),
    });
    if (res.ok) {
      const alb = albums.find((a) => a.id === selectedAlbumId);
      onToast(`Added to album "${alb?.title ?? selectedAlbumId}"`);
    }
  }

  async function createQuickShareLink() {
    if (!activeUserId) return;
    const filename = asset.rel_path.split("/").pop() ?? "Shared Photo";
    const res = await fetch("/api/v1/share-links", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        title: filename,
        asset_id: asset.id,
        allow_download: true,
        expires_in_days: 14,
        created_by_user_id: activeUserId,
      }),
    });
    if (res.ok) {
      const link = await res.json();
      const shareUrl = `${window.location.origin}/share/${link.token}`;
      navigator.clipboard?.writeText(shareUrl).catch(() => {});
      onToast(`Public share link copied: ${shareUrl}`);
    }
  }

  const originalProxyUrl = `/api/v1/assets/${asset.id}/thumb?size=1440`;

  return (
    <div className="fixed inset-0 z-50 flex flex-col bg-[#0B0D14] text-white lg:flex-row">
      {/* Main Studio Stage */}
      <div className="relative flex flex-1 flex-col overflow-hidden">
        {/* Top Lightbox Controls */}
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-white/10 px-4 py-2.5 text-xs">
          <div className="flex items-center gap-3">
            <button
              onClick={onClose}
              className="inline-flex items-center gap-1 rounded-lg bg-white/10 px-2.5 py-1.5 font-medium hover:bg-white/20"
            >
              <X className="h-3.5 w-3.5" />
              Close
            </button>
            <div className="min-w-0">
              <div className="truncate font-medium">{asset.rel_path}</div>
              <div className="truncate text-[11px] text-white/50">
                {[
                  formatCamera(asset),
                  asset.exif?.lens,
                  asset.exif?.focal_length,
                  asset.exif?.aperture,
                  asset.exif?.shutter,
                  asset.exif?.iso ? `ISO ${asset.exif.iso}` : null,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </div>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            {renderedUrl && (
              <div className="flex rounded-lg bg-white/10 p-0.5 text-[11px]">
                {(["original", "split", "film"] as const).map((m) => (
                  <button
                    key={m}
                    onClick={() => setCompareMode(m)}
                    className={`rounded-md px-2.5 py-1 capitalize transition ${
                      compareMode === m
                        ? "bg-[#8266FA] font-medium text-white"
                        : "text-white/70 hover:text-white"
                    }`}
                  >
                    {m === "split" ? "Split Wipe" : m === "film" ? "SpektraFilm" : "Original"}
                  </button>
                ))}
              </div>
            )}

            <button
              onClick={() => patchMetadata({ is_favorite: !asset.is_favorite })}
              title="Favorite (F)"
              className={`rounded-lg p-2 transition ${
                asset.is_favorite
                  ? "bg-[#FF6B63]/20 text-[#FF6B63]"
                  : "bg-white/8 text-white/75 hover:bg-white/16"
              }`}
            >
              <Heart className="h-4 w-4" fill={asset.is_favorite ? "currentColor" : "none"} />
            </button>

            <button
              onClick={createQuickShareLink}
              title="Create Public Share Link"
              className="rounded-lg bg-white/8 p-2 text-white/75 hover:bg-white/16 hover:text-white"
            >
              <Share2 className="h-4 w-4" />
            </button>

            <a
              href={`/api/v1/assets/${asset.id}/original`}
              download={asset.rel_path.split("/").pop()}
              title="Download Original"
              className="rounded-lg bg-white/8 p-2 text-white/75 hover:bg-white/16 hover:text-white"
            >
              <Download className="h-4 w-4" />
            </a>

            <button
              onClick={() =>
                patchMetadata(
                  { is_archived: !asset.is_archived },
                  asset.is_archived ? "Unarchived" : "Moved to Archive"
                )
              }
              title={asset.is_archived ? "Unarchive" : "Archive"}
              className="rounded-lg bg-white/8 p-2 text-white/75 hover:bg-white/16 hover:text-white"
            >
              <Archive className="h-4 w-4" />
            </button>

            <button
              onClick={() => onTrashOrRestore(asset)}
              className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 font-medium ${
                asset.trashed_at
                  ? "bg-emerald-500/20 text-emerald-300 hover:bg-emerald-500/30"
                  : "bg-[#FF6B63]/20 text-[#FF948E] hover:bg-[#FF6B63]/30"
              }`}
            >
              {asset.trashed_at ? (
                <>
                  <RotateCcw className="h-3.5 w-3.5" /> Restore
                </>
              ) : (
                <>
                  <Trash2 className="h-3.5 w-3.5" /> Shared Trash
                </>
              )}
            </button>
          </div>
        </div>

        {/* Image Stage with Prev/Next Arrows & Interactive Split-Screen Wipe */}
        <div className="relative flex flex-1 items-center justify-center overflow-hidden p-4 select-none">
          {hasPrev && (
            <button
              onClick={goPrev}
              className="absolute left-3 z-20 rounded-full bg-black/55 p-2.5 text-white/85 backdrop-blur hover:bg-black/80"
              title="Previous (←)"
            >
              <ChevronLeft className="h-5 w-5" />
            </button>
          )}
          {hasNext && (
            <button
              onClick={goNext}
              className="absolute right-3 z-20 rounded-full bg-black/55 p-2.5 text-white/85 backdrop-blur hover:bg-black/80"
              title="Next (→)"
            >
              <ChevronRight className="h-5 w-5" />
            </button>
          )}

          {renderedUrl && compareMode === "split" ? (
            <div className="relative inline-block max-h-full max-w-full overflow-hidden rounded-lg shadow-2xl">
              {/* Film rendered base */}
              <img
                src={renderedUrl}
                alt={asset.rel_path}
                className="block max-h-[calc(100vh-140px)] max-w-full object-contain"
              />
              {/* Clipped original overlay on the left */}
              <img
                src={originalProxyUrl}
                alt="Original"
                className="pointer-events-none absolute inset-0 h-full w-full object-contain"
                style={{ clipPath: `inset(0 ${100 - splitPercent}% 0 0)` }}
              />
              {/* Vertical Split Handle */}
              <div
                className="pointer-events-none absolute inset-y-0 w-0.5 bg-white shadow-[0_0_10px_rgba(0,0,0,0.8)]"
                style={{ left: `${splitPercent}%` }}
              >
                <div className="absolute left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2 rounded-full border border-white/60 bg-black/75 px-2 py-1 text-[10px] font-semibold text-white">
                  ↔
                </div>
              </div>
              <div className="pointer-events-none absolute left-3 top-3 rounded-full bg-black/65 px-2.5 py-0.5 text-[10px] font-medium">
                Original
              </div>
              <div className="pointer-events-none absolute right-3 top-3 rounded-full bg-[#8266FA]/85 px-2.5 py-0.5 text-[10px] font-medium">
                {String(darkroomParams.film_stock ?? "SpektraFilm")}
              </div>
              <input
                type="range"
                min={5}
                max={95}
                value={splitPercent}
                onChange={(e) => setSplitPercent(Number(e.target.value))}
                aria-label="Compare Original vs Optical Film"
                className="absolute inset-0 h-full w-full cursor-ew-resize opacity-0"
              />
            </div>
          ) : (
            <img
              src={
                renderedUrl && compareMode === "film" ? renderedUrl : originalProxyUrl
              }
              alt={asset.rel_path}
              className="max-h-[calc(100vh-140px)] max-w-full rounded-lg object-contain shadow-2xl"
            />
          )}

          {rendering && (
            <div className="absolute inset-0 z-30 flex items-center justify-center bg-black/45 backdrop-blur-[2px]">
              <div className="rounded-xl border border-white/15 bg-[#161926] px-5 py-3 text-xs font-medium">
                Simulating 81-wavelength film emulsion on RTX 3080 Ti…
              </div>
            </div>
          )}

          {renderMeta && compareMode !== "original" && (
            <div className="absolute bottom-3 left-4 rounded-full border border-white/15 bg-black/70 px-3 py-1 text-[11px] text-white/85 backdrop-blur">
              {renderMeta.device} · {renderMeta.ms} ms · {renderMeta.cache}
            </div>
          )}
        </div>
      </div>

      {/* Right Dual-Mode Inspector Sidebar (Optical Darkroom | Info & EXIF & Faces) */}
      <aside className="flex w-full flex-col border-t border-white/10 bg-[#141724] lg:w-[375px] lg:border-l lg:border-t-0">
        {/* Sidebar Mode Switcher */}
        <div className="flex border-b border-white/10 p-2">
          <button
            onClick={() => setSidebarMode("darkroom")}
            className={`flex flex-1 items-center justify-center gap-1.5 rounded-lg py-2 text-xs font-medium transition ${
              sidebarMode === "darkroom"
                ? "bg-white/12 text-white"
                : "text-white/55 hover:text-white"
            }`}
          >
            <SlidersHorizontal className="h-3.5 w-3.5 text-[#FFA563]" />
            Optical Darkroom
          </button>
          <button
            onClick={() => setSidebarMode("info")}
            className={`flex flex-1 items-center justify-center gap-1.5 rounded-lg py-2 text-xs font-medium transition ${
              sidebarMode === "info"
                ? "bg-white/12 text-white"
                : "text-white/55 hover:text-white"
            }`}
          >
            <Info className="h-3.5 w-3.5 text-[#8266FA]" />
            Info, AI &amp; EXIF
          </button>
        </div>

        {/* MODE A: SPEKTRAFILM OPTICAL DARKROOM */}
        {sidebarMode === "darkroom" && (
          <>
            <div className="border-b border-white/10 px-5 py-3.5">
              <div className="flex items-center justify-between">
                <span className="text-xs font-semibold">
                  {darkroomPlugin?.ui_schema?.title ?? "SpektraFilm Darkroom"}
                </span>
                <span className="rounded-full bg-[#8266FA]/25 px-2 py-0.5 text-[10px] font-medium text-[#C9BCFF]">
                  {onlineGpu ? `${onlineGpu.health?.node_name ?? "GPU"} Live` : "GPU Offline"}
                </span>
              </div>
              <div className="mt-2.5 flex flex-wrap gap-1.5">
                {QUICK_FILM_LOOKS.map((look) => {
                  const active = darkroomParams.film_stock === look.stock;
                  return (
                    <button
                      key={look.label}
                      onClick={() => {
                        const next = {
                          ...darkroomParams,
                          film_stock: look.stock,
                          print_paper: look.paper,
                          exposure_ev: look.ev ?? 0.0,
                          halation_amount: look.halation ?? 1.0,
                        };
                        setDarkroomParams(next);
                        renderFilm(next);
                      }}
                      className={`rounded-lg px-2 py-1 text-[11px] font-medium transition ${
                        active
                          ? "bg-[#FFA563] text-[#171826]"
                          : "bg-white/8 text-white/80 hover:bg-white/15"
                      }`}
                    >
                      {look.label}
                    </button>
                  );
                })}
              </div>
            </div>

            <div className="flex-1 space-y-3.5 overflow-y-auto px-5 py-4">
              {(darkroomPlugin?.ui_schema?.controls ?? []).map((ctrl) => (
                <div key={ctrl.key} className="space-y-1">
                  <div className="flex items-center justify-between text-xs">
                    <label className="text-white/80">{ctrl.label}</label>
                    {ctrl.type === "slider" && (
                      <span className="font-mono text-[11px] text-[#FFA563]">
                        {String(darkroomParams[ctrl.key] ?? ctrl.default ?? 0)}
                      </span>
                    )}
                  </div>
                  {ctrl.type === "select" && (
                    <select
                      value={String(darkroomParams[ctrl.key] ?? ctrl.default ?? "")}
                      onChange={(e) =>
                        setDarkroomParams((prev) => ({ ...prev, [ctrl.key]: e.target.value }))
                      }
                      className="w-full rounded-lg border border-white/15 bg-[#0B0D14] px-2.5 py-1.5 text-xs text-white"
                    >
                      {(ctrl.options ?? []).map((opt) => (
                        <option key={opt.value} value={opt.value}>
                          {opt.label}
                        </option>
                      ))}
                    </select>
                  )}
                  {ctrl.type === "slider" && (
                    <input
                      type="range"
                      min={ctrl.min ?? 0}
                      max={ctrl.max ?? 1}
                      step={ctrl.step ?? 0.1}
                      value={Number(darkroomParams[ctrl.key] ?? ctrl.default ?? 0)}
                      onChange={(e) =>
                        setDarkroomParams((prev) => ({
                          ...prev,
                          [ctrl.key]: Number(e.target.value),
                        }))
                      }
                      className="w-full accent-[#8266FA]"
                    />
                  )}
                </div>
              ))}

              {recipes.length > 0 && (
                <div className="border-t border-white/10 pt-3">
                  <div className="text-[10px] font-semibold uppercase tracking-wider text-white/45">
                    Saved Non-Destructive Recipes ({recipes.length})
                  </div>
                  <div className="mt-2 space-y-1.5">
                    {recipes.map((rec) => (
                      <button
                        key={rec.id}
                        onClick={() => {
                          const p = rec.nodes[0]?.params;
                          if (p) {
                            setDarkroomParams(p);
                            renderFilm(p);
                          }
                        }}
                        className="flex w-full items-center justify-between rounded-lg bg-white/6 px-3 py-1.5 text-left text-xs hover:bg-white/12"
                      >
                        <span className="truncate">{rec.name}</span>
                        <Film className="h-3 w-3 shrink-0 text-[#8266FA]" />
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </div>

            <div className="space-y-2 border-t border-white/10 p-4">
              <button
                disabled={rendering || !onlineGpu}
                onClick={() => renderFilm()}
                className="w-full rounded-xl bg-gradient-to-r from-[#FF6B63] via-[#8266FA] to-[#4E60EC] px-4 py-2.5 text-xs font-semibold text-white shadow-sm hover:opacity-95 disabled:opacity-40"
              >
                {rendering ? "Rendering Spectral Emulsion…" : "Render Optical Film Preview"}
              </button>
              <div className="grid grid-cols-2 gap-2">
                <button
                  disabled={!darkroomPlugin}
                  onClick={saveRecipe}
                  className="inline-flex items-center justify-center gap-1.5 rounded-xl border border-white/15 bg-white/6 px-3 py-2 text-xs font-medium hover:bg-white/12 disabled:opacity-40"
                >
                  <Save className="h-3.5 w-3.5" />
                  Save Recipe
                </button>
                <button
                  disabled={exporting || !onlineGpu}
                  onClick={exportFullResFilm}
                  className="inline-flex items-center justify-center gap-1.5 rounded-xl border border-white/15 bg-white/6 px-3 py-2 text-xs font-medium hover:bg-white/12 disabled:opacity-40"
                >
                  <Download className="h-3.5 w-3.5" />
                  {exporting ? "Exporting…" : "Export JPEG"}
                </button>
              </div>
            </div>
          </>
        )}

        {/* MODE B: INFO, EXIF, TAGS, PEOPLE/PETS, OCR & ALBUMS */}
        {sidebarMode === "info" && (
          <div className="flex-1 space-y-5 overflow-y-auto px-5 py-4 text-xs">
            {/* Caption & Rating */}
            <div className="space-y-2">
              <label className="text-[10px] font-semibold uppercase tracking-wider text-white/45">
                Caption &amp; Rating
              </label>
              <textarea
                rows={2}
                value={captionDraft}
                onChange={(e) => setCaptionDraft(e.target.value)}
                onBlur={() => {
                  if (captionDraft !== asset.caption) {
                    patchMetadata({ caption: captionDraft }, "Saved caption");
                  }
                }}
                placeholder="Add a description or memory…"
                className="w-full rounded-lg border border-white/15 bg-[#0B0D14] px-3 py-2 text-xs text-white placeholder-white/30"
              />
              <div className="flex items-center gap-1">
                {[1, 2, 3, 4, 5].map((n) => (
                  <button
                    key={n}
                    onClick={() => patchMetadata({ rating: asset.rating === n ? 0 : n })}
                    className="p-0.5 text-[#FFA563]"
                  >
                    <Star
                      className="h-4 w-4"
                      fill={n <= asset.rating ? "currentColor" : "none"}
                    />
                  </button>
                ))}
                {asset.quality_score !== null && (
                  <span className="ml-auto rounded-full bg-white/8 px-2 py-0.5 text-[10px] text-white/70">
                    AI Clarity {asset.quality_score.toFixed(0)}/100
                  </span>
                )}
              </div>
            </div>

            {/* Detected People & Pets */}
            {detections.length > 0 && (
              <div className="space-y-2">
                <div className="text-[10px] font-semibold uppercase tracking-wider text-white/45">
                  People &amp; Pets Detected ({detections.length})
                </div>
                <div className="flex flex-wrap gap-2">
                  {detections.map((d) => (
                    <button
                      key={d.id}
                      onClick={() => {
                        if (d.entity_id) {
                          onClose();
                          onJumpToEntity(d.entity_id);
                        }
                      }}
                      className="flex items-center gap-2 rounded-full bg-white/8 py-1 pl-1 pr-3 hover:bg-white/16"
                    >
                      <img
                        src={`/api/v1/detections/${d.id}/crop`}
                        alt={d.label}
                        className="h-7 w-7 rounded-full object-cover"
                      />
                      <span className="text-[11px] font-medium">
                        {d.entity_name ??
                          (d.kind === "person" ? "Unnamed Person" : `Unnamed ${d.label}`)}
                      </span>
                    </button>
                  ))}
                </div>
              </div>
            )}

            {/* Tags */}
            <div className="space-y-2">
              <div className="text-[10px] font-semibold uppercase tracking-wider text-white/45">
                Tags (AI + Manual)
              </div>
              <div className="flex flex-wrap gap-1.5">
                {asset.tags.map((t) => (
                  <span
                    key={t}
                    className="inline-flex items-center gap-1 rounded-full bg-white/10 px-2.5 py-0.5 text-[11px]"
                  >
                    <Tag className="h-2.5 w-2.5 text-[#FFA563]" />
                    {t}
                    <button
                      onClick={() => removeTag(t)}
                      className="ml-0.5 text-white/45 hover:text-white"
                    >
                      ×
                    </button>
                  </span>
                ))}
              </div>
              <div className="flex gap-1.5">
                <input
                  value={newTag}
                  onChange={(e) => setNewTag(e.target.value)}
                  onKeyDown={(e) => e.key === "Enter" && addTag()}
                  placeholder="Add tag…"
                  className="flex-1 rounded-lg border border-white/15 bg-[#0B0D14] px-2.5 py-1.5 text-xs"
                />
                <button
                  onClick={addTag}
                  className="rounded-lg bg-white/12 px-3 py-1.5 font-medium hover:bg-white/20"
                >
                  Add
                </button>
              </div>
            </div>

            {/* OCR Text */}
            {asset.ocr_text && (
              <div className="space-y-1">
                <div className="text-[10px] font-semibold uppercase tracking-wider text-white/45">
                  OCR Text Extracted
                </div>
                <div className="rounded-lg bg-white/6 p-2.5 font-mono text-[11px] text-white/80">
                  {asset.ocr_text}
                </div>
              </div>
            )}

            {/* Add to Album */}
            {albums.length > 0 && (
              <div className="space-y-1.5">
                <div className="text-[10px] font-semibold uppercase tracking-wider text-white/45">
                  Add to Album
                </div>
                <div className="flex gap-1.5">
                  <select
                    value={selectedAlbumId}
                    onChange={(e) => setSelectedAlbumId(e.target.value)}
                    className="flex-1 rounded-lg border border-white/15 bg-[#0B0D14] px-2.5 py-1.5 text-xs"
                  >
                    <option value="">Choose album…</option>
                    {albums.map((a) => (
                      <option key={a.id} value={a.id}>
                        {a.title}
                      </option>
                    ))}
                  </select>
                  <button
                    disabled={!selectedAlbumId}
                    onClick={addToSelectedAlbum}
                    className="rounded-lg bg-[#4E60EC] px-3 py-1.5 font-medium disabled:opacity-40"
                  >
                    Add
                  </button>
                </div>
              </div>
            )}

            {/* Technical EXIF & GPS */}
            <div className="space-y-1.5 border-t border-white/10 pt-3">
              <div className="text-[10px] font-semibold uppercase tracking-wider text-white/45">
                Camera &amp; Location Details
              </div>
              <dl className="grid grid-cols-2 gap-y-1.5 text-[11px]">
                <dt className="text-white/45">Camera</dt>
                <dd className="text-right">{formatCamera(asset) || "—"}</dd>
                <dt className="text-white/45">Lens</dt>
                <dd className="truncate text-right">{asset.exif?.lens ?? "—"}</dd>
                <dt className="text-white/45">Exposure</dt>
                <dd className="text-right">
                  {[asset.exif?.aperture, asset.exif?.shutter, asset.exif?.iso ? `ISO ${asset.exif.iso}` : null]
                    .filter(Boolean)
                    .join(" · ") || "—"}
                </dd>
                <dt className="text-white/45">Dimensions</dt>
                <dd className="text-right">
                  {asset.width && asset.height ? `${asset.width} × ${asset.height}` : "—"}
                </dd>
                <dt className="text-white/45">Taken</dt>
                <dd className="text-right">
                  {asset.taken_at ? new Date(asset.taken_at).toLocaleString() : "—"}
                </dd>
                <dt className="text-white/45">GPS</dt>
                <dd className="flex items-center justify-end gap-1 text-right">
                  {asset.latitude !== null && asset.longitude !== null ? (
                    <>
                      <MapPin className="h-3 w-3 text-[#FFA563]" />
                      {asset.latitude.toFixed(4)}, {asset.longitude.toFixed(4)}
                    </>
                  ) : (
                    "—"
                  )}
                </dd>
              </dl>
            </div>
          </div>
        )}
      </aside>
    </div>
  );
}
