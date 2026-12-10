import { useCallback, useEffect, useMemo, useState } from "react";
import { RotateCcw, Trash2, X } from "lucide-react";
import { Asset, TrashSummary, User, Vault, assetToItem } from "../types";
import { api, formatBytes } from "../api";
import { VirtualTimeline } from "./VirtualTimeline";
import { useI18n } from "../i18n";
import { ErrorBanner } from "../ui";

interface Props {
  vaults: Vault[];
  users: User[];
  active: boolean;
  reloadKey: number;
  onOpen: (ids: string[], index: number) => void;
  onChanged: () => void;
  onToast: (msg: string) => void;
}

const DAY = 86_400_000;

/** Trash: 30-day countdown, one-click restore, two-step confirmed permanent delete. */
export function TrashView({ vaults, users, active, reloadKey, onOpen, onChanged, onToast }: Props) {
  const { tr, locale } = useI18n();
  const n = (v: number) => v.toLocaleString(locale);
  const [assets, setAssets] = useState<Asset[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [summary, setSummary] = useState<TrashSummary>({ count: 0, stack_count: 0, total_bytes: 0 });
  const [armed, setArmed] = useState(false);
  const [batchArmed, setBatchArmed] = useState(false);
  const [purging, setPurging] = useState(false);

  const load = useCallback(async () => {
    setError(null);
    try {
      const [list, sums] = await Promise.all([
        api<Asset[]>("/timeline?trashed=true"),
        Promise.all(vaults.map((v) => api<TrashSummary>(`/vaults/${v.id}/trash/summary`))),
      ]);
      setAssets(list);
      setSummary(
        sums.reduce<TrashSummary>(
          (acc, s) => ({ count: acc.count + s.count, stack_count: acc.stack_count + s.stack_count, total_bytes: acc.total_bytes + s.total_bytes }),
          { count: 0, stack_count: 0, total_bytes: 0 }
        )
      );
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setLoading(false);
    }
  }, [vaults]);

  useEffect(() => {
    load();
  }, [load, reloadKey]);

  useEffect(() => {
    if (!armed) return;
    const t = setTimeout(() => setArmed(false), 3500);
    return () => clearTimeout(t);
  }, [armed]);

  useEffect(() => {
    if (!batchArmed) return;
    const t = setTimeout(() => setBatchArmed(false), 3500);
    return () => clearTimeout(t);
  }, [batchArmed]);

  const items = useMemo(() => assets.map(assetToItem), [assets]);
  const byId = useMemo(() => new Map(assets.map((a) => [a.id, a])), [assets]);
  const userName = (id: string | null) => users.find((u) => u.id === id)?.display_name ?? tr("某位成员", "Someone");

  async function restore(stackIds: string[]) {
    try {
      const r = await api<{ count: number }>("/trash/restore", { body: { stack_ids: stackIds, scope: "stack" } });
      onToast(tr(`已恢复 ${n(r.count)} 个文件`, `Restored ${n(r.count)} ${r.count === 1 ? "file" : "files"}`));
      await load();
      onChanged();
    } catch (e) {
      onToast(tr(`恢复失败：${(e as Error).message}`, `Restore failed: ${(e as Error).message}`));
    }
  }

  async function purge(stackIds?: string[]) {
    setPurging(true);
    try {
      const r = await api<{ purged: number; freed_bytes: number; failed: { asset_id: string; error: string }[] }>("/trash/purge", {
        body: stackIds ? { stack_ids: stackIds } : {},
      });
      const freed = formatBytes(r.freed_bytes);
      const fail = r.failed.length
        ? tr(`，${n(r.failed.length)} 个失败：${r.failed[0].error}`, ` · ${n(r.failed.length)} failed: ${r.failed[0].error}`)
        : "";
      onToast(
        tr(
          `已永久删除 ${n(r.purged)} 个文件，释放 ${freed}${fail}`,
          `Permanently deleted ${n(r.purged)} ${r.purged === 1 ? "file" : "files"} · freed ${freed}${fail}`
        )
      );
      setArmed(false);
      setBatchArmed(false);
      await load();
      onChanged();
    } catch (e) {
      onToast(tr(`删除失败：${(e as Error).message}`, `Delete failed: ${(e as Error).message}`));
    } finally {
      setPurging(false);
    }
  }

  const header = (
    <div className="space-y-3 pb-4">
      {error && assets.length > 0 && (
        <ErrorBanner message={tr(`回收站没能刷新：${error}`, `Couldn't refresh Trash: ${error}`)} onRetry={load} />
      )}
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-ink">{tr("回收站", "Trash")}</h1>
          <p className="mt-0.5 text-xs text-ink-3">
            {tr("删除的照片会在此保留 30 天，到期前可随时恢复。", "Deleted photos stay here for 30 days and can be restored anytime.")}
          </p>
        </div>
        {summary.count > 0 && (
          <button
            disabled={purging}
            onClick={() => (armed ? purge() : setArmed(true))}
            className={`mora-mutate inline-flex items-center gap-2 rounded-lg px-4 py-2 text-xs font-semibold transition active:scale-[0.98] disabled:opacity-50 ${
              armed ? "bg-danger text-white" : "bg-ink text-canvas hover:opacity-90"
            }`}
          >
            <Trash2 className="h-3.5 w-3.5" />
            {purging
              ? tr("正在删除…", "Deleting…")
              : armed
                ? tr("再次点击确认，磁盘文件将被永久删除", "Click again — files will be erased from disk")
                : tr(
                    `永久清空 · ${n(summary.stack_count)} 张 · ${formatBytes(summary.total_bytes)}`,
                    `Empty Trash · ${n(summary.stack_count)} ${summary.stack_count === 1 ? "item" : "items"} · ${formatBytes(summary.total_bytes)}`
                  )}
          </button>
        )}
      </div>
    </div>
  );

  return (
    <VirtualTimeline
      items={items}
      active={active}
      loading={loading}
      header={header}
      emptyState={
        error ? (
          <ErrorBanner className="mr-9" message={tr(`加载回收站失败：${error}`, `Failed to load Trash: ${error}`)} onRetry={load} />
        ) : (
          <div className="flex flex-col items-center justify-center py-24 text-center">
            <Trash2 className="h-8 w-8 text-ink-3" />
            <p className="mt-3 text-sm font-medium text-ink">{tr("回收站是空的", "Trash is empty")}</p>
            <p className="mt-1 text-xs text-ink-3">
              {tr("删除的照片会先进入这里保留 30 天。", "Deleted photos wait here for 30 days before removal.")}
            </p>
          </div>
        )
      }
      onOpen={(_, i) => onOpen(items.map((x) => x.id), i)}
      renderOverlay={(it) => {
        const a = byId.get(it.id);
        if (!a) return null;
        const days = a.trash_expires_at ? Math.max(0, Math.ceil((new Date(a.trash_expires_at).getTime() - Date.now()) / DAY)) : 30;
        const who = userName(a.trashed_by_user_id);
        return (
          <div className="pointer-events-none absolute inset-x-1.5 bottom-1.5 flex items-center justify-between">
            {users.length > 1 ? (
              <span
                title={tr(`由 ${who} 删除`, `Deleted by ${who}`)}
                className="flex h-5 w-5 items-center justify-center rounded-full bg-white/90 text-[11px] font-semibold text-darkroom-ink shadow"
              >
                {who.slice(0, 1).toUpperCase()}
              </span>
            ) : (
              <span />
            )}
            <span
              className={`rounded-full px-1.5 py-[1px] text-[11px] font-medium backdrop-blur ${
                days <= 3 ? "bg-danger/90 text-white" : "bg-black/60 text-white"
              }`}
            >
              {tr(`${days} 天`, `${days}d`)}
            </span>
          </div>
        );
      }}
      renderBatchBar={(sel, clear) => (
        <div className="mora-toast absolute bottom-5 left-1/2 z-40 flex -translate-x-1/2 items-center gap-2 rounded-2xl border border-white/10 bg-bar px-4 py-2 text-xs text-bar-fg shadow-2xl backdrop-blur-md">
          <span className="font-semibold text-darkroom-warm">{tr(`已选 ${n(sel.length)} 张`, `${n(sel.length)} selected`)}</span>
          <button
            disabled={purging}
            onClick={() => restore(sel.map((s) => s.stack_id)).then(clear)}
            className="mora-mutate inline-flex items-center gap-1.5 rounded-lg bg-white/15 px-3 py-1.5 font-medium text-white transition hover:bg-white/25 active:scale-[0.98] disabled:opacity-50"
          >
            <RotateCcw className="h-3.5 w-3.5" /> {tr("恢复", "Restore")}
          </button>
          <button
            disabled={purging}
            onClick={() => {
              if (!batchArmed) {
                setBatchArmed(true);
                return;
              }
              purge(sel.map((s) => s.stack_id)).then(clear);
            }}
            className={`mora-mutate inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 font-medium transition active:scale-[0.98] disabled:opacity-50 ${
              batchArmed ? "bg-danger text-white" : "bg-danger/25 text-white/95 hover:bg-danger/40"
            }`}
          >
            <Trash2 className="h-3.5 w-3.5" />
            {batchArmed
              ? tr(`确认永久删除 ${n(sel.length)} 张`, `Confirm delete ${n(sel.length)}`)
              : tr("永久删除", "Delete forever")}
          </button>
          <button
            onClick={() => {
              setBatchArmed(false);
              clear();
            }}
            className="rounded-lg p-1 text-white/60 transition hover:bg-white/10 hover:text-white"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      )}
    />
  );
}
