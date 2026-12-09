import { ReactNode, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Check, Film, Heart, Layers, MapPin, Play, Upload } from "lucide-react";
import { TimelineItem } from "../types";
import { formatDuration, isTyping, media } from "../api";

/* ------------------------------------------------------------------ justified row layout */

interface Tile {
  item: TimelineItem;
  index: number;
  left: number;
  width: number;
}

interface Row {
  top: number;
  height: number;
  header?: { label: string; key: string; year: string; count: number; trips: string[] };
  tiles?: Tile[];
}

const GAP = 4;
const HEADER_H = 52;

function monthKey(iso: string): string {
  return iso && iso.length >= 7 ? iso.slice(0, 7) : "0000-00";
}

function monthLabel(key: string): string {
  if (key === "0000-00") return "Undated";
  const [y, m] = key.split("-").map(Number);
  return new Date(y, m - 1, 1).toLocaleDateString(undefined, { year: "numeric", month: "long" });
}

function aspect(it: TimelineItem): number {
  const ar = it.width && it.height ? it.width / it.height : 1.5;
  return Math.min(3, Math.max(0.45, ar));
}

function layout(items: TimelineItem[], width: number, target: number): { rows: Row[]; height: number } {
  const rows: Row[] = [];
  let y = 0;
  let i = 0;
  while (i < items.length) {
    const key = monthKey(items[i].captured_at);
    let j = i;
    const trips = new Set<string>();
    while (j < items.length && monthKey(items[j].captured_at) === key) {
      if (items[j].trip_folder) trips.add(items[j].trip_folder);
      j++;
    }
    rows.push({
      top: y,
      height: HEADER_H,
      header: { label: monthLabel(key), key, year: key.slice(0, 4), count: j - i, trips: [...trips].slice(0, 4) },
    });
    y += HEADER_H;

    let rowStart = i;
    let arSum = 0;
    for (let k = i; k < j; k++) {
      arSum += aspect(items[k]);
      const n = k - rowStart + 1;
      const fullH = (width - GAP * (n - 1)) / arSum;
      const isLast = k === j - 1;
      if (fullH <= target * 1.15 || isLast) {
        const h = isLast && fullH > target * 1.15 ? target : fullH;
        const tiles: Tile[] = [];
        let x = 0;
        for (let t = rowStart; t <= k; t++) {
          const w = aspect(items[t]) * h;
          tiles.push({ item: items[t], index: t, left: x, width: w });
          x += w + GAP;
        }
        rows.push({ top: y, height: h, tiles });
        y += h + GAP;
        rowStart = k + 1;
        arSum = 0;
      }
    }
    i = j;
  }
  return { rows, height: y + 24 };
}

function firstVisible(rows: Row[], y: number): number {
  let lo = 0;
  let hi = rows.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (rows[mid].top + rows[mid].height < y) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/* ------------------------------------------------------------------ component */

export interface VirtualTimelineProps {
  items: TimelineItem[];
  /** Keyboard shortcuts only fire while the grid is the active surface (no lightbox/modal). */
  active: boolean;
  header?: ReactNode;
  emptyState?: ReactNode;
  onOpen: (item: TimelineItem, index: number) => void;
  onToggleFavorite?: (item: TimelineItem) => void;
  onDelete?: (items: TimelineItem[]) => void;
  onCopyRecipe?: (item: TimelineItem) => void;
  onPasteRecipe?: (items: TimelineItem[]) => void;
  onDropRecipeFile?: (file: File, targets: TimelineItem[]) => void;
  onUpload?: (files: File[]) => void;
  onTripClick?: (trip: string) => void;
  renderBatchBar?: (selected: TimelineItem[], clear: () => void) => ReactNode;
  renderOverlay?: (item: TimelineItem) => ReactNode;
  /** Current multi-selection, e.g. so ⌘K can act on “these”. */
  onSelectionChange?: (selected: TimelineItem[]) => void;
}

export function VirtualTimeline({
  items,
  active,
  header,
  emptyState,
  onOpen,
  onToggleFavorite,
  onDelete,
  onCopyRecipe,
  onPasteRecipe,
  onDropRecipeFile,
  onUpload,
  onTripClick,
  renderBatchBar,
  renderOverlay,
  onSelectionChange,
}: VirtualTimelineProps) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [width, setWidth] = useState(0);
  const [viewH, setViewH] = useState(800);
  const [scrollTop, setScrollTop] = useState(0);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [anchor, setAnchor] = useState<number | null>(null);
  const [dragKind, setDragKind] = useState<"upload" | "recipe" | null>(null);
  const [dropTarget, setDropTarget] = useState<string | null>(null);
  const [headerH, setHeaderH] = useState(0);
  const headerRef = useRef<HTMLDivElement | null>(null);

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => {
      setWidth(el.clientWidth - 36); // room for the scrubber rail
      setViewH(el.clientHeight);
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useLayoutEffect(() => {
    const el = headerRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setHeaderH(el.offsetHeight));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const target = width < 640 ? 120 : width < 1100 ? 180 : 220;
  const { rows, height } = useMemo(
    () => (width > 0 ? layout(items, width, target) : { rows: [], height: 0 }),
    [items, width, target]
  );

  // Drop selections that vanished (deleted / filtered)
  useEffect(() => {
    setSelected((prev) => {
      if (prev.size === 0) return prev;
      const ids = new Set(items.map((i) => i.id));
      const next = new Set([...prev].filter((id) => ids.has(id)));
      return next.size === prev.size ? prev : next;
    });
  }, [items]);

  const overscan = active ? Math.min(360, Math.round(viewH * 0.4)) : 0;
  const localTop = Math.max(0, scrollTop - headerH);
  const start = rows.length ? firstVisible(rows, localTop - overscan) : 0;
  const visible: Row[] = [];
  for (let r = start; r < rows.length && rows[r].top < localTop + viewH + overscan; r++) visible.push(rows[r]);

  const selectedItems = useMemo(() => items.filter((i) => selected.has(i.id)), [items, selected]);
  const clear = useCallback(() => setSelected(new Set()), []);
  useEffect(() => onSelectionChange?.(selectedItems), [selectedItems, onSelectionChange]);

  function clickTile(e: React.MouseEvent, t: Tile) {
    if (e.shiftKey && anchor !== null) {
      const [a, b] = anchor < t.index ? [anchor, t.index] : [t.index, anchor];
      setSelected((prev) => {
        const next = new Set(prev);
        for (let k = a; k <= b; k++) next.add(items[k].id);
        return next;
      });
      return;
    }
    if (selected.size > 0 || e.metaKey || e.ctrlKey) {
      toggle(t);
      return;
    }
    onOpen(t.item, t.index);
  }

  function toggle(t: Tile) {
    setAnchor(t.index);
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(t.item.id)) next.delete(t.item.id);
      else next.add(t.item.id);
      return next;
    });
  }

  // Grid shortcuts: Delete/Backspace (zero-friction trash), ⌘C / ⌘V recipe clipboard, ⌘A, Esc
  useEffect(() => {
    if (!active) return;
    function onKey(e: KeyboardEvent) {
      if (isTyping(e)) return;
      const mod = e.metaKey || e.ctrlKey;
      if ((e.key === "Delete" || e.key === "Backspace") && selectedItems.length && onDelete) {
        e.preventDefault();
        onDelete(selectedItems);
        clear();
      } else if (mod && e.key.toLowerCase() === "c" && selectedItems.length && onCopyRecipe) {
        if (window.getSelection()?.toString()) return;
        e.preventDefault();
        onCopyRecipe(selectedItems.find((i) => i.has_recipe) ?? selectedItems[0]);
      } else if (mod && e.key.toLowerCase() === "v" && selectedItems.length && onPasteRecipe) {
        e.preventDefault();
        onPasteRecipe(selectedItems);
      } else if (mod && e.key.toLowerCase() === "a" && items.length) {
        e.preventDefault();
        setSelected(new Set(items.map((i) => i.id)));
      } else if (e.key === "Escape" && selected.size) {
        clear();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, selectedItems, selected.size, items, onDelete, onCopyRecipe, onPasteRecipe, clear]);

  /* ---------------- scrubber */
  const railRef = useRef<HTMLDivElement | null>(null);
  const [hoverLabel, setHoverLabel] = useState<{ y: number; label: string } | null>(null);
  const scrubbing = useRef(false);
  const headers = useMemo(() => rows.filter((r) => r.header), [rows]);
  const years = useMemo(() => {
    const out: { year: string; top: number }[] = [];
    for (const h of headers) if (!out.length || out[out.length - 1].year !== h.header!.year) out.push({ year: h.header!.year, top: h.top });
    return out;
  }, [headers]);
  const maxScroll = Math.max(1, height + headerH - viewH);

  function scrubTo(clientY: number) {
    const rail = railRef.current;
    const el = scrollRef.current;
    if (!rail || !el || !height) return;
    const r = rail.getBoundingClientRect();
    const f = Math.min(1, Math.max(0, (clientY - r.top) / r.height));
    const y = f * height;
    let h = headers[0];
    for (const cand of headers) {
      if (cand.top <= y) h = cand;
      else break;
    }
    setHoverLabel(h ? { y: clientY - r.top, label: h.header!.label } : null);
    if (scrubbing.current) el.scrollTop = Math.min(maxScroll, headerH + y);
  }

  /* ---------------- drag & drop: tile = steal recipe from a Mora JPEG, elsewhere = upload */
  function onDragOver(e: React.DragEvent) {
    if (!e.dataTransfer.types.includes("Files")) return;
    e.preventDefault();
    const tile = (e.target as HTMLElement).closest<HTMLElement>("[data-tile]");
    setDropTarget(tile?.dataset.tile ?? null);
    setDragKind(tile && onDropRecipeFile ? "recipe" : onUpload ? "upload" : null);
  }

  function onDrop(e: React.DragEvent) {
    e.preventDefault();
    const files = Array.from(e.dataTransfer.files ?? []);
    const tileId = (e.target as HTMLElement).closest<HTMLElement>("[data-tile]")?.dataset.tile;
    setDragKind(null);
    setDropTarget(null);
    if (!files.length) return;
    if (tileId && onDropRecipeFile && /jpe?g$/i.test(files[0].name)) {
      const targets = selected.has(tileId) ? selectedItems : items.filter((i) => i.id === tileId);
      onDropRecipeFile(files[0], targets);
    } else if (onUpload) {
      onUpload(files);
    }
  }

  const scrollFrac = height ? Math.min(1, Math.max(0, (scrollTop - headerH) / Math.max(1, height - viewH))) : 0;

  return (
    <div
      className="relative flex h-full min-h-0 flex-col"
      onDragOver={onDragOver}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node)) {
          setDragKind(null);
          setDropTarget(null);
        }
      }}
      onDrop={onDrop}
    >
      <div
        ref={scrollRef}
        onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
        className="mora-scroll relative min-h-0 flex-1 overflow-y-auto"
      >
        <div ref={headerRef}>{header}</div>

        {items.length === 0 ? (
          emptyState
        ) : (
          <div className="relative" style={{ height, width: Math.max(0, width) }}>
            {visible.map((row) =>
              row.header ? (
                <div
                  key={`h-${row.header.key}`}
                  className="absolute left-0 right-0 flex items-end gap-3 pb-2.5"
                  style={{ top: row.top, height: row.height }}
                >
                  <h2 className="text-[13px] font-semibold tracking-tight text-[#171826]">
                    {row.header.label}
                    <span className="ml-2 text-[11px] font-normal text-neutral-400">{row.header.count.toLocaleString()}</span>
                  </h2>
                  {onTripClick &&
                    row.header.trips.map((t) => (
                      <button
                        key={t}
                        onClick={() => onTripClick(t)}
                        className="rounded-full border border-black/8 bg-white px-2 py-0.5 text-[10.5px] text-neutral-500 transition hover:border-[#4E60EC]/40 hover:text-[#3B4AD4]"
                      >
                        {t}
                      </button>
                    ))}
                </div>
              ) : (
                row.tiles!.map((t) => {
                  const it = t.item;
                  const isSel = selected.has(it.id);
                  const stackLabel =
                    it.stack_count > 1 ? (it.has_raw && it.stack_count === 2 && !it.has_edit ? "RAW+JPG" : String(it.stack_count)) : null;
                  return (
                    <div
                      key={it.id}
                      data-tile={it.id}
                      onClick={(e) => clickTile(e, t)}
                      className={`group absolute cursor-pointer overflow-hidden rounded-[6px] transition-[box-shadow,transform] duration-150 ${
                        isSel ? "ring-[3px] ring-[#4E60EC] ring-offset-1" : ""
                      } ${dropTarget === it.id ? "ring-[3px] ring-[#FFA563]" : ""}`}
                      style={{
                        top: row.top,
                        left: t.left,
                        width: t.width,
                        height: row.height,
                        backgroundColor: it.dominant_color ?? "#E8E5DF",
                      }}
                    >
                      <img
                        src={media.thumb(it.id, 480)}
                        alt={it.original_filename}
                        loading="lazy"
                        decoding="async"
                        draggable={false}
                        className={`h-full w-full object-cover transition duration-200 ${isSel ? "scale-[0.94] rounded" : "group-hover:brightness-[1.04]"}`}
                      />
                      <div className="pointer-events-none absolute inset-x-0 top-0 h-12 bg-gradient-to-b from-black/35 to-transparent opacity-0 transition group-hover:opacity-100" />

                      <button
                        onClick={(e) => {
                          e.stopPropagation();
                          toggle(t);
                        }}
                        className={`absolute left-1.5 top-1.5 flex h-5 w-5 items-center justify-center rounded-full border transition ${
                          isSel
                            ? "border-[#4E60EC] bg-[#4E60EC] text-white"
                            : "border-white/80 bg-black/20 text-transparent opacity-0 group-hover:opacity-100"
                        }`}
                        title="Select"
                      >
                        <Check className="h-3 w-3" />
                      </button>

                      {stackLabel && (
                        <span className="pointer-events-none absolute right-1.5 top-1.5 inline-flex items-center gap-0.5 rounded-full bg-black/55 px-1.5 py-[1px] text-[9.5px] font-semibold tracking-wide text-white backdrop-blur-sm">
                          <Layers className="h-2.5 w-2.5" />
                          {stackLabel}
                        </span>
                      )}

                      {it.media_type === "video" && (
                        <span className="pointer-events-none absolute bottom-1.5 right-1.5 inline-flex items-center gap-1 rounded-full bg-black/55 px-1.5 py-[1px] text-[10px] font-medium text-white backdrop-blur-sm">
                          <Play className="h-2.5 w-2.5" fill="currentColor" />
                          {formatDuration(it.duration_ms)}
                        </span>
                      )}

                      <div className="absolute bottom-1.5 left-1.5 flex items-center gap-1">
                        {onToggleFavorite && (
                          <button
                            onClick={(e) => {
                              e.stopPropagation();
                              onToggleFavorite(it);
                            }}
                            className={`transition ${it.is_favorite ? "text-white" : "text-white/80 opacity-0 group-hover:opacity-100"}`}
                            title={it.is_favorite ? "Unfavorite" : "Favorite"}
                          >
                            <Heart className="h-3.5 w-3.5 drop-shadow" fill={it.is_favorite ? "currentColor" : "none"} />
                          </button>
                        )}
                        {it.has_recipe && (
                          <span title="Film recipe" className="h-2 w-2 rounded-full bg-[#FFA563] shadow-[0_0_0_1.5px_rgba(0,0,0,0.35)]" />
                        )}
                        {it.has_gps && <MapPin className="h-3 w-3 text-white/80 opacity-0 drop-shadow group-hover:opacity-100" />}
                      </div>

                      {renderOverlay?.(it)}
                    </div>
                  );
                })
              )
            )}
          </div>
        )}
      </div>

      {/* Year / month scrubber rail */}
      {height > viewH && (
        <div
          ref={railRef}
          className="group/rail absolute bottom-3 right-0 z-20 w-8 cursor-ns-resize select-none"
          style={{ top: headerH > scrollTop ? headerH - scrollTop + 8 : 8 }}
          onPointerDown={(e) => {
            scrubbing.current = true;
            (e.target as HTMLElement).setPointerCapture(e.pointerId);
            scrubTo(e.clientY);
          }}
          onPointerMove={(e) => scrubTo(e.clientY)}
          onPointerUp={() => (scrubbing.current = false)}
          onPointerLeave={() => !scrubbing.current && setHoverLabel(null)}
        >
          {years.map((y, k) => (
            <div
              key={y.year}
              className="absolute right-1 text-[9.5px] font-medium text-neutral-400 transition group-hover/rail:text-neutral-600"
              style={{ top: `${(y.top / height) * 100}%`, display: k > 0 && (y.top - years[k - 1].top) / height < 0.025 ? "none" : undefined }}
            >
              {y.year === "0000" ? "—" : y.year}
            </div>
          ))}
          {headers.map((h) => (
            <div
              key={h.header!.key}
              className="absolute right-0 h-px w-1.5 bg-neutral-300"
              style={{ top: `${(h.top / height) * 100}%` }}
            />
          ))}
          <div
            className="absolute right-0 h-[3px] w-5 rounded-full bg-[#4E60EC]"
            style={{ top: `calc(${scrollFrac * 100}% - 1px)` }}
          />
          {hoverLabel && (
            <div
              className="pointer-events-none absolute right-9 whitespace-nowrap rounded-lg bg-[#171826] px-2.5 py-1 text-[11px] font-medium text-white shadow-lg"
              style={{ top: hoverLabel.y - 12 }}
            >
              {hoverLabel.label}
            </div>
          )}
        </div>
      )}

      {dragKind && (
        <div className="pointer-events-none absolute inset-0 z-30 flex items-end justify-center pb-10">
          <div className="flex items-center gap-2 rounded-2xl bg-[#171826]/90 px-4 py-2.5 text-xs font-medium text-white shadow-2xl backdrop-blur">
            {dragKind === "recipe" ? (
              <>
                <Film className="h-3.5 w-3.5 text-[#FFA563]" /> Drop a Mora JPEG to steal its film recipe
              </>
            ) : (
              <>
                <Upload className="h-3.5 w-3.5" /> Drop to upload into the vault
              </>
            )}
          </div>
        </div>
      )}

      {selectedItems.length > 0 && renderBatchBar?.(selectedItems, clear)}
    </div>
  );
}
