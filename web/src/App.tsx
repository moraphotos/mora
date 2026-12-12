import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  CheckCircle2,
  ClipboardPaste,
  Clock,
  Columns2,
  Command,
  Compass,
  Copy,
  Download,
  Eye,
  EyeOff,
  FolderPlus,
  Grid2x2,
  Grid3x3,
  Heart,
  Image as ImageIcon,
  Images,
  Inbox,
  Loader2,
  LogOut,
  Map as MapIcon,
  MapPin,
  MoreHorizontal,
  Plus,
  RotateCcw,
  Settings,
  Square,
  Tag,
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
import { api, ApiError, downloadZip, isMac, isTyping } from "./api";
import { filterMediaFiles, MEDIA_ACCEPT, UploadProgress, uploadFilesWithProgress } from "./upload";
import { useDismiss, usePresence } from "./ui";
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
import { TimelineDensity, VirtualTimeline } from "./components/VirtualTimeline";
import { LightboxDarkroom } from "./components/LightboxDarkroom";
import { CompareModal } from "./components/CompareModal";
import { SearchBox, usePhotoSearch } from "./components/PhotoSearch";
import { ExploreSearchView } from "./components/ExploreSearchView";
import { PeoplePetsView } from "./components/PeoplePetsView";
import { AlbumsView, PublicSharePage } from "./components/AlbumsView";
import { MemoriesStrip } from "./components/MemoriesStrip";
import { DuplicatesView } from "./components/DuplicatesView";
import { SlideshowModal, type Slideshow } from "./components/SlideshowModal";
import { ReviewInboxView } from "./components/ReviewInboxView";
import { ComputePluginsView } from "./components/ComputePluginsView";
import { TrashView } from "./components/TrashView";
import { IndexingPill } from "./components/IndexingPill";
import { RollOfFilm } from "./components/RollOfFilm";
import { InviteScreen, LoginScreen, SetupScreen, ThemeLangDock } from "./components/AuthScreens";
import { CommandAssistant } from "./components/CommandAssistant";
import { CurateWithAI } from "./components/CurateWithAI";
import { clearMemCaches, idbClearAll, idbGet, idbSet, invalidateAsset, memGet, memSet } from "./cache";

// MapLibre is ~1 MB; load it only when the map is opened.
const MapView = lazy(() => import("./components/MapView").then((m) => ({ default: m.MapView })));

export function App() {
  const share = window.location.pathname.match(/^\/share\/([^/]+)/);
  if (share) return <PublicSharePage token={share[1]} />;
  return <AuthGate />;
}

/* ------------------------------------------------------------------ auth gate */

const AUTH_CACHE_KEY = "mora.auth.v1";

function readCachedAuth(): AuthStatus | null {
  try {
    const raw = localStorage.getItem(AUTH_CACHE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as AuthStatus;
    if (parsed && (parsed.authenticated || parsed.auth_disabled)) return parsed;
  } catch {
    // ignore storage errors
  }
  return null;
}

function writeCachedAuth(next: AuthStatus | null) {
  try {
    if (next && (next.authenticated || next.auth_disabled)) localStorage.setItem(AUTH_CACHE_KEY, JSON.stringify(next));
    else localStorage.removeItem(AUTH_CACHE_KEY);
  } catch {
    // ignore
  }
}

function AuthGate() {
  const { tr } = useI18n();
  const invite = window.location.pathname.match(/^\/invite\/([^/]+)/);
  const [status, setStatus] = useState<AuthStatus | null>(() => (invite ? null : readCachedAuth()));
  const [error, setError] = useState<string | null>(null);
  const [retrying, setRetrying] = useState(false);

  const refresh = useCallback(() => {
    setRetrying(true);
    api<AuthStatus>("/auth/status")
      .then((next) => {
        writeCachedAuth(next);
        setError(null);
        setStatus((prev) => (prev && JSON.stringify(prev) === JSON.stringify(next) ? prev : next));
      })
      // A cached session keeps painting; without one, say the server is unreachable instead of guessing.
      .catch((e: Error) => setError(e.message || "network"))
      .finally(() => setRetrying(false));
  }, []);

  useEffect(refresh, [refresh]);

  if (invite && !status?.authenticated && !error) return <InviteScreen token={invite[1]} onDone={refresh} />;
  if (!status) {
    if (!error) return <div className="h-full bg-canvas" />;
    return (
      <div className="flex h-full items-center justify-center bg-canvas p-6 text-ink">
        <div className="w-full max-w-sm rounded-2xl border border-hairline bg-surface p-6 text-center shadow-sm">
          <img src="/mora-icon.svg" alt="Mora" className="mx-auto h-10 w-10 rounded-xl" />
          <h1 className="mt-4 text-sm font-semibold">{tr("无法连接到 Mora 服务器", "Can't reach the Mora server")}</h1>
          <p className="mt-1 break-words text-xs text-ink-3">{error}</p>
          <button
            disabled={retrying}
            onClick={refresh}
            className="mt-4 inline-flex items-center gap-1.5 rounded-lg bg-ink px-3.5 py-2 text-xs font-medium text-canvas transition hover:opacity-90 active:scale-[0.98] disabled:opacity-50"
          >
            {retrying ? tr("正在重试…", "Retrying…") : tr("重试", "Retry")}
          </button>
        </div>
      </div>
    );
  }
  if (status.auth_disabled || status.authenticated) return <Library auth={status} onAuthChanged={() => { writeCachedAuth(null); refresh(); }} />;
  if (status.setup_needed) return <SetupScreen onDone={refresh} />;
  return <LoginScreen onDone={refresh} />;
}

/* ------------------------------------------------------------------ library */

type Toast = { id: number; text: string };
type Undo = { label: string; until: number; run: () => Promise<void> };
const TIMELINE_SECTIONS: NavSection[] = ["photos", "favorites", "archive"];
const DENSITY_KEY = "mora.density";

function readDensity(): TimelineDensity {
  try {
    const v = localStorage.getItem(DENSITY_KEY);
    if (v === "compact" || v === "standard" || v === "large") return v;
  } catch {
    // ignore storage errors
  }
  return "standard";
}

/* ---------------- stale-while-revalidate timeline cache */

type Filter = "all" | "favorites" | "archived";
const FILTERS: Filter[] = ["all", "favorites", "archived"];
/** What the shell needs to paint before the network answers. */
type Boot = { stats: SystemStats | null; vaults: Vault[]; albums: Album[]; users: User[] };
type Timeline = { key: string; items: TimelineItem[]; ready: boolean };

const filterOf = (s: NavSection): Filter => (s === "favorites" ? "favorites" : s === "archive" ? "archived" : "all");
const timelineKeyOf = (scope: string, vaultId: string, f: Filter) => `timeline:${scope}:${vaultId}:${f}`;
const sameJson = (a: unknown, b: unknown) => a === b || JSON.stringify(a) === JSON.stringify(b);

/** Same rows in the same order with the same badges: a revalidation that changes nothing re-renders nothing. */
function sameTimeline(a: TimelineItem[], b: TimelineItem[]): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    const x = a[i];
    const y = b[i];
    if (x.id !== y.id || x.is_favorite !== y.is_favorite || x.has_recipe !== y.has_recipe || x.stack_count !== y.stack_count || x.stack_id !== y.stack_id
      || x.place_name !== y.place_name || x.place_name_zh !== y.place_name_zh)
      return false;
  }
  return true;
}

/** Insert rows into a newest-first list, skipping ones already present. */
function insertSorted(list: TimelineItem[], add: TimelineItem[]): TimelineItem[] {
  const have = new Set(list.map((i) => i.id));
  const fresh = add.filter((i) => !have.has(i.id));
  if (!fresh.length) return list;
  const out = list.slice();
  for (const it of fresh) {
    const at = out.findIndex((x) => x.captured_at < it.captured_at);
    out.splice(at < 0 ? out.length : at, 0, it);
  }
  return out;
}

const idbTimers = new Map<string, number>();
/** Memory now; IndexedDB a moment later, coalesced (cloning 20k rows on every click would stutter). */
function persistTimeline(key: string, items: TimelineItem[]) {
  memSet(key, items);
  clearTimeout(idbTimers.get(key));
  idbTimers.set(
    key,
    window.setTimeout(() => {
      idbTimers.delete(key);
      idbSet(key, items);
    }, 300)
  );
}

function Library({ auth, onAuthChanged }: { auth: AuthStatus; onAuthChanged: () => void }) {
  const { tr, locale } = useI18n();
  const readOnly = !!auth.read_only_demo;
  /** Every cache key carries the account, so one account never paints another's library. */
  const scope = readOnly ? "demo" : auth.user?.id ?? "local";
  const bootKey = `bootstrap:${scope}`;
  const [boot0] = useState(() => memGet<Boot>(bootKey));
  const bootRef = useRef<Boot>(boot0 ?? { stats: null, vaults: [], albums: [], users: [] });
  /** Bootstrap fields the network has already answered; a late IndexedDB read must not overwrite them. */
  const freshBoot = useRef(new Set<keyof Boot>());
  const [section, setSection] = useState<NavSection>("photos");
  const [stats, setStats] = useState<SystemStats | null>(boot0?.stats ?? null);
  const [users, setUsers] = useState<User[]>(boot0?.users ?? []);
  const [switchUserId, setSwitchUserId] = useState("");
  const [vaults, setVaults] = useState<Vault[]>(boot0?.vaults ?? []);
  const [vaultsFresh, setVaultsFresh] = useState(false);
  const [selectedVaultId, setSelectedVaultId] = useState("all");
  const filter = filterOf(section);
  const timelineKey = timelineKeyOf(scope, selectedVaultId, filter);
  const [tl, setTl] = useState<Timeline>(() => {
    const hit = memGet<TimelineItem[]>(timelineKey);
    return { key: timelineKey, items: hit ?? [], ready: !!hit };
  });
  // Switching Photos / Favorites / Hidden / vault: swap to that view's cached list in this same render, never to [].
  if (tl.key !== timelineKey) {
    const hit = memGet<TimelineItem[]>(timelineKey);
    setTl({ key: timelineKey, items: hit ?? [], ready: !!hit });
  }
  const items = tl.items;
  const timelineReady = tl.ready;
  const tlRef = useRef(tl);
  tlRef.current = tl;
  const [trip, setTrip] = useState<string | null>(null);
  const [albums, setAlbums] = useState<Album[]>(boot0?.albums ?? []);
  const [sharedLinks, setSharedLinks] = useState<SharedLink[]>([]);
  const [plugins, setPlugins] = useState<PluginRecord[]>([]);
  const [computeNodes, setComputeNodes] = useState<ComputeNodeStatus[]>([]);
  const [reviews, setReviews] = useState<ReviewProposal[]>([]);
  const [vision, setVision] = useState<VisionIndexState | null>(null);
  const [catalog, setCatalog] = useState<DarkroomCatalog>(() => initialCatalog());
  const [selectedEntityId, setSelectedEntityId] = useState<string | null>(null);
  const search = usePhotoSearch(scope, memGet<TimelineItem[]>(timelineKeyOf(scope, "all", "all")), section === "explore", () => go("explore"));
  const [toast, setToast] = useState<Toast | null>(null);
  const [undo, setUndo] = useState<Undo | null>(null);
  const [lightbox, setLightbox] = useState<{ ids: string[]; index: number; nonce: number; deepLink?: DeepLink } | null>(null);
  const [slideshow, setSlideshow] = useState<Slideshow | null>(null);
  const playSlides = (ids: string[], index = 0) => {
    if (ids.length) setSlideshow({ ids, index });
  };
  const [compareItems, setCompareItems] = useState<TimelineItem[]>([]);
  const [density, setDensityState] = useState<TimelineDensity>(readDensity);
  const [downloadingZip, setDownloadingZip] = useState(false);
  const [assistantOpen, setAssistantOpen] = useState(false);

  const setDensity = useCallback((d: TimelineDensity) => {
    setDensityState(d);
    try {
      localStorage.setItem(DENSITY_KEY, d);
    } catch {
      // ignore storage errors
    }
  }, []);
  const [selection, setSelection] = useState<TimelineItem[]>([]);
  const deepLinkRef = useRef<DeepLink | null>(readDeepLink());
  const [trashKey, setTrashKey] = useState(0);
  const [albumsReloadKey, setAlbumsReloadKey] = useState(0);
  const [uploadProgress, setUploadProgress] = useState<(UploadProgress & { vaultName: string }) | null>(null);
  const uploadAbortRef = useRef<AbortController | null>(null);
  const uploading = !!uploadProgress;
  const clip = useRecipeClipboard();
  const uploadRef = useRef<HTMLInputElement | null>(null);
  // The lightbox stays mounted for its exit fade, showing the last photo it had.
  const lightboxOpen = !!lightbox && lightbox.ids.length > 0;
  const lightboxPresence = usePresence(lightboxOpen, 140);
  const lastLightbox = useRef(lightbox);
  if (lightboxOpen) lastLightbox.current = lightbox;
  const lb = lightboxOpen ? lightbox : lastLightbox.current;

  const me = auth.user;
  const activeUserId = auth.auth_disabled ? switchUserId || me?.id || users[0]?.id || "" : me?.id ?? "";
  const notify = useCallback((text: string) => setToast({ id: Date.now(), text }), []);

  const darkroomPlugin = useMemo(() => plugins.find((p) => p.capabilities.includes("darkroom.pipeline")) ?? null, [plugins]);
  const onlineGpu = useMemo(() => computeNodes.find((n) => n.online) ?? null, [computeNodes]);

  /* ---------------- data */
  const handleError = useCallback(
    (e: unknown) => {
      if (e instanceof ApiError && e.status === 401) onAuthChanged();
      else notify(tr(`无法连接到服务器：${(e as Error).message}`, `Cannot reach the server: ${(e as Error).message}`));
    },
    [notify, onAuthChanged, tr]
  );

  /** A fresh bootstrap value: remember it (memory + IndexedDB) and only re-render if it actually changed. */
  const applyBoot = useCallback(
    <K extends keyof Boot>(k: K, v: Boot[K], set: React.Dispatch<React.SetStateAction<Boot[K]>>) => {
      freshBoot.current.add(k);
      bootRef.current = { ...bootRef.current, [k]: v };
      memSet(bootKey, bootRef.current);
      idbSet(bootKey, bootRef.current);
      set((prev) => (sameJson(prev, v) ? prev : v));
    },
    [bootKey]
  );

  const refreshStats = useCallback(() => {
    api<SystemStats>("/system/info")
      .then((s) => applyBoot("stats", s, setStats))
      .catch(() => {});
  }, [applyBoot]);

  /** Critical path: what the shell and the timeline need. Each lands on its own; none waits on another. */
  const refreshCore = useCallback(async () => {
    const results = await Promise.allSettled([
      api<Vault[]>("/vaults").then((v) => {
        applyBoot("vaults", v, setVaults);
        setVaultsFresh(true);
      }),
      api<SystemStats>("/system/info").then((s) => applyBoot("stats", s, setStats)),
      api<Album[]>("/albums").then((a) => applyBoot("albums", a, setAlbums)),
      api<User[]>("/users").then((u) => applyBoot("users", u, setUsers)),
    ]);
    const failed = results.find((r) => r.status === "rejected") as PromiseRejectedResult | undefined;
    if (failed) handleError(failed.reason);
  }, [applyBoot, handleError]);

  /** Secondary: GPU nodes (a LAN ping that can take seconds), plugins, reviews, links, vision. Never blocks the timeline. */
  const refreshSecondary = useCallback(async () => {
    const results = await Promise.allSettled([
      api<ComputeNodeStatus[]>("/compute/nodes").then(setComputeNodes),
      api<PluginRecord[]>("/plugins").then((p) => setPlugins((prev) => (sameJson(prev, p) ? prev : p))),
      api<ReviewProposal[]>("/reviews").then(setReviews),
      api<SharedLink[]>("/share-links").then(setSharedLinks),
      api<VisionIndexState>("/vision/status").then(setVision),
    ]);
    const failed = results.find((r) => r.status === "rejected") as PromiseRejectedResult | undefined;
    if (failed) handleError(failed.reason);
  }, [handleError]);

  const refreshAll = useCallback(async () => {
    await Promise.all([refreshCore(), refreshSecondary()]);
  }, [refreshCore, refreshSecondary]);

  useEffect(() => {
    refreshCore();
    refreshSecondary();
  }, [refreshCore, refreshSecondary]);

  // Cold memory (reload): paint the shell from IndexedDB unless the network already answered.
  useEffect(() => {
    if (boot0) return;
    let alive = true;
    idbGet<Boot>(bootKey).then((b) => {
      if (!alive || !b) return;
      const f = freshBoot.current;
      bootRef.current = {
        stats: f.has("stats") ? bootRef.current.stats : b.stats,
        vaults: f.has("vaults") ? bootRef.current.vaults : b.vaults,
        albums: f.has("albums") ? bootRef.current.albums : b.albums,
        users: f.has("users") ? bootRef.current.users : b.users,
      };
      memSet(bootKey, bootRef.current);
      if (!f.has("stats")) setStats(b.stats);
      if (!f.has("vaults")) setVaults(b.vaults);
      if (!f.has("albums")) setAlbums(b.albums);
      if (!f.has("users")) setUsers(b.users);
    });
    return () => {
      alive = false;
    };
  }, [boot0, bootKey]);

  // Timeline not in memory: hydrate it from IndexedDB right away — no need to wait for `/vaults`.
  useEffect(() => {
    if (tl.ready) return;
    const key = tl.key;
    let alive = true;
    idbGet<TimelineItem[]>(key).then((list) => {
      if (!alive || !list || memGet(key)) return;
      memSet(key, list);
      setTl((t) => (t.key === key && !t.ready ? { key, items: list, ready: true } : t));
    });
    return () => {
      alive = false;
    };
  }, [tl.key, tl.ready]);

  /** Apply a change to one cached timeline (memory + IndexedDB) and to the screen if it is the one showing. */
  const patchTimeline = useCallback((key: string, fn: (list: TimelineItem[]) => TimelineItem[]) => {
    const list = memGet<TimelineItem[]>(key) ?? (tlRef.current.key === key ? tlRef.current.items : null);
    if (!list) return;
    const next = fn(list);
    if (next === list) return;
    persistTimeline(key, next);
    setTl((t) => (t.key === key ? { ...t, items: next, ready: true } : t));
  }, []);

  /** Optimistic edit across every cached view of this account (each filter, every vault plus "all"). */
  const mutateTimelines = useCallback(
    (fn: (f: Filter, vaultId: string, list: TimelineItem[]) => TimelineItem[]) => {
      for (const v of ["all", ...vaults.map((x) => x.id)])
        for (const f of FILTERS) patchTimeline(timelineKeyOf(scope, v, f), (list) => fn(f, v, list));
    },
    [vaults, scope, patchTimeline]
  );

  /** Revalidate the current view in the background; identical results cause no state churn. */
  const loadTimeline = useCallback(async () => {
    const needsSearchTimeline = section === "explore" && !memGet(timelineKey);
    if ((!TIMELINE_SECTIONS.includes(section) && !needsSearchTimeline) || vaults.length === 0) return;
    const key = timelineKey;
    const targets = selectedVaultId === "all" ? vaults : vaults.filter((v) => v.id === selectedVaultId);
    try {
      const lists = await Promise.all(
        targets.map((v) => api<TimelineItem[]>(`/vaults/${v.id}/timeline?filter=${filter}`).then((l) => l.map((it) => ({ ...it, vault_id: v.id }))))
      );
      const merged = lists.flat();
      if (lists.length > 1) merged.sort((a, b) => (a.captured_at < b.captured_at ? 1 : a.captured_at > b.captured_at ? -1 : 0));
      const cached = memGet<TimelineItem[]>(key);
      if (cached && sameTimeline(cached, merged)) {
        setTl((t) => (t.key === key && !t.ready ? { ...t, items: cached, ready: true } : t));
        return;
      }
      persistTimeline(key, merged);
      setTl((t) => (t.key === key ? { key, items: merged, ready: true } : t));
    } catch (e) {
      handleError(e);
      setTl((t) => (t.key === key && !t.ready ? { ...t, ready: true } : t));
    }
  }, [section, selectedVaultId, vaults, filter, timelineKey, handleError]);

  useEffect(() => {
    loadTimeline();
  }, [loadTimeline]);

  // A library with no vaults at all is still "loaded": show the empty state, not a skeleton forever.
  useEffect(() => {
    if (vaultsFresh && vaults.length === 0) setTl((t) => (t.ready ? t : { ...t, ready: true }));
  }, [vaultsFresh, vaults.length]);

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
  const offerTrashUndo = useCallback(
    (trashed: string[], count: number, undoKey: string, removed: TimelineItem[], restoreScope: "layer" | "stack" = "layer") => {
      setUndo({
        label: `${tr("已移入回收站", "Moved to Trash")}${count > 1 ? tr(` · ${count} 张`, ` · ${count} items`) : ""}`,
        until: Date.now() + 10_000,
        run: async () => {
          const r = await api<{ count: number }>("/trash/restore", { body: { asset_ids: trashed, scope: restoreScope } });
          trashed.forEach((id) => invalidateAsset(id));
          removed.forEach((item) => invalidateAsset(item.id, item.stack_id));
          patchTimeline(undoKey, (list) => insertSorted(list, removed));
          notify(tr(`已撤销 · 恢复 ${r.count} 个文件`, `Undone · restored ${r.count} file(s)`));
          loadTimeline();
          setTrashKey((k) => k + 1);
          refreshStats();
        },
      });
      setTrashKey((k) => k + 1);
      refreshStats();
    },
    [notify, loadTimeline, refreshStats, tr, patchTimeline]
  );

  async function trashDuplicates(targets: { id: string; stack_id: string }[]) {
    if (readOnly || !targets.length) return;
    const ids = targets.map(t => t.id);
    const { affected } = await api<{ affected: number }>("/assets/batch", {
      body: { asset_ids: ids, action: "trash", scope: "stack", actor_user_id: activeUserId },
    });
    if (!affected) {
      setTrashKey(k => k + 1);
      throw new Error(tr("照片已发生变化，请重新检查。", "The photos have changed. Review the group again."));
    }
    const stacks = new Set(targets.map(t => t.stack_id));
    const gone = (i: TimelineItem) => stacks.has(i.stack_id);
    const { key, items } = tlRef.current;
    targets.forEach(t => invalidateAsset(t.id, t.stack_id));
    mutateTimelines((_f, _v, list) => list.some(gone) ? list.filter(i => !gone(i)) : list);
    offerTrashUndo(ids, targets.length, key, items.filter(gone), "stack");
  }

  const trash = useCallback(
    async (targets: { id: string; stack_id: string }[], scope: "stack" | "layer" = "stack") => {
      const ids = new Set(targets.map((t) => t.id));
      const stacks = new Set(targets.map((t) => t.stack_id));
      const gone = (i: TimelineItem) => (scope === "stack" ? stacks.has(i.stack_id) : ids.has(i.id));
      const undoKey = tlRef.current.key;
      const removed = tlRef.current.items.filter(gone);
      targets.forEach((t) => invalidateAsset(t.id, t.stack_id));
      mutateTimelines((_f, _v, list) => (list.some(gone) ? list.filter((i) => !gone(i)) : list));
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
        const count = targets.length;
        offerTrashUndo(trashed, count, undoKey, removed);
      }
      return trashed;
    },
    [notify, loadTimeline, tr, mutateTimelines, offerTrashUndo]
  );

  const doUndo = useCallback(async () => {
    if (!undo) return;
    const task = undo;
    setUndo(null);
    try {
      await task.run();
    } catch (e) {
      notify(tr(`撤销失败：${(e as Error).message}`, `Undo failed: ${(e as Error).message}`));
    }
  }, [undo, notify, tr]);

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (e.defaultPrevented || isTyping(e)) return;
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && e.key.toLowerCase() === "z" && undo) {
        e.preventDefault();
        doUndo();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [undo, doUndo]);

  // Keep / out of text fields and dialogs. ⌘K / Ctrl+K still opens the command bar.
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (e.defaultPrevented || e.isComposing) return;
      if (e.key === "/" && !e.metaKey && !e.ctrlKey && !e.altKey && !isTyping(e)
          && !lightboxOpen && !assistantOpen && compareItems.length < 2 && !document.querySelector('[aria-modal="true"]')) {
        e.preventDefault();
        (search.viewInput.current ?? search.topInput.current)?.focus();
      } else if ((e.metaKey || e.ctrlKey) && !e.shiftKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setAssistantOpen((v) => !v);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [lightboxOpen, assistantOpen, compareItems.length, search.viewInput, search.topInput]);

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
  /** Optimistic favorite flag in every cached view; the Favorites list gains or loses the rows. */
  function markFavorite(list: TimelineItem[], fav: boolean) {
    const ids = new Set(list.map((i) => i.id));
    const flipped = list.map((i) => ({ ...i, is_favorite: fav }));
    list.forEach((i) => invalidateAsset(i.id, i.stack_id));
    mutateTimelines((f, v, cur) => {
      if (f === "favorites") {
        if (!fav) return cur.some((i) => ids.has(i.id)) ? cur.filter((i) => !ids.has(i.id)) : cur;
        return isHiddenView ? cur : insertSorted(cur, flipped.filter((i) => v === "all" || i.vault_id === v));
      }
      return cur.some((i) => ids.has(i.id)) ? cur.map((i) => (ids.has(i.id) ? { ...i, is_favorite: fav } : i)) : cur;
    });
  }

  async function toggleFavorite(it: TimelineItem) {
    const next = !it.is_favorite;
    markFavorite([it], next);
    try {
      await api(`/assets/${it.id}`, { method: "PATCH", body: { actor_user_id: activeUserId, is_favorite: next } });
    } catch (e) {
      markFavorite([it], !next);
      handleError(e);
    }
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
      const ids = new Set(targets.map((t) => t.id));
      targets.forEach((t) => invalidateAsset(t.id, t.stack_id));
      mutateTimelines((_f, _v, list) =>
        list.some((i) => ids.has(i.id)) ? list.map((i) => (ids.has(i.id) ? { ...i, has_recipe: true, stack_count: i.stack_count + 1 } : i)) : list
      );
      notify(tr(`已将“${label}”应用到 ${n} 张照片 · 生成虚拟副本`, `Applied “${label}” to ${n} photo(s) as Virtual Copies`));
      loadTimeline();
    }
  }

  async function copyRecipe(it: TimelineItem) {
    const r = await recipeOfStack(it.stack_id).catch(() => null);
    if (!r) return notify(tr("这张照片还没有胶片配方", "This photo has no film recipe yet"));
    recipeClipboard.set(r.stages, r.name);
    notify(tr(`已复制配方“${r.name}”· 选中照片按 ⌘V 粘贴`, `Copied recipe “${r.name}” · select photos and press ⌘V`));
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
    const ctrl = new AbortController();
    uploadAbortRef.current = ctrl;
    setUploadProgress({
      vaultName: target.name,
      done: 0,
      failed: 0,
      total: files.length,
      bytesLoaded: 0,
      bytesTotal: files.reduce((s, f) => s + f.size, 0),
      fraction: 0,
      currentFile: files[0]?.name ?? "",
      phase: "uploading",
    });
    try {
      const result = await uploadFilesWithProgress({
        vaultId: target.id,
        files,
        actorUserId: activeUserId || undefined,
        signal: ctrl.signal,
        onProgress: (p) => setUploadProgress({ vaultName: target.name, ...p }),
      });
      if (result.cancelled) {
        notify(
          result.uploaded.length > 0
            ? tr(`已取消上传（已保存 ${result.uploaded.length} 个文件）`, `Upload cancelled (${result.uploaded.length} saved)`)
            : tr("已取消上传", "Upload cancelled")
        );
      } else if (result.failed.length > 0) {
        notify(
          tr(
            `已上传 ${result.uploaded.length} 个文件，${result.failed.length} 个失败`,
            `Uploaded ${result.uploaded.length} file(s), ${result.failed.length} failed`
          )
        );
      } else {
        notify(tr(`已上传 ${result.uploaded.length} 个文件到“${target.name}”`, `Uploaded ${result.uploaded.length} file(s) into “${target.name}”`));
      }
      if (result.uploaded.length > 0) {
        loadTimeline();
        refreshStats();
      }
    } catch (e) {
      notify(tr(`上传失败：${(e as Error).message}`, `Upload failed: ${(e as Error).message}`));
    } finally {
      uploadAbortRef.current = null;
      setUploadProgress(null);
    }
  }

  function openTrip(t: string) {
    setTrip(t);
    api<{ status: VisionIndexState }>("/vision/prioritize", { body: { trip_folder: t } })
      .then((r) => r.status && setVision(r.status))
      .catch(() => {});
  }

  const isHiddenView = section === "archive";

  async function downloadItems(list: TimelineItem[]) {
    if (!list.length || downloadingZip) return;
    if (list.length === 1) {
      await downloadZip({ asset_ids: [list[0].id] }, list).catch((e) => notify((e as Error).message));
      notify(tr(`正在下载“${list[0].original_filename}”`, `Downloading “${list[0].original_filename}”`));
      return;
    }
    setDownloadingZip(true);
    notify(tr(`正在打包下载 ${list.length} 张照片…`, `Packaging ${list.length} photos as ZIP…`));
    try {
      const usedZip = await downloadZip(
        {
          asset_ids: list.map((s) => s.id),
          filename: trip ? `${trip}.zip` : `mora-${list.length}-photos.zip`,
        },
        list
      );
      if (usedZip) notify(tr(`已开始下载 ${list.length} 张照片的压缩包`, `Downloading ZIP of ${list.length} photos`));
    } catch (e) {
      notify(tr(`下载失败：${(e as Error).message}`, `Download failed: ${(e as Error).message}`));
    } finally {
      setDownloadingZip(false);
    }
  }

  /** Hide from the timeline = archive the stack cover; in the Hidden view the same action restores. */
  async function setHidden(list: TimelineItem[], hide: boolean, recordUndo = true) {
    const ids = new Set(list.map((i) => i.id));
    list.forEach((i) => invalidateAsset(i.id, i.stack_id));
    // Leaves the views it was in, joins the one it now belongs to (Hidden, or the timeline and maybe Favorites).
    const move = (h: boolean) =>
      mutateTimelines((f, v, cur) => {
        if (h ? f !== "archived" : f === "archived") return cur.some((i) => ids.has(i.id)) ? cur.filter((i) => !ids.has(i.id)) : cur;
        return insertSorted(cur, list.filter((i) => (v === "all" || i.vault_id === v) && (f !== "favorites" || i.is_favorite)));
      });
    move(hide);
    try {
      const r = await api<{ affected: number }>("/assets/batch", {
        body: { actor_user_id: activeUserId, asset_ids: [...ids], action: hide ? "archive" : "unarchive" },
      });
      if (recordUndo && r.affected > 0) {
        setUndo({
          label: hide
            ? tr(`已从时间线隐藏 ${r.affected} 张`, `Hid ${r.affected} from timeline`)
            : tr(`已恢复 ${r.affected} 张到时间线`, `Restored ${r.affected} to timeline`),
          until: Date.now() + 10_000,
          run: async () => {
            await setHidden(list, !hide, false);
            notify(
              hide
                ? tr(`已撤销 · 恢复 ${list.length} 张到时间线`, `Undone · restored ${list.length} to timeline`)
                : tr(`已撤销 · 重新隐藏 ${list.length} 张`, `Undone · hid ${list.length} again`)
            );
          },
        });
      }
    } catch (e) {
      move(!hide);
      handleError(e);
    }
    loadTimeline();
    refreshStats();
  }

  const openAssets = (a: Asset, list: Asset[]) =>
    setLightbox({ ids: list.map((x) => x.id), index: Math.max(0, list.findIndex((x) => x.id === a.id)), nonce: 0 });

  const visibleItems = useMemo(() => (trip ? items.filter((i) => i.trip_folder === trip) : items), [items, trip]);
  /** Grid rows by id, so the lightbox can paint a photo before its full record arrives. */
  const itemById = useMemo(() => new Map(items.map((i) => [i.id, i])), [items]);
  const getSeed = useCallback((id: string) => itemById.get(id), [itemById]);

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
    ...(!readOnly ? [{ id: "duplicates", label: tr("重复整理", "Duplicates"), icon: Copy, group: "secondary" } as const] : []),
    { id: "trash", label: tr("回收站", "Trash"), icon: Trash2, badge: stats?.trashed_assets, group: "secondary" },
  ];

  function go(s: NavSection) {
    setSection(s);
    setTrip(null);
    if (s !== "people") setSelectedEntityId(null);
  }

  const isTimeline = TIMELINE_SECTIONS.includes(section);
  const sectionTitle = section === "favorites" ? tr("收藏", "Favorites") : section === "archive" ? tr("已隐藏", "Hidden") : tr("照片", "Photos");

  const timelineHeader = ({ selecting, toggleSelectMode }: { selecting: boolean; toggleSelectMode: () => void }) => (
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
              {!timelineReady && !items.length ? (
                <span className="inline-block h-3 w-14 animate-pulse rounded-full bg-surface-2 align-middle" />
              ) : (
                tr(`${visibleItems.length.toLocaleString(locale)} 张`, `${visibleItems.length.toLocaleString(locale)} ${visibleItems.length === 1 ? "photo" : "photos"}`)
              )}
              {isHiddenView && !trip && <span className="ml-2 text-ink-3">{tr("· 不会出现在时间线中", "· kept off the timeline")}</span>}
              {clip && <span className="ml-2 rounded-full bg-warm/15 px-2 py-0.5 text-[11px] text-warm">{tr("配方剪贴板", "Recipe clipboard")} · {clip.label}</span>}
            </p>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {visibleItems.length > 0 && (
            <>
              <div
                className="inline-flex items-center rounded-lg border border-hairline bg-surface p-0.5"
                role="group"
                aria-label={tr("网格密度", "Grid density")}
              >
                {(
                  [
                    ["compact", Grid3x3, tr("紧凑", "Compact")],
                    ["standard", Grid2x2, tr("标准", "Standard")],
                    ["large", Square, tr("大图", "Large")],
                  ] as const
                ).map(([d, Icon, label]) => (
                  <button
                    key={d}
                    type="button"
                    onClick={() => setDensity(d)}
                    aria-pressed={density === d}
                    title={label}
                    className={`rounded-lg p-1.5 transition ${
                      density === d ? "bg-ink text-canvas" : "text-ink-3 hover:bg-hover hover:text-ink"
                    }`}
                  >
                    <Icon className="h-3.5 w-3.5" />
                  </button>
                ))}
              </div>
              <button
                onClick={toggleSelectMode}
                aria-pressed={selecting}
                className={`inline-flex items-center gap-1.5 rounded-lg px-3 py-2 text-xs font-medium transition active:scale-[0.98] ${
                  selecting ? "bg-accent text-white hover:opacity-90" : "border border-hairline bg-surface text-ink-2 hover:bg-hover hover:text-ink"
                }`}
              >
                <CheckCircle2 className="h-3.5 w-3.5" />
                {selecting ? tr("完成", "Done") : tr("选择", "Select")}
              </button>
            </>
          )}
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
                accept={MEDIA_ACCEPT}
                className="hidden"
                onChange={(e) => {
                  const { files } = filterMediaFiles(e.target.files ?? []);
                  e.target.value = "";
                  if (files.length) upload(files);
                }}
              />
              <button
                disabled={uploading}
                onClick={() => uploadRef.current?.click()}
                className="mora-mutate inline-flex items-center gap-1.5 rounded-lg bg-ink px-3.5 py-2 text-xs font-medium text-canvas transition hover:opacity-90 active:scale-[0.98] disabled:opacity-50"
              >
                {uploading ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Upload className="h-3.5 w-3.5" />}
                {uploadProgress
                  ? tr(`上传中 ${uploadProgress.done}/${uploadProgress.total}`, `Uploading ${uploadProgress.done}/${uploadProgress.total}`)
                  : tr("上传", "Upload")}
              </button>
            </>
          )}
        </div>
      </div>
      {uploadProgress && (
        <div className="rounded-2xl border border-accent/30 bg-accent-soft/50 px-4 py-3">
          <div className="flex items-center justify-between gap-3 text-xs font-medium text-ink">
            <span className="inline-flex min-w-0 items-center gap-2">
              <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-accent" />
              <span className="truncate">
                {uploadProgress.phase === "processing"
                  ? tr(`正在写入“${uploadProgress.vaultName}”`, `Saving into “${uploadProgress.vaultName}”`)
                  : tr(`正在上传到“${uploadProgress.vaultName}”`, `Uploading into “${uploadProgress.vaultName}”`)}
              </span>
              {uploadProgress.currentFile && (
                <span className="hidden truncate text-[11px] font-normal text-ink-3 sm:inline">· {uploadProgress.currentFile}</span>
              )}
            </span>
            <span className="flex shrink-0 items-center gap-2.5 tabular-nums text-ink-2">
              <span>
                {uploadProgress.done.toLocaleString(locale)} / {uploadProgress.total.toLocaleString(locale)}
                <span className="ml-1.5 text-ink-3">({Math.round(uploadProgress.fraction * 100)}%)</span>
              </span>
              <button
                type="button"
                onClick={() => uploadAbortRef.current?.abort()}
                className="rounded-lg border border-hairline bg-surface px-2 py-0.5 text-[11px] font-medium text-ink-2 transition hover:bg-hover hover:text-ink"
              >
                {tr("取消", "Cancel")}
              </button>
            </span>
          </div>
          <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-hairline">
            <div
              className="h-full origin-left rounded-full bg-accent transition-transform duration-150 ease-out"
              style={{ transform: `scaleX(${Math.max(0.02, uploadProgress.fraction)})` }}
            />
          </div>
        </div>
      )}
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
      {section === "photos" && !trip && selectedVaultId === "all" && !selecting && items.length > 0 && (
        <MemoriesStrip key={trashKey} onPlay={playSlides} onOpen={(ids, index) => setLightbox({ ids, index, nonce: 0 })} />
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
            <span className="rounded-full bg-warm px-1.5 py-[1px] text-[11px] font-semibold tabular-nums text-white">{n.badge.toLocaleString(locale)}</span>
          ) : (
            <span className="text-[11px] tabular-nums text-ink-3">{n.badge.toLocaleString(locale)}</span>
          ))}
      </button>
    );
  };

  return (
    <div className="mora-safe-frame flex h-full flex-col overflow-hidden bg-canvas text-ink">
      {readOnly && (
        <div className="shrink-0 truncate bg-bar px-4 py-1 text-center text-[11px] tracking-wide text-bar-fg opacity-90">
          {tr("演示模式（只读）· 可浏览图库、搜索与试用暗房，更改不会保存", "Read-only demo · Browse, search, and try the darkroom; changes are not saved")}
        </div>
      )}
    <div className="flex min-h-0 flex-1 overflow-hidden">
      {/* Sidebar */}
      <aside className="hidden h-full w-56 shrink-0 flex-col border-r border-hairline bg-sidebar px-3 py-4 md:flex">
        <button onClick={() => go("photos")} className="flex items-center gap-2.5 px-2 pb-5 text-left">
          <img src="/mora-icon.svg" alt="Mora" className="h-8 w-8 rounded-xl" />
          <div className="text-sm font-semibold leading-tight tracking-tight">Mora Photos</div>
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
              {tr("设置", "Settings")}
            </span>
          </button>
          <ThemeLangDock stretch />
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        {/* Top bar */}
        <header className="flex items-center justify-between gap-3 px-4 py-2.5 sm:px-5 sm:py-3">
          <SearchBox search={search} command={
            <button
              type="button"
              onClick={() => setAssistantOpen(true)}
              title={tr("快捷命令", "Command bar")}
              className="inline-flex shrink-0 items-center gap-0.5 rounded-lg border border-hairline px-1.5 py-0.5 text-[11px] text-ink-3 transition hover:border-hairline-strong hover:text-ink"
            >
              {isMac ? <Command className="h-3 w-3" /> : "Ctrl "}K
            </button>
          } />
          <div className="flex shrink-0 items-center gap-2">
            <IndexingPill state={vision} onState={setVision} />
            {auth.auth_disabled ? (
              users.length > 0 && (
                <select
                  value={activeUserId}
                  onChange={(e) => setSwitchUserId(e.target.value)}
                  className="rounded-lg border border-hairline bg-surface px-2.5 py-1.5 text-xs font-medium text-ink"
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
                <span className="flex h-6 w-6 items-center justify-center rounded-full bg-accent text-[11px] font-semibold text-white">
                  {(me?.display_name ?? "?").slice(0, 1).toUpperCase()}
                </span>
                <span className="hidden text-xs font-medium sm:inline">{me?.display_name}</span>
                <button
                  onClick={() =>
                    api("/auth/logout", { method: "POST" }).finally(() => {
                      idbTimers.forEach((t) => clearTimeout(t));
                      idbTimers.clear();
                      clearMemCaches();
                      idbClearAll().finally(onAuthChanged);
                    })
                  }
                  className="rounded-full p-1 text-ink-3 transition hover:bg-hover hover:text-ink"
                  title={tr("退出登录", "Sign out")}
                >
                  <LogOut className="h-3.5 w-3.5" />
                </button>
              </div>
            )}
          </div>
        </header>

        <div className="mora-mobile-nav mora-scroll order-last flex shrink-0 items-center gap-1 overflow-x-auto border-t border-hairline bg-canvas px-4 pt-2 text-xs md:hidden">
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
                active={!slideshow && !lightbox && compareItems.length < 2}
                density={density}
                header={timelineHeader}
                loading={!timelineReady}
                scrollKey={`${section}:${selectedVaultId}:${trip ?? ""}`}
                emptyState={
                  <div className="flex flex-col items-center justify-center py-24 text-center">
                    {section === "photos" ? (
                      <>
                        <ImageIcon className="h-8 w-8 text-ink-3" />
                        <p className="mt-3 text-sm font-medium text-ink">{tr("还没有照片", "No photos yet")}</p>
                        <p className="mt-1 text-xs text-ink-3">
                          {tr("将照片或文件夹拖到页面任意位置，或点击下方按钮上传。", "Drop photos or folders anywhere here, or upload from your device.")}
                        </p>
                        {!readOnly && (
                          <div className="mora-mutate mt-4 flex flex-wrap items-center justify-center gap-2">
                            <button
                              onClick={() => uploadRef.current?.click()}
                              className="inline-flex items-center gap-1.5 rounded-lg bg-ink px-3.5 py-2 text-xs font-medium text-canvas transition hover:opacity-90 active:scale-[0.98]"
                            >
                              <Upload className="h-3.5 w-3.5" />
                              {tr("上传照片", "Upload Photos")}
                            </button>
                            <button
                              onClick={() => go("compute")}
                              className="inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-3.5 py-2 text-xs font-medium text-ink transition hover:bg-hover active:scale-[0.98]"
                            >
                              {tr("在设置中扫描目录", "Scan Folder in Settings")}
                            </button>
                          </div>
                        )}
                      </>
                    ) : section === "favorites" ? (
                      <>
                        <Heart className="h-8 w-8 text-ink-3" />
                        <p className="mt-3 text-sm font-medium text-ink">{tr("还没有收藏的照片", "No favorites yet")}</p>
                        <p className="mt-1 text-xs text-ink-3">
                          {tr("在照片灯箱或批量栏中点击心形图标，即可把喜欢的照片收到这里。", "Tap the heart on any photo to keep your favorites here.")}
                        </p>
                      </>
                    ) : (
                      <>
                        <EyeOff className="h-8 w-8 text-ink-3" />
                        <p className="mt-3 text-sm font-medium text-ink">{tr("没有隐藏的照片", "No hidden photos")}</p>
                        <p className="mt-1 text-xs text-ink-3">
                          {tr("隐藏的照片不会出现在主时间线中，可随时在此恢复。", "Hidden photos stay off your main timeline and can be restored anytime.")}
                        </p>
                      </>
                    )}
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
                renderBatchBar={(sel, clear) => (
                  <BatchBar
                    selected={sel}
                    albums={albums}
                    clipLabel={clip?.label}
                    hiddenView={isHiddenView}
                    downloading={downloadingZip}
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
                    onCompare={sel.length >= 2 && sel.length <= 4 ? () => setCompareItems(sel) : undefined}
                    onDownload={() => downloadItems(sel)}
                    onFavorite={async () => {
                      const n = await batch("favorite", sel.map((s) => s.id));
                      if (n) markFavorite(sel, true);
                      notify(tr(`已收藏 ${n} 张`, `Favorited ${n}`));
                      loadTimeline();
                    }}
                    onAlbum={async (album) => {
                      const n = await batch("add_to_album", sel.map((s) => s.id), { album_id: album.id });
                      notify(tr(`已将 ${n} 张加入“${album.title}”`, `Added ${n} to “${album.title}”`));
                      refreshAll();
                    }}
                    onCreateAlbumAndAdd={async (title) => {
                      if (!title.trim() || !activeUserId) return;
                      const created = await api<Album>("/albums", {
                        body: {
                          title: title.trim(),
                          description: "",
                          created_by_user_id: activeUserId,
                          asset_ids: sel.map((s) => s.id),
                        },
                      });
                      notify(tr(`已创建相册“${created.title}”并加入 ${sel.length} 张`, `Created “${created.title}” with ${sel.length} photo(s)`));
                      refreshAll();
                    }}
                    onAddTags={async (tags) => {
                      const n = await batch("add_tags", sel.map((s) => s.id), { tags });
                      if (n) {
                        sel.forEach((s) => invalidateAsset(s.id, s.stack_id));
                        notify(tr(`已为 ${n} 张照片添加标签`, `Added tags to ${n} photo(s)`));
                        loadTimeline();
                      }
                    }}
                    onShiftTime={async (minutes) => {
                      const n = await batch("shift_time_minutes", sel.map((s) => s.id), { minutes });
                      if (n) {
                        sel.forEach((s) => invalidateAsset(s.id, s.stack_id));
                        const sign = minutes >= 0 ? "+" : "";
                        notify(tr(`已调整 ${n} 张照片时间（${sign}${minutes} 分钟）`, `Shifted time for ${n} photo(s) (${sign}${minutes} min)`));
                        loadTimeline();
                      }
                    }}
                    onSetLocation={async (latitude, longitude) => {
                      const n = await batch("set_location", sel.map((s) => s.id), { latitude, longitude });
                      if (n) {
                        sel.forEach((s) => invalidateAsset(s.id, s.stack_id));
                        notify(tr(`已为 ${n} 张照片设置拍摄位置`, `Updated location for ${n} photo(s)`));
                        loadTimeline();
                        refreshStats();
                      }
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
              {section === "explore" && <ExploreSearchView search={search} onOpen={(ids, index) => setLightbox({ ids, index, nonce: 0 })} />}
              {section === "people" && (
                <PeoplePetsView cacheScope={scope} selectedEntityId={selectedEntityId} onSelectEntityId={setSelectedEntityId} onOpenAsset={openAssets} onToast={notify} />
              )}
              {section === "map" && (
                <Suspense fallback={<div className="h-[calc(100vh-12rem)] animate-pulse rounded-2xl bg-surface-2" />}>
                  <MapView onOpenAsset={openAssets} onOpenIds={(ids, index) => setLightbox({ ids, index, nonce: (lightbox?.nonce ?? 0) + 1 })} />
                </Suspense>
              )}
              {section === "albums" && (
                <AlbumsView
                  cacheScope={scope}
                  reloadKey={albumsReloadKey}
                  albums={albums}
                  sharedLinks={sharedLinks}
                  activeUserId={activeUserId}
                  readOnly={readOnly}
                  active={!slideshow && !lightbox && !assistantOpen}
                  onPlay={playSlides}
                  onRefresh={refreshAll}
                  onOpenAsset={openAssets}
                  onToast={notify}
                  catalog={catalog}
                  vaults={vaults}
                  onOpenInbox={() => go("reviews")}
                  onOpenSettings={() => go("compute")}
                />
              )}
              {section === "duplicates" && !readOnly && (
                <DuplicatesView
                  reloadKey={trashKey}
                  onOpen={(ids, index) => setLightbox({ ids, index, nonce: 0 })}
                  onTrash={trashDuplicates}
                  onToast={notify}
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
                        ? tr(`正在分析 ${vs.total.toLocaleString(locale)} 张照片`, `Analyzing ${vs.total.toLocaleString(locale)} photos`)
                        : tr("所有照片都已完成分析", "All photos are already analyzed")
                    );
                  }}
                  onToast={notify}
                />
              )}
            </div>
          </main>
        )}
      </div>

      <SlideshowModal show={slideshow} onClose={() => setSlideshow(null)} />
      {lightboxPresence.mounted && lb && (
        <LightboxDarkroom
          key={lb.nonce}
          onPlay={playSlides}
          onJumpToPlace={(query) => {
            setLightbox(null);
            search.clear();
            search.update({ query });
            go("explore");
          }}
          presence={lightboxPresence.state}
          ids={lb.ids}
          index={lb.index}
          onIndex={(index) => setLightbox((lb) => (lb ? { ...lb, index } : lb))}
          albums={albums}
          activeUserId={activeUserId}
          catalog={catalog}
          onlineGpu={onlineGpu}
          onClose={() => {
            setLightbox(null);
            if (section === "explore") search.focusInput();
          }}
          onChanged={() => {
            loadTimeline();
            refreshStats();
            setAlbumsReloadKey((k) => k + 1);
            api<Album[]>("/albums").then(setAlbums).catch(() => {});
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
          onJumpToAlbum={() => {
            setLightbox(null);
            go("albums");
          }}
          onToast={notify}
          readOnly={readOnly}
          deepLink={lb.deepLink}
          getSeed={getSeed}
        />
      )}

      <CompareModal
        open={compareItems.length >= 2}
        items={compareItems.map((c) => itemById.get(c.id) ?? c)}
        readOnly={readOnly}
        onClose={() => setCompareItems([])}
        onToggleFavorite={toggleFavorite}
        onRate={async (item, rating) => {
          try {
            await api(`/assets/${item.id}`, { method: "PATCH", body: { actor_user_id: activeUserId, rating } });
            invalidateAsset(item.id, item.stack_id);
            notify(rating ? tr(`已标 ${rating} 星`, `Rated ${rating} star${rating > 1 ? "s" : ""}`) : tr("已清除评分", "Cleared rating"));
          } catch (e) {
            handleError(e);
          }
        }}
        onTrash={async (item) => {
          await trash([item]);
          setCompareItems((prev) => prev.filter((x) => x.id !== item.id));
        }}
        onOpenLightbox={(item) => {
          setCompareItems([]);
          const idx = visibleItems.findIndex((x) => x.id === item.id);
          setLightbox({
            ids: idx >= 0 ? visibleItems.map((x) => x.id) : [item.id],
            index: idx >= 0 ? idx : 0,
            nonce: (lightbox?.nonce ?? 0) + 1,
          });
        }}
      />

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
        <div className="mora-toast fixed bottom-6 left-1/2 z-[70] flex -translate-x-1/2 items-center gap-3 rounded-2xl bg-bar py-2 pl-4 pr-2 text-xs text-bar-fg shadow-2xl">
          <RotateCcw className="h-3.5 w-3.5 text-white/60" />
          <span>{undo.label}</span>
          <button onClick={doUndo} className="rounded-lg bg-white/12 px-2.5 py-1 font-semibold transition hover:bg-white/20 active:scale-[0.98]">
            {tr("撤销", "Undo")} <span className="ml-1 font-normal text-white/50">{isMac ? "⌘Z" : "Ctrl+Z"}</span>
          </button>
          <button onClick={() => setUndo(null)} className="rounded-lg p-1 text-white/40 transition hover:text-white">
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}
      {toast && (
        <div
          key={toast.id}
          className={`mora-toast fixed left-1/2 z-[70] max-w-[90vw] -translate-x-1/2 truncate rounded-2xl bg-surface px-4 py-2.5 text-xs text-ink shadow-xl ring-1 ring-hairline-strong transition-[bottom] duration-200 ease-out ${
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
  downloading,
  curate,
  onClear,
  onCompare,
  onDownload,
  onFavorite,
  onAlbum,
  onCreateAlbumAndAdd,
  onAddTags,
  onShiftTime,
  onSetLocation,
  onPaste,
  onToggleHide,
  onTrash,
}: {
  selected: TimelineItem[];
  albums: Album[];
  clipLabel?: string;
  hiddenView: boolean;
  downloading?: boolean;
  curate: React.ReactNode;
  onClear: () => void;
  onCompare?: () => void;
  onDownload: () => void;
  onFavorite: () => void;
  onAlbum: (a: Album) => void;
  onCreateAlbumAndAdd: (title: string) => Promise<void>;
  onAddTags: (tags: string[]) => Promise<void>;
  onShiftTime: (minutes: number) => Promise<void>;
  onSetLocation: (lat: number, lng: number) => Promise<void>;
  onPaste: () => void;
  onToggleHide: () => void;
  onTrash: () => void;
}) {
  const { tr } = useI18n();
  const [albumsOpen, setAlbumsOpen] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  const [subPanel, setSubPanel] = useState<"tags" | "time" | "location" | null>(null);
  const [newAlbumTitle, setNewAlbumTitle] = useState("");
  const [creatingAlbum, setCreatingAlbum] = useState(false);
  const [tagsInput, setTagsInput] = useState("");
  const [minutesInput, setMinutesInput] = useState("60");
  const [latInput, setLatInput] = useState("");
  const [lngInput, setLngInput] = useState("");
  const [working, setWorking] = useState(false);
  const albumRef = useRef<HTMLDivElement | null>(null);
  const moreRef = useRef<HTMLDivElement | null>(null);
  useDismiss(albumRef, albumsOpen, () => setAlbumsOpen(false));
  useDismiss(moreRef, moreOpen, () => {
    setMoreOpen(false);
    setSubPanel(null);
  });

  const btn = "inline-flex shrink-0 items-center gap-1.5 rounded-lg px-2.5 py-1.5 transition hover:bg-white/12 active:scale-[0.98]";
  const fieldCls =
    "min-w-0 flex-1 rounded-lg border border-white/10 bg-white/10 px-2 py-1 text-xs text-white outline-none placeholder:text-white/45 focus:border-white/30";

  async function submitTags(e: React.FormEvent) {
    e.preventDefault();
    const tags = Array.from(
      new Set(
        tagsInput
          .split(/[,，\s]+/)
          .map((t) => t.trim().replace(/^#/, "").toLowerCase())
          .filter(Boolean)
      )
    );
    if (!tags.length || working) return;
    setWorking(true);
    try {
      await onAddTags(tags);
      setTagsInput("");
      setSubPanel(null);
      setMoreOpen(false);
    } finally {
      setWorking(false);
    }
  }

  async function submitShift(minutes: number) {
    if (!Number.isFinite(minutes) || minutes === 0 || working) return;
    setWorking(true);
    try {
      await onShiftTime(Math.round(minutes));
      setSubPanel(null);
      setMoreOpen(false);
    } finally {
      setWorking(false);
    }
  }

  function onBatchLatChange(val: string) {
    const parts = val.split(/[,，\s]+/).filter(Boolean);
    if (parts.length === 2 && Number.isFinite(Number(parts[0])) && Number.isFinite(Number(parts[1]))) {
      setLatInput(parts[0]);
      setLngInput(parts[1]);
      return;
    }
    setLatInput(val);
  }

  async function submitLocation(e: React.FormEvent) {
    e.preventDefault();
    const lat = Number(latInput.trim());
    const lng = Number(lngInput.trim());
    if (!Number.isFinite(lat) || !Number.isFinite(lng) || lat < -90 || lat > 90 || lng < -180 || lng > 180 || working) return;
    setWorking(true);
    try {
      await onSetLocation(lat, lng);
      setLatInput("");
      setLngInput("");
      setSubPanel(null);
      setMoreOpen(false);
    } finally {
      setWorking(false);
    }
  }

  return (
    <div className="mora-toast absolute bottom-5 left-1/2 z-40 flex w-max max-w-[calc(100%-24px)] -translate-x-1/2 items-center gap-1 rounded-2xl bg-bar px-2.5 py-2 text-xs text-bar-fg shadow-2xl ring-1 ring-white/10 backdrop-blur-md">
      <span className="mr-1 shrink-0 whitespace-nowrap px-1.5 font-semibold tabular-nums">{tr(`已选 ${selected.length} 张`, `${selected.length} selected`)}</span>
      <button
        disabled={downloading}
        onClick={onDownload}
        className="inline-flex shrink-0 items-center gap-1.5 rounded-lg bg-white px-3 py-1.5 font-semibold text-darkroom-ink transition hover:bg-white/90 active:scale-[0.98] disabled:opacity-60"
        title={selected.length > 1 ? tr("打包下载 ZIP", "Download as ZIP") : tr("下载原文件", "Download original")}
      >
        {downloading ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Download className="h-3.5 w-3.5" />}
        {downloading ? tr("打包中…", "Zipping…") : tr("下载", "Download")}
      </button>
      {onCompare && (
        <button onClick={onCompare} className={btn} title={tr("并排对比选中照片", "Compare selected photos side by side")}>
          <Columns2 className="h-3.5 w-3.5" /> <span className="hidden sm:inline">{tr("对比", "Compare")}</span>
        </button>
      )}
      <div ref={albumRef} className="mora-mutate relative shrink-0">
        <button onClick={() => setAlbumsOpen((v) => !v)} className={btn}>
          <FolderPlus className="h-3.5 w-3.5" /> <span className="hidden sm:inline">{tr("相册", "Album")}</span>
        </button>
        {albumsOpen && (
          <div className="mora-popover absolute bottom-full left-0 z-50 mb-2 w-60 rounded-xl border border-white/10 bg-darkroom-elevated p-1.5 text-white shadow-xl">
            <form
              onSubmit={async (e) => {
                e.preventDefault();
                if (!newAlbumTitle.trim() || creatingAlbum) return;
                setCreatingAlbum(true);
                try {
                  await onCreateAlbumAndAdd(newAlbumTitle);
                  setNewAlbumTitle("");
                  setAlbumsOpen(false);
                } finally {
                  setCreatingAlbum(false);
                }
              }}
              className="mb-1 flex items-center gap-1 border-b border-white/10 pb-1.5"
            >
              <input
                value={newAlbumTitle}
                onChange={(e) => setNewAlbumTitle(e.target.value)}
                placeholder={tr("+ 新建相册…", "+ New album…")}
                className="min-w-0 flex-1 rounded-lg bg-white/10 px-2 py-1 text-xs text-white outline-none placeholder:text-white/45 focus:bg-white/15"
              />
              <button
                type="submit"
                disabled={!newAlbumTitle.trim() || creatingAlbum}
                className="rounded-lg bg-white/15 p-1 text-white transition hover:bg-white/25 disabled:opacity-35"
                title={tr("新建并加入", "Create and add")}
              >
                <Plus className="h-3.5 w-3.5" />
              </button>
            </form>
            <div className="mora-scroll max-h-52 overflow-y-auto">
              {albums.length === 0 && <div className="px-2.5 py-2 text-white/45">{tr("还没有相册", "No albums yet")}</div>}
              {albums.map((a) => (
                <button
                  key={a.id}
                  onClick={() => {
                    setAlbumsOpen(false);
                    onAlbum(a);
                  }}
                  className="block w-full truncate rounded-lg px-2.5 py-1.5 text-left transition hover:bg-white/10"
                >
                  {a.title}
                </button>
              ))}
            </div>
          </div>
        )}
      </div>
      <button onClick={onFavorite} className={`mora-mutate ${btn}`}>
        <Heart className="h-3.5 w-3.5" /> <span className="hidden sm:inline">{tr("收藏", "Favorite")}</span>
      </button>
      <div ref={moreRef} className="mora-mutate relative shrink-0">
        <button
          onClick={() => {
            setMoreOpen((v) => !v);
            setSubPanel(null);
          }}
          className={btn}
          title={tr("更多操作", "More actions")}
        >
          <MoreHorizontal className="h-4 w-4" />
        </button>
        {moreOpen && (
          <div className="mora-popover absolute bottom-full right-0 z-50 mb-2 w-64 space-y-0.5 rounded-xl border border-white/10 bg-darkroom-elevated p-1.5 text-white shadow-xl">
            <button
              type="button"
              onClick={() => setSubPanel((p) => (p === "tags" ? null : "tags"))}
              className={`flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition ${subPanel === "tags" ? "bg-white/12 text-white" : "hover:bg-white/10"}`}
            >
              <Tag className="h-3.5 w-3.5 text-darkroom-warm" />
              {tr("添加标签", "Add tags")}
            </button>
            {subPanel === "tags" && (
              <form onSubmit={submitTags} className="flex items-center gap-1 px-1.5 pb-1.5 pt-1">
                <input
                  autoFocus
                  value={tagsInput}
                  onChange={(e) => setTagsInput(e.target.value)}
                  placeholder={tr("空格或逗号分隔…", "Comma or space separated…")}
                  className={fieldCls}
                />
                <button
                  type="submit"
                  disabled={!tagsInput.trim() || working}
                  className="shrink-0 rounded-lg bg-darkroom-warm px-2.5 py-1 text-xs font-semibold text-darkroom-ink transition hover:bg-darkroom-warm-soft disabled:opacity-40"
                >
                  {tr("添加", "Add")}
                </button>
              </form>
            )}

            <button
              type="button"
              onClick={() => setSubPanel((p) => (p === "time" ? null : "time"))}
              className={`flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition ${subPanel === "time" ? "bg-white/12 text-white" : "hover:bg-white/10"}`}
            >
              <Clock className="h-3.5 w-3.5 text-darkroom-warm" />
              {tr("批量调整时间", "Shift time")}
            </button>
            {subPanel === "time" && (
              <div className="space-y-1.5 px-1.5 pb-1.5 pt-1">
                <div className="grid grid-cols-4 gap-1">
                  {(
                    [
                      [-60, "-1h"],
                      [60, "+1h"],
                      [-1440, "-1d"],
                      [1440, "+1d"],
                    ] as const
                  ).map(([m, label]) => (
                    <button
                      key={label}
                      type="button"
                      disabled={working}
                      onClick={() => submitShift(m)}
                      className="rounded-lg bg-white/10 py-1 text-xs font-medium text-white/90 transition hover:bg-white/20 disabled:opacity-40"
                    >
                      {label}
                    </button>
                  ))}
                </div>
                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    submitShift(Number(minutesInput));
                  }}
                  className="flex items-center gap-1"
                >
                  <input
                    type="number"
                    value={minutesInput}
                    onChange={(e) => setMinutesInput(e.target.value)}
                    placeholder={tr("偏移分钟", "Minutes")}
                    className={fieldCls}
                  />
                  <span className="shrink-0 text-[11px] text-white/50">{tr("分", "min")}</span>
                  <button
                    type="submit"
                    disabled={!minutesInput.trim() || Number(minutesInput) === 0 || working}
                    className="shrink-0 rounded-lg bg-darkroom-warm px-2.5 py-1 text-xs font-semibold text-darkroom-ink transition hover:bg-darkroom-warm-soft disabled:opacity-40"
                  >
                    {tr("应用", "Apply")}
                  </button>
                </form>
              </div>
            )}

            <button
              type="button"
              onClick={() => setSubPanel((p) => (p === "location" ? null : "location"))}
              className={`flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition ${subPanel === "location" ? "bg-white/12 text-white" : "hover:bg-white/10"}`}
            >
              <MapPin className="h-3.5 w-3.5 text-darkroom-warm" />
              {tr("批量设置地点", "Set location")}
            </button>
            {subPanel === "location" && (
              <form onSubmit={submitLocation} className="space-y-1.5 px-1.5 pb-1.5 pt-1">
                <div className="flex gap-1">
                  <input
                    autoFocus
                    value={latInput}
                    onChange={(e) => onBatchLatChange(e.target.value)}
                    placeholder={tr("纬度或 lat, lng", "Lat or lat, lng")}
                    className={fieldCls}
                  />
                  <input
                    value={lngInput}
                    onChange={(e) => setLngInput(e.target.value)}
                    placeholder={tr("经度", "Lng")}
                    className="w-20 rounded-lg border border-white/10 bg-white/10 px-2 py-1 text-xs text-white outline-none placeholder:text-white/45 focus:border-white/30"
                  />
                </div>
                <button
                  type="submit"
                  disabled={!latInput.trim() || !lngInput.trim() || working}
                  className="w-full rounded-lg bg-darkroom-warm py-1 text-xs font-semibold text-darkroom-ink transition hover:bg-darkroom-warm-soft disabled:opacity-40"
                >
                  {tr("应用位置", "Apply location")}
                </button>
              </form>
            )}

            <div className="mx-1.5 my-1 h-px bg-white/10" />

            <button
              onClick={() => {
                setMoreOpen(false);
                onToggleHide();
              }}
              className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition hover:bg-white/10"
            >
              {hiddenView ? <Eye className="h-3.5 w-3.5" /> : <EyeOff className="h-3.5 w-3.5" />}
              {hiddenView ? tr("恢复到时间线", "Show in timeline") : tr("从时间线隐藏", "Hide from timeline")}
            </button>
            {clipLabel && (
              <button
                onClick={() => {
                  setMoreOpen(false);
                  onPaste();
                }}
                className="flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-darkroom-warm-soft transition hover:bg-white/10"
              >
                <ClipboardPaste className="h-3.5 w-3.5 shrink-0" />
                <span className="truncate">{tr(`粘贴配方：${clipLabel}`, `Paste: ${clipLabel}`)}</span>
              </button>
            )}
            <div className="px-1 pt-1">{curate}</div>
          </div>
        )}
      </div>
      <button onClick={onTrash} className={`mora-mutate ${btn} text-danger`} title={tr("移入回收站 (⌫)", "Move to Trash (⌫)")}>
        <Trash2 className="h-3.5 w-3.5" />
      </button>
      <button onClick={onClear} className="ml-0.5 shrink-0 rounded-lg p-1 text-white/50 transition hover:bg-white/10 hover:text-white" title={tr("取消选择 (Esc)", "Clear selection (Esc)")}>
        <X className="h-4 w-4" />
      </button>
    </div>
  );
}
