import { useEffect, useRef, useState } from "react";
import { ChevronDown, Pause, Play } from "lucide-react";
import { PrewarmStatus, VisionIndexState } from "../types";
import { api, ApiError } from "../api";
import { useI18n } from "../i18n";
import { useDismiss } from "../ui";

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

function speed(j: Job, etaLabel: string): string {
  if (j.paused) return "";
  const parts = [j.rate ? `${j.rate >= 10 ? j.rate.toFixed(0) : j.rate.toFixed(1)}/s` : null, fmtEta(j.eta) && `${etaLabel} ${fmtEta(j.eta)}`];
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
  const { tr, locale } = useI18n();
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement | null>(null);
  const eta = tr("剩余", "ETA");
  const num = (n: number) => n.toLocaleString(locale);
  const [prewarm, refreshPrewarm] = usePrewarm();

  useDismiss(ref, open, () => setOpen(false));

  const jobs: Job[] = [];
  if (state && (state.running || state.paused || state.priority_queue)) {
    jobs.push({
      key: "vision",
      label: tr("正在分析照片", "Analyzing photos"),
      paused: !!state.paused,
      done: state.completed + state.failed,
      total: state.total,
      failed: state.failed,
      rate: state.rate_per_sec,
      eta: state.eta_secs,
    });
  }
  for (const [key, label] of [
    ["thumbs", tr("正在生成缩略图", "Generating thumbnails")],
    ["videos", tr("正在优化视频播放", "Preparing videos")],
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
    <button onClick={(e) => toggle(j, e)} className={cls} title={j.paused ? tr("继续", "Resume") : tr("暂停", "Pause")}>
      {j.paused ? <Play className="h-3 w-3" /> : <Pause className="h-3 w-3" />}
    </button>
  );

  return (
    <div ref={ref} className="relative">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className="relative inline-flex cursor-pointer items-center gap-2 overflow-hidden rounded-full border border-hairline bg-surface py-1 pl-2.5 pr-1.5 text-[11px] font-medium text-ink shadow-xs transition hover:bg-hover active:scale-[0.98]"
      >
        <span
          className="pointer-events-none absolute inset-0 origin-left bg-accent-soft transition-transform duration-500 ease-out"
          style={{ transform: `scaleX(${pctOf(main) / 100})` }}
        />
        <span className={`relative h-1.5 w-1.5 rounded-full ${main.paused ? "bg-warm" : "bg-accent"}`} />
        <span className="relative tabular-nums">
          {main.label}
          {main.paused ? ` · ${tr("已暂停", "Paused")}` : ""} {num(main.done)} / {num(main.total)}
          {speed(main, eta) && <span className="hidden font-normal text-ink-3 md:inline"> · {speed(main, eta)}</span>}
        </span>
        {jobs.length > 1 && <span className="relative rounded-full bg-hover px-1.5 text-[11px] text-ink-2">+{jobs.length - 1}</span>}
        {main.failed > 0 && <span className="relative rounded-full bg-danger/12 px-1.5 text-[11px] text-danger">{main.failed}</span>}
        <span className="mora-mutate relative">{pauseBtn(main, "rounded-full p-1 hover:bg-hover")}</span>
        <ChevronDown className="relative h-3 w-3 text-ink-3" />
      </button>

      {open && (
        <div className="mora-popover absolute right-0 top-9 z-50 w-80 space-y-3 rounded-xl border border-hairline bg-surface p-3.5 text-xs text-ink shadow-xl">
          {jobs.map((j) => (
            <div key={j.key}>
              <div className="flex items-center justify-between gap-2">
                <span className="font-medium">
                  {j.label}
                  {j.paused && <span className="ml-1.5 font-normal text-warm">{tr("已暂停", "Paused")}</span>}
                </span>
                <span className="flex items-center gap-1 tabular-nums text-[11px] text-ink-3">
                  {pctOf(j).toFixed(1)}%
                  <span className="mora-mutate">{pauseBtn(j, "rounded-full p-1 text-ink hover:bg-hover")}</span>
                </span>
              </div>
              <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-hover">
                <div
                  className={`h-full origin-left rounded-full transition-transform duration-500 ease-out ${j.paused ? "bg-warm" : "bg-accent"}`}
                  style={{ transform: `scaleX(${pctOf(j) / 100})` }}
                />
              </div>
              <div className="mt-1 flex justify-between tabular-nums text-[11px] text-ink-3">
                <span>
                  {num(j.done)} / {num(j.total)}
                  {j.failed > 0 && <span className="text-danger"> · {tr(`${num(j.failed)} 张失败`, `${num(j.failed)} failed`)}</span>}
                </span>
                <span>{speed(j, eta)}</span>
              </div>
            </div>
          ))}

          {failures.length > 0 && (
            <div className="max-h-48 space-y-1.5 overflow-y-auto border-t border-hairline pt-2 text-[11px]">
              <div className="font-medium text-ink-2">
                {tr(`最近 ${num(failures.length)} 项处理失败`, `${num(failures.length)} recent failures`)}
              </div>
              {failures.slice(0, 5).map((f) => (
                <div key={f.asset_id + f.at} className="rounded-lg bg-danger/10 px-2.5 py-1.5 text-danger">
                  {f.error}
                </div>
              ))}
            </div>
          )}
          {prewarmErrors.map((err) => (
            <div key={err} className="rounded-lg bg-danger/10 px-2.5 py-1.5 text-[11px] text-danger">
              {err}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
