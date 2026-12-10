import { api } from "./api";
import { Asset } from "./types";

export const MEDIA_ACCEPT =
  "image/*,video/*,.dng,.cr2,.cr3,.nef,.arw,.raf,.rw2,.heic,.heif,.hif";

const SUPPORTED_EXTS = new Set([
  "jpg",
  "jpeg",
  "png",
  "webp",
  "heic",
  "heif",
  "hif",
  "dng",
  "raf",
  "arw",
  "cr2",
  "cr3",
  "nef",
  "rw2",
  "mp4",
  "mov",
]);

const MAX_BATCH_FILES = 12;
const MAX_BATCH_BYTES = 80 * 1024 * 1024; // Server cap is 200 MB; stay well below it.

/** Minimal FileSystemEntry typings for recursive folder drops (webkitGetAsEntry). */
interface FsEntry {
  isFile: boolean;
  isDirectory: boolean;
  name: string;
}
interface FsFileEntry extends FsEntry {
  isFile: true;
  file: (ok: (f: File) => void, err?: (e: DOMException) => void) => void;
}
interface FsDirReader {
  readEntries: (ok: (entries: FsEntry[]) => void, err?: (e: DOMException) => void) => void;
}
interface FsDirEntry extends FsEntry {
  isDirectory: true;
  createReader: () => FsDirReader;
}
type WebkitItem = DataTransferItem & { webkitGetAsEntry?: () => FsEntry | null };

export function hasDraggedFiles(dt: DataTransfer | null | undefined): boolean {
  if (!dt) return false;
  return Array.from(dt.types ?? []).includes("Files");
}

/** Approximate count of dragged file/folder items available during `dragover` (before `drop`). */
export function draggedFileCount(dt: DataTransfer | null | undefined): number {
  if (!dt) return 0;
  if (dt.items && dt.items.length > 0) {
    let count = 0;
    for (let i = 0; i < dt.items.length; i++) {
      if (dt.items[i].kind === "file") count++;
    }
    if (count > 0) return count;
  }
  return dt.files?.length ?? 0;
}

export function isSupportedMediaFile(file: File): boolean {
  const name = file.name || "";
  if (!name || name.startsWith(".") || name.startsWith("._")) return false;
  if (file.type.startsWith("image/") || file.type.startsWith("video/")) return true;
  const dot = name.lastIndexOf(".");
  if (dot < 0) return false;
  return SUPPORTED_EXTS.has(name.slice(dot + 1).toLowerCase());
}

function readFileEntry(entry: FsFileEntry): Promise<File | null> {
  return new Promise((resolve) => {
    entry.file(
      (f) => resolve(f),
      () => resolve(null)
    );
  });
}

async function readAllDirEntries(dir: FsDirEntry): Promise<FsEntry[]> {
  const reader = dir.createReader();
  const out: FsEntry[] = [];
  while (true) {
    const batch = await new Promise<FsEntry[]>((resolve) => {
      reader.readEntries(
        (entries) => resolve(entries),
        () => resolve([])
      );
    });
    if (batch.length === 0) break;
    out.push(...batch);
  }
  return out;
}

async function walkEntry(entry: FsEntry, out: File[]): Promise<void> {
  if (entry.name.startsWith(".") || entry.name === "__MACOSX" || entry.name === "@eaDir") return;
  if (entry.isFile) {
    const f = await readFileEntry(entry as FsFileEntry);
    if (f) out.push(f);
    return;
  }
  if (entry.isDirectory) {
    const children = await readAllDirEntries(entry as FsDirEntry);
    for (const child of children) {
      await walkEntry(child, out);
    }
  }
}

/**
 * Extract all dropped media files (recursively traversing dropped folders).
 * MUST be invoked synchronously inside the `drop` event handler so `DataTransferItem`s are captured
 * before the browser clears `dataTransfer`.
 */
export function extractDroppedFiles(dt: DataTransfer): Promise<{ files: File[]; skipped: number }> {
  const entries: FsEntry[] = [];
  if (dt.items && dt.items.length > 0) {
    for (let i = 0; i < dt.items.length; i++) {
      const item = dt.items[i] as WebkitItem;
      if (item.kind !== "file") continue;
      const entry = item.webkitGetAsEntry?.() ?? null;
      if (entry) entries.push(entry);
    }
  }
  const fallbackFiles = Array.from(dt.files ?? []);

  return (async () => {
    let raw: File[];
    if (entries.length > 0) {
      raw = [];
      for (const entry of entries) {
        await walkEntry(entry, raw);
      }
    } else {
      raw = fallbackFiles;
    }
    const files: File[] = [];
    let skipped = 0;
    for (const f of raw) {
      if (isSupportedMediaFile(f)) files.push(f);
      else skipped++;
    }
    return { files, skipped };
  })();
}

/** Filter a file picker's `FileList` to supported media files. */
export function filterMediaFiles(list: FileList | File[]): { files: File[]; skipped: number } {
  const arr = Array.from(list);
  const files: File[] = [];
  let skipped = 0;
  for (const f of arr) {
    if (isSupportedMediaFile(f)) files.push(f);
    else skipped++;
  }
  return { files, skipped };
}

export interface BatchUploadOptions {
  vaultId: string;
  files: File[];
  actorUserId?: string;
  albumId?: string;
  onProgress?: (done: number, total: number) => void;
}

/**
 * Upload files to a vault in safe size/count chunks, optionally adding each batch directly to an album.
 */
export async function uploadFilesInBatches({
  vaultId,
  files,
  actorUserId,
  albumId,
  onProgress,
}: BatchUploadOptions): Promise<Asset[]> {
  if (!files.length) return [];

  const batches: File[][] = [];
  let current: File[] = [];
  let currentBytes = 0;
  for (const f of files) {
    if (
      current.length > 0 &&
      (current.length >= MAX_BATCH_FILES || currentBytes + f.size > MAX_BATCH_BYTES)
    ) {
      batches.push(current);
      current = [];
      currentBytes = 0;
    }
    current.push(f);
    currentBytes += f.size;
  }
  if (current.length > 0) batches.push(current);

  const uploaded: Asset[] = [];
  let done = 0;
  onProgress?.(0, files.length);

  for (const batch of batches) {
    const fd = new FormData();
    if (actorUserId) fd.append("actor_user_id", actorUserId);
    for (const f of batch) fd.append("file", f, f.name);
    const res = await api<Asset[]>(`/vaults/${vaultId}/upload`, {
      method: "POST",
      body: fd,
    });
    if (albumId && res.length > 0) {
      await api(`/albums/${albumId}/assets`, {
        body: { asset_ids: res.map((a) => a.id) },
      });
    }
    uploaded.push(...res);
    done += batch.length;
    onProgress?.(done, files.length);
  }

  return uploaded;
}
