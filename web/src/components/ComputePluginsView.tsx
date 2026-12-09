import { useEffect, useRef, useState } from "react";
import { Check, Copy, Cpu, Film, FolderSearch, HardDrive, Image, Link2, Plug, Sparkles, Trash2, Upload, UserPlus, Zap } from "lucide-react";
import { ComputeNodeStatus, PluginRecord, UiControl, Vault, VisionIndexState } from "../types";
import { api, formatBytes } from "../api";
import { DarkroomCatalog } from "../darkroom";
import { AiConfigCard, ApiTokensCard, MoraLinkCard, OfficialPlugins, VaultBackupCard } from "./PluginCards";
import { kickPipelines } from "./IndexingPill";

interface Props {
  computeNodes: ComputeNodeStatus[];
  plugins: PluginRecord[];
  vaults: Vault[];
  visionState: VisionIndexState | null;
  catalog: DarkroomCatalog;
  canInvite: boolean;
  onRefresh: () => Promise<void>;
  onLutsChanged: () => void;
  onStartVisionIndex: (force: boolean, concurrency?: number) => Promise<void>;
  onToast: (msg: string) => void;
}

interface StackStats {
  total_files: number;
  total_stacks: number;
  multi_layer_stacks: number;
  edit_orphans: number;
}

const CARD = "rounded-2xl border border-black/8 bg-white p-5";
const H2 = "flex items-center gap-2 text-sm font-semibold";

export function ComputePluginsView({
  computeNodes,
  plugins,
  vaults,
  visionState,
  catalog,
  canInvite,
  onRefresh,
  onLutsChanged,
  onStartVisionIndex,
  onToast,
}: Props) {
  const [nodeUrl, setNodeUrl] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [dry, setDry] = useState<Record<string, StackStats>>({});
  const [invite, setInvite] = useState<{ url: string; expires_at: string } | null>(null);
  const [inviteHint, setInviteHint] = useState("");
  const [copied, setCopied] = useState(false);
  const lutInput = useRef<HTMLInputElement | null>(null);

  async function run<T>(key: string, fn: () => Promise<T>) {
    setBusy(key);
    try {
      return await fn();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  const addNode = (e: React.FormEvent) => {
    e.preventDefault();
    const url = nodeUrl.trim();
    if (!url) return;
    run("node", async () => {
      await api("/compute/nodes", { body: { name: new URL(url).hostname, endpoint_url: url, priority: 10 } });
      setNodeUrl("");
      onToast(`Connected GPU node ${url}`);
      await onRefresh();
    });
  };

  const rescan = (v: Vault) =>
    run(`scan-${v.id}`, async () => {
      const r = await api<{ scanned: number; added: number; updated: number; elapsed_ms: number }>(`/vaults/${v.id}/scan`, { body: {} });
      onToast(`${v.name}: ${r.scanned.toLocaleString()} files · ${r.added} new · ${r.updated} updated · ${(r.elapsed_ms / 1000).toFixed(1)}s`);
      await onRefresh();
    });

  const dryRun = (v: Vault) =>
    run(`dry-${v.id}`, async () => {
      const r = await api<{ stack_stats: StackStats }>(`/vaults/${v.id}/scan/dry-run`, { method: "POST" });
      setDry((d) => ({ ...d, [v.id]: r.stack_stats }));
    });

  const makeInvite = () =>
    run("invite", async () => {
      const r = await api<{ invite_path: string; expires_at: string }>("/auth/invite", {
        body: { role: "co_admin", display_hint: inviteHint.trim() || undefined },
      });
      const url = `${window.location.origin}${r.invite_path}`;
      setInvite({ url, expires_at: r.expires_at });
      navigator.clipboard?.writeText(url).then(() => setCopied(true)).catch(() => {});
    });

  const uploadLut = (file: File) =>
    run("lut", async () => {
      const fd = new FormData();
      fd.append("file", file, file.name);
      const m = await api<{ name: string }>("/luts", { method: "POST", body: fd });
      onToast(`Uploaded LUT “${m.name}”`);
      onLutsChanged();
    });

  const deleteLut = (id: string) =>
    run(`lut-${id}`, async () => {
      await api(`/luts/${id}`, { method: "DELETE" });
      onLutsChanged();
    });

  const prewarm = (kind: "thumbs" | "videos") =>
    run(`prewarm-${kind}`, async () => {
      await api(`/prewarm/${kind}`, { body: kind === "thumbs" ? { size: 480, concurrency: 12 } : { concurrency: 2 } });
      kickPipelines();
      onToast(kind === "thumbs" ? "Prewarming 480px thumbnails in the background" : "Prewarming video proxies in the background");
    });

  useEffect(() => setCopied(false), [invite]);

  const pct = visionState?.total ? Math.round(((visionState.completed + visionState.failed) / visionState.total) * 100) : 0;

  return (
    <div className="mx-auto max-w-5xl space-y-5 pb-16">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">GPU & Plugins</h1>
          <p className="mt-0.5 text-xs text-neutral-500">Compute nodes, darkroom plugins, LUTs, family access and vault scans.</p>
        </div>
        <div className="mora-mutate flex items-center gap-2">
          <button
            disabled={visionState?.running}
            onClick={() => onStartVisionIndex(false)}
            className="inline-flex items-center gap-1.5 rounded-xl bg-[#171826] px-3.5 py-2 text-xs font-medium text-white hover:bg-neutral-800 disabled:opacity-50"
          >
            <Zap className="h-3.5 w-3.5 text-[#FFA563]" />
            {visionState?.running ? `Indexing ${pct}%` : "Index new photos"}
          </button>
          <button
            disabled={visionState?.running}
            onClick={() => onStartVisionIndex(true)}
            className="rounded-xl border border-black/10 bg-white px-3 py-2 text-xs font-medium hover:bg-neutral-50 disabled:opacity-50"
          >
            Re-index all
          </button>
        </div>
      </div>

      {/* GPU nodes */}
      <section className={CARD}>
        <h2 className={H2}>
          <Cpu className="h-4 w-4 text-[#4E60EC]" /> GPU Nodes
        </h2>
        <div className="mt-4 grid gap-3 md:grid-cols-2">
          {computeNodes.map((n) => {
            const h = n.health;
            const gpu = h?.gpu;
            const vram = gpu && gpu.vram_total_mib ? (gpu.vram_used_mib / gpu.vram_total_mib) * 100 : 0;
            const sf = h?.engines?.spektrafilm;
            const working = h?.caches?.working;
            return (
              <div key={n.id} className="rounded-xl border border-black/6 bg-[#FDFBF8] p-4 text-xs">
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0">
                    <div className="flex items-center gap-2 font-semibold">
                      <span className={`h-2 w-2 rounded-full ${n.online ? "bg-emerald-500" : "bg-red-400"}`} />
                      {h?.node_name ?? n.name}
                      <span className="font-normal text-neutral-400">{n.online ? `${n.latency_ms} ms` : "offline"}</span>
                    </div>
                    <div className="mt-0.5 truncate font-mono text-[10.5px] text-neutral-400">{n.endpoint_url}</div>
                  </div>
                  <button
                    onClick={() => run(`rm-${n.id}`, async () => (await api(`/compute/nodes/${n.id}`, { method: "DELETE" }), await onRefresh()))}
                    className="mora-mutate rounded p-1 text-neutral-300 hover:bg-red-50 hover:text-red-500"
                    title="Remove node"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                </div>
                {gpu && (
                  <div className="mt-3">
                    <div className="flex justify-between text-[11px]">
                      <span className="font-medium">{gpu.device_name}</span>
                      <span className="tabular-nums text-neutral-500">
                        {(gpu.vram_used_mib / 1024).toFixed(1)} / {(gpu.vram_total_mib / 1024).toFixed(1)} GB
                      </span>
                    </div>
                    <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-black/8">
                      <div className="h-full rounded-full bg-gradient-to-r from-[#4E60EC] to-[#8266FA]" style={{ width: `${vram}%` }} />
                    </div>
                  </div>
                )}
                {h && (
                  <dl className="mt-3 grid grid-cols-2 gap-x-3 gap-y-1 text-[11px]">
                    <dt className="text-neutral-400">NAS mount</dt>
                    <dd className={`truncate text-right ${h.nas_mount_root ? "text-emerald-700" : "text-amber-700"}`}>
                      {h.nas_mount_root ?? "not mounted · uploads"}
                    </dd>
                    <dt className="text-neutral-400">Cached RAWs</dt>
                    <dd className="text-right tabular-nums">
                      {working ? `${working.entries ?? "—"}${typeof working.bytes === "number" ? ` · ${formatBytes(working.bytes)}` : ""}` : "—"}
                    </dd>
                    <dt className="text-neutral-400">Film stocks / papers</dt>
                    <dd className="text-right">{sf?.available ? `${sf.film_stocks ?? "?"} / ${sf.print_papers ?? "?"}` : "SpektraFilm off"}</dd>
                    <dt className="text-neutral-400">Engines</dt>
                    <dd className="text-right">
                      {[h.engines?.rawpy && "RAW", h.engines?.heif && "HEIF", h.engines?.ffmpeg && "Video", sf?.grain === "cuda" && "CUDA grain"]
                        .filter(Boolean)
                        .join(" · ") || "—"}
                    </dd>
                  </dl>
                )}
              </div>
            );
          })}
        </div>
        <form onSubmit={addNode} className="mora-mutate mt-4 flex gap-2">
          <input
            value={nodeUrl}
            onChange={(e) => setNodeUrl(e.target.value)}
            placeholder="http://192.168.1.20:8120"
            className="flex-1 rounded-lg border border-black/10 bg-white px-3 py-1.5 font-mono text-xs outline-none focus:border-[#4E60EC]"
          />
          <button disabled={busy === "node"} className="rounded-lg bg-[#171826] px-3.5 text-xs font-medium text-white disabled:opacity-50">
            Connect
          </button>
        </form>
        <div className="mora-mutate mt-4 border-t border-black/6 pt-3">
          <div className="text-[11px] text-neutral-500">Library maintenance · runs in the background, progress in the top bar</div>
          <div className="mt-2 flex flex-wrap gap-2 text-xs">
            <button
              disabled={visionState?.running || busy === "vision4"}
              onClick={() => run("vision4", () => onStartVisionIndex(false, 4))}
              className="inline-flex items-center gap-1.5 rounded-lg border border-black/10 bg-white px-3 py-1.5 font-medium hover:bg-neutral-50 disabled:opacity-50"
            >
              <Sparkles className="h-3.5 w-3.5 text-[#8266FA]" /> GPU 视觉索引 (4x 并发)
            </button>
            <button
              disabled={busy === "prewarm-thumbs"}
              onClick={() => prewarm("thumbs")}
              className="inline-flex items-center gap-1.5 rounded-lg border border-black/10 bg-white px-3 py-1.5 font-medium hover:bg-neutral-50 disabled:opacity-50"
            >
              <Image className="h-3.5 w-3.5 text-[#4E60EC]" /> 预热缩略图
            </button>
            <button
              disabled={busy === "prewarm-videos"}
              onClick={() => prewarm("videos")}
              className="inline-flex items-center gap-1.5 rounded-lg border border-black/10 bg-white px-3 py-1.5 font-medium hover:bg-neutral-50 disabled:opacity-50"
            >
              <Film className="h-3.5 w-3.5 text-[#FFA563]" /> 预热视频代理
            </button>
          </div>
        </div>
      </section>

      {/* Plugins */}
      <section className={CARD}>
        <h2 className={H2}>
          <Plug className="h-4 w-4 text-[#8266FA]" /> Plugins
        </h2>
        <div className="mt-3 divide-y divide-black/6">
          {plugins.map((p) => (
            <PluginRow key={p.id} plugin={p} online={!!p.endpoint_url && computeNodes.some((n) => n.online && n.endpoint_url === p.endpoint_url)} onSaved={onRefresh} onToast={onToast} />
          ))}
          {catalog.stages
            .filter((s) => s.kind === "custom")
            .map((s) => (
              <div key={s.id} className="flex items-center gap-3 py-2.5 text-xs">
                <span className="h-2 w-2 rounded-full bg-emerald-500" />
                <span className="font-medium">{s.name}</span>
                <span className="rounded bg-[#FFA563]/15 px-1.5 py-0.5 font-mono text-[10px] text-[#9C4A0B]">@mora_filter</span>
                <span className="truncate text-neutral-400">{s.description}</span>
              </div>
            ))}
        </div>
      </section>

      <div className="grid gap-5 lg:grid-cols-2">
        <AiConfigCard onToast={onToast} />
        <MoraLinkCard onToast={onToast} />
      </div>
      <VaultBackupCard onToast={onToast} />
      <ApiTokensCard onToast={onToast} />
      <OfficialPlugins />

      <div className="grid gap-5 lg:grid-cols-2">
        {/* LUTs */}
        <section className={CARD}>
          <div className="flex items-center justify-between">
            <h2 className={H2}>
              <HardDrive className="h-4 w-4 text-[#FFA563]" /> .cube LUTs
            </h2>
            <input
              ref={lutInput}
              type="file"
              accept=".cube"
              className="hidden"
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f) uploadLut(f);
                e.target.value = "";
              }}
            />
            <button
              disabled={busy === "lut"}
              onClick={() => lutInput.current?.click()}
              className="mora-mutate inline-flex items-center gap-1 rounded-lg border border-black/10 px-2.5 py-1 text-xs hover:bg-neutral-50"
            >
              <Upload className="h-3 w-3" /> Upload
            </button>
          </div>
          <div className="mt-3 space-y-1 text-xs">
            {catalog.luts.length === 0 && <div className="text-neutral-400">No custom LUTs yet.</div>}
            {catalog.luts.map((l) => (
              <div key={l.id} className="flex items-center justify-between rounded-lg bg-[#FDFBF8] px-3 py-1.5">
                <span>
                  {l.name} <span className="text-neutral-400">{l.size ? `${l.size}³` : ""}</span>
                </span>
                <button onClick={() => deleteLut(l.id)} className="mora-mutate text-neutral-300 hover:text-red-500">
                  <Trash2 className="h-3.5 w-3.5" />
                </button>
              </div>
            ))}
          </div>
        </section>

        {/* Family invite */}
        <section className={`mora-mutate ${CARD}`}>
          <h2 className={H2}>
            <UserPlus className="h-4 w-4 text-emerald-600" /> Invite Family
          </h2>
          <p className="mt-1 text-[11px] text-neutral-500">One-time link · joins as co-admin of the shared library.</p>
          <div className="mt-3 flex gap-2">
            <input
              value={inviteHint}
              onChange={(e) => setInviteHint(e.target.value)}
              placeholder="Name hint (optional)"
              className="flex-1 rounded-lg border border-black/10 px-3 py-1.5 text-xs outline-none focus:border-[#4E60EC]"
            />
            <button
              disabled={!canInvite || busy === "invite"}
              onClick={makeInvite}
              title={canInvite ? "" : "Sign in as an owner or co-admin to invite"}
              className="inline-flex items-center gap-1.5 rounded-lg bg-emerald-600 px-3 text-xs font-medium text-white hover:bg-emerald-700 disabled:opacity-40"
            >
              <Link2 className="h-3.5 w-3.5" /> Create link
            </button>
          </div>
          {invite && (
            <button
              onClick={() => navigator.clipboard?.writeText(invite.url).then(() => setCopied(true))}
              className="mt-3 flex w-full items-center justify-between gap-2 rounded-lg bg-emerald-50 px-3 py-2 text-left"
            >
              <span className="truncate font-mono text-[11px] text-emerald-900">{invite.url}</span>
              <span className="inline-flex shrink-0 items-center gap-1 text-[11px] font-medium text-emerald-700">
                {copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
                {copied ? "Copied" : "Copy"}
              </span>
            </button>
          )}
          {invite && <div className="mt-1 text-[10.5px] text-neutral-400">Expires {new Date(invite.expires_at).toLocaleString()}</div>}
        </section>
      </div>

      {/* Vaults */}
      <section className={CARD}>
        <h2 className={H2}>
          <FolderSearch className="h-4 w-4 text-[#4E60EC]" /> Vaults
        </h2>
        <div className="mt-3 space-y-2">
          {vaults.map((v) => {
            const s = dry[v.id];
            return (
              <div key={v.id} className="rounded-xl bg-[#FDFBF8] px-4 py-3 text-xs">
                <div className="flex items-center justify-between gap-2">
                  <div className="min-w-0">
                    <div className="font-semibold">
                      {v.name} {v.read_only_fs && <span className="ml-1 rounded bg-black/5 px-1.5 text-[10px] font-normal text-neutral-500">read-only</span>}
                    </div>
                    <div className="truncate font-mono text-[10.5px] text-neutral-400">{v.root_path ?? "Managed library"}</div>
                  </div>
                  {v.root_path && (
                    <div className="mora-mutate flex shrink-0 gap-1.5">
                      <button
                        disabled={!!busy}
                        onClick={() => dryRun(v)}
                        className="rounded-lg border border-black/10 bg-white px-2.5 py-1 hover:bg-neutral-50 disabled:opacity-50"
                      >
                        {busy === `dry-${v.id}` ? "Counting…" : "Dry-run stacks"}
                      </button>
                      <button
                        disabled={!!busy}
                        onClick={() => rescan(v)}
                        className="rounded-lg bg-[#171826] px-2.5 py-1 font-medium text-white disabled:opacity-50"
                      >
                        {busy === `scan-${v.id}` ? "Scanning…" : "Rescan"}
                      </button>
                    </div>
                  )}
                </div>
                {s && (
                  <div className="mt-2 grid grid-cols-4 gap-2 border-t border-black/5 pt-2 text-center">
                    {(
                      [
                        ["Files", s.total_files],
                        ["Stacks", s.total_stacks],
                        ["Multi-layer", s.multi_layer_stacks],
                        ["Orphan edits", s.edit_orphans],
                      ] as const
                    ).map(([k, val]) => (
                      <div key={k}>
                        <div className="text-sm font-semibold tabular-nums">{val.toLocaleString()}</div>
                        <div className="text-[10px] text-neutral-400">{k}</div>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </section>
    </div>
  );
}

function PluginRow({
  plugin,
  online,
  onSaved,
  onToast,
}: {
  plugin: PluginRecord;
  online: boolean;
  onSaved: () => Promise<void>;
  onToast: (msg: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const enabled = plugin.enabled !== false;
  const schema: UiControl[] = plugin.ui_schema?.config_controls ?? plugin.ui_schema?.controls ?? [];
  const [config, setConfig] = useState<Record<string, unknown>>(plugin.config ?? {});

  useEffect(() => setConfig(plugin.config ?? {}), [plugin.config]);

  async function patch(body: Record<string, unknown>, msg: string) {
    try {
      await api(`/plugins/${encodeURIComponent(plugin.id)}`, { method: "PATCH", body });
      onToast(msg);
      await onSaved();
    } catch (e) {
      onToast((e as Error).message);
    }
  }

  return (
    <div className="py-2.5 text-xs">
      <div className="flex items-center gap-3">
        <span className={`h-2 w-2 shrink-0 rounded-full ${enabled && (online || !plugin.endpoint_url) ? "bg-emerald-500" : "bg-red-400"}`} />
        <div className="min-w-0 flex-1">
          <div className="truncate font-medium">{plugin.name}</div>
          <div className="truncate text-[10.5px] text-neutral-400">
            v{plugin.version} · {plugin.capabilities.join(" · ")}
          </div>
        </div>
        {schema.length > 0 && (
          <button onClick={() => setOpen((v) => !v)} className="mora-mutate rounded-lg px-2 py-1 text-[11px] text-neutral-500 hover:bg-black/5">
            {open ? "Close" : "Configure"}
          </button>
        )}
        <button
          onClick={() => patch({ enabled: !enabled }, `${plugin.name} ${enabled ? "disabled" : "enabled"}`)}
          className={`mora-mutate relative h-5 w-9 shrink-0 rounded-full transition ${enabled ? "bg-emerald-500" : "bg-black/15"}`}
          title={enabled ? "Disable" : "Enable"}
        >
          <span className={`absolute top-0.5 h-4 w-4 rounded-full bg-white shadow transition-all ${enabled ? "left-[18px]" : "left-0.5"}`} />
        </button>
      </div>
      {open && (
        <div className="mt-3 grid gap-3 rounded-xl bg-[#FDFBF8] p-3 sm:grid-cols-2">
          {schema.map((c) => {
            const v = config[c.key] ?? c.default;
            const set = (val: unknown) => setConfig((p) => ({ ...p, [c.key]: val }));
            return (
              <label key={c.key} className="block">
                <span className="flex justify-between text-[11px] text-neutral-500">
                  {c.label}
                  {c.type === "slider" && <span className="font-mono">{String(v ?? "")}</span>}
                </span>
                {c.type === "slider" && (
                  <input type="range" min={c.min} max={c.max} step={c.step} value={Number(v ?? 0)} onChange={(e) => set(Number(e.target.value))} className="w-full accent-[#4E60EC]" />
                )}
                {c.type === "select" && (
                  <select value={String(v ?? "")} onChange={(e) => set(e.target.value)} className="mt-1 w-full rounded-lg border border-black/10 bg-white px-2 py-1 text-xs">
                    {(c.options ?? []).map((o) => (
                      <option key={o.value} value={o.value}>
                        {o.label}
                      </option>
                    ))}
                  </select>
                )}
                {c.type === "toggle" && <input type="checkbox" checked={!!v} onChange={(e) => set(e.target.checked)} className="mt-1.5 block accent-[#4E60EC]" />}
                {(c.type === "text" || c.type === "color") && (
                  <input type={c.type} value={String(v ?? "")} onChange={(e) => set(e.target.value)} className="mt-1 w-full rounded-lg border border-black/10 bg-white px-2 py-1 text-xs" />
                )}
              </label>
            );
          })}
          <div className="sm:col-span-2">
            <button onClick={() => patch({ config }, `Saved ${plugin.name} defaults`)} className="rounded-lg bg-[#171826] px-3 py-1.5 text-[11px] font-medium text-white">
              Save
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
