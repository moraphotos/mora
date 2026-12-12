import type { Lang } from "./i18n";
import type { PlaceNames } from "./types";

export function formatPlace(item: PlaceNames, lang: Lang) {
  return lang === "zh" ? item.place_name_zh || item.place_name : item.place_name || item.place_name_zh;
}

/** Thin fetch helpers for the Mora Core API (`/api/v1`). Session auth rides on the `mora_session` cookie. */

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string
  ) {
    super(message);
  }
}

async function errorOf(res: Response): Promise<ApiError> {
  const body = await res.json().catch(() => null);
  return new ApiError(res.status, body?.error ?? body?.detail ?? res.statusText);
}

/** JSON request; throws `ApiError` on non-2xx. Plain objects are sent as JSON bodies. */
export async function api<T = unknown>(
  path: string,
  init: Omit<RequestInit, "body"> & { body?: unknown } = {}
): Promise<T> {
  const { body, headers, ...rest } = init;
  const isRaw = body instanceof FormData || body instanceof Blob || typeof body === "string";
  const res = await fetch(`/api/v1${path}`, {
    credentials: "same-origin",
    ...rest,
    method: rest.method ?? (body !== undefined ? "POST" : "GET"),
    headers: body !== undefined && !isRaw ? { "Content-Type": "application/json", ...headers } : headers,
    body: body === undefined ? undefined : isRaw ? (body as BodyInit) : JSON.stringify(body),
  });
  if (!res.ok) throw await errorOf(res);
  if (res.status === 204) return undefined as T;
  return res.json() as Promise<T>;
}

export interface RenderResult {
  blob: Blob;
  url: string;
  device: string;
  ms: string;
  cache: string;
}

/** POST that returns an image (darkroom renders, contact sheets, LUTs). Caller revokes `url`. */
export async function apiBlob(path: string, body: unknown, signal?: AbortSignal): Promise<RenderResult> {
  const isForm = body instanceof FormData;
  const res = await fetch(`/api/v1${path}`, {
    method: "POST",
    credentials: "same-origin",
    signal,
    headers: isForm ? undefined : { "Content-Type": "application/json" },
    body: isForm ? body : JSON.stringify(body),
  });
  if (!res.ok) throw await errorOf(res);
  const blob = await res.blob();
  return {
    blob,
    url: URL.createObjectURL(blob),
    device: res.headers.get("x-mora-compute-device") ?? "GPU",
    ms: res.headers.get("x-mora-elapsed-ms") ?? "?",
    cache: res.headers.get("x-mora-cache") ?? "",
  };
}

/** Media URLs; public share pages must append `?share=TOKEN` when auth is on. */
export const media = {
  thumb: (id: string, size = 480, share?: string) =>
    `/api/v1/assets/${id}/thumb?size=${size}${share ? `&share=${encodeURIComponent(share)}` : ""}`,
  original: (id: string, share?: string) =>
    `/api/v1/assets/${id}/original${share ? `?share=${encodeURIComponent(share)}` : ""}`,
  stream: (id: string, share?: string) =>
    `/api/v1/assets/${id}/stream${share ? `?share=${encodeURIComponent(share)}` : ""}`,
  shareZip: (token: string) => `/api/v1/share/${encodeURIComponent(token)}/download.zip`,
};

export function downloadBlob(blob: Blob, filename: string) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}

/** Trigger a native browser download for a media URL. */
export function downloadUrl(url: string, filename?: string) {
  const a = document.createElement("a");
  a.href = url;
  a.download = filename || "";
  a.rel = "noopener";
  document.body.appendChild(a);
  a.click();
  a.remove();
}

/** Trigger sequential original downloads for one or more assets (staggered so browsers don't drop batch downloads). */
export function downloadAssets(items: { id: string; original_filename?: string }[], share?: string) {
  items.forEach((item, idx) => {
    const run = () => downloadUrl(media.original(item.id, share), item.original_filename);
    if (idx === 0) run();
    else setTimeout(run, idx * 220);
  });
}

/** Download multiple assets or an entire album as a server-streamed uncompressed ZIP; falls back gracefully on 404. */
export async function downloadZip(
  body: { asset_ids?: string[]; album_id?: string; filename?: string },
  fallbackItems?: { id: string; original_filename?: string }[]
): Promise<boolean> {
  if (!body.album_id && body.asset_ids && body.asset_ids.length === 1 && fallbackItems?.length === 1) {
    downloadUrl(media.original(fallbackItems[0].id), fallbackItems[0].original_filename);
    return true;
  }
  const res = await fetch("/api/v1/download/zip", {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (res.status === 404 && fallbackItems?.length) {
    downloadAssets(fallbackItems);
    return false;
  }
  if (!res.ok) throw await errorOf(res);
  const blob = await res.blob();
  const disp = res.headers.get("content-disposition") ?? "";
  const m = disp.match(/filename="?([^"]+)"?/i);
  const name = m?.[1] || body.filename || "mora-photos.zip";
  downloadBlob(blob, name.endsWith(".zip") ? name : `${name}.zip`);
  return true;
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v >= 100 ? v.toFixed(0) : v.toFixed(1)} ${units[i]}`;
}

export function formatDuration(ms: number | null | undefined): string {
  if (!ms) return "0:00";
  const s = Math.round(ms / 1000);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${m}:${sec}`;
}

export const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

/** True when a keyboard event happens inside a text field (shortcuts should stay out of the way). */
export function isTyping(e: KeyboardEvent): boolean {
  const t = e.target as HTMLElement | null;
  return !!t && (["INPUT", "TEXTAREA", "SELECT"].includes(t.tagName) || t.isContentEditable);
}
