import { useEffect, useRef, useState } from "react";
import { ChevronDown, Pause, Play } from "lucide-react";
import { VisionIndexState } from "../types";
import { api } from "../api";

/** Compact topbar progress for GPU vision indexing; hides itself when idle. */
export function IndexingPill({ state, onState }: { state: VisionIndexState | null; onState: (s: VisionIndexState) => void }) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && setOpen(false);
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [open]);

  if (!state || (!state.running && !state.paused && !state.priority_queue)) return null;
  const done = state.completed + state.failed;
  const pct = state.total ? Math.min(100, (done / state.total) * 100) : 0;
  const failures = state.recent_failures ?? [];

  async function toggle(e: React.MouseEvent) {
    e.stopPropagation();
    onState(await api<VisionIndexState>(state!.paused ? "/vision/resume" : "/vision/pause", { method: "POST" }));
  }

  return (
    <div ref={ref} className="relative">
      <div
        onClick={() => setOpen((v) => !v)}
        className="relative inline-flex cursor-pointer items-center gap-2 overflow-hidden rounded-full border border-emerald-600/20 bg-white py-1 pl-2.5 pr-1 text-[11px] font-medium text-[#171826] shadow-xs"
      >
        <span className="absolute inset-y-0 left-0 bg-emerald-500/10 transition-all duration-700" style={{ width: `${pct}%` }} />
        <span className="relative flex h-2 w-2">
          {!state.paused && <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-emerald-400 opacity-60" />}
          <span className={`relative inline-flex h-2 w-2 rounded-full ${state.paused ? "bg-amber-400" : "bg-emerald-500"}`} />
        </span>
        <span className="relative tabular-nums">
          {state.paused ? "索引已暂停" : "GPU 索引中"} {done.toLocaleString()} / {state.total.toLocaleString()}
        </span>
        {failures.length > 0 && <span className="relative rounded-full bg-red-500/12 px-1.5 text-[10px] text-red-600">{state.failed}</span>}
        <button onClick={toggle} className="relative rounded-full p-1 hover:bg-black/5" title={state.paused ? "Resume" : "Pause"}>
          {state.paused ? <Play className="h-3 w-3" /> : <Pause className="h-3 w-3" />}
        </button>
        <ChevronDown className="relative mr-1 h-3 w-3 text-neutral-400" />
      </div>

      {open && (
        <div className="absolute right-0 top-9 z-50 w-80 rounded-2xl border border-black/8 bg-white p-3 text-[11px] shadow-xl">
          <div className="flex justify-between text-neutral-500">
            <span>{state.priority_queue ? `${state.priority_queue} prioritized · ` : ""}{(state.elapsed_ms / 1000).toFixed(0)}s elapsed</span>
            <span>{pct.toFixed(1)}%</span>
          </div>
          {failures.length === 0 ? (
            <div className="mt-2 text-neutral-400">No failures.</div>
          ) : (
            <div className="mt-2 max-h-56 space-y-1.5 overflow-y-auto">
              {failures.map((f) => (
                <div key={f.asset_id + f.at} className="rounded-lg bg-red-50 px-2.5 py-1.5">
                  <div className="font-mono text-[10px] text-neutral-500">{f.asset_id.slice(0, 18)}</div>
                  <div className="text-red-700">{f.error}</div>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
