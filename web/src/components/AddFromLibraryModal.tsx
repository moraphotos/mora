import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, Film, Loader2, RefreshCw, Search, X } from "lucide-react";
import { api, media } from "../api";
import { memGet, memSet } from "../cache";
import { useI18n } from "../i18n";
import { Album, Asset, TimelineItem, Vault } from "../types";
import { FadeImage } from "../ui";

interface Props {
  album: Album;
  vaults: Vault[];
  cacheScope: string;
  existingAssets: Asset[];
  onClose: () => void;
  /** From the parent's `usePresence`: "closed" plays the exit animation before unmount. */
  state?: "open" | "closed";
  onAdded: (addedCount: number) => Promise<void> | void;
  onToast: (msg: string) => void;
}

const PAGE_SIZE = 120;

export function AddFromLibraryModal({
  album,
  vaults,
  cacheScope,
  existingAssets,
  onClose,
  onAdded,
  onToast,
  state = "open",
}: Props) {
  const { tr, locale } = useI18n();
  const n = (v: number) => v.toLocaleString(locale);
  const cacheKey = `${cacheScope}:picker-timeline`;

  const [items, setItems] = useState<TimelineItem[]>(() => memGet<TimelineItem[]>(cacheKey) ?? []);
  const [loading, setLoading] = useState(() => !memGet<TimelineItem[]>(cacheKey));
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const [limit, setLimit] = useState(PAGE_SIZE);
  const [saving, setSaving] = useState(false);
  const lastIndexRef = useRef<number | null>(null);

  const existingIds = useMemo(() => new Set(existingAssets.map((a) => a.id)), [existingAssets]);
  const existingStackIds = useMemo(
    () => new Set(existingAssets.map((a) => a.stack_id).filter(Boolean)),
    [existingAssets]
  );

  const load = useCallback(async () => {
    if (!vaults.length) {
      setLoading(false);
      return;
    }
    setError(null);
    if (!memGet<TimelineItem[]>(cacheKey)) setLoading(true);
    try {
      const lists = await Promise.all(
        vaults.map((v) =>
          api<TimelineItem[]>(`/vaults/${v.id}/timeline`).then((rows) =>
            rows.map((r) => ({ ...r, vault_id: v.id }))
          )
        )
      );
      const merged = lists
        .flat()
        .sort((a, b) => (b.captured_at || "").localeCompare(a.captured_at || ""));
      memSet(cacheKey, merged);
      setItems(merged);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setLoading(false);
    }
  }, [cacheKey, vaults]);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items;
    return items.filter(
      (it) =>
        (it.original_filename ?? "").toLowerCase().includes(q) ||
        (it.trip_folder ?? "").toLowerCase().includes(q) ||
        (it.camera_model ?? "").toLowerCase().includes(q) ||
        (it.captured_at ?? "").toLowerCase().includes(q)
    );
  }, [items, query]);

  const visible = useMemo(() => filtered.slice(0, limit), [filtered, limit]);

  function isInAlbum(it: TimelineItem) {
    return existingIds.has(it.id) || (!!it.stack_id && existingStackIds.has(it.stack_id));
  }

  function toggle(it: TimelineItem, index: number, shift: boolean) {
    if (isInAlbum(it)) return;
    setSelected((prev) => {
      const next = new Set(prev);
      if (shift && lastIndexRef.current !== null) {
        const [a, b] = [Math.min(lastIndexRef.current, index), Math.max(lastIndexRef.current, index)];
        for (let i = a; i <= b; i++) {
          const row = visible[i];
          if (row && !isInAlbum(row)) next.add(row.id);
        }
      } else if (next.has(it.id)) {
        next.delete(it.id);
      } else {
        next.add(it.id);
      }
      return next;
    });
    lastIndexRef.current = index;
  }

  async function handleConfirm() {
    if (selected.size === 0 || saving) return;
    setSaving(true);
    try {
      const ids = Array.from(selected);
      await api(`/albums/${album.id}/assets`, { body: { asset_ids: ids } });
      await onAdded(ids.length);
      onClose();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setSaving(false);
    }
  }

  // Portal to <body>: the albums page animates with a transform, which would otherwise anchor `fixed` to it.
  return createPortal(
    <div
      data-state={state}
      className="mora-backdrop fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4 backdrop-blur-xs"
      onClick={onClose}
    >
      <div
        data-state={state}
        role="dialog"
        aria-modal="true"
        className="mora-dialog flex h-[min(82vh,760px)] w-full max-w-4xl flex-col overflow-hidden rounded-2xl border border-hairline bg-surface text-ink shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between gap-3 border-b border-hairline px-5 py-4">
          <div className="min-w-0">
            <h2 className="truncate text-base font-semibold">
              {tr(`从图库添加到“${album.title}”`, `Add from Library to “${album.title}”`)}
            </h2>
            <p className="mt-0.5 text-xs text-ink-3">
              {tr("点选照片，按住 Shift 可连选。", "Click to select; hold Shift to select a range.")}
            </p>
          </div>
          <button
            onClick={onClose}
            title={tr("关闭", "Close")}
            className="rounded-lg p-1.5 text-ink-3 transition hover:bg-hover hover:text-ink"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2 border-b border-hairline px-5 py-3">
          <div className="relative min-w-[200px] flex-1">
            <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-ink-3" />
            <input
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                setLimit(PAGE_SIZE);
              }}
              placeholder={tr("按文件名、文件夹、日期或相机筛选…", "Filter by filename, folder, date, or camera…")}
              className="w-full rounded-lg border border-hairline bg-surface-2 py-2 pl-8 pr-3 text-xs text-ink outline-none transition placeholder:text-ink-3 focus:border-accent/60"
            />
          </div>
          <span className="text-xs text-ink-3">
            {tr(`共 ${n(filtered.length)} 张`, `${n(filtered.length)} ${filtered.length === 1 ? "photo" : "photos"}`)}
          </span>
        </div>

        <div className="mora-scroll min-h-0 flex-1 overflow-y-auto p-4">
          {loading ? (
            <div className="grid grid-cols-3 gap-2 sm:grid-cols-4 md:grid-cols-5 lg:grid-cols-6">
              {Array.from({ length: 18 }).map((_, i) => (
                <div key={i} className="aspect-square animate-pulse rounded-lg bg-surface-2" />
              ))}
            </div>
          ) : error ? (
            <div className="flex h-full flex-col items-center justify-center gap-3 text-xs text-ink-2">
              <span>{tr(`加载图库失败：${error}`, `Failed to load library: ${error}`)}</span>
              <button
                type="button"
                onClick={load}
                className="inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-3 py-1.5 text-xs font-medium text-ink transition hover:bg-hover"
              >
                <RefreshCw className="h-3.5 w-3.5" />
                {tr("重试", "Retry")}
              </button>
            </div>
          ) : visible.length === 0 ? (
            <div className="flex h-full items-center justify-center text-xs text-ink-3">
              {query.trim()
                ? tr("没有匹配的照片。", "No matching photos.")
                : tr("图库里还没有照片，可直接拖入电脑里的照片。", "No photos in library yet — drag files from your computer instead.")}
            </div>
          ) : (
            <>
              <div className="grid grid-cols-3 gap-2 sm:grid-cols-4 md:grid-cols-5 lg:grid-cols-6">
                {visible.map((it, idx) => {
                  const already = isInAlbum(it);
                  const on = selected.has(it.id);
                  return (
                    <button
                      key={it.id}
                      type="button"
                      disabled={already}
                      onClick={(e) => toggle(it, idx, e.shiftKey)}
                      className={`group relative aspect-square overflow-hidden rounded-lg border bg-surface-2 text-left transition ${
                        already
                          ? "cursor-default border-hairline opacity-50"
                          : on
                            ? "border-accent ring-2 ring-accent"
                            : "border-hairline hover:border-hairline-strong"
                      }`}
                    >
                      <FadeImage
                        src={media.thumb(it.id, 320)}
                        alt={it.original_filename}
                        loading="lazy"
                        className="h-full w-full object-cover"
                      />
                      {it.media_type === "video" && (
                        <span className="absolute bottom-1.5 left-1.5 inline-flex items-center gap-0.5 rounded-full bg-black/65 px-1.5 py-0.5 text-[11px] text-white">
                          <Film className="h-2.5 w-2.5" />
                        </span>
                      )}
                      {already ? (
                        <span className="absolute right-1.5 top-1.5 rounded-full bg-black/70 px-1.5 py-0.5 text-[11px] font-medium text-white">
                          {tr("已在相册", "In album")}
                        </span>
                      ) : (
                        <span
                          className={`absolute right-1.5 top-1.5 flex h-5 w-5 items-center justify-center rounded-full border transition ${
                            on
                              ? "border-accent bg-accent text-white"
                              : "border-white/80 bg-black/35 text-transparent group-hover:border-white"
                          }`}
                        >
                          <Check className="h-3 w-3" />
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>
              {filtered.length > visible.length && (
                <div className="mt-4 text-center">
                  <button
                    type="button"
                    onClick={() => setLimit((l) => l + PAGE_SIZE)}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-4 py-2 text-xs font-medium text-ink transition hover:bg-hover active:scale-[0.98]"
                  >
                    {tr(
                      `加载更多（剩余 ${n(filtered.length - visible.length)} 张）`,
                      `Load more (${n(filtered.length - visible.length)} remaining)`
                    )}
                  </button>
                </div>
              )}
            </>
          )}
        </div>

        <div className="flex items-center justify-between gap-3 border-t border-hairline px-5 py-3.5">
          <div className="flex items-center gap-2 text-xs text-ink-2">
            <span>{tr(`已选 ${n(selected.size)} 张`, `${n(selected.size)} selected`)}</span>
            {selected.size > 0 && (
              <button
                type="button"
                onClick={() => setSelected(new Set())}
                className="text-ink-3 underline-offset-2 hover:text-ink hover:underline"
              >
                {tr("清空", "Clear")}
              </button>
            )}
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg border border-hairline bg-surface px-3.5 py-2 text-xs font-medium text-ink transition hover:bg-hover active:scale-[0.98]"
            >
              {tr("取消", "Cancel")}
            </button>
            <button
              type="button"
              disabled={selected.size === 0 || saving}
              onClick={handleConfirm}
              className="inline-flex items-center gap-1.5 rounded-lg bg-ink px-4 py-2 text-xs font-medium text-canvas transition hover:opacity-90 active:scale-[0.98] disabled:opacity-40"
            >
              {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
              {tr(`加入相册（${n(selected.size)}）`, `Add to Album (${n(selected.size)})`)}
            </button>
          </div>
        </div>
      </div>
    </div>,
    document.body,
  );
}
