import { useEffect, useState } from "react";

interface SystemStats {
  version: string;
  plugin_protocol_version: string;
  vaults: number;
  active_assets: number;
  trashed_assets: number;
  plugins: number;
  queued_jobs: number;
  pending_reviews: number;
}

interface Vault {
  id: string;
  name: string;
  kind: "personal" | "shared";
  root_path: string | null;
  read_only_fs: boolean;
}

interface UiControl {
  key: string;
  type: "slider" | "select" | "toggle" | "text";
  label: string;
  default?: string | number | boolean;
  min?: number;
  max?: number;
  step?: number;
  options?: { value: string; label: string }[];
}

interface PluginRecord {
  id: string;
  name: string;
  version: string;
  license: string;
  author: string;
  capabilities: string[];
  execution_modes: string[];
  scopes: string[];
  ui_schema?: {
    slot?: string;
    title?: string;
    controls?: UiControl[];
  };
}

interface ReviewProposal {
  id: string;
  vault_id: string;
  kind: string;
  target_asset_ids: string[];
  rationale: string;
  confidence: number | null;
  created_by_plugin_id: string;
  status: "pending" | "approved" | "rejected";
}

interface JobRecord {
  id: string;
  capability: string;
  target_plugin_id: string | null;
  status: "queued" | "leased" | "completed" | "failed";
  attempts: number;
  max_attempts: number;
}

export function App() {
  const [stats, setStats] = useState<SystemStats | null>(null);
  const [vaults, setVaults] = useState<Vault[]>([]);
  const [plugins, setPlugins] = useState<PluginRecord[]>([]);
  const [reviews, setReviews] = useState<ReviewProposal[]>([]);
  const [jobs, setJobs] = useState<JobRecord[]>([]);
  const [selectedPluginId, setSelectedPluginId] = useState<string | null>(null);
  const [paramValues, setParamValues] = useState<Record<string, unknown>>({});
  const [notice, setNotice] = useState<string | null>(null);

  async function refresh() {
    const [s, v, p, r, j] = await Promise.all([
      fetch("/api/v1/system/info").then((res) => res.json()),
      fetch("/api/v1/vaults").then((res) => res.json()),
      fetch("/api/v1/plugins").then((res) => res.json()),
      fetch("/api/v1/reviews").then((res) => res.json()),
      fetch("/api/v1/jobs?limit=10").then((res) => res.json()),
    ]);
    setStats(s);
    setVaults(v);
    setPlugins(p);
    setReviews(r);
    setJobs(j);
    if (!selectedPluginId && p.length > 0) {
      selectPlugin(p[0]);
    }
  }

  function selectPlugin(plugin: PluginRecord) {
    setSelectedPluginId(plugin.id);
    const defaults: Record<string, unknown> = {};
    for (const c of plugin.ui_schema?.controls ?? []) {
      defaults[c.key] = c.default ?? "";
    }
    setParamValues(defaults);
  }

  async function dispatchPluginJob(plugin: PluginRecord) {
    const capability = plugin.capabilities[0];
    const res = await fetch("/api/v1/jobs", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        capability,
        target_plugin_id: plugin.id,
        payload: paramValues,
        priority: 10,
      }),
    });
    if (res.ok) {
      const created = await res.json();
      setNotice(`Enqueued job ${created.id} for ${plugin.name}`);
      await refresh();
    }
  }

  useEffect(() => {
    refresh().catch(() => setNotice("Start Mora Core on :8080 to load live data."));
  }, []);

  const activePlugin = plugins.find((p) => p.id === selectedPluginId) ?? null;

  return (
    <div className="min-h-screen bg-[#FDFBF8] text-[#171826]">
      <header className="border-b border-black/8 bg-white/80 backdrop-blur">
        <div className="mx-auto flex max-w-6xl items-center justify-between px-6 py-4">
          <div className="flex items-center gap-3">
            <img src="/mora-icon.svg" alt="Mora" className="h-9 w-9 rounded-xl shadow-xs" />
            <div>
              <h1 className="text-lg font-semibold tracking-tight">Mora Photos</h1>
              <p className="text-xs text-neutral-500">
                v{stats?.version ?? "0.1.0"} · Plugin Protocol v
                {stats?.plugin_protocol_version ?? "1.0"}
              </p>
            </div>
          </div>
          <button
            onClick={() => refresh()}
            className="rounded-lg border border-black/10 bg-white px-3 py-1.5 text-sm font-medium hover:bg-neutral-50"
          >
            Refresh
          </button>
        </div>
      </header>

      <main className="mx-auto max-w-6xl space-y-8 px-6 py-8">
        {notice && (
          <div className="rounded-xl border border-[#8266FA]/30 bg-[#8266FA]/8 px-4 py-3 text-sm text-[#392894]">
            {notice}
          </div>
        )}

        <section className="grid grid-cols-2 gap-4 sm:grid-cols-4">
          {[
            { label: "Vaults", value: stats?.vaults ?? 0, accent: "text-[#FF6B63]" },
            { label: "Active Assets", value: stats?.active_assets ?? 0, accent: "text-[#FFA563]" },
            { label: "Registered Plugins", value: stats?.plugins ?? 0, accent: "text-[#8266FA]" },
            { label: "Pending Reviews", value: stats?.pending_reviews ?? 0, accent: "text-[#4E60EC]" },
          ].map((card) => (
            <div key={card.label} className="rounded-2xl border border-black/8 bg-white p-5">
              <div className="text-xs font-medium uppercase tracking-wider text-neutral-500">
                {card.label}
              </div>
              <div className={`mt-2 text-3xl font-semibold ${card.accent}`}>{card.value}</div>
            </div>
          ))}
        </section>

        <div className="grid gap-6 lg:grid-cols-2">
          <section className="rounded-2xl border border-black/8 bg-white p-6">
            <h2 className="text-base font-semibold">Vaults &amp; Co-Ownership</h2>
            <p className="mt-1 text-xs text-neutral-500">
              Shared vaults grant equal trash &amp; restore authority to every household co-admin.
            </p>
            <div className="mt-4 space-y-2.5">
              {vaults.length === 0 ? (
                <p className="text-sm text-neutral-400">
                  No vaults yet. Run <code>mora serve --demo-seed</code> to explore sample data.
                </p>
              ) : (
                vaults.map((v) => (
                  <div
                    key={v.id}
                    className="flex items-center justify-between rounded-xl border border-black/6 bg-[#FDFBF8] px-4 py-3"
                  >
                    <div>
                      <div className="text-sm font-medium">{v.name}</div>
                      <div className="text-xs text-neutral-500">
                        {v.root_path ?? "Managed library"}
                      </div>
                    </div>
                    <span
                      className={`rounded-full px-2.5 py-0.5 text-xs font-medium ${
                        v.kind === "shared"
                          ? "bg-[#4E60EC]/12 text-[#4E60EC]"
                          : "bg-neutral-200 text-neutral-700"
                      }`}
                    >
                      {v.kind}
                    </span>
                  </div>
                ))
              )}
            </div>
          </section>

          <section className="rounded-2xl border border-black/8 bg-white p-6">
            <h2 className="text-base font-semibold">Human Review Inbox</h2>
            <p className="mt-1 text-xs text-neutral-500">
              VLM curators and coding agents propose edits safely — humans always approve.
            </p>
            <div className="mt-4 space-y-3">
              {reviews.length === 0 ? (
                <p className="text-sm text-neutral-400">Inbox clear.</p>
              ) : (
                reviews.map((r) => (
                  <div
                    key={r.id}
                    className="rounded-xl border border-black/6 bg-[#FDFBF8] p-4 text-sm"
                  >
                    <div className="flex items-center justify-between">
                      <span className="font-medium">{r.kind}</span>
                      <span className="rounded-full bg-[#FFA563]/20 px-2 py-0.5 text-xs text-[#9C4A0B]">
                        {r.status}
                      </span>
                    </div>
                    <p className="mt-1.5 text-xs text-neutral-600">{r.rationale}</p>
                    <div className="mt-2 text-[11px] text-neutral-400">
                      by {r.created_by_plugin_id}
                      {r.confidence !== null ? ` · ${(r.confidence * 100).toFixed(0)}% conf` : ""}
                    </div>
                  </div>
                ))
              )}
            </div>
          </section>
        </div>

        <section className="rounded-2xl border border-black/8 bg-white p-6">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <h2 className="text-base font-semibold">
                Plugin Inspector (Declarative <code>ui_schema</code>)
              </h2>
              <p className="mt-1 text-xs text-neutral-500">
                Start <code>plugins/spektrafilm/worker.py</code> or{" "}
                <code>plugins/vlm-curator/worker.py</code> to dynamically populate controls below.
              </p>
            </div>
            <div className="flex flex-wrap gap-2">
              {plugins.map((p) => (
                <button
                  key={p.id}
                  onClick={() => selectPlugin(p)}
                  className={`rounded-lg px-3 py-1.5 text-xs font-medium transition ${
                    p.id === selectedPluginId
                      ? "bg-[#171826] text-white"
                      : "border border-black/10 bg-[#FDFBF8] text-neutral-700 hover:bg-neutral-100"
                  }`}
                >
                  {p.name}
                </button>
              ))}
            </div>
          </div>

          {activePlugin ? (
            <div className="mt-5 grid gap-6 lg:grid-cols-3">
              <div className="space-y-2 rounded-xl bg-[#FDFBF8] p-4 text-xs">
                <div className="font-semibold text-sm">{activePlugin.name}</div>
                <div className="text-neutral-500">
                  {activePlugin.id} · v{activePlugin.version}
                </div>
                <div>
                  <span className="font-medium">License:</span> {activePlugin.license}
                </div>
                <div>
                  <span className="font-medium">Capabilities:</span>{" "}
                  {activePlugin.capabilities.join(", ")}
                </div>
                <div>
                  <span className="font-medium">Scopes:</span> {activePlugin.scopes.join(", ")}
                </div>
              </div>

              <div className="space-y-4 lg:col-span-2">
                {(activePlugin.ui_schema?.controls ?? []).map((ctrl) => (
                  <div key={ctrl.key} className="space-y-1">
                    <div className="flex items-center justify-between text-xs font-medium">
                      <label>{ctrl.label}</label>
                      {ctrl.type === "slider" && (
                        <span className="font-mono text-neutral-500">
                          {String(paramValues[ctrl.key] ?? ctrl.default ?? 0)}
                        </span>
                      )}
                    </div>
                    {ctrl.type === "select" && (
                      <select
                        value={String(paramValues[ctrl.key] ?? ctrl.default ?? "")}
                        onChange={(e) =>
                          setParamValues((prev) => ({ ...prev, [ctrl.key]: e.target.value }))
                        }
                        className="w-full rounded-lg border border-black/12 bg-white px-3 py-2 text-sm"
                      >
                        {(ctrl.options ?? []).map((opt) => (
                          <option key={opt.value} value={opt.value}>
                            {opt.label}
                          </option>
                        ))}
                      </select>
                    )}
                    {ctrl.type === "slider" && (
                      <input
                        type="range"
                        min={ctrl.min ?? 0}
                        max={ctrl.max ?? 1}
                        step={ctrl.step ?? 0.1}
                        value={Number(paramValues[ctrl.key] ?? ctrl.default ?? 0)}
                        onChange={(e) =>
                          setParamValues((prev) => ({
                            ...prev,
                            [ctrl.key]: Number(e.target.value),
                          }))
                        }
                        className="w-full accent-[#8266FA]"
                      />
                    )}
                    {ctrl.type === "toggle" && (
                      <input
                        type="checkbox"
                        checked={Boolean(paramValues[ctrl.key] ?? ctrl.default ?? false)}
                        onChange={(e) =>
                          setParamValues((prev) => ({ ...prev, [ctrl.key]: e.target.checked }))
                        }
                        className="h-4 w-4 accent-[#4E60EC]"
                      />
                    )}
                    {ctrl.type === "text" && (
                      <input
                        type="text"
                        value={String(paramValues[ctrl.key] ?? ctrl.default ?? "")}
                        onChange={(e) =>
                          setParamValues((prev) => ({ ...prev, [ctrl.key]: e.target.value }))
                        }
                        className="w-full rounded-lg border border-black/12 bg-white px-3 py-2 text-sm"
                      />
                    )}
                  </div>
                ))}

                <button
                  onClick={() => dispatchPluginJob(activePlugin)}
                  className="rounded-xl bg-[#4E60EC] px-4 py-2 text-sm font-medium text-white hover:bg-[#3f4fd6]"
                >
                  Enqueue Pull-Queue Job →
                </button>
              </div>
            </div>
          ) : (
            <p className="mt-4 text-sm text-neutral-400">No plugins registered yet.</p>
          )}
        </section>

        {jobs.length > 0 && (
          <section className="rounded-2xl border border-black/8 bg-white p-6">
            <h2 className="text-base font-semibold">Recent Pull-Queue Jobs</h2>
            <div className="mt-3 divide-y divide-black/6 text-xs">
              {jobs.map((j) => (
                <div key={j.id} className="flex items-center justify-between py-2.5">
                  <div>
                    <span className="font-mono font-medium">{j.id}</span>{" "}
                    <span className="text-neutral-500">
                      ({j.capability} → {j.target_plugin_id ?? "any"})
                    </span>
                  </div>
                  <span className="rounded-full bg-neutral-100 px-2.5 py-0.5 font-medium">
                    {j.status} ({j.attempts}/{j.max_attempts})
                  </span>
                </div>
              ))}
            </div>
          </section>
        )}
      </main>
    </div>
  );
}
