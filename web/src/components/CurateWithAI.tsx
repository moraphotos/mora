import { useState } from "react";
import { Wand2 } from "lucide-react";
import { api } from "../api";
import { CurateScope } from "../types";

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
  const [open, setOpen] = useState(false);
  const [estimate, setEstimate] = useState<Estimate | null>(null);
  const [instruction, setInstruction] = useState("");
  const [running, setRunning] = useState(false);
  const [receipt, setReceipt] = useState<Receipt | null>(null);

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
      onToast(`选片失败：${(e as Error).message}`);
    } finally {
      setRunning(false);
    }
  }

  const panel = dark ? "bg-[#1B1F30] text-white ring-white/10" : "bg-white text-[#171826] ring-black/10";
  const muted = dark ? "text-white/50" : "text-neutral-500";
  const field = dark ? "border-white/12 bg-black/30 placeholder-white/30" : "border-black/10 bg-white placeholder-neutral-400";

  return (
    <div className="mora-mutate relative">
      <button
        disabled={!scope}
        onClick={toggle}
        className={
          dark
            ? "inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 transition hover:bg-white/12 disabled:opacity-40"
            : "inline-flex items-center gap-1.5 rounded-xl border border-black/10 bg-white px-3 py-2 text-xs font-medium hover:bg-neutral-50 disabled:opacity-40"
        }
      >
        <Wand2 className="h-3.5 w-3.5" /> 交给 Mora 选片
      </button>
      {open && (
        <div
          className={`absolute z-50 w-80 space-y-2.5 rounded-xl p-3 text-xs shadow-2xl ring-1 ${panel} ${dark ? "bottom-10 left-0" : "right-0 top-11"}`}
        >
          {!estimate ? (
            <div className={muted}>Estimating…</div>
          ) : receipt ? (
            <>
              <div>
                审阅 {receipt.reviewed_count} 组 · {receipt.grid_count} 张拼格 · {usd(receipt.estimated_usd)}
              </div>
              <div className={muted}>
                {receipt.proposals_created} 条提议送入 Review Inbox · 更新 {receipt.captions_updated} 条描述
              </div>
              <button
                onClick={() => {
                  setOpen(false);
                  onOpenInbox();
                }}
                className="w-full rounded-lg bg-[#171826] py-1.5 font-medium text-white ring-1 ring-white/10 hover:bg-neutral-800"
              >
                打开 Review Inbox
              </button>
            </>
          ) : (
            <>
              <div className="font-medium tabular-nums">
                {estimate.reviewed_count} 组 · {estimate.grid_count} 张 2×2 拼格 · 约 {usd(estimate.estimated_usd)}
              </div>
              {estimate.stack_count > estimate.reviewed_count && (
                <div className={muted}>本次先看最早的 {estimate.reviewed_count} 组（共 {estimate.stack_count} 组）</div>
              )}
              {estimate.configured ? (
                <>
                  <input
                    value={instruction}
                    onChange={(e) => setInstruction(e.target.value)}
                    onKeyDown={(e) => e.key === "Enter" && run()}
                    placeholder="一句话要求（可选）— 例如“多留人像，少要风景”"
                    className={`w-full rounded-lg border px-2.5 py-1.5 outline-none ${field}`}
                  />
                  <button
                    disabled={running || estimate.reviewed_count === 0}
                    onClick={run}
                    className="w-full rounded-lg bg-[#4E60EC] py-1.5 font-medium text-white hover:bg-[#3f4fd6] disabled:opacity-50"
                  >
                    {running ? "选片中…" : "开始选片"}
                  </button>
                </>
              ) : (
                <button
                  onClick={() => {
                    setOpen(false);
                    onOpenSettings();
                  }}
                  className={`w-full rounded-lg border py-1.5 ${dark ? "border-white/15 hover:bg-white/8" : "border-black/10 hover:bg-neutral-50"}`}
                >
                  先在 GPU & Plugins 里配置视觉模型
                </button>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
}
