import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  ClipboardPaste,
  Command,
  Compass,
  Download,
  Eye,
  EyeOff,
  FolderPlus,
  Heart,
  Image as ImageIcon,
  Images,
  Inbox,
  LogOut,
  Map as MapIcon,
  Search,
  Settings,
  Trash2,
  Upload,
  Users,
  X,
} from "lucide-react";
import {
  Album,
  Asset,
  AuthStatus,
  ComputeNodeStatus,
  NavSection,
  PluginRecord,
  ReviewProposal,
  SharedLink,
  SystemStats,
  TimelineItem,
  User,
  Vault,
  VisionIndexState,
} from "./types";
import { api, ApiError, downloadAssets, isMac, isTyping } from "./api";
import { useI18n } from "./i18n";
import {
  DarkroomCatalog,
  DeepLink,
  extractRecipe,
  initialCatalog,
  loadCatalog,
  readDeepLink,
  recipeClipboard,
  recipeOfStack,
  useRecipeClipboard,
} from "./darkroom";
import { VirtualTimeline } from "./components/VirtualTimeline";
import { LightboxDarkroom } from "./components/LightboxDarkroom";
import { ExploreSearchView } from "./components/ExploreSearchView";
import { PeoplePetsView } from "./components/PeoplePetsView";
import { MapView } from "./components/MapView";
import { AlbumsView, PublicSharePage } from "./components/AlbumsView";
import { ReviewInboxView } from "./components/ReviewInboxView";
import { ComputePluginsView } from "./components/ComputePluginsView";
import { TrashView } from "./components/TrashView";
import { IndexingPill } from "./components/IndexingPill";
import { RollOfFilm } from "./components/RollOfFilm";
import { InviteScreen, LoginScreen, SetupScreen, ThemeLangDock } from "./components/AuthScreens";
import { CommandAssistant } from "./components/CommandAssistant";
import { CurateWithAI } from "./components/CurateWithAI";

export function App() {
  const share = window.location.pathname.match(/^\/share\/([^/]+)/);
  if (share) return <PublicSharePage token={share[1]} />;
  return <AuthGate />;
}

/* ------------------------------------------------------------------ auth gate */

function AuthGate() {
  const invite = window.location.pathname.match(/^\/invite\/([^/]+)/);
  const [status, setStatus] = useState<AuthStatus | null>(null);

  const refresh = useCallback(() => {
    api<AuthStatus>("/auth/status")
      .then(setStatus)
      .catch(() => setStatus({ setup_needed: false, authenticated: false, user: null, auth_disabled: true }));
  }, []);

  useEffect(refresh, [refresh]);

  if (invite && !status?.authenticated) return <InviteScreen token={invite[1]} onDone={refresh} />;
  if (!status) return <div className="h-full bg-canvas" />;
  if (status.auth_disabled || status.authenticated) return <Library auth={status} onAuthChanged={refresh} />;
  if (status.setup_needed) return <SetupScreen onDone={refresh} />;
  return <LoginScreen onDone={refresh} />;
}

/* ------------------------------------------------------------------ library */

type Toast = { id: number; text: string };
type Undo = { ids: string[]; count: number; until: number };
const TIMELINE_SECTIONS: NavSection[] = ["photos", "favorites", "archive"];

function Library({ auth, onAuthChanged }: { auth: AuthStatus; onAuthChanged: () => void }) {
  const { tr, locale } = useI18n();
  const [section, setSection] = useState<NavSection>("photos");
  const [stats, setStats] = useState<SystemStats | null>(null);
  const [users, setUsers] = useState<User[]>([]);
  const [switchUserId, setSwitchUserId] = useState("");
  const [vaults, setVaults] = useState<Vault[]>([]);
  const [selectedVaultId, setSelectedVaultId] = useState("all");
  const [items, setItems] = useState<TimelineItem[]>([]);
  const [loadingItems, setLoadingItems] = useState(false);
  const [trip, setTrip] = useState<string | null>(null);
  const [albums, setAlbums] = useState<Album[]>([]);
  const [sharedLinks, setSharedLinks] = useState<SharedLink[]>([]);
  const [plugins, setPlugins] = useState<PluginRecord[]>([]);
  const [computeNodes, setComputeNodes] = useState<ComputeNodeStatus[]>([]);
  const [reviews, setReviews] = useState<ReviewProposal[]>([]);
  const [vision, setVision] = useState<VisionIndexState | null>(null);
  const [catalog, setCatalog] = useState<DarkroomCatalog>(() => initialCatalog());
  const [selectedEntityId, setSelectedEntityId] = useState<string | null>(null);
  const [quickSearch, setQuickSearch] = useState("");
  const [exploreQuery, setExploreQuery] = useState("");
  const [toast, setToast] = useState<Toast | null>(null);
  const [undo, setUndo] = useState<Undo | null>(null);
  const [lightbox, setLightbox] = useState<{ ids: string[]; index: number; nonce: number; deepLink?: DeepLink } | null>(null);
  const [assistantOpen, setAssistantOpen] = useState(false);
  const [selection, setSelection] = useState<TimelineItem[]>([]);
  const deepLinkRef = useRef<DeepLink | null>(readDeepLink());
  const readOnly = !!auth.read_only_demo;
  const [trashKey, setTrashKey] = useState(0);
  const [uploading, setUploading] = useState(false);
  const clip = useRecipeClipboard();
  const uploadRef = useRef<HTMLInputElement | null>(null);

  const me = auth.user;
  const activeUserId = auth.auth_disabled ? switchUserId || me?.id || users[0]?.id || "" : me?.id ?? "";
  const notify = useCallback((text: string) => setToast({ id: Date.now(), text }), []);

  const darkroomPlugin = useMemo(() => plugins.find((p) => p.capabilities.includes("darkroom.pipeline")) ?? null, [plugins]);
  const onlineGpu = useMemo(() => computeNodes.find((n) => n.online) ?? null, [computeNodes]);

  /* ---------------- data */
  const handleError = useCallback(
    (e: unknown) => {
      if (e instanceof ApiError && e.status === 401) onAuthChanged();
      else notify(tr(`无法连接 Mora Core：${(e as Error).message}`, `Cannot reach Mora Core: ${(e as Error).message}`));
    },
    [notify, onAuthChanged, tr]
  );

  const refreshStats = useCallback(() => {
    api<SystemStats>("/system/info").then(setStats).catch(() => {});
  }, []);

  const refreshAll = useCallback(async () => {
    try {
      const [s, u, v, al, sh, p, c, r, vs] = await Promise.all([
        api<SystemStats>("/system/info"),
        api<User[]>("/users"),
        api<Vault[]>("/vaults"),
        api<Album[]>("/albums"),
        api<SharedLink[]>("/share-links"),
        api<PluginRecord[]>("/plugins"),
        api<ComputeNodeStatus[]>("/compute/nodes"),
        api<ReviewProposal[]>("/reviews"),
        api<VisionIndexState>("/vision/status"),
      ]);
      setStats(s);
      setUsers(u);
      setVaults(v);
      setAlbums(al);
      setSharedLinks(sh);
      setPlugins(p);
      setComputeNodes(c);
      setReviews(r);
      setVision(vs);
    } catch (e) {
      handleError(e);
    }
  }, [handleError]);

  useEffect(() => {
    refreshAll();
  }, [refreshAll]);

  const loadTimeline = useCallback(async () => {
    if (!TIMELINE_SECTIONS.includes(section) || vaults.length === 0) return;
    const filter = section === "favorites" ? "favorites" : section === "archive" ? "archived" : "all";
    const targets = selectedVaultId === "all" ? vaults : vaults.filter((v) => v.id === selectedVaultId);
    setLoadingItems(true);
    try {
      const lists = await Promise.all(
        targets.map((v) => api<TimelineItem[]>(`/vaults/${v.id}/timeline?filter=${filter}`).then((l) => l.map((it) => ({ ...it, vault_id: v.id }))))
      );
      const merged = lists.flat();
      if (lists.length > 1) merged.sort((a, b) => (a.captured_at < b.captured_at ? 1 : a.captured_at > b.captured_at ? -1 : 0));
      setItems(merged);
    } catch (e) {
      handleError(e);
    } finally {
      setLoadingItems(false);
    }
  }, [section, selectedVaultId, vaults, handleError]);

  useEffect(() => {
    loadTimeline();
  }, [loadTimeline]);

  const refreshCatalog = useCallback(() => {
    loadCatalog(darkroomPlugin, onlineGpu).then(setCatalog);
  }, [darkroomPlugin, onlineGpu]);

  useEffect(refreshCatalog, [refreshCatalog]);

  // Vision progress: poll only while something is happening
  const indexing = !!vision && (vision.running || !!vision.paused || !!vision.priority_queue);
  useEffect(() => {
    if (!indexing) return;
    const t = setInterval(() => {
      api<VisionIndexState>("/vision/status")
        .then((vs) => {
          setVision(vs);
          if (!vs.running && !vs.paused && !vs.priority_queue) refreshStats();
        })
        .catch(() => {});
    }, 2000);
    return () => clearInterval(t);
  }, [indexing, refreshStats]);

  // Toast lifetimes
  useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), 4500);
    return () => clearTimeout(t);
  }, [toast]);
  useEffect(() => {
    if (!undo) return;
    const t = setTimeout(() => setUndo(null), undo.until - Date.now());
    return () => clearTimeout(t);
  }, [undo]);

  /* ---------------- zero-friction shared trash + ⌘Z */
  const trash = useCallback(
    async (targets: { id: string; stack_id: string }[], scope: "stack" | "layer" = "stack") => {
      const ids = new Set(targets.map((t) => t.id));
      const stacks = new Set(targets.map((t) => t.stack_id));
      setItems((prev) => prev.filter((i) => (scope === "stack" ? !stacks.has(i.stack_id) : !ids.has(i.id))));
      const results = await Promise.all(
        targets.map((t) =>
          api<{ trashed: string[] }>(`/assets/${t.id}?scope=${scope}`, { method: "DELETE" }).catch((e: Error) => ({ trashed: [] as string[], error: e.message }))
        )
      );
      const trashed = results.flatMap((r) => r.trashed);
      const failed = results.find((r) => "error" in r) as { error: string } | undefined;
      if (failed) {
        notify(tr(`部分照片无法删除：${failed.error}`, `Some photos couldn't be deleted: ${failed.error}`));
        loadTimeline();
      }
      if (scope === "layer") loadTimeline();
      if (trashed.length) {
        setUndo({ ids: trashed, count: targets.length, until: Date.now() + 10_000 });
        setTrashKey((k) => k + 1);
        refreshStats();
      }
      return trashed;
    },
    [notify, loadTimeline, refreshStats, tr]
  );

  const doUndo = useCallback(async () => {
    if (!undo) return;
    setUndo(null);
    try {
      const r = await api<{ count: number }>("/trash/restore", { body: { asset_ids: undo.ids, scope: "layer" } });
      notify(tr(`已撤销 · 恢复 ${r.count} 个文件`, `Undone · restored ${r.count} file(s)`));
      loadTimeline();
      setTrashKey((k) => k + 1);
      refreshStats();
    } catch (e) {
      notify(tr(`撤销失败：${(e as Error).message}`, `Undo failed: ${(e as Error).message}`));
    }
  }, [undo, notify, loadTimeline, refreshStats, tr]);

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (isTyping(e)) return;
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && e.key.toLowerCase() === "z" && undo) {
        e.preventDefault();
        doUndo();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [undo, doUndo]);

  // ⌘K / Ctrl+K: the command bar, from anywhere (even inside a text field).
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setAssistantOpen((v) => !v);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Read-only public demo: `.mora-mutate` controls disappear everywhere (see index.css).
  useEffect(() => {
    if (!readOnly) return;
    document.documentElement.dataset.demo = "";
    return () => {
      delete document.documentElement.dataset.demo;
    };
  }, [readOnly]);

  // `?stock=` / `#recipe=` deep link: open the darkroom once, on the linked photo or the first photo.
  useEffect(() => {
    const link = deepLinkRef.current;
    if (!link) return;
    const photo = link.photo ?? items.find((i) => i.media_type === "image")?.id;
    if (!photo) return;
    deepLinkRef.current = null;
    setLightbox({ ids: [photo], index: 0, nonce: 0, deepLink: link });
  }, [items]);

  /* ---------------- grid actions */
  async function toggleFavorite(it: TimelineItem) {
    const next = !it.is_favorite;
    setItems((prev) =>
      section === "favorites" && !next ? prev.filter((i) => i.id !== it.id) : prev.map((i) => (i.id === it.id ? { ...i, is_favorite: next } : i))
    );
    await api(`/assets/${it.id}`, { method: "PATCH", body: { actor_user_id: activeUserId, is_favorite: next } }).catch(handleError);
  }

  async function batch(action: string, ids: string[], extra: Record<string, unknown> = {}) {
    try {
      const r = await api<{ affected: number }>("/assets/batch", { body: { actor_user_id: activeUserId, asset_ids: ids, action, ...extra } });
      return r.affected;
    } catch (e) {
      notify((e as Error).message);
      return 0;
    }
  }

  async function applyRecipe(targets: TimelineItem[], stages: unknown[], label: string) {
    const n = await batch("apply_recipe", targets.map((t) => t.id), { stages, create_virtual_copy: true, name: label });
    if (n) {
      notify(tr(`已将「${label}」应用到 ${n} 张照片 · 生成虚拟副本`, `Applied “${label}” to ${n} photo(s) as Virtual Copies`));
      loadTimeline();
    }
  }

  async function copyRecipe(it: TimelineItem) {
    const r = await recipeOfStack(it.stack_id).catch(() => null);
    if (!r) return notify(tr("这张照片还没有胶片配方", "This photo has no film recipe yet"));
    recipeClipboard.set(r.stages, r.name);
    notify(tr(`已复制配方「${r.name}」· 选中照片按 ⌘V 粘贴`, `Copied recipe “${r.name}” · select photos and press ⌘V`));
  }

  function pasteRecipe(targets: TimelineItem[]) {
    const c = recipeClipboard.get();
    if (!c) return notify(tr("先选中一张有配方的照片按 ⌘C", "First select a photo with a recipe and press ⌘C"));
    applyRecipe(targets, c.stages, c.label);
  }

  async function stealRecipe(file: File, targets: TimelineItem[]) {
    try {
      const stages = await extractRecipe(file);
      await applyRecipe(targets, stages, tr(`来自 ${file.name.replace(/\.[^.]+$/, "")}`, `From ${file.name.replace(/\.[^.]+$/, "")}`));
    } catch (e) {
      notify(tr(`${file.name} 里没有 Mora 配方：${(e as Error).message}`, `No Mora recipe in ${file.name}: ${(e as Error).message}`));
    }
  }

  async function upload(files: File[]) {
    const target = selectedVaultId !== "all" ? vaults.find((v) => v.id === selectedVaultId) : vaults.find((v) => v.kind === "shared") ?? vaults[0];
    if (!target || !files.length) return;
    setUploading(true);
    try {
      const fd = new FormData();
      if (activeUserId) fd.append("actor_user_id", activeUserId);
      files.forEach((f) => fd.append("file", f, f.name));
      const up = await api<Asset[]>(`/vaults/${target.id}/upload`, { method: "POST", body: fd });
      notify(tr(`已上传 ${up.length} 个文件到「${target.name}」`, `Uploaded ${up.length} file(s) into “${target.name}”`));
      loadTimeline();
      refreshStats();
    } catch (e) {
      notify(tr(`上传失败：${(e as Error).message}`, `Upload failed: ${(e as Error).message}`));
    } finally {
      setUploading(false);
    }
  }

  function openTrip(t: string) {
    setTrip(t);
    api<{ status: VisionIndexState }>("/vision/prioritize", { body: { trip_folder: t } })
      .then((r) => r.status && setVision(r.status))
      .catch(() => {});
  }

  const isHiddenView = section === "archive";

  function downloadItems(list: TimelineItem[]) {
    if (!list.length) return;
    downloadAssets(list);
    notify(
      list.length === 1
        ? tr(`正在下载「${list[0].original_filename}」`, `Downloading “${list[0].original_filename}”`)
        : tr(`正在下载 ${list.length} 个原文件`, `Downloading ${list.length} originals`)
    );
  }

  /** Hide from the timeline = archive the stack cover; in the Hidden view the same action restores. */
  async function setHidden(list: TimelineItem[], hide: boolean) {
    const ids = new Set(list.map((i) => i.id));
    setItems((prev) => prev.filter((i) => !ids.has(i.id)));
    const n = await batch(hide ? "archive" : "unarchive", [...ids]);
    if (n)
      notify(
        hide
          ? tr(`已从时间线隐藏 ${n} 张，可在侧边栏「已隐藏」找回`, `Hid ${n} from the timeline — find them in Hidden`)
          : tr(`已恢复 ${n} 张到时间线`, `Restored ${n} to the timeline`)
      );
    loadTimeline();
    refreshStats();
  }

  const openAssets = (a: Asset, list: Asset[]) =>
    setLightbox({ ids: list.map((x) => x.id), index: Math.max(0, list.findIndex((x) => x.id === a.id)), nonce: 0 });

  const visibleItems = useMemo(() => (trip ? items.filter((i) => i.trip_folder === trip) : items), [items, trip]);

  /* ---------------- nav */
  const nav: { id: NavSection; label: string; icon: typeof ImageIcon; badge?: number; warm?: boolean; group: "primary" | "secondary" }[] = [
    { id: "photos", label: tr("照片", "Photos"), icon: ImageIcon, badge: stats?.active_assets, group: "primary" },
    { id: "albums", label: tr("相册", "Albums"), icon: Images, badge: stats?.albums, group: "primary" },
    { id: "people", label: tr("人物与宠物", "People & Pets"), icon: Users, badge: stats?.entities, group: "primary" },
    { id: "explore", label: tr("探索", "Explore"), icon: Compass, group: "primary" },
    { id: "map", label: tr("地图", "Map"), icon: MapIcon, badge: stats?.geotagged_assets, group: "primary" },
    { id: "favorites", label: tr("收藏", "Favorites"), icon: Heart, badge: stats?.favorites_assets, group: "primary" },
    { id: "reviews", label: tr("审片箱", "Review Inbox"), icon: Inbox, badge: stats?.pending_reviews, warm: true, group: "secondary" },
    { id: "archive", label: tr("已隐藏", "Hidden"), icon: EyeOff, badge: stats?.archived_assets, group: "secondary" },
    { id: "trash", label: tr("回收站", "Trash"), icon: Trash2, badge: stats?.trashed_assets, group: "secondary" },
  ];

  function go(s: NavSection) {
    setSection(s);
    setTrip(null);
    if (s !== "people") setSelectedEntityId(null);
  }

  const isTimeline = TIMELINE_SECTIONS.includes(section);
  const sectionTitle = section === "favorites" ? tr("收藏", "Favorites") : section === "archive" ? tr("已隐藏", "Hidden") : tr("照片", "Photos");

  const timelineHeader = (
    <div className="space-y-3 pb-3">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div className="flex items-center gap-3">
          {trip && (
            <button onClick={() => setTrip(null)} className="rounded-xl border border-hairline bg-surface p-2 text-ink-2 hover:bg-hover hover:text-ink" title={tr("返回时间线", "Back to timeline")}>
              <ArrowLeft className="h-3.5 w-3.5" />
            </button>
          )}
          <div>
            <h1 className="text-xl font-semibold tracking-tight text-ink">{trip ?? sectionTitle}</h1>
            <p className="mt-0.5 text-xs text-ink-2">
              {loadingItems && !items.length
                ? tr("正在加载…", "Loading…")
                : tr(`${visibleItems.length.toLocaleString(locale)} 张`, `${visibleItems.length.toLocaleString(locale)} ${visibleItems.length === 1 ? "photo" : "photos"}`)}
              {isHiddenView && !trip && <span className="ml-2 text-ink-3">{tr("· 不会出现在时间线中", "· kept off the timeline")}</span>}
              {clip && <span className="ml-2 rounded-full bg-warm/15 px-2 py-0.5 text-[10.5px] text-warm">{tr("配方剪贴板", "Recipe clipboard")} · {clip.label}</span>}
            </p>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {trip && (
            <CurateWithAI
              scope={(() => {
                const vault_id = visibleItems[0]?.vault_id ?? (selectedVaultId !== "all" ? selectedVaultId : vaults[0]?.id);
                return vault_id ? { vault_id, trip_folder: trip } : null;
              })()}
              onToast={notify}
              onOpenInbox={() => go("reviews")}
              onOpenSettings={() => go("compute")}
            />
          )}
          {trip && (
            <RollOfFilm
              target={{ trip_folder: trip, vault_id: selectedVaultId !== "all" ? selectedVaultId : undefined }}
              title={trip}
              catalog={catalog}
              onToast={notify}
              onDone={loadTimeline}
            />
          )}
          {section === "photos" && !trip && (
            <>
              <input
                ref={uploadRef}
                type="file"
                multiple
                accept="image/*,video/*,.dng,.cr3,.nef,.arw,.raf,.rw2"
                className="hidden"
                onChange={(e) => {
                  upload(Array.from(e.target.files ?? []));
                  e.target.value = "";
                }}
              />
              <button
                disabled={uploading}
                onClick={() => uploadRef.current?.click()}
                className="mora-mutate inline-flex items-center gap-1.5 rounded-xl bg-ink px-3.5 py-2 text-xs font-medium text-canvas transition hover:opacity-90 disabled:opacity-50"
              >
                <Upload className="h-3.5 w-3.5" />
                {uploading ? tr("正在上传…", "Uploading…") : tr("上传", "Upload")}
              </button>
            </>
          )}
        </div>
      </div>
      {section === "photos" && !trip && vaults.length > 1 && (
        <div className="flex flex-wrap gap-1.5">
          {[{ id: "all", name: tr("全部", "Everything"), kind: "" } as const, ...vaults].map((v) => (
            <button
              key={v.id}
              onClick={() => setSelectedVaultId(v.id)}
              className={`rounded-full px-3 py-1 text-xs font-medium transition ${
                selectedVaultId === v.id ? "bg-ink text-canvas" : "border border-hairline bg-surface text-ink-2 hover:bg-hover hover:text-ink"
              }`}
            >
              {v.name}
              {v.kind === "shared" && <span className="ml-1 opacity-60">· {tr("共享", "shared")}</span>}
            </button>
          ))}
        </div>
      )}
    </div>
  );

  const navButton = (n: (typeof nav)[number]) => {
    const Icon = n.icon;
    const on = section === n.id;
    return (
      <button
        key={n.id}
        onClick={() => go(n.id)}
        className={`flex w-full items-center justify-between rounded-xl px-3 py-2 text-[12.5px] font-medium transition ${
          on ? "bg-accent-soft text-accent" : "text-ink-2 hover:bg-hover hover:text-ink"
        }`}
      >
        <span className="flex items-center gap-2.5">
          <Icon className="h-4 w-4" />
          {n.label}
        </span>
        {!!n.badge &&
          (n.warm ? (
            <span className="rounded-full bg-warm px-1.5 py-[1px] text-[10px] font-semibold tabular-nums text-white">{n.badge.toLocaleString(locale)}</span>
          ) : (
            <span className="text-[10px] tabular-nums text-ink-3">{n.badge.toLocaleString(locale)}</span>
          ))}
      </button>
    );
  };

  return (
    <div className="flex h-full flex-col overflow-hidden bg-canvas text-ink">
      {readOnly && (
        <div className="shrink-0 truncate bg-[var(--bar-bg)] px-4 py-1 text-center text-[11px] tracking-wide text-[var(--bar-fg)] opacity-90">
          {tr("只读演示 · 可体验 60fps WebGL 暗房、照片堆栈与搜索（编辑已禁用）", "Read-Only Live Demo · Explore 60fps WebGL Darkroom, Stacks & Search (edits disabled)")}
        </div>
      )}
    <div className="flex min-h-0 flex-1 overflow-hidden">
      {/* Sidebar */}
      <aside className="hidden h-full w-56 shrink-0 flex-col border-r border-hairline bg-sidebar px-3 py-4 md:flex">
        <button onClick={() => go("photos")} className="flex items-center gap-2.5 px-2 pb-5 text-left">
          <img src="/mora-icon.svg" alt="Mora" className="h-8 w-8 rounded-xl" />
          <div>
            <div className="text-sm font-semibold leading-tight tracking-tight">Mora Photos</div>
            <div className="text-[10px] text-ink-3">v{stats?.version ?? "0.4"}</div>
          </div>
        </button>
        <nav className="mora-scroll flex-1 space-y-0.5 overflow-y-auto">
          {nav.filter((n) => n.group === "primary").map(navButton)}
          <div className="mx-3 my-3 h-px bg-hairline" />
          {nav.filter((n) => n.group === "secondary").map(navButton)}
        </nav>
        <div className="mt-3 space-y-2 border-t border-hairline pt-3">
          <button
            onClick={() => go("compute")}
            className={`flex w-full items-center justify-between rounded-xl px-3 py-2 text-[12.5px] font-medium transition ${
              section === "compute" ? "bg-accent-soft text-accent" : "text-ink-2 hover:bg-hover hover:text-ink"
            }`}
          >
            <span className="flex items-center gap-2.5">
              <Settings className="h-4 w-4" />
              {tr("设置与算力", "Settings")}
            </span>
            <span className={`h-1.5 w-1.5 rounded-full ${onlineGpu ? "bg-emerald-500" : "bg-amber-500"}`} title={onlineGpu ? tr("GPU 在线", "GPU online") : tr("无在线 GPU", "No GPU online")} />
          </button>
          <ThemeLangDock stretch />
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        {/* Top bar */}
        <header className="flex items-center justify-between gap-3 px-5 py-3">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              setExploreQuery(quickSearch);
              go("explore");
            }}
            className="flex max-w-md flex-1 items-center gap-2 rounded-xl border border-hairline bg-surface px-3 py-1.5 text-xs text-ink focus-within:border-accent"
          >
            <Search className="h-3.5 w-3.5 text-ink-3" />
            <input
              value={quickSearch}
              onChange={(e) => setQuickSearch(e.target.value)}
              placeholder={tr("搜索照片 —「雪地教堂」「小狗」「Leica Q3」…", "Search photos — “snowy church”, “dog”, “Leica Q3”…")}
              className="w-full bg-transparent outline-none placeholder:text-ink-3"
            />
            <button
              type="button"
              onClick={() => setAssistantOpen(true)}
              title={tr("命令栏", "Command bar")}
              className="inline-flex shrink-0 items-center gap-0.5 rounded-md border border-hairline px-1.5 py-0.5 text-[10.5px] text-ink-3 hover:border-hairline-strong hover:text-ink"
            >
              {isMac ? <Command className="h-3 w-3" /> : "Ctrl "}K
            </button>
          </form>
          <div className="flex items-center gap-2">
            <IndexingPill state={vision} onState={setVision} />
            <button
              onClick={() => go("compute")}
              title={onlineGpu ? `${onlineGpu.health?.gpu?.device_name ?? onlineGpu.name} · ${onlineGpu.latency_ms} ms` : tr("没有在线的 GPU 节点", "No GPU node online")}
              className="inline-flex items-center gap-1.5 rounded-full border border-hairline bg-surface px-2.5 py-1 text-[11px] font-medium text-ink-2 hover:text-ink"
            >
              <span className={`h-1.5 w-1.5 rounded-full ${onlineGpu ? "bg-emerald-500" : "bg-amber-500"}`} />
              {onlineGpu ? onlineGpu.health?.gpu?.device_name?.replace("NVIDIA GeForce ", "") ?? onlineGpu.name : "CPU"}
            </button>
            {auth.auth_disabled ? (
              users.length > 0 && (
                <select
                  value={activeUserId}
                  onChange={(e) => setSwitchUserId(e.target.value)}
                  className="rounded-xl border border-hairline bg-surface px-2.5 py-1.5 text-xs font-medium text-ink"
                  title={tr("演示模式：以家庭成员身份操作", "Demo mode: act as household member")}
                >
                  {users.map((u) => (
                    <option key={u.id} value={u.id}>
                      {u.display_name}
                    </option>
                  ))}
                </select>
              )
            ) : (
              <div className="flex items-center gap-1.5 rounded-full border border-hairline bg-surface py-0.5 pl-0.5 pr-1">
                <span className="flex h-6 w-6 items-center justify-center rounded-full bg-accent text-[10px] font-bold text-white">
                  {(me?.display_name ?? "?").slice(0, 1).toUpperCase()}
                </span>
                <span className="text-xs font-medium">{me?.display_name}</span>
                <button
                  onClick={() => api("/auth/logout", { method: "POST" }).finally(onAuthChanged)}
                  className="rounded-full p-1 text-ink-3 hover:bg-hover hover:text-ink"
                  title={tr("退出登录", "Sign out")}
                >
                  <LogOut className="h-3.5 w-3.5" />
                </button>
              </div>
            )}
          </div>
        </header>

        <div className="mora-scroll flex items-center gap-1 overflow-x-auto px-4 pb-2 text-xs md:hidden">
          {[...nav, { id: "compute" as NavSection, label: tr("设置", "Settings") }].map((n) => (
            <button
              key={n.id}
              onClick={() => go(n.id)}
              className={`shrink-0 rounded-lg px-2.5 py-1 font-medium ${section === n.id ? "bg-ink text-canvas" : "text-ink-2"}`}
            >
              {n.label}
            </button>
          ))}
          <ThemeLangDock className="ml-1 shrink-0" />
        </div>

        {isTimeline || section === "trash" ? (
          <main className="min-h-0 flex-1 pl-5 pr-1">
            {section === "trash" ? (
              <TrashView
                vaults={vaults}
                users={users}
                active={!lightbox}
                reloadKey={trashKey}
                onOpen={(ids, index) => setLightbox({ ids, index, nonce: 0 })}
                onChanged={refreshStats}
                onToast={notify}
              />
            ) : (
              <VirtualTimeline
                items={visibleItems}
                active={!lightbox}
                header={timelineHeader}
                emptyState={
                  <div className="rounded-3xl border border-dashed border-hairline-strong bg-surface py-20 text-center text-xs text-ink-2">
                    {loadingItems
                      ? tr("正在加载时间线…", "Loading timeline…")
                      : section === "photos"
                        ? tr("还没有照片 — 把文件拖到任意位置，或重新扫描图库。", "No photos yet — drop files anywhere or rescan a vault.")
                        : section === "archive"
                          ? tr("没有隐藏的照片。在照片上点「隐藏」即可把它移出时间线。", "Nothing hidden. Use Hide on a photo to keep it off the timeline.")
                          : tr("这里还什么都没有。", "Nothing here yet.")}
                  </div>
                }
                onOpen={(_, i) => setLightbox({ ids: visibleItems.map((x) => x.id), index: i, nonce: 0 })}
                onToggleFavorite={readOnly ? undefined : toggleFavorite}
                onDelete={readOnly ? undefined : (sel) => trash(sel)}
                onCopyRecipe={copyRecipe}
                onPasteRecipe={readOnly ? undefined : pasteRecipe}
                onDropRecipeFile={readOnly ? undefined : stealRecipe}
                onUpload={section === "photos" && !readOnly ? upload : undefined}
                onTripClick={openTrip}
                onSelectionChange={setSelection}
                onDownload={(it) => downloadItems([it])}
                onToggleHide={readOnly ? undefined : (it) => setHidden([it], !isHiddenView)}
                isHiddenView={isHiddenView}
                renderBatchBar={(sel, clear) => (
                  <BatchBar
                    selected={sel}
                    albums={albums}
                    clipLabel={clip?.label}
                    hiddenView={isHiddenView}
                    onClear={clear}
                    curate={
                      <CurateWithAI
                        dark
                        scope={sel[0]?.vault_id ? { vault_id: sel[0].vault_id, asset_ids: sel.map((s) => s.id) } : null}
                        onToast={notify}
                        onOpenInbox={() => go("reviews")}
                        onOpenSettings={() => go("compute")}
                      />
                    }
                    onDownload={() => downloadItems(sel)}
                    onFavorite={async () => {
                      const n = await batch("favorite", sel.map((s) => s.id));
                      notify(tr(`已收藏 ${n} 张`, `Favorited ${n}`));
                      loadTimeline();
                    }}
                    onAlbum={async (album) => {
                      const n = await batch("add_to_album", sel.map((s) => s.id), { album_id: album.id });
                      notify(tr(`已将 ${n} 张加入「${album.title}」`, `Added ${n} to “${album.title}”`));
                      refreshAll();
                    }}
                    onPaste={() => pasteRecipe(sel)}
                    onToggleHide={() => {
                      setHidden(sel, !isHiddenView);
                      clear();
                    }}
                    onTrash={() => {
                      trash(sel);
                      clear();
                    }}
                  />
                )}
              />
            )}
          </main>
        ) : (
          <main className="mora-scroll min-h-0 flex-1 overflow-y-auto px-6 pb-10 pt-2">
            <div className="mx-auto max-w-7xl">
              {section === "explore" && <ExploreSearchView initialQuery={exploreQuery} onOpenAsset={openAssets} />}
              {section === "people" && (
                <PeoplePetsView selectedEntityId={selectedEntityId} onSelectEntityId={setSelectedEntityId} onOpenAsset={openAssets} onToast={notify} />
              )}
              {section === "map" && <MapView onOpenAsset={openAssets} />}
              {section === "albums" && (
                <AlbumsView
                  albums={albums}
                  sharedLinks={sharedLinks}
                  activeUserId={activeUserId}
                  onRefresh={refreshAll}
                  onOpenAsset={openAssets}
                  onToast={notify}
                  catalog={catalog}
                  vaults={vaults}
                  onOpenInbox={() => go("reviews")}
                  onOpenSettings={() => go("compute")}
                />
              )}
              {section === "reviews" && (
                <ReviewInboxView reviews={reviews} activeUserId={activeUserId} active={!lightbox && !assistantOpen} onRefresh={refreshAll} onToast={notify} />
              )}
              {section === "compute" && (
                <ComputePluginsView
                  computeNodes={computeNodes}
                  plugins={plugins}
                  vaults={vaults}
                  visionState={vision}
                  catalog={catalog}
                  canInvite={auth.authenticated || auth.auth_disabled}
                  onRefresh={refreshAll}
                  onLutsChanged={refreshCatalog}
                  onStartVisionIndex={async (force, concurrency) => {
                    const vs = await api<VisionIndexState>(`/vision/index?force=${force}${concurrency ? `&concurrency=${concurrency}` : ""}`, {
                      method: "POST",
                    });
                    setVision(vs);
                    notify(
                      vs.total
                        ? tr(`GPU 正在索引 ${vs.total.toLocaleString(locale)} 张照片`, `GPU indexing ${vs.total.toLocaleString(locale)} photos`)
                        : tr("所有照片都已索引", "Everything is already indexed")
                    );
                  }}
                  onToast={notify}
                />
              )}
            </div>
          </main>
        )}
      </div>

      {lightbox && lightbox.ids.length > 0 && (
        <LightboxDarkroom
          key={lightbox.nonce}
          ids={lightbox.ids}
          index={lightbox.index}
          onIndex={(index) => setLightbox((lb) => (lb ? { ...lb, index } : lb))}
          albums={albums}
          activeUserId={activeUserId}
          catalog={catalog}
          onlineGpu={onlineGpu}
          onClose={() => setLightbox(null)}
          onChanged={() => {
            loadTimeline();
            refreshStats();
          }}
          onDelete={async (asset, scope) => {
            const trashed = new Set(await trash([{ id: asset.id, stack_id: asset.stack_id }], scope));
            if (!trashed.size) return;
            setLightbox((lb) => {
              if (!lb) return lb;
              const ids = lb.ids.filter((x) => !trashed.has(x));
              if (!ids.length) return null;
              return { ids, index: Math.min(lb.index, ids.length - 1), nonce: lb.nonce + 1 };
            });
          }}
          onLutsChanged={refreshCatalog}
          onJumpToEntity={(eid) => {
            setSelectedEntityId(eid);
            setSection("people");
          }}
          onToast={notify}
          readOnly={readOnly}
          deepLink={lightbox.deepLink}
        />
      )}

      <CommandAssistant
        open={assistantOpen}
        onClose={() => setAssistantOpen(false)}
        vaultId={selectedVaultId !== "all" ? selectedVaultId : undefined}
        selectedAssetIds={lightbox ? [lightbox.ids[lightbox.index]] : selection.map((s) => s.id)}
        tripFolder={trip ?? undefined}
        readOnly={readOnly}
        onOpenAssets={(ids, index) => {
          setAssistantOpen(false);
          setLightbox({ ids, index, nonce: (lightbox?.nonce ?? 0) + 1 });
        }}
        onToast={notify}
      />

    </div>

      {/* Toasts */}
      {undo && (
        <div className="mora-toast fixed bottom-6 left-1/2 z-[70] flex -translate-x-1/2 items-center gap-3 rounded-2xl bg-[var(--bar-bg)] py-2 pl-4 pr-2 text-xs text-[var(--bar-fg)] shadow-2xl">
          <Trash2 className="h-3.5 w-3.5 text-white/60" />
          <span>
            {tr("已移入共享回收站", "Moved to shared Trash")}
            {undo.count > 1 ? tr(` · ${undo.count} 张`, ` · ${undo.count} items`) : ""}
          </span>
          <button onClick={doUndo} className="rounded-lg bg-white/12 px-2.5 py-1 font-semibold hover:bg-white/20">
            {tr("撤销", "Undo")} <span className="ml-1 font-normal text-white/50">{isMac ? "⌘Z" : "Ctrl+Z"}</span>
          </button>
          <button onClick={() => setUndo(null)} className="rounded-lg p-1 text-white/40 hover:text-white">
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}
      {toast && (
        <div
          key={toast.id}
          className={`mora-toast fixed left-1/2 z-[70] max-w-[90vw] -translate-x-1/2 truncate rounded-2xl bg-surface px-4 py-2.5 text-xs text-ink shadow-xl ring-1 ring-hairline-strong ${
            undo ? "bottom-20" : "bottom-6"
          }`}
        >
          {toast.text}
        </div>
      )}
    </div>
  );
}

/* ------------------------------------------------------------------ batch bar */

function BatchBar({
  selected,
  albums,
  clipLabel,
  hiddenView,
  curate,
  onClear,
  onDownload,
  onFavorite,
  onAlbum,
  onPaste,
  onToggleHide,
  onTrash,
}: {
  selected: TimelineItem[];
  albums: Album[];
  clipLabel?: string;
  hiddenView: boolean;
  curate: React.ReactNode;
  onClear: () => void;
  onDownload: () => void;
  onFavorite: () => void;
  onAlbum: (a: Album) => void;
  onPaste: () => void;
  onToggleHide: () => void;
  onTrash: () => void;
}) {
  const { tr } = useI18n();
  const [albumsOpen, setAlbumsOpen] = useState(false);
  const btn = "inline-flex shrink-0 items-center gap-1.5 rounded-lg px-2.5 py-1.5 transition hover:bg-white/12";
  return (
    <div className="mora-toast absolute bottom-5 left-1/2 z-40 flex w-max max-w-[calc(100%-24px)] -translate-x-1/2 flex-wrap items-center justify-center gap-1 rounded-2xl bg-[var(--bar-bg)] px-2.5 py-2 text-xs text-[var(--bar-fg)] shadow-2xl ring-1 ring-white/10 backdrop-blur-md">
      <span className="mr-1 shrink-0 whitespace-nowrap px-1.5 font-semibold tabular-nums">{tr(`已选 ${selected.length} 张`, `${selected.length} selected`)}</span>
      <button
        onClick={onDownload}
        className="inline-flex shrink-0 items-center gap-1.5 rounded-lg bg-white px-3 py-1.5 font-semibold text-[#161722] transition hover:bg-white/90"
        title={tr("下载原文件", "Download originals")}
      >
        <Download className="h-3.5 w-3.5" /> {tr("下载", "Download")}
      </button>
      <button
        onClick={onToggleHide}
        className="mora-mutate inline-flex shrink-0 items-center gap-1.5 rounded-lg border border-[#FFA563]/40 bg-[#FFA563]/15 px-2.5 py-1.5 font-medium text-[#FFC696] transition hover:bg-[#FFA563]/25"
      >
        {hiddenView ? <Eye className="h-3.5 w-3.5" /> : <EyeOff className="h-3.5 w-3.5" />}
        {hiddenView ? tr("恢复到时间线", "Show in timeline") : tr("从时间线隐藏", "Hide from timeline")}
      </button>
      <span className="mx-1 h-4 w-px shrink-0 bg-white/15" />
      <div className="mora-mutate relative shrink-0">
        <button onClick={() => setAlbumsOpen((v) => !v)} className={btn}>
          <FolderPlus className="h-3.5 w-3.5" /> {tr("相册", "Album")}
        </button>
        {albumsOpen && (
          <div className="absolute bottom-full left-0 z-50 mb-2 max-h-60 w-56 overflow-y-auto rounded-xl border border-white/10 bg-[#1A1C24] p-1 text-white shadow-xl">
            {albums.length === 0 && <div className="px-2.5 py-2 text-white/45">{tr("还没有相册", "No albums yet")}</div>}
            {albums.map((a) => (
              <button
                key={a.id}
                onClick={() => {
                  setAlbumsOpen(false);
                  onAlbum(a);
                }}
                className="block w-full truncate rounded-lg px-2.5 py-1.5 text-left hover:bg-white/10"
              >
                {a.title}
              </button>
            ))}
          </div>
        )}
      </div>
      <button onClick={onFavorite} className={`mora-mutate ${btn}`}>
        <Heart className="h-3.5 w-3.5" /> {tr("收藏", "Favorite")}
      </button>
      <span className="shrink-0">{curate}</span>
      {clipLabel && (
        <button onClick={onPaste} className={`mora-mutate ${btn} text-[#FFC9A0]`} title={tr("粘贴配方为虚拟副本 (⌘V)", "Paste recipe as Virtual Copies (⌘V)")}>
          <ClipboardPaste className="h-3.5 w-3.5" /> {clipLabel}
        </button>
      )}
      <button onClick={onTrash} className={`mora-mutate ${btn} text-[#FFA7A2]`} title={tr("移入共享回收站 (⌫)", "Move to shared Trash (⌫)")}>
        <Trash2 className="h-3.5 w-3.5" />
      </button>
      <button onClick={onClear} className="ml-0.5 shrink-0 rounded-lg p-1 text-white/50 hover:bg-white/10 hover:text-white" title={tr("取消选择 (Esc)", "Clear selection (Esc)")}>
        <X className="h-4 w-4" />
      </button>
    </div>
  );
}
