import { useCallback, useEffect, useMemo, useState } from "react";
import { RotateCcw, Trash2, X } from "lucide-react";
import { Asset, TrashSummary, User, Vault, assetToItem } from "../types";
import { api, formatBytes } from "../api";
import { VirtualTimeline } from "./VirtualTimeline";
import { useI18n } from "../i18n";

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

/** Shared Trash: who deleted what, 30-day countdown, one-click purge showing exactly what is freed. */
export function TrashView({ vaults, users, active, reloadKey, onOpen, onChanged, onToast }: Props) {
  const { tr, locale } = useI18n();
  const n = (v: number) => v.toLocaleString(locale);
  const [assets, setAssets] = useState<Asset[]>([]);
  const [summary, setSummary] = useState<TrashSummary>({ count: 0, stack_count: 0, total_bytes: 0 });
  const [armed, setArmed] = useState(false);
  const [purging, setPurging] = useState(false);

  const load = useCallback(async () => {
    const [list, sums] = await Promise.all([
      api<Asset[]>("/timeline?trashed=true"),
      Promise.all(vaults.map((v) => api<TrashSummary>(`/vaults/${v.id}/trash/summary`).catch(() => null))),
    ]);
    setAssets(list);
    setSummary(
      sums.reduce<TrashSummary>(
        (acc, s) => (s ? { count: acc.count + s.count, stack_count: acc.stack_count + s.stack_count, total_bytes: acc.total_bytes + s.total_bytes } : acc),
        { count: 0, stack_count: 0, total_bytes: 0 }
      )
    );
  }, [vaults]);

  useEffect(() => {
    load().catch(() => {});
  }, [load, reloadKey]);

  useEffect(() => {
    if (!armed) return;
    const t = setTimeout(() => setArmed(false), 3500);
    return () => clearTimeout(t);
  }, [armed]);

  const items = useMemo(() => assets.map(assetToItem), [assets]);
  const byId = useMemo(() => new Map(assets.map((a) => [a.id, a])), [assets]);
  const userName = (id: string | null) => users.find((u) => u.id === id)?.display_name ?? tr("某位成员", "Someone");

  async function restore(stackIds: string[]) {
    const r = await api<{ count: number }>("/trash/restore", { body: { stack_ids: stackIds, scope: "stack" } });
    onToast(tr(`已恢复 ${n(r.count)} 个文件`, `Restored ${n(r.count)} ${r.count === 1 ? "file" : "files"}`));
    await load();
    onChanged();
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
        tr(`已永久删除 ${n(r.purged)} 个文件，释放 ${freed}${fail}`, `Permanently deleted ${n(r.purged)} ${r.purged === 1 ? "file" : "files"} · freed ${freed}${fail}`),
      );
      setArmed(false);
      await load();
      onChanged();
    } catch (e) {
      onToast(tr(`清空失败：${(e as Error).message}`, `Empty Trash failed: ${(e as Error).message}`));
    } finally {
      setPurging(false);
    }
  }

  const header = (
    <div className="flex flex-wrap items-end justify-between gap-3 pb-4">
      <div>
        <h1 className="text-xl font-semibold tracking-tight text-ink">{tr("共享回收站", "Shared Trash")}</h1>
        <p className="mt-0.5 text-xs text-ink-3">
          {tr(
            "家人删除的照片会在这里保留 30 天。一键即可恢复，也可以永久清空。",
            "Anything a family member deletes waits here for 30 days. Restore with one click — or let it go for good.",
          )}
        </p>
      </div>
      {summary.count > 0 && (
        <button
          disabled={purging}
          onClick={() => (armed ? purge() : setArmed(true))}
          className={`mora-mutate inline-flex items-center gap-2 rounded-xl px-4 py-2 text-xs font-semibold transition disabled:opacity-50 ${
            armed ? "bg-danger text-white shadow-lg shadow-danger/25" : "bg-ink text-canvas hover:opacity-90"
          }`}
        >
          <Trash2 className="h-3.5 w-3.5" />
          {purging
            ? tr("正在删除…", "Deleting…")
            : armed
              ? tr("再点一次确认，磁盘上的文件将被删除", "Click again — files will be erased from disk")
              : tr(
                  `永久清空 · ${n(summary.stack_count)} 张 · ${formatBytes(summary.total_bytes)}`,
                  `Empty Trash · ${n(summary.stack_count)} ${summary.stack_count === 1 ? "item" : "items"} · ${formatBytes(summary.total_bytes)}`,
                )}
        </button>
      )}
    </div>
  );

  return (
    <VirtualTimeline
      items={items}
      active={active}
      header={header}
      emptyState={
        <div className="rounded-3xl border border-dashed border-hairline-strong bg-surface py-20 text-center text-xs text-ink-3">
          {tr("共享回收站是空的。", "Shared Trash is empty.")}
        </div>
      }
      onOpen={(_, i) => onOpen(items.map((x) => x.id), i)}
      renderOverlay={(it) => {
        const a = byId.get(it.id);
        if (!a) return null;
        const days = a.trash_expires_at ? Math.max(0, Math.ceil((new Date(a.trash_expires_at).getTime() - Date.now()) / DAY)) : 30;
        const who = userName(a.trashed_by_user_id);
        return (
          <div className="pointer-events-none absolute inset-x-1.5 bottom-1.5 flex items-center justify-between">
            <span
              title={tr(`由 ${who} 删除`, `Deleted by ${who}`)}
              className="flex h-5 w-5 items-center justify-center rounded-full bg-white/90 text-[9px] font-bold text-[#171826] shadow"
            >
              {who.slice(0, 1).toUpperCase()}
            </span>
            <span className={`rounded-full px-1.5 py-[1px] text-[9.5px] font-semibold backdrop-blur ${days <= 3 ? "bg-danger/90 text-white" : "bg-black/55 text-white"}`}>
              {tr(`${days} 天`, `${days}d`)}
            </span>
          </div>
        );
      }}
      renderBatchBar={(sel, clear) => (
        <div className="absolute bottom-5 left-1/2 z-40 flex -translate-x-1/2 items-center gap-2 rounded-2xl border border-white/10 bg-[var(--bar-bg)] px-4 py-2.5 text-xs text-[var(--bar-fg)] shadow-2xl backdrop-blur-md">
          <span className="font-semibold text-[#FFA563]">{tr(`已选 ${n(sel.length)} 张`, `${n(sel.length)} selected`)}</span>
          <button
            onClick={() => restore(sel.map((s) => s.stack_id)).then(clear)}
            className="mora-mutate inline-flex items-center gap-1.5 rounded-lg bg-emerald-500/20 px-3 py-1.5 text-emerald-300 hover:bg-emerald-500/30"
          >
            <RotateCcw className="h-3.5 w-3.5" /> {tr("恢复", "Restore")}
          </button>
          <button
            onClick={() => purge(sel.map((s) => s.stack_id)).then(clear)}
            className="mora-mutate inline-flex items-center gap-1.5 rounded-lg bg-[#E5484D]/25 px-3 py-1.5 text-[#FFA7A2] hover:bg-[#E5484D]/40"
          >
            <Trash2 className="h-3.5 w-3.5" /> {tr("永久删除", "Delete forever")}
          </button>
          <button onClick={clear} className="rounded-lg p-1 text-white/60 hover:bg-white/10">
            <X className="h-4 w-4" />
          </button>
        </div>
      )}
    />
  );
}
