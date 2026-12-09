import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Archive,
  Bot,
  Cpu,
  Heart,
  Image as ImageIcon,
  Images,
  Map as MapIcon,
  Search,
  Trash2,
  Users,
} from "lucide-react";
import {
  Album,
  Asset,
  ComputeNodeStatus,
  NavSection,
  PluginRecord,
  ReviewProposal,
  SharedLink,
  SystemStats,
  User,
  Vault,
  VisionIndexState,
} from "./types";
import { TimelineView } from "./components/TimelineView";
import { LightboxDarkroom } from "./components/LightboxDarkroom";
import { ExploreSearchView } from "./components/ExploreSearchView";
import { PeoplePetsView } from "./components/PeoplePetsView";
import { MapView } from "./components/MapView";
import { AlbumsView, PublicSharePage } from "./components/AlbumsView";
import { ReviewInboxView } from "./components/ReviewInboxView";
import { ComputePluginsView } from "./components/ComputePluginsView";

export function App() {
  // Handle standalone public share links `/share/<token>`
  const shareMatch = window.location.pathname.match(/^\/share\/([^/]+)/);
  if (shareMatch) {
    return <PublicSharePage token={shareMatch[1]} />;
  }

  const [section, setSection] = useState<NavSection>("photos");
  const [stats, setStats] = useState<SystemStats | null>(null);
  const [users, setUsers] = useState<User[]>([]);
  const [activeUserId, setActiveUserId] = useState<string>("");
  const [vaults, setVaults] = useState<Vault[]>([]);
  const [selectedVaultId, setSelectedVaultId] = useState<string>("all");
  const [assets, setAssets] = useState<Asset[]>([]);
  const [albums, setAlbums] = useState<Album[]>([]);
  const [sharedLinks, setSharedLinks] = useState<SharedLink[]>([]);
  const [plugins, setPlugins] = useState<PluginRecord[]>([]);
  const [computeNodes, setComputeNodes] = useState<ComputeNodeStatus[]>([]);
  const [reviews, setReviews] = useState<ReviewProposal[]>([]);
  const [visionState, setVisionState] = useState<VisionIndexState | null>(null);
  const [selectedEntityId, setSelectedEntityId] = useState<string | null>(null);
  const [quickSearch, setQuickSearch] = useState<string>("");
  const [exploreQuery, setExploreQuery] = useState<string>("");
  const [toast, setToast] = useState<string | null>(null);
  const [busyAction, setBusyAction] = useState<string | null>(null);

  // Lightbox state
  const [lightboxAsset, setLightboxAsset] = useState<Asset | null>(null);
  const [lightboxList, setLightboxList] = useState<Asset[]>([]);

  const darkroomPlugin = useMemo(
    () => plugins.find((p) => p.capabilities.includes("darkroom.pipeline")) ?? null,
    [plugins]
  );

  const onlineGpu = useMemo(
    () => computeNodes.find((n) => n.online) ?? null,
    [computeNodes]
  );

  const loadSectionAssets = useCallback(
    async (sec: NavSection, vaultFilter: string) => {
      const qs = new URLSearchParams();
      if (sec === "photos" && vaultFilter !== "all") qs.set("vault_id", vaultFilter);
      if (sec === "trash") qs.set("trashed", "true");
      if (sec === "favorites") qs.set("favorites", "true");
      if (sec === "archive") qs.set("archived", "true");
      if (["photos", "favorites", "archive", "trash"].includes(sec)) {
        const list: Asset[] = await fetch(`/api/v1/timeline?${qs.toString()}`).then((r) =>
          r.json()
        );
        setAssets(list);
      }
    },
    []
  );

  const refreshAll = useCallback(async () => {
    const [s, u, v, al, sh, p, c, r, vs] = await Promise.all([
      fetch("/api/v1/system/info").then((res) => res.json()),
      fetch("/api/v1/users").then((res) => res.json()),
      fetch("/api/v1/vaults").then((res) => res.json()),
      fetch("/api/v1/albums").then((res) => res.json()),
      fetch("/api/v1/share-links").then((res) => res.json()),
      fetch("/api/v1/plugins").then((res) => res.json()),
      fetch("/api/v1/compute/nodes").then((res) => res.json()),
      fetch("/api/v1/reviews").then((res) => res.json()),
      fetch("/api/v1/vision/status").then((res) => res.json()),
    ]);
    setStats(s);
    setUsers(u);
    setActiveUserId((prev) => prev || u[0]?.id || "");
    setVaults(v);
    setAlbums(al);
    setSharedLinks(sh);
    setPlugins(p);
    setComputeNodes(c);
    setReviews(r);
    setVisionState(vs);
    await loadSectionAssets(section, selectedVaultId);
  }, [loadSectionAssets, section, selectedVaultId]);

  useEffect(() => {
    refreshAll().catch(() => setToast("Cannot reach Mora Core API on :8080"));
  }, [refreshAll]);

  useEffect(() => {
    loadSectionAssets(section, selectedVaultId).catch(() => {});
  }, [section, selectedVaultId, loadSectionAssets]);

  // Poll vision progress cleanly while indexing is running
  useEffect(() => {
    if (!visionState?.running) return;
    const timer = setInterval(async () => {
      const vs: VisionIndexState = await fetch("/api/v1/vision/status").then((r) => r.json());
      setVisionState(vs);
      if (!vs.running) {
        clearInterval(timer);
        setToast(`GPU Vision indexing finished (${vs.completed}/${vs.total} photos)`);
        await refreshAll();
      }
    }, 1500);
    return () => clearInterval(timer);
  }, [visionState?.running, refreshAll]);

  async function startVisionIndex(force: boolean) {
    const res = await fetch(`/api/v1/vision/index?force=${force}`, { method: "POST" });
    if (res.ok) {
      const vs: VisionIndexState = await res.json();
      setVisionState(vs);
      if (vs.total === 0) {
        setToast("All photos are already indexed with Vision AI!");
      } else {
        setToast(`Started GPU Vision indexing for ${vs.total} photo(s) on RTX 3080 Ti`);
      }
    }
  }

  async function handleToggleFavorite(asset: Asset) {
    if (!activeUserId) return;
    const res = await fetch(`/api/v1/assets/${asset.id}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ actor_user_id: activeUserId, is_favorite: !asset.is_favorite }),
    });
    if (res.ok) {
      const updated: Asset = await res.json();
      setAssets((prev) => prev.map((a) => (a.id === updated.id ? updated : a)));
      await refreshAll();
    }
  }

  async function handleBatchAction(
    action: string,
    assetIds: string[],
    extra?: { album_id?: string; recipe_params?: Record<string, unknown> }
  ) {
    if (!activeUserId) return;
    const res = await fetch("/api/v1/assets/batch", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        actor_user_id: activeUserId,
        asset_ids: assetIds,
        action,
        ...extra,
      }),
    });
    if (res.ok) {
      const rep = await res.json();
      setToast(`Applied "${action}" to ${rep.affected} photo(s)`);
      await refreshAll();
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
      setToast(
        isTrashed
          ? `${actor} restored ${asset.rel_path} from Shared Trash`
          : `${actor} moved ${asset.rel_path} to Shared Trash`
      );
      setLightboxAsset(null);
      await refreshAll();
    } else {
      const err = await res.json().catch(() => ({ error: "Action forbidden" }));
      setToast(`Denied: ${err.error}`);
    }
  }

  async function handlePurgeAsset(asset: Asset) {
    if (!activeUserId) return;
    const res = await fetch(
      `/api/v1/assets/${asset.id}/purge?actor_user_id=${encodeURIComponent(activeUserId)}`,
      { method: "DELETE" }
    );
    if (res.ok) {
      setToast(`Permanently purged ${asset.rel_path} from Mora index`);
      await refreshAll();
    }
  }

  async function handleUploadFiles(files: FileList | File[]) {
    const targetVault =
      selectedVaultId !== "all"
        ? vaults.find((v) => v.id === selectedVaultId)
        : vaults.find((v) => v.kind === "shared") ?? vaults[0];
    if (!targetVault) return;

    setBusyAction("upload");
    try {
      const fd = new FormData();
      if (activeUserId) fd.append("actor_user_id", activeUserId);
      for (const f of Array.from(files)) {
        fd.append("file", f, f.name);
      }
      const res = await fetch(`/api/v1/vaults/${targetVault.id}/upload`, {
        method: "POST",
        body: fd,
      });
      if (res.ok) {
        const uploaded: Asset[] = await res.json();
        setToast(`Uploaded & AI-indexed ${uploaded.length} photo(s) into "${targetVault.name}"`);
        await refreshAll();
      } else {
        setToast("Upload failed");
      }
    } finally {
      setBusyAction(null);
    }
  }

  async function handleBenchmarkThumbs() {
    const targetVault =
      selectedVaultId !== "all"
        ? vaults.find((v) => v.id === selectedVaultId)
        : vaults.find((v) => v.root_path);
    if (!targetVault) return;
    setBusyAction("prewarm");
    try {
      const res = await fetch(`/api/v1/compute/prewarm/${targetVault.id}?size=480&force=true`, {
        method: "POST",
      });
      if (res.ok) {
        const rep = await res.json();
        setToast(
          `RTX 3080 Ti rendered ${rep.gpu_rendered}/${rep.total_assets} WebP thumbnails in ${rep.total_elapsed_ms} ms (${rep.cpu_fallback} CPU fallback)`
        );
        await refreshAll();
      }
    } finally {
      setBusyAction(null);
    }
  }

  const navItems: {
    id: NavSection;
    label: string;
    icon: React.ComponentType<{ className?: string }>;
    badge?: number;
    group: "library" | "system";
  }[] = [
    { id: "photos", label: "Photos", icon: ImageIcon, badge: stats?.active_assets, group: "library" },
    { id: "explore", label: "Explore & Search", icon: Search, group: "library" },
    { id: "people", label: "People & Pets", icon: Users, badge: stats?.entities, group: "library" },
    { id: "map", label: "Places Map", icon: MapIcon, badge: stats?.geotagged_assets, group: "library" },
    { id: "albums", label: "Albums & Shares", icon: Images, badge: stats?.albums, group: "library" },
    { id: "favorites", label: "Favorites", icon: Heart, badge: stats?.favorites_assets, group: "library" },
    { id: "archive", label: "Archive", icon: Archive, badge: stats?.archived_assets, group: "library" },
    { id: "trash", label: "Shared Trash", icon: Trash2, badge: stats?.trashed_assets, group: "library" },
    { id: "reviews", label: "Review Inbox", icon: Bot, badge: stats?.pending_reviews, group: "system" },
    { id: "compute", label: "GPU & Plugins", icon: Cpu, badge: stats?.plugins, group: "system" },
  ];

  return (
    <div className="flex min-h-screen bg-[#FDFBF8] text-[#171826]">
      {/* Immich-Style Sleek Left Sidebar */}
      <aside className="sticky top-0 hidden h-screen w-60 shrink-0 flex-col border-r border-black/8 bg-white/90 px-3 py-4 backdrop-blur md:flex">
        <div
          onClick={() => setSection("photos")}
          className="flex cursor-pointer items-center gap-2.5 px-2.5 pb-4"
        >
          <img src="/mora-icon.svg" alt="Mora" className="h-8 w-8 rounded-xl shadow-xs" />
          <div>
            <div className="text-sm font-semibold leading-tight tracking-tight">Mora Photos</div>
            <div className="text-[10px] text-neutral-400">
              v{stats?.version ?? "0.3.0"} · Co-Owned Library
            </div>
          </div>
        </div>

        <nav className="flex-1 space-y-5 overflow-y-auto px-1">
          <div className="space-y-0.5">
            {navItems
              .filter((i) => i.group === "library")
              .map((item) => {
                const Icon = item.icon;
                const active = section === item.id;
                return (
                  <button
                    key={item.id}
                    onClick={() => {
                      setSection(item.id);
                      if (item.id !== "people") setSelectedEntityId(null);
                    }}
                    className={`flex w-full items-center justify-between rounded-xl px-3 py-2 text-xs font-medium transition ${
                      active
                        ? "bg-[#4E60EC]/10 text-[#3B4AD4]"
                        : "text-neutral-600 hover:bg-black/[0.04] hover:text-[#171826]"
                    }`}
                  >
                    <span className="flex items-center gap-2.5">
                      <Icon className="h-4 w-4" />
                      {item.label}
                    </span>
                    {typeof item.badge === "number" && item.badge > 0 && (
                      <span
                        className={`rounded-full px-1.5 py-0.5 text-[10px] ${
                          active ? "bg-[#4E60EC]/15 text-[#3B4AD4]" : "text-neutral-400"
                        }`}
                      >
                        {item.badge}
                      </span>
                    )}
                  </button>
                );
              })}
          </div>

          <div className="border-t border-black/6 pt-4">
            <div className="px-3 pb-1.5 text-[10px] font-semibold uppercase tracking-wider text-neutral-400">
              AI &amp; Engine
            </div>
            <div className="space-y-0.5">
              {navItems
                .filter((i) => i.group === "system")
                .map((item) => {
                  const Icon = item.icon;
                  const active = section === item.id;
                  return (
                    <button
                      key={item.id}
                      onClick={() => setSection(item.id)}
                      className={`flex w-full items-center justify-between rounded-xl px-3 py-2 text-xs font-medium transition ${
                        active
                          ? "bg-[#8266FA]/12 text-[#5D3FD3]"
                          : "text-neutral-600 hover:bg-black/[0.04] hover:text-[#171826]"
                      }`}
                    >
                      <span className="flex items-center gap-2.5">
                        <Icon className="h-4 w-4" />
                        {item.label}
                      </span>
                      {typeof item.badge === "number" && item.badge > 0 && (
                        <span className="rounded-full bg-[#FFA563]/20 px-1.5 py-0.5 text-[10px] font-semibold text-[#9C4A0B]">
                          {item.badge}
                        </span>
                      )}
                    </button>
                  );
                })}
            </div>
          </div>
        </nav>

        {/* Bottom Live Storage & AI Progress Footer */}
        <div className="mt-3 rounded-2xl border border-black/6 bg-[#FDFBF8] p-3 text-[11px]">
          <div className="flex items-center justify-between text-neutral-500">
            <span>AI Indexed</span>
            <span className="font-semibold text-[#171826]">
              {stats?.indexed_assets ?? 0} / {(stats?.active_assets ?? 0) + (stats?.archived_assets ?? 0)}
            </span>
          </div>
          <div className="mt-1.5 h-1.5 w-full overflow-hidden rounded-full bg-black/8">
            <div
              className="h-full rounded-full bg-gradient-to-r from-[#FF6B63] via-[#8266FA] to-[#4E60EC]"
              style={{
                width: `${
                  stats && stats.active_assets > 0
                    ? Math.min(100, Math.round((stats.indexed_assets / stats.active_assets) * 100))
                    : 0
                }%`,
              }}
            />
          </div>
          {visionState?.running && (
            <div className="mt-1.5 text-[10px] font-medium text-[#5D3FD3]">
              Indexing {visionState.completed}/{visionState.total} on RTX 3080 Ti…
            </div>
          )}
        </div>
      </aside>

      {/* Main Content Area */}
      <div className="flex min-w-0 flex-1 flex-col">
        {/* Global Top Header (Search + Live GPU Pill + Household Member Switcher) */}
        <header className="sticky top-0 z-30 flex flex-wrap items-center justify-between gap-3 border-b border-black/8 bg-[#FDFBF8]/90 px-5 py-3 backdrop-blur-md">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              setExploreQuery(quickSearch);
              setSection("explore");
            }}
            className="flex min-w-[220px] max-w-md flex-1 items-center gap-2 rounded-xl border border-black/10 bg-white px-3 py-1.5 text-xs focus-within:border-[#8266FA]"
          >
            <Search className="h-3.5 w-3.5 text-neutral-400" />
            <input
              value={quickSearch}
              onChange={(e) => setQuickSearch(e.target.value)}
              placeholder='Search your photos ("雪地教堂", "cat", "AFURI", "Leica Q3")…'
              className="w-full bg-transparent outline-none"
            />
          </form>

          <div className="flex flex-wrap items-center gap-2">
            <button
              onClick={() => setSection("compute")}
              className={`inline-flex items-center gap-2 rounded-full border px-3 py-1 text-xs font-medium ${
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
                : "CPU Fallback"}
            </button>

            {users.length > 0 && (
              <select
                value={activeUserId}
                onChange={(e) => setActiveUserId(e.target.value)}
                className="rounded-xl border border-black/10 bg-white px-3 py-1.5 text-xs font-medium text-[#171826]"
              >
                {users.map((u) => (
                  <option key={u.id} value={u.id}>
                    {u.display_name}
                  </option>
                ))}
              </select>
            )}
          </div>
        </header>

        {/* Mobile Nav Strip */}
        <div className="flex gap-1 overflow-x-auto border-b border-black/6 bg-white px-4 py-2 text-xs md:hidden">
          {navItems.map((i) => (
            <button
              key={i.id}
              onClick={() => setSection(i.id)}
              className={`shrink-0 rounded-lg px-2.5 py-1 font-medium ${
                section === i.id ? "bg-[#171826] text-white" : "text-neutral-600"
              }`}
            >
              {i.label}
            </button>
          ))}
        </div>

        {/* Toast Notification */}
        {toast && (
          <div className="px-6 pt-4">
            <div className="flex items-center justify-between rounded-xl border border-[#8266FA]/30 bg-[#8266FA]/8 px-4 py-2.5 text-xs text-[#312186]">
              <span>{toast}</span>
              <button onClick={() => setToast(null)} className="ml-4 font-semibold opacity-70">
                ✕
              </button>
            </div>
          </div>
        )}

        {/* Active View */}
        <main className="mx-auto w-full max-w-7xl flex-1 px-6 py-6">
          {section === "photos" && (
            <TimelineView
              title="Photos"
              subtitle="Unified household & personal timeline — click any photo to enter the SpektraFilm Optical Darkroom"
              assets={assets}
              vaults={vaults}
              albums={albums}
              selectedVaultId={selectedVaultId}
              onSelectVault={setSelectedVaultId}
              showVaultBar
              onOpenAsset={(a, list) => {
                setLightboxAsset(a);
                setLightboxList(list);
              }}
              onToggleFavorite={handleToggleFavorite}
              onBatchAction={handleBatchAction}
              onUploadFiles={handleUploadFiles}
              onBenchmarkThumbs={handleBenchmarkThumbs}
              busyAction={busyAction}
            />
          )}

          {section === "favorites" && (
            <TimelineView
              title="Favorites"
              subtitle="Photos starred by household members"
              assets={assets}
              vaults={vaults}
              albums={albums}
              onOpenAsset={(a, list) => {
                setLightboxAsset(a);
                setLightboxList(list);
              }}
              onToggleFavorite={handleToggleFavorite}
              onBatchAction={handleBatchAction}
            />
          )}

          {section === "archive" && (
            <TimelineView
              title="Archive"
              subtitle="Hidden from the main timeline without deleting"
              assets={assets}
              vaults={vaults}
              albums={albums}
              isArchiveView
              onOpenAsset={(a, list) => {
                setLightboxAsset(a);
                setLightboxList(list);
              }}
              onToggleFavorite={handleToggleFavorite}
              onBatchAction={handleBatchAction}
            />
          )}

          {section === "trash" && (
            <TimelineView
              title="Shared Trash"
              subtitle="Co-owned recovery bin — any Owner or Co-Admin can restore or permanently purge"
              assets={assets}
              vaults={vaults}
              albums={albums}
              isTrashView
              onOpenAsset={(a, list) => {
                setLightboxAsset(a);
                setLightboxList(list);
              }}
              onToggleFavorite={handleToggleFavorite}
              onBatchAction={handleBatchAction}
              onPurgeAsset={handlePurgeAsset}
            />
          )}

          {section === "explore" && (
            <ExploreSearchView
              initialQuery={exploreQuery}
              onOpenAsset={(a, list) => {
                setLightboxAsset(a);
                setLightboxList(list);
              }}
            />
          )}

          {section === "people" && (
            <PeoplePetsView
              selectedEntityId={selectedEntityId}
              onSelectEntityId={setSelectedEntityId}
              onOpenAsset={(a, list) => {
                setLightboxAsset(a);
                setLightboxList(list);
              }}
              onToast={setToast}
            />
          )}

          {section === "map" && (
            <MapView
              onOpenAsset={(a, list) => {
                setLightboxAsset(a);
                setLightboxList(list);
              }}
            />
          )}

          {section === "albums" && (
            <AlbumsView
              albums={albums}
              sharedLinks={sharedLinks}
              activeUserId={activeUserId}
              onRefresh={refreshAll}
              onOpenAsset={(a, list) => {
                setLightboxAsset(a);
                setLightboxList(list);
              }}
              onToast={setToast}
            />
          )}

          {section === "reviews" && (
            <ReviewInboxView
              reviews={reviews}
              activeUserId={activeUserId}
              onRefresh={refreshAll}
              onToast={setToast}
            />
          )}

          {section === "compute" && (
            <ComputePluginsView
              computeNodes={computeNodes}
              plugins={plugins}
              vaults={vaults}
              visionState={visionState}
              activeUserId={activeUserId}
              onRefresh={refreshAll}
              onStartVisionIndex={startVisionIndex}
              onToast={setToast}
            />
          )}
        </main>
      </div>

      {/* Full-Screen Studio Lightbox & SpektraFilm Optical Darkroom */}
      {lightboxAsset && (
        <LightboxDarkroom
          asset={lightboxAsset}
          assetList={lightboxList}
          albums={albums}
          activeUserId={activeUserId}
          darkroomPlugin={darkroomPlugin}
          onlineGpu={onlineGpu}
          onClose={() => setLightboxAsset(null)}
          onSelectAsset={(next) => setLightboxAsset(next)}
          onAssetUpdated={(updated) => {
            setLightboxAsset(updated);
            setAssets((prev) => prev.map((a) => (a.id === updated.id ? updated : a)));
            setLightboxList((prev) => prev.map((a) => (a.id === updated.id ? updated : a)));
            refreshAll().catch(() => {});
          }}
          onTrashOrRestore={handleTrashOrRestore}
          onJumpToEntity={(entityId) => {
            setSelectedEntityId(entityId);
            setSection("people");
          }}
          onToast={setToast}
        />
      )}
    </div>
  );
}
