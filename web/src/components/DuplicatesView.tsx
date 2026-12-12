import { useEffect, useState } from "react";
import { Check, Copy, Trash2 } from "lucide-react";
import { api, formatBytes, media } from "../api";
import { useI18n } from "../i18n";
import type { DuplicateGroup, DuplicateItem, DuplicatesResponse } from "../types";
import { ErrorBanner, FadeImage } from "../ui";

type Mode = "all" | "exact" | "similar";
interface Props {
  reloadKey: number;
  onOpen: (ids: string[], index: number) => void;
  onTrash: (items: DuplicateItem[]) => Promise<void>;
  onToast: (message: string) => void;
}

export function DuplicatesView({ reloadKey, onOpen, onTrash, onToast }: Props) {
  const { tr, locale } = useI18n();
  const [mode, setMode] = useState<Mode>("all");
  const [threshold, setThreshold] = useState(97.5);
  const [response, setResponse] = useState<DuplicatesResponse>();
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(0);
  const [pending, setPending] = useState<string>();
  const [loading, setLoading] = useState(true);
  const [choices, setChoices] = useState<Record<string, Set<string>>>({});
  const query = `mode=${mode}&threshold=${(threshold / 100).toFixed(3)}&limit=60`;

  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    setLoading(true);
    setError("");
    const timer = window.setTimeout(() => {
      api<DuplicatesResponse>(`/library/duplicates?${query}`, { signal })
        .then(result => { if (!signal.aborted) setResponse(result); })
        .catch(e => { if (!signal.aborted) setError(e.message); })
        .finally(() => { if (!signal.aborted) setLoading(false); });
    }, 220);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [query, reloadKey, retry]);

  async function resolve(group: DuplicateGroup, items: DuplicateItem[]) {
    if (pending || !items.length || items.length >= group.items.length) return;
    setPending(group.id);
    try {
      await onTrash(items);
      setResponse(prev => prev && ({
        ...prev,
        groups: prev.groups.filter(g => g.id !== group.id),
        total_groups: Math.max(0, prev.total_groups - 1),
        total_reclaimable_bytes: Math.max(0, prev.total_reclaimable_bytes - group.reclaimable_bytes),
      }));
      setChoices(prev => {
        const next = { ...prev };
        delete next[group.id];
        return next;
      });
    } catch (e) {
      onToast(tr(`未能移入回收站，${(e as Error).message}`, `Could not move to Trash. ${(e as Error).message}`));
    } finally {
      setPending(undefined);
    }
  }

  return (
    <div className="space-y-5 text-ink" aria-busy={loading}>
      <div className="flex flex-wrap items-baseline justify-between gap-2">
        <h1 className="text-xl font-semibold tracking-tight">{tr("重复整理", "Duplicates")}</h1>
        {response && !error && (
          <p className="text-xs tabular-nums text-ink-2">
            {tr(`${response.total_groups.toLocaleString(locale)} 组`, `${response.total_groups.toLocaleString(locale)} ${response.total_groups === 1 ? "group" : "groups"}`)}
            {" · "}{tr("可释放", "Reclaimable")} {formatBytes(response.total_reclaimable_bytes)}
          </p>
        )}
      </div>
      <div className="flex flex-wrap items-center gap-4">
        <div className="flex gap-1 rounded-full bg-surface-2 p-1">
          {(["all", "exact", "similar"] as const).map(value => (
            <button key={value} aria-pressed={mode === value} disabled={!!pending} onClick={() => setMode(value)}
              className={`rounded-full px-3 py-1.5 text-xs font-medium transition ${mode === value ? "bg-surface text-ink shadow-sm" : "text-ink-2 hover:text-ink"}`}>
              {value === "all" ? tr("全部", "All") : value === "exact" ? tr("完全相同", "Exact") : tr("相似连拍", "Bursts")}
            </button>
          ))}
        </div>
        <label className="flex items-center gap-2 text-xs tabular-nums text-ink-2">
          {tr("相似度", "Similarity")}
          <input type="range" min={92} max={99.5} step={0.5} value={threshold} disabled={mode === "exact" || !!pending}
            onChange={e => setThreshold(Number(e.target.value))} className="w-32 accent-accent disabled:opacity-40" />
          {threshold}%
        </label>
      </div>
      {error && <ErrorBanner message={error} onRetry={() => setRetry(n => n + 1)} />}
      {!error && (!response || response.groups.length === 0) && loading && <p role="status" className="text-sm text-ink-2">{tr("正在检查图库…", "Checking your library…")}</p>}
      {pending && response?.groups.length === 1 && <p role="status" className="text-sm text-ink-2">{tr("正在移入回收站…", "Moving to Trash…")}</p>}
      {!loading && !pending && !error && response?.groups.length === 0 && (
        <div className="py-20 text-center text-sm text-ink-2">
          <Copy className="mx-auto mb-3 size-7 text-ink-3" />
          {tr("当前条件下没有重复照片", "No duplicates match these settings.")}
        </div>
      )}
      {!error && response?.groups.map(group => {
        if (pending === group.id || group.items.length < 2) return null;
        const ids = group.items.map(item => item.id);
        const keep = choices[group.id] ?? new Set([ids.includes(group.recommended_keep_id) ? group.recommended_keep_id : ids[0]]);
        const remove = group.items.filter(item => !keep.has(item.id));
        const folder = group.items.find(item => item.trip_folder)?.trip_folder;
        const date = group.captured_at || group.items[0].captured_at;
        const percent = Math.round(group.similarity * 100);
        return (
          <section key={group.id} className="space-y-3 rounded-2xl border border-hairline bg-surface p-3 sm:p-4">
            <header className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex min-w-0 flex-wrap items-center gap-2 text-xs text-ink-2">
                <h2 className="rounded-full bg-surface-2 px-2.5 py-1 font-medium text-ink">
                  {group.kind === "exact" ? tr("完全相同", "Exact") : tr(`连拍 · ${percent}%`, `Burst · ${percent}%`)}
                </h2>
                {date && <time>{new Date(date).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" })}</time>}
                {folder && <span className="max-w-56 truncate">{folder}</span>}
              </div>
              <button className="rounded-lg bg-ink px-3 py-2 text-xs font-medium text-canvas transition hover:opacity-90 disabled:opacity-40"
                disabled={!!pending || loading || !remove.length || remove.length === ids.length} onClick={() => resolve(group, remove)}>
                {tr(`保留已选，移出 ${remove.length} 张到回收站`, `Keep selected, trash ${remove.length}`)}
              </button>
            </header>
            <div className="flex gap-3 overflow-x-auto p-1">
              {group.items.map((item, i) => {
                const kept = keep.has(item.id);
                return (
                  <div key={item.id} className="w-[44%] min-w-32 max-w-72 shrink-0 space-y-2 sm:w-60">
                    <button className="block aspect-[4/3] w-full overflow-hidden rounded-xl bg-surface-2" onClick={() => onOpen(ids, i)}>
                      <FadeImage src={media.thumb(item.id)} alt={item.original_filename} loading="lazy" className="h-full w-full object-cover" />
                    </button>
                    <button aria-pressed={kept} disabled={kept && remove.length === ids.length - 1}
                      className={`inline-flex items-center gap-1 rounded-full px-3 py-1.5 text-xs font-medium ${kept ? "bg-accent-soft text-accent" : "bg-surface-2 text-ink-2 hover:bg-hover"}`}
                      onClick={() => {
                        const next = new Set(keep);
                        if (kept) next.delete(item.id);
                        else next.add(item.id);
                        setChoices(prev => ({ ...prev, [group.id]: next }));
                      }}>
                      {kept ? <Check size={14} /> : <Trash2 size={14} />}
                      {kept ? tr("保留", "Keep") : tr("待移出", "To trash")}
                    </button>
                    <p className="truncate text-xs font-medium" title={item.original_filename}>{item.original_filename}</p>
                    <p className="text-[11px] tabular-nums text-ink-2">
                      {item.width && item.height ? `${item.width}×${item.height} · ` : ""}{formatBytes(item.file_size)}
                    </p>
                    <div className="flex flex-wrap gap-1 text-[11px] text-ink-2">
                      {[
                        item.has_raw ? (item.stack_count > 1 ? "RAW+JPG" : "RAW") : item.original_filename.match(/\.([a-z0-9]{2,6})$/i)?.[1].toUpperCase(),
                        item.has_recipe && tr("暗房", "Darkroom"),
                        item.has_edit && tr("成片", "Edited"),
                        item.is_favorite && tr("收藏", "Favorite"),
                      ].map(label => label && <span key={label} className="rounded-lg bg-surface-2 px-1.5 py-0.5">{label}</span>)}
                      {item.is_blurry && <span className="rounded-lg bg-warm/15 px-1.5 py-0.5 text-ink">{tr("可能模糊", "Possibly blurry")}</span>}
                    </div>
                  </div>
                );
              })}
            </div>
          </section>
        );
      })}
    </div>
  );
}
