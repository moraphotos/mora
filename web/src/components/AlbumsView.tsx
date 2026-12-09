import { useCallback, useEffect, useState } from "react";
import {
  ArrowLeft,
  ChevronLeft,
  ChevronRight,
  Copy,
  Download,
  FolderSync,
  Images,
  Languages,
  Link2,
  Monitor,
  Moon,
  Plus,
  Share2,
  Sun,
  Trash2,
  X,
} from "lucide-react";
import { Album, Asset, SharedLink, Vault } from "../types";
import { api, downloadAssets, downloadUrl, media } from "../api";
import { DarkroomCatalog } from "../darkroom";
import { RollOfFilm } from "./RollOfFilm";
import { CurateWithAI } from "./CurateWithAI";
import { useI18n } from "../i18n";
import { useTheme } from "../theme";

interface AlbumsViewProps {
  albums: Album[];
  sharedLinks: SharedLink[];
  activeUserId: string;
  onRefresh: () => Promise<void>;
  onOpenAsset: (asset: Asset, list: Asset[]) => void;
  onToast: (msg: string) => void;
  catalog: DarkroomCatalog;
  vaults: Vault[];
  onOpenInbox: () => void;
  onOpenSettings: () => void;
}

const BTN_PRIMARY =
  "inline-flex items-center gap-1.5 rounded-xl bg-ink px-3.5 py-2 text-xs font-medium text-canvas transition hover:opacity-90 disabled:opacity-40";
const BTN_SECONDARY =
  "inline-flex items-center gap-1.5 rounded-xl border border-hairline bg-surface px-3 py-2 text-xs font-medium text-ink transition hover:bg-hover disabled:opacity-40";
const BTN_DANGER =
  "inline-flex items-center gap-1.5 rounded-xl border border-danger/25 bg-danger/10 px-3 py-2 text-xs font-medium text-danger transition hover:bg-danger/15";
const INPUT =
  "rounded-xl border border-hairline bg-surface-2 px-3 py-2 text-xs text-ink outline-none transition placeholder:text-ink-3 focus:border-accent/60";
const TILE_ACTION =
  "inline-flex items-center gap-1 rounded-full bg-black/60 px-2 py-0.5 text-[10px] font-medium text-white backdrop-blur transition hover:bg-black/75";

const fileName = (a: Asset) => a.rel_path.split("/").pop() ?? a.rel_path;
const toDownload = (list: Asset[]) => list.map((a) => ({ id: a.id, original_filename: fileName(a) }));

export function AlbumsView({
  albums,
  sharedLinks,
  activeUserId,
  onRefresh,
  onOpenAsset,
  onToast,
  catalog,
  vaults,
  onOpenInbox,
  onOpenSettings,
}: AlbumsViewProps) {
  const { tr, locale } = useI18n();
  const n = (v: number) => v.toLocaleString(locale);
  const photos = (count: number) => tr(`${n(count)} 张`, `${n(count)} ${count === 1 ? "photo" : "photos"}`);
  const [activeAlbumId, setActiveAlbumId] = useState<string | null>(null);
  const [albumAssets, setAlbumAssets] = useState<Asset[]>([]);
  const [newTitle, setNewTitle] = useState("");
  const [newDesc, setNewDesc] = useState("");
  const [creating, setCreating] = useState(false);

  const activeAlbum = albums.find((a) => a.id === activeAlbumId) ?? null;

  const loadAlbumAssets = useCallback(async (albumId: string) => {
    const list: Asset[] = await fetch(`/api/v1/albums/${albumId}/assets`).then((r) => r.json());
    setAlbumAssets(list);
  }, []);

  useEffect(() => {
    if (activeAlbumId) {
      loadAlbumAssets(activeAlbumId).catch(() => setAlbumAssets([]));
      // index follows your eyes: vision-index this album first
      api("/vision/prioritize", { body: { album_id: activeAlbumId } }).catch(() => {});
    }
  }, [activeAlbumId, loadAlbumAssets]);

  async function handleCreateAlbum(e: React.FormEvent) {
    e.preventDefault();
    if (!newTitle.trim() || !activeUserId) return;
    setCreating(true);
    try {
      const res = await fetch("/api/v1/albums", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          title: newTitle.trim(),
          description: newDesc.trim(),
          created_by_user_id: activeUserId,
          asset_ids: [],
        }),
      });
      if (res.ok) {
        const title = newTitle.trim();
        setNewTitle("");
        setNewDesc("");
        onToast(tr(`已创建相册“${title}”`, `Created album “${title}”`));
        await onRefresh();
      }
    } finally {
      setCreating(false);
    }
  }

  async function handleAutoAlbums() {
    if (!activeUserId) return;
    const res = await fetch("/api/v1/albums/auto-from-folders", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ actor_user_id: activeUserId }),
    });
    if (res.ok) {
      const synced: Album[] = await res.json();
      onToast(tr(`已同步 ${n(synced.length)} 个文件夹相册`, `Synced ${n(synced.length)} folder ${synced.length === 1 ? "album" : "albums"}`));
      await onRefresh();
    }
  }

  async function handleShareAlbum(album: Album) {
    if (!activeUserId) return;
    const res = await fetch("/api/v1/share-links", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        title: album.title,
        album_id: album.id,
        allow_download: true,
        expires_in_days: 30,
        created_by_user_id: activeUserId,
      }),
    });
    if (res.ok) {
      const link: SharedLink = await res.json();
      const url = `${window.location.origin}/share/${link.token}`;
      navigator.clipboard?.writeText(url).catch(() => {});
      onToast(tr(`已创建并复制公开分享链接：${url}`, `Public share link created & copied: ${url}`));
      await onRefresh();
    }
  }

  async function handleDeleteShareLink(id: string) {
    const res = await fetch(`/api/v1/share-links/${id}`, { method: "DELETE" });
    if (res.ok) {
      onToast(tr("已撤销公开分享链接", "Revoked public share link"));
      await onRefresh();
    }
  }

  async function handleRemoveFromAlbum(albumId: string, assetId: string) {
    const res = await fetch(`/api/v1/albums/${albumId}/assets/${assetId}`, { method: "DELETE" });
    if (res.ok) {
      await loadAlbumAssets(albumId);
      await onRefresh();
    }
  }

  async function handleDeleteAlbum(album: Album) {
    const res = await fetch(`/api/v1/albums/${album.id}`, { method: "DELETE" });
    if (res.ok) {
      setActiveAlbumId(null);
      onToast(tr(`已删除相册“${album.title}”（原片不受影响）`, `Deleted album “${album.title}” (originals untouched)`));
      await onRefresh();
    }
  }

  if (activeAlbum) {
    return (
      <div className="space-y-5 text-ink">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex min-w-0 items-center gap-3">
            <button onClick={() => setActiveAlbumId(null)} className={`${BTN_SECONDARY} py-1.5`}>
              <ArrowLeft className="h-3.5 w-3.5" />
              {tr("全部相册", "All Albums")}
            </button>
            <div className="min-w-0">
              <h1 className="truncate text-lg font-semibold">{activeAlbum.title}</h1>
              <p className="truncate text-xs text-ink-3">
                {photos(albumAssets.length)} · {activeAlbum.description || tr("家庭共享相册", "Shared family album")}
              </p>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <CurateWithAI
              scope={(() => {
                const vault_id = activeAlbum.vault_id ?? vaults.find((v) => v.kind === "shared")?.id ?? vaults[0]?.id;
                return vault_id ? { vault_id, album_id: activeAlbum.id } : null;
              })()}
              onToast={onToast}
              onOpenInbox={onOpenInbox}
              onOpenSettings={onOpenSettings}
            />
            <RollOfFilm
              target={{ album_id: activeAlbum.id }}
              title={activeAlbum.title}
              catalog={catalog}
              onToast={onToast}
              onDone={() => {
                loadAlbumAssets(activeAlbum.id).catch(() => {});
                onRefresh();
              }}
            />
            <button
              disabled={albumAssets.length === 0}
              onClick={() => {
                downloadAssets(toDownload(albumAssets));
                onToast(tr(`正在下载 ${photos(albumAssets.length)}原片`, `Downloading ${photos(albumAssets.length)}`));
              }}
              className={BTN_SECONDARY}
            >
              <Download className="h-3.5 w-3.5" />
              {tr("下载全部", "Download all")}
            </button>
            <button onClick={() => handleShareAlbum(activeAlbum)} className={`mora-mutate ${BTN_PRIMARY}`}>
              <Share2 className="h-3.5 w-3.5" />
              {tr("创建公开分享链接", "Create Public Share Link")}
            </button>
            <button onClick={() => handleDeleteAlbum(activeAlbum)} className={`mora-mutate ${BTN_DANGER}`}>
              <Trash2 className="h-3.5 w-3.5" />
              {tr("删除相册", "Delete Album")}
            </button>
          </div>
        </div>

        {albumAssets.length === 0 ? (
          <div className="rounded-3xl border border-dashed border-hairline-strong bg-surface py-20 text-center text-xs text-ink-3">
            {tr("这个相册还没有照片。", "No photos in this album yet.")}
          </div>
        ) : (
          <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5">
            {albumAssets.map((a) => (
              <div
                key={a.id}
                onClick={() => onOpenAsset(a, albumAssets)}
                className="group relative cursor-pointer overflow-hidden rounded-2xl border border-hairline bg-surface transition hover:-translate-y-0.5 hover:shadow-md"
              >
                <div className="aspect-[4/3] overflow-hidden bg-surface-2">
                  <img src={media.thumb(a.id, 480)} alt={a.rel_path} loading="lazy" className="h-full w-full object-cover" />
                </div>
                <div className="absolute right-2 top-2 flex gap-1 opacity-0 transition group-hover:opacity-100">
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      downloadUrl(media.original(a.id), fileName(a));
                    }}
                    title={tr("下载原片", "Download original")}
                    className={TILE_ACTION}
                  >
                    <Download className="h-3 w-3" />
                    {tr("下载", "Download")}
                  </button>
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      handleRemoveFromAlbum(activeAlbum.id, a.id);
                    }}
                    title={tr("从相册移除", "Remove from album")}
                    className={`mora-mutate ${TILE_ACTION}`}
                  >
                    {tr("移除", "Remove")}
                  </button>
                </div>
                <div className="truncate px-2.5 py-2 text-[11px] font-medium text-ink-2">{fileName(a)}</div>
              </div>
            ))}
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="space-y-6 text-ink">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">{tr("相册与公开分享", "Albums & Public Sharing")}</h1>
          <p className="mt-0.5 text-xs text-ink-3">
            {tr("整理家庭旅行和合集，或通过会过期的公开链接分享。", "Organize household trips and collections, or share via expirable public links.")}
          </p>
        </div>
        <button onClick={handleAutoAlbums} className={`mora-mutate ${BTN_SECONDARY}`}>
          <FolderSync className="h-3.5 w-3.5 text-accent" />
          {tr("同步文件夹相册", "Sync Folder Albums")}
        </button>
      </div>

      {/* Create New Album Inline Bar */}
      <form onSubmit={handleCreateAlbum} className="mora-mutate flex flex-wrap items-center gap-2 rounded-2xl border border-hairline bg-surface p-3">
        <input
          value={newTitle}
          onChange={(e) => setNewTitle(e.target.value)}
          placeholder={tr("新相册名称（例如：京都之秋）…", "New album title (e.g. Autumn in Kyoto)…")}
          className={`min-w-[200px] flex-1 ${INPUT}`}
        />
        <input
          value={newDesc}
          onChange={(e) => setNewDesc(e.target.value)}
          placeholder={tr("描述（可选）…", "Optional description…")}
          className={`min-w-[180px] flex-1 ${INPUT}`}
        />
        <button type="submit" disabled={creating || !newTitle.trim()} className={`${BTN_PRIMARY} px-4`}>
          <Plus className="h-3.5 w-3.5" />
          {tr("创建相册", "Create Album")}
        </button>
      </form>

      {/* Albums Grid */}
      {albums.length === 0 ? (
        <div className="rounded-3xl border border-dashed border-hairline-strong bg-surface py-16 text-center text-xs text-ink-3">
          {tr("还没有相册。在上面新建一个，或同步文件夹相册。", "No albums yet. Create one above, or sync folder albums.")}
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
          {albums.map((alb) => (
            <div
              key={alb.id}
              onClick={() => setActiveAlbumId(alb.id)}
              className="group cursor-pointer overflow-hidden rounded-2xl border border-hairline bg-surface transition hover:-translate-y-0.5 hover:shadow-md"
            >
              <div className="aspect-[16/10] w-full overflow-hidden bg-surface-2">
                {alb.cover_asset_id ? (
                  <img
                    src={media.thumb(alb.cover_asset_id, 480)}
                    alt={alb.title}
                    loading="lazy"
                    className="h-full w-full object-cover transition duration-300 group-hover:scale-[1.03]"
                  />
                ) : (
                  <div className="flex h-full w-full items-center justify-center text-ink-3">
                    <Images className="h-8 w-8" />
                  </div>
                )}
              </div>
              <div className="flex items-center justify-between px-4 py-3">
                <div className="min-w-0">
                  <div className="truncate text-sm font-semibold text-ink">{alb.title}</div>
                  <div className="text-[11px] text-ink-3">{photos(alb.asset_count)}</div>
                </div>
                <button
                  onClick={(e) => {
                    e.stopPropagation();
                    handleShareAlbum(alb);
                  }}
                  title={tr("创建公开分享链接", "Create Public Share Link")}
                  className="mora-mutate rounded-lg p-1.5 text-ink-3 transition hover:bg-hover hover:text-accent"
                >
                  <Share2 className="h-4 w-4" />
                </button>
              </div>
            </div>
          ))}
        </div>
      )}

      {/* Active Public Share Links */}
      {sharedLinks.length > 0 && (
        <section className="rounded-2xl border border-hairline bg-surface p-5">
          <h2 className="flex items-center gap-2 text-sm font-semibold">
            <Link2 className="h-4 w-4 text-accent" />
            {tr(`有效的公开分享链接（${n(sharedLinks.length)}）`, `Active Public Share Links (${n(sharedLinks.length)})`)}
          </h2>
          <div className="mt-3 divide-y divide-hairline text-xs">
            {sharedLinks.map((link) => {
              const url = `${window.location.origin}/share/${link.token}`;
              return (
                <div key={link.id} className="flex flex-wrap items-center justify-between gap-2 py-2.5">
                  <div className="min-w-0">
                    <div className="font-medium">{link.title}</div>
                    <a href={url} target="_blank" rel="noreferrer" className="break-all font-mono text-[11px] text-accent hover:underline">
                      {url}
                    </a>
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button
                      onClick={() => {
                        navigator.clipboard?.writeText(url).catch(() => {});
                        onToast(tr("已复制分享链接", "Copied share URL"));
                      }}
                      className="inline-flex items-center gap-1 rounded-lg border border-hairline px-2.5 py-1 text-ink transition hover:bg-hover"
                    >
                      <Copy className="h-3 w-3" />
                      {tr("复制", "Copy")}
                    </button>
                    <button
                      onClick={() => handleDeleteShareLink(link.id)}
                      className="mora-mutate rounded-lg bg-danger/10 px-2.5 py-1 text-danger transition hover:bg-danger/15"
                    >
                      {tr("撤销", "Revoke")}
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        </section>
      )}
    </div>
  );
}

/** Compact theme + language switches for the standalone share page. */
function ShareToggles() {
  const { tr, lang, toggleLang } = useI18n();
  const { pref, cyclePref } = useTheme();
  const ThemeIcon = pref === "light" ? Sun : pref === "dark" ? Moon : Monitor;
  const themeLabel =
    pref === "light" ? tr("浅色", "Light") : pref === "dark" ? tr("深色", "Dark") : tr("跟随系统", "System");
  const BTN = "inline-flex h-8 items-center gap-1 rounded-lg border border-hairline bg-surface px-2 text-[11px] font-medium text-ink-2 transition hover:bg-hover hover:text-ink";
  return (
    <div className="flex items-center gap-1.5">
      <button onClick={cyclePref} title={tr(`主题：${themeLabel}`, `Theme: ${themeLabel}`)} className={BTN}>
        <ThemeIcon className="h-3.5 w-3.5" />
      </button>
      <button onClick={toggleLang} title={tr("切换到 English", "切换到中文")} className={BTN}>
        <Languages className="h-3.5 w-3.5" />
        {lang === "zh" ? "EN" : "中"}
      </button>
    </div>
  );
}

/** Standalone public read-only gallery rendered at `/share/<token>` */
export function PublicSharePage({ token }: { token: string }) {
  const { tr, locale } = useI18n();
  const [data, setData] = useState<{ link: SharedLink; assets: Asset[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<number | null>(null);

  useEffect(() => {
    fetch(`/api/v1/public/share/${token}`)
      .then(async (r) => {
        if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error ?? "");
        return r.json();
      })
      .then(setData)
      .catch((e) => setError(String(e.message ?? e)));
  }, [token]);

  const count = data?.assets.length ?? 0;
  const step = useCallback((d: number) => setOpen((i) => (i === null || !count ? i : (i + d + count) % count)), [count]);

  useEffect(() => {
    if (open === null) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(null);
      else if (e.key === "ArrowRight") step(1);
      else if (e.key === "ArrowLeft") step(-1);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, step]);

  if (error !== null) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-canvas p-6 text-ink">
        <div className="absolute right-4 top-4">
          <ShareToggles />
        </div>
        <div className="max-w-md rounded-3xl border border-hairline bg-surface p-8 text-center">
          <img src="/mora-icon.svg" alt="Mora" className="mx-auto h-12 w-12 rounded-xl" />
          <h1 className="mt-4 text-lg font-semibold">{tr("分享链接不可用", "Shared Link Unavailable")}</h1>
          <p className="mt-1 text-xs text-ink-3">{error || tr("链接无效或已过期", "Link invalid or expired")}</p>
        </div>
      </div>
    );
  }

  if (!data) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-canvas text-xs text-ink-3">
        {tr("正在加载分享的图库…", "Loading shared gallery…")}
      </div>
    );
  }

  const canDownload = !!data.link.allow_download;
  const current = open !== null ? data.assets[open] : null;
  const downloadOne = (a: Asset) => downloadUrl(media.original(a.id, token), fileName(a));

  return (
    <div className="min-h-screen bg-canvas text-ink">
      <header className="sticky top-0 z-10 border-b border-hairline bg-surface/90 px-4 py-3 backdrop-blur sm:px-6">
        <div className="mx-auto flex max-w-6xl items-center justify-between gap-3">
          <div className="flex min-w-0 items-center gap-3">
            <img src="/mora-icon.svg" alt="Mora" className="h-8 w-8 shrink-0 rounded-lg" />
            <div className="min-w-0">
              <h1 className="truncate text-base font-semibold">{data.link.title}</h1>
              <p className="truncate text-xs text-ink-3">
                {tr(
                  `通过 Mora Photos 分享 · ${count.toLocaleString(locale)} 张`,
                  `Shared via Mora Photos · ${count.toLocaleString(locale)} ${count === 1 ? "photo" : "photos"}`,
                )}
              </p>
            </div>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            {canDownload && count > 0 && (
              <button
                onClick={() => downloadAssets(toDownload(data.assets), token)}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-ink px-3 text-[11px] font-medium text-canvas transition hover:opacity-90"
              >
                <Download className="h-3.5 w-3.5" />
                <span className="hidden sm:inline">{tr("下载全部", "Download all")}</span>
              </button>
            )}
            <ShareToggles />
            <a
              href="/"
              className="hidden h-8 items-center rounded-lg border border-hairline bg-surface px-3 text-[11px] font-medium text-ink transition hover:bg-hover sm:inline-flex"
            >
              {tr("打开 Mora 图库", "Open Mora Library")}
            </a>
          </div>
        </div>
      </header>
      <main className="mx-auto max-w-6xl px-4 py-6 sm:px-6 sm:py-8">
        <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 sm:gap-4 lg:grid-cols-4">
          {data.assets.map((a, i) => (
            <div key={a.id} className="overflow-hidden rounded-2xl border border-hairline bg-surface">
              {a.media_type === "video" ? (
                <video
                  controls
                  playsInline
                  preload="none"
                  poster={media.thumb(a.id, 480, token)}
                  src={media.stream(a.id, token)}
                  className="aspect-[4/3] w-full bg-black object-cover"
                />
              ) : (
                <button onClick={() => setOpen(i)} className="block w-full bg-surface-2">
                  <img src={media.thumb(a.id, 480, token)} alt={a.rel_path} loading="lazy" className="aspect-[4/3] w-full object-cover" />
                </button>
              )}
              <div className="flex items-center justify-between gap-2 px-3 py-2 text-xs">
                <span className="min-w-0 truncate font-medium text-ink-2">{fileName(a)}</span>
                {canDownload && (
                  <button
                    onClick={() => downloadOne(a)}
                    title={tr("下载原片", "Download original")}
                    className="inline-flex shrink-0 items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] font-medium text-ink-3 transition hover:bg-hover hover:text-accent"
                  >
                    <Download className="h-3.5 w-3.5" />
                    {tr("下载", "Download")}
                  </button>
                )}
              </div>
            </div>
          ))}
        </div>
      </main>

      {current && (
        <div className="fixed inset-0 z-50 flex flex-col bg-black/92 text-white" onClick={() => setOpen(null)}>
          <div className="flex items-center justify-between gap-3 px-4 py-3 text-xs" onClick={(e) => e.stopPropagation()}>
            <span className="min-w-0 truncate font-medium text-white/80">
              {fileName(current)} <span className="text-white/45">· {(open ?? 0) + 1} / {count}</span>
            </span>
            <div className="flex shrink-0 items-center gap-1.5">
              {canDownload && (
                <button
                  onClick={() => downloadOne(current)}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-white/12 px-3 py-1.5 font-medium transition hover:bg-white/20"
                >
                  <Download className="h-3.5 w-3.5" />
                  {tr("下载", "Download")}
                </button>
              )}
              <button onClick={() => setOpen(null)} title={tr("关闭", "Close")} className="rounded-lg p-1.5 text-white/70 transition hover:bg-white/10 hover:text-white">
                <X className="h-4 w-4" />
              </button>
            </div>
          </div>
          <div className="relative flex min-h-0 flex-1 items-center justify-center px-4 pb-6">
            {current.media_type === "video" ? (
              <video
                key={current.id}
                controls
                playsInline
                poster={media.thumb(current.id, 1440, token)}
                src={media.stream(current.id, token)}
                onClick={(e) => e.stopPropagation()}
                className="max-h-full max-w-full rounded-lg"
              />
            ) : (
              <img
                key={current.id}
                src={media.thumb(current.id, 1440, token)}
                alt={current.rel_path}
                onClick={(e) => e.stopPropagation()}
                className="max-h-full max-w-full rounded-lg object-contain"
              />
            )}
            {count > 1 && (
              <>
                <button
                  onClick={(e) => (e.stopPropagation(), step(-1))}
                  title={tr("上一张", "Previous")}
                  className="absolute left-3 top-1/2 -translate-y-1/2 rounded-full bg-white/10 p-2 transition hover:bg-white/20"
                >
                  <ChevronLeft className="h-5 w-5" />
                </button>
                <button
                  onClick={(e) => (e.stopPropagation(), step(1))}
                  title={tr("下一张", "Next")}
                  className="absolute right-3 top-1/2 -translate-y-1/2 rounded-full bg-white/10 p-2 transition hover:bg-white/20"
                >
                  <ChevronRight className="h-5 w-5" />
                </button>
              </>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
