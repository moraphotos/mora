import { useEffect, useRef, useState } from "react";
import { ChevronDown, Pause, Play } from "lucide-react";
import { PrewarmStatus, VisionIndexState } from "../types";
import { api, ApiError } from "../api";

const KICK = "mora:pipelines";

/** Ask the topbar pill to re-read pipeline status now (call after starting a job). */
export function kickPipelines() {
  window.dispatchEvent(new Event(KICK));
}

interface Job {
  key: "vision" | "thumbs" | "videos";
  label: string;
  paused: boolean;
  done: number;
  total: number;
  failed: number;
  rate?: number;
  eta?: number | null;
}

function fmtEta(secs: number | null | undefined): string | null {
  if (secs == null || !isFinite(secs)) return null;
  const s = Math.max(0, Math.round(secs));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.round(s / 60)}m`;
  return `${Math.floor(s / 3600)}h ${Math.round((s % 3600) / 60)}m`;
}

function speed(j: Job): string {
  if (j.paused) return "";
  const parts = [j.rate ? `${j.rate >= 10 ? j.rate.toFixed(0) : j.rate.toFixed(1)}/s` : null, fmtEta(j.eta) && `ETA ${fmtEta(j.eta)}`];
  return parts.filter(Boolean).join(" · ");
}

/** Prewarm pipelines: poll fast while busy, slowly while idle, never on servers without the endpoint. */
function usePrewarm(): [PrewarmStatus | null, () => void] {
  const [status, setStatus] = useState<PrewarmStatus | null>(null);
  const refresh = useRef<() => void>(() => {});

  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      clearTimeout(timer);
      let busy = false;
      try {
        const s = await api<PrewarmStatus>("/prewarm/status");
        if (!alive) return;
        setStatus(s);
        busy = [s.thumbs, s.videos].some((p) => p.running || p.paused);
      } catch (e) {
        if (e instanceof ApiError && e.status === 404) return; // older server: no prewarm pipelines
      }
      if (alive) timer = setTimeout(poll, busy ? 2000 : 15000);
    };
    refresh.current = poll;
    poll();
    window.addEventListener(KICK, poll);
    return () => {
      alive = false;
      clearTimeout(timer);
      window.removeEventListener(KICK, poll);
    };
  }, []);

  return [status, () => refresh.current()];
}

/** Compact topbar progress for background pipelines (vision index, thumbnail + video prewarm); hides itself when idle. */
export function IndexingPill({ state, onState }: { state: VisionIndexState | null; onState: (s: VisionIndexState) => void }) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement | null>(null);
  const [prewarm, refreshPrewarm] = usePrewarm();

  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && setOpen(false);
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [open]);

  const jobs: Job[] = [];
  if (state && (state.running || state.paused || state.priority_queue)) {
    jobs.push({
      key: "vision",
      label: "GPU 视觉索引",
      paused: !!state.paused,
      done: state.completed + state.failed,
      total: state.total,
      failed: state.failed,
      rate: state.rate_per_sec,
      eta: state.eta_secs,
    });
  }
  for (const [key, label] of [
    ["thumbs", "缩略图预热"],
    ["videos", "视频代理预热"],
  ] as const) {
    const p = prewarm?.[key];
    if (p && (p.running || p.paused)) {
      jobs.push({ key, label, paused: p.paused, done: p.completed + p.skipped + p.failed, total: p.total, failed: p.failed, rate: p.rate_per_sec, eta: p.eta_secs });
    }
  }
  if (jobs.length === 0) return null;

  const main = jobs[0];
  const pctOf = (j: Job) => (j.total ? Math.min(100, (j.done / j.total) * 100) : 0);
  const failures = state?.recent_failures ?? [];
  const prewarmErrors = (["thumbs", "videos"] as const).map((k) => prewarm?.[k].last_error).filter(Boolean);

  async function toggle(j: Job, e: React.MouseEvent) {
    e.stopPropagation();
    if (j.key === "vision") {
      onState(await api<VisionIndexState>(j.paused ? "/vision/resume" : "/vision/pause", { method: "POST" }));
    } else {
      await api(j.paused ? "/prewarm/resume" : "/prewarm/pause", { method: "POST" }).catch(() => {});
      refreshPrewarm();
    }
  }

  const pauseBtn = (j: Job, cls: string) => (
    <button onClick={(e) => toggle(j, e)} className={cls} title={j.paused ? "Resume" : "Pause"}>
      {j.paused ? <Play className="h-3 w-3" /> : <Pause className="h-3 w-3" />}
    </button>
  );

  return (
    <div ref={ref} className="relative">
      <div
        onClick={() => setOpen((v) => !v)}
        className="relative inline-flex cursor-pointer items-center gap-2 overflow-hidden rounded-full border border-emerald-600/20 bg-white py-1 pl-2.5 pr-1 text-[11px] font-medium text-[#171826] shadow-xs"
      >
        <span className="absolute inset-y-0 left-0 bg-emerald-500/10 transition-all duration-700" style={{ width: `${pctOf(main)}%` }} />
        <span className="relative flex h-2 w-2">
          {!main.paused && <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-emerald-400 opacity-60" />}
          <span className={`relative inline-flex h-2 w-2 rounded-full ${main.paused ? "bg-amber-400" : "bg-emerald-500"}`} />
        </span>
        <span className="relative tabular-nums">
          {main.label}
          {main.paused ? " · 已暂停" : ""} {main.done.toLocaleString()} / {main.total.toLocaleString()}
          {speed(main) && <span className="hidden font-normal text-neutral-500 md:inline"> · {speed(main)}</span>}
        </span>
        {jobs.length > 1 && <span className="relative rounded-full bg-black/6 px-1.5 text-[10px] text-neutral-600">+{jobs.length - 1}</span>}
        {main.failed > 0 && <span className="relative rounded-full bg-red-500/12 px-1.5 text-[10px] text-red-600">{main.failed}</span>}
        <span className="mora-mutate relative">{pauseBtn(main, "rounded-full p-1 hover:bg-black/5")}</span>
        <ChevronDown className="relative mr-1 h-3 w-3 text-neutral-400" />
      </div>

      {open && (
        <div className="absolute right-0 top-9 z-50 w-80 space-y-3 rounded-2xl border border-black/8 bg-white p-3 text-[11px] shadow-xl">
          {jobs.map((j) => (
            <div key={j.key}>
              <div className="flex items-center justify-between gap-2">
                <span className="font-medium">
                  {j.label}
                  {j.paused && <span className="ml-1 font-normal text-amber-600">已暂停</span>}
                </span>
                <span className="flex items-center gap-1 tabular-nums text-neutral-500">
                  {pctOf(j).toFixed(1)}%
                  <span className="mora-mutate">{pauseBtn(j, "rounded-full p-1 text-[#171826] hover:bg-black/5")}</span>
                </span>
              </div>
              <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-black/6">
                <div className={`h-full rounded-full transition-all duration-700 ${j.paused ? "bg-amber-400" : "bg-emerald-500"}`} style={{ width: `${pctOf(j)}%` }} />
              </div>
              <div className="mt-1 flex justify-between tabular-nums text-neutral-500">
                <span>
                  {j.done.toLocaleString()} / {j.total.toLocaleString()}
                  {j.failed > 0 && <span className="text-red-600"> · {j.failed} failed</span>}
                </span>
                <span>{speed(j)}</span>
              </div>
            </div>
          ))}

          {state?.priority_queue ? <div className="text-neutral-500">{state.priority_queue} prioritized for vision</div> : null}
          {failures.length > 0 && (
            <div className="max-h-56 space-y-1.5 overflow-y-auto border-t border-black/6 pt-2">
              {failures.map((f) => (
                <div key={f.asset_id + f.at} className="rounded-lg bg-red-50 px-2.5 py-1.5">
                  <div className="font-mono text-[10px] text-neutral-500">{f.asset_id.slice(0, 18)}</div>
                  <div className="text-red-700">{f.error}</div>
                </div>
              ))}
            </div>
          )}
          {prewarmErrors.map((err) => (
            <div key={err} className="rounded-lg bg-red-50 px-2.5 py-1.5 text-red-700">
              {err}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
