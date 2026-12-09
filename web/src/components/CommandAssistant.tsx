import { useEffect, useRef, useState } from "react";
import { Check, Command, CornerDownLeft, Link2, Loader2, X } from "lucide-react";
import { api, isMac, media } from "../api";

/** One tool call in a run: `tool_start` opens it, `tool_done` fills summary/result. */
interface Step {
  tool: string;
  args: Record<string, unknown>;
  summary?: string;
  result?: any;
  error?: string;
}

interface Turn {
  message: string;
  steps: Step[];
  text: string[];
  done: boolean;
}

interface Props {
  open: boolean;
  onClose: () => void;
  vaultId?: string;
  selectedAssetIds: string[];
  tripFolder?: string;
  readOnly: boolean;
  onOpenAssets: (ids: string[], index: number) => void;
  onToast: (msg: string) => void;
}

const TOOL_LABEL: Record<string, string> = {
  search_photos: "Search",
  list_trips_and_albums: "Trips & Albums",
  create_album: "Album",
  apply_film_recipe: "Load Film",
  render_contact_sheet: "Contact Sheet",
  create_share_link: "Share Link",
  get_library_stats: "Library",
};

/** A real chain the assistant runs for “pick portraits, load Portra 400, print a contact sheet”. */
const REPLAY: Turn = {
  message: "挑 12 张 2024NZ 竖图装一卷 Portra 400 出印样",
  steps: [
    { tool: "search_photos", args: { trip_folder: "2024NZ", orientation: "portrait", limit: 12 }, summary: "Found 12 photos" },
    { tool: "create_album", args: { title: "2024NZ · Portra 400" }, summary: "Created album “2024NZ · Portra 400” (12 photos)" },
    { tool: "apply_film_recipe", args: { stock: "kodak_portra_400", create_virtual_copy: true }, summary: "Developed 12 photos with kodak_portra_400" },
    { tool: "render_contact_sheet", args: { mode: "roll", stock: "kodak_portra_400" }, summary: "Contact sheet ready (12 frames)" },
  ],
  text: ["已把 12 张竖图装进一卷 Portra 400，每张生成虚拟副本，原片不动；印样在右侧。"],
  done: true,
};

/** Steps worth jumping to: they have something to look at or act on. */
const hasView = (s: Step) =>
  !!s.result &&
  ((Array.isArray(s.result.asset_ids) && s.result.asset_ids.length > 0) ||
    !!s.result.url ||
    s.result.preview === true ||
    Array.isArray(s.result.trips));

export function CommandAssistant({ open, onClose, vaultId, selectedAssetIds, tripFolder, readOnly, onOpenAssets, onToast }: Props) {
  const [input, setInput] = useState("");
  const [turns, setTurns] = useState<Turn[]>([]);
  const [prompts, setPrompts] = useState<string[]>([]);
  const [focus, setFocus] = useState<{ turn: number; step: number } | null>(null);
  const [replaySteps, setReplaySteps] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const running = turns.length > 0 && !turns[turns.length - 1].done;

  useEffect(() => {
    if (!open) return;
    setTimeout(() => inputRef.current?.focus(), 0);
    const lang = navigator.language.startsWith("zh") ? "zh" : "en";
    api<{ prompts: string[] }>(`/ai/prompts?lang=${lang}${vaultId ? `&vault_id=${vaultId}` : ""}`)
      .then((r) => setPrompts(r.prompts))
      .catch(() => setPrompts([]));
  }, [open, vaultId]);

  // Replay the recorded chain step by step in the read-only demo.
  useEffect(() => {
    if (!open || !readOnly) return;
    setReplaySteps(0);
    const timers = REPLAY.steps.map((_, i) => setTimeout(() => setReplaySteps(i + 1), 500 * (i + 1)));
    return () => timers.forEach(clearTimeout);
  }, [open, readOnly]);

  useEffect(() => () => abortRef.current?.abort(), []);

  // Follow the run: each finished step with something to show becomes the focused one.
  const last = turns[turns.length - 1];
  const finished = last ? last.steps.filter((s) => s.summary !== undefined).length : 0;
  useEffect(() => {
    scrollRef.current?.scrollTo({ top: scrollRef.current.scrollHeight });
    if (!last) return;
    for (let i = last.steps.length - 1; i >= 0; i--) {
      if (hasView(last.steps[i])) return setFocus({ turn: turns.length - 1, step: i });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [turns.length, finished]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  function patchLast(fn: (t: Turn) => Turn) {
    setTurns((prev) => (prev.length ? [...prev.slice(0, -1), fn(prev[prev.length - 1])] : prev));
  }

  async function send(message: string) {
    const msg = message.trim();
    if (!msg || running || readOnly) return;
    setInput("");
    const history = turns.flatMap((t) => [
      { role: "user", content: t.message },
      { role: "assistant", content: [...t.text, ...t.steps.map((s) => s.summary ?? "")].filter(Boolean).join("\n") },
    ]);
    setTurns((prev) => [...prev, { message: msg, steps: [], text: [], done: false }]);
    const ctrl = new AbortController();
    abortRef.current = ctrl;
    try {
      const res = await fetch("/api/v1/ai/assistant", {
        method: "POST",
        credentials: "same-origin",
        signal: ctrl.signal,
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ message: msg, vault_id: vaultId, selected_asset_ids: selectedAssetIds, trip_folder: tripFolder, history }),
      });
      if (!res.ok || !res.body) throw new Error((await res.json().catch(() => null))?.error ?? res.statusText);
      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let buf = "";
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        buf += decoder.decode(value, { stream: true });
        let cut: number;
        while ((cut = buf.indexOf("\n\n")) >= 0) {
          const chunk = buf.slice(0, cut);
          buf = buf.slice(cut + 2);
          const data = chunk
            .split("\n")
            .filter((l) => l.startsWith("data:"))
            .map((l) => l.slice(5).trimStart())
            .join("\n");
          if (data) onEvent(JSON.parse(data));
        }
      }
    } catch (e) {
      if ((e as Error).name !== "AbortError") patchLast((t) => ({ ...t, text: [...t.text, (e as Error).message] }));
    } finally {
      patchLast((t) => ({ ...t, done: true }));
    }
  }

  function onEvent(ev: any) {
    if (ev.type === "tool_start") {
      patchLast((t) => ({ ...t, steps: [...t.steps, { tool: ev.tool, args: ev.args ?? {} }] }));
    } else if (ev.type === "tool_done") {
      setTurns((prev) => {
        const t = prev[prev.length - 1];
        const steps = [...t.steps];
        const i = steps.map((s) => s.tool).lastIndexOf(ev.tool);
        const done: Step = { ...(steps[i] ?? { tool: ev.tool, args: {} }), summary: ev.summary, result: ev.result, error: ev.error };
        if (i >= 0) steps[i] = done;
        else steps.push(done);
        return [...prev.slice(0, -1), { ...t, steps }];
      });
    } else if (ev.type === "text" && ev.content) {
      patchLast((t) => ({ ...t, text: [...t.text, ev.content] }));
    } else if (ev.type === "done") {
      patchLast((t) => ({ ...t, done: true }));
    }
  }

  async function confirmShare(turn: number, step: number) {
    const s = turns[turn]?.steps[step];
    if (!s?.result) return;
    try {
      const r = await api<{ summary: string; result: { url: string } }>("/ai/tools/create_share_link", {
        body: {
          args: { album_id: s.result.album_id ?? undefined, asset_id: s.result.asset_id ?? undefined, expires_days: s.result.expires_days, confirm: true },
          vault_id: vaultId,
          selected_asset_ids: selectedAssetIds,
          trip_folder: tripFolder,
        },
      });
      const url = `${window.location.origin}${r.result.url}`;
      navigator.clipboard?.writeText(url).catch(() => {});
      setTurns((prev) =>
        prev.map((t, ti) =>
          ti !== turn ? t : { ...t, steps: t.steps.map((x, si) => (si === step ? { ...x, summary: r.summary, result: { ...r.result, url } } : x)) }
        )
      );
      onToast(`分享链接已复制 · ${url}`);
    } catch (e) {
      onToast((e as Error).message);
    }
  }

  const replayDone = replaySteps >= REPLAY.steps.length;
  const shown = readOnly ? [{ ...REPLAY, steps: REPLAY.steps.slice(0, replaySteps), text: replayDone ? REPLAY.text : [] }] : turns;
  const focused = !readOnly && focus ? turns[focus.turn]?.steps[focus.step] : undefined;

  if (!open) return null;

  const context = [
    tripFolder && `Trip · ${tripFolder}`,
    selectedAssetIds.length > 0 && `${selectedAssetIds.length} selected`,
  ].filter(Boolean);

  return (
    <div className="fixed inset-0 z-[80] flex justify-center bg-black/25 px-4 pt-[12vh] backdrop-blur-[2px]" onMouseDown={onClose}>
      <div
        onMouseDown={(e) => e.stopPropagation()}
        className="flex max-h-[72vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl bg-white text-[#171826] shadow-2xl ring-1 ring-black/10"
      >
        <form
          onSubmit={(e) => {
            e.preventDefault();
            send(input);
          }}
          className="flex items-center gap-3 border-b border-black/6 px-4 py-3"
        >
          <Command className="h-4 w-4 shrink-0 text-neutral-400" />
          <input
            ref={inputRef}
            value={input}
            disabled={readOnly}
            onChange={(e) => setInput(e.target.value)}
            placeholder={readOnly ? "Live commands are disabled in the read-only demo" : "Find, develop, collect, share — or /search /trips /film /sheet /album"}
            className="min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-neutral-400 disabled:cursor-not-allowed"
          />
          {context.map((c) => (
            <span key={c as string} className="shrink-0 rounded-md bg-black/[0.05] px-1.5 py-0.5 text-[10.5px] text-neutral-500">
              {c}
            </span>
          ))}
          {running ? (
            <button type="button" onClick={() => abortRef.current?.abort()} className="shrink-0 text-[11px] text-neutral-500 hover:text-[#171826]">
              Stop
            </button>
          ) : (
            <kbd className="shrink-0 text-[10.5px] text-neutral-400">esc</kbd>
          )}
        </form>

        <div ref={scrollRef} className="mora-scroll min-h-0 flex-1 overflow-y-auto">
          {readOnly && (
            <div className="border-b border-black/6 px-4 py-2 text-[10.5px] font-semibold uppercase tracking-wider text-neutral-400">
              Recorded Tool Chain Replay
            </div>
          )}

          {!readOnly && turns.length === 0 && (
            <div className="py-1.5">
              {prompts.map((p) => (
                <button
                  key={p}
                  onClick={() => send(p)}
                  className="group flex w-full items-center justify-between gap-3 px-4 py-2 text-left text-[13px] hover:bg-black/[0.035]"
                >
                  <span className="truncate">{p}</span>
                  <CornerDownLeft className="h-3.5 w-3.5 shrink-0 text-neutral-300 group-hover:text-neutral-500" />
                </button>
              ))}
            </div>
          )}

          {shown.map((t, ti) => (
            <div key={ti} className="space-y-2 border-b border-black/5 px-4 py-3 last:border-0">
              <div className="text-[13px] font-medium">{t.message}</div>
              {t.steps.length > 0 && (
                <div className="flex flex-wrap items-center gap-1">
                  {t.steps.map((s, si) => {
                    const on = focus?.turn === ti && focus.step === si && !readOnly;
                    return (
                      <div key={si} className="flex items-center">
                        {si > 0 && <span className="px-0.5 text-[10px] text-neutral-300">→</span>}
                        <button
                          disabled={readOnly || !hasView(s)}
                          onClick={() => setFocus({ turn: ti, step: si })}
                          title={s.summary ?? JSON.stringify(s.args)}
                          className={`inline-flex items-center gap-1.5 rounded-lg border px-2 py-1 text-[11px] transition disabled:cursor-default ${
                            on
                              ? "border-[#171826] bg-[#171826] text-white"
                              : s.error
                                ? "border-red-200 bg-red-50 text-red-700"
                                : "border-black/8 bg-[#FDFBF8] text-neutral-700 enabled:hover:border-black/20"
                          }`}
                        >
                          {s.summary === undefined ? (
                            <Loader2 className="h-3 w-3 animate-spin text-neutral-400" />
                          ) : s.error ? (
                            <X className="h-3 w-3" />
                          ) : (
                            <Check className={`h-3 w-3 ${on ? "text-white" : "text-emerald-600"}`} />
                          )}
                          <span className="font-medium">{TOOL_LABEL[s.tool] ?? s.tool}</span>
                          {s.summary && <span className={on ? "text-white/70" : "text-neutral-400"}>{s.summary}</span>}
                        </button>
                      </div>
                    );
                  })}
                </div>
              )}
              {t.text.map((line, i) => (
                <p key={i} className="whitespace-pre-wrap text-[12.5px] leading-relaxed text-neutral-600">
                  {line}
                </p>
              ))}
            </div>
          ))}

          {focused && focus && <StepView step={focused} onOpenAssets={onOpenAssets} onConfirmShare={() => confirmShare(focus.turn, focus.step)} />}
        </div>

        <div className="flex items-center justify-between border-t border-black/6 bg-[#FDFBF8] px-4 py-1.5 text-[10.5px] text-neutral-400">
          <span>{readOnly ? "Read-only demo · nothing is changed" : "Edits land as Virtual Copies — originals are never touched"}</span>
          <span>{isMac ? "⌘K" : "Ctrl K"}</span>
        </div>
      </div>
    </div>
  );
}

function StepView({ step, onOpenAssets, onConfirmShare }: { step: Step; onOpenAssets: (ids: string[], i: number) => void; onConfirmShare: () => void }) {
  const r = step.result;
  const ids: string[] = Array.isArray(r?.asset_ids) ? r.asset_ids : [];
  return (
    <div className="space-y-2 bg-[#FDFBF8] px-4 py-3">
      {ids.length > 0 && (
        <div className="mora-scroll flex gap-1 overflow-x-auto">
          {ids.slice(0, 60).map((id, i) => (
            <button key={id} onClick={() => onOpenAssets(ids, i)} className="shrink-0 overflow-hidden rounded-md ring-1 ring-black/5 hover:ring-[#171826]">
              <img src={media.thumb(id, 240)} alt="" loading="lazy" className="h-16 w-auto min-w-[3rem] object-cover" />
            </button>
          ))}
        </div>
      )}
      {step.tool === "render_contact_sheet" && r?.url && (
        <a href={r.url} target="_blank" rel="noreferrer" className="block overflow-hidden rounded-lg bg-[#111] ring-1 ring-black/10">
          {String(r.content_type ?? "").includes("pdf") ? (
            <div className="px-3 py-6 text-center text-xs text-white/70">Open contact sheet (PDF)</div>
          ) : (
            <img src={r.url} alt="Contact sheet" className="max-h-[40vh] w-full object-contain" />
          )}
        </a>
      )}
      {step.tool === "create_share_link" && r?.preview === true && (
        <div className="flex items-center justify-between gap-3 rounded-lg border border-black/8 bg-white px-3 py-2">
          <span className="text-xs text-neutral-600">{r.scope_summary}</span>
          <button onClick={onConfirmShare} className="inline-flex shrink-0 items-center gap-1.5 rounded-lg bg-[#171826] px-3 py-1.5 text-xs font-medium text-white hover:bg-neutral-800">
            <Link2 className="h-3.5 w-3.5" /> 签发分享链接 · Issue Share Link
          </button>
        </div>
      )}
      {step.tool === "create_share_link" && !r?.preview && r?.url && (
        <a href={r.url} target="_blank" rel="noreferrer" className="block truncate rounded-lg bg-white px-3 py-2 font-mono text-[11px] text-[#3B4AD4] ring-1 ring-black/8">
          {r.url}
        </a>
      )}
      {Array.isArray(r?.trips) && (
        <div className="flex flex-wrap gap-1">
          {r.trips.map((t: { trip_folder: string; count: number }) => (
            <span key={t.trip_folder} className="rounded-md bg-white px-2 py-0.5 text-[11px] ring-1 ring-black/8">
              {t.trip_folder} <span className="text-neutral-400">{t.count}</span>
            </span>
          ))}
        </div>
      )}
    </div>
  );
}
