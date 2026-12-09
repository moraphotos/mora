import { useState } from "react";
import { Bot, Check, Sparkles, X } from "lucide-react";
import { ReviewProposal } from "../types";

interface ReviewInboxViewProps {
  reviews: ReviewProposal[];
  activeUserId: string;
  onRefresh: () => Promise<void>;
  onToast: (msg: string) => void;
}

export function ReviewInboxView({
  reviews,
  activeUserId,
  onRefresh,
  onToast,
}: ReviewInboxViewProps) {
  const [curating, setCurating] = useState(false);

  async function resolve(proposal: ReviewProposal, approve: boolean) {
    if (!activeUserId) return;
    const res = await fetch(`/api/v1/reviews/${proposal.id}/resolve`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ actor_user_id: activeUserId, approve }),
    });
    if (res.ok) {
      onToast(
        approve
          ? `Approved & executed "${proposal.kind}" on ${proposal.target_asset_ids.length} photo(s)`
          : `Rejected proposal "${proposal.kind}"`
      );
      await onRefresh();
    }
  }

  async function runCurationScan() {
    setCurating(true);
    try {
      const res = await fetch("/api/v1/agent/curate", { method: "POST" });
      if (res.ok) {
        const created: ReviewProposal[] = await res.json();
        onToast(
          created.length > 0
            ? `AI Curator submitted ${created.length} new proposal(s) to Review Inbox`
            : "Index library with GPU Vision first so AI Curator can evaluate clarity & scenes"
        );
        await onRefresh();
      }
    } finally {
      setCurating(false);
    }
  }

  const pending = reviews.filter((r) => r.status === "pending");
  const resolved = reviews.filter((r) => r.status !== "pending");

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">Human Review Inbox</h1>
          <p className="mt-0.5 text-xs text-neutral-500">
            VLM curators, GPU analyzers, and external coding agents propose edits, film recipes,
            albums, or trash candidates here — approving executes atomically with full audit log.
          </p>
        </div>

        <button
          disabled={curating}
          onClick={runCurationScan}
          className="inline-flex items-center gap-1.5 rounded-xl bg-[#4E60EC] px-4 py-2 text-xs font-medium text-white hover:bg-[#3f4fd6] disabled:opacity-50"
        >
          <Sparkles className="h-3.5 w-3.5" />
          {curating ? "Curating Library…" : "Run AI Curation Scan"}
        </button>
      </div>

      {/* Pending Queue */}
      <section className="space-y-3">
        <h2 className="text-xs font-semibold uppercase tracking-wider text-neutral-500">
          Awaiting Approval ({pending.length})
        </h2>
        {pending.length === 0 ? (
          <div className="rounded-2xl border border-dashed border-black/10 bg-white py-12 text-center text-xs text-neutral-400">
            Inbox clear! Run an AI Curation Scan or connect a coding agent via <code>mora mcp</code>.
          </div>
        ) : (
          pending.map((r) => (
            <div
              key={r.id}
              className="flex flex-col justify-between gap-4 rounded-2xl border border-black/8 bg-white p-5 sm:flex-row sm:items-center"
            >
              <div className="space-y-2">
                <div className="flex flex-wrap items-center gap-2">
                  <Bot className="h-4 w-4 text-[#8266FA]" />
                  <span className="text-sm font-semibold">{r.kind}</span>
                  <span className="rounded-full bg-[#FFA563]/20 px-2.5 py-0.5 text-[11px] font-medium text-[#9C4A0B]">
                    {r.target_asset_ids.length} photo(s)
                  </span>
                  {r.confidence !== null && (
                    <span className="text-[11px] text-neutral-400">
                      {(r.confidence * 100).toFixed(0)}% confidence
                    </span>
                  )}
                </div>

                <p className="text-xs text-neutral-700">{r.rationale}</p>

                {/* Preview Target Photo Thumbnails */}
                {r.target_asset_ids.length > 0 && (
                  <div className="flex flex-wrap gap-2 pt-1">
                    {r.target_asset_ids.slice(0, 6).map((aid) => (
                      <img
                        key={aid}
                        src={`/api/v1/assets/${aid}/thumb?size=480`}
                        alt={aid}
                        className="h-14 w-14 rounded-xl border border-black/8 object-cover"
                      />
                    ))}
                  </div>
                )}

                <div className="text-[11px] text-neutral-400">
                  Proposed by <code>{r.created_by_plugin_id}</code>
                </div>
              </div>

              <div className="flex shrink-0 items-center gap-2">
                <button
                  onClick={() => resolve(r, false)}
                  className="inline-flex items-center gap-1 rounded-xl border border-black/12 bg-white px-3.5 py-2 text-xs font-medium text-neutral-700 hover:bg-neutral-50"
                >
                  <X className="h-3.5 w-3.5" />
                  Reject
                </button>
                <button
                  onClick={() => resolve(r, true)}
                  className="inline-flex items-center gap-1 rounded-xl bg-emerald-600 px-3.5 py-2 text-xs font-medium text-white hover:bg-emerald-700"
                >
                  <Check className="h-3.5 w-3.5" />
                  Approve &amp; Apply
                </button>
              </div>
            </div>
          ))
        )}
      </section>

      {/* Resolved History */}
      {resolved.length > 0 && (
        <section className="space-y-2">
          <h2 className="text-xs font-semibold uppercase tracking-wider text-neutral-500">
            History ({resolved.length})
          </h2>
          <div className="divide-y divide-black/6 rounded-2xl border border-black/8 bg-white px-4">
            {resolved.map((r) => (
              <div key={r.id} className="flex items-center justify-between py-3 text-xs">
                <div>
                  <span className="font-semibold">{r.kind}</span>
                  <span className="ml-2 text-neutral-500">{r.rationale}</span>
                </div>
                <span
                  className={`rounded-full px-2.5 py-0.5 text-[11px] font-medium ${
                    r.status === "approved"
                      ? "bg-emerald-500/15 text-emerald-700"
                      : "bg-neutral-200 text-neutral-600"
                  }`}
                >
                  {r.status}
                </span>
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
