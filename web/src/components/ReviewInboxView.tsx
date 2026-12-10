import { useEffect, useMemo, useState } from "react";
import { Check, ChevronLeft, ChevronRight, Inbox, X } from "lucide-react";
import { ReviewProposal } from "../types";
import { api, isTyping, media } from "../api";
import { prettyStock } from "../darkroom";
import { WebGLLutCanvas } from "./WebGLLutCanvas";
import { useI18n } from "../i18n";

type Tr = (zh: string, en: string) => string;

interface ReviewInboxViewProps {
  reviews: ReviewProposal[];
  activeUserId: string;
  /** Keyboard triage only while the inbox is the active surface. */
  active: boolean;
  onRefresh: () => Promise<void>;
  onToast: (msg: string) => void;
}

const KIND_TITLE: Record<string, [string, string]> = {
  keep_or_drop: ["红圈样张", "Red-Circle Contact Sheet"],
  story_album: ["故事相册", "Story Album"],
  film_recommendation: ["胶片推荐", "Film Roll"],
  add_tags: ["添加标签", "Add Tags"],
  set_caption: ["描述", "Caption"],
  apply_recipe: ["胶片配方", "Film Recipe"],
  create_album: ["相册", "Album"],
  suggest_trash: ["建议删除", "Trash Candidates"],
};

const kindTitle = (kind: string, tr: Tr) => (KIND_TITLE[kind] ? tr(...KIND_TITLE[kind]) : kind);

const ids = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
const str = (v: unknown, d = "") => (typeof v === "string" ? v : d);

function approveLabel(r: ReviewProposal, tr: Tr): string {
  switch (r.kind) {
    case "keep_or_drop": {
      const n = ids(r.payload.drop_ids).length || r.target_asset_ids.length;
      return tr(`${n} 张移入回收站`, `Move ${n} to Trash`);
    }
    case "story_album":
      return tr("建相册", "Create album");
    case "film_recommendation": {
      const stock = prettyStock(str(r.payload.stock, "kodak_portra_400"));
      return tr(`装上 ${stock}`, `Load ${stock}`);
    }
    default:
      return tr("批准", "Approve");
  }
}

export function ReviewInboxView({ reviews, activeUserId, active, onRefresh, onToast }: ReviewInboxViewProps) {
  const { tr, locale } = useI18n();
  const n = (v: number) => v.toLocaleString(locale);
  const [scanning, setScanning] = useState(false);
  const [cursor, setCursor] = useState(0);
  const [busy, setBusy] = useState(false);

  const pending = useMemo(() => reviews.filter((r) => r.status === "pending"), [reviews]);
  const resolved = reviews.filter((r) => r.status !== "pending");
  const current = pending[Math.min(cursor, pending.length - 1)];

  useEffect(() => {
    if (cursor > 0 && cursor >= pending.length) setCursor(Math.max(0, pending.length - 1));
  }, [cursor, pending.length]);

  async function resolve(proposal: ReviewProposal, approve: boolean) {
    if (!activeUserId || busy) return;
    setBusy(true);
    try {
      await api(`/reviews/${proposal.id}/resolve`, { body: { actor_user_id: activeUserId, approve } });
      const kind = kindTitle(proposal.kind, tr);
      const count = n(proposal.target_asset_ids.length);
      if (!approve) onToast(tr(`已跳过：${kind}`, `Skipped · ${kind}`));
      else if (proposal.kind === "keep_or_drop") {
        const d = n(ids(proposal.payload.drop_ids).length);
        onToast(tr(`${d} 张已移入回收站，30 天内可恢复`, `${d} moved to Trash · restorable for 30 days`));
      } else if (proposal.kind === "story_album") {
        const t = str(proposal.payload.title, tr("故事", "Story"));
        onToast(tr(`已建相册“${t}”`, `Created album “${t}”`));
      } else if (proposal.kind === "film_recommendation") {
        const stock = prettyStock(str(proposal.payload.stock));
        onToast(tr(`已为 ${count} 张照片应用 ${stock}（原片已保留）`, `Applied ${stock} to ${count} photos (originals kept)`));
      } else onToast(tr(`已对 ${count} 张照片应用“${kind}”`, `Applied ${kind} to ${count} photo(s)`));
      await onRefresh();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    if (!active) return;
    function onKey(e: KeyboardEvent) {
      if (isTyping(e) || e.metaKey || e.ctrlKey || e.altKey || !current) return;
      const k = e.key.toLowerCase();
      if (k === "a") resolve(current, true);
      else if (k === "r") resolve(current, false);
      else if (e.key === "ArrowLeft") setCursor((c) => Math.max(0, c - 1));
      else if (e.key === "ArrowRight") setCursor((c) => Math.min(pending.length - 1, c + 1));
      else return;
      e.preventDefault();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  async function runLocalScan() {
    setScanning(true);
    try {
      const created = await api<ReviewProposal[]>("/agent/curate", { method: "POST" });
      onToast(
        created.length
          ? tr(`生成了 ${n(created.length)} 条新建议`, `${n(created.length)} new suggestion(s)`)
          : tr("暂时没有新的整理建议，可先在“设置”中分析照片", "No new suggestions yet — analyze your library in Settings first"),
      );
      await onRefresh();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setScanning(false);
    }
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-ink">{tr("审片箱", "Review Inbox")}</h1>
          <p className="mt-0.5 text-xs text-ink-3">
            {tr("所有整理建议都会先停留在这里，批准前不会改动任何照片。", "Suggestions wait here — nothing changes until you approve.")} <Kbd>A</Kbd>{" "}
            {tr("批准", "approve")} · <Kbd>R</Kbd> {tr("跳过", "skip")} · <Kbd>←</Kbd>
            <Kbd>→</Kbd> {tr("翻看", "browse")}
          </p>
        </div>
        <button
          disabled={scanning}
          onClick={runLocalScan}
          className="mora-mutate rounded-lg border border-hairline bg-surface px-3.5 py-2 text-xs font-medium text-ink transition hover:bg-hover active:scale-[0.98] disabled:opacity-50"
        >
          {scanning ? tr("筛选中…", "Scanning…") : tr("筛选相似与模糊照片", "Scan duplicates & blur")}
        </button>
      </div>

      {!current ? (
        <div className="flex flex-col items-center justify-center py-20 text-center">
          <Inbox className="h-8 w-8 text-ink-3" />
          <p className="mt-3 text-sm font-medium text-ink">{tr("审片箱已清空", "Review Inbox is clear")}</p>
          <p className="mt-1 text-xs text-ink-3">
            {tr("打开一趟旅行、一个相册或选中多张照片，点击“交给 Mora 选片”即可生成整理建议。", "Open a trip, album, or selection and choose “Curate photos” to get suggestions.")}
          </p>
        </div>
      ) : (
        <section className="space-y-3">
          <div className="flex items-center justify-between text-xs text-ink-3">
            <span className="tabular-nums">
              {tr(
                `第 ${Math.min(cursor, pending.length - 1) + 1} / ${pending.length} 条待审`,
                `${Math.min(cursor, pending.length - 1) + 1} / ${pending.length} awaiting`,
              )}
            </span>
            <span className="flex gap-1">
              <button
                disabled={cursor === 0}
                onClick={() => setCursor((c) => c - 1)}
                className="rounded-lg border border-hairline bg-surface p-1.5 text-ink transition hover:bg-hover disabled:opacity-30"
              >
                <ChevronLeft className="h-3.5 w-3.5" />
              </button>
              <button
                disabled={cursor >= pending.length - 1}
                onClick={() => setCursor((c) => c + 1)}
                className="rounded-lg border border-hairline bg-surface p-1.5 text-ink transition hover:bg-hover disabled:opacity-30"
              >
                <ChevronRight className="h-3.5 w-3.5" />
              </button>
            </span>
          </div>

          <article key={current.id} className="mora-view-enter overflow-hidden rounded-2xl border border-hairline bg-surface text-ink">
            <header className="flex flex-wrap items-baseline justify-between gap-2 px-5 pt-4">
              <h2 className="text-sm font-semibold">{kindTitle(current.kind, tr)}</h2>
              <span className="text-[11px] text-ink-3">
                {tr(`${n(current.target_asset_ids.length)} 张照片`, `${n(current.target_asset_ids.length)} photos`)}
              </span>
            </header>
            <p className="px-5 pt-1 text-xs text-ink-2">{current.rationale}</p>
            <div className="px-5 py-4">
              {current.kind === "keep_or_drop" ? (
                <RedCircleSheet p={current} />
              ) : current.kind === "story_album" ? (
                <StoryAlbum p={current} />
              ) : current.kind === "film_recommendation" ? (
                <FilmRoll p={current} />
              ) : (
                <LegacyPreview p={current} />
              )}
            </div>
            <footer className="mora-mutate flex justify-end gap-2 border-t border-hairline bg-surface-2 px-5 py-3">
              <button
                disabled={busy}
                onClick={() => resolve(current, false)}
                className="inline-flex items-center gap-1.5 rounded-xl border border-hairline-strong bg-surface px-3.5 py-2 text-xs font-medium text-ink-2 transition hover:bg-hover hover:text-ink disabled:opacity-50"
              >
                <X className="h-3.5 w-3.5" /> {tr("跳过", "Skip")} <Kbd>R</Kbd>
              </button>
              <button
                disabled={busy}
                onClick={() => resolve(current, true)}
                className="inline-flex items-center gap-1.5 rounded-lg bg-ink px-3.5 py-2 text-xs font-medium text-canvas transition hover:opacity-90 active:scale-[0.98] disabled:opacity-50"
              >
                <Check className="h-3.5 w-3.5" /> {approveLabel(current, tr)} <Kbd inverted>A</Kbd>
              </button>
            </footer>
          </article>
        </section>
      )}

      {resolved.length > 0 && (
        <section className="space-y-2">
          <h2 className="text-xs font-semibold uppercase tracking-wider text-ink-3">{tr("历史", "History")}</h2>
          <div className="divide-y divide-hairline rounded-2xl border border-hairline bg-surface px-4 text-ink">
            {resolved.map((r) => (
              <div key={r.id} className="flex items-center justify-between gap-3 py-2.5 text-xs">
                <div className="min-w-0 truncate">
                  <span className="font-medium">{kindTitle(r.kind, tr)}</span>
                  <span className="ml-2 text-ink-3">{r.rationale}</span>
                </div>
                <span
                  className={`shrink-0 rounded-full px-2 py-0.5 text-[11px] font-medium ${
                    r.status === "approved" ? "bg-emerald-500/12 text-emerald-700 dark:text-emerald-300" : "bg-hover text-ink-3"
                  }`}
                >
                  {r.status === "approved" ? tr("已批准", "Approved") : tr("已跳过", "Skipped")}
                </span>
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}

function Kbd({ children, inverted }: { children: React.ReactNode; inverted?: boolean }) {
  return (
    <kbd className={`mx-0.5 rounded-[4px] px-1 font-mono text-[11px] ${inverted ? "bg-canvas/20 text-canvas/80" : "bg-hover text-ink-3"}`}>{children}</kbd>
  );
}

/* ------------------------------------------------------------------ keep_or_drop */

function RedCircleSheet({ p }: { p: ReviewProposal }) {
  const groups = Array.isArray(p.payload.groups)
    ? (p.payload.groups as { keep_ids?: unknown; drop_ids?: unknown; rationale?: unknown }[])
    : [{ keep_ids: p.payload.keep_ids, drop_ids: p.payload.drop_ids ?? p.target_asset_ids }];
  return (
    <div className="space-y-2 rounded-lg border border-hairline bg-darkroom-tray p-3">
      {groups.map((g, gi) => {
        const keep = ids(g.keep_ids);
        const drop = ids(g.drop_ids);
        return (
          <div key={gi} className="space-y-1">
            <div className="mora-scroll flex gap-1.5 overflow-x-auto">
              {[...keep.map((id) => ({ id, keep: true })), ...drop.map((id) => ({ id, keep: false }))].map(({ id, keep: k }) => (
                <div key={id} className="relative h-24 shrink-0">
                  <img src={media.thumb(id, 320)} alt="" className={`h-full w-auto min-w-[4rem] object-cover ${k ? "" : "opacity-45 grayscale-[40%]"}`} />
                  {k ? (
                    <svg viewBox="0 0 100 100" preserveAspectRatio="none" className="pointer-events-none absolute -inset-1 h-[calc(100%+0.5rem)] w-[calc(100%+0.5rem)]">
                      <path
                        d="M52 6 C80 5 96 24 95 50 C94 78 74 95 49 95 C22 95 5 76 6 49 C7 25 24 8 56 9"
                        fill="none"
                        stroke="#E3342F"
                        strokeWidth="3.2"
                        strokeLinecap="round"
                        vectorEffect="non-scaling-stroke"
                      />
                    </svg>
                  ) : (
                    <svg viewBox="0 0 100 100" preserveAspectRatio="none" className="pointer-events-none absolute inset-0 h-full w-full">
                      <path d="M30 30 L70 70 M70 30 L30 70" stroke="#E3342F" strokeOpacity="0.7" strokeWidth="2" strokeLinecap="round" vectorEffect="non-scaling-stroke" />
                    </svg>
                  )}
                </div>
              ))}
            </div>
            {typeof g.rationale === "string" && g.rationale && <div className="text-xs leading-relaxed text-darkroom-parchment/75">{g.rationale}</div>}
          </div>
        );
      })}
    </div>
  );
}

/* ------------------------------------------------------------------ story_album */

function StoryAlbum({ p }: { p: ReviewProposal }) {
  const { tr, locale } = useI18n();
  const picks = ids(p.payload.asset_ids).length ? ids(p.payload.asset_ids) : p.target_asset_ids;
  const cover = str(p.payload.cover_asset_id) || picks[0];
  return (
    <div className="space-y-2">
      {cover && (
        <div className="relative overflow-hidden rounded-xl border border-hairline bg-neutral-900">
          <img src={media.thumb(cover, 1440)} alt="" className="max-h-80 w-full object-cover" />
          <div className="absolute inset-x-0 bottom-0 bg-gradient-to-t from-black/70 to-transparent px-4 pb-3 pt-10">
            <div className="text-lg font-semibold text-white">{str(p.payload.title, tr("故事", "Story"))}</div>
            <div className="text-[11px] text-white/70">
              {tr(`${picks.length.toLocaleString(locale)} 张照片`, `${picks.length.toLocaleString(locale)} photos`)}
            </div>
          </div>
        </div>
      )}
      <div className="mora-scroll flex gap-1 overflow-x-auto">
        {picks.map((id) => (
          <img key={id} src={media.thumb(id, 240)} alt="" className={`h-14 w-auto min-w-[2.5rem] shrink-0 rounded-[4px] object-cover ${id === cover ? "ring-2 ring-accent" : ""}`} />
        ))}
      </div>
    </div>
  );
}

/* ------------------------------------------------------------------ film_recommendation */

function FilmRoll({ p }: { p: ReviewProposal }) {
  const { tr } = useI18n();
  const stock = str(p.payload.stock, "kodak_portra_400");
  const alternatives = ids(p.payload.alternatives);
  const [preview, setPreview] = useState<string | null>(null);
  const targets = ids(p.payload.target_asset_ids).length ? ids(p.payload.target_asset_ids) : p.target_asset_ids;
  const sample = str(p.payload.sample_asset_id);
  const frames = [...new Set([sample, ...targets].filter(Boolean))].slice(0, 3);
  const live = preview ?? stock;
  return (
    <div className="space-y-3">
      <div className="grid grid-cols-3 gap-1.5 rounded-lg border border-hairline bg-darkroom-tray p-2">
        {frames.map((id) => (
          <FilmFrame key={id} id={id} stock={live} />
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
        <button
          type="button"
          onClick={() => setPreview(null)}
          className={`rounded-lg px-2 py-1 font-medium transition ${!preview ? "bg-ink text-canvas" : "border border-hairline text-ink-2 hover:text-ink"}`}
        >
          {prettyStock(stock)}
        </button>
        {alternatives.map((a) => (
          <button
            type="button"
            key={a}
            onClick={() => setPreview((cur) => (cur === a ? null : a))}
            onMouseEnter={() => setPreview(a)}
            onMouseLeave={() => setPreview(null)}
            className={`rounded-lg border px-2 py-1 transition ${
              preview === a ? "border-ink bg-ink text-canvas" : "border-hairline text-ink-2 hover:border-hairline-strong hover:text-ink"
            }`}
          >
            {prettyStock(a)}
          </button>
        ))}
        <span className="text-ink-3">
          {preview
            ? tr(`正在预览 ${prettyStock(preview)}，批准后应用的是 ${prettyStock(stock)}`, `Previewing ${prettyStock(preview)} · approve applies ${prettyStock(stock)}`)
            : tr("点选或悬停胶片名可对比效果", "Click or hover a film stock to compare")}
        </span>
      </div>
    </div>
  );
}

function FilmFrame({ id, stock }: { id: string; stock: string }) {
  const [ratio, setRatio] = useState(1.5);
  const [peek, setPeek] = useState(false);
  return (
    <div
      className="relative flex items-center justify-center overflow-hidden"
      onMouseEnter={() => setPeek(true)}
      onMouseLeave={() => setPeek(false)}
      style={{ aspectRatio: "3 / 2" }}
    >
      <div className="relative max-h-full max-w-full" style={{ aspectRatio: String(ratio), height: ratio < 1.5 ? "100%" : undefined, width: ratio >= 1.5 ? "100%" : undefined }}>
        <WebGLLutCanvas
          imageUrl={media.thumb(id, 720)}
          lutUrl={peek ? null : `/api/v1/darkroom/preset-luts/${stock}`}
          onImageSize={(w, h) => setRatio(w / h)}
          className="absolute inset-0 h-full w-full"
        />
      </div>
    </div>
  );
}

/* ------------------------------------------------------------------ add_tags / set_caption / apply_recipe / create_album / suggest_trash */

function LegacyPreview({ p }: { p: ReviewProposal }) {
  const tags = ids(p.payload.tags);
  const caption = str(p.payload.caption);
  const title = str(p.payload.title);
  const stock = str((p.payload.params as Record<string, unknown> | undefined)?.film_stock);
  return (
    <div className="space-y-2">
      {(tags.length > 0 || caption || title || stock) && (
        <div className="flex flex-wrap gap-1.5 text-[11px]">
          {title && <span className="rounded-lg bg-hover px-2 py-0.5 font-medium">{title}</span>}
          {stock && <span className="rounded-lg bg-hover px-2 py-0.5">{prettyStock(stock)}</span>}
          {tags.map((t) => (
            <span key={t} className="rounded-lg bg-hover px-2 py-0.5">
              #{t}
            </span>
          ))}
          {caption && <span className="italic text-ink-2">“{caption}”</span>}
        </div>
      )}
      <div className="flex flex-wrap gap-1.5">
        {p.target_asset_ids.slice(0, 12).map((aid) => (
          <img key={aid} src={media.thumb(aid, 240)} alt="" className={`h-16 w-16 rounded-lg object-cover ${p.kind === "suggest_trash" ? "opacity-60" : ""}`} />
        ))}
        {p.target_asset_ids.length > 12 && (
          <span className="flex h-16 items-center px-2 text-[11px] text-ink-3">+{p.target_asset_ids.length - 12}</span>
        )}
      </div>
    </div>
  );
}
