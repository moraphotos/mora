import { useCallback, useEffect, useMemo, useState } from "react";

interface SystemStats {
  version: string;
  plugin_protocol_version: string;
  vaults: number;
  active_assets: number;
  trashed_assets: number;
  plugins: number;
  compute_nodes: number;
  queued_jobs: number;
  pending_reviews: number;
}

interface User {
  id: string;
  email: string;
  display_name: string;
}

interface Vault {
  id: string;
  name: string;
  kind: "personal" | "shared";
  root_path: string | null;
  read_only_fs: boolean;
}

interface Asset {
  id: string;
  vault_id: string;
  uploaded_by_user_id: string;
  rel_path: string;
  mime_type: string;
  width: number | null;
  height: number | null;
  camera_make: string | null;
  camera_model: string | null;
  exif: {
    lens?: string | null;
    focal_length?: string | null;
    aperture?: string | null;
    shutter?: string | null;
    iso?: string | null;
    date_original?: string | null;
  };
  taken_at: string | null;
  trashed_at: string | null;
  trashed_by_user_id: string | null;
  trash_reason: string | null;
}

interface Recipe {
  id: string;
  asset_id: string;
  name: string;
  is_active: boolean;
  nodes: {
    id: string;
    plugin_id: string;
    plugin_version: string;
    enabled: boolean;
    params: Record<string, unknown>;
  }[];
  updated_at: string;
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
  endpoint_url?: string | null;
  scopes: string[];
  ui_schema?: {
    slot?: string;
    title?: string;
    controls?: UiControl[];
  };
}

interface ComputeNodeStatus {
  id: string;
  name: string;
  endpoint_url: string;
  priority: number;
  enabled: boolean;
  online: boolean;
  latency_ms: number | null;
  health?: {
    node_name?: string;
    gpu?: {
      backend: string;
      device_name: string;
      cuda_version: string | null;
      vram_total_mib: number;
      vram_used_mib: number;
      vram_free_mib: number;
    };
    capabilities?: string[];
    engines?: {
      thumbnail?: string;
      spektrafilm?: { available: boolean; version: string | null };
      rawpy?: boolean;
    };
    metrics?: {
      thumbnails_rendered: number;
      darkroom_rendered: number;
      avg_thumbnail_ms: number;
      avg_darkroom_ms: number;
      uptime_seconds: number;
    };
  } | null;
}

interface ReviewProposal {
  id: string;
  vault_id: string;
  kind: string;
  target_asset_ids: string[];
  payload: Record<string, unknown>;
  rationale: string;
  confidence: number | null;
  created_by_plugin_id: string;
  status: "pending" | "approved" | "rejected";
}

type MainTab = "photos" | "compute" | "reviews";

const QUICK_FILM_LOOKS: { label: string; stock: string; paper: string; ev?: number; halation?: number }[] = [
  { label: "Portra 400", stock: "kodak_portra_400", paper: "kodak_endura_premier", halation: 1.0 },
  { label: "Gold 200", stock: "kodak_gold_200", paper: "kodak_endura_premier", ev: 0.2, halation: 1.1 },
  { label: "Vision3 500T", stock: "kodak_vision3_500t", paper: "kodak_2383", halation: 1.8 },
  { label: "Pro 400H", stock: "fujifilm_pro_400h", paper: "fujifilm_crystal_archive_typeii", halation: 0.9 },
  { label: "Velvia 100", stock: "fujifilm_velvia_100", paper: "direct_scan", halation: 0.7 },
  { label: "Kodachrome 64", stock: "kodak_kodachrome_64", paper: "direct_scan", halation: 0.8 },
];

export function App() {
  const [tab, setTab] = useState<MainTab>("photos");
  const [stats, setStats] = useState<SystemStats | null>(null);
  const [users, setUsers] = useState<User[]>([]);
  const [activeUserId, setActiveUserId] = useState<string>("");
  const [vaults, setVaults] = useState<Vault[]>([]);
  const [selectedVaultId, setSelectedVaultId] = useState<string>("all");
  const [showTrash, setShowTrash] = useState<boolean>(false);
  const [assets, setAssets] = useState<Asset[]>([]);
  const [plugins, setPlugins] = useState<PluginRecord[]>([]);
  const [computeNodes, setComputeNodes] = useState<ComputeNodeStatus[]>([]);
  const [reviews, setReviews] = useState<ReviewProposal[]>([]);
  const [toast, setToast] = useState<string | null>(null);
  const [busyAction, setBusyAction] = useState<string | null>(null);

  // Lightbox + SpektraFilm Optical Darkroom state
  const [activeAsset, setActiveAsset] = useState<Asset | null>(null);
  const [assetRecipes, setAssetRecipes] = useState<Recipe[]>([]);
  const [darkroomParams, setDarkroomParams] = useState<Record<string, unknown>>({});
  const [renderedPreviewUrl, setRenderedPreviewUrl] = useState<string | null>(null);
  const [showOriginal, setShowOriginal] = useState<boolean>(false);
  const [renderingFilm, setRenderingFilm] = useState<boolean>(false);
  const [renderMeta, setRenderMeta] = useState<{
    device: string;
    ms: string;
    cache: string;
  } | null>(null);

  // Add GPU Compute Node form
  const [newNodeName, setNewNodeName] = useState("lucaspc-rtx3080ti");
  const [newNodeUrl, setNewNodeUrl] = useState("http://192.168.31.25:8120");

  const darkroomPlugin = useMemo(
    () => plugins.find((p) => p.capabilities.includes("darkroom.pipeline")) ?? null,
    [plugins]
  );

  const onlineGpu = useMemo(
    () => computeNodes.find((n) => n.online) ?? null,
    [computeNodes]
  );

  const showToast = useCallback((msg: string) => {
    setToast(msg);
  }, []);

  const loadTimeline = useCallback(async (vaultFilter: string, trashed: boolean) => {
    const qs = new URLSearchParams();
    if (vaultFilter !== "all") qs.set("vault_id", vaultFilter);
    if (trashed) qs.set("trashed", "true");
    const list: Asset[] = await fetch(`/api/v1/timeline?${qs.toString()}`).then((r) => r.json());
    setAssets(list);
  }, []);

  const refreshAll = useCallback(async () => {
    const [s, u, v, p, c, r] = await Promise.all([
      fetch("/api/v1/system/info").then((res) => res.json()),
      fetch("/api/v1/users").then((res) => res.json()),
      fetch("/api/v1/vaults").then((res) => res.json()),
      fetch("/api/v1/plugins").then((res) => res.json()),
      fetch("/api/v1/compute/nodes").then((res) => res.json()),
      fetch("/api/v1/reviews").then((res) => res.json()),
    ]);
    setStats(s);
    setUsers(u);
    setActiveUserId((prev) => prev || u[0]?.id || "");
    setVaults(v);
    setPlugins(p);
    setComputeNodes(c);
    setReviews(r);
    await loadTimeline(selectedVaultId, showTrash);
  }, [loadTimeline, selectedVaultId, showTrash]);

  useEffect(() => {
    refreshAll().catch(() => showToast("Cannot reach Mora Core API on :8080"));
  }, [refreshAll, showToast]);

  useEffect(() => {
    loadTimeline(selectedVaultId, showTrash).catch(() => {});
  }, [selectedVaultId, showTrash, loadTimeline]);

  // Initialize default darkroom params from plugin ui_schema
  useEffect(() => {
    if (!darkroomPlugin?.ui_schema?.controls) return;
    setDarkroomParams((prev) => {
      if (Object.keys(prev).length > 0) return prev;
      const defaults: Record<string, unknown> = {};
      for (const ctrl of darkroomPlugin.ui_schema?.controls ?? []) {
        defaults[ctrl.key] = ctrl.default ?? "";
      }
      return defaults;
    });
  }, [darkroomPlugin]);

  // Clean up object URL when changing preview
  useEffect(() => {
    return () => {
      if (renderedPreviewUrl) URL.revokeObjectURL(renderedPreviewUrl);
    };
  }, [renderedPreviewUrl]);

  async function openLightbox(asset: Asset) {
    setActiveAsset(asset);
    setRenderedPreviewUrl(null);
    setRenderMeta(null);
    setShowOriginal(false);
    try {
      const recs: Recipe[] = await fetch(`/api/v1/assets/${asset.id}/recipes`).then((r) =>
        r.json()
      );
      setAssetRecipes(recs);
    } catch {
      setAssetRecipes([]);
    }
  }

  async function renderOpticalPreview(asset: Asset, paramsOverride?: Record<string, unknown>) {
    const paramsToUse = paramsOverride ?? darkroomParams;
    setRenderingFilm(true);
    setShowOriginal(false);
    try {
      const resp = await fetch(`/api/v1/assets/${asset.id}/darkroom/preview`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ params: paramsToUse, max_edge: 1200 }),
      });
      if (!resp.ok) {
        const err = await resp.json().catch(() => ({ error: resp.statusText }));
        showToast(`Darkroom render error: ${err.error ?? resp.statusText}`);
        return;
      }
      const device = resp.headers.get("x-mora-compute-device") ?? "GPU";
      const ms = resp.headers.get("x-mora-elapsed-ms") ?? "?";
      const cache = resp.headers.get("x-mora-cache") ?? "MISS";
      const blob = await resp.blob();
      const nextUrl = URL.createObjectURL(blob);
      setRenderedPreviewUrl((prev) => {
        if (prev) URL.revokeObjectURL(prev);
        return nextUrl;
      });
      setRenderMeta({ device, ms, cache });
      // Refresh GPU telemetry counters silently
      fetch("/api/v1/compute/nodes")
        .then((r) => r.json())
        .then(setComputeNodes)
        .catch(() => {});
    } finally {
      setRenderingFilm(false);
    }
  }

  async function saveCurrentRecipe() {
    if (!activeAsset || !darkroomPlugin || !activeUserId) return;
    const stock = String(darkroomParams.film_stock ?? "film");
    const paper = String(darkroomParams.print_paper ?? "print");
    const name = `${stock} · ${paper}`;
    const res = await fetch(`/api/v1/assets/${activeAsset.id}/recipes`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        name,
        created_by_user_id: activeUserId,
        is_active: true,
        nodes: [
          {
            id: "n1",
            plugin_id: darkroomPlugin.id,
            plugin_version: darkroomPlugin.version,
            enabled: true,
            params: darkroomParams,
          },
        ],
      }),
    });
    if (res.ok) {
      showToast(`Saved non-destructive recipe "${name}"`);
      const recs: Recipe[] = await fetch(`/api/v1/assets/${activeAsset.id}/recipes`).then((r) =>
        r.json()
      );
      setAssetRecipes(recs);
    }
  }

  async function handleTrashOrRestore(asset: Asset) {
    if (!activeUserId) return;
    const isTrashed = Boolean(asset.trashed_at);
    const endpoint = isTrashed
      ? `/api/v1/assets/${asset.id}/restore`
      : `/api/v1/assets/${asset.id}/trash`;
    const res = await fetch(endpoint, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        actor_user_id: activeUserId,
        reason: isTrashed ? undefined : "Removed from shared family vault",
      }),
    });
    if (res.ok) {
      const actor = users.find((u) => u.id === activeUserId)?.display_name ?? activeUserId;
      showToast(
        isTrashed
          ? `${actor} restored ${asset.rel_path} from Shared Trash`
          : `${actor} moved ${asset.rel_path} to Shared Trash`
      );
      setActiveAsset(null);
      await refreshAll();
    } else {
      const err = await res.json().catch(() => ({ error: "Action forbidden" }));
      showToast(`Denied: ${err.error}`);
    }
  }

  async function handlePrewarmGpuThumbs(force: boolean) {
    const targetVault =
      selectedVaultId !== "all"
        ? vaults.find((v) => v.id === selectedVaultId)
        : vaults.find((v) => v.root_path);
    if (!targetVault) return;
    setBusyAction("prewarm");
    try {
      const res = await fetch(
        `/api/v1/compute/prewarm/${targetVault.id}?size=480&force=${force}`,
        { method: "POST" }
      );
      if (res.ok) {
        const report = await res.json();
        showToast(
          `Thumbnails ready (${report.total_assets} photos): ${report.gpu_rendered} on GPU, ${report.cache_hits} cached, ${report.cpu_fallback} CPU fallback — ${report.total_elapsed_ms} ms total`
        );
        await refreshAll();
      }
    } finally {
      setBusyAction(null);
    }
  }

  async function handleScanVault(vaultId: string) {
    setBusyAction(`scan-${vaultId}`);
    try {
      const res = await fetch(`/api/v1/vaults/${vaultId}/scan`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ actor_user_id: activeUserId || null }),
      });
      if (res.ok) {
        const rep = await res.json();
        showToast(`Scanned ${rep.scanned} photos (${rep.added} new, ${rep.updated} refreshed)`);
        await refreshAll();
      }
    } finally {
      setBusyAction(null);
    }
  }

  async function handleAddComputeNode(e: React.FormEvent) {
    e.preventDefault();
    if (!newNodeName.trim() || !newNodeUrl.trim()) return;
    setBusyAction("add-node");
    try {
      const res = await fetch("/api/v1/compute/nodes", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: newNodeName.trim(),
          endpoint_url: newNodeUrl.trim(),
          priority: 10,
        }),
      });
      if (res.ok) {
        showToast(`Connected GPU Compute Node: ${newNodeUrl.trim()}`);
        await refreshAll();
      } else {
        const err = await res.json().catch(() => ({ error: "Failed to add node" }));
        showToast(err.error);
      }
    } finally {
      setBusyAction(null);
    }
  }

  async function handleResolveReview(proposalId: string, approve: boolean) {
    if (!activeUserId) return;
    const res = await fetch(`/api/v1/reviews/${proposalId}/resolve`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ actor_user_id: activeUserId, approve }),
    });
    if (res.ok) {
      showToast(approve ? "Proposal approved & logged" : "Proposal rejected");
      await refreshAll();
    }
  }

  return (
    <div className="min-h-screen bg-[#FDFBF8] text-[#171826]">
      {/* Top Navigation */}
      <header className="sticky top-0 z-30 border-b border-black/8 bg-white/85 backdrop-blur-md">
        <div className="mx-auto flex max-w-7xl flex-wrap items-center justify-between gap-3 px-5 py-3">
          <div className="flex items-center gap-6">
            <div className="flex items-center gap-2.5">
              <img src="/mora-icon.svg" alt="Mora" className="h-8 w-8 rounded-lg shadow-xs" />
              <div>
                <div className="text-sm font-semibold leading-tight tracking-tight">Mora Photos</div>
                <div className="text-[11px] text-neutral-500">
                  v{stats?.version ?? "0.2.0"} · Family Co-Owned Library
                </div>
              </div>
            </div>

            <nav className="flex items-center gap-1 rounded-xl bg-black/[0.04] p-1 text-xs font-medium">
              {[
                { id: "photos" as const, label: `Photos (${stats?.active_assets ?? 0})` },
                { id: "compute" as const, label: `GPU & Plugins (${stats?.plugins ?? 0})` },
                { id: "reviews" as const, label: `Review Inbox (${stats?.pending_reviews ?? 0})` },
              ].map((item) => (
                <button
                  key={item.id}
                  onClick={() => setTab(item.id)}
                  className={`rounded-lg px-3 py-1.5 transition ${
                    tab === item.id
                      ? "bg-white text-[#171826] shadow-xs"
                      : "text-neutral-600 hover:text-[#171826]"
                  }`}
                >
                  {item.label}
                </button>
              ))}
            </nav>
          </div>

          <div className="flex flex-wrap items-center gap-2.5">
            {/* Live GPU Compute Pill */}
            <button
              onClick={() => setTab("compute")}
              className={`flex items-center gap-2 rounded-full border px-3 py-1 text-xs font-medium transition ${
                onlineGpu
                  ? "border-emerald-500/30 bg-emerald-500/8 text-emerald-800"
                  : "border-amber-500/30 bg-amber-500/10 text-amber-800"
              }`}
            >
              <span
                className={`h-2 w-2 rounded-full ${
                  onlineGpu ? "bg-emerald-500" : "bg-amber-500"
                }`}
              />
              {onlineGpu
                ? `${onlineGpu.health?.gpu?.device_name?.replace("NVIDIA GeForce ", "") ?? onlineGpu.name} · ${onlineGpu.latency_ms ?? 1}ms`
                : "Local CPU Fallback"}
            </button>

            {/* Household Member Switcher (Demonstrates Co-Admin Permissions!) */}
            {users.length > 0 && (
              <select
                value={activeUserId}
                onChange={(e) => setActiveUserId(e.target.value)}
                title="Switch active household member to test Vault RBAC & Shared Trash"
                className="rounded-lg border border-black/12 bg-white px-2.5 py-1 text-xs font-medium text-[#171826]"
              >
                {users.map((u) => (
                  <option key={u.id} value={u.id}>
                    Acting as: {u.display_name}
                  </option>
                ))}
              </select>
            )}
          </div>
        </div>
      </header>

      {/* Toast Banner */}
      {toast && (
        <div className="mx-auto max-w-7xl px-5 pt-4">
          <div className="flex items-center justify-between rounded-xl border border-[#8266FA]/30 bg-[#8266FA]/8 px-4 py-2.5 text-xs text-[#312186]">
            <span>{toast}</span>
            <button
              onClick={() => setToast(null)}
              className="ml-4 font-semibold opacity-70 hover:opacity-100"
            >
              ✕
            </button>
          </div>
        </div>
      )}

      <main className="mx-auto max-w-7xl px-5 py-6">
        {/* ==================== TAB 1: PHOTOS TIMELINE ==================== */}
        {tab === "photos" && (
          <div className="space-y-5">
            {/* Vault Filter & GPU Action Bar */}
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex flex-wrap items-center gap-1.5">
                <button
                  onClick={() => {
                    setSelectedVaultId("all");
                    setShowTrash(false);
                  }}
                  className={`rounded-full px-3.5 py-1.5 text-xs font-medium transition ${
                    selectedVaultId === "all" && !showTrash
                      ? "bg-[#171826] text-white"
                      : "border border-black/10 bg-white text-neutral-700 hover:bg-neutral-50"
                  }`}
                >
                  All Timeline
                </button>
                {vaults.map((v) => (
                  <button
                    key={v.id}
                    onClick={() => {
                      setSelectedVaultId(v.id);
                      setShowTrash(false);
                    }}
                    className={`rounded-full px-3.5 py-1.5 text-xs font-medium transition ${
                      selectedVaultId === v.id && !showTrash
                        ? "bg-[#4E60EC] text-white"
                        : "border border-black/10 bg-white text-neutral-700 hover:bg-neutral-50"
                    }`}
                  >
                    {v.name}
                    {v.kind === "shared" && (
                      <span className="ml-1.5 opacity-75">· Shared</span>
                    )}
                  </button>
                ))}
                <button
                  onClick={() => setShowTrash(true)}
                  className={`rounded-full px-3.5 py-1.5 text-xs font-medium transition ${
                    showTrash
                      ? "bg-[#FF6B63] text-white"
                      : "border border-black/10 bg-white text-neutral-700 hover:bg-neutral-50"
                  }`}
                >
                  Shared Trash ({stats?.trashed_assets ?? 0})
                </button>
              </div>

              <div className="flex items-center gap-2">
                <button
                  disabled={busyAction === "prewarm"}
                  onClick={() => handlePrewarmGpuThumbs(true)}
                  className="rounded-lg border border-[#8266FA]/30 bg-[#8266FA]/10 px-3 py-1.5 text-xs font-medium text-[#4730B8] hover:bg-[#8266FA]/16 disabled:opacity-50"
                >
                  {busyAction === "prewarm"
                    ? "Rendering on RTX 3080 Ti…"
                    : "⚡ Benchmark GPU Thumbnails"}
                </button>
              </div>
            </div>

            {/* Photo Grid */}
            {assets.length === 0 ? (
              <div className="rounded-2xl border border-dashed border-black/12 bg-white py-20 text-center">
                <p className="text-sm font-medium text-neutral-700">
                  {showTrash ? "Shared Trash is empty." : "No photos in this vault yet."}
                </p>
                <p className="mt-1 text-xs text-neutral-400">
                  Click a photo in Timeline to inspect, apply SpektraFilm optical darkroom, or test
                  Co-Admin Shared Trash.
                </p>
              </div>
            ) : (
              <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-4">
                {assets.map((asset) => {
                  const filename = asset.rel_path.split("/").pop() ?? asset.rel_path;
                  const folder = asset.rel_path.includes("/")
                    ? asset.rel_path.split("/")[0]
                    : "";
                  const cam = (
                    asset.camera_model
                      ? asset.camera_model
                          .replace(/^LEICA\s+/i, "Leica ")
                          .replace(/^FUJIFILM\s+/i, "Fuji ")
                      : asset.camera_make ?? ""
                  ).trim();

                  return (
                    <div
                      key={asset.id}
                      onClick={() => openLightbox(asset)}
                      className="group relative cursor-pointer overflow-hidden rounded-2xl border border-black/8 bg-neutral-100 shadow-2xs transition hover:-translate-y-0.5 hover:shadow-md"
                    >
                      <div className="aspect-[4/3] w-full overflow-hidden bg-neutral-200">
                        <img
                          src={`/api/v1/assets/${asset.id}/thumb?size=480`}
                          alt={filename}
                          loading="lazy"
                          className="h-full w-full object-cover transition duration-300 group-hover:scale-[1.03]"
                        />
                      </div>

                      {/* Subtle top folder pill */}
                      {folder && (
                        <span className="absolute left-2.5 top-2.5 rounded-full bg-black/55 px-2.5 py-0.5 text-[10px] font-medium text-white backdrop-blur-sm">
                          {folder}
                        </span>
                      )}

                      {/* Hover bottom metadata bar */}
                      <div className="flex items-center justify-between bg-white px-3 py-2 text-[11px]">
                        <div className="truncate font-medium text-[#171826]">{filename}</div>
                        <div className="ml-2 shrink-0 text-neutral-400">
                          {cam || (asset.width && asset.height ? `${asset.width}×${asset.height}` : "")}
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        )}

        {/* ==================== TAB 2: GPU COMPUTE NODES & PLUGINS ==================== */}
        {tab === "compute" && (
          <div className="space-y-6">
            <section className="rounded-2xl border border-black/8 bg-white p-6">
              <div className="flex flex-wrap items-start justify-between gap-4">
                <div>
                  <h2 className="text-base font-semibold">GPU Compute Endpoints (LAN / Cloud)</h2>
                  <p className="mt-1 text-xs text-neutral-500">
                    Offload thumbnail generation, RAW decoding, and SpektraFilm 81-wavelength
                    optical film rendering to a home RTX workstation (e.g.{" "}
                    <code>lucaspc</code>) or Mora Cloud Compute — automatic CPU fallback if offline.
                  </p>
                </div>
              </div>

              <div className="mt-5 grid gap-4 md:grid-cols-2">
                {computeNodes.map((node) => {
                  const gpu = node.health?.gpu;
                  const metrics = node.health?.metrics;
                  const vramPct =
                    gpu && gpu.vram_total_mib > 0
                      ? Math.round((gpu.vram_used_mib / gpu.vram_total_mib) * 100)
                      : 0;

                  return (
                    <div
                      key={node.id}
                      className="rounded-2xl border border-black/8 bg-[#FDFBF8] p-5"
                    >
                      <div className="flex items-center justify-between">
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
                        <span className="rounded-full bg-black/[0.06] px-2.5 py-0.5 text-xs font-medium">
                          {node.online ? `${node.latency_ms} ms` : "Offline"}
                        </span>
                      </div>

                      {gpu && (
                        <div className="mt-4 space-y-2 text-xs">
                          <div className="flex items-center justify-between">
                            <span className="font-medium text-[#171826]">{gpu.device_name}</span>
                            <span className="text-neutral-500">
                              CUDA {gpu.cuda_version ?? "N/A"}
                            </span>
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
                              {node.health?.engines?.spektrafilm?.available
                                ? `v${node.health.engines.spektrafilm.version} ✓`
                                : "not installed"}
                            </span>
                          </div>
                        </div>
                      )}

                      {metrics && (
                        <div className="mt-4 grid grid-cols-2 gap-2 border-t border-black/6 pt-3 text-xs">
                          <div>
                            <div className="text-[11px] text-neutral-500">GPU Thumbnails</div>
                            <div className="font-semibold">
                              {metrics.thumbnails_rendered}{" "}
                              <span className="font-normal text-neutral-400">
                                (avg {metrics.avg_thumbnail_ms} ms)
                              </span>
                            </div>
                          </div>
                          <div>
                            <div className="text-[11px] text-neutral-500">Optical Film Renders</div>
                            <div className="font-semibold">
                              {metrics.darkroom_rendered}{" "}
                              <span className="font-normal text-neutral-400">
                                (avg {metrics.avg_darkroom_ms} ms)
                              </span>
                            </div>
                          </div>
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>

              {/* Add Endpoint Form */}
              <form
                onSubmit={handleAddComputeNode}
                className="mt-5 flex flex-wrap items-end gap-3 border-t border-black/6 pt-5"
              >
                <div>
                  <label className="block text-[11px] font-medium text-neutral-500">
                    Node Name
                  </label>
                  <input
                    value={newNodeName}
                    onChange={(e) => setNewNodeName(e.target.value)}
                    placeholder="lucaspc-rtx3080ti"
                    className="mt-1 rounded-lg border border-black/12 bg-white px-3 py-1.5 text-xs"
                  />
                </div>
                <div className="min-w-[260px] flex-1">
                  <label className="block text-[11px] font-medium text-neutral-500">
                    LAN / Cloud GPU Endpoint URL
                  </label>
                  <input
                    value={newNodeUrl}
                    onChange={(e) => setNewNodeUrl(e.target.value)}
                    placeholder="http://192.168.31.25:8120"
                    className="mt-1 w-full rounded-lg border border-black/12 bg-white px-3 py-1.5 font-mono text-xs"
                  />
                </div>
                <button
                  type="submit"
                  disabled={busyAction === "add-node"}
                  className="rounded-lg bg-[#171826] px-4 py-1.5 text-xs font-medium text-white hover:bg-neutral-800"
                >
                  + Connect GPU Endpoint
                </button>
              </form>
            </section>

            {/* Vaults Scanner Management */}
            <section className="rounded-2xl border border-black/8 bg-white p-6">
              <h2 className="text-base font-semibold">Vault Storage Roots</h2>
              <div className="mt-4 space-y-2.5">
                {vaults.map((v) => (
                  <div
                    key={v.id}
                    className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-black/6 bg-[#FDFBF8] px-4 py-3 text-xs"
                  >
                    <div>
                      <div className="font-semibold text-sm">{v.name}</div>
                      <div className="font-mono text-neutral-500">
                        {v.root_path ?? "Managed library (no external path)"}
                      </div>
                    </div>
                    {v.root_path && (
                      <button
                        disabled={busyAction === `scan-${v.id}`}
                        onClick={() => handleScanVault(v.id)}
                        className="rounded-lg border border-black/12 bg-white px-3 py-1.5 font-medium hover:bg-neutral-50"
                      >
                        {busyAction === `scan-${v.id}` ? "Scanning…" : "Rescan Folder"}
                      </button>
                    )}
                  </div>
                ))}
              </div>
            </section>

            {/* Registered Plugins */}
            <section className="rounded-2xl border border-black/8 bg-white p-6">
              <h2 className="text-base font-semibold">Registered Mora Plugins</h2>
              <div className="mt-4 grid gap-3 md:grid-cols-2">
                {plugins.map((p) => (
                  <div
                    key={p.id}
                    className="rounded-xl border border-black/6 bg-[#FDFBF8] p-4 text-xs"
                  >
                    <div className="flex items-center justify-between">
                      <span className="text-sm font-semibold">{p.name}</span>
                      <span className="rounded-full bg-[#4E60EC]/12 px-2 py-0.5 text-[11px] font-medium text-[#4E60EC]">
                        {p.license}
                      </span>
                    </div>
                    <div className="mt-1 font-mono text-[11px] text-neutral-500">
                      {p.id} · v{p.version}
                    </div>
                    <div className="mt-2 flex flex-wrap gap-1.5">
                      {p.capabilities.map((cap) => (
                        <span
                          key={cap}
                          className="rounded-md bg-black/[0.06] px-2 py-0.5 font-mono text-[10px]"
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
        )}

        {/* ==================== TAB 3: HUMAN REVIEW INBOX ==================== */}
        {tab === "reviews" && (
          <section className="rounded-2xl border border-black/8 bg-white p-6">
            <h2 className="text-base font-semibold">Human Review Inbox</h2>
            <p className="mt-1 text-xs text-neutral-500">
              VLM curators and external coding agents submit structured proposals here — never
              silent deletions or unapproved edits.
            </p>
            <div className="mt-5 space-y-3">
              {reviews.length === 0 ? (
                <p className="text-sm text-neutral-400">No proposals yet.</p>
              ) : (
                reviews.map((r) => (
                  <div
                    key={r.id}
                    className="flex flex-wrap items-center justify-between gap-4 rounded-xl border border-black/8 bg-[#FDFBF8] p-4"
                  >
                    <div className="space-y-1">
                      <div className="flex items-center gap-2">
                        <span className="text-sm font-semibold">{r.kind}</span>
                        <span
                          className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${
                            r.status === "pending"
                              ? "bg-[#FFA563]/25 text-[#9C4A0B]"
                              : r.status === "approved"
                                ? "bg-emerald-500/15 text-emerald-700"
                                : "bg-neutral-200 text-neutral-600"
                          }`}
                        >
                          {r.status}
                        </span>
                      </div>
                      <p className="text-xs text-neutral-600">{r.rationale}</p>
                      <div className="text-[11px] text-neutral-400">
                        {r.created_by_plugin_id}
                        {r.confidence !== null
                          ? ` · ${(r.confidence * 100).toFixed(0)}% confidence`
                          : ""}
                      </div>
                    </div>

                    {r.status === "pending" && (
                      <div className="flex items-center gap-2">
                        <button
                          onClick={() => handleResolveReview(r.id, false)}
                          className="rounded-lg border border-black/12 bg-white px-3 py-1.5 text-xs font-medium text-neutral-700 hover:bg-neutral-100"
                        >
                          Reject
                        </button>
                        <button
                          onClick={() => handleResolveReview(r.id, true)}
                          className="rounded-lg bg-[#4E60EC] px-3 py-1.5 text-xs font-medium text-white hover:bg-[#3f4fd6]"
                        >
                          Approve
                        </button>
                      </div>
                    )}
                  </div>
                ))
              )}
            </div>
          </section>
        )}
      </main>

      {/* ==================== LIGHTBOX + SPEKTRAFILM OPTICAL DARKROOM ==================== */}
      {activeAsset && (
        <div className="fixed inset-0 z-50 flex flex-col bg-[#0E1018] text-white lg:flex-row">
          {/* Main Photo Stage */}
          <div className="relative flex flex-1 flex-col">
            {/* Lightbox Top Bar */}
            <div className="flex flex-wrap items-center justify-between gap-2 border-b border-white/10 px-5 py-3 text-xs">
              <div className="flex items-center gap-3">
                <button
                  onClick={() => setActiveAsset(null)}
                  className="rounded-lg bg-white/10 px-3 py-1.5 font-medium hover:bg-white/20"
                >
                  ← Back
                </button>
                <div>
                  <div className="font-medium">{activeAsset.rel_path}</div>
                  <div className="text-[11px] text-white/50">
                    {[
                      activeAsset.camera_model,
                      activeAsset.exif?.lens,
                      activeAsset.exif?.focal_length,
                      activeAsset.exif?.aperture,
                      activeAsset.exif?.shutter,
                      activeAsset.exif?.iso ? `ISO ${activeAsset.exif.iso}` : null,
                    ]
                      .filter(Boolean)
                      .join(" · ") || `${activeAsset.width ?? ""}×${activeAsset.height ?? ""}`}
                  </div>
                </div>
              </div>

              <div className="flex items-center gap-2">
                {renderedPreviewUrl && (
                  <div className="flex rounded-lg bg-white/10 p-0.5 text-[11px]">
                    <button
                      onClick={() => setShowOriginal(true)}
                      className={`rounded-md px-2.5 py-1 ${
                        showOriginal ? "bg-white text-black font-medium" : "text-white/75"
                      }`}
                    >
                      Original
                    </button>
                    <button
                      onClick={() => setShowOriginal(false)}
                      className={`rounded-md px-2.5 py-1 ${
                        !showOriginal ? "bg-[#8266FA] text-white font-medium" : "text-white/75"
                      }`}
                    >
                      SpektraFilm
                    </button>
                  </div>
                )}

                <button
                  onClick={() => handleTrashOrRestore(activeAsset)}
                  className={`rounded-lg px-3 py-1.5 font-medium ${
                    activeAsset.trashed_at
                      ? "bg-emerald-500/20 text-emerald-300 hover:bg-emerald-500/30"
                      : "bg-[#FF6B63]/20 text-[#FF948E] hover:bg-[#FF6B63]/30"
                  }`}
                >
                  {activeAsset.trashed_at ? "Restore from Trash" : "Move to Shared Trash"}
                </button>
              </div>
            </div>

            {/* Image Canvas */}
            <div className="relative flex flex-1 items-center justify-center overflow-hidden p-4">
              <img
                src={
                  !showOriginal && renderedPreviewUrl
                    ? renderedPreviewUrl
                    : `/api/v1/assets/${activeAsset.id}/thumb?size=1440`
                }
                alt={activeAsset.rel_path}
                className="max-h-full max-w-full rounded-lg object-contain shadow-2xl"
              />
              {renderingFilm && (
                <div className="absolute inset-0 flex items-center justify-center bg-black/45 backdrop-blur-[2px]">
                  <div className="rounded-xl border border-white/15 bg-[#161926] px-5 py-3 text-xs font-medium">
                    Simulating 81-wavelength film emulsion on RTX 3080 Ti…
                  </div>
                </div>
              )}
              {renderMeta && !showOriginal && (
                <div className="absolute bottom-4 left-4 rounded-full border border-white/15 bg-black/70 px-3 py-1 text-[11px] text-white/85 backdrop-blur">
                  {renderMeta.device} · {renderMeta.ms} ms · {renderMeta.cache}
                </div>
              )}
            </div>
          </div>

          {/* Right Darkroom Plugin Sidebar (Driven dynamically by plugin.json ui_schema!) */}
          <aside className="flex w-full flex-col border-t border-white/10 bg-[#141724] lg:w-[360px] lg:border-l lg:border-t-0">
            <div className="border-b border-white/10 px-5 py-4">
              <div className="flex items-center justify-between">
                <h3 className="text-sm font-semibold">
                  {darkroomPlugin?.ui_schema?.title ?? "Optical Darkroom Plugin"}
                </h3>
                <span className="rounded-full bg-[#8266FA]/25 px-2 py-0.5 text-[10px] font-medium text-[#C9BCFF]">
                  {darkroomPlugin ? "Plugin Active" : "Offline"}
                </span>
              </div>
              <p className="mt-1 text-[11px] text-white/50">
                Powered by <code>andreavolpato/spektrafilm</code> on{" "}
                {onlineGpu?.health?.node_name ?? "GPU node"}
              </p>

              {/* 1-Click Quick Film Stock Presets */}
              <div className="mt-3 flex flex-wrap gap-1.5">
                {QUICK_FILM_LOOKS.map((look) => {
                  const active = darkroomParams.film_stock === look.stock;
                  return (
                    <button
                      key={look.label}
                      onClick={() => {
                        const next = {
                          ...darkroomParams,
                          film_stock: look.stock,
                          print_paper: look.paper,
                          exposure_ev: look.ev ?? 0.0,
                          halation_amount: look.halation ?? 1.0,
                        };
                        setDarkroomParams(next);
                        renderOpticalPreview(activeAsset, next);
                      }}
                      className={`rounded-lg px-2.5 py-1 text-[11px] font-medium transition ${
                        active
                          ? "bg-[#FFA563] text-[#171826]"
                          : "bg-white/8 text-white/80 hover:bg-white/15"
                      }`}
                    >
                      {look.label}
                    </button>
                  );
                })}
              </div>
            </div>

            {/* Dynamic Controls from Plugin ui_schema */}
            <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4">
              {(darkroomPlugin?.ui_schema?.controls ?? []).map((ctrl) => (
                <div key={ctrl.key} className="space-y-1.5">
                  <div className="flex items-center justify-between text-xs">
                    <label className="text-white/80">{ctrl.label}</label>
                    {ctrl.type === "slider" && (
                      <span className="font-mono text-[11px] text-[#FFA563]">
                        {String(darkroomParams[ctrl.key] ?? ctrl.default ?? 0)}
                      </span>
                    )}
                  </div>
                  {ctrl.type === "select" && (
                    <select
                      value={String(darkroomParams[ctrl.key] ?? ctrl.default ?? "")}
                      onChange={(e) =>
                        setDarkroomParams((prev) => ({ ...prev, [ctrl.key]: e.target.value }))
                      }
                      className="w-full rounded-lg border border-white/15 bg-[#0E1018] px-3 py-2 text-xs text-white"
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
                      value={Number(darkroomParams[ctrl.key] ?? ctrl.default ?? 0)}
                      onChange={(e) =>
                        setDarkroomParams((prev) => ({
                          ...prev,
                          [ctrl.key]: Number(e.target.value),
                        }))
                      }
                      className="w-full accent-[#8266FA]"
                    />
                  )}
                </div>
              ))}

              {/* Saved Non-Destructive Recipes */}
              {assetRecipes.length > 0 && (
                <div className="border-t border-white/10 pt-4">
                  <div className="text-[11px] font-medium uppercase tracking-wider text-white/45">
                    Saved Non-Destructive Recipes
                  </div>
                  <div className="mt-2 space-y-1.5">
                    {assetRecipes.map((rec) => (
                      <button
                        key={rec.id}
                        onClick={() => {
                          const p = rec.nodes[0]?.params;
                          if (p) {
                            setDarkroomParams(p);
                            renderOpticalPreview(activeAsset, p);
                          }
                        }}
                        className="block w-full rounded-lg bg-white/6 px-3 py-2 text-left text-xs hover:bg-white/12"
                      >
                        {rec.name}
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </div>

            {/* Action Footer */}
            <div className="space-y-2 border-t border-white/10 p-4">
              <button
                disabled={renderingFilm || !onlineGpu}
                onClick={() => renderOpticalPreview(activeAsset)}
                className="w-full rounded-xl bg-gradient-to-r from-[#FF6B63] via-[#8266FA] to-[#4E60EC] px-4 py-2.5 text-xs font-semibold text-white shadow-sm transition hover:opacity-95 disabled:opacity-40"
              >
                {renderingFilm ? "Rendering Spectral Emulsion…" : "Render Optical Film Preview"}
              </button>
              <button
                disabled={!darkroomPlugin}
                onClick={saveCurrentRecipe}
                className="w-full rounded-xl border border-white/15 bg-white/6 px-4 py-2 text-xs font-medium text-white/90 hover:bg-white/12 disabled:opacity-40"
              >
                Save Non-Destructive Recipe
              </button>
            </div>
          </aside>
        </div>
      )}
    </div>
  );
}
