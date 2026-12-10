import { useEffect, useRef, useState } from "react";
import { Check, Copy, Cpu, Film, FolderSearch, HardDrive, Image, Link2, Plug, Trash2, Upload, UserPlus, Zap } from "lucide-react";
import { ComputeNodeStatus, PluginRecord, UiControl, User, Vault, VisionIndexState } from "../types";
import { api, formatBytes } from "../api";
import { DarkroomCatalog } from "../darkroom";
import { AiConfigCard, ApiTokensCard, FamilyMembersCard, MoraLinkCard, OfficialPlugins, VaultBackupCard } from "./PluginCards";
import { kickPipelines } from "./IndexingPill";
import { useI18n } from "../i18n";

interface Props {
  computeNodes: ComputeNodeStatus[];
  plugins: PluginRecord[];
  vaults: Vault[];
  users?: User[];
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

type Tab = "family" | "ai" | "backup" | "advanced";

const CARD = "rounded-2xl border border-hairline bg-surface p-5 text-ink";
const H2 = "flex items-center gap-2 text-sm font-semibold";
const SUB = "mt-1 text-[11px] text-ink-3";
const INSET = "rounded-xl border border-hairline bg-surface-2";
const INPUT =
  "rounded-lg border border-hairline bg-surface px-3 py-1.5 text-xs text-ink outline-none transition placeholder:text-ink-3 focus:border-accent/60";
const BTN_DARK = "rounded-lg bg-ink px-3 py-1.5 text-xs font-medium text-canvas transition hover:opacity-90 active:scale-[0.98] disabled:opacity-50";
const BTN_LIGHT =
  "inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-3 py-1.5 text-xs font-medium text-ink transition hover:bg-hover disabled:opacity-50";

export function ComputePluginsView({
  computeNodes,
  plugins,
  vaults,
  users,
  visionState,
  catalog,
  canInvite,
  onRefresh,
  onLutsChanged,
  onStartVisionIndex,
  onToast,
}: Props) {
  const { tr, locale } = useI18n();
  const n = (v: number) => v.toLocaleString(locale);
  const [tab, setTab] = useState<Tab>("family");
  const [nodeUrl, setNodeUrl] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [dry, setDry] = useState<Record<string, StackStats>>({});
  const [invite, setInvite] = useState<{ url: string; expires_at: string } | null>(null);
  const [inviteHint, setInviteHint] = useState("");
  const [inviteRole, setInviteRole] = useState<"co_admin" | "editor" | "viewer">("co_admin");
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
      onToast(tr(`已连接 GPU 节点 ${url}`, `Connected GPU node ${url}`));
      await onRefresh();
    });
  };

  const rescan = (v: Vault) =>
    run(`scan-${v.id}`, async () => {
      const r = await api<{ scanned: number; added: number; updated: number; elapsed_ms: number }>(`/vaults/${v.id}/scan`, { body: {} });
      const secs = (r.elapsed_ms / 1000).toFixed(1);
      onToast(
        tr(
          `${v.name}：扫描 ${n(r.scanned)} 个文件 · 新增 ${n(r.added)} · 更新 ${n(r.updated)} · ${secs} 秒`,
          `${v.name}: ${n(r.scanned)} files · ${n(r.added)} new · ${n(r.updated)} updated · ${secs}s`,
        ),
      );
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
        body: { role: inviteRole, display_hint: inviteHint.trim() || undefined },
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
      onToast(tr(`已上传 LUT“${m.name}”`, `Uploaded LUT “${m.name}”`));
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
      onToast(
        kind === "thumbs"
          ? tr("正在后台预热 480px 缩略图", "Prewarming 480px thumbnails in the background")
          : tr("正在后台预热视频代理", "Prewarming video proxies in the background"),
      );
    });

  useEffect(() => setCopied(false), [invite]);

  const pct = visionState?.total ? Math.round(((visionState.completed + visionState.failed) / visionState.total) * 100) : 0;
  const onlineNodes = computeNodes.filter((x) => x.online).length;

  const TABS: { id: Tab; label: string }[] = [
    { id: "family", label: tr("家庭成员", "Family") },
    { id: "ai", label: tr("AI 与插件", "AI & Plugins") },
    { id: "backup", label: tr("备份与远程访问", "Backup & Remote") },
    { id: "advanced", label: tr("高级", "Advanced") },
  ];

  /* ---------------------------------------------------------------- Compute & Indexing */

  const pipelines = (
    <section className={`mora-mutate ${CARD}`}>
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h2 className={H2}>
            <Zap className="h-4 w-4 text-warm" /> {tr("索引流水线", "Indexing Pipelines")}
          </h2>
          <p className={SUB}>{tr("在后台运行，进度显示在顶部栏。", "Runs in the background — progress shows in the top bar.")}</p>
        </div>
        {visionState?.running && (
          <span className="rounded-full bg-accent-soft px-2.5 py-1 text-[11px] font-medium tabular-nums text-accent">
            {tr(`视觉索引中 ${pct}%`, `Vision indexing ${pct}%`)}
          </span>
        )}
      </div>
      <div className="mt-4 flex flex-wrap gap-2">
        <button disabled={visionState?.running} onClick={() => onStartVisionIndex(false)} className={`inline-flex items-center gap-1.5 ${BTN_DARK}`}>
          <Zap className="h-3.5 w-3.5 text-warm" />
          {visionState?.running ? tr(`索引中 ${pct}%`, `Indexing ${pct}%`) : tr("索引新照片", "Index new photos")}
        </button>
        <button disabled={visionState?.running} onClick={() => onStartVisionIndex(true)} className={BTN_LIGHT}>
          {tr("全部重新索引", "Re-index all")}
        </button>
        <button
          disabled={visionState?.running || busy === "vision4"}
          onClick={() => run("vision4", () => onStartVisionIndex(false, 4))}
          className={BTN_LIGHT}
        >
          {tr("加快索引", "Index faster")}
        </button>
        <button disabled={busy === "prewarm-thumbs"} onClick={() => prewarm("thumbs")} className={BTN_LIGHT}>
          <Image className="h-3.5 w-3.5 text-accent" /> {tr("预热缩略图", "Prewarm thumbnails")}
        </button>
        <button disabled={busy === "prewarm-videos"} onClick={() => prewarm("videos")} className={BTN_LIGHT}>
          <Film className="h-3.5 w-3.5 text-warm" /> {tr("预热视频代理", "Prewarm video proxies")}
        </button>
      </div>
    </section>
  );

  const gpuNodes = (
    <section className={CARD}>
      <div className="flex items-center justify-between gap-2">
        <h2 className={H2}>
          <Cpu className="h-4 w-4 text-accent" /> {tr("GPU 节点", "GPU Nodes")}
        </h2>
        {computeNodes.length > 0 && (
          <span className="text-[11px] tabular-nums text-ink-3">
            {tr(`${onlineNodes} / ${computeNodes.length} 在线`, `${onlineNodes} / ${computeNodes.length} online`)}
          </span>
        )}
      </div>
      {computeNodes.length === 0 ? (
        <p className="mt-3 text-xs text-ink-3">{tr("还没有连接 GPU 节点。", "No GPU nodes connected yet.")}</p>
      ) : (
        <div className="mt-4 grid gap-3 md:grid-cols-2">
          {computeNodes.map((node) => {
            const h = node.health;
            const gpu = h?.gpu;
            const vram = gpu && gpu.vram_total_mib ? (gpu.vram_used_mib / gpu.vram_total_mib) * 100 : 0;
            const sf = h?.engines?.spektrafilm;
            const working = h?.caches?.working;
            return (
              <div key={node.id} className={`${INSET} p-4 text-xs`}>
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0">
                    <div className="flex items-center gap-2 font-semibold">
                      <span className={`h-2 w-2 rounded-full ${node.online ? "bg-emerald-500" : "bg-danger"}`} />
                      {h?.node_name ?? node.name}
                      <span className="font-normal text-ink-3">{node.online ? `${node.latency_ms} ms` : tr("离线", "offline")}</span>
                    </div>
                    <div className="mt-0.5 truncate font-mono text-[11px] text-ink-3">{node.endpoint_url}</div>
                  </div>
                  <button
                    onClick={() => run(`rm-${node.id}`, async () => (await api(`/compute/nodes/${node.id}`, { method: "DELETE" }), await onRefresh()))}
                    className="mora-mutate rounded-lg p-1 text-ink-3 transition hover:bg-danger/10 hover:text-danger"
                    title={tr("移除节点", "Remove node")}
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                </div>
                {gpu && (
                  <div className="mt-3">
                    <div className="flex justify-between text-[11px]">
                      <span className="font-medium">{gpu.device_name}</span>
                      <span className="tabular-nums text-ink-3">
                        {(gpu.vram_used_mib / 1024).toFixed(1)} / {(gpu.vram_total_mib / 1024).toFixed(1)} GB
                      </span>
                    </div>
                    <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-hover">
                      <div className="h-full rounded-full bg-accent" style={{ width: `${vram}%` }} />
                    </div>
                  </div>
                )}
                {h && (
                  <dl className="mt-3 grid grid-cols-2 gap-x-3 gap-y-1 text-[11px]">
                    <dt className="text-ink-3">{tr("NAS 挂载", "NAS mount")}</dt>
                    <dd
                      className={`truncate text-right ${h.nas_mount_root ? "text-emerald-700 dark:text-emerald-300" : "text-amber-700 dark:text-amber-300"}`}
                    >
                      {h.nas_mount_root ?? tr("未挂载 · 走上传", "not mounted · uploads")}
                    </dd>
                    <dt className="text-ink-3">{tr("已缓存 RAW", "Cached RAWs")}</dt>
                    <dd className="text-right tabular-nums">
                      {working ? `${working.entries ?? "—"}${typeof working.bytes === "number" ? ` · ${formatBytes(working.bytes)}` : ""}` : "—"}
                    </dd>
                    <dt className="text-ink-3">{tr("胶片 / 相纸", "Film stocks / papers")}</dt>
                    <dd className="text-right">{sf?.available ? `${sf.film_stocks ?? "?"} / ${sf.print_papers ?? "?"}` : tr("SpektraFilm 未启用", "SpektraFilm off")}</dd>
                    <dt className="text-ink-3">{tr("引擎", "Engines")}</dt>
                    <dd className="text-right">
                      {[
                        h.engines?.rawpy && "RAW",
                        h.engines?.heif && "HEIF",
                        h.engines?.ffmpeg && tr("视频", "Video"),
                        sf?.grain === "cuda" && tr("CUDA 颗粒", "CUDA grain"),
                      ]
                        .filter(Boolean)
                        .join(" · ") || "—"}
                    </dd>
                  </dl>
                )}
              </div>
            );
          })}
        </div>
      )}
      <form onSubmit={addNode} className="mora-mutate mt-4 flex gap-2">
        <input value={nodeUrl} onChange={(e) => setNodeUrl(e.target.value)} placeholder="http://192.168.1.20:8120" className={`flex-1 font-mono ${INPUT}`} />
        <button disabled={busy === "node"} className={BTN_DARK}>
          {tr("连接", "Connect")}
        </button>
      </form>
    </section>
  );

  const vaultsCard = (
    <section className={CARD}>
      <h2 className={H2}>
        <FolderSearch className="h-4 w-4 text-accent" /> {tr("图库存储", "Vaults")}
      </h2>
      <p className={SUB}>{tr("重新扫描磁盘上的文件，或先试运行看看会合成多少组堆叠。", "Rescan files on disk, or dry-run first to preview how they stack.")}</p>
      <div className="mt-3 space-y-2">
        {vaults.map((v) => {
          const s = dry[v.id];
          return (
            <div key={v.id} className={`${INSET} px-4 py-3 text-xs`}>
              <div className="flex items-center justify-between gap-2">
                <div className="min-w-0">
                  <div className="font-semibold">
                    {v.name}{" "}
                    {v.read_only_fs && <span className="ml-1 rounded-full bg-hover px-1.5 text-[11px] font-normal text-ink-3">{tr("只读", "read-only")}</span>}
                  </div>
                  <div className="truncate font-mono text-[11px] text-ink-3">{v.root_path ?? tr("托管图库", "Managed library")}</div>
                </div>
                {v.root_path && (
                  <div className="mora-mutate flex shrink-0 gap-1.5">
                    <button disabled={!!busy} onClick={() => dryRun(v)} className={`${BTN_LIGHT} px-2.5 py-1`}>
                      {busy === `dry-${v.id}` ? tr("统计中…", "Counting…") : tr("试运行堆叠", "Dry-run stacks")}
                    </button>
                    <button disabled={!!busy} onClick={() => rescan(v)} className={`${BTN_DARK} px-2.5 py-1`}>
                      {busy === `scan-${v.id}` ? tr("扫描中…", "Scanning…") : tr("重新扫描", "Rescan")}
                    </button>
                  </div>
                )}
              </div>
              {s && (
                <div className="mt-2 grid grid-cols-4 gap-2 border-t border-hairline pt-2 text-center">
                  {(
                    [
                      [tr("文件", "Files"), s.total_files],
                      [tr("堆叠", "Stacks"), s.total_stacks],
                      [tr("多层堆叠", "Multi-layer"), s.multi_layer_stacks],
                      [tr("孤立编辑", "Orphan edits"), s.edit_orphans],
                    ] as const
                  ).map(([k, val]) => (
                    <div key={k}>
                      <div className="text-sm font-semibold tabular-nums">{n(val)}</div>
                      <div className="text-[11px] text-ink-3">{k}</div>
                    </div>
                  ))}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );

  /* ---------------------------------------------------------------- AI & Plugins */

  const pluginsCard = (
    <section className={CARD}>
      <h2 className={H2}>
        <Plug className="h-4 w-4 text-ink-3" /> {tr("已安装插件", "Installed Plugins")}
      </h2>
      <div className="mt-3 divide-y divide-hairline">
        {plugins.length === 0 && catalog.stages.every((s) => s.kind !== "custom") && (
          <div className="py-2 text-xs text-ink-3">{tr("还没有安装插件。", "No plugins installed yet.")}</div>
        )}
        {plugins.map((p) => (
          <PluginRow
            key={p.id}
            plugin={p}
            online={!!p.endpoint_url && computeNodes.some((x) => x.online && x.endpoint_url === p.endpoint_url)}
            onSaved={onRefresh}
            onToast={onToast}
          />
        ))}
        {catalog.stages
          .filter((s) => s.kind === "custom")
          .map((s) => (
            <div key={s.id} className="flex items-center gap-3 py-2.5 text-xs">
              <span className="h-2 w-2 rounded-full bg-emerald-500" />
              <span className="font-medium">{s.name}</span>
              <span className="rounded-full bg-warm/15 px-1.5 py-0.5 font-mono text-[11px] text-warm">@mora_filter</span>
              <span className="truncate text-ink-3">{s.description}</span>
            </div>
          ))}
      </div>
    </section>
  );

  const lutsCard = (
    <section className={CARD}>
      <div className="flex items-center justify-between">
        <h2 className={H2}>
          <HardDrive className="h-4 w-4 text-warm" /> {tr(".cube LUT 管理", ".cube LUTs")}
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
        <button disabled={busy === "lut"} onClick={() => lutInput.current?.click()} className={`mora-mutate ${BTN_LIGHT} px-2.5 py-1`}>
          <Upload className="h-3 w-3" /> {tr("上传", "Upload")}
        </button>
      </div>
      <div className="mt-3 space-y-1 text-xs">
        {catalog.luts.length === 0 && <div className="text-ink-3">{tr("还没有自定义 LUT。", "No custom LUTs yet.")}</div>}
        {catalog.luts.map((l) => (
          <div key={l.id} className="flex items-center justify-between rounded-lg bg-surface-2 px-3 py-1.5">
            <span>
              {l.name} <span className="text-ink-3">{l.size ? `${l.size}³` : ""}</span>
            </span>
            <button onClick={() => deleteLut(l.id)} title={tr("删除", "Delete")} className="mora-mutate text-ink-3 transition hover:text-danger">
              <Trash2 className="h-3.5 w-3.5" />
            </button>
          </div>
        ))}
      </div>
    </section>
  );

  /* ---------------------------------------------------------------- API & Family */

  const inviteCard = (
    <section className={`mora-mutate ${CARD}`}>
      <h2 className={H2}>
        <UserPlus className="h-4 w-4 text-emerald-600 dark:text-emerald-400" /> {tr("邀请家庭成员", "Invite Family")}
      </h2>
      <p className={SUB}>
        {tr("生成一次性邀请链接，家人打开后即可按所选角色加入共享图库。", "One-time link — joins the shared library with the selected role.")}
      </p>
      <div className="mt-3 flex flex-wrap gap-2">
        <input
          value={inviteHint}
          onChange={(e) => setInviteHint(e.target.value)}
          placeholder={tr("称呼提示（可选）", "Name hint (optional)")}
          className={`min-w-[160px] flex-1 ${INPUT}`}
        />
        <select
          aria-label={tr("角色", "Role")}
          value={inviteRole}
          onChange={(e) => setInviteRole(e.target.value as "co_admin" | "editor" | "viewer")}
          className={INPUT}
        >
          <option value="co_admin">{tr("共同管理员", "Co-admin")}</option>
          <option value="editor">{tr("编辑者", "Editor")}</option>
          <option value="viewer">{tr("仅查看", "Viewer")}</option>
        </select>
        <button
          disabled={!canInvite || busy === "invite"}
          onClick={makeInvite}
          title={canInvite ? "" : tr("以所有者或共同管理员身份登录后才能邀请", "Sign in as an owner or co-admin to invite")}
          className="inline-flex items-center gap-1.5 rounded-lg bg-emerald-600 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-emerald-700 disabled:opacity-40"
        >
          <Link2 className="h-3.5 w-3.5" /> {tr("生成链接", "Create link")}
        </button>
      </div>
      {invite && (
        <button
          onClick={() => navigator.clipboard?.writeText(invite.url).then(() => setCopied(true))}
          className="mt-3 flex w-full items-center justify-between gap-2 rounded-lg bg-emerald-500/10 px-3 py-2 text-left ring-1 ring-emerald-500/20"
        >
          <span className="truncate font-mono text-[11px] text-emerald-900 dark:text-emerald-100">{invite.url}</span>
          <span className="inline-flex shrink-0 items-center gap-1 text-[11px] font-medium text-emerald-700 dark:text-emerald-300">
            {copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
            {copied ? tr("已复制", "Copied") : tr("复制", "Copy")}
          </span>
        </button>
      )}
      {invite && (
        <div className="mt-1 text-[11px] text-ink-3">
          {tr("过期时间", "Expires")} {new Date(invite.expires_at).toLocaleString(locale)}
        </div>
      )}
    </section>
  );

  return (
    <div className="mx-auto max-w-5xl space-y-5 pb-16 text-ink">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">{tr("设置", "Settings")}</h1>
        </div>
      </div>

      <div className="-mx-1 overflow-x-auto px-1">
        <div role="tablist" className="inline-flex gap-0.5 rounded-xl border border-hairline bg-surface-2 p-1">
          {TABS.map((t) => (
            <button
              key={t.id}
              role="tab"
              aria-selected={tab === t.id}
              onClick={() => setTab(t.id)}
              className={`whitespace-nowrap rounded-lg px-3.5 py-1.5 text-xs font-medium transition ${
                tab === t.id ? "bg-surface text-ink shadow-sm ring-1 ring-hairline" : "text-ink-3 hover:text-ink"
              }`}
            >
              {t.label}
            </button>
          ))}
        </div>
      </div>

      {tab === "family" && (
        <>
          <FamilyMembersCard users={users} />
          {inviteCard}
        </>
      )}

      {tab === "ai" && (
        <>
          <AiConfigCard onToast={onToast} />
          {pluginsCard}
          {lutsCard}
          <OfficialPlugins />
        </>
      )}

      {tab === "backup" && (
        <>
          <VaultBackupCard onToast={onToast} />
          <MoraLinkCard onToast={onToast} />
        </>
      )}

      {tab === "advanced" && (
        <>
          {pipelines}
          {gpuNodes}
          {vaultsCard}
          <ApiTokensCard onToast={onToast} />
        </>
      )}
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
  const { tr } = useI18n();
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

  const FIELD = "mt-1 w-full rounded-lg border border-hairline bg-surface px-2 py-1 text-xs text-ink outline-none focus:border-accent/60";

  return (
    <div className="py-2.5 text-xs">
      <div className="flex items-center gap-3">
        <span className={`h-2 w-2 shrink-0 rounded-full ${enabled && (online || !plugin.endpoint_url) ? "bg-emerald-500" : "bg-danger"}`} />
        <div className="min-w-0 flex-1">
          <div className="truncate font-medium">{plugin.name}</div>
          <div className="truncate text-[11px] text-ink-3">
            v{plugin.version} · {plugin.capabilities.join(" · ")}
          </div>
        </div>
        {schema.length > 0 && (
          <button onClick={() => setOpen((v) => !v)} className="mora-mutate rounded-lg px-2 py-1 text-xs text-ink-2 transition hover:bg-hover">
            {open ? tr("收起", "Close") : tr("配置", "Configure")}
          </button>
        )}
        <button
          onClick={() =>
            patch(
              { enabled: !enabled },
              enabled ? tr(`已停用 ${plugin.name}`, `${plugin.name} disabled`) : tr(`已启用 ${plugin.name}`, `${plugin.name} enabled`),
            )
          }
          className={`mora-mutate relative h-5 w-9 shrink-0 rounded-full transition ${enabled ? "bg-emerald-500" : "bg-hairline-strong"}`}
          title={enabled ? tr("停用", "Disable") : tr("启用", "Enable")}
        >
          <span className={`absolute left-0.5 top-0.5 h-4 w-4 rounded-full bg-white shadow transition-transform duration-150 ease-out ${enabled ? "translate-x-4" : "translate-x-0"}`} />
        </button>
      </div>
      {open && (
        <div className="mt-3 grid gap-3 rounded-xl border border-hairline bg-surface-2 p-3 sm:grid-cols-2">
          {schema.map((c) => {
            const v = config[c.key] ?? c.default;
            const set = (val: unknown) => setConfig((p) => ({ ...p, [c.key]: val }));
            return (
              <label key={c.key} className="block">
                <span className="flex justify-between text-[11px] text-ink-3">
                  {c.label}
                  {c.type === "slider" && <span className="font-mono">{String(v ?? "")}</span>}
                </span>
                {c.type === "slider" && (
                  <input type="range" min={c.min} max={c.max} step={c.step} value={Number(v ?? 0)} onChange={(e) => set(Number(e.target.value))} className="w-full accent-accent" />
                )}
                {c.type === "select" && (
                  <select value={String(v ?? "")} onChange={(e) => set(e.target.value)} className={FIELD}>
                    {(c.options ?? []).map((o) => (
                      <option key={o.value} value={o.value}>
                        {o.label}
                      </option>
                    ))}
                  </select>
                )}
                {c.type === "toggle" && <input type="checkbox" checked={!!v} onChange={(e) => set(e.target.checked)} className="mt-1.5 block accent-accent" />}
                {(c.type === "text" || c.type === "color") && <input type={c.type} value={String(v ?? "")} onChange={(e) => set(e.target.value)} className={FIELD} />}
              </label>
            );
          })}
          <div className="sm:col-span-2">
            <button
              onClick={() => patch({ config }, tr(`已保存 ${plugin.name} 的默认设置`, `Saved ${plugin.name} defaults`))}
              className="rounded-lg bg-ink px-3 py-1.5 text-xs font-medium text-canvas transition hover:opacity-90 active:scale-[0.98]"
            >
              {tr("保存", "Save")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
