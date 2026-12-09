import { useEffect, useState } from "react";
import {
  Activity,
  Copy,
  Cpu,
  FolderSearch,
  Plug,
  ShieldCheck,
  Terminal,
  Trash2,
  Webhook,
  Zap,
} from "lucide-react";
import {
  AuditEntry,
  ComputeNodeStatus,
  PluginRecord,
  Vault,
  VisionIndexState,
  WebhookEndpoint,
} from "../types";

interface ComputePluginsViewProps {
  computeNodes: ComputeNodeStatus[];
  plugins: PluginRecord[];
  vaults: Vault[];
  visionState: VisionIndexState | null;
  activeUserId: string;
  onRefresh: () => Promise<void>;
  onStartVisionIndex: (force: boolean) => Promise<void>;
  onToast: (msg: string) => void;
}

export function ComputePluginsView({
  computeNodes,
  plugins,
  vaults,
  visionState,
  activeUserId,
  onRefresh,
  onStartVisionIndex,
  onToast,
}: ComputePluginsViewProps) {
  const [nodeName, setNodeName] = useState("lucaspc-rtx3080ti");
  const [nodeUrl, setNodeUrl] = useState("http://192.168.31.25:8120");
  const [webhooks, setWebhooks] = useState<WebhookEndpoint[]>([]);
  const [audit, setAudit] = useState<AuditEntry[]>([]);
  const [whName, setWhName] = useState("");
  const [whUrl, setWhUrl] = useState("");
  const [busy, setBusy] = useState<string | null>(null);

  useEffect(() => {
    Promise.all([
      fetch("/api/v1/webhooks").then((r) => r.json()),
      fetch("/api/v1/audit").then((r) => r.json()),
    ])
      .then(([w, a]) => {
        setWebhooks(w);
        setAudit(a);
      })
      .catch(() => {});
  }, [computeNodes]);

  async function addNode(e: React.FormEvent) {
    e.preventDefault();
    if (!nodeName.trim() || !nodeUrl.trim()) return;
    setBusy("add-node");
    try {
      const res = await fetch("/api/v1/compute/nodes", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ name: nodeName.trim(), endpoint_url: nodeUrl.trim(), priority: 10 }),
      });
      if (res.ok) {
        onToast(`Connected GPU Compute Node: ${nodeUrl.trim()}`);
        await onRefresh();
      }
    } finally {
      setBusy(null);
    }
  }

  async function removeNode(id: string) {
    const res = await fetch(`/api/v1/compute/nodes/${id}`, { method: "DELETE" });
    if (res.ok) {
      onToast("Removed compute node");
      await onRefresh();
    }
  }

  async function rescanVault(vaultId: string) {
    setBusy(`scan-${vaultId}`);
    try {
      const res = await fetch(`/api/v1/vaults/${vaultId}/scan`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ actor_user_id: activeUserId || null }),
      });
      if (res.ok) {
        const rep = await res.json();
        onToast(`Scanned ${rep.scanned} files (${rep.added} new, ${rep.updated} updated)`);
        await onRefresh();
      }
    } finally {
      setBusy(null);
    }
  }

  async function addWebhook(e: React.FormEvent) {
    e.preventDefault();
    if (!whName.trim() || !whUrl.trim()) return;
    const res = await fetch("/api/v1/webhooks", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        name: whName.trim(),
        url: whUrl.trim(),
        events: ["asset.ingested", "vision.indexed", "recipe.saved", "review.approved"],
      }),
    });
    if (res.ok) {
      setWhName("");
      setWhUrl("");
      onToast("Registered signed webhook");
      const list = await fetch("/api/v1/webhooks").then((r) => r.json());
      setWebhooks(list);
    }
  }

  async function deleteWebhook(id: string) {
    await fetch(`/api/v1/webhooks/${id}`, { method: "DELETE" });
    setWebhooks((prev) => prev.filter((w) => w.id !== id));
  }

  const mcpSnippet = JSON.stringify(
    {
      mcpServers: {
        mora: {
          command: "mora",
          args: ["mcp", "--db", "/path/to/mora.db"],
        },
      },
    },
    null,
    2
  );

  const pct =
    visionState && visionState.total > 0
      ? Math.round(((visionState.completed + visionState.failed) / visionState.total) * 100)
      : 0;

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">GPU Compute, Plugins &amp; Agent API</h1>
        <p className="mt-0.5 text-xs text-neutral-500">
          Connect home LAN GPUs (like <code>lucaspc</code> RTX 3080 Ti) or cloud compute endpoints,
          run full Vision AI indexing, and wire external coding agents via MCP &amp; Webhooks.
        </p>
      </div>

      {/* Full Library GPU Vision Indexing Card */}
      <section className="rounded-2xl border border-[#8266FA]/25 bg-gradient-to-br from-[#8266FA]/[0.06] to-[#4E60EC]/[0.04] p-6">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div>
            <h2 className="flex items-center gap-2 text-base font-semibold">
              <Zap className="h-4 w-4 text-[#8266FA]" />
              GPU Vision AI Indexing (SigLIP 2 · Faces · Pets · OCR · Clarity)
            </h2>
            <p className="mt-1 text-xs text-neutral-600">
              Indexes every photo on your RTX 3080 Ti for multilingual semantic search, People &amp;
              Pets clustering, storefront/sign OCR, and AI curation.
            </p>
          </div>
          <div className="flex items-center gap-2">
            <button
              disabled={visionState?.running}
              onClick={() => onStartVisionIndex(false)}
              className="rounded-xl bg-[#4E60EC] px-4 py-2 text-xs font-semibold text-white shadow-xs hover:bg-[#3f4fd6] disabled:opacity-50"
            >
              {visionState?.running
                ? `Indexing ${visionState.completed}/${visionState.total}…`
                : "⚡ Index New Photos on GPU"}
            </button>
            <button
              disabled={visionState?.running}
              onClick={() => onStartVisionIndex(true)}
              className="rounded-xl border border-black/12 bg-white px-3.5 py-2 text-xs font-medium hover:bg-neutral-50 disabled:opacity-50"
            >
              Re-Index All
            </button>
          </div>
        </div>

        {visionState && (visionState.running || visionState.total > 0) && (
          <div className="mt-4 space-y-1.5">
            <div className="h-2 w-full overflow-hidden rounded-full bg-black/10">
              <div
                className="h-full rounded-full bg-gradient-to-r from-[#FF6B63] via-[#8266FA] to-[#4E60EC] transition-all duration-300"
                style={{ width: `${pct}%` }}
              />
            </div>
            <div className="flex justify-between text-[11px] text-neutral-600">
              <span>
                {visionState.running ? "Running on GPU…" : "Finished"} · {visionState.completed}/
                {visionState.total} indexed ({visionState.failed} failed)
              </span>
              <span>{(visionState.elapsed_ms / 1000).toFixed(1)}s</span>
            </div>
          </div>
        )}
      </section>

      {/* GPU Compute Nodes Telemetry */}
      <section className="rounded-2xl border border-black/8 bg-white p-6">
        <h2 className="flex items-center gap-2 text-base font-semibold">
          <Cpu className="h-4 w-4 text-[#4E60EC]" />
          GPU Compute Endpoints (LAN / Cloud)
        </h2>

        <div className="mt-4 grid gap-4 md:grid-cols-2">
          {computeNodes.map((node) => {
            const gpu = node.health?.gpu;
            const metrics = node.health?.metrics;
            const vramPct =
              gpu && gpu.vram_total_mib > 0
                ? Math.round((gpu.vram_used_mib / gpu.vram_total_mib) * 100)
                : 0;
            return (
              <div key={node.id} className="rounded-2xl border border-black/8 bg-[#FDFBF8] p-5">
                <div className="flex items-start justify-between">
                  <div>
                    <div className="flex items-center gap-2">
                      <span
                        className={`h-2.5 w-2.5 rounded-full ${
                          node.online ? "bg-emerald-500" : "bg-red-400"
                        }`}
                      />
                      <span className="text-sm font-semibold">
                        {node.health?.node_name ?? node.name}
                      </span>
                    </div>
                    <div className="mt-0.5 font-mono text-xs text-neutral-500">
                      {node.endpoint_url}
                    </div>
                  </div>
                  <div className="flex items-center gap-2">
                    <span className="rounded-full bg-black/[0.06] px-2.5 py-0.5 text-xs font-medium">
                      {node.online ? `${node.latency_ms} ms` : "Offline"}
                    </span>
                    <button
                      onClick={() => removeNode(node.id)}
                      className="rounded p-1 text-neutral-400 hover:bg-red-50 hover:text-red-500"
                      title="Remove node"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>

                {gpu && (
                  <div className="mt-4 space-y-2 text-xs">
                    <div className="flex justify-between">
                      <span className="font-medium">{gpu.device_name}</span>
                      <span className="text-neutral-500">CUDA {gpu.cuda_version ?? "N/A"}</span>
                    </div>
                    <div className="h-2 w-full overflow-hidden rounded-full bg-black/8">
                      <div
                        className="h-full rounded-full bg-gradient-to-r from-[#4E60EC] to-[#8266FA]"
                        style={{ width: `${Math.min(100, vramPct)}%` }}
                      />
                    </div>
                    <div className="flex justify-between text-[11px] text-neutral-500">
                      <span>
                        VRAM: {gpu.vram_used_mib} / {gpu.vram_total_mib} MiB ({vramPct}%)
                      </span>
                      <span>
                        SpektraFilm{" "}
                        {node.health?.engines?.spektrafilm?.available ? "✓" : "—"} · Vision{" "}
                        {node.health?.engines?.vision ? "✓" : "—"}
                      </span>
                    </div>
                  </div>
                )}

                {metrics && (
                  <div className="mt-4 grid grid-cols-3 gap-2 border-t border-black/6 pt-3 text-xs">
                    <div>
                      <div className="text-[10px] text-neutral-500">GPU Thumbs</div>
                      <div className="font-semibold">
                        {metrics.thumbnails_rendered}{" "}
                        <span className="text-[10px] font-normal text-neutral-400">
                          ({metrics.avg_thumbnail_ms}ms)
                        </span>
                      </div>
                    </div>
                    <div>
                      <div className="text-[10px] text-neutral-500">Vision AI</div>
                      <div className="font-semibold">
                        {metrics.vision_analyzed ?? 0}{" "}
                        <span className="text-[10px] font-normal text-neutral-400">
                          ({metrics.avg_vision_ms ?? 0}ms)
                        </span>
                      </div>
                    </div>
                    <div>
                      <div className="text-[10px] text-neutral-500">Optical Film</div>
                      <div className="font-semibold">
                        {metrics.darkroom_rendered}{" "}
                        <span className="text-[10px] font-normal text-neutral-400">
                          ({metrics.avg_darkroom_ms}ms)
                        </span>
                      </div>
                    </div>
                  </div>
                )}
              </div>
            );
          })}
        </div>

        <form onSubmit={addNode} className="mt-5 flex flex-wrap items-end gap-3 border-t border-black/6 pt-4">
          <div>
            <label className="block text-[11px] font-medium text-neutral-500">Node Name</label>
            <input
              value={nodeName}
              onChange={(e) => setNodeName(e.target.value)}
              className="mt-1 rounded-lg border border-black/12 bg-white px-3 py-1.5 text-xs"
            />
          </div>
          <div className="min-w-[240px] flex-1">
            <label className="block text-[11px] font-medium text-neutral-500">
              LAN / Cloud GPU Endpoint URL
            </label>
            <input
              value={nodeUrl}
              onChange={(e) => setNodeUrl(e.target.value)}
              className="mt-1 w-full rounded-lg border border-black/12 bg-white px-3 py-1.5 font-mono text-xs"
            />
          </div>
          <button
            type="submit"
            disabled={busy === "add-node"}
            className="rounded-lg bg-[#171826] px-4 py-1.5 text-xs font-medium text-white hover:bg-neutral-800"
          >
            + Connect Endpoint
          </button>
        </form>
      </section>

      {/* Vaults & Plugins */}
      <div className="grid gap-6 lg:grid-cols-2">
        <section className="rounded-2xl border border-black/8 bg-white p-6">
          <h2 className="flex items-center gap-2 text-sm font-semibold">
            <FolderSearch className="h-4 w-4 text-[#FFA563]" />
            Vault Storage Roots
          </h2>
          <div className="mt-3 space-y-2">
            {vaults.map((v) => (
              <div
                key={v.id}
                className="flex items-center justify-between gap-2 rounded-xl border border-black/6 bg-[#FDFBF8] px-3.5 py-2.5 text-xs"
              >
                <div className="min-w-0">
                  <div className="font-semibold">{v.name}</div>
                  <div className="truncate font-mono text-[11px] text-neutral-500">
                    {v.root_path ?? "Managed library"}
                  </div>
                </div>
                {v.root_path && (
                  <button
                    disabled={busy === `scan-${v.id}`}
                    onClick={() => rescanVault(v.id)}
                    className="shrink-0 rounded-lg border border-black/12 bg-white px-2.5 py-1 font-medium hover:bg-neutral-50"
                  >
                    {busy === `scan-${v.id}` ? "Scanning…" : "Rescan"}
                  </button>
                )}
              </div>
            ))}
          </div>
        </section>

        <section className="rounded-2xl border border-black/8 bg-white p-6">
          <h2 className="flex items-center gap-2 text-sm font-semibold">
            <Plug className="h-4 w-4 text-[#8266FA]" />
            Registered Plugins ({plugins.length})
          </h2>
          <div className="mt-3 space-y-2">
            {plugins.map((p) => (
              <div
                key={p.id}
                className="rounded-xl border border-black/6 bg-[#FDFBF8] px-3.5 py-2.5 text-xs"
              >
                <div className="flex items-center justify-between">
                  <span className="font-semibold">{p.name}</span>
                  <span className="rounded-full bg-[#4E60EC]/12 px-2 py-0.5 text-[10px] font-medium text-[#4E60EC]">
                    {p.license}
                  </span>
                </div>
                <div className="mt-1 flex flex-wrap gap-1">
                  {p.capabilities.map((cap) => (
                    <span
                      key={cap}
                      className="rounded bg-black/[0.06] px-1.5 py-0.5 font-mono text-[10px]"
                    >
                      {cap}
                    </span>
                  ))}
                </div>
              </div>
            ))}
          </div>
        </section>
      </div>

      {/* Coding Agent MCP + Signed Event Webhooks */}
      <div className="grid gap-6 lg:grid-cols-2">
        <section className="rounded-2xl border border-black/8 bg-white p-6">
          <div className="flex items-center justify-between">
            <h2 className="flex items-center gap-2 text-sm font-semibold">
              <Terminal className="h-4 w-4 text-[#171826]" />
              Connect Coding Agent (Native MCP)
            </h2>
            <button
              onClick={() => {
                navigator.clipboard?.writeText(mcpSnippet).catch(() => {});
                onToast("Copied MCP JSON configuration");
              }}
              className="inline-flex items-center gap-1 rounded-lg border border-black/10 px-2.5 py-1 text-xs hover:bg-neutral-50"
            >
              <Copy className="h-3 w-3" />
              Copy
            </button>
          </div>
          <pre className="mt-3 overflow-x-auto rounded-xl bg-[#141724] p-3.5 font-mono text-[11px] text-white/85">
            {mcpSnippet}
          </pre>
        </section>

        <section className="rounded-2xl border border-black/8 bg-white p-6">
          <h2 className="flex items-center gap-2 text-sm font-semibold">
            <Webhook className="h-4 w-4 text-[#FF6B63]" />
            Event Webhooks ({webhooks.length})
          </h2>
          <form onSubmit={addWebhook} className="mt-3 flex gap-2">
            <input
              value={whName}
              onChange={(e) => setWhName(e.target.value)}
              placeholder="Name"
              className="w-28 rounded-lg border border-black/10 px-2.5 py-1.5 text-xs"
            />
            <input
              value={whUrl}
              onChange={(e) => setWhUrl(e.target.value)}
              placeholder="https://agent.local/webhook"
              className="flex-1 rounded-lg border border-black/10 px-2.5 py-1.5 font-mono text-xs"
            />
            <button
              type="submit"
              className="rounded-lg bg-[#171826] px-3 py-1.5 text-xs font-medium text-white"
            >
              Add
            </button>
          </form>
          <div className="mt-3 space-y-1.5 text-xs">
            {webhooks.map((w) => (
              <div
                key={w.id}
                className="flex items-center justify-between rounded-lg bg-[#FDFBF8] px-3 py-2"
              >
                <div className="min-w-0">
                  <div className="font-medium">{w.name}</div>
                  <div className="truncate font-mono text-[10px] text-neutral-500">{w.url}</div>
                </div>
                <button
                  onClick={() => deleteWebhook(w.id)}
                  className="text-neutral-400 hover:text-red-500"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </button>
              </div>
            ))}
          </div>
        </section>
      </div>

      {/* Household Audit Log */}
      {audit.length > 0 && (
        <section className="rounded-2xl border border-black/8 bg-white p-6">
          <h2 className="flex items-center gap-2 text-sm font-semibold">
            <ShieldCheck className="h-4 w-4 text-emerald-600" />
            Household Co-Ownership Audit Log
          </h2>
          <div className="mt-3 max-h-48 divide-y divide-black/6 overflow-y-auto text-xs">
            {audit.slice(0, 15).map((entry) => (
              <div key={entry.id} className="flex items-center justify-between py-2">
                <div className="flex items-center gap-2">
                  <Activity className="h-3 w-3 text-neutral-400" />
                  <span className="font-mono font-medium">{entry.action}</span>
                  <span className="text-neutral-500">
                    {entry.target_type} ({entry.target_id.slice(0, 14)}…)
                  </span>
                </div>
                <span className="text-[11px] text-neutral-400">
                  {new Date(entry.created_at).toLocaleTimeString()}
                </span>
              </div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
