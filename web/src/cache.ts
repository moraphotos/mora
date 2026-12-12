/**
 * Client-side caching layer for Mora Photos:
 * - IndexedDB (`mora-cache-v1`) for persistent Stale-While-Revalidate snapshots across reloads
 *   (timeline lists, shell bootstrap, albums, entities, slim map points).
 * - In-memory Map cache for 0ms tab switches and scroll-position restoration.
 * - Bounded LRU caches for Asset + StackDetail + 1440px image prefetching in the Lightbox.
 */

import { api, media } from "./api";
import { Asset, PlaceNames, StackDetail } from "./types";

/* ------------------------------------------------------------------ types */

export interface MapPoint extends PlaceNames {
  id: string;
  stack_id: string;
  lat: number;
  lng: number;
  taken_at: string | null;
  trip_folder: string;
  filename: string;
  camera_model: string | null;
  dominant_color: string | null;
}

/* ------------------------------------------------------------------ IndexedDB KV */

const DB_NAME = "mora-cache-v1";
const STORE = "kv";

let dbPromise: Promise<IDBDatabase | null> | null = null;

function openDb(): Promise<IDBDatabase | null> {
  if (typeof indexedDB === "undefined") return Promise.resolve(null);
  if (!dbPromise) {
    dbPromise = new Promise((resolve) => {
      try {
        const req = indexedDB.open(DB_NAME, 1);
        req.onupgradeneeded = () => {
          const db = req.result;
          if (!db.objectStoreNames.contains(STORE)) db.createObjectStore(STORE);
        };
        req.onsuccess = () => resolve(req.result);
        req.onerror = () => resolve(null);
      } catch {
        resolve(null);
      }
    });
  }
  return dbPromise;
}

export async function idbGet<T>(key: string): Promise<T | null> {
  const db = await openDb();
  if (!db) return null;
  return new Promise((resolve) => {
    try {
      const tx = db.transaction(STORE, "readonly");
      const req = tx.objectStore(STORE).get(key);
      req.onsuccess = () => resolve((req.result as T | undefined) ?? null);
      req.onerror = () => resolve(null);
    } catch {
      resolve(null);
    }
  });
}

export async function idbSet<T>(key: string, value: T): Promise<void> {
  const db = await openDb();
  if (!db) return;
  return new Promise((resolve) => {
    try {
      const tx = db.transaction(STORE, "readwrite");
      tx.objectStore(STORE).put(value, key);
      tx.oncomplete = () => resolve();
      tx.onerror = () => resolve();
      tx.onabort = () => resolve();
    } catch {
      resolve();
    }
  });
}

export async function idbDel(key: string): Promise<void> {
  const db = await openDb();
  if (!db) return;
  return new Promise((resolve) => {
    try {
      const tx = db.transaction(STORE, "readwrite");
      tx.objectStore(STORE).delete(key);
      tx.oncomplete = () => resolve();
      tx.onerror = () => resolve();
    } catch {
      resolve();
    }
  });
}

export async function idbClearAll(): Promise<void> {
  const db = await openDb();
  if (!db) return;
  return new Promise((resolve) => {
    try {
      const tx = db.transaction(STORE, "readwrite");
      tx.objectStore(STORE).clear();
      tx.oncomplete = () => resolve();
      tx.onerror = () => resolve();
    } catch {
      resolve();
    }
  });
}

/* ------------------------------------------------------------------ in-memory SWR & scroll */

const memStore = new Map<string, unknown>();
const scrollStore = new Map<string, number>();

export function memGet<T>(key: string): T | undefined {
  return memStore.get(key) as T | undefined;
}

export function memSet<T>(key: string, value: T): void {
  memStore.set(key, value);
}

export function memDel(key: string): void {
  memStore.delete(key);
}

export function clearMemCaches(): void {
  memStore.clear();
  scrollStore.clear();
  assetCache.clear();
  stackCache.clear();
}

export function getScrollPos(key: string): number {
  return scrollStore.get(key) ?? 0;
}

export function setScrollPos(key: string, top: number): void {
  scrollStore.set(key, top);
}

/* ------------------------------------------------------------------ bounded LRU */

export class LruCache<K, V> {
  private map = new Map<K, V>();
  constructor(private readonly max: number) {}

  get(key: K): V | undefined {
    const v = this.map.get(key);
    if (v === undefined) return undefined;
    this.map.delete(key);
    this.map.set(key, v);
    return v;
  }

  set(key: K, value: V): void {
    if (this.map.has(key)) this.map.delete(key);
    this.map.set(key, value);
    if (this.map.size > this.max) {
      const oldest = this.map.keys().next().value;
      if (oldest !== undefined) this.map.delete(oldest);
    }
  }

  delete(key: K): void {
    this.map.delete(key);
  }

  clear(): void {
    this.map.clear();
  }
}

export const assetCache = new LruCache<string, Asset>(256);
export const stackCache = new LruCache<string, StackDetail>(160);

const inflightAssets = new Map<string, Promise<Asset>>();
const inflightStacks = new Map<string, Promise<StackDetail | null>>();
const prefetchedUrls = new Set<string>();

/** Fetch Asset with LRU cache & deduplication; pass `fresh: true` to force re-fetch. */
export function fetchAssetCached(id: string, fresh = false): Promise<Asset> {
  if (!fresh) {
    const hit = assetCache.get(id);
    if (hit) return Promise.resolve(hit);
    const pending = inflightAssets.get(id);
    if (pending) return pending;
  }
  const p = api<Asset>(`/assets/${id}`)
    .then((a) => {
      assetCache.set(id, a);
      return a;
    })
    .finally(() => inflightAssets.delete(id));
  inflightAssets.set(id, p);
  return p;
}

/** Fetch StackDetail with LRU cache & deduplication; pass `fresh: true` to force re-fetch. */
export function fetchStackCached(stackId: string, fresh = false): Promise<StackDetail | null> {
  if (!fresh) {
    const hit = stackCache.get(stackId);
    if (hit) return Promise.resolve(hit);
    const pending = inflightStacks.get(stackId);
    if (pending) return pending;
  }
  const p = api<StackDetail>(`/stacks/${stackId}`)
    .then((st) => {
      stackCache.set(stackId, st);
      for (const l of st.layers) assetCache.set(l.id, l);
      return st;
    })
    .catch(() => null)
    .finally(() => inflightStacks.delete(stackId));
  inflightStacks.set(stackId, p);
  return p;
}

/** Invalidate cached Asset & its StackDetail after a mutation (favorite, archive, recipe, caption, delete). */
export function invalidateAsset(id: string, stackId?: string): void {
  const existing = assetCache.get(id);
  const sid = stackId ?? existing?.stack_id;
  assetCache.delete(id);
  if (sid) stackCache.delete(sid);
}

/** Warm browser HTTP/image cache for a preview image without blocking rendering. */
export function prefetchImage(url: string): void {
  if (!url || prefetchedUrls.has(url)) return;
  if (prefetchedUrls.size > 400) prefetchedUrls.clear();
  prefetchedUrls.add(url);
  const img = new Image();
  img.decoding = "async";
  img.src = url;
}

/** Silently prefetch neighbor asset metadata, stack, and 1440px preview image for smooth ← / → flipping. */
export function prefetchNeighbor(id: string, knownStackId?: string, isVideo = false): void {
  if (!isVideo) prefetchImage(media.thumb(id, 1440));
  fetchAssetCached(id)
    .then((a) => {
      const sid = knownStackId || a.stack_id;
      if (sid) fetchStackCached(sid).catch(() => {});
    })
    .catch(() => {});
}
