import { useCallback, useEffect, useState } from "react";
import { BookOpen, Check, Copy, Eye, FileJson, Globe, KeyRound, Printer, ShieldCheck, Terminal, Users } from "lucide-react";
import { api, formatBytes } from "../api";
import { qrPath } from "../qr";
import { ApiTokenInfo, User } from "../types";
import { useI18n } from "../i18n";

const CARD = "rounded-2xl border border-hairline bg-surface p-5 text-ink";
const INPUT =
  "w-full rounded-lg border border-hairline bg-surface px-2.5 py-1.5 text-xs text-ink outline-none transition placeholder:text-ink-3 focus:border-accent/60";
const LABEL = "block text-[11px] text-ink-3";
const BTN_DARK = "rounded-lg bg-ink px-3 py-1.5 text-xs font-medium text-canvas transition hover:opacity-90 active:scale-[0.98] disabled:opacity-50";
const BTN_LIGHT = "rounded-lg border border-hairline bg-surface px-3 py-1.5 text-[11px] font-medium text-ink transition hover:bg-hover disabled:opacity-50";
const SUCCESS = "bg-emerald-500/10 text-emerald-800 ring-1 ring-emerald-500/20 dark:text-emerald-200";
const FAILURE = "bg-danger/10 text-danger ring-1 ring-danger/20";

type Toast = (msg: string) => void;

function Dot({ on }: { on: boolean }) {
  return <span className={`h-2 w-2 shrink-0 rounded-full ${on ? "bg-emerald-500" : "bg-ink-3/40"}`} />;
}

function Field({ label, children, className = "" }: { label: string; children: React.ReactNode; className?: string }) {
  return (
    <label className={`space-y-1 ${className}`}>
      <span className={LABEL}>{label}</span>
      {children}
    </label>
  );
}

/** Run an async action, surfacing failures as a toast. */
function useBusy(onToast: Toast) {
  const [busy, setBusy] = useState<string | null>(null);
  const run = useCallback(
    async (key: string, fn: () => Promise<void>) => {
      setBusy(key);
      try {
        await fn();
      } catch (e) {
        onToast((e as Error).message);
      } finally {
        setBusy(null);
      }
    },
    [onToast]
  );
  return { busy, run };
}

/* ------------------------------------------------------------------ BYOK vision AI */

interface AiConfig {
  configured: boolean;
  provider?: string;
  base_url?: string;
  model?: string;
  has_key: boolean;
  key_hint?: string | null;
}

const PROVIDERS: { id: string; label: [string, string]; base: string }[] = [
  { id: "openai", label: ["OpenAI 兼容", "OpenAI Compatible"], base: "https://api.openai.com/v1" },
  { id: "gemini", label: ["Gemini", "Gemini"], base: "https://generativelanguage.googleapis.com/v1beta/openai" },
  { id: "ollama", label: ["Ollama", "Ollama"], base: "http://127.0.0.1:11434/v1" },
  { id: "anthropic", label: ["Anthropic", "Anthropic"], base: "https://api.anthropic.com" },
];

export function AiConfigCard({ onToast }: { onToast: Toast }) {
  const { tr } = useI18n();
  const [cfg, setCfg] = useState<AiConfig | null>(null);
  const [form, setForm] = useState({ provider: "openai", base_url: "", model: "", api_key: "" });
  const { busy, run } = useBusy(onToast);

  const apply = (c: AiConfig) => {
    setCfg(c);
    setForm({ provider: c.provider ?? "openai", base_url: c.base_url ?? "", model: c.model ?? "", api_key: "" });
  };

  useEffect(() => {
    api<AiConfig>("/ai/config").then(apply).catch(() => {});
  }, []);

  const provider = PROVIDERS.find((p) => p.id === form.provider) ?? PROVIDERS[0];

  return (
    <section className={CARD}>
      <div className="flex items-center gap-2 text-sm font-semibold">
        <Dot on={!!cfg?.configured} /> {tr("AI 选片与助手", "AI curation & assistant")}
      </div>
      <p className="mt-1 text-[11px] text-ink-3">
        {tr(
          "驱动 ⌘K 命令和“交给 Mora 选片”。请求从这台服务器直接发往你的服务商，密钥加密保存。",
          "Powers ⌘K and “Curate photos”. Calls go straight from this server to your provider; the key is sealed at rest.",
        )}
      </p>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          run("save", async () => {
            const body: Record<string, unknown> = { provider: form.provider, base_url: form.base_url || undefined, model: form.model };
            if (form.api_key) body.api_key = form.api_key;
            apply(await api<AiConfig>("/ai/config", { method: "PUT", body }));
            onToast(tr("已保存视觉 AI 服务商", "Saved vision AI provider"));
          });
        }}
        className="mora-mutate mt-3 grid gap-2.5 sm:grid-cols-2"
      >
        <Field label={tr("服务商", "Provider")}>
          <select value={form.provider} onChange={(e) => setForm((f) => ({ ...f, provider: e.target.value, base_url: "" }))} className={INPUT}>
            {PROVIDERS.map((p) => (
              <option key={p.id} value={p.id}>
                {tr(p.label[0], p.label[1])}
              </option>
            ))}
            {cfg?.provider && !PROVIDERS.some((p) => p.id === cfg.provider) && <option value={cfg.provider}>{cfg.provider}</option>}
          </select>
        </Field>
        <Field label={tr("模型", "Model")}>
          <input value={form.model} onChange={(e) => setForm((f) => ({ ...f, model: e.target.value }))} placeholder="gpt-4.1-mini · gemini-2.5-flash · qwen2.5vl" className={INPUT} />
        </Field>
        <Field label={tr("接口地址", "Base URL")}>
          <input value={form.base_url} onChange={(e) => setForm((f) => ({ ...f, base_url: e.target.value }))} placeholder={provider.base} className={`${INPUT} font-mono`} />
        </Field>
        <Field label={tr("API 密钥", "API Key")}>
          <input
            type="password"
            autoComplete="off"
            value={form.api_key}
            onChange={(e) => setForm((f) => ({ ...f, api_key: e.target.value }))}
            placeholder={
              cfg?.has_key
                ? `•••• ${cfg.key_hint ?? ""}  ${tr("（留空则保持不变）", "(leave empty to keep)")}`
                : form.provider === "ollama"
                  ? tr("Ollama 不需要密钥", "not needed for Ollama")
                  : "sk-…"
            }
            className={`${INPUT} font-mono`}
          />
        </Field>
        <div className="sm:col-span-2">
          <button disabled={busy === "save" || !form.model.trim()} className={BTN_DARK}>
            {tr("保存", "Save")}
          </button>
        </div>
      </form>
    </section>
  );
}

/* ------------------------------------------------------------------ Mora Vault: zero-knowledge E2EE backup */

interface BackupConfig {
  configured: boolean;
  endpoint_url?: string | null;
  region?: string | null;
  bucket?: string | null;
  access_key_id?: string | null;
  storage_class?: string | null;
  prefix?: string | null;
  secret_hint?: string | null;
  has_key: boolean;
  key_id?: string | null;
}

interface BackupStatus {
  human: string;
  progress: { running: boolean; phase: string; last_error: string | null };
  last_sync_at: string | null;
  remote_visibility: { blobs: number; encrypted_bytes: number; filenames_visible: number; thumbnails_visible: number };
}

interface Drill {
  ok: boolean;
  rel_path: string;
  size: number;
  sha256: string;
  matches_manifest: boolean;
  matches_local: boolean | null;
  elapsed_ms: number;
}

const DESTINATIONS: { id: string; label: [string, string]; endpoint: string; region: string; storage_class: string }[] = [
  { id: "aws", label: ["AWS S3", "AWS S3"], endpoint: "https://s3.us-east-1.amazonaws.com", region: "us-east-1", storage_class: "STANDARD_IA" },
  {
    id: "aws-cn",
    label: ["AWS 中国 · Glacier 深度归档", "AWS China · Glacier Deep Archive"],
    endpoint: "https://s3.cn-north-1.amazonaws.com.cn",
    region: "cn-north-1",
    storage_class: "DEEP_ARCHIVE",
  },
  { id: "r2", label: ["Cloudflare R2", "Cloudflare R2"], endpoint: "https://<account-id>.r2.cloudflarestorage.com", region: "auto", storage_class: "" },
  { id: "custom", label: ["自定义 S3 / Garage", "Custom S3 / Garage"], endpoint: "http://garage.local:3900", region: "garage", storage_class: "" },
];

function destinationOf(endpoint: string): string {
  if (endpoint.includes(".amazonaws.com.cn")) return "aws-cn";
  if (endpoint.includes("amazonaws.com")) return "aws";
  if (endpoint.includes("r2.cloudflarestorage.com")) return "r2";
  return "custom";
}

export function VaultBackupCard({ onToast }: { onToast: Toast }) {
  const { tr, locale } = useI18n();
  const [cfg, setCfg] = useState<BackupConfig | null>(null);
  const [status, setStatus] = useState<BackupStatus | null>(null);
  const [dest, setDest] = useState("aws");
  const [form, setForm] = useState({ endpoint_url: "", region: "", bucket: "", storage_class: "", access_key_id: "", secret_access_key: "" });
  const [kit, setKit] = useState<{ recovery_key: string; key_id: string } | null>(null);
  const [copied, setCopied] = useState(false);
  const [drill, setDrill] = useState<Drill | null>(null);
  const { busy, run } = useBusy(onToast);

  const loadStatus = useCallback(() => api<BackupStatus>("/vault-backup/status").then(setStatus).catch(() => {}), []);

  useEffect(() => {
    api<BackupConfig>("/vault-backup/config")
      .then((c) => {
        setCfg(c);
        if (c.configured) {
          setDest(destinationOf(c.endpoint_url ?? ""));
          setForm({
            endpoint_url: c.endpoint_url ?? "",
            region: c.region ?? "",
            bucket: c.bucket ?? "",
            storage_class: c.storage_class ?? "",
            access_key_id: c.access_key_id ?? "",
            secret_access_key: "",
          });
        }
      })
      .catch(() => {});
    loadStatus();
  }, [loadStatus]);

  const running = !!status?.progress.running;
  useEffect(() => {
    if (!running) return;
    const t = setInterval(loadStatus, 2000);
    return () => clearInterval(t);
  }, [running, loadStatus]);

  const preset = DESTINATIONS.find((d) => d.id === dest)!;
  // AWS endpoints follow the region; R2 / custom need the real endpoint typed in.
  const endpoint =
    form.endpoint_url ||
    (dest === "aws" ? `https://s3.${form.region || "us-east-1"}.amazonaws.com` : dest === "aws-cn" ? `https://s3.${form.region || "cn-north-1"}.amazonaws.com.cn` : "");
  const set = (k: keyof typeof form) => (e: React.ChangeEvent<HTMLInputElement>) => setForm((f) => ({ ...f, [k]: e.target.value }));
  const pickDest = (id: string) => {
    const d = DESTINATIONS.find((x) => x.id === id)!;
    setDest(id);
    setForm((f) => ({ ...f, endpoint_url: "", region: d.region, storage_class: d.storage_class }));
  };

  function printKit() {
    if (!kit) return;
    const w = window.open("", "_blank", "width=640,height=480");
    if (!w) return;
    const title = tr("Mora Vault 恢复套件", "Mora Vault Recovery Kit");
    w.document.title = title;
    w.document.body.innerHTML = `<div style="font:14px -apple-system,system-ui,sans-serif;padding:40px;max-width:560px">
      <h2 style="margin:0 0 4px">${title}</h2>
      <p style="color:#666;margin:0 0 24px">${tr("密钥 ID", "Key ID")} ${kit.key_id} · ${new Date().toLocaleDateString(locale)}</p>
      <p style="font:16px ui-monospace,Menlo,monospace;word-break:break-all;border:1px solid #000;padding:16px">${kit.recovery_key}</p>
      <p>${tr(
        "Mora 无法找回这把密钥，请离线保存。有了这把密钥和存储桶凭据，<code>mora vault-restore</code> 可以在任何机器上重建图库。",
        "Mora cannot recover this key — store it offline. With this key and your bucket credentials, <code>mora vault-restore</code> rebuilds the library on any machine.",
      )}</p></div>`;
    w.print();
  }

  const vis = status?.remote_visibility;
  const configured = !!cfg?.configured;

  return (
    <section className={CARD}>
      <div className="flex items-center gap-2 text-sm font-semibold">
        <Dot on={configured && !!cfg?.has_key} /> {tr("加密备份", "Encrypted backup")}
      </div>
      <p className="mt-1 text-[11px] text-ink-3">
        {tr(
          "原片先在这台机器上打包并加密（AES-256-GCM），再上传到你自己的任意 S3 兼容存储桶。",
          "Originals are packed and encrypted on this machine (AES-256-GCM) before upload, to any S3-compatible bucket you own.",
        )}
      </p>

      <div className="mora-mutate mt-3 flex flex-wrap gap-1">
        {DESTINATIONS.map((d) => (
          <button
            key={d.id}
            onClick={() => pickDest(d.id)}
            className={`rounded-lg px-2.5 py-1 text-xs font-medium transition ${
              dest === d.id ? "border border-transparent bg-ink text-canvas" : "border border-hairline bg-surface text-ink-2 hover:bg-hover hover:text-ink"
            }`}
          >
            {tr(...d.label)}
          </button>
        ))}
      </div>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          run("save", async () => {
            const c = await api<BackupConfig>("/vault-backup/config", {
              method: "PUT",
              body: { ...form, endpoint_url: endpoint, secret_access_key: form.secret_access_key || undefined },
            });
            setCfg(c);
            setForm((f) => ({ ...f, secret_access_key: "" }));
            onToast(tr("已保存备份目标", "Saved backup destination"));
          });
        }}
        className="mora-mutate mt-2.5 grid gap-2.5 sm:grid-cols-2"
      >
        <Field label={tr("服务端点", "Endpoint")} className="sm:col-span-2">
          <input value={form.endpoint_url} onChange={set("endpoint_url")} placeholder={preset.endpoint} className={`${INPUT} font-mono`} />
        </Field>
        <Field label={tr("区域", "Region")}>
          <input value={form.region} onChange={set("region")} placeholder={preset.region} className={INPUT} />
        </Field>
        <Field label={tr("存储桶", "Bucket")}>
          <input value={form.bucket} onChange={set("bucket")} placeholder="family-photos-backup" className={INPUT} />
        </Field>
        <Field label={tr("存储类型", "Storage class")}>
          <input value={form.storage_class} onChange={set("storage_class")} placeholder={preset.storage_class || tr("默认", "default")} className={`${INPUT} font-mono`} />
        </Field>
        <Field label={tr("访问密钥 ID", "Access key")}>
          <input value={form.access_key_id} onChange={set("access_key_id")} autoComplete="off" className={`${INPUT} font-mono`} />
        </Field>
        <Field label={tr("私有访问密钥", "Secret key")} className="sm:col-span-2">
          <input
            type="password"
            autoComplete="off"
            value={form.secret_access_key}
            onChange={set("secret_access_key")}
            placeholder={configured ? `•••• ${cfg?.secret_hint ?? ""}  ${tr("（留空则保持不变）", "(leave empty to keep)")}` : ""}
            className={`${INPUT} font-mono`}
          />
        </Field>
        <div className="sm:col-span-2">
          <button disabled={busy === "save" || !endpoint || !form.bucket || !form.access_key_id} className={BTN_DARK}>
            {tr("保存备份目标", "Save destination")}
          </button>
        </div>
      </form>

      {/* Recovery Kit */}
      <div className="mt-4 rounded-xl border border-hairline bg-surface-2 p-3 text-xs">
        <div className="flex items-center justify-between gap-2">
          <span className="flex items-center gap-1.5 font-medium">
            <KeyRound className="h-3.5 w-3.5" /> {tr("恢复套件", "Recovery Kit")}
          </span>
          {cfg?.has_key ? (
            <span className="font-mono text-[11px] text-ink-3">
              {tr("密钥", "key")} {cfg.key_id}
            </span>
          ) : (
            <button
              disabled={busy === "key"}
              onClick={() =>
                run("key", async () => {
                  const r = await api<{ recovery_key: string; key_id: string }>("/vault-backup/init-key", { body: {} });
                  setKit(r);
                  setCfg((c) => (c ? { ...c, has_key: true, key_id: r.key_id } : c));
                })
              }
              className={`mora-mutate ${BTN_DARK}`}
            >
              {tr("生成恢复套件", "Create Recovery Kit")}
            </button>
          )}
        </div>
        {kit && (
          <div className="mt-3 space-y-2 rounded-lg border border-hairline-strong bg-surface p-3">
            <div className="break-all font-mono text-[12.5px] leading-relaxed">{kit.recovery_key}</div>
            <div className="text-[11px] font-medium text-danger">
              {tr("Mora 无法找回这把密钥，请离线保存。它只显示这一次。", "Mora cannot recover this key — store it offline. It is shown only once.")}
            </div>
            <div className="flex gap-1.5">
              <button onClick={() => navigator.clipboard?.writeText(kit.recovery_key).then(() => setCopied(true))} className={`inline-flex items-center gap-1 ${BTN_LIGHT}`}>
                {copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />} {copied ? tr("已复制", "Copied") : tr("复制", "Copy")}
              </button>
              <button onClick={printKit} className={`inline-flex items-center gap-1 ${BTN_LIGHT}`}>
                <Printer className="h-3 w-3" /> {tr("打印", "Print")}
              </button>
              <button onClick={() => setKit(null)} className={`ml-auto ${BTN_DARK}`}>
                {tr("我已保存好", "I've stored it")}
              </button>
            </div>
          </div>
        )}
      </div>

      {/* Transparency box */}
      <div className="mt-3 rounded-xl border border-hairline p-3 text-xs">
        <div className="flex items-center gap-1.5 font-medium">
          <Eye className="h-3.5 w-3.5" /> {tr("远端存储能看到什么", "What remote storage sees")}
        </div>
        <p className="mt-1.5 text-ink-2">
          {tr(
            `远端只存了 ${(vis?.blobs ?? 0).toLocaleString(locale)} 个加密数据块（${formatBytes(vis?.encrypted_bytes ?? 0)}），看不到文件名和缩略图。`,
            `Remote storage holds ${(vis?.blobs ?? 0).toLocaleString(locale)} encrypted blobs (${formatBytes(vis?.encrypted_bytes ?? 0)}) — no filenames, no thumbnails.`,
          )}
        </p>
        <div className="mt-2 text-ink-2">
          {status?.human ?? "—"}
          {status?.progress.last_error && <span className="ml-1 text-danger">· {status.progress.last_error}</span>}
        </div>
        {status?.last_sync_at && (
          <div className="text-[11px] text-ink-3">
            {tr("上次同步", "Last sync")} {new Date(status.last_sync_at).toLocaleString(locale)}
          </div>
        )}
        <div className="mora-mutate mt-2.5 flex gap-1.5">
          <button
            disabled={running || !configured || !cfg?.has_key || busy === "sync"}
            onClick={() =>
              run("sync", async () => {
                await api("/vault-backup/sync", { body: {} });
                await loadStatus();
              })
            }
            className={BTN_DARK}
          >
            {running ? tr("同步中…", "Syncing…") : tr("立即同步", "Sync now")}
          </button>
          <button
            disabled={running || !configured || !cfg?.has_key || busy === "drill"}
            onClick={() =>
              run("drill", async () => {
                setDrill(null);
                setDrill(await api<Drill>("/vault-backup/drill", { body: {} }));
              })
            }
            className={BTN_LIGHT}
          >
            {busy === "drill" ? tr("正在恢复一个文件…", "Restoring one file…") : tr("恢复演练", "Recovery drill")}
          </button>
        </div>
        {drill && (
          <div className={`mt-2 rounded-lg px-2.5 py-2 text-[11px] ${drill.ok ? SUCCESS : FAILURE}`}>
            <div className="flex items-center gap-1.5 font-medium">
              <ShieldCheck className="h-3.5 w-3.5" /> {drill.ok ? tr("已恢复并校验通过", "Restored & verified") : tr("校验失败", "Verification failed")} ·{" "}
              {drill.rel_path}
            </div>
            <div className="mt-0.5 break-all font-mono text-[11px] opacity-80">SHA-256 {drill.sha256}</div>
            <div className="mt-0.5 opacity-80">
              {formatBytes(drill.size)} · {tr("清单", "manifest")} {drill.matches_manifest ? "✓" : "✗"}
              {drill.matches_local !== null && ` · ${tr("本地原片", "local original")} ${drill.matches_local ? "✓" : "✗"}`} · {(drill.elapsed_ms / 1000).toFixed(1)} s
            </div>
          </div>
        )}
      </div>
    </section>
  );
}

/* ------------------------------------------------------------------ Mora Link: self-hosted outbound tunnel */

interface LinkStatus {
  enabled: boolean;
  running: boolean;
  relay_url: string | null;
  slug: string | null;
  public_url: string | null;
  connected_channels: number;
  pool_size: number;
  last_error: string | null;
}

function QrSvg({ text }: { text: string }) {
  const qr = qrPath(text);
  if (!qr) return null;
  return (
    <svg viewBox={`0 0 ${qr.size} ${qr.size}`} className="h-28 w-28 shrink-0 rounded-lg bg-white p-1 ring-1 ring-hairline" shapeRendering="crispEdges">
      <path d={qr.d} fill="#171826" />
    </svg>
  );
}

export function MoraLinkCard({ onToast }: { onToast: Toast }) {
  const { tr } = useI18n();
  const [st, setSt] = useState<LinkStatus | null>(null);
  const [form, setForm] = useState({ relay_url: "", slug: "", api_key: "" });
  const [copied, setCopied] = useState(false);
  const { busy, run } = useBusy(onToast);

  const load = useCallback(
    () =>
      api<LinkStatus>("/cloud/link/status")
        .then((s) => {
          setSt(s);
          setForm((f) => ({ ...f, relay_url: f.relay_url || s.relay_url || "", slug: f.slug || s.slug || "" }));
        })
        .catch(() => {}),
    []
  );

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    if (!st?.enabled) return;
    const t = setInterval(load, 3000);
    return () => clearInterval(t);
  }, [st?.enabled, load]);

  const online = !!st?.enabled && st.connected_channels > 0;

  return (
    <section className={CARD}>
      <div className="flex items-center gap-2 text-sm font-semibold">
        <Dot on={online} /> {tr("远程访问", "Remote access")}
        {st?.enabled && (
          <span className="ml-auto text-[11px] font-normal tabular-nums text-ink-3">
            {tr(`已连接 ${st.connected_channels}/${st.pool_size} 条通道`, `${st.connected_channels}/${st.pool_size} channels connected`)}
          </span>
        )}
      </div>
      <p className="mt-1 text-[11px] text-ink-3">
        {tr(
          "不用开放端口，在任何地方都能访问这个图库：服务器主动连到中继。可以自己部署中继，也可以用任何兼容的中继。",
          "Reach this library from anywhere without opening ports: the server dials out to a relay. Run your own relay, or use any compatible one.",
        )}
      </p>

      {st?.enabled && st.public_url && (
        <div className="mt-3 flex items-center gap-3">
          <QrSvg text={st.public_url} />
          <div className="min-w-0 space-y-1.5 text-xs">
            <a href={st.public_url} target="_blank" rel="noreferrer" className="block truncate font-mono text-accent hover:underline">
              {st.public_url}
            </a>
            <button
              onClick={() => navigator.clipboard?.writeText(st.public_url!).then(() => setCopied(true))}
              className={`inline-flex items-center gap-1 ${BTN_LIGHT}`}
            >
              {copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />} {copied ? tr("已复制", "Copied") : tr("复制链接", "Copy link")}
            </button>
            {st.last_error && <div className="text-[11px] text-danger">{st.last_error}</div>}
          </div>
        </div>
      )}

      <form
        onSubmit={(e) => {
          e.preventDefault();
          run("connect", async () => {
            setSt(
              await api<LinkStatus>("/cloud/link/connect", {
                body: { relay_url: form.relay_url || undefined, slug: form.slug, api_key: form.api_key || undefined },
              })
            );
            setForm((f) => ({ ...f, api_key: "" }));
          });
        }}
        className="mora-mutate mt-3 grid gap-2.5 sm:grid-cols-2"
      >
        <Field label={tr("中继地址", "Relay URL")} className="sm:col-span-2">
          <input value={form.relay_url} onChange={(e) => setForm((f) => ({ ...f, relay_url: e.target.value }))} placeholder={tr("wss://relay.moraphotos.com，或你自己的中继", "wss://relay.moraphotos.com — or your own relay")} className={`${INPUT} font-mono`} />
        </Field>
        <Field label={tr("子域名", "Subdomain slug")}>
          <input value={form.slug} onChange={(e) => setForm((f) => ({ ...f, slug: e.target.value.toLowerCase() }))} placeholder="our-family" className={`${INPUT} font-mono`} />
        </Field>
        <Field label={tr("令牌", "Token")}>
          <input
            type="password"
            autoComplete="off"
            value={form.api_key}
            onChange={(e) => setForm((f) => ({ ...f, api_key: e.target.value }))}
            className={`${INPUT} font-mono`}
          />
        </Field>
        <div className="flex gap-1.5 sm:col-span-2">
          <button disabled={busy === "connect" || form.slug.length < 3} className={BTN_DARK}>
            {st?.enabled ? tr("重新连接", "Reconnect") : tr("连接", "Connect")}
          </button>
          {st?.enabled && (
            <button
              type="button"
              disabled={busy === "disconnect"}
              onClick={() => run("disconnect", async () => setSt(await api<LinkStatus>("/cloud/link/disconnect", { body: {} })))}
              className={BTN_LIGHT}
            >
              {tr("断开", "Disconnect")}
            </button>
          )}
        </div>
      </form>
      <p className="mt-2.5 text-xs text-ink-3">
        {tr(
          "TLS 在中继服务器上终止，运营中继的人能看到传输中的流量；想完全掌控，就自己部署中继。",
          "TLS terminates at the relay server, so whoever runs the relay can see traffic in transit — self-host it for full control.",
        )}
      </p>
    </section>
  );
}

/* ------------------------------------------------------------------ API tokens & CLI */

const SCOPE_PRESETS = [
  { id: "admin", label: ["管理员（完整权限）", "Admin (Full)"], scopes: ["admin"] },
  { id: "read", label: ["只读", "Read-only"], scopes: ["read"] },
  { id: "darkroom_ai", label: ["暗房 + AI", "Darkroom + AI"], scopes: ["read", "darkroom", "ai"] },
] as const;

const EXPIRY = [
  { label: ["永不过期", "Never"], days: null },
  { label: ["30 天", "30d"], days: 30 },
  { label: ["90 天", "90d"], days: 90 },
  { label: ["365 天", "365d"], days: 365 },
] as const;

function CopyButton({ text, label }: { text: string; label?: string }) {
  const { tr } = useI18n();
  const [done, setDone] = useState(false);
  return (
    <button
      type="button"
      onClick={() => navigator.clipboard?.writeText(text).then(() => setDone(true))}
      className={`inline-flex shrink-0 items-center gap-1 ${BTN_LIGHT}`}
    >
      {done ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />} {done ? tr("已复制", "Copied") : (label ?? tr("复制", "Copy"))}
    </button>
  );
}

const when = (locale: string, iso?: string | null) => (iso ? new Date(iso).toLocaleString(locale) : "—");

export function ApiTokensCard({ onToast }: { onToast: Toast }) {
  const { tr, locale } = useI18n();
  const [tokens, setTokens] = useState<ApiTokenInfo[]>([]);
  const [form, setForm] = useState({ name: "", preset: SCOPE_PRESETS[0].id as string, expiry: 0 });
  const [created, setCreated] = useState<{ token: string; info: ApiTokenInfo } | null>(null);
  const { busy, run } = useBusy(onToast);

  const load = useCallback(
    () =>
      api<{ tokens: ApiTokenInfo[] }>("/auth/tokens")
        .then((r) => setTokens(r.tokens))
        .catch(() => {}),
    []
  );

  useEffect(() => {
    load();
  }, [load]);

  const snippet = created ? `export MORA_URL=${window.location.origin} MORA_TOKEN=${created.token} && mora stats` : "";
  const now = Date.now();

  return (
    <section className={`mora-mutate ${CARD}`}>
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="flex items-center gap-2 text-sm font-semibold">
          <Terminal className="h-4 w-4 text-accent" /> {tr("API 令牌与命令行", "API Tokens & CLI")}
        </h2>
        <div className="ml-auto flex gap-1.5">
          <a href="/api/v1/docs" target="_blank" rel="noreferrer" className={`inline-flex items-center gap-1 ${BTN_LIGHT}`}>
            <BookOpen className="h-3 w-3" /> {tr("交互式 API 文档", "Interactive API Docs")}
          </a>
          <a href="/api/v1/openapi.json" target="_blank" rel="noreferrer" className={`inline-flex items-center gap-1 ${BTN_LIGHT}`}>
            <FileJson className="h-3 w-3" /> openapi.json
          </a>
        </div>
      </div>
      <p className="mt-1 text-[11px] text-ink-3">
        {tr("给 ", "Personal access tokens for the ")}
        <span className="font-mono">mora</span>
        {tr(" 命令行、脚本和智能体用的个人访问令牌，以 Bearer 令牌发送。", " CLI, scripts and agents. Sent as a Bearer token.")}
      </p>

      <form
        onSubmit={(e) => {
          e.preventDefault();
          const preset = SCOPE_PRESETS.find((p) => p.id === form.preset) ?? SCOPE_PRESETS[0];
          run("create", async () => {
            const r = await api<{ token: string; info: ApiTokenInfo }>("/auth/tokens", {
              body: { name: form.name.trim(), scopes: [...preset.scopes], expires_days: EXPIRY[form.expiry].days },
            });
            setCreated(r);
            setForm((f) => ({ ...f, name: "" }));
            await load();
          });
        }}
        className="mt-3 grid gap-2.5 sm:grid-cols-[1fr_auto_auto_auto] sm:items-end"
      >
        <Field label={tr("名称", "Name")}>
          <input value={form.name} onChange={(e) => setForm((f) => ({ ...f, name: e.target.value }))} placeholder="laptop-cli" className={INPUT} />
        </Field>
        <Field label={tr("权限范围", "Scopes")}>
          <select value={form.preset} onChange={(e) => setForm((f) => ({ ...f, preset: e.target.value }))} className={INPUT}>
            {SCOPE_PRESETS.map((p) => (
              <option key={p.id} value={p.id}>
                {tr(p.label[0], p.label[1])}
              </option>
            ))}
          </select>
        </Field>
        <Field label={tr("有效期", "Expires")}>
          <select value={form.expiry} onChange={(e) => setForm((f) => ({ ...f, expiry: Number(e.target.value) }))} className={INPUT}>
            {EXPIRY.map((x, i) => (
              <option key={x.days ?? "never"} value={i}>
                {tr(x.label[0], x.label[1])}
              </option>
            ))}
          </select>
        </Field>
        <button disabled={busy === "create" || !form.name.trim()} className={`inline-flex items-center justify-center gap-1 ${BTN_DARK}`}>
          <KeyRound className="h-3 w-3" /> {tr("创建令牌", "Create token")}
        </button>
      </form>

      {created && (
        <div className={`mt-3 space-y-2 rounded-xl p-3 text-[11px] ${SUCCESS}`}>
          <div className="flex items-center justify-between gap-2">
            <span className="font-medium">
              {tr(
                `已创建“${created.info.name}”，请现在复制，之后不会再显示。`,
                `“${created.info.name}” created — copy it now, it won’t be shown again.`,
              )}
            </span>
            <button type="button" onClick={() => setCreated(null)} className="font-medium hover:underline">
              {tr("完成", "Done")}
            </button>
          </div>
          <div className="flex items-center gap-2">
            <code className="min-w-0 flex-1 break-all rounded-lg bg-surface px-2.5 py-1.5 font-mono text-[11px] text-ink ring-1 ring-hairline">{created.token}</code>
            <CopyButton text={created.token} />
          </div>
          <div className="flex items-center gap-2">
            <code className="min-w-0 flex-1 break-all rounded-lg bg-ink px-2.5 py-1.5 font-mono text-[11px] text-canvas ring-1 ring-hairline">{snippet}</code>
            <CopyButton text={snippet} label={tr("复制命令", "Copy CLI")} />
          </div>
        </div>
      )}

      <div className="mt-3 overflow-x-auto">
        {tokens.length === 0 ? (
          <div className="text-xs text-ink-3">{tr("还没有令牌。", "No tokens yet.")}</div>
        ) : (
          <table className="w-full text-left text-[11px]">
            <thead className="text-ink-3">
              <tr>
                <th className="py-1 pr-3 font-normal">{tr("名称", "Name")}</th>
                <th className="py-1 pr-3 font-normal">{tr("令牌", "Token")}</th>
                <th className="py-1 pr-3 font-normal">{tr("权限", "Scopes")}</th>
                <th className="py-1 pr-3 font-normal">{tr("上次使用", "Last used")}</th>
                <th className="py-1 pr-3 font-normal">{tr("过期时间", "Expires")}</th>
                <th />
              </tr>
            </thead>
            <tbody className="divide-y divide-hairline">
              {tokens.map((t) => {
                const expired = !!t.expires_at && new Date(t.expires_at).getTime() < now;
                const dead = !!t.revoked_at || expired;
                return (
                  <tr key={t.id} className={dead ? "text-ink-3" : ""}>
                    <td className="py-1.5 pr-3 font-medium">{t.name}</td>
                    <td className="py-1.5 pr-3 font-mono">{t.prefix}…</td>
                    <td className="py-1.5 pr-3">
                      <div className="flex flex-wrap gap-1">
                        {t.scopes.map((sc) => (
                          <span key={sc} className="rounded-full bg-accent-soft px-1.5 py-0.5 font-mono text-[11px] text-accent">
                            {sc}
                          </span>
                        ))}
                      </div>
                    </td>
                    <td className="py-1.5 pr-3 tabular-nums">{when(locale, t.last_used_at)}</td>
                    <td className="py-1.5 pr-3 tabular-nums">{t.expires_at ? when(locale, t.expires_at) : tr("永不过期", "Never")}</td>
                    <td className="py-1.5 text-right">
                      {t.revoked_at ? (
                        tr("已吊销", "revoked")
                      ) : expired ? (
                        tr("已过期", "expired")
                      ) : (
                        <button
                          disabled={busy === `revoke-${t.id}`}
                          onClick={() =>
                            run(`revoke-${t.id}`, async () => {
                              await api(`/auth/tokens/${t.id}`, { method: "DELETE" });
                              onToast(tr(`已吊销“${t.name}”`, `Revoked “${t.name}”`));
                              await load();
                            })
                          }
                          className="rounded-lg px-2 py-1 font-medium text-danger transition hover:bg-danger/10 disabled:opacity-50"
                        >
                          {tr("吊销", "Revoke")}
                        </button>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>
    </section>
  );
}

/* ------------------------------------------------------------------ official plugin index (read-only) */

interface IndexPlugin {
  id: string;
  name: string;
  license: string;
  status: string;
  version?: string;
  summary?: { en?: string; zh?: string };
  source?: string | null;
}

export function OfficialPlugins() {
  const { tr, lang } = useI18n();
  const [plugins, setPlugins] = useState<IndexPlugin[]>([]);

  useEffect(() => {
    const ctrl = new AbortController();
    fetch("https://plugins.moraphotos.com/index.json", { signal: ctrl.signal })
      .then((r) => (r.ok ? r.json() : null))
      .then((j) => Array.isArray(j?.plugins) && setPlugins(j.plugins))
      .catch(() => {});
    return () => ctrl.abort();
  }, []);

  if (!plugins.length) return null;
  const zh = lang === "zh";
  return (
    <section className={CARD}>
      <h2 className="flex items-center gap-2 text-sm font-semibold">
        <Globe className="h-4 w-4 text-ink-3" /> {tr("官方开源插件", "Official Open-Source Plugins")}
      </h2>
      <div className="mt-3 divide-y divide-hairline">
        {plugins.map((p) => (
          <div key={p.id} className="flex items-baseline gap-3 py-2 text-xs">
            <span className="w-32 shrink-0 truncate font-medium">
              {p.source ? (
                <a href={p.source} target="_blank" rel="noreferrer" className="hover:underline">
                  {p.name}
                </a>
              ) : (
                p.name
              )}
            </span>
            <span className="min-w-0 flex-1 truncate text-ink-2">{(zh ? p.summary?.zh : p.summary?.en) ?? p.summary?.en ?? ""}</span>
            <span className="shrink-0 text-[11px] text-ink-3">
              {p.license} · {p.status}
              {p.version ? ` · v${p.version}` : ""}
            </span>
          </div>
        ))}
      </div>
    </section>
  );
}

/* ------------------------------------------------------------------ household members */

function formatRoleLabel(role: string, tr: (zh: string, en: string) => string): string {
  switch (role.trim().toLowerCase()) {
    case "owner":
    case "admin":
      return tr("管理员", "Admin");
    case "co_admin":
    case "co-admin":
      return tr("共同管理员", "Co-admin");
    case "editor":
      return tr("编辑者", "Editor");
    case "viewer":
      return tr("仅查看", "Viewer");
    case "member":
      return tr("成员", "Member");
    default:
      return role || tr("成员", "Member");
  }
}

function roleBadgeStyle(role: string): string {
  switch (role.trim().toLowerCase()) {
    case "owner":
    case "admin":
      return "bg-accent-soft text-accent";
    case "co_admin":
    case "co-admin":
      return "bg-warm/15 text-warm";
    default:
      return "bg-hover text-ink-2";
  }
}

export function FamilyMembersCard({ users: usersProp }: { users?: User[] }) {
  const { tr, locale } = useI18n();
  const [fetchedUsers, setFetchedUsers] = useState<User[]>([]);
  const [loading, setLoading] = useState(!usersProp);

  useEffect(() => {
    if (usersProp) {
      setLoading(false);
      return;
    }
    let alive = true;
    api<User[]>("/users")
      .then((list) => {
        if (alive) setFetchedUsers(list);
      })
      .catch(() => {})
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [usersProp]);

  const members = usersProp ?? fetchedUsers;

  return (
    <section className={CARD}>
      <div className="flex items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 text-sm font-semibold">
          <Users className="h-4 w-4 text-accent" />
          {tr("家庭成员", "Household Members")}
        </h2>
        {members.length > 0 && (
          <span className="text-xs tabular-nums text-ink-3">
            {tr(`${members.length.toLocaleString(locale)} 位成员`, `${members.length.toLocaleString(locale)} ${members.length === 1 ? "member" : "members"}`)}
          </span>
        )}
      </div>
      <p className="mt-1 text-[11px] text-ink-3">
        {tr("已加入当前图库的成员与访问权限。", "People who have access to this library and their roles.")}
      </p>

      {loading ? (
        <div className="mt-3 space-y-2" aria-hidden>
          {Array.from({ length: 2 }).map((_, i) => (
            <div key={i} className="flex items-center gap-3 rounded-xl border border-hairline bg-surface-2 px-3.5 py-2.5">
              <div className="h-8 w-8 animate-pulse rounded-full bg-hover" />
              <div className="flex-1 space-y-1.5">
                <div className="h-3 w-28 animate-pulse rounded-full bg-hover" />
                <div className="h-2.5 w-40 animate-pulse rounded-full bg-hover" />
              </div>
            </div>
          ))}
        </div>
      ) : members.length === 0 ? (
        <p className="mt-3 text-xs text-ink-3">{tr("暂无已登记的家庭成员。", "No household members listed yet.")}</p>
      ) : (
        <div className="mt-3 divide-y divide-hairline rounded-xl border border-hairline bg-surface-2">
          {members.map((m) => {
            const name = m.display_name?.trim() || m.email;
            const initial = (name[0] ?? "?").toUpperCase();
            return (
              <div key={m.id} className="flex items-center justify-between gap-3 px-3.5 py-2.5 text-xs">
                <div className="flex min-w-0 items-center gap-3">
                  <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-accent-soft text-xs font-semibold text-accent">
                    {initial}
                  </span>
                  <div className="min-w-0">
                    <div className="truncate font-medium text-ink">{name}</div>
                    {m.email && m.email !== name && (
                      <div className="truncate text-[11px] text-ink-3">{m.email}</div>
                    )}
                  </div>
                </div>
                <span className={`shrink-0 rounded-full px-2.5 py-0.5 text-xs font-medium ${roleBadgeStyle(m.role_label)}`}>
                  {formatRoleLabel(m.role_label, tr)}
                </span>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
