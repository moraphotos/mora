import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Expand, Heart, Maximize2, Move, Star, Trash2, X, ZoomIn, ZoomOut } from "lucide-react";
import { TimelineItem } from "../types";
import { media } from "../api";
import { fetchAssetCached } from "../cache";
import { useI18n } from "../i18n";
import { FadeImage, usePresence } from "../ui";

export interface CompareModalProps {
  open?: boolean;
  items: TimelineItem[];
  readOnly?: boolean;
  onClose: () => void;
  onToggleFavorite: (item: TimelineItem) => void;
  onRate: (item: TimelineItem, rating: number) => void;
  onTrash: (item: TimelineItem) => void;
  onOpenLightbox: (item: TimelineItem) => void;
}

/** Side-by-side comparison of 2–4 photos with synchronized zoom and pan. */
export function CompareModal({
  open,
  items,
  readOnly = false,
  onClose,
  onToggleFavorite,
  onRate,
  onTrash,
  onOpenLightbox,
}: CompareModalProps) {
  const { tr } = useI18n();
  const isOpen = open ?? items.length >= 2;
  const presence = usePresence(isOpen, 140);
  const lastItemsRef = useRef<TimelineItem[]>(items);
  if (isOpen && items.length > 0) lastItemsRef.current = items;
  const shown = isOpen ? items : lastItemsRef.current;

  const [zoom, setZoom] = useState<1 | 2>(1);
  const [pan, setPan] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);
  const [ratings, setRatings] = useState<Record<string, number>>({});
  const dragRef = useRef<{
    id: number;
    startX: number;
    startY: number;
    origX: number;
    origY: number;
    w: number;
    h: number;
  } | null>(null);

  const idsKey = shown.map((i) => i.id).join(",");

  // Reset zoom/pan when opening or comparing a new set.
  useEffect(() => {
    if (!isOpen) return;
    setZoom(1);
    setPan({ x: 0, y: 0 });
  }, [isOpen, idsKey]);

  // Hydrate existing star ratings for each compared photo.
  useEffect(() => {
    if (!isOpen || !shown.length) return;
    let alive = true;
    Promise.all(
      shown.map((it) =>
        fetchAssetCached(it.id)
          .then((a) => [it.id, a.rating ?? 0] as const)
          .catch(() => [it.id, 0] as const)
      )
    ).then((pairs) => {
      if (!alive) return;
      setRatings((prev) => {
        const next = { ...prev };
        for (const [id, r] of pairs) next[id] = r;
        return next;
      });
    });
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isOpen, idsKey]);

  // Escape closes the modal.
  useEffect(() => {
    if (!isOpen) return;
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    }
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [isOpen, onClose]);

  if (!presence.mounted || shown.length === 0) return null;

  const toggleZoom = () => {
    setZoom((z) => {
      const next = z === 1 ? 2 : 1;
      if (next === 1) setPan({ x: 0, y: 0 });
      return next;
    });
  };

  const clampPan = (x: number, y: number) => ({
    x: Math.max(-25, Math.min(25, x)),
    y: Math.max(-25, Math.min(25, y)),
  });

  function onPanePointerDown(e: React.PointerEvent<HTMLDivElement>) {
    if (zoom === 1) return;
    if ((e.target as HTMLElement).closest("button")) return;
    const rect = e.currentTarget.getBoundingClientRect();
    e.currentTarget.setPointerCapture(e.pointerId);
    setDragging(true);
    dragRef.current = {
      id: e.pointerId,
      startX: e.clientX,
      startY: e.clientY,
      origX: pan.x,
      origY: pan.y,
      w: Math.max(1, rect.width),
      h: Math.max(1, rect.height),
    };
  }

  function onPanePointerMove(e: React.PointerEvent<HTMLDivElement>) {
    const d = dragRef.current;
    if (!d || d.id !== e.pointerId) return;
    const dxPct = ((e.clientX - d.startX) / d.w) * 50;
    const dyPct = ((e.clientY - d.startY) / d.h) * 50;
    setPan(clampPan(d.origX + dxPct, d.origY + dyPct));
  }

  function onPanePointerUp(e: React.PointerEvent<HTMLDivElement>) {
    if (dragRef.current?.id === e.pointerId) {
      dragRef.current = null;
      setDragging(false);
    }
  }

  function handleRate(item: TimelineItem, star: number) {
    const cur = ratings[item.id] ?? 0;
    const next = cur === star ? 0 : star;
    setRatings((prev) => ({ ...prev, [item.id]: next }));
    onRate(item, next);
  }

  const gridCols = shown.length <= 2 ? "grid-cols-1 md:grid-cols-2" : "grid-cols-1 sm:grid-cols-2";
  const gridRows = shown.length > 2 ? "sm:grid-rows-2" : "";

  const content = (
    <div
      data-layer
      data-state={presence.state}
      className="mora-backdrop fixed inset-0 z-[65] flex flex-col bg-darkroom-bg text-white"
    >
      {/* Top bar */}
      <header className="flex shrink-0 items-center justify-between gap-3 border-b border-white/10 bg-darkroom-panel/95 px-4 py-2.5 backdrop-blur">
        <div className="flex min-w-0 items-center gap-3">
          <h2 className="truncate text-xs font-semibold text-white">
            {tr(`并排对比 · ${shown.length} 张`, `Side-by-side Compare · ${shown.length} photos`)}
          </h2>
          {zoom === 2 && (
            <span className="hidden items-center gap-1 rounded-full bg-white/10 px-2.5 py-0.5 text-[11px] text-white/75 sm:inline-flex">
              <Move className="h-3 w-3 text-darkroom-warm" />
              {tr("拖动任意画面同步平移", "Drag any pane to pan together")}
            </span>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <div className="inline-flex items-center rounded-lg border border-white/10 bg-darkroom-elevated p-0.5">
            <button
              type="button"
              onClick={() => {
                setZoom(1);
                setPan({ x: 0, y: 0 });
              }}
              aria-pressed={zoom === 1}
              className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1 text-xs font-medium transition ${
                zoom === 1 ? "bg-white text-darkroom-ink" : "text-white/70 hover:text-white"
              }`}
            >
              <ZoomOut className="h-3.5 w-3.5" />
              1×
            </button>
            <button
              type="button"
              onClick={() => setZoom(2)}
              aria-pressed={zoom === 2}
              className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1 text-xs font-medium transition ${
                zoom === 2 ? "bg-darkroom-warm text-darkroom-ink" : "text-white/70 hover:text-white"
              }`}
            >
              <ZoomIn className="h-3.5 w-3.5" />
              2×
            </button>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs font-medium text-white/75 transition hover:bg-white/10 hover:text-white"
            title={tr("关闭 (Esc)", "Close (Esc)")}
          >
            <X className="h-4 w-4" />
            <span className="hidden sm:inline">{tr("关闭", "Close")}</span>
          </button>
        </div>
      </header>

      {/* Comparison grid */}
      <div className={`grid min-h-0 flex-1 gap-2 p-2 ${gridCols} ${gridRows}`}>
        {shown.map((item) => {
          const rating = ratings[item.id] ?? 0;
          return (
            <div
              key={item.id}
              className="flex min-h-0 flex-col overflow-hidden rounded-xl border border-white/10 bg-darkroom-panel"
            >
              {/* Photo viewport */}
              <div
                onPointerDown={onPanePointerDown}
                onPointerMove={onPanePointerMove}
                onPointerUp={onPanePointerUp}
                onPointerCancel={onPanePointerUp}
                onDoubleClick={toggleZoom}
                className={`relative flex min-h-0 flex-1 items-center justify-center overflow-hidden bg-darkroom-bg select-none touch-none ${
                  zoom === 2 ? (dragging ? "cursor-grabbing" : "cursor-grab") : "cursor-zoom-in"
                }`}
              >
                <FadeImage
                  src={media.thumb(item.id, 1440)}
                  alt={item.original_filename}
                  draggable={false}
                  className={`max-h-full max-w-full object-contain ${dragging ? "" : "transition-transform duration-150 ease-out"}`}
                  style={{
                    transform: zoom === 2 ? `scale(2) translate(${pan.x}%, ${pan.y}%)` : undefined,
                  }}
                />
                <button
                  type="button"
                  onClick={() => onOpenLightbox(item)}
                  className="absolute right-2.5 top-2.5 inline-flex items-center gap-1 rounded-full bg-black/60 px-2.5 py-1 text-xs font-medium text-white/90 backdrop-blur transition hover:bg-black/80"
                  title={tr("打开大图", "Open")}
                >
                  <Maximize2 className="h-3 w-3" />
                  {tr("打开大图", "Open")}
                </button>
              </div>

              {/* Pane toolbar */}
              <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-white/10 bg-darkroom-panel px-3 py-2">
                <div className="min-w-0 flex-1">
                  <div className="truncate text-xs font-medium text-white">{item.original_filename}</div>
                  <div className="truncate text-[11px] text-white/50">
                    {item.camera_model || (item.width && item.height ? `${item.width} × ${item.height}` : "—")}
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-1">
                  {/* 1-5 stars */}
                  <div className={`flex items-center gap-0.5 ${readOnly ? "pointer-events-none opacity-60" : ""}`}>
                    {[1, 2, 3, 4, 5].map((n) => (
                      <button
                        key={n}
                        type="button"
                        onClick={() => handleRate(item, n)}
                        className="rounded-lg p-1 text-darkroom-warm transition hover:bg-white/10"
                        title={tr(`${n} 星`, `${n} star${n > 1 ? "s" : ""}`)}
                      >
                        <Star className="h-3.5 w-3.5" fill={n <= rating ? "currentColor" : "none"} />
                      </button>
                    ))}
                  </div>

                  <span className="mx-1 h-4 w-px bg-white/10" />

                  <button
                    type="button"
                    disabled={readOnly}
                    onClick={() => onToggleFavorite(item)}
                    className={`mora-mutate rounded-lg p-1.5 transition hover:bg-white/10 ${
                      item.is_favorite ? "text-darkroom-danger" : "text-white/65 hover:text-white"
                    }`}
                    title={item.is_favorite ? tr("取消收藏", "Unfavorite") : tr("收藏", "Favorite")}
                  >
                    <Heart className="h-4 w-4" fill={item.is_favorite ? "currentColor" : "none"} />
                  </button>

                  <button
                    type="button"
                    disabled={readOnly}
                    onClick={() => onTrash(item)}
                    className="mora-mutate rounded-lg p-1.5 text-white/65 transition hover:bg-white/10 hover:text-darkroom-danger"
                    title={tr("移入回收站", "Move to Trash")}
                  >
                    <Trash2 className="h-4 w-4" />
                  </button>

                  <button
                    type="button"
                    onClick={() => onOpenLightbox(item)}
                    className="rounded-lg bg-white/10 px-2.5 py-1 text-xs font-medium text-white transition hover:bg-white/20"
                  >
                    <span className="inline-flex items-center gap-1">
                      <Expand className="h-3 w-3" />
                      {tr("打开大图", "Open")}
                    </span>
                  </button>
                </div>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );

  return createPortal(content, document.body);
}
