import { useCallback, useEffect, useState } from "react";
import { BookOpen, Check, Copy, Eye, FileJson, Globe, KeyRound, Printer, ShieldCheck, Terminal } from "lucide-react";
import { api, formatBytes } from "../api";
import { qrPath } from "../qr";
import { ApiTokenInfo } from "../types";

const CARD = "rounded-2xl border border-black/8 bg-white p-5";
const INPUT = "w-full rounded-lg border border-black/10 bg-white px-2.5 py-1.5 text-xs outline-none focus:border-[#4E60EC]";
const LABEL = "block text-[11px] text-neutral-500";
const BTN_DARK = "rounded-lg bg-[#171826] px-3 py-1.5 text-[11px] font-medium text-white hover:bg-neutral-800 disabled:opacity-50";
const BTN_LIGHT = "rounded-lg border border-black/10 bg-white px-3 py-1.5 text-[11px] font-medium hover:bg-neutral-50 disabled:opacity-50";

type Toast = (msg: string) => void;

function Dot({ on }: { on: boolean }) {
  return <span className={`h-2 w-2 shrink-0 rounded-full ${on ? "bg-emerald-500" : "bg-red-400"}`} />;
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

const PROVIDERS = [
  { id: "openai", label: "OpenAI-Compatible", base: "https://api.openai.com/v1" },
  { id: "gemini", label: "Gemini", base: "https://generativelanguage.googleapis.com/v1beta/openai" },
  { id: "ollama", label: "Ollama", base: "http://127.0.0.1:11434/v1" },
  { id: "anthropic", label: "Anthropic", base: "https://api.anthropic.com" },
];

export function AiConfigCard({ onToast }: { onToast: Toast }) {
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
        <Dot on={!!cfg?.configured} /> Vision AI · Bring Your Own Key
      </div>
      <p className="mt-1 text-[11px] text-neutral-500">Powers ⌘K and “交给 Mora 选片”. Calls go straight from this server to your provider; the key is sealed at rest.</p>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          run("save", async () => {
            const body: Record<string, unknown> = { provider: form.provider, base_url: form.base_url || undefined, model: form.model };
            if (form.api_key) body.api_key = form.api_key;
            apply(await api<AiConfig>("/ai/config", { method: "PUT", body }));
            onToast("Saved vision AI provider");
          });
        }}
        className="mora-mutate mt-3 grid gap-2.5 sm:grid-cols-2"
      >
        <Field label="Provider">
          <select value={form.provider} onChange={(e) => setForm((f) => ({ ...f, provider: e.target.value, base_url: "" }))} className={INPUT}>
            {PROVIDERS.map((p) => (
              <option key={p.id} value={p.id}>
                {p.label}
              </option>
            ))}
            {cfg?.provider && !PROVIDERS.some((p) => p.id === cfg.provider) && <option value={cfg.provider}>{cfg.provider}</option>}
          </select>
        </Field>
        <Field label="Model">
          <input value={form.model} onChange={(e) => setForm((f) => ({ ...f, model: e.target.value }))} placeholder="gpt-4.1-mini · gemini-2.5-flash · qwen2.5vl" className={INPUT} />
        </Field>
        <Field label="Base URL">
          <input value={form.base_url} onChange={(e) => setForm((f) => ({ ...f, base_url: e.target.value }))} placeholder={provider.base} className={`${INPUT} font-mono`} />
        </Field>
        <Field label="API Key">
          <input
            type="password"
            autoComplete="off"
            value={form.api_key}
            onChange={(e) => setForm((f) => ({ ...f, api_key: e.target.value }))}
            placeholder={cfg?.has_key ? `•••• ${cfg.key_hint ?? ""}  (leave empty to keep)` : form.provider === "ollama" ? "not needed for Ollama" : "sk-…"}
            className={`${INPUT} font-mono`}
          />
        </Field>
        <div className="sm:col-span-2">
          <button disabled={busy === "save" || !form.model.trim()} className={BTN_DARK}>
            Save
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

const DESTINATIONS = [
  { id: "aws", label: "AWS S3", endpoint: "https://s3.us-east-1.amazonaws.com", region: "us-east-1", storage_class: "STANDARD_IA" },
  { id: "aws-cn", label: "AWS China · Glacier Deep Archive", endpoint: "https://s3.cn-north-1.amazonaws.com.cn", region: "cn-north-1", storage_class: "DEEP_ARCHIVE" },
  { id: "r2", label: "Cloudflare R2", endpoint: "https://<account-id>.r2.cloudflarestorage.com", region: "auto", storage_class: "" },
  { id: "custom", label: "Custom S3 / Garage", endpoint: "http://garage.local:3900", region: "garage", storage_class: "" },
];

function destinationOf(endpoint: string): string {
  if (endpoint.includes(".amazonaws.com.cn")) return "aws-cn";
  if (endpoint.includes("amazonaws.com")) return "aws";
  if (endpoint.includes("r2.cloudflarestorage.com")) return "r2";
  return "custom";
}

export function VaultBackupCard({ onToast }: { onToast: Toast }) {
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
    w.document.title = "Mora Vault Recovery Kit";
    w.document.body.innerHTML = `<div style="font:14px -apple-system,system-ui,sans-serif;padding:40px;max-width:560px">
      <h2 style="margin:0 0 4px">Mora Vault Recovery Kit</h2>
      <p style="color:#666;margin:0 0 24px">Key ID ${kit.key_id} · ${new Date().toLocaleDateString()}</p>
      <p style="font:16px ui-monospace,Menlo,monospace;word-break:break-all;border:1px solid #000;padding:16px">${kit.recovery_key}</p>
      <p>Mora cannot recover this key — store it offline. With this key and your bucket credentials,
      <code>mora vault-restore</code> rebuilds the library on any machine.</p></div>`;
    w.print();
  }

  const vis = status?.remote_visibility;
  const configured = !!cfg?.configured;

  return (
    <section className={CARD}>
      <div className="flex items-center gap-2 text-sm font-semibold">
        <Dot on={configured && !!cfg?.has_key} /> Mora Vault · Zero-Knowledge Backup
      </div>
      <p className="mt-1 text-[11px] text-neutral-500">
        Originals are packed and encrypted on this machine (AES-256-GCM) before upload, to any S3-compatible bucket you own.
      </p>

      <div className="mora-mutate mt-3 flex flex-wrap gap-1">
        {DESTINATIONS.map((d) => (
          <button
            key={d.id}
            onClick={() => pickDest(d.id)}
            className={`rounded-lg px-2.5 py-1 text-[11px] font-medium transition ${
              dest === d.id ? "bg-[#171826] text-white" : "border border-black/10 bg-white text-neutral-600 hover:bg-neutral-50"
            }`}
          >
            {d.label}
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
            onToast("Saved backup destination");
          });
        }}
        className="mora-mutate mt-2.5 grid gap-2.5 sm:grid-cols-2"
      >
        <Field label="Endpoint" className="sm:col-span-2">
          <input value={form.endpoint_url} onChange={set("endpoint_url")} placeholder={preset.endpoint} className={`${INPUT} font-mono`} />
        </Field>
        <Field label="Region">
          <input value={form.region} onChange={set("region")} placeholder={preset.region} className={INPUT} />
        </Field>
        <Field label="Bucket">
          <input value={form.bucket} onChange={set("bucket")} placeholder="family-photos-backup" className={INPUT} />
        </Field>
        <Field label="Storage class">
          <input value={form.storage_class} onChange={set("storage_class")} placeholder={preset.storage_class || "default"} className={`${INPUT} font-mono`} />
        </Field>
        <Field label="Access key">
          <input value={form.access_key_id} onChange={set("access_key_id")} autoComplete="off" className={`${INPUT} font-mono`} />
        </Field>
        <Field label="Secret key" className="sm:col-span-2">
          <input
            type="password"
            autoComplete="off"
            value={form.secret_access_key}
            onChange={set("secret_access_key")}
            placeholder={configured ? `•••• ${cfg?.secret_hint ?? ""}  (leave empty to keep)` : ""}
            className={`${INPUT} font-mono`}
          />
        </Field>
        <div className="sm:col-span-2">
          <button disabled={busy === "save" || !endpoint || !form.bucket || !form.access_key_id} className={BTN_DARK}>
            Save destination
          </button>
        </div>
      </form>

      {/* Recovery Kit */}
      <div className="mt-4 rounded-xl bg-[#FDFBF8] p-3 text-xs">
        <div className="flex items-center justify-between gap-2">
          <span className="flex items-center gap-1.5 font-medium">
            <KeyRound className="h-3.5 w-3.5" /> Recovery Kit
          </span>
          {cfg?.has_key ? (
            <span className="font-mono text-[11px] text-neutral-500">key {cfg.key_id}</span>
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
              Create Recovery Kit
            </button>
          )}
        </div>
        {kit && (
          <div className="mt-3 space-y-2 rounded-lg border border-[#171826] bg-white p-3">
            <div className="break-all font-mono text-[12.5px] leading-relaxed">{kit.recovery_key}</div>
            <div className="text-[11px] font-medium text-red-700">Mora cannot recover this key — store it offline. It is shown only once.</div>
            <div className="flex gap-1.5">
              <button onClick={() => navigator.clipboard?.writeText(kit.recovery_key).then(() => setCopied(true))} className={`inline-flex items-center gap-1 ${BTN_LIGHT}`}>
                {copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />} {copied ? "Copied" : "Copy"}
              </button>
              <button onClick={printKit} className={`inline-flex items-center gap-1 ${BTN_LIGHT}`}>
                <Printer className="h-3 w-3" /> Print
              </button>
              <button onClick={() => setKit(null)} className={`ml-auto ${BTN_DARK}`}>
                I've stored it
              </button>
            </div>
          </div>
        )}
      </div>

      {/* Transparency box */}
      <div className="mt-3 rounded-xl border border-black/8 p-3 text-xs">
        <div className="flex items-center gap-1.5 font-medium">
          <Eye className="h-3.5 w-3.5" /> What remote storage sees
        </div>
        <div className="mt-2 grid grid-cols-4 gap-2 text-center">
          {(
            [
              ["Blobs", (vis?.blobs ?? 0).toLocaleString()],
              ["Encrypted", formatBytes(vis?.encrypted_bytes ?? 0)],
              ["Filenames", String(vis?.filenames_visible ?? 0)],
              ["Thumbnails", String(vis?.thumbnails_visible ?? 0)],
            ] as const
          ).map(([k, v]) => (
            <div key={k} className="rounded-lg bg-[#FDFBF8] py-1.5">
              <div className="text-sm font-semibold tabular-nums">{v}</div>
              <div className="text-[10px] text-neutral-400">{k} visible</div>
            </div>
          ))}
        </div>
        <div className="mt-2 text-neutral-600">
          {status?.human ?? "—"}
          {status?.progress.last_error && <span className="ml-1 text-red-600">· {status.progress.last_error}</span>}
        </div>
        {status?.last_sync_at && <div className="text-[10.5px] text-neutral-400">Last sync {new Date(status.last_sync_at).toLocaleString()}</div>}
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
            {running ? "Syncing…" : "Sync Now"}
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
            {busy === "drill" ? "Restoring one file…" : "Recovery Drill"}
          </button>
        </div>
        {drill && (
          <div className={`mt-2 rounded-lg px-2.5 py-2 text-[11px] ${drill.ok ? "bg-emerald-50 text-emerald-900" : "bg-red-50 text-red-800"}`}>
            <div className="flex items-center gap-1.5 font-medium">
              <ShieldCheck className="h-3.5 w-3.5" /> {drill.ok ? "Restored & verified" : "Verification failed"} · {drill.rel_path}
            </div>
            <div className="mt-0.5 break-all font-mono text-[10.5px] opacity-80">SHA-256 {drill.sha256}</div>
            <div className="mt-0.5 opacity-80">
              {formatBytes(drill.size)} · manifest {drill.matches_manifest ? "✓" : "✗"}
              {drill.matches_local !== null && ` · local original ${drill.matches_local ? "✓" : "✗"}`} · {(drill.elapsed_ms / 1000).toFixed(1)} s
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
    <svg viewBox={`0 0 ${qr.size} ${qr.size}`} className="h-28 w-28 shrink-0 rounded-lg bg-white ring-1 ring-black/8" shapeRendering="crispEdges">
      <path d={qr.d} fill="#171826" />
    </svg>
  );
}

export function MoraLinkCard({ onToast }: { onToast: Toast }) {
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
        <Dot on={online} /> Mora Link · Outbound Tunnel
        {st?.enabled && (
          <span className="ml-auto text-[11px] font-normal tabular-nums text-neutral-500">
            {st.connected_channels}/{st.pool_size} channels connected
          </span>
        )}
      </div>
      <p className="mt-1 text-[11px] text-neutral-500">
        Reach this library from anywhere without opening ports: the server dials out to a relay. Run your own relay, or use any compatible one.
      </p>

      {st?.enabled && st.public_url && (
        <div className="mt-3 flex items-center gap-3">
          <QrSvg text={st.public_url} />
          <div className="min-w-0 space-y-1.5 text-xs">
            <a href={st.public_url} target="_blank" rel="noreferrer" className="block truncate font-mono text-[#3B4AD4] hover:underline">
              {st.public_url}
            </a>
            <button
              onClick={() => navigator.clipboard?.writeText(st.public_url!).then(() => setCopied(true))}
              className={`inline-flex items-center gap-1 ${BTN_LIGHT}`}
            >
              {copied ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />} {copied ? "Copied" : "Copy link"}
            </button>
            {st.last_error && <div className="text-[11px] text-red-600">{st.last_error}</div>}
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
        <Field label="Relay URL" className="sm:col-span-2">
          <input value={form.relay_url} onChange={(e) => setForm((f) => ({ ...f, relay_url: e.target.value }))} placeholder="wss://relay.moraphotos.com — or your own relay" className={`${INPUT} font-mono`} />
        </Field>
        <Field label="Subdomain slug">
          <input value={form.slug} onChange={(e) => setForm((f) => ({ ...f, slug: e.target.value.toLowerCase() }))} placeholder="our-family" className={`${INPUT} font-mono`} />
        </Field>
        <Field label="Token">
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
            {st?.enabled ? "Reconnect" : "Connect"}
          </button>
          {st?.enabled && (
            <button
              type="button"
              disabled={busy === "disconnect"}
              onClick={() => run("disconnect", async () => setSt(await api<LinkStatus>("/cloud/link/disconnect", { body: {} })))}
              className={BTN_LIGHT}
            >
              Disconnect
            </button>
          )}
        </div>
      </form>
      <p className="mt-2.5 text-[10.5px] text-neutral-400">TLS terminates at the relay server, so whoever runs the relay can see traffic in transit — self-host it for full control.</p>
    </section>
  );
}

/* ------------------------------------------------------------------ API tokens & CLI */

const SCOPE_PRESETS = [
  { id: "admin", label: "Admin (Full)", scopes: ["admin"] },
  { id: "read", label: "Read-only", scopes: ["read"] },
  { id: "darkroom_ai", label: "Darkroom + AI", scopes: ["read", "darkroom", "ai"] },
] as const;

const EXPIRY = [
  { label: "Never", days: null },
  { label: "30d", days: 30 },
  { label: "90d", days: 90 },
  { label: "365d", days: 365 },
] as const;

function CopyButton({ text, label = "Copy" }: { text: string; label?: string }) {
  const [done, setDone] = useState(false);
  return (
    <button
      type="button"
      onClick={() => navigator.clipboard?.writeText(text).then(() => setDone(true))}
      className={`inline-flex shrink-0 items-center gap-1 ${BTN_LIGHT}`}
    >
      {done ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />} {done ? "Copied" : label}
    </button>
  );
}

const when = (iso?: string | null) => (iso ? new Date(iso).toLocaleString() : "—");

export function ApiTokensCard({ onToast }: { onToast: Toast }) {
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
          <Terminal className="h-4 w-4 text-[#4E60EC]" /> API Tokens & CLI
        </h2>
        <div className="ml-auto flex gap-1.5">
          <a href="/api/v1/docs" target="_blank" rel="noreferrer" className={`inline-flex items-center gap-1 ${BTN_LIGHT}`}>
            <BookOpen className="h-3 w-3" /> Interactive API Docs
          </a>
          <a href="/api/v1/openapi.json" target="_blank" rel="noreferrer" className={`inline-flex items-center gap-1 ${BTN_LIGHT}`}>
            <FileJson className="h-3 w-3" /> openapi.json
          </a>
        </div>
      </div>
      <p className="mt-1 text-[11px] text-neutral-500">Personal access tokens for the <span className="font-mono">mora</span> CLI, scripts and agents. Sent as a Bearer token.</p>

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
        <Field label="Name">
          <input value={form.name} onChange={(e) => setForm((f) => ({ ...f, name: e.target.value }))} placeholder="laptop-cli" className={INPUT} />
        </Field>
        <Field label="Scopes">
          <select value={form.preset} onChange={(e) => setForm((f) => ({ ...f, preset: e.target.value }))} className={INPUT}>
            {SCOPE_PRESETS.map((p) => (
              <option key={p.id} value={p.id}>
                {p.label}
              </option>
            ))}
          </select>
        </Field>
        <Field label="Expires">
          <select value={form.expiry} onChange={(e) => setForm((f) => ({ ...f, expiry: Number(e.target.value) }))} className={INPUT}>
            {EXPIRY.map((x, i) => (
              <option key={x.label} value={i}>
                {x.label}
              </option>
            ))}
          </select>
        </Field>
        <button disabled={busy === "create" || !form.name.trim()} className={`inline-flex items-center justify-center gap-1 ${BTN_DARK}`}>
          <KeyRound className="h-3 w-3" /> Create token
        </button>
      </form>

      {created && (
        <div className="mt-3 space-y-2 rounded-xl bg-emerald-50 p-3 text-[11px] text-emerald-900">
          <div className="flex items-center justify-between gap-2">
            <span className="font-medium">“{created.info.name}” created — copy it now, it won’t be shown again.</span>
            <button type="button" onClick={() => setCreated(null)} className="text-emerald-700 hover:underline">
              Done
            </button>
          </div>
          <div className="flex items-center gap-2">
            <code className="min-w-0 flex-1 break-all rounded-lg bg-white px-2.5 py-1.5 font-mono text-[11px] ring-1 ring-emerald-200">{created.token}</code>
            <CopyButton text={created.token} />
          </div>
          <div className="flex items-center gap-2">
            <code className="min-w-0 flex-1 break-all rounded-lg bg-[#171826] px-2.5 py-1.5 font-mono text-[10.5px] text-white/90">{snippet}</code>
            <CopyButton text={snippet} label="Copy CLI" />
          </div>
        </div>
      )}

      <div className="mt-3 overflow-x-auto">
        {tokens.length === 0 ? (
          <div className="text-xs text-neutral-400">No tokens yet.</div>
        ) : (
          <table className="w-full text-left text-[11px]">
            <thead className="text-neutral-400">
              <tr>
                <th className="py-1 pr-3 font-normal">Name</th>
                <th className="py-1 pr-3 font-normal">Token</th>
                <th className="py-1 pr-3 font-normal">Scopes</th>
                <th className="py-1 pr-3 font-normal">Last used</th>
                <th className="py-1 pr-3 font-normal">Expires</th>
                <th />
              </tr>
            </thead>
            <tbody className="divide-y divide-black/6">
              {tokens.map((t) => {
                const expired = !!t.expires_at && new Date(t.expires_at).getTime() < now;
                const dead = !!t.revoked_at || expired;
                return (
                  <tr key={t.id} className={dead ? "text-neutral-400" : ""}>
                    <td className="py-1.5 pr-3 font-medium">{t.name}</td>
                    <td className="py-1.5 pr-3 font-mono">{t.prefix}…</td>
                    <td className="py-1.5 pr-3">
                      <div className="flex flex-wrap gap-1">
                        {t.scopes.map((sc) => (
                          <span key={sc} className="rounded bg-[#4E60EC]/10 px-1.5 py-0.5 font-mono text-[10px] text-[#3B4AD4]">
                            {sc}
                          </span>
                        ))}
                      </div>
                    </td>
                    <td className="py-1.5 pr-3 tabular-nums">{when(t.last_used_at)}</td>
                    <td className="py-1.5 pr-3 tabular-nums">{t.expires_at ? when(t.expires_at) : "Never"}</td>
                    <td className="py-1.5 text-right">
                      {t.revoked_at ? (
                        "revoked"
                      ) : expired ? (
                        "expired"
                      ) : (
                        <button
                          disabled={busy === `revoke-${t.id}`}
                          onClick={() =>
                            run(`revoke-${t.id}`, async () => {
                              await api(`/auth/tokens/${t.id}`, { method: "DELETE" });
                              onToast(`Revoked “${t.name}”`);
                              await load();
                            })
                          }
                          className="rounded-lg px-2 py-1 font-medium text-red-600 hover:bg-red-50 disabled:opacity-50"
                        >
                          Revoke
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
  const zh = navigator.language.startsWith("zh");
  return (
    <section className={CARD}>
      <h2 className="flex items-center gap-2 text-sm font-semibold">
        <Globe className="h-4 w-4 text-neutral-500" /> Official Open-Source Plugins
      </h2>
      <div className="mt-3 divide-y divide-black/6">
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
            <span className="min-w-0 flex-1 truncate text-neutral-500">{(zh ? p.summary?.zh : p.summary?.en) ?? p.summary?.en ?? ""}</span>
            <span className="shrink-0 text-[10.5px] text-neutral-400">
              {p.license} · {p.status}
              {p.version ? ` · v${p.version}` : ""}
            </span>
          </div>
        ))}
      </div>
    </section>
  );
}
