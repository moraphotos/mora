import { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  ArrowUpDown,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Copy,
  Download,
  FolderSync,
  Image as ImageIcon,
  ImagePlus,
  Images,
  Languages,
  Layers,
  Link2,
  Loader2,
  Monitor,
  Moon,
  MoreHorizontal,
  Pencil,
  Play,
  Plus,
  Share2,
  SlidersHorizontal,
  Sun,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { Album, Asset, SharedLink, Vault } from "../types";
import { ApiError, api, downloadUrl, downloadZip, media } from "../api";
import { DarkroomCatalog } from "../darkroom";
import type { PlaySlides } from "./SlideshowModal";
import { RollOfFilm } from "./RollOfFilm";
import { CurateWithAI } from "./CurateWithAI";
import { AddFromLibraryModal } from "./AddFromLibraryModal";
import { useI18n } from "../i18n";
import { useTheme } from "../theme";
import { memGet, memSet } from "../cache";
import { ErrorBanner, FadeImage, useDismiss, useLongPress, usePresence, useStageGestures } from "../ui";
import {
  draggedFileCount,
  extractDroppedFiles,
  filterMediaFiles,
  hasDraggedFiles,
  MEDIA_ACCEPT,
  UploadProgress,
  uploadFilesWithProgress,
} from "../upload";

interface AlbumsViewProps {
  /** Account the cache belongs to, so album contents never leak across sign-ins. */
  cacheScope?: string;
  /** Bumped when an asset/virtual copy changes in the Lightbox so the open album refreshes immediately. */
  reloadKey?: number;
  albums: Album[];
  sharedLinks: SharedLink[];
  activeUserId: string;
  readOnly?: boolean;
  /** False when a modal above AlbumsView (Lightbox / Assistant) owns drag-and-drop. */
  active?: boolean;
  onRefresh: () => Promise<void>;
  onPlay: PlaySlides;
  onOpenAsset: (asset: Asset, list: Asset[]) => void;
  onToast: (msg: string) => void;
  catalog: DarkroomCatalog;
  vaults: Vault[];
  onOpenInbox: () => void;
  onOpenSettings: () => void;
}

const BTN_PRIMARY =
  "inline-flex items-center gap-1.5 rounded-lg bg-ink px-3.5 py-2 text-xs font-medium text-canvas transition hover:opacity-90 active:scale-[0.98] disabled:opacity-40";
const BTN_SECONDARY =
  "inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-3 py-2 text-xs font-medium text-ink transition hover:bg-hover active:scale-[0.98] disabled:opacity-40";
const INPUT =
  "rounded-lg border border-hairline bg-surface-2 px-3 py-2 text-xs text-ink outline-none transition placeholder:text-ink-3 focus:border-accent/60";
const TILE_ACTION =
  "inline-flex items-center gap-1 rounded-full bg-black/60 p-1.5 text-xs font-medium text-white backdrop-blur transition hover:bg-black/75 @[19rem]:px-2 @[19rem]:py-1";

const fileName = (a: Asset) => (a.rel_path.split("/").pop() ?? a.rel_path).replace(/#vc-[^/]+$/, "");
const toDownload = (list: Asset[]) => list.map((a) => ({ id: a.id, original_filename: fileName(a) }));

export function AlbumsView({
  cacheScope = "local",
  reloadKey = 0,
  albums,
  sharedLinks,
  activeUserId,
  readOnly = false,
  active = true,
  onRefresh,
  onPlay,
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
  const dragId = useRef<string | null>(null);
  const [insertion, setInsertion] = useState<number | null>(null);
  const assetsRevision = useRef(0);
  const [albumAssets, setAlbumAssets] = useState<Asset[]>([]);
  const [loadingAssets, setLoadingAssets] = useState(false);
  const [assetsError, setAssetsError] = useState<string | null>(null);
  /** Touch-friendly multi-select inside an album (Select button or long-press). */
  const [selectMode, setSelectMode] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState<"delete" | "remove" | "revoke" | "meta" | "sort" | "cover" | "zip" | null>(null);
  const longPress = useLongPress();
  const [newTitle, setNewTitle] = useState("");
  const [newDesc, setNewDesc] = useState("");
  const [creating, setCreating] = useState(false);
  const [syncingFolders, setSyncingFolders] = useState(false);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [addMenuOpen, setAddMenuOpen] = useState(false);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const [shareDialogAlbum, setShareDialogAlbum] = useState<Album | null>(null);
  const [shareTitle, setShareTitle] = useState("");
  const [shareDays, setShareDays] = useState<number | null>(30);
  const [shareAllowDownload, setShareAllowDownload] = useState(true);
  const [sharing, setSharing] = useState(false);
  const [albumOverrides, setAlbumOverrides] = useState<Record<string, Partial<Album>>>({});
  const [editingMeta, setEditingMeta] = useState(false);
  const [editTitle, setEditTitle] = useState("");
  const [editDesc, setEditDesc] = useState("");
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [draggingFiles, setDraggingFiles] = useState(false);
  const [dragCount, setDragCount] = useState(0);
  const [hoveredAlbumId, setHoveredAlbumId] = useState<string | null>(null);
  const [importProgress, setImportProgress] = useState<(UploadProgress & {
    albumId: string;
    albumTitle: string;
  }) | null>(null);
  const importAbortRef = useRef<AbortController | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const addMenuRef = useRef<HTMLDivElement | null>(null);
  const moreMenuRef = useRef<HTMLDivElement | null>(null);
  const shareDialogRef = useRef<HTMLDivElement | null>(null);

  useDismiss(addMenuRef, addMenuOpen, () => setAddMenuOpen(false));
  useDismiss(moreMenuRef, moreMenuOpen, () => {
    setMoreMenuOpen(false);
    setConfirmDeleteId(null);
  });
  useDismiss(shareDialogRef, !!shareDialogAlbum, () => setShareDialogAlbum(null));

  const mergedAlbums = albums.map((a) => (albumOverrides[a.id] ? { ...a, ...albumOverrides[a.id] } : a));
  const activeAlbum = mergedAlbums.find((a) => a.id === activeAlbumId) ?? null;
  const hoveredAlbum = mergedAlbums.find((a) => a.id === hoveredAlbumId) ?? null;

  useEffect(() => {
    setAlbumOverrides({});
  }, [albums]);

  const assetsKey = useCallback((albumId: string) => `${cacheScope}:album-assets:${albumId}`, [cacheScope]);

  /** Revalidate an album's photos; the last list stays on screen (and in memory) until the fresh one lands. */
  const loadAlbumAssets = useCallback(
    async (albumId: string) => {
      const revision = ++assetsRevision.current;
      try {
        const list = await api<Asset[]>(`/albums/${albumId}/assets`);
        if (revision !== assetsRevision.current) return;
        memSet(assetsKey(albumId), list);
        setAlbumAssets((prev) => (JSON.stringify(prev) === JSON.stringify(list) ? prev : list));
        setAssetsError(null);
      } catch (e) {
        if (revision === assetsRevision.current) setAssetsError((e as Error).message || "network");
      } finally {
        if (revision === assetsRevision.current) setLoadingAssets(false);
      }
    },
    [assetsKey]
  );

  const openAlbum = (albumId: string) => {
    const cached = memGet<Asset[]>(assetsKey(albumId));
    setAlbumAssets(cached ?? []);
    setLoadingAssets(!cached);
    setAssetsError(null);
    setSelectMode(false);
    setSelectedIds(new Set());
    setConfirmDeleteId(null);
    setAddMenuOpen(false);
    setMoreMenuOpen(false);
    setShareDialogAlbum(null);
    setEditingMeta(false);
    setActiveAlbumId(albumId);
  };

  useEffect(() => {
    if (activeAlbumId) {
      loadAlbumAssets(activeAlbumId);
      // index follows your eyes: vision-index this album first
      api("/vision/prioritize", { body: { album_id: activeAlbumId } }).catch(() => {});
    }
  }, [activeAlbumId, reloadKey, loadAlbumAssets]);

  const resolveVaultId = useCallback(
    (album: Album) => album.vault_id ?? vaults.find((v) => v.kind === "shared")?.id ?? vaults[0]?.id ?? null,
    [vaults]
  );

  const importFilesIntoAlbum = useCallback(
    async (album: Album, files: File[], skipped = 0) => {
      if (readOnly) return;
      if (files.length === 0) {
        onToast(tr("没有可导入的照片或视频文件", "No supported photos or videos found to import"));
        return;
      }
      const vaultId = resolveVaultId(album);
      if (!vaultId) {
        onToast(tr("还没有可用的图库，无法上传照片", "No vault available for upload"));
        return;
      }
      const ctrl = new AbortController();
      importAbortRef.current = ctrl;
      setImportProgress({
        albumId: album.id,
        albumTitle: album.title,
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
          vaultId,
          files,
          actorUserId: activeUserId || undefined,
          albumId: album.id,
          signal: ctrl.signal,
          onProgress: (p) =>
            setImportProgress({ albumId: album.id, albumTitle: album.title, ...p }),
          onAssetUploaded: (asset) => {
            if (activeAlbumId === album.id) {
              setAlbumAssets((prev) => (prev.some((a) => a.id === asset.id) ? prev : [asset, ...prev]));
            }
          },
        });
        const skipNote =
          skipped > 0
            ? tr(`（已跳过 ${n(skipped)} 个非媒体文件）`, ` (skipped ${n(skipped)} non-media)`)
            : "";
        if (result.cancelled) {
          onToast(
            result.uploaded.length > 0
              ? tr(
                  `已取消导入（已保存 ${n(result.uploaded.length)} 个文件）`,
                  `Import cancelled (${n(result.uploaded.length)} saved)`
                )
              : tr("已取消导入", "Import cancelled")
          );
        } else if (result.failed.length > 0) {
          onToast(
            tr(
              `已导入 ${n(result.uploaded.length)} 个文件，${n(result.failed.length)} 个失败${skipNote}`,
              `Imported ${n(result.uploaded.length)} file(s), ${n(result.failed.length)} failed${skipNote}`
            )
          );
        } else {
          onToast(
            tr(
              `已将 ${n(result.uploaded.length)} 个文件导入相册“${album.title}”${skipNote}`,
              `Imported ${n(result.uploaded.length)} ${result.uploaded.length === 1 ? "file" : "files"} into “${album.title}”${skipNote}`
            )
          );
        }
        if (activeAlbumId === album.id && result.uploaded.length > 0) {
          await loadAlbumAssets(album.id);
        }
        if (result.uploaded.length > 0) {
          await onRefresh();
        }
      } catch (e) {
        onToast(tr(`导入失败：${(e as Error).message}`, `Import failed: ${(e as Error).message}`));
      } finally {
        importAbortRef.current = null;
        setImportProgress(null);
      }
    },
    [activeAlbumId, activeUserId, loadAlbumAssets, onRefresh, onToast, readOnly, resolveVaultId, tr, locale]
  );

  // Keep refs fresh for window-level drag listeners without re-binding on every render.
  const activeAlbumRef = useRef<Album | null>(activeAlbum);
  const albumsRef = useRef<Album[]>(mergedAlbums);
  const importRef = useRef(importFilesIntoAlbum);
  activeAlbumRef.current = activeAlbum;
  albumsRef.current = mergedAlbums;
  importRef.current = importFilesIntoAlbum;

  useEffect(() => {
    if (!active || readOnly || pickerOpen || !!shareDialogAlbum) {
      setDraggingFiles(false);
      setHoveredAlbumId(null);
      setDragCount(0);
      return;
    }

    const resetDrag = () => {
      setDraggingFiles(false);
      setHoveredAlbumId(null);
      setDragCount(0);
    };

    const onDragOver = (e: DragEvent) => {
      if (!hasDraggedFiles(e.dataTransfer)) return;
      e.preventDefault();
      setDraggingFiles(true);
      const count = draggedFileCount(e.dataTransfer);
      if (count > 0) setDragCount(count);

      const opened = activeAlbumRef.current;
      if (opened) {
        if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
        setHoveredAlbumId(opened.id);
        return;
      }
      const card = (e.target as HTMLElement | null)?.closest<HTMLElement>("[data-album-drop]");
      const id = card?.dataset.albumDrop ?? null;
      setHoveredAlbumId(id);
      if (e.dataTransfer) e.dataTransfer.dropEffect = id ? "copy" : "none";
    };

    const onDragLeave = (e: DragEvent) => {
      if (e.relatedTarget === null) resetDrag();
    };

    const onDrop = (e: DragEvent) => {
      if (!hasDraggedFiles(e.dataTransfer)) return;
      e.preventDefault();
      const opened = activeAlbumRef.current;
      const cardId = (e.target as HTMLElement | null)?.closest<HTMLElement>("[data-album-drop]")?.dataset.albumDrop;
      const target = opened ?? albumsRef.current.find((a) => a.id === cardId) ?? null;
      resetDrag();
      if (!target || !e.dataTransfer) return;
      // Must start extracting synchronously inside the drop handler before dataTransfer clears.
      const pending = extractDroppedFiles(e.dataTransfer);
      pending.then(({ files, skipped }) => importRef.current(target, files, skipped));
    };

    window.addEventListener("dragover", onDragOver);
    window.addEventListener("dragleave", onDragLeave);
    window.addEventListener("drop", onDrop);
    window.addEventListener("dragend", resetDrag);
    window.addEventListener("blur", resetDrag);
    return () => {
      window.removeEventListener("dragover", onDragOver);
      window.removeEventListener("dragleave", onDragLeave);
      window.removeEventListener("drop", onDrop);
      window.removeEventListener("dragend", resetDrag);
      window.removeEventListener("blur", resetDrag);
    };
  }, [active, readOnly, pickerOpen, shareDialogAlbum]);

  function openShareDialog(album: Album) {
    setShareTitle(album.title);
    setShareDays(30);
    setShareAllowDownload(true);
    setShareDialogAlbum(album);
  }

  function startEditMeta(album: Album) {
    if (readOnly) return;
    setEditTitle(album.title);
    setEditDesc(album.description ?? "");
    setEditingMeta(true);
  }

  async function handleSaveAlbumMeta(album: Album) {
    const title = editTitle.trim();
    const description = editDesc.trim();
    if (!title || busy) return;
    setBusy("meta");
    try {
      const updated = await api<Album>(`/albums/${album.id}`, {
        method: "PATCH",
        body: { title, description },
      });
      setAlbumOverrides((prev) => ({
        ...prev,
        [album.id]: { ...prev[album.id], title: updated?.title ?? title, description: updated?.description ?? description },
      }));
      setEditingMeta(false);
      onToast(tr("已更新相册信息", "Updated album details"));
      await onRefresh();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  function endDrag() {
    dragId.current = null;
    setInsertion(null);
  }

  function insertionAt(event: React.DragEvent, index: number) {
    const rect = event.currentTarget.getBoundingClientRect();
    return event.clientX < rect.left + rect.width / 2 ? index : index + 1;
  }

  async function movePhoto(album: Album, from: number, to: number) {
    if (readOnly || busy || from === to || from < 0 || to < 0 || to >= albumAssets.length) return;
    const next = [...albumAssets];
    next.splice(to, 0, ...next.splice(from, 1));
    const revision = ++assetsRevision.current;
    setBusy("sort");
    setAlbumAssets(next);
    setAlbumOverrides(prev => ({ ...prev, [album.id]: { ...prev[album.id], sort_order: "custom" } }));
    try {
      const updated = await api<Album>(`/albums/${album.id}/order`, {
        method: "PUT", body: { asset_ids: next.map(asset => asset.id) },
      });
      memSet(assetsKey(album.id), next);
      setAlbumOverrides(prev => ({ ...prev, [album.id]: updated }));
      void onRefresh();
    } catch (e) {
      if (revision === assetsRevision.current) setAlbumAssets(albumAssets);
      setAlbumOverrides(prev => ({ ...prev, [album.id]: { ...prev[album.id], sort_order: album.sort_order } }));
      onToast(tr(`未能保存相册顺序，${(e as Error).message}`, `Could not save the album order. ${(e as Error).message}`));
    } finally {
      setBusy(null);
    }
  }

  async function handleSortChange(album: Album, sort_order: "newest" | "oldest" | "custom") {
    if (readOnly || busy) return;
    setBusy("sort");
    setAlbumOverrides((prev) => ({ ...prev, [album.id]: { ...prev[album.id], sort_order } }));
    try {
      await api(`/albums/${album.id}`, { method: "PATCH", body: { sort_order } });
      await loadAlbumAssets(album.id);
      await onRefresh();
    } catch (e) {
      onToast((e as Error).message);
      setAlbumOverrides((prev) => {
        const next = { ...prev };
        delete next[album.id];
        return next;
      });
    } finally {
      setBusy(null);
    }
  }

  async function handleSetCover(album: Album, asset: Asset) {
    if (readOnly || busy) return;
    setBusy("cover");
    try {
      await api(`/albums/${album.id}`, { method: "PATCH", body: { cover_asset_id: asset.id } });
      setAlbumOverrides((prev) => ({ ...prev, [album.id]: { ...prev[album.id], cover_asset_id: asset.id } }));
      onToast(tr("已设为相册封面", "Set as album cover"));
      await onRefresh();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  async function handleDownloadZip(
    opts: { album_id?: string; asset_ids?: string[]; filename?: string },
    fallback: Asset[]
  ) {
    if (busy === "zip" || fallback.length === 0) return;
    setBusy("zip");
    try {
      const usedZip = await downloadZip(opts, toDownload(fallback));
      onToast(
        usedZip
          ? fallback.length === 1 && !opts.album_id
            ? tr("正在下载原片", "Downloading original")
            : tr(`已开始打包下载 ${photos(fallback.length)}`, `Downloading ZIP (${photos(fallback.length)})`)
          : tr(`正在下载 ${photos(fallback.length)}`, `Downloading ${photos(fallback.length)}`)
      );
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  async function handleCreateAlbum(e: React.FormEvent) {
    e.preventDefault();
    if (!newTitle.trim() || !activeUserId || creating) return;
    setCreating(true);
    try {
      await api("/albums", {
        body: { title: newTitle.trim(), description: newDesc.trim(), created_by_user_id: activeUserId, asset_ids: [] },
      });
      const title = newTitle.trim();
      setNewTitle("");
      setNewDesc("");
      onToast(tr(`已创建相册“${title}”`, `Created album “${title}”`));
      await onRefresh();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setCreating(false);
    }
  }

  async function handleAutoAlbums() {
    if (!activeUserId || syncingFolders) return;
    setSyncingFolders(true);
    try {
      const synced = await api<Album[]>("/albums/auto-from-folders", { body: { actor_user_id: activeUserId } });
      onToast(tr(`已同步 ${n(synced.length)} 个文件夹相册`, `Synced ${n(synced.length)} folder ${synced.length === 1 ? "album" : "albums"}`));
      await onRefresh();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setSyncingFolders(false);
    }
  }

  async function handleShareAlbum(
    album: Album,
    opts?: { title?: string; allow_download?: boolean; expires_in_days?: number | null }
  ) {
    if (!activeUserId || sharing) return;
    setSharing(true);
    try {
      const body: Record<string, unknown> = {
        title: (opts?.title ?? album.title).trim() || album.title,
        album_id: album.id,
        allow_download: opts?.allow_download ?? true,
        expires_in_days: opts?.expires_in_days === undefined ? 30 : opts.expires_in_days,
        created_by_user_id: activeUserId,
      };
      const link = await api<SharedLink>("/share-links", { body });
      const url = `${window.location.origin}/share/${link.token}`;
      navigator.clipboard?.writeText(url).catch(() => {});
      onToast(tr("已创建并复制公开分享链接", "Share link created and copied"));
      setShareDialogAlbum(null);
      await onRefresh();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setSharing(false);
    }
  }

  async function handleDeleteShareLink(id: string) {
    if (busy) return;
    setBusy("revoke");
    try {
      await api(`/share-links/${id}`, { method: "DELETE" });
      onToast(tr("已撤销公开分享链接", "Revoked public share link"));
      await onRefresh();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  async function handleRemoveFromAlbum(albumId: string, assetIds: string[]) {
    if (busy || !assetIds.length) return;
    setBusy("remove");
    const gone = new Set(assetIds);
    const goneStacks = new Set(albumAssets.filter((a) => gone.has(a.id) && a.stack_id).map((a) => a.stack_id));
    const prevAssets = albumAssets;
    setAlbumAssets((prev) => prev.filter((a) => !gone.has(a.id) && !goneStacks.has(a.stack_id)));
    setSelectedIds(new Set());
    setSelectMode(false);
    try {
      try {
        await api(`/albums/${albumId}/assets/remove`, { method: "POST", body: { asset_ids: assetIds } });
      } catch (err) {
        if (err instanceof ApiError && err.status === 404) {
          const results = await Promise.allSettled(
            assetIds.map((id) => api(`/albums/${albumId}/assets/${id}`, { method: "DELETE" }))
          );
          const failed = results.find((r) => r.status === "rejected") as PromiseRejectedResult | undefined;
          if (failed) throw failed.reason;
        } else {
          throw err;
        }
      }
      onToast(
        assetIds.length > 1
          ? tr(`已从相册移除 ${n(assetIds.length)} 张`, `Removed ${n(assetIds.length)} from album`)
          : tr("已从相册移除", "Removed from album")
      );
      await loadAlbumAssets(albumId);
      await onRefresh();
    } catch (e) {
      setAlbumAssets(prevAssets);
      onToast((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  const clearSelection = () => {
    setSelectedIds(new Set());
    setSelectMode(false);
  };
  const toggleSelected = (id: string) =>
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  async function handleDeleteAlbum(album: Album) {
    if (confirmDeleteId !== album.id) {
      setConfirmDeleteId(album.id);
      window.setTimeout(() => {
        setConfirmDeleteId((cur) => (cur === album.id ? null : cur));
      }, 3500);
      return;
    }
    if (busy) return;
    setBusy("delete");
    try {
      await api(`/albums/${album.id}`, { method: "DELETE" });
      setConfirmDeleteId(null);
      setMoreMenuOpen(false);
      setActiveAlbumId(null);
      onToast(tr(`已删除相册“${album.title}”（原片不受影响）`, `Deleted album “${album.title}” (originals untouched)`));
      await onRefresh();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setBusy(null);
    }
  }

  const picker = usePresence(pickerOpen, 140);
  const shareDialog = usePresence(!!shareDialogAlbum, 140);
  const lastShareAlbumRef = useRef<Album | null>(shareDialogAlbum);
  if (shareDialogAlbum) lastShareAlbumRef.current = shareDialogAlbum;
  const shownShareAlbum = shareDialogAlbum ?? (shareDialog.mounted ? lastShareAlbumRef.current : null);

  // Esc leaves album select mode (unless a lightbox / modal above owns the keyboard).
  const albumSelecting = selectMode || selectedIds.size > 0;
  useEffect(() => {
    if (!albumSelecting || !active || pickerOpen || !!shareDialogAlbum || editingMeta) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      setSelectedIds(new Set());
      setSelectMode(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [albumSelecting, active, pickerOpen, shareDialogAlbum, editingMeta]);

  const shareModal = shownShareAlbum && (
    <div
      data-state={shareDialog.state}
      className="mora-backdrop fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4 backdrop-blur-xs"
    >
      <div
        ref={shareDialogRef}
        data-state={shareDialog.state}
        role="dialog"
        aria-modal="true"
        aria-label={tr("创建公开分享链接", "Create Public Share Link")}
        className="mora-dialog w-full max-w-sm space-y-4 rounded-2xl border border-hairline bg-surface p-5 text-xs text-ink shadow-2xl"
      >
        <div className="flex items-start justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold">{tr("分享相册", "Share Album")}</h2>
            <p className="mt-0.5 text-xs text-ink-3">
              {tr("生成只读网页链接，收件人无需登录即可浏览。", "Create a read-only link anyone can view without signing in.")}
            </p>
          </div>
          <button
            type="button"
            onClick={() => setShareDialogAlbum(null)}
            className="rounded-lg p-1 text-ink-3 transition hover:bg-hover hover:text-ink"
            aria-label={tr("关闭", "Close")}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <form
          onSubmit={(e) => {
            e.preventDefault();
            handleShareAlbum(shownShareAlbum, {
              title: shareTitle,
              allow_download: shareAllowDownload,
              expires_in_days: shareDays,
            });
          }}
          className="space-y-3.5"
        >
          <label className="block space-y-1.5">
            <span className="text-xs font-medium text-ink-2">{tr("分享标题", "Share title")}</span>
            <input
              autoFocus
              value={shareTitle}
              onChange={(e) => setShareTitle(e.target.value)}
              placeholder={shownShareAlbum.title}
              className={`w-full ${INPUT}`}
            />
          </label>

          <div className="space-y-1.5">
            <span className="text-xs font-medium text-ink-2">{tr("链接有效期", "Link expiry")}</span>
            <div className="grid grid-cols-4 gap-1.5">
              {(
                [
                  [7, tr("7 天", "7 days")],
                  [30, tr("30 天", "30 days")],
                  [90, tr("90 天", "90 days")],
                  [null, tr("永久", "Never")],
                ] as const
              ).map(([days, label]) => (
                <button
                  key={String(days)}
                  type="button"
                  onClick={() => setShareDays(days)}
                  className={`rounded-lg border py-1.5 text-xs font-medium transition ${
                    shareDays === days
                      ? "border-accent bg-accent-soft text-accent"
                      : "border-hairline bg-surface text-ink-2 hover:bg-hover hover:text-ink"
                  }`}
                >
                  {label}
                </button>
              ))}
            </div>
          </div>

          <label className="flex cursor-pointer items-center justify-between gap-3 rounded-xl border border-hairline bg-surface-2 px-3 py-2.5">
            <span className="text-xs font-medium text-ink">
              {tr("允许访客下载原图", "Allow downloading originals")}
            </span>
            <input
              type="checkbox"
              checked={shareAllowDownload}
              onChange={(e) => setShareAllowDownload(e.target.checked)}
              className="h-4 w-4 accent-accent"
            />
          </label>

          <div className="flex items-center justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={() => setShareDialogAlbum(null)}
              className={BTN_SECONDARY}
            >
              {tr("取消", "Cancel")}
            </button>
            <button type="submit" disabled={sharing} className={BTN_PRIMARY}>
              {sharing ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Link2 className="h-3.5 w-3.5" />}
              {tr("生成并复制链接", "Create & Copy Link")}
            </button>
          </div>
        </form>
      </div>
    </div>
  );

  if (activeAlbum) {
    const selecting = albumSelecting;
    const selectedAssets = albumAssets.filter((a) => selectedIds.has(a.id));
    const curateScope = (() => {
      const vault_id = activeAlbum.vault_id ?? vaults.find((v) => v.kind === "shared")?.id ?? vaults[0]?.id;
      return vault_id ? { vault_id, album_id: activeAlbum.id } : null;
    })();
    return (
      <div className="mora-view-enter space-y-5 text-ink">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="flex min-w-0 flex-1 items-start gap-3">
            <button onClick={() => setActiveAlbumId(null)} className={`${BTN_SECONDARY} mt-0.5 shrink-0 py-1.5`}>
              <ArrowLeft className="h-3.5 w-3.5" />
              {tr("相册", "Albums")}
            </button>
            <div className="min-w-0 flex-1">
              {editingMeta && !readOnly ? (
                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    handleSaveAlbumMeta(activeAlbum);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Escape") {
                      e.stopPropagation();
                      setEditingMeta(false);
                    }
                  }}
                  className="flex flex-wrap items-center gap-2"
                >
                  <input
                    autoFocus
                    value={editTitle}
                    onChange={(e) => setEditTitle(e.target.value)}
                    placeholder={tr("相册名称", "Album title")}
                    className={`min-w-[160px] flex-1 font-medium ${INPUT}`}
                  />
                  <input
                    value={editDesc}
                    onChange={(e) => setEditDesc(e.target.value)}
                    placeholder={tr("描述（可选）", "Description (optional)")}
                    className={`min-w-[180px] flex-1 ${INPUT}`}
                  />
                  <button type="submit" disabled={busy === "meta" || !editTitle.trim()} className={BTN_PRIMARY}>
                    {busy === "meta" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Check className="h-3.5 w-3.5" />}
                    {tr("保存", "Save")}
                  </button>
                  <button
                    type="button"
                    onClick={() => setEditingMeta(false)}
                    className={BTN_SECONDARY}
                  >
                    {tr("取消", "Cancel")}
                  </button>
                </form>
              ) : (
                <>
                  <div className="flex min-w-0 items-center gap-1.5">
                    {!readOnly ? (
                      <button
                        type="button"
                        onClick={() => startEditMeta(activeAlbum)}
                        title={tr("点击编辑标题与描述", "Click to edit title and description")}
                        className="group/title inline-flex min-w-0 items-center gap-1.5 rounded-lg text-left transition hover:text-accent"
                      >
                        <h1 className="truncate text-lg font-semibold">{activeAlbum.title}</h1>
                        <Pencil className="mora-mutate h-3.5 w-3.5 shrink-0 text-ink-3 opacity-60 transition group-hover/title:text-accent group-hover/title:opacity-100" />
                      </button>
                    ) : (
                      <h1 className="truncate text-lg font-semibold">{activeAlbum.title}</h1>
                    )}
                  </div>
                  <p className="mt-0.5 flex min-w-0 items-center gap-2 text-xs text-ink-3">
                    <span className="truncate">
                      {photos(albumAssets.length)}
                      {activeAlbum.description ? ` · ${activeAlbum.description}` : ""}
                    </span>
                    {albumAssets.length > 0 && (
                      <button
                        onClick={() => (selecting ? clearSelection() : setSelectMode(true))}
                        aria-pressed={selecting}
                        className={`inline-flex shrink-0 items-center gap-1 rounded-full px-2.5 py-0.5 text-xs font-medium transition active:scale-[0.98] ${
                          selecting ? "bg-accent text-white" : "border border-hairline text-ink-2 hover:bg-hover hover:text-ink"
                        }`}
                      >
                        <CheckCircle2 className="h-3 w-3" />
                        {selecting ? tr("完成", "Done") : tr("选择", "Select")}
                      </button>
                    )}
                  </p>
                </>
              )}
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {albumAssets.length > 0 && (
              <button className={BTN_SECONDARY} onClick={() => onPlay(albumAssets.map(a => a.id))}>
                <Play size={14} /> {tr("幻灯片", "Slideshow")}
              </button>
            )}
            {!readOnly && albumAssets.length > 1 && (
              <label className="mora-mutate inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-2.5 py-1.5 text-xs text-ink-2 transition hover:border-hairline-strong">
                <ArrowUpDown className="h-3.5 w-3.5 shrink-0 text-ink-3" />
                <select
                  aria-label={tr("相册排序", "Album sort order")}
                  disabled={busy === "sort"}
                  value={activeAlbum.sort_order ?? "newest"}
                  onChange={(e) => handleSortChange(activeAlbum, e.target.value as "newest" | "oldest" | "custom")}
                  className="bg-transparent text-xs font-medium text-ink outline-none disabled:opacity-50"
                >
                  <option value="newest">{tr("最新优先", "Newest")}</option>
                  <option value="oldest">{tr("最早优先", "Oldest")}</option>
                  <option value="custom">{tr("自定义顺序", "Custom")}</option>
                </select>
              </label>
            )}

            {!readOnly && (
              <>
                <input
                  ref={fileInputRef}
                  type="file"
                  multiple
                  accept={MEDIA_ACCEPT}
                  className="hidden"
                  onChange={(e) => {
                    const { files, skipped } = filterMediaFiles(e.target.files ?? []);
                    e.target.value = "";
                    if (files.length > 0 || skipped > 0) {
                      importFilesIntoAlbum(activeAlbum, files, skipped);
                    }
                  }}
                />
                <div ref={addMenuRef} className="mora-mutate relative">
                  <button
                    disabled={!!importProgress}
                    onClick={() => setAddMenuOpen((v) => !v)}
                    className={BTN_PRIMARY}
                  >
                    {importProgress?.albumId === activeAlbum.id ? (
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />
                    ) : (
                      <Plus className="h-3.5 w-3.5" />
                    )}
                    {importProgress?.albumId === activeAlbum.id
                      ? tr(
                          `导入中 ${n(importProgress.done)}/${n(importProgress.total)}`,
                          `Importing ${n(importProgress.done)}/${n(importProgress.total)}`
                        )
                      : tr("添加照片", "Add Photos")}
                    <ChevronDown className="h-3.5 w-3.5 opacity-75" />
                  </button>
                  {addMenuOpen && (
                    <div className="mora-popover absolute right-0 top-10 z-40 w-48 space-y-0.5 rounded-xl border border-hairline bg-surface p-1.5 text-xs text-ink shadow-xl">
                      <button
                        onClick={() => {
                          setAddMenuOpen(false);
                          fileInputRef.current?.click();
                        }}
                        className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-hover"
                      >
                        <Upload className="h-3.5 w-3.5 text-ink-2" />
                        {tr("从电脑导入照片", "Import from Computer")}
                      </button>
                      <button
                        onClick={() => {
                          setAddMenuOpen(false);
                          setPickerOpen(true);
                        }}
                        className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-hover"
                      >
                        <ImagePlus className="h-3.5 w-3.5 text-ink-2" />
                        {tr("从图库选择", "Choose from Library")}
                      </button>
                    </div>
                  )}
                </div>
              </>
            )}

            <button
              onClick={() => openShareDialog(activeAlbum)}
              className={`mora-mutate ${BTN_SECONDARY}`}
            >
              <Share2 className="h-3.5 w-3.5" />
              {tr("分享", "Share")}
            </button>

            <div ref={moreMenuRef} className="relative">
              <button
                onClick={() => setMoreMenuOpen((v) => !v)}
                className={BTN_SECONDARY}
                title={tr("更多操作", "More actions")}
                aria-label={tr("更多操作", "More actions")}
              >
                {busy === "zip" ? <Loader2 className="h-4 w-4 animate-spin text-accent" /> : <MoreHorizontal className="h-4 w-4" />}
              </button>
              {moreMenuOpen && (
                <div className="mora-popover absolute right-0 top-10 z-40 w-60 space-y-1 rounded-xl border border-hairline bg-surface p-2 text-xs text-ink shadow-xl">
                  <button
                    disabled={albumAssets.length === 0 || busy === "zip"}
                    onClick={() => {
                      setMoreMenuOpen(false);
                      handleDownloadZip({ album_id: activeAlbum.id, filename: activeAlbum.title }, albumAssets);
                    }}
                    className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-hover disabled:opacity-40"
                  >
                    {busy === "zip" ? <Loader2 className="h-3.5 w-3.5 animate-spin text-accent" /> : <Download className="h-3.5 w-3.5 text-ink-2" />}
                    {busy === "zip" ? tr("正在打包…", "Preparing ZIP…") : tr("下载全部", "Download all")}
                  </button>
                  {!readOnly && (
                    <>
                      <button
                        onClick={() => {
                          setMoreMenuOpen(false);
                          startEditMeta(activeAlbum);
                        }}
                        className="mora-mutate flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left transition hover:bg-hover"
                      >
                        <Pencil className="h-3.5 w-3.5 text-ink-2" />
                        {tr("编辑标题与描述", "Edit title & description")}
                      </button>
                      <div className="my-1 border-t border-hairline pt-1.5">
                        <div className="flex flex-wrap gap-1.5 px-1">
                          <CurateWithAI
                            scope={curateScope}
                            onToast={onToast}
                            onOpenInbox={() => {
                              setMoreMenuOpen(false);
                              onOpenInbox();
                            }}
                            onOpenSettings={() => {
                              setMoreMenuOpen(false);
                              onOpenSettings();
                            }}
                          />
                          <RollOfFilm
                            target={{ album_id: activeAlbum.id }}
                            title={activeAlbum.title}
                            catalog={catalog}
                            onToast={onToast}
                            onDone={() => {
                              loadAlbumAssets(activeAlbum.id);
                              onRefresh();
                            }}
                          />
                        </div>
                      </div>
                      <div className="my-1 border-t border-hairline pt-1">
                        <button
                          disabled={busy === "delete"}
                          onClick={() => handleDeleteAlbum(activeAlbum)}
                          className={`mora-mutate flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left font-medium transition disabled:opacity-50 ${
                            confirmDeleteId === activeAlbum.id
                              ? "bg-danger text-white"
                              : "text-danger hover:bg-danger/10"
                          }`}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                          {confirmDeleteId === activeAlbum.id
                            ? tr("再次点击确认删除相册", "Click again to confirm delete")
                            : tr("删除相册（保留原片）", "Delete Album (keep originals)")}
                        </button>
                      </div>
                    </>
                  )}
                </div>
              )}
            </div>
          </div>
        </div>

        {importProgress?.albumId === activeAlbum.id && (
          <div className="rounded-2xl border border-accent/30 bg-accent-soft/50 px-4 py-3">
            <div className="flex items-center justify-between gap-3 text-xs font-medium text-ink">
              <span className="inline-flex min-w-0 items-center gap-2">
                <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-accent" />
                <span className="truncate">
                  {importProgress.phase === "processing"
                    ? tr(
                        `正在写入“${importProgress.albumTitle}”`,
                        `Finishing import into “${importProgress.albumTitle}”`
                      )
                    : tr(
                        `正在导入到“${importProgress.albumTitle}”`,
                        `Importing into “${importProgress.albumTitle}”`
                      )}
                </span>
                {importProgress.currentFile && (
                  <span className="hidden truncate text-[11px] font-normal text-ink-3 sm:inline">
                    · {importProgress.currentFile}
                  </span>
                )}
              </span>
              <span className="flex shrink-0 items-center gap-2.5 tabular-nums text-ink-2">
                <span>
                  {n(importProgress.done)} / {n(importProgress.total)}
                  <span className="ml-1.5 text-ink-3">({Math.round(importProgress.fraction * 100)}%)</span>
                </span>
                <button
                  type="button"
                  onClick={() => importAbortRef.current?.abort()}
                  className="rounded-lg border border-hairline bg-surface px-2 py-0.5 text-[11px] font-medium text-ink-2 transition hover:bg-hover hover:text-ink"
                >
                  {tr("取消", "Cancel")}
                </button>
              </span>
            </div>
            <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-hairline">
              <div
                className="h-full origin-left rounded-full bg-accent transition-transform duration-150 ease-out"
                style={{
                  transform: `scaleX(${Math.max(0.02, importProgress.fraction)})`,
                }}
              />
            </div>
          </div>
        )}

        {assetsError && !loadingAssets && (
          <ErrorBanner
            message={albumAssets.length ? tr(`无法刷新这个相册：${assetsError}`, `Couldn't refresh this album: ${assetsError}`) : assetsError}
            onRetry={() => {
              setLoadingAssets(albumAssets.length === 0);
              setAssetsError(null);
              loadAlbumAssets(activeAlbum.id);
            }}
          />
        )}

        {loadingAssets ? (
          <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5" aria-hidden>
            {Array.from({ length: 10 }).map((_, i) => (
              <div key={i} className="overflow-hidden rounded-2xl border border-hairline bg-surface">
                <div className="aspect-[4/3] animate-pulse bg-surface-2" />
                <div className="px-2.5 py-2.5">
                  <div className="h-3 w-2/3 animate-pulse rounded-full bg-surface-2" />
                </div>
              </div>
            ))}
          </div>
        ) : assetsError && albumAssets.length === 0 ? null : albumAssets.length === 0 ? (
          <div className="flex flex-col items-center justify-center rounded-2xl border-2 border-dashed border-hairline-strong bg-surface px-6 py-16 text-center">
            <div className="flex h-12 w-12 items-center justify-center rounded-2xl bg-accent-soft text-accent">
              <Upload className="h-5 w-5" />
            </div>
            <p className="mt-4 text-sm font-semibold text-ink">
              {tr("这个相册还没有照片", "No photos in this album yet")}
            </p>
            <p className="mt-1 max-w-md text-xs text-ink-3">
              {readOnly
                ? tr("此相册暂无照片。", "This album is currently empty.")
                : tr(
                    "把电脑里的照片或文件夹直接拖到这里，或点击下方按钮导入，也可以从已有图库挑选。",
                    "Drag photos or folders anywhere onto this page to import, or pick photos already in your library."
                  )}
            </p>
            {!readOnly && (
              <div className="mora-mutate mt-5 flex flex-wrap items-center justify-center gap-2">
                <button
                  disabled={!!importProgress}
                  onClick={() => fileInputRef.current?.click()}
                  className={BTN_PRIMARY}
                >
                  <Upload className="h-3.5 w-3.5" />
                  {tr("从电脑导入照片", "Import from Computer")}
                </button>
                <button onClick={() => setPickerOpen(true)} className={BTN_SECONDARY}>
                  <ImagePlus className="h-3.5 w-3.5" />
                  {tr("从图库添加", "Add from Library")}
                </button>
              </div>
            )}
          </div>
        ) : (
          <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5">
            {albumAssets.map((a, index) => {
              const isSel = selectedIds.has(a.id);
              return (
                <div
                  key={a.id}
                  draggable={!readOnly && !selecting && !busy && albumAssets.length > 1}
                  onDragStart={event => {
                    if (readOnly || selecting || busy || (event.target as Element).closest("button")) {
                      event.preventDefault();
                      return;
                    }
                    dragId.current = a.id;
                    event.dataTransfer.effectAllowed = "move";
                    event.dataTransfer.setData("application/x-mora-asset", a.id);
                  }}
                  onDragOver={event => {
                    if (!dragId.current) return;
                    event.preventDefault();
                    event.dataTransfer.dropEffect = "move";
                    setInsertion(insertionAt(event, index));
                  }}
                  onDragEnd={endDrag}
                  onDrop={event => {
                    if (!dragId.current) return;
                    event.preventDefault();
                    const from = albumAssets.findIndex(asset => asset.id === dragId.current);
                    const slot = insertionAt(event, index);
                    endDrag();
                    void movePhoto(activeAlbum, from, from < slot ? slot - 1 : slot);
                  }}
                  {...longPress.bind(() => {
                    setSelectMode(true);
                    if (!isSel) toggleSelected(a.id);
                  })}
                  onClick={(e) => {
                    if (longPress.consume()) return;
                    if (selecting || e.metaKey || e.ctrlKey) toggleSelected(a.id);
                    else onOpenAsset(a, albumAssets);
                  }}
                  className={`@container group relative cursor-pointer select-none overflow-hidden rounded-2xl border bg-surface transition [-webkit-touch-callout:none] ${
                    isSel ? "border-accent ring-2 ring-accent" : "border-hairline hover:-translate-y-0.5 hover:shadow-md"
                  }`}
                >
                  {(insertion === index || (insertion === albumAssets.length && index === insertion - 1)) && (
                    <span className={`pointer-events-none absolute inset-y-0 z-10 w-1.5 bg-accent ${insertion === index ? "left-0" : "right-0"}`} />
                  )}
                  <div className="aspect-[4/3] overflow-hidden bg-surface-2">
                    <FadeImage
                      src={media.thumb(a.id, 480)}
                      alt={a.rel_path}
                      loading="lazy"
                      draggable={false}
                      className={`h-full w-full object-cover transition-transform duration-200 ${isSel ? "scale-[0.96]" : ""}`}
                    />
                  </div>
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      if (!selecting) setSelectMode(true);
                      toggleSelected(a.id);
                    }}
                    title={tr("选择", "Select")}
                    aria-pressed={isSel}
                    className={`absolute left-2 top-2 flex h-6 w-6 items-center justify-center rounded-full border transition ${
                      isSel
                        ? "border-accent bg-accent text-white opacity-100"
                        : selecting
                          ? "border-white/90 bg-black/25 text-transparent opacity-100"
                          : "border-white/85 bg-black/20 text-transparent opacity-0 group-hover:opacity-100"
                    }`}
                  >
                    <Check className="h-3.5 w-3.5" />
                  </button>
                  {!selecting && (a.stack_role === "recipe" || (a.stack_count ?? 1) > 1) && (
                    <span
                      title={
                        a.stack_role === "recipe"
                          ? tr(
                              `暗房虚拟副本 · 共 ${a.stack_count ?? 2} 个版本（含原片），点开后按 ↑↓ 切换`,
                              `Darkroom copy · ${a.stack_count ?? 2} versions (incl. original), press ↑↓ to switch`
                            )
                          : tr(`共 ${a.stack_count} 个版本，点开后按 ↑↓ 切换`, `${a.stack_count} versions in stack, press ↑↓ to switch`)
                      }
                      className={`pointer-events-none absolute bottom-10 right-2 inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium text-white backdrop-blur ${
                        a.stack_role === "recipe" ? "bg-darkroom-bg/80 ring-1 ring-darkroom-warm/50" : "bg-black/60"
                      }`}
                    >
                      {a.stack_role === "recipe" ? (
                        <SlidersHorizontal className="h-2.5 w-2.5 text-darkroom-warm" />
                      ) : (
                        <Layers className="h-2.5 w-2.5" />
                      )}
                      {a.stack_role === "recipe"
                        ? (a.stack_count ?? 1) > 1
                          ? String(a.stack_count)
                          : tr("调色", "Edit")
                        : String(a.stack_count)}
                    </span>
                  )}
                  {!selecting && activeAlbum.cover_asset_id === a.id && (
                    <span className="pointer-events-none absolute bottom-10 left-2 rounded-full bg-black/60 px-2 py-0.5 text-[11px] font-medium text-white backdrop-blur">
                      {tr("封面", "Cover")}
                    </span>
                  )}
                  {!selecting && (
                    <div className="absolute right-2 top-2 flex max-w-[calc(100%-2.75rem)] flex-wrap justify-end gap-1 opacity-100 transition [@media(hover:hover)]:opacity-0 [@media(hover:hover)]:group-hover:opacity-100 [@media(hover:hover)]:group-focus-within:opacity-100">
                      {!readOnly && activeAlbum.cover_asset_id !== a.id && (
                        <button
                          disabled={busy === "cover"}
                          onClick={(e) => {
                            e.stopPropagation();
                            handleSetCover(activeAlbum, a);
                          }}
                          title={tr("设为相册封面", "Set as album cover")}
                          className={`mora-mutate ${TILE_ACTION} disabled:opacity-50`}
                        >
                          <ImageIcon className="h-3 w-3" />
                          <span className="hidden @[19rem]:inline">{tr("设为封面", "Cover")}</span>
                        </button>
                      )}
                      <button
                        onClick={(e) => {
                          e.stopPropagation();
                          downloadUrl(media.original(a.id), fileName(a));
                        }}
                        title={tr("下载原片", "Download original")}
                        className={TILE_ACTION}
                      >
                        <Download className="h-3 w-3" />
                        <span className="hidden @[19rem]:inline">{tr("下载", "Download")}</span>
                      </button>
                      {!readOnly && (
                        <button
                          disabled={busy === "remove"}
                          onClick={(e) => {
                            e.stopPropagation();
                            handleRemoveFromAlbum(activeAlbum.id, [a.id]);
                          }}
                          title={tr("从相册移除", "Remove from album")}
                          className={`mora-mutate ${TILE_ACTION} disabled:opacity-50`}
                        >
                          <X className="h-3 w-3" />
                          <span className="hidden @[19rem]:inline">{tr("移除", "Remove")}</span>
                        </button>
                      )}
                    </div>
                  )}
                  <div className="flex items-center gap-1 px-2.5 text-ink-2">
                    <span className="min-w-0 flex-1 truncate py-2 text-[11px] font-medium">{fileName(a)}</span>
                    {!readOnly && !selecting && activeAlbum.sort_order === "custom" && albumAssets.length > 1 && (
                      <div className="flex shrink-0 transition [@media(hover:hover)]:opacity-0 [@media(hover:hover)]:group-hover:opacity-100 [@media(hover:hover)]:group-focus-within:opacity-100"
                        onPointerDown={event => event.stopPropagation()}>
                        {([-1, 1] as const).map(step => {
                          const label = step === -1 ? tr("向前移动", "Move earlier") : tr("向后移动", "Move later");
                          return (
                            <button key={step} title={label} aria-label={`${label} · ${fileName(a)}`}
                              disabled={!!busy || index + step < 0 || index + step >= albumAssets.length}
                              onClick={event => {
                                event.stopPropagation();
                                void movePhoto(activeAlbum, index, index + step);
                              }}
                              className="rounded-lg p-2 text-xs hover:bg-hover hover:text-ink disabled:opacity-30">
                              {step === -1 ? <ArrowLeft size={15} /> : <ArrowRight size={15} />}
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        {selecting && (
          <div className="mora-toast fixed bottom-6 left-1/2 z-40 flex w-max max-w-[calc(100%-24px)] -translate-x-1/2 items-center gap-1 rounded-2xl bg-bar px-2.5 py-2 text-xs text-bar-fg shadow-2xl ring-1 ring-white/10 backdrop-blur-md">
            <span className="mr-1 shrink-0 whitespace-nowrap px-1.5 font-semibold tabular-nums">
              {selectedAssets.length ? tr(`已选 ${n(selectedAssets.length)} 张`, `${n(selectedAssets.length)} selected`) : tr("轻点照片以选择", "Tap photos to select")}
            </span>
            <button
              disabled={!selectedAssets.length || busy === "zip"}
              onClick={() =>
                handleDownloadZip(
                  { asset_ids: selectedAssets.map((a) => a.id), filename: activeAlbum.title },
                  selectedAssets
                )
              }
              className="inline-flex shrink-0 items-center gap-1.5 rounded-lg bg-white px-3 py-1.5 font-semibold text-darkroom-ink transition hover:bg-white/90 active:scale-[0.98] disabled:opacity-40"
            >
              {busy === "zip" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Download className="h-3.5 w-3.5" />}
              {busy === "zip" ? tr("打包中…", "Zipping…") : tr("下载", "Download")}
            </button>
            {!readOnly && selectedAssets.length === 1 && (
              <button
                disabled={busy === "cover" || activeAlbum.cover_asset_id === selectedAssets[0].id}
                onClick={() => handleSetCover(activeAlbum, selectedAssets[0])}
                className="mora-mutate inline-flex shrink-0 items-center gap-1.5 rounded-lg px-2.5 py-1.5 transition hover:bg-white/12 active:scale-[0.98] disabled:opacity-40"
              >
                <ImageIcon className="h-3.5 w-3.5" />
                {tr("设为相册封面", "Set as cover")}
              </button>
            )}
            {!readOnly && (
              <button
                disabled={!selectedAssets.length || busy === "remove"}
                onClick={() => handleRemoveFromAlbum(activeAlbum.id, selectedAssets.map((a) => a.id))}
                className="mora-mutate inline-flex shrink-0 items-center gap-1.5 rounded-lg px-2.5 py-1.5 transition hover:bg-white/12 active:scale-[0.98] disabled:opacity-40"
              >
                <X className="h-3.5 w-3.5" /> {busy === "remove" ? tr("正在移除…", "Removing…") : tr("从相册移除", "Remove")}
              </button>
            )}
            <button onClick={clearSelection} className="ml-0.5 shrink-0 rounded-lg p-1 text-white/50 transition hover:bg-white/10 hover:text-white" title={tr("取消选择 (Esc)", "Clear selection (Esc)")}>
              <X className="h-4 w-4" />
            </button>
          </div>
        )}

        {draggingFiles && !readOnly && (
          <div className="pointer-events-none fixed inset-0 z-40 flex items-center justify-center bg-canvas/75 p-6 backdrop-blur-xs">
            <div className="flex w-full max-w-lg flex-col items-center rounded-2xl border-2 border-dashed border-accent bg-surface/95 px-8 py-10 text-center shadow-2xl">
              <div className="flex h-14 w-14 items-center justify-center rounded-2xl bg-accent-soft text-accent">
                <Upload className="h-6 w-6" />
              </div>
              <p className="mt-4 text-base font-semibold text-ink">
                {dragCount > 0
                  ? tr(
                      `松开即可将这 ${n(dragCount)} 个项目导入相册“${activeAlbum.title}”`,
                      `Drop to import ${n(dragCount)} ${dragCount === 1 ? "item" : "items"} into “${activeAlbum.title}”`
                    )
                  : tr(
                      `松开即可将这些照片导入相册“${activeAlbum.title}”`,
                      `Drop these photos to import into “${activeAlbum.title}”`
                    )}
              </p>
              <p className="mt-1.5 text-xs text-ink-3">
                {tr(
                  "支持多张照片或整个文件夹，原片会同时保存到图库",
                  "Supports multiple photos or folders — originals are saved to your library too"
                )}
              </p>
            </div>
          </div>
        )}

        {picker.mounted && (
          <AddFromLibraryModal
            state={picker.state}
            album={activeAlbum}
            vaults={vaults}
            cacheScope={cacheScope}
            existingAssets={albumAssets}
            onClose={() => setPickerOpen(false)}
            onToast={onToast}
            onAdded={async (count) => {
              onToast(
                tr(
                  `已将 ${n(count)} 张照片加入相册“${activeAlbum.title}”`,
                  `Added ${n(count)} ${count === 1 ? "photo" : "photos"} to “${activeAlbum.title}”`
                )
              );
              await loadAlbumAssets(activeAlbum.id);
              await onRefresh();
            }}
          />
        )}
        {shareModal}
      </div>
    );
  }

  return (
    <div className="space-y-6 text-ink">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">{tr("相册", "Albums")}</h1>
          <p className="mt-0.5 text-xs text-ink-3">
            {tr(`${n(albums.length)} 个相册`, `${n(albums.length)} ${albums.length === 1 ? "album" : "albums"}`)}
          </p>
        </div>
        <button disabled={syncingFolders} onClick={handleAutoAlbums} className={`mora-mutate ${BTN_SECONDARY}`}>
          {syncingFolders ? <Loader2 className="h-3.5 w-3.5 animate-spin text-accent" /> : <FolderSync className="h-3.5 w-3.5 text-accent" />}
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

      {/* Import progress banner on Albums overview */}
      {importProgress && (
        <div className="rounded-2xl border border-accent/30 bg-accent-soft/50 px-4 py-3">
          <div className="flex items-center justify-between gap-3 text-xs font-medium text-ink">
            <span className="inline-flex min-w-0 items-center gap-2">
              <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-accent" />
              <span className="truncate">
                {importProgress.phase === "processing"
                  ? tr(
                      `正在写入“${importProgress.albumTitle}”`,
                      `Finishing import into “${importProgress.albumTitle}”`
                    )
                  : tr(
                      `正在导入到“${importProgress.albumTitle}”`,
                      `Importing into “${importProgress.albumTitle}”`
                    )}
              </span>
              {importProgress.currentFile && (
                <span className="hidden truncate text-[11px] font-normal text-ink-3 sm:inline">
                  · {importProgress.currentFile}
                </span>
              )}
            </span>
            <span className="flex shrink-0 items-center gap-2.5 tabular-nums text-ink-2">
              <span>
                {n(importProgress.done)} / {n(importProgress.total)}
                <span className="ml-1.5 text-ink-3">({Math.round(importProgress.fraction * 100)}%)</span>
              </span>
              <button
                type="button"
                onClick={() => importAbortRef.current?.abort()}
                className="rounded-lg border border-hairline bg-surface px-2 py-0.5 text-[11px] font-medium text-ink-2 transition hover:bg-hover hover:text-ink"
              >
                {tr("取消", "Cancel")}
              </button>
            </span>
          </div>
          <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-hairline">
            <div
              className="h-full origin-left rounded-full bg-accent transition-transform duration-150 ease-out"
              style={{
                transform: `scaleX(${Math.max(0.02, importProgress.fraction)})`,
              }}
            />
          </div>
        </div>
      )}

      {/* Albums Grid */}
      {mergedAlbums.length === 0 ? (
        <div className="rounded-2xl border border-dashed border-hairline-strong bg-surface py-16 text-center text-xs text-ink-3">
          {tr("还没有相册。在上面新建一个，或同步文件夹相册。", "No albums yet. Create one above, or sync folder albums.")}
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
          {mergedAlbums.map((alb) => {
            const isDropHovered = draggingFiles && hoveredAlbumId === alb.id;
            const isImportingHere = importProgress?.albumId === alb.id;
            return (
              <div
                key={alb.id}
                data-album-drop={alb.id}
                onClick={() => openAlbum(alb.id)}
                className={`group cursor-pointer overflow-hidden rounded-2xl border bg-surface transition ${
                  isDropHovered
                    ? "-translate-y-0.5 border-accent ring-2 ring-accent shadow-lg"
                    : draggingFiles && !readOnly
                      ? "border-dashed border-accent/50"
                      : "border-hairline hover:-translate-y-0.5 hover:shadow-md"
                }`}
              >
                <div className="relative aspect-[16/10] w-full overflow-hidden bg-surface-2">
                  {alb.cover_asset_id ? (
                    <FadeImage
                      src={media.thumb(alb.cover_asset_id, 480)}
                      alt={alb.title}
                      loading="lazy"
                      className="h-full w-full object-cover transition-[transform,opacity] duration-300 group-hover:scale-[1.03]"
                    />
                  ) : (
                    <div className="flex h-full w-full items-center justify-center text-ink-3">
                      <Images className="h-8 w-8" />
                    </div>
                  )}
                  {isDropHovered && (
                    <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center gap-1.5 bg-accent/88 px-4 text-center text-white backdrop-blur-[2px]">
                      <Upload className="h-5 w-5" />
                      <span className="text-xs font-semibold leading-snug">
                        {dragCount > 0
                          ? tr(
                              `松开将这 ${n(dragCount)} 个项目导入“${alb.title}”`,
                              `Drop ${n(dragCount)} ${dragCount === 1 ? "item" : "items"} into “${alb.title}”`
                            )
                          : tr(`松开导入到“${alb.title}”`, `Drop to import into “${alb.title}”`)}
                      </span>
                    </div>
                  )}
                  {!isDropHovered && isImportingHere && importProgress && (
                    <div className="pointer-events-none absolute inset-0 flex items-center justify-center bg-black/55 backdrop-blur-[2px]">
                      <span className="inline-flex items-center gap-1.5 rounded-full bg-black/75 px-3 py-1 text-xs font-medium text-white">
                        <Loader2 className="h-3.5 w-3.5 animate-spin" />
                        {tr(
                          `正在导入 ${n(importProgress.done)}/${n(importProgress.total)}`,
                          `Importing ${n(importProgress.done)}/${n(importProgress.total)}`
                        )}
                      </span>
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
                      openShareDialog(alb);
                    }}
                    title={tr("创建公开分享链接", "Create Public Share Link")}
                    className="mora-mutate rounded-lg p-1.5 text-ink-3 transition hover:bg-hover hover:text-accent"
                  >
                    <Share2 className="h-4 w-4" />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {draggingFiles && !readOnly && (
        <div className="pointer-events-none fixed bottom-6 left-1/2 z-40 -translate-x-1/2">
          <div className="flex items-center gap-2 rounded-2xl bg-bar px-4 py-2.5 text-xs font-medium text-bar-fg shadow-2xl backdrop-blur">
            <Upload className="h-3.5 w-3.5 text-accent" />
            {hoveredAlbum
              ? dragCount > 0
                ? tr(
                    `松开即可将这 ${n(dragCount)} 个项目导入相册“${hoveredAlbum.title}”`,
                    `Drop to import ${n(dragCount)} ${dragCount === 1 ? "item" : "items"} into “${hoveredAlbum.title}”`
                  )
                : tr(
                    `松开即可将这些照片导入相册“${hoveredAlbum.title}”`,
                    `Drop these photos into “${hoveredAlbum.title}”`
                  )
              : tr("拖动照片悬浮到任意相册卡片上，即可直接导入该相册", "Hover over any album card and drop to import photos")}
          </div>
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
                      disabled={busy === "revoke"}
                      onClick={() => handleDeleteShareLink(link.id)}
                      className="mora-mutate rounded-lg bg-danger/10 px-2.5 py-1 text-danger transition hover:bg-danger/15 active:scale-[0.98] disabled:opacity-50"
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
      {shareModal}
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
  const BTN = "inline-flex h-8 items-center gap-1 rounded-lg border border-hairline bg-surface px-2 text-xs font-medium text-ink-2 transition hover:bg-hover hover:text-ink";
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

  // The viewer fades out showing the photo it had; touch gets swipe, double-tap and pinch zoom.
  const viewer = usePresence(open !== null, 140);
  const lastOpen = useRef(open);
  if (open !== null) lastOpen.current = open;
  const shownIndex = open ?? (viewer.mounted ? lastOpen.current : null);
  const gestures = useStageGestures({
    enabled: open !== null && data?.assets[open]?.media_type !== "video",
    onSwipe: step,
    resetKey: open,
  });

  if (error !== null) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-canvas p-6 text-ink">
        <div className="absolute right-4 top-4">
          <ShareToggles />
        </div>
        <div className="max-w-md rounded-2xl border border-hairline bg-surface p-8 text-center">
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
  const current = shownIndex !== null ? data.assets[shownIndex] ?? null : null;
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
                {!canDownload && ` · ${tr("仅限浏览", "View only")}`}
              </p>
            </div>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            {canDownload && count > 0 && (
              <button
                onClick={() => downloadUrl(media.shareZip(token), `${(data.link.title || "mora-share").trim()}.zip`)}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-ink px-3 text-xs font-medium text-canvas transition hover:opacity-90 active:scale-[0.98]"
              >
                <Download className="h-3.5 w-3.5" />
                <span className="hidden sm:inline">{tr("下载全部", "Download all")}</span>
              </button>
            )}
            <ShareToggles />
            <a
              href="/"
              className="hidden h-8 items-center rounded-lg border border-hairline bg-surface px-3 text-xs font-medium text-ink transition hover:bg-hover sm:inline-flex"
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
                    className="inline-flex shrink-0 items-center gap-1 rounded-lg px-1.5 py-0.5 text-xs font-medium text-ink-3 transition hover:bg-hover hover:text-accent"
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
        <div data-state={viewer.state} className="mora-backdrop fixed inset-0 z-50 flex flex-col bg-black/92 text-white" onClick={() => setOpen(null)}>
          <div className="flex items-center justify-between gap-3 px-4 py-3 text-xs" onClick={(e) => e.stopPropagation()}>
            <span className="min-w-0 truncate font-medium text-white/80">
              {fileName(current)} <span className="text-white/45">· {(shownIndex ?? 0) + 1} / {count}</span>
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
          <div
            className={`relative flex min-h-0 flex-1 items-center justify-center overflow-hidden px-4 pb-6 ${current.media_type === "video" ? "" : "touch-none"}`}
            {...gestures.handlers}
            onClickCapture={(e) => gestures.justGestured() && e.stopPropagation()}
          >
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
                ref={gestures.bindTarget}
                src={media.thumb(current.id, 1440, token)}
                alt={current.rel_path}
                draggable={false}
                onClick={(e) => e.stopPropagation()}
                style={gestures.style}
                className="max-h-full max-w-full select-none rounded-lg object-contain transition-transform duration-200 ease-out"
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
