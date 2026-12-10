import { useRef, useState } from "react";
import { Wand2 } from "lucide-react";
import { api } from "../api";
import { CurateScope } from "../types";
import { useI18n } from "../i18n";
import { useDismiss } from "../ui";

interface Estimate {
  stack_count: number;
  reviewed_count: number;
  grid_count: number;
  estimated_usd: number;
  configured: boolean;
}

interface Receipt {
  reviewed_count: number;
  grid_count: number;
  estimated_usd: number;
  proposals_created: number;
  captions_updated: number;
}

const usd = (v: number) => `$${v < 0.01 ? v.toFixed(3) : v.toFixed(2)}`;

/**
 * “交给 Mora 选片 / Curate with AI” for a trip, album or selection:
 * estimate first (one honest line), then run and show a receipt pointing at the Review Inbox.
 */
export function CurateWithAI({
  scope,
  dark,
  onToast,
  onOpenInbox,
  onOpenSettings,
}: {
  scope: CurateScope | null;
  dark?: boolean;
  onToast: (msg: string) => void;
  onOpenInbox: () => void;
  onOpenSettings: () => void;
}) {
  const { tr, locale } = useI18n();
  const [open, setOpen] = useState(false);
  const [estimate, setEstimate] = useState<Estimate | null>(null);
  const [instruction, setInstruction] = useState("");
  const [running, setRunning] = useState(false);
  const [receipt, setReceipt] = useState<Receipt | null>(null);
  const ref = useRef<HTMLDivElement | null>(null);
  useDismiss(ref, open, () => setOpen(false));

  async function toggle() {
    if (open) return setOpen(false);
    if (!scope) return;
    setOpen(true);
    setReceipt(null);
    setEstimate(null);
    try {
      setEstimate(await api<Estimate>("/ai/curate/estimate", { body: scope }));
    } catch (e) {
      onToast((e as Error).message);
      setOpen(false);
    }
  }

  async function run() {
    if (!scope) return;
    setRunning(true);
    try {
      setReceipt(await api<Receipt>("/ai/curate", { body: { ...scope, instruction: instruction.trim() || undefined } }));
    } catch (e) {
      onToast(tr(`选片失败：${(e as Error).message}`, `Curation failed: ${(e as Error).message}`));
    } finally {
      setRunning(false);
    }
  }

  const n = (v: number) => v.toLocaleString(locale);
  const panel = dark ? "bg-darkroom-elevated text-white ring-white/10" : "bg-surface text-ink ring-hairline-strong";
  const muted = dark ? "text-white/55" : "text-ink-3";
  const field = dark ? "border-white/12 bg-black/30 text-white placeholder:text-white/35" : "border-hairline bg-surface text-ink placeholder:text-ink-3";

  return (
    <div ref={ref} className="mora-mutate relative">
      <button
        disabled={!scope}
        onClick={toggle}
        className={
          dark
            ? "inline-flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition hover:bg-white/10 disabled:opacity-40"
            : "inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-3 py-2 text-xs font-medium text-ink transition hover:bg-hover active:scale-[0.98] disabled:opacity-40"
        }
      >
        <Wand2 className="h-3.5 w-3.5" /> {tr("交给 Mora 选片", "Curate photos")}
      </button>
      {open && (
        <div
          className={`mora-popover absolute z-50 w-72 sm:w-80 space-y-2.5 rounded-xl p-3 text-xs shadow-2xl ring-1 ${panel} ${dark ? "bottom-10 right-0" : "right-0 top-11"}`}
        >
          {!estimate ? (
            <div className={muted}>{tr("估算中…", "Estimating…")}</div>
          ) : receipt ? (
            <>
              <div>
                {tr(
                  `已审阅 ${n(receipt.reviewed_count)} 张照片 · 花费约 ${usd(receipt.estimated_usd)}`,
                  `Reviewed ${n(receipt.reviewed_count)} photos · ~${usd(receipt.estimated_usd)}`,
                )}
              </div>
              <div className={muted}>
                {tr(
                  `生成 ${n(receipt.proposals_created)} 条整理建议，已送入审片箱`,
                  `${n(receipt.proposals_created)} suggestions sent to the Review Inbox`,
                )}
              </div>
              <button
                onClick={() => {
                  setOpen(false);
                  onOpenInbox();
                }}
                className="w-full rounded-lg bg-accent py-1.5 font-medium text-white transition hover:opacity-90 active:scale-[0.98]"
              >
                {tr("打开审片箱", "Open Review Inbox")}
              </button>
            </>
          ) : (
            <>
              <div className="font-medium tabular-nums">
                {tr(
                  `将审阅 ${n(estimate.reviewed_count)} 张照片 · 预计约 ${usd(estimate.estimated_usd)}`,
                  `Will review ${n(estimate.reviewed_count)} photos · ~${usd(estimate.estimated_usd)}`,
                )}
              </div>
              {estimate.stack_count > estimate.reviewed_count && (
                <div className={muted}>
                  {tr(
                    `本次先看最早的 ${n(estimate.reviewed_count)} 张（共 ${n(estimate.stack_count)} 张）`,
                    `Starting with the earliest ${n(estimate.reviewed_count)} of ${n(estimate.stack_count)} photos`,
                  )}
                </div>
              )}
              {estimate.configured ? (
                <>
                  <input
                    value={instruction}
                    onChange={(e) => setInstruction(e.target.value)}
                    onKeyDown={(e) => e.key === "Enter" && run()}
                    placeholder={tr("一句话要求（可选），例如“多留人像，少要风景”", "Optional brief — e.g. “more portraits, fewer landscapes”")}
                    className={`w-full rounded-lg border px-2.5 py-1.5 outline-none ${field}`}
                  />
                  <button
                    disabled={running || estimate.reviewed_count === 0}
                    onClick={run}
                    className="w-full rounded-lg bg-accent py-1.5 font-medium text-white transition hover:opacity-90 active:scale-[0.98] disabled:opacity-50"
                  >
                    {running ? tr("选片中…", "Curating…") : tr("开始选片", "Start curating")}
                  </button>
                </>
              ) : (
                <button
                  onClick={() => {
                    setOpen(false);
                    onOpenSettings();
                  }}
                  className={`w-full rounded-lg border py-1.5 ${dark ? "border-white/15 hover:bg-white/8" : "border-hairline hover:bg-hover"}`}
                >
                  {tr("请先在“设置”中配置智能选片服务", "Configure smart curation in Settings first")}
                </button>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
}
