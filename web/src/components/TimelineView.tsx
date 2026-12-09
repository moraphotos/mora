import { useMemo, useRef, useState } from "react";
import {
  Archive,
  Check,
  Film,
  FolderPlus,
  Heart,
  MapPin,
  RotateCcw,
  Sparkles,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { Album, Asset, Vault, formatCamera } from "../types";

interface TimelineViewProps {
  title: string;
  subtitle?: string;
  assets: Asset[];
  vaults: Vault[];
  albums: Album[];
  selectedVaultId?: string;
  onSelectVault?: (vaultId: string) => void;
  showVaultBar?: boolean;
  isTrashView?: boolean;
  isArchiveView?: boolean;
  onOpenAsset: (asset: Asset, list: Asset[]) => void;
  onToggleFavorite: (asset: Asset) => Promise<void>;
  onBatchAction: (
    action: string,
    assetIds: string[],
    extra?: { album_id?: string; recipe_params?: Record<string, unknown> }
  ) => Promise<void>;
  onPurgeAsset?: (asset: Asset) => Promise<void>;
  onUploadFiles?: (files: FileList | File[]) => Promise<void>;
  onBenchmarkThumbs?: () => Promise<void>;
  busyAction?: string | null;
}

function monthGroupKey(asset: Asset): string {
  const raw = asset.taken_at ?? asset.created_at;
  const d = new Date(raw);
  if (Number.isNaN(d.getTime())) return "Undated";
  return d.toLocaleDateString("en-US", { year: "numeric", month: "long" });
}

export function TimelineView({
  title,
  subtitle,
  assets,
  vaults,
  albums,
  selectedVaultId = "all",
  onSelectVault,
  showVaultBar = false,
  isTrashView = false,
  isArchiveView = false,
  onOpenAsset,
  onToggleFavorite,
  onBatchAction,
  onPurgeAsset,
  onUploadFiles,
  onBenchmarkThumbs,
  busyAction,
}: TimelineViewProps) {
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [dragOver, setDragOver] = useState(false);
  const [albumPickerOpen, setAlbumPickerOpen] = useState(false);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const grouped = useMemo(() => {
    const map = new Map<string, Asset[]>();
    for (const a of assets) {
      const key = monthGroupKey(a);
      const list = map.get(key) ?? [];
      list.push(a);
      map.set(key, list);
    }
    return Array.from(map.entries());
  }, [assets]);

  function toggleSelect(id: string, e: React.MouseEvent) {
    e.stopPropagation();
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  function clearSelection() {
    setSelectedIds(new Set());
    setAlbumPickerOpen(false);
  }

  async function runBatch(
    action: string,
    extra?: { album_id?: string; recipe_params?: Record<string, unknown> }
  ) {
    const ids = Array.from(selectedIds);
    if (ids.length === 0) return;
    await onBatchAction(action, ids, extra);
    clearSelection();
  }

  function handleDrop(e: React.DragEvent) {
    e.preventDefault();
    setDragOver(false);
    if (!onUploadFiles || !e.dataTransfer.files?.length) return;
    onUploadFiles(e.dataTransfer.files);
  }

  return (
    <div
      className="relative space-y-5"
      onDragOver={(e) => {
        if (onUploadFiles) {
          e.preventDefault();
          setDragOver(true);
        }
      }}
      onDragLeave={() => setDragOver(false)}
      onDrop={handleDrop}
    >
      {/* Drag-and-Drop Upload Overlay */}
      {dragOver && (
        <div className="pointer-events-none fixed inset-0 z-40 flex items-center justify-center bg-[#4E60EC]/15 backdrop-blur-xs">
          <div className="rounded-3xl border-2 border-dashed border-[#4E60EC] bg-white px-10 py-8 text-center shadow-2xl">
            <Upload className="mx-auto h-10 w-10 text-[#4E60EC]" />
            <div className="mt-3 text-base font-semibold text-[#171826]">
              Drop photos to upload into Vault
            </div>
            <div className="mt-1 text-xs text-neutral-500">
              Auto-extracts EXIF/GPS, renders GPU thumbnails &amp; runs Vision AI
            </div>
          </div>
        </div>
      )}

      {/* Header + Vault Filter Bar */}
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-[#171826]">{title}</h1>
          {subtitle && <p className="mt-0.5 text-xs text-neutral-500">{subtitle}</p>}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {onUploadFiles && !isTrashView && (
            <>
              <input
                ref={fileInputRef}
                type="file"
                accept="image/*"
                multiple
                className="hidden"
                onChange={(e) => {
                  if (e.target.files?.length) {
                    onUploadFiles(e.target.files);
                    e.target.value = "";
                  }
                }}
              />
              <button
                disabled={busyAction === "upload"}
                onClick={() => fileInputRef.current?.click()}
                className="inline-flex items-center gap-1.5 rounded-xl bg-[#171826] px-3.5 py-2 text-xs font-medium text-white shadow-xs transition hover:bg-neutral-800 disabled:opacity-50"
              >
                <Upload className="h-3.5 w-3.5" />
                {busyAction === "upload" ? "Uploading…" : "Upload Photos"}
              </button>
            </>
          )}
          {onBenchmarkThumbs && !isTrashView && (
            <button
              disabled={busyAction === "prewarm"}
              onClick={onBenchmarkThumbs}
              className="inline-flex items-center gap-1.5 rounded-xl border border-[#8266FA]/30 bg-[#8266FA]/10 px-3 py-2 text-xs font-medium text-[#4730B8] hover:bg-[#8266FA]/16 disabled:opacity-50"
            >
              <Sparkles className="h-3.5 w-3.5" />
              {busyAction === "prewarm" ? "GPU Rendering…" : "GPU Pre-warm Thumbs"}
            </button>
          )}
        </div>
      </div>

      {showVaultBar && onSelectVault && (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-1.5">
            <button
              onClick={() => onSelectVault("all")}
              className={`rounded-full px-3.5 py-1.5 text-xs font-medium transition ${
                selectedVaultId === "all"
                  ? "bg-[#171826] text-white"
                  : "border border-black/10 bg-white text-neutral-700 hover:bg-neutral-50"
              }`}
            >
              Unified Timeline
            </button>
            {vaults.map((v) => (
              <button
                key={v.id}
                onClick={() => onSelectVault(v.id)}
                className={`rounded-full px-3.5 py-1.5 text-xs font-medium transition ${
                  selectedVaultId === v.id
                    ? "bg-[#4E60EC] text-white"
                    : "border border-black/10 bg-white text-neutral-700 hover:bg-neutral-50"
                }`}
              >
                {v.name}
                {v.kind === "shared" && <span className="ml-1 opacity-75">· Shared</span>}
              </button>
            ))}
          </div>

          {grouped.length > 1 && (
            <div className="hidden items-center gap-1.5 lg:flex">
              {grouped.slice(0, 6).map(([label]) => (
                <a
                  key={label}
                  href={`#group-${encodeURIComponent(label)}`}
                  className="rounded-md px-2 py-1 text-[11px] text-neutral-500 hover:bg-black/5 hover:text-[#171826]"
                >
                  {label}
                </a>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Empty State */}
      {assets.length === 0 ? (
        <div className="rounded-3xl border border-dashed border-black/12 bg-white py-20 text-center">
          <p className="text-sm font-medium text-neutral-700">
            {isTrashView
              ? "Shared Trash is empty."
              : isArchiveView
                ? "No archived photos."
                : "No photos match this view."}
          </p>
          <p className="mt-1 text-xs text-neutral-400">
            {isTrashView
              ? "Items moved to Shared Trash by any household Owner or Co-Admin appear here for 30 days."
              : "Drag and drop photos anywhere on this page or scan a NAS folder."}
          </p>
        </div>
      ) : (
        <div className="space-y-8 pb-20">
          {grouped.map(([groupLabel, groupAssets]) => (
            <section key={groupLabel} id={`group-${encodeURIComponent(groupLabel)}`}>
              <div className="mb-3 flex items-center justify-between">
                <h2 className="text-sm font-semibold text-[#171826]">
                  {groupLabel}
                  <span className="ml-2 text-xs font-normal text-neutral-400">
                    {groupAssets.length} {groupAssets.length === 1 ? "photo" : "photos"}
                  </span>
                </h2>
              </div>

              <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5">
                {groupAssets.map((asset) => {
                  const filename = asset.rel_path.split("/").pop() ?? asset.rel_path;
                  const cam = formatCamera(asset);
                  const isSelected = selectedIds.has(asset.id);
                  const aspect =
                    asset.width && asset.height && asset.height > asset.width
                      ? "aspect-[4/3]"
                      : "aspect-[4/3]";

                  return (
                    <div
                      key={asset.id}
                      onClick={() => {
                        if (selectedIds.size > 0) {
                          setSelectedIds((prev) => {
                            const next = new Set(prev);
                            if (next.has(asset.id)) next.delete(asset.id);
                            else next.add(asset.id);
                            return next;
                          });
                        } else {
                          onOpenAsset(asset, assets);
                        }
                      }}
                      className={`group relative cursor-pointer overflow-hidden rounded-2xl border bg-white transition ${
                        isSelected
                          ? "border-[#4E60EC] ring-2 ring-[#4E60EC]/40"
                          : "border-black/8 hover:-translate-y-0.5 hover:shadow-md"
                      }`}
                    >
                      <div
                        className={`${aspect} w-full overflow-hidden`}
                        style={{ backgroundColor: asset.dominant_color ?? "#E8E5DF" }}
                      >
                        <img
                          src={`/api/v1/assets/${asset.id}/thumb?size=480`}
                          alt={filename}
                          loading="lazy"
                          className="h-full w-full object-cover transition duration-300 group-hover:scale-[1.03]"
                        />
                      </div>

                      {/* Selection Checkbox (top-left) */}
                      <button
                        onClick={(e) => toggleSelect(asset.id, e)}
                        title="Select photo"
                        className={`absolute left-2 top-2 flex h-6 w-6 items-center justify-center rounded-full border transition ${
                          isSelected
                            ? "border-[#4E60EC] bg-[#4E60EC] text-white"
                            : "border-white/70 bg-black/35 text-transparent opacity-0 backdrop-blur-xs group-hover:opacity-100"
                        }`}
                      >
                        <Check className="h-3.5 w-3.5" />
                      </button>

                      {/* Favorite Heart Button (top-right) */}
                      {!isTrashView && (
                        <button
                          onClick={(e) => {
                            e.stopPropagation();
                            onToggleFavorite(asset);
                          }}
                          title={asset.is_favorite ? "Unfavorite" : "Favorite"}
                          className={`absolute right-2 top-2 flex h-7 w-7 items-center justify-center rounded-full transition ${
                            asset.is_favorite
                              ? "bg-black/45 text-[#FF6B63] backdrop-blur-xs"
                              : "bg-black/35 text-white/80 opacity-0 backdrop-blur-xs hover:text-[#FF6B63] group-hover:opacity-100"
                          }`}
                        >
                          <Heart
                            className="h-3.5 w-3.5"
                            fill={asset.is_favorite ? "currentColor" : "none"}
                          />
                        </button>
                      )}

                      {/* Status Badges (bottom-left over image) */}
                      <div className="pointer-events-none absolute bottom-10 left-2 flex items-center gap-1">
                        {asset.has_recipe && (
                          <span className="inline-flex items-center gap-1 rounded-full bg-[#8266FA]/90 px-2 py-0.5 text-[10px] font-medium text-white shadow-xs">
                            <Film className="h-2.5 w-2.5" />
                            Film
                          </span>
                        )}
                        {asset.latitude !== null && asset.longitude !== null && (
                          <span className="inline-flex items-center rounded-full bg-black/55 p-1 text-white backdrop-blur-xs">
                            <MapPin className="h-2.5 w-2.5" />
                          </span>
                        )}
                      </div>

                      {/* Footer Strip */}
                      <div className="flex items-center justify-between gap-2 bg-white px-2.5 py-2 text-[11px]">
                        <span className="truncate font-medium text-[#171826]">{filename}</span>
                        {isTrashView && onPurgeAsset ? (
                          <button
                            onClick={(e) => {
                              e.stopPropagation();
                              onPurgeAsset(asset);
                            }}
                            className="shrink-0 rounded bg-red-50 px-1.5 py-0.5 text-[10px] font-medium text-red-600 hover:bg-red-100"
                          >
                            Purge
                          </button>
                        ) : (
                          <span className="shrink-0 text-[10px] text-neutral-400">{cam}</span>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </section>
          ))}
        </div>
      )}

      {/* Floating Batch Action Bar */}
      {selectedIds.size > 0 && (
        <div className="fixed bottom-5 left-1/2 z-40 flex -translate-x-1/2 flex-wrap items-center gap-2 rounded-2xl border border-white/15 bg-[#141724]/95 px-4 py-2.5 text-xs text-white shadow-2xl backdrop-blur-md">
          <span className="mr-1 font-semibold text-[#FFA563]">{selectedIds.size} selected</span>

          {isTrashView ? (
            <button
              onClick={() => runBatch("restore")}
              className="inline-flex items-center gap-1.5 rounded-lg bg-emerald-500/20 px-3 py-1.5 font-medium text-emerald-300 hover:bg-emerald-500/30"
            >
              <RotateCcw className="h-3.5 w-3.5" />
              Restore Selected
            </button>
          ) : (
            <>
              <button
                onClick={() => runBatch("favorite")}
                className="inline-flex items-center gap-1 rounded-lg bg-white/10 px-2.5 py-1.5 hover:bg-white/20"
              >
                <Heart className="h-3.5 w-3.5 text-[#FF6B63]" />
                Favorite
              </button>

              <div className="relative">
                <button
                  onClick={() => setAlbumPickerOpen((v) => !v)}
                  className="inline-flex items-center gap-1 rounded-lg bg-white/10 px-2.5 py-1.5 hover:bg-white/20"
                >
                  <FolderPlus className="h-3.5 w-3.5" />
                  Add to Album
                </button>
                {albumPickerOpen && (
                  <div className="absolute bottom-11 left-0 max-h-56 w-56 overflow-y-auto rounded-xl border border-white/15 bg-[#1B1F30] p-1.5 shadow-xl">
                    {albums.length === 0 ? (
                      <div className="px-2.5 py-2 text-[11px] text-white/50">No albums yet</div>
                    ) : (
                      albums.map((alb) => (
                        <button
                          key={alb.id}
                          onClick={() => runBatch("add_to_album", { album_id: alb.id })}
                          className="block w-full truncate rounded-lg px-2.5 py-1.5 text-left text-xs hover:bg-white/10"
                        >
                          {alb.title}
                        </button>
                      ))
                    )}
                  </div>
                )}
              </div>

              <button
                onClick={() =>
                  runBatch("apply_recipe", {
                    recipe_params: {
                      film_stock: "kodak_portra_400",
                      print_paper: "kodak_endura_premier",
                      halation_amount: 1.0,
                      grain_amount: 1.0,
                    },
                  })
                }
                className="inline-flex items-center gap-1 rounded-lg bg-[#8266FA]/30 px-2.5 py-1.5 text-[#DDD5FF] hover:bg-[#8266FA]/45"
              >
                <Film className="h-3.5 w-3.5" />
                Batch Portra 400
              </button>

              <button
                onClick={() => runBatch(isArchiveView ? "unarchive" : "archive")}
                className="inline-flex items-center gap-1 rounded-lg bg-white/10 px-2.5 py-1.5 hover:bg-white/20"
              >
                <Archive className="h-3.5 w-3.5" />
                {isArchiveView ? "Unarchive" : "Archive"}
              </button>

              <button
                onClick={() => runBatch("trash")}
                className="inline-flex items-center gap-1 rounded-lg bg-[#FF6B63]/25 px-2.5 py-1.5 text-[#FFA7A2] hover:bg-[#FF6B63]/40"
              >
                <Trash2 className="h-3.5 w-3.5" />
                Shared Trash
              </button>
            </>
          )}

          <button
            onClick={clearSelection}
            className="ml-1 rounded-lg p-1 text-white/60 hover:bg-white/10 hover:text-white"
            title="Clear selection"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      )}
    </div>
  );
}
