import { useEffect, useMemo, useState } from "react";
import { Check, ChevronLeft, ChevronRight, Inbox, X } from "lucide-react";
import { ReviewProposal } from "../types";
import { api, isTyping, media } from "../api";
import { prettyStock } from "../darkroom";
import { WebGLLutCanvas } from "./WebGLLutCanvas";

interface ReviewInboxViewProps {
  reviews: ReviewProposal[];
  activeUserId: string;
  /** Keyboard triage only while the inbox is the active surface. */
  active: boolean;
  onRefresh: () => Promise<void>;
  onToast: (msg: string) => void;
}

const KIND_TITLE: Record<string, string> = {
  keep_or_drop: "Red-Circle Contact Sheet",
  story_album: "Story Album",
  film_recommendation: "Film Roll",
  add_tags: "Add Tags",
  set_caption: "Caption",
  apply_recipe: "Film Recipe",
  create_album: "Album",
  suggest_trash: "Trash Candidates",
};

const ids = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : []);
const str = (v: unknown, d = "") => (typeof v === "string" ? v : d);

function approveLabel(r: ReviewProposal): string {
  switch (r.kind) {
    case "keep_or_drop":
      return `移入回收站 ${ids(r.payload.drop_ids).length || r.target_asset_ids.length} 张`;
    case "story_album":
      return "建相册";
    case "film_recommendation":
      return `装 ${prettyStock(str(r.payload.stock, "kodak_portra_400"))}`;
    default:
      return "Approve";
  }
}

export function ReviewInboxView({ reviews, activeUserId, active, onRefresh, onToast }: ReviewInboxViewProps) {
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
      if (!approve) onToast(`已跳过 · ${KIND_TITLE[proposal.kind] ?? proposal.kind}`);
      else if (proposal.kind === "keep_or_drop") onToast(`${ids(proposal.payload.drop_ids).length} 张移入共享回收站 · 30 天内可恢复`);
      else if (proposal.kind === "story_album") onToast(`已建相册「${str(proposal.payload.title, "Story")}」`);
      else if (proposal.kind === "film_recommendation")
        onToast(`已为 ${proposal.target_asset_ids.length} 张装上 ${prettyStock(str(proposal.payload.stock))} · 虚拟副本`);
      else onToast(`Applied ${KIND_TITLE[proposal.kind] ?? proposal.kind} to ${proposal.target_asset_ids.length} photo(s)`);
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
      onToast(created.length ? `${created.length} new proposal(s)` : "Nothing to propose — index the library with GPU Vision first");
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
          <h1 className="text-xl font-semibold tracking-tight">Review Inbox</h1>
          <p className="mt-0.5 text-xs text-neutral-500">
            Curators and agents propose; nothing changes until you approve. <Kbd>A</Kbd> approve · <Kbd>R</Kbd> skip · <Kbd>←</Kbd>
            <Kbd>→</Kbd> browse
          </p>
        </div>
        <button
          disabled={scanning}
          onClick={runLocalScan}
          className="mora-mutate rounded-xl border border-black/10 bg-white px-3.5 py-2 text-xs font-medium hover:bg-neutral-50 disabled:opacity-50"
        >
          {scanning ? "Scanning…" : "Local quick scan"}
        </button>
      </div>

      {!current ? (
        <div className="rounded-2xl border border-dashed border-black/10 bg-white py-14 text-center text-xs text-neutral-400">
          <Inbox className="mx-auto mb-2 h-6 w-6 text-neutral-300" />
          Inbox clear. Open a trip, album or selection and choose “交给 Mora 选片”.
        </div>
      ) : (
        <section className="space-y-3">
          <div className="flex items-center justify-between text-xs text-neutral-500">
            <span>
              {Math.min(cursor, pending.length - 1) + 1} / {pending.length} awaiting
            </span>
            <span className="flex gap-1">
              <button disabled={cursor === 0} onClick={() => setCursor((c) => c - 1)} className="rounded-lg border border-black/10 bg-white p-1.5 disabled:opacity-30">
                <ChevronLeft className="h-3.5 w-3.5" />
              </button>
              <button
                disabled={cursor >= pending.length - 1}
                onClick={() => setCursor((c) => c + 1)}
                className="rounded-lg border border-black/10 bg-white p-1.5 disabled:opacity-30"
              >
                <ChevronRight className="h-3.5 w-3.5" />
              </button>
            </span>
          </div>

          <article key={current.id} className="overflow-hidden rounded-2xl border border-black/8 bg-white">
            <header className="flex flex-wrap items-baseline justify-between gap-2 px-5 pt-4">
              <h2 className="text-sm font-semibold">{KIND_TITLE[current.kind] ?? current.kind}</h2>
              <span className="text-[11px] text-neutral-400">{current.created_by_plugin_id}</span>
            </header>
            <p className="px-5 pt-1 text-xs text-neutral-600">{current.rationale}</p>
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
            <footer className="mora-mutate flex justify-end gap-2 border-t border-black/6 bg-[#FDFBF8] px-5 py-3">
              <button
                disabled={busy}
                onClick={() => resolve(current, false)}
                className="inline-flex items-center gap-1.5 rounded-xl border border-black/12 bg-white px-3.5 py-2 text-xs font-medium text-neutral-700 hover:bg-neutral-50 disabled:opacity-50"
              >
                <X className="h-3.5 w-3.5" /> Skip <Kbd>R</Kbd>
              </button>
              <button
                disabled={busy}
                onClick={() => resolve(current, true)}
                className="inline-flex items-center gap-1.5 rounded-xl bg-[#171826] px-3.5 py-2 text-xs font-medium text-white hover:bg-neutral-800 disabled:opacity-50"
              >
                <Check className="h-3.5 w-3.5" /> {approveLabel(current)} <Kbd dark>A</Kbd>
              </button>
            </footer>
          </article>
        </section>
      )}

      {resolved.length > 0 && (
        <section className="space-y-2">
          <h2 className="text-xs font-semibold uppercase tracking-wider text-neutral-500">History</h2>
          <div className="divide-y divide-black/6 rounded-2xl border border-black/8 bg-white px-4">
            {resolved.map((r) => (
              <div key={r.id} className="flex items-center justify-between gap-3 py-2.5 text-xs">
                <div className="min-w-0 truncate">
                  <span className="font-medium">{KIND_TITLE[r.kind] ?? r.kind}</span>
                  <span className="ml-2 text-neutral-500">{r.rationale}</span>
                </div>
                <span className={`shrink-0 text-[11px] ${r.status === "approved" ? "text-emerald-700" : "text-neutral-400"}`}>
                  {r.status === "approved" ? "Approved" : "Skipped"}
                </span>
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}

function Kbd({ children, dark }: { children: React.ReactNode; dark?: boolean }) {
  return (
    <kbd className={`mx-0.5 rounded px-1 font-mono text-[10px] ${dark ? "bg-white/15 text-white/80" : "bg-black/[0.06] text-neutral-500"}`}>{children}</kbd>
  );
}

/* ------------------------------------------------------------------ keep_or_drop */

function RedCircleSheet({ p }: { p: ReviewProposal }) {
  const groups = Array.isArray(p.payload.groups)
    ? (p.payload.groups as { keep_ids?: unknown; drop_ids?: unknown; rationale?: unknown }[])
    : [{ keep_ids: p.payload.keep_ids, drop_ids: p.payload.drop_ids ?? p.target_asset_ids }];
  return (
    <div className="space-y-2 rounded-lg bg-[#16130F] p-3">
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
            {typeof g.rationale === "string" && g.rationale && <div className="font-mono text-[10.5px] text-[#E8DCC8]/55">{g.rationale}</div>}
          </div>
        );
      })}
    </div>
  );
}

/* ------------------------------------------------------------------ story_album */

function StoryAlbum({ p }: { p: ReviewProposal }) {
  const picks = ids(p.payload.asset_ids).length ? ids(p.payload.asset_ids) : p.target_asset_ids;
  const cover = str(p.payload.cover_asset_id) || picks[0];
  return (
    <div className="space-y-2">
      {cover && (
        <div className="relative overflow-hidden rounded-xl bg-neutral-900">
          <img src={media.thumb(cover, 1440)} alt="" className="max-h-80 w-full object-cover" />
          <div className="absolute inset-x-0 bottom-0 bg-gradient-to-t from-black/70 to-transparent px-4 pb-3 pt-10">
            <div className="text-lg font-semibold text-white">{str(p.payload.title, "Story")}</div>
            <div className="text-[11px] text-white/70">{picks.length} photos</div>
          </div>
        </div>
      )}
      <div className="mora-scroll flex gap-1 overflow-x-auto">
        {picks.map((id) => (
          <img key={id} src={media.thumb(id, 240)} alt="" className={`h-14 w-auto min-w-[2.5rem] shrink-0 rounded object-cover ${id === cover ? "ring-2 ring-[#171826]" : ""}`} />
        ))}
      </div>
    </div>
  );
}

/* ------------------------------------------------------------------ film_recommendation */

function FilmRoll({ p }: { p: ReviewProposal }) {
  const stock = str(p.payload.stock, "kodak_portra_400");
  const alternatives = ids(p.payload.alternatives);
  const [preview, setPreview] = useState<string | null>(null);
  const targets = ids(p.payload.target_asset_ids).length ? ids(p.payload.target_asset_ids) : p.target_asset_ids;
  const sample = str(p.payload.sample_asset_id);
  const frames = [...new Set([sample, ...targets].filter(Boolean))].slice(0, 3);
  const live = preview ?? stock;
  return (
    <div className="space-y-3">
      <div className="grid grid-cols-3 gap-1.5 rounded-lg bg-[#16130F] p-2">
        {frames.map((id) => (
          <FilmFrame key={id} id={id} stock={live} />
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
        <span className="rounded-md bg-[#171826] px-2 py-1 font-medium text-white">{prettyStock(stock)}</span>
        {alternatives.map((a) => (
          <span
            key={a}
            onMouseEnter={() => setPreview(a)}
            onMouseLeave={() => setPreview(null)}
            className="cursor-default rounded-md border border-black/10 px-2 py-1 text-neutral-600 hover:border-black/30"
          >
            {prettyStock(a)}
          </span>
        ))}
        <span className="text-neutral-400">
          {preview ? `previewing ${prettyStock(preview)} · approve loads ${prettyStock(stock)}` : "hover a frame for the original · hover a stock to compare"}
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
          {title && <span className="rounded-md bg-black/[0.05] px-2 py-0.5 font-medium">{title}</span>}
          {stock && <span className="rounded-md bg-black/[0.05] px-2 py-0.5">{prettyStock(stock)}</span>}
          {tags.map((t) => (
            <span key={t} className="rounded-md bg-black/[0.05] px-2 py-0.5">
              #{t}
            </span>
          ))}
          {caption && <span className="italic text-neutral-600">“{caption}”</span>}
        </div>
      )}
      <div className="flex flex-wrap gap-1.5">
        {p.target_asset_ids.slice(0, 12).map((aid) => (
          <img key={aid} src={media.thumb(aid, 240)} alt="" className={`h-16 w-16 rounded-lg object-cover ${p.kind === "suggest_trash" ? "opacity-60" : ""}`} />
        ))}
        {p.target_asset_ids.length > 12 && (
          <span className="flex h-16 items-center px-2 text-[11px] text-neutral-400">+{p.target_asset_ids.length - 12}</span>
        )}
      </div>
    </div>
  );
}
