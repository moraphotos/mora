import { api, ApiError } from "./api";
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

const UPLOAD_CONCURRENCY = 3;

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

export interface UploadProgress {
  /** Number of files fully saved on the server (and added to album if applicable). */
  done: number;
  /** Number of files that failed individually. */
  failed: number;
  /** Total files in this import job. */
  total: number;
  /** Real bytes uploaded so far across all files. */
  bytesLoaded: number;
  /** Total bytes across all files. */
  bytesTotal: number;
  /** Smooth 0..1 overall progress (0.82 weight on real transfer bytes + 0.18 on server completion). */
  fraction: number;
  /** Filename currently being uploaded/processed. */
  currentFile: string;
  /** Whether we're actively streaming bytes or waiting on server indexing/saving. */
  phase: "uploading" | "processing";
}

export interface UploadResult {
  uploaded: Asset[];
  failed: { file: File; error: string }[];
  cancelled: boolean;
}

export interface BatchUploadOptions {
  vaultId: string;
  files: File[];
  actorUserId?: string;
  albumId?: string;
  concurrency?: number;
  signal?: AbortSignal;
  onProgress?: (progress: UploadProgress) => void;
  /** Called immediately after each individual file is saved (and linked to album), so UI can show photos incrementally. */
  onAssetUploaded?: (asset: Asset) => void;
}

function uploadSingleFileXhr(
  vaultId: string,
  file: File,
  actorUserId: string | undefined,
  onBytes: (loaded: number, total: number) => void,
  signal?: AbortSignal
): Promise<Asset[]> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(new DOMException("Upload cancelled", "AbortError"));
      return;
    }
    const xhr = new XMLHttpRequest();
    xhr.open("POST", `/api/v1/vaults/${vaultId}/upload`, true);
    xhr.withCredentials = true;
    xhr.responseType = "text";

    const onAbort = () => xhr.abort();
    signal?.addEventListener("abort", onAbort, { once: true });
    const cleanup = () => signal?.removeEventListener("abort", onAbort);

    xhr.upload.onprogress = (e) => {
      if (e.lengthComputable) onBytes(Math.min(e.loaded, e.total), e.total);
      else onBytes(Math.min(e.loaded, file.size), Math.max(1, file.size));
    };

    xhr.onload = () => {
      cleanup();
      onBytes(file.size, Math.max(1, file.size));
      if (xhr.status >= 200 && xhr.status < 300) {
        try {
          resolve(JSON.parse(xhr.responseText || "[]") as Asset[]);
        } catch {
          reject(new ApiError(xhr.status, "Invalid server response"));
        }
      } else {
        let msg = xhr.statusText || `HTTP ${xhr.status}`;
        try {
          const parsed = JSON.parse(xhr.responseText || "{}");
          if (parsed?.error || parsed?.detail) msg = parsed.error ?? parsed.detail;
        } catch {
          // ignore
        }
        reject(new ApiError(xhr.status, msg));
      }
    };

    xhr.onerror = () => {
      cleanup();
      reject(new Error("Network error"));
    };

    xhr.onabort = () => {
      cleanup();
      reject(new DOMException("Upload cancelled", "AbortError"));
    };

    const fd = new FormData();
    if (actorUserId) fd.append("actor_user_id", actorUserId);
    fd.append("file", file, file.name);
    xhr.send(fd);
  });
}

/**
 * Upload files per-file with controlled concurrency, real XHR byte progress,
 * incremental completion callbacks, per-file error resilience, and cancellation support.
 */
export async function uploadFilesWithProgress({
  vaultId,
  files,
  actorUserId,
  albumId,
  concurrency = UPLOAD_CONCURRENCY,
  signal,
  onProgress,
  onAssetUploaded,
}: BatchUploadOptions): Promise<UploadResult> {
  if (!files.length) return { uploaded: [], failed: [], cancelled: false };

  const total = files.length;
  const bytesTotal = Math.max(
    1,
    files.reduce((sum, f) => sum + Math.max(1, f.size), 0)
  );
  const perFileLoaded = new Float64Array(total);
  const perFileDone = new Uint8Array(total);
  const uploaded: Asset[] = [];
  const failed: { file: File; error: string }[] = [];
  let done = 0;
  let failedCount = 0;
  let cancelled = false;
  let currentFile = files[0].name;
  let lastEmit = 0;

  const emit = (force = false) => {
    const now = performance.now();
    if (!force && now - lastEmit < 60) return;
    lastEmit = now;
    let bytesLoaded = 0;
    for (let i = 0; i < total; i++) bytesLoaded += perFileLoaded[i];
    bytesLoaded = Math.min(bytesLoaded, bytesTotal);
    const finished = done + failedCount;
    const transferFrac = bytesLoaded / bytesTotal;
    const finishFrac = finished / total;
    // Blend real transfer progress (0.82) with server-confirmed completion (0.18),
    // reaching 1.0 only once all files are actually committed on the server.
    const fraction = finished >= total ? 1 : Math.min(0.98, transferFrac * 0.82 + finishFrac * 0.18);
    const phase: "uploading" | "processing" = bytesLoaded >= bytesTotal && finished < total ? "processing" : "uploading";
    onProgress?.({
      done,
      failed: failedCount,
      total,
      bytesLoaded,
      bytesTotal,
      fraction,
      currentFile,
      phase,
    });
  };

  emit(true);

  let cursor = 0;
  const workerCount = Math.max(1, Math.min(concurrency, total));

  async function worker() {
    while (true) {
      if (signal?.aborted) {
        cancelled = true;
        return;
      }
      const idx = cursor++;
      if (idx >= total) return;
      const file = files[idx];
      currentFile = file.name;
      emit(false);

      try {
        const res = await uploadSingleFileXhr(
          vaultId,
          file,
          actorUserId,
          (loaded, fTotal) => {
            const weight = Math.max(1, file.size);
            perFileLoaded[idx] = Math.min(weight, (loaded / Math.max(1, fTotal)) * weight);
            currentFile = file.name;
            emit(false);
          },
          signal
        );
        if (albumId && res.length > 0) {
          await api(`/albums/${albumId}/assets`, {
            body: { asset_ids: res.map((a) => a.id) },
          });
        }
        perFileLoaded[idx] = Math.max(1, file.size);
        perFileDone[idx] = 1;
        done++;
        for (const a of res) {
          uploaded.push(a);
          onAssetUploaded?.(a);
        }
        emit(true);
      } catch (err) {
        if ((err as DOMException)?.name === "AbortError" || signal?.aborted) {
          cancelled = true;
          return;
        }
        perFileLoaded[idx] = Math.max(1, file.size);
        perFileDone[idx] = 1;
        failedCount++;
        failed.push({ file, error: (err as Error)?.message || "Upload failed" });
        emit(true);
      }
    }
  }

  await Promise.all(Array.from({ length: workerCount }, () => worker()));
  emit(true);
  return { uploaded, failed, cancelled };
}

/** Backwards-compatible helper returning uploaded Asset[]. */
export async function uploadFilesInBatches(opts: BatchUploadOptions): Promise<Asset[]> {
  const result = await uploadFilesWithProgress(opts);
  if (result.uploaded.length === 0 && result.failed.length > 0 && !result.cancelled) {
    throw new Error(result.failed[0].error);
  }
  return result.uploaded;
}
