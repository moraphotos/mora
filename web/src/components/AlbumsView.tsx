import { useCallback, useEffect, useState } from "react";
import {
  ArrowLeft,
  Copy,
  Download,
  FolderSync,
  Images,
  Link2,
  Plus,
  Share2,
  Trash2,
} from "lucide-react";
import { Album, Asset, SharedLink, Vault } from "../types";
import { api, media } from "../api";
import { DarkroomCatalog } from "../darkroom";
import { RollOfFilm } from "./RollOfFilm";
import { CurateWithAI } from "./CurateWithAI";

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
        setNewTitle("");
        setNewDesc("");
        onToast(`Created album "${newTitle.trim()}"`);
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
      onToast(`Synced ${synced.length} folder albums cleanly`);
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
      onToast(`Public album share link created & copied: ${url}`);
      await onRefresh();
    }
  }

  async function handleDeleteShareLink(id: string) {
    const res = await fetch(`/api/v1/share-links/${id}`, { method: "DELETE" });
    if (res.ok) {
      onToast("Revoked public share link");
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
      onToast(`Deleted album "${album.title}" (originals untouched)`);
      await onRefresh();
    }
  }

  if (activeAlbum) {
    return (
      <div className="space-y-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-3">
            <button
              onClick={() => setActiveAlbumId(null)}
              className="inline-flex items-center gap-1 rounded-xl border border-black/10 bg-white px-3 py-1.5 text-xs font-medium hover:bg-neutral-50"
            >
              <ArrowLeft className="h-3.5 w-3.5" />
              All Albums
            </button>
            <div>
              <h1 className="text-lg font-semibold">{activeAlbum.title}</h1>
              <p className="text-xs text-neutral-500">
                {albumAssets.length} photos · {activeAlbum.description || "Shared family album"}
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
              onClick={() => handleShareAlbum(activeAlbum)}
              className="mora-mutate inline-flex items-center gap-1.5 rounded-xl bg-[#4E60EC] px-3.5 py-2 text-xs font-medium text-white hover:bg-[#3f4fd6]"
            >
              <Share2 className="h-3.5 w-3.5" />
              Create Public Share Link
            </button>
            <button
              onClick={() => handleDeleteAlbum(activeAlbum)}
              className="mora-mutate inline-flex items-center gap-1 rounded-xl border border-red-200 bg-red-50 px-3 py-2 text-xs font-medium text-red-600 hover:bg-red-100"
            >
              <Trash2 className="h-3.5 w-3.5" />
              Delete Album
            </button>
          </div>
        </div>

        <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5">
          {albumAssets.map((a) => (
            <div
              key={a.id}
              onClick={() => onOpenAsset(a, albumAssets)}
              className="group relative cursor-pointer overflow-hidden rounded-2xl border border-black/8 bg-white transition hover:-translate-y-0.5 hover:shadow-md"
            >
              <div className="aspect-[4/3] overflow-hidden bg-neutral-100">
                <img
                  src={`/api/v1/assets/${a.id}/thumb?size=480`}
                  alt={a.rel_path}
                  className="h-full w-full object-cover"
                />
              </div>
              <button
                onClick={(e) => {
                  e.stopPropagation();
                  handleRemoveFromAlbum(activeAlbum.id, a.id);
                }}
                title="Remove from album"
                className="mora-mutate absolute right-2 top-2 rounded-full bg-black/55 px-2 py-0.5 text-[10px] text-white opacity-0 transition group-hover:opacity-100"
              >
                Remove
              </button>
              <div className="truncate px-2.5 py-2 text-[11px] font-medium">
                {a.rel_path.split("/").pop()}
              </div>
            </div>
          ))}
        </div>
      </div>
    );
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">Albums &amp; Public Sharing</h1>
          <p className="mt-0.5 text-xs text-neutral-500">
            Organize household trips and collections, or share via expirable public links.
          </p>
        </div>
        <button
          onClick={handleAutoAlbums}
          className="mora-mutate inline-flex items-center gap-1.5 rounded-xl border border-black/10 bg-white px-3.5 py-2 text-xs font-medium hover:bg-neutral-50"
        >
          <FolderSync className="h-3.5 w-3.5 text-[#4E60EC]" />
          Sync Folder Albums
        </button>
      </div>

      {/* Create New Album Inline Bar */}
      <form
        onSubmit={handleCreateAlbum}
        className="mora-mutate flex flex-wrap items-center gap-2 rounded-2xl border border-black/8 bg-white p-3"
      >
        <input
          value={newTitle}
          onChange={(e) => setNewTitle(e.target.value)}
          placeholder="New album title (e.g. Autumn in Kyoto)…"
          className="min-w-[200px] flex-1 rounded-xl border border-black/10 bg-[#FDFBF8] px-3 py-2 text-xs"
        />
        <input
          value={newDesc}
          onChange={(e) => setNewDesc(e.target.value)}
          placeholder="Optional description…"
          className="min-w-[180px] flex-1 rounded-xl border border-black/10 bg-[#FDFBF8] px-3 py-2 text-xs"
        />
        <button
          type="submit"
          disabled={creating || !newTitle.trim()}
          className="inline-flex items-center gap-1.5 rounded-xl bg-[#171826] px-4 py-2 text-xs font-medium text-white hover:bg-neutral-800 disabled:opacity-40"
        >
          <Plus className="h-3.5 w-3.5" />
          Create Album
        </button>
      </form>

      {/* Albums Grid */}
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
        {albums.map((alb) => (
          <div
            key={alb.id}
            onClick={() => setActiveAlbumId(alb.id)}
            className="group cursor-pointer overflow-hidden rounded-2xl border border-black/8 bg-white transition hover:-translate-y-0.5 hover:shadow-md"
          >
            <div className="aspect-[16/10] w-full overflow-hidden bg-neutral-100">
              {alb.cover_asset_id ? (
                <img
                  src={`/api/v1/assets/${alb.cover_asset_id}/thumb?size=480`}
                  alt={alb.title}
                  className="h-full w-full object-cover transition duration-300 group-hover:scale-[1.03]"
                />
              ) : (
                <div className="flex h-full w-full items-center justify-center text-neutral-300">
                  <Images className="h-8 w-8" />
                </div>
              )}
            </div>
            <div className="flex items-center justify-between px-4 py-3">
              <div className="min-w-0">
                <div className="truncate text-sm font-semibold text-[#171826]">{alb.title}</div>
                <div className="text-[11px] text-neutral-500">
                  {alb.asset_count} {alb.asset_count === 1 ? "photo" : "photos"}
                </div>
              </div>
              <button
                onClick={(e) => {
                  e.stopPropagation();
                  handleShareAlbum(alb);
                }}
                title="Create Public Share Link"
                className="mora-mutate rounded-lg p-1.5 text-neutral-400 hover:bg-neutral-100 hover:text-[#4E60EC]"
              >
                <Share2 className="h-4 w-4" />
              </button>
            </div>
          </div>
        ))}
      </div>

      {/* Active Public Share Links */}
      {sharedLinks.length > 0 && (
        <section className="rounded-2xl border border-black/8 bg-white p-5">
          <h2 className="flex items-center gap-2 text-sm font-semibold">
            <Link2 className="h-4 w-4 text-[#4E60EC]" />
            Active Public Share Links ({sharedLinks.length})
          </h2>
          <div className="mt-3 divide-y divide-black/6 text-xs">
            {sharedLinks.map((link) => {
              const url = `${window.location.origin}/share/${link.token}`;
              return (
                <div
                  key={link.id}
                  className="flex flex-wrap items-center justify-between gap-2 py-2.5"
                >
                  <div>
                    <div className="font-medium">{link.title}</div>
                    <a
                      href={url}
                      target="_blank"
                      rel="noreferrer"
                      className="font-mono text-[11px] text-[#4E60EC] hover:underline"
                    >
                      {url}
                    </a>
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button
                      onClick={() => {
                        navigator.clipboard?.writeText(url).catch(() => {});
                        onToast("Copied share URL");
                      }}
                      className="inline-flex items-center gap-1 rounded-lg border border-black/10 px-2.5 py-1 hover:bg-neutral-50"
                    >
                      <Copy className="h-3 w-3" />
                      Copy
                    </button>
                    <button
                      onClick={() => handleDeleteShareLink(link.id)}
                      className="mora-mutate rounded-lg bg-red-50 px-2.5 py-1 text-red-600 hover:bg-red-100"
                    >
                      Revoke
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

/** Standalone public read-only gallery rendered at `/share/<token>` */
export function PublicSharePage({ token }: { token: string }) {
  const [data, setData] = useState<{ link: SharedLink; assets: Asset[] } | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    fetch(`/api/v1/public/share/${token}`)
      .then(async (r) => {
        if (!r.ok) throw new Error((await r.json()).error ?? "Link invalid or expired");
        return r.json();
      })
      .then(setData)
      .catch((e) => setError(String(e.message ?? e)));
  }, [token]);

  if (error) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-[#FDFBF8] p-6">
        <div className="max-w-md rounded-3xl border border-black/10 bg-white p-8 text-center">
          <img src="/mora-icon.svg" alt="Mora" className="mx-auto h-12 w-12 rounded-xl" />
          <h1 className="mt-4 text-lg font-semibold">Shared Link Unavailable</h1>
          <p className="mt-1 text-xs text-neutral-500">{error}</p>
        </div>
      </div>
    );
  }

  if (!data) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-[#FDFBF8] text-xs text-neutral-500">
        Loading shared gallery…
      </div>
    );
  }

  return (
    <div className="min-h-screen bg-[#FDFBF8] text-[#171826]">
      <header className="border-b border-black/8 bg-white/90 px-6 py-4 backdrop-blur">
        <div className="mx-auto flex max-w-6xl items-center justify-between">
          <div className="flex items-center gap-3">
            <img src="/mora-icon.svg" alt="Mora" className="h-8 w-8 rounded-lg" />
            <div>
              <h1 className="text-base font-semibold">{data.link.title}</h1>
              <p className="text-xs text-neutral-500">
                Shared via Mora Photos · {data.assets.length} photos
              </p>
            </div>
          </div>
          <a
            href="/"
            className="rounded-lg border border-black/10 bg-white px-3 py-1.5 text-xs font-medium hover:bg-neutral-50"
          >
            Open Mora Library
          </a>
        </div>
      </header>
      <main className="mx-auto max-w-6xl px-6 py-8">
        <div className="grid grid-cols-2 gap-4 sm:grid-cols-3 lg:grid-cols-4">
          {data.assets.map((a) => (
            <div
              key={a.id}
              className="overflow-hidden rounded-2xl border border-black/8 bg-white shadow-2xs"
            >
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
                <a href={media.original(a.id, token)} target="_blank" rel="noreferrer">
                  <img src={media.thumb(a.id, 480, token)} alt={a.rel_path} loading="lazy" className="aspect-[4/3] w-full object-cover" />
                </a>
              )}
              <div className="flex items-center justify-between px-3 py-2 text-xs">
                <span className="truncate font-medium">{a.rel_path.split("/").pop()}</span>
                {data.link.allow_download && (
                  <a
                    href={media.original(a.id, token)}
                    download={a.rel_path.split("/").pop()}
                    className="text-neutral-500 hover:text-[#4E60EC]"
                  >
                    <Download className="h-3.5 w-3.5" />
                  </a>
                )}
              </div>
            </div>
          ))}
        </div>
      </main>
    </div>
  );
}
