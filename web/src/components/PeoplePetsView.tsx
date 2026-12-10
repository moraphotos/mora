import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  Check,
  CheckCircle2,
  ChevronDown,
  Eye,
  EyeOff,
  GitMerge,
  Images,
  Loader2,
  PawPrint,
  Pencil,
  SlidersHorizontal,
  UserCheck,
  UserX,
  Users,
  X,
} from "lucide-react";
import { Asset, AssetDetection, EntityCluster, MergeSuggestion } from "../types";
import { api, isTyping, media } from "../api";
import { useI18n } from "../i18n";
import { idbGet, idbSet, memGet, memSet } from "../cache";
import { ErrorBanner, FadeImage, useDismiss, useLongPress } from "../ui";

/** Server defaults (`/entities/recluster`): faces 0.60, pets 0.72; allowed 0.50–0.95. */
const DEFAULT_THRESHOLD = { person: 0.6, pet: 0.72 };

type Tr = (zh: string, en: string) => string;

const SPECIES_ZH: Record<string, string> = { cat: "猫", dog: "狗", bird: "鸟", horse: "马", rabbit: "兔子", hamster: "仓鼠" };
const speciesLabel = (species: string, tr: Tr) => tr(SPECIES_ZH[species.toLowerCase()] ?? species, species);

const sameJson = (a: unknown, b: unknown) => a === b || JSON.stringify(a) === JSON.stringify(b);

/** Stale-while-revalidate list: memory now, IndexedDB if memory is cold, network to refresh. */
function remember<T>(key: string, value: T) {
  memSet(key, value);
  idbSet(key, value);
}

const entityName = (e: EntityCluster, tr: Tr) =>
  e.name ?? (e.kind === "person" ? tr("未命名", "Unnamed") : tr(`未命名的${speciesLabel(e.species, tr)}`, `Unnamed ${e.species}`));

interface PeoplePetsViewProps {
  /** Account the cache belongs to, so clusters never leak across sign-ins. */
  cacheScope?: string;
  selectedEntityId: string | null;
  onSelectEntityId: (id: string | null) => void;
  onOpenAsset: (asset: Asset, list: Asset[]) => void;
  onToast: (msg: string) => void;
}

export function PeoplePetsView({
  cacheScope = "local",
  selectedEntityId,
  onSelectEntityId,
  onOpenAsset,
  onToast,
}: PeoplePetsViewProps) {
  const { tr, locale } = useI18n();
  const n = (v: number) => v.toLocaleString(locale);
  const [kindFilter, setKindFilter] = useState<"all" | "person" | "pet">("all");
  const entitiesKey = `${cacheScope}:entities:${kindFilter}`;
  const hiddenCacheKey = `${cacheScope}:hidden-entities`;
  const assetsKey = (id: string) => `${cacheScope}:entity-assets:${id}`;
  const [entities, setEntities] = useState<EntityCluster[]>(() => memGet<EntityCluster[]>(entitiesKey) ?? []);
  const [hiddenEntities, setHiddenEntities] = useState<EntityCluster[]>(() => memGet<EntityCluster[]>(hiddenCacheKey) ?? []);
  const [showHidden, setShowHidden] = useState(false);
  const [loadingHidden, setLoadingHidden] = useState(false);
  const [coverOverrides, setCoverOverrides] = useState<Record<string, string>>({});
  const [loadingEntities, setLoadingEntities] = useState(() => !memGet<EntityCluster[]>(entitiesKey));
  const [entitiesError, setEntitiesError] = useState<string | null>(null);
  const [entityAssets, setEntityAssets] = useState<Asset[]>(() =>
    (selectedEntityId && memGet<Asset[]>(`${cacheScope}:entity-assets:${selectedEntityId}`)) || []
  );
  const [loadingAssets, setLoadingAssets] = useState(false);
  const [assetsError, setAssetsError] = useState<string | null>(null);
  const [assetsReload, setAssetsReload] = useState(0);
  /** Multi-select inside an opened person/pet detail view. */
  const [selectMode, setSelectMode] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [detailActionBusy, setDetailActionBusy] = useState<"exclude" | "avatar" | null>(null);
  const longPress = useLongPress();
  /** One write at a time: rename, merge, hide, unhide. */
  const [busy, setBusy] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [nameDraft, setNameDraft] = useState("");
  const [mergeSourceId, setMergeSourceId] = useState<string | null>(null);
  const [threshold, setThreshold] = useState(DEFAULT_THRESHOLD);
  const [reclustering, setReclustering] = useState(false);
  const [groupingOpen, setGroupingOpen] = useState(false);
  const [busyPair, setBusyPair] = useState(false);
  const [suggestions, setSuggestions] = useState<MergeSuggestion[]>([]);
  const [skipped, setSkipped] = useState<Set<string>>(new Set());
  const groupingRef = useRef<HTMLDivElement | null>(null);
  useDismiss(groupingRef, groupingOpen, () => setGroupingOpen(false));

  const putEntities = useCallback(
    (list: EntityCluster[]) => {
      remember(entitiesKey, list);
      setEntities((prev) => (sameJson(prev, list) ? prev : list));
    },
    [entitiesKey]
  );

  const putHidden = useCallback(
    (list: EntityCluster[]) => {
      remember(hiddenCacheKey, list);
      setHiddenEntities((prev) => (sameJson(prev, list) ? prev : list));
    },
    [hiddenCacheKey]
  );

  const loadEntities = useCallback(async () => {
    setEntitiesError(null);
    const qs = kindFilter === "all" ? "" : `?kind=${kindFilter}`;
    try {
      const list = await api<EntityCluster[]>(`/entities${qs}`);
      putEntities(list);
      // Drop any entity from local hidden list if it is visible again on the server.
      const visibleIds = new Set(list.filter((e) => !e.hidden).map((e) => e.id));
      setHiddenEntities((prev) => {
        const next = prev.filter((e) => !visibleIds.has(e.id));
        if (next.length !== prev.length) remember(hiddenCacheKey, next);
        return next;
      });
    } catch (e) {
      setEntitiesError((e as Error).message);
    } finally {
      setLoadingEntities(false);
    }
  }, [kindFilter, putEntities, hiddenCacheKey]);

  const loadHiddenEntities = useCallback(async () => {
    setLoadingHidden(true);
    try {
      const all = await api<EntityCluster[]>("/entities?include_hidden=true");
      const serverHidden = all.filter((e) => e.hidden);
      const visibleIds = new Set(all.filter((e) => !e.hidden).map((e) => e.id));
      const existingLocal = memGet<EntityCluster[]>(hiddenCacheKey) ?? [];
      const mergedMap = new Map<string, EntityCluster>();
      for (const e of serverHidden) mergedMap.set(e.id, e);
      for (const e of existingLocal) {
        if (!visibleIds.has(e.id) && !mergedMap.has(e.id)) mergedMap.set(e.id, { ...e, hidden: true });
      }
      putHidden([...mergedMap.values()]);
    } catch {
      // Fall back silently to locally cached hidden entities.
    } finally {
      setLoadingHidden(false);
    }
  }, [hiddenCacheKey, putHidden]);

  useEffect(() => {
    let alive = true;
    if (!memGet<EntityCluster[]>(hiddenCacheKey)) {
      idbGet<EntityCluster[]>(hiddenCacheKey).then((list) => {
        if (!alive || !list) return;
        memSet(hiddenCacheKey, list);
        setHiddenEntities(list);
      });
    }
    loadHiddenEntities();
    return () => {
      alive = false;
    };
  }, [hiddenCacheKey, loadHiddenEntities]);

  useEffect(() => {
    if (showHidden) loadHiddenEntities();
  }, [showHidden, loadHiddenEntities]);

  useEffect(() => {
    let alive = true;
    const hit = memGet<EntityCluster[]>(entitiesKey);
    setEntities(hit ?? []);
    setLoadingEntities(!hit);
    if (!hit)
      idbGet<EntityCluster[]>(entitiesKey).then((list) => {
        if (!alive || !list || memGet(entitiesKey)) return;
        memSet(entitiesKey, list);
        setEntities(list);
        setLoadingEntities(false);
      });
    loadEntities();
    return () => {
      alive = false;
    };
  }, [entitiesKey, loadEntities]);

  const loadSuggestions = useCallback(async () => {
    const kinds = kindFilter === "all" ? (["person", "pet"] as const) : [kindFilter];
    const lists = await Promise.all(kinds.map((k) => api<MergeSuggestion[]>(`/entities/merge-suggestions?kind=${k}`).catch(() => [])));
    setSuggestions(lists.flat().sort((a, b) => b.similarity - a.similarity));
  }, [kindFilter]);

  useEffect(() => {
    loadSuggestions();
  }, [loadSuggestions]);

  async function recluster(kind: "person" | "pet", value: number) {
    setReclustering(true);
    try {
      const list = await api<EntityCluster[]>("/entities/recluster", { body: { kind, threshold: value } });
      putEntities([...entities.filter((e) => e.kind !== kind), ...list]);
      setSkipped(new Set());
      await loadSuggestions();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setReclustering(false);
    }
  }

  const pairKey = (s: MergeSuggestion) => `${s.entity_a.id}|${s.entity_b.id}`;
  const pair = suggestions.find((s) => !skipped.has(pairKey(s)));

  async function answerPair(same: boolean) {
    if (!pair || busyPair) return;
    if (!same) return setSkipped((prev) => new Set(prev).add(pairKey(pair)));
    setBusyPair(true);
    // Keep the named (or larger) cluster; fold the other into it.
    const { entity_a: a, entity_b: b } = pair;
    const [target, source] = !!b.name && !a.name ? [b, a] : !!a.name && !b.name ? [a, b] : a.asset_count >= b.asset_count ? [a, b] : [b, a];
    try {
      await api(`/entities/${source.id}/merge/${target.id}`, { method: "POST" });
      onToast(tr(`已合并到“${entityName(target, tr)}”`, `Merged into “${entityName(target, tr)}”`));
      setSuggestions((prev) => prev.filter((s) => ![s.entity_a.id, s.entity_b.id].includes(source.id)));
      await loadEntities();
      await loadSuggestions();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setBusyPair(false);
    }
  }

  useEffect(() => {
    if (!pair || selectedEntityId) return;
    function onKey(e: KeyboardEvent) {
      if (isTyping(e) || e.metaKey || e.ctrlKey || e.altKey || document.documentElement.dataset.demo !== undefined) return;
      const k = e.key.toLowerCase();
      if (k === "y" || k === "n") {
        e.preventDefault();
        answerPair(k === "y");
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  // Layout effect: the cache-or-skeleton decision lands before paint, so "no photos" never flashes.
  useLayoutEffect(() => {
    setAssetsError(null);
    if (!selectedEntityId) {
      setEntityAssets([]);
      setLoadingAssets(false);
      return;
    }
    const key = assetsKey(selectedEntityId);
    let alive = true;
    const hit = memGet<Asset[]>(key);
    setEntityAssets(hit ?? []);
    setLoadingAssets(!hit);
    if (!hit)
      idbGet<Asset[]>(key).then((list) => {
        if (!alive || !list || memGet(key)) return;
        memSet(key, list);
        setEntityAssets(list);
        setLoadingAssets(false);
      });
    api<Asset[]>(`/entities/${selectedEntityId}/assets`)
      .then((list) => {
        remember(key, list);
        if (alive) setEntityAssets((prev) => (sameJson(prev, list) ? prev : list));
      })
      .catch((e: Error) => alive && setAssetsError(e.message || "network"))
      .finally(() => alive && setLoadingAssets(false));
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedEntityId, cacheScope, assetsReload]);

  // Reset photo selection whenever switching person/pet detail view.
  useEffect(() => {
    setSelectMode(false);
    setSelectedIds(new Set());
  }, [selectedEntityId]);

  const detailSelecting = selectMode || selectedIds.size > 0;
  useEffect(() => {
    if (!detailSelecting || !selectedEntityId) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      setSelectedIds(new Set());
      setSelectMode(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [detailSelecting, selectedEntityId]);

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

  /** Runs one write at a time; a second click while it is in flight does nothing. */
  async function write(run: () => Promise<void>) {
    if (busy) return;
    setBusy(true);
    try {
      await run();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  const saveName = (entityId: string) =>
    write(async () => {
      await api(`/entities/${entityId}`, { method: "PATCH", body: { name: nameDraft } });
      setEditingId(null);
      onToast(tr(`已保存名字“${nameDraft || "未命名"}”`, `Saved name “${nameDraft || "Unnamed"}”`));
      await loadEntities();
    });

  const hideEntity = (entity: EntityCluster) =>
    write(async () => {
      const prevEntities = entities;
      // Optimistic removal from visible grid + record in hidden list.
      putEntities(entities.filter((e) => e.id !== entity.id));
      putHidden([{ ...entity, hidden: true }, ...hiddenEntities.filter((e) => e.id !== entity.id)]);
      if (selectedEntityId === entity.id) onSelectEntityId(null);
      try {
        await api(`/entities/${entity.id}`, { method: "PATCH", body: { hidden: true } });
        onToast(tr("已隐藏，可在“已隐藏人物”找回", "Hidden — you can restore them in “Hidden people”"));
        await loadEntities();
      } catch (e) {
        putEntities(prevEntities);
        putHidden(hiddenEntities);
        throw e;
      }
    });

  const unhideEntity = (entity: EntityCluster) =>
    write(async () => {
      const prevHidden = hiddenEntities;
      putHidden(hiddenEntities.filter((e) => e.id !== entity.id));
      try {
        await api(`/entities/${entity.id}`, { method: "PATCH", body: { hidden: false } });
        onToast(tr(`已取消隐藏“${entityName(entity, tr)}”`, `Restored “${entityName(entity, tr)}”`));
        await loadEntities();
        await loadHiddenEntities();
      } catch (e) {
        putHidden(prevHidden);
        throw e;
      }
    });

  const mergeInto = (targetId: string) =>
    write(async () => {
      if (!mergeSourceId || mergeSourceId === targetId) return;
      await api(`/entities/${mergeSourceId}/merge/${targetId}`, { method: "POST" });
      setMergeSourceId(null);
      onToast(tr("已合并两个分组", "Groups merged"));
      await loadEntities();
    });

  async function excludeSelectedAssets(entity: EntityCluster, assetIds: string[]) {
    if (detailActionBusy || !assetIds.length) return;
    setDetailActionBusy("exclude");
    const gone = new Set(assetIds);
    const prevAssets = entityAssets;
    setEntityAssets((prev) => prev.filter((a) => !gone.has(a.id)));
    clearSelection();
    try {
      let patched = 0;
      const results = await Promise.allSettled(
        assetIds.map(async (assetId) => {
          const dets = await api<AssetDetection[]>(`/assets/${assetId}/detections`);
          const matches = dets.filter((d) => d.entity_id === entity.id);
          for (const d of matches) {
            await api(`/detections/${d.id}`, {
              method: "PATCH",
              body: { exclude_entity_id: entity.id },
            });
            patched++;
          }
        })
      );
      const failed = results.find((r) => r.status === "rejected") as PromiseRejectedResult | undefined;
      if (failed) throw failed.reason;
      const updated = prevAssets.filter((a) => !gone.has(a.id));
      remember(assetsKey(entity.id), updated);
      onToast(
        patched > 0
          ? tr(`已将 ${n(assetIds.length)} 张照片移出此分组`, `Removed ${n(assetIds.length)} ${assetIds.length === 1 ? "photo" : "photos"} from this group`)
          : tr("已更新此分组的照片", "Updated photos in this group")
      );
      setAssetsReload((k) => k + 1);
      await loadEntities();
    } catch (e) {
      setEntityAssets(prevAssets);
      onToast((e as Error).message);
    } finally {
      setDetailActionBusy(null);
    }
  }

  async function setSelectedAsAvatar(entity: EntityCluster, asset: Asset) {
    if (detailActionBusy) return;
    setDetailActionBusy("avatar");
    try {
      const dets = await api<AssetDetection[]>(`/assets/${asset.id}/detections`);
      const match =
        dets.find((d) => d.entity_id === entity.id) ??
        dets.find((d) => (entity.kind === "pet" ? d.kind === "pet" || d.kind === "animal" : d.kind === "face" || d.kind === "person")) ??
        dets[0];
      if (!match) {
        onToast(tr("这张照片上未找到可用的人脸或宠物区域", "No face or pet crop found on this photo"));
        return;
      }
      await api(`/entities/${entity.id}`, { method: "PATCH", body: { cover_detection_id: match.id } });
      setCoverOverrides((prev) => ({ ...prev, [entity.id]: match.id }));
      clearSelection();
      onToast(tr("已设为代表头像", "Updated representative avatar"));
      await loadEntities();
    } catch (e) {
      onToast((e as Error).message);
    } finally {
      setDetailActionBusy(null);
    }
  }

  const displayedEntities = useMemo(
    () =>
      entities.map((e) =>
        coverOverrides[e.id] ? { ...e, cover_detection_id: coverOverrides[e.id] } : e
      ),
    [entities, coverOverrides]
  );

  const visibleHiddenEntities = useMemo(
    () => hiddenEntities.filter((e) => kindFilter === "all" || e.kind === kindFilter),
    [hiddenEntities, kindFilter]
  );

  const activeEntity = displayedEntities.find((e) => e.id === selectedEntityId) ?? null;

  if (selectedEntityId && activeEntity) {
    const selectedAssets = entityAssets.filter((a) => selectedIds.has(a.id));
    return (
      <div className="mora-view-enter space-y-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-3">
            <button
              onClick={() => onSelectEntityId(null)}
              className="inline-flex items-center gap-1 rounded-lg border border-hairline bg-surface px-3 py-1.5 text-xs font-medium text-ink transition hover:bg-hover active:scale-[0.98]"
            >
              <ArrowLeft className="h-3.5 w-3.5" />
              {tr("人物与宠物", "People & Pets")}
            </button>
            {activeEntity.cover_detection_id && (
              <img
                src={`/api/v1/detections/${activeEntity.cover_detection_id}/crop`}
                alt={activeEntity.name ?? activeEntity.species}
                className="h-12 w-12 rounded-full border border-hairline object-cover"
              />
            )}
            <div>
              <h1 className="text-lg font-semibold text-ink">
                {activeEntity.name ??
                  (activeEntity.kind === "person" ? tr("未命名人物", "Unnamed person") : entityName(activeEntity, tr))}
              </h1>
              <p className="flex items-center gap-2 text-xs text-ink-3">
                <span>
                  {tr(`${n(entityAssets.length)} 张照片`, `${n(entityAssets.length)} photos`)} ·{" "}
                  {activeEntity.kind === "person" ? tr("人物", "Person") : `${tr("宠物", "Pet")} · ${speciesLabel(activeEntity.species, tr)}`}
                </span>
                {entityAssets.length > 0 && (
                  <button
                    onClick={() => (detailSelecting ? clearSelection() : setSelectMode(true))}
                    aria-pressed={detailSelecting}
                    className={`mora-mutate inline-flex shrink-0 items-center gap-1 rounded-full px-2.5 py-0.5 text-xs font-medium transition active:scale-[0.98] ${
                      detailSelecting ? "bg-accent text-white" : "border border-hairline text-ink-2 hover:bg-hover hover:text-ink"
                    }`}
                  >
                    <CheckCircle2 className="h-3 w-3" />
                    {detailSelecting ? tr("完成", "Done") : tr("选择", "Select")}
                  </button>
                )}
              </p>
            </div>
          </div>

          <button
            disabled={busy}
            onClick={() => hideEntity(activeEntity)}
            className="mora-mutate inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-3 py-1.5 text-xs font-medium text-ink-2 transition hover:bg-hover hover:text-ink active:scale-[0.98] disabled:opacity-50"
          >
            <EyeOff className="h-3.5 w-3.5" />
            {tr("隐藏", "Hide")}
          </button>
        </div>

        {assetsError && !loadingAssets && (
          <ErrorBanner
            message={entityAssets.length ? tr(`无法刷新：${assetsError}`, `Couldn't refresh: ${assetsError}`) : assetsError}
            onRetry={() => {
              setLoadingAssets(entityAssets.length === 0);
              setAssetsReload((k) => k + 1);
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
        ) : entityAssets.length === 0 ? (
          !assetsError && (
            <div className="flex flex-col items-center justify-center py-20 text-center">
              <Images className="h-8 w-8 text-ink-3" />
              <p className="mt-3 text-sm font-medium text-ink">{tr("这个分组里还没有照片", "No photos in this group yet")}</p>
            </div>
          )
        ) : (
          <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5">
            {entityAssets.map((a) => {
              const isSel = selectedIds.has(a.id);
              return (
                <div
                  key={a.id}
                  {...longPress.bind(() => {
                    setSelectMode(true);
                    if (!isSel) toggleSelected(a.id);
                  })}
                  onClick={(e) => {
                    if (longPress.consume()) return;
                    if (detailSelecting || e.metaKey || e.ctrlKey) toggleSelected(a.id);
                    else onOpenAsset(a, entityAssets);
                  }}
                  className={`group relative cursor-pointer select-none overflow-hidden rounded-2xl border bg-surface transition [-webkit-touch-callout:none] ${
                    isSel ? "border-accent ring-2 ring-accent" : "border-hairline hover:-translate-y-0.5 hover:shadow-md"
                  }`}
                >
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
                      if (!detailSelecting) setSelectMode(true);
                      toggleSelected(a.id);
                    }}
                    title={tr("选择", "Select")}
                    aria-pressed={isSel}
                    className={`mora-mutate absolute left-2 top-2 flex h-6 w-6 items-center justify-center rounded-full border transition ${
                      isSel
                        ? "border-accent bg-accent text-white opacity-100"
                        : detailSelecting
                          ? "border-white/90 bg-black/25 text-transparent opacity-100"
                          : "border-white/85 bg-black/20 text-transparent opacity-0 group-hover:opacity-100"
                    }`}
                  >
                    <Check className="h-3.5 w-3.5" />
                  </button>
                  <div className="truncate px-2.5 py-2 text-[11px] font-medium text-ink">
                    {a.rel_path.split("/").pop()}
                  </div>
                </div>
              );
            })}
          </div>
        )}

        {detailSelecting && (
          <div className="mora-mutate mora-toast fixed bottom-6 left-1/2 z-40 flex w-max max-w-[calc(100%-24px)] -translate-x-1/2 items-center gap-1 rounded-2xl bg-bar px-2.5 py-2 text-xs text-bar-fg shadow-2xl ring-1 ring-white/10 backdrop-blur-md">
            <span className="mr-1 shrink-0 whitespace-nowrap px-1.5 font-semibold tabular-nums">
              {selectedAssets.length
                ? tr(`已选 ${n(selectedAssets.length)} 张`, `${n(selectedAssets.length)} selected`)
                : tr("轻点照片以选择", "Tap photos to select")}
            </span>
            <button
              disabled={!selectedAssets.length || !!detailActionBusy}
              onClick={() => excludeSelectedAssets(activeEntity, selectedAssets.map((a) => a.id))}
              className="inline-flex shrink-0 items-center gap-1.5 rounded-lg bg-white px-3 py-1.5 font-semibold text-darkroom-ink transition hover:bg-white/90 active:scale-[0.98] disabled:opacity-40"
            >
              {detailActionBusy === "exclude" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <UserX className="h-3.5 w-3.5" />}
              {tr("不是 TA", "Not this person")}
            </button>
            {selectedAssets.length === 1 && (
              <button
                disabled={!!detailActionBusy}
                onClick={() => setSelectedAsAvatar(activeEntity, selectedAssets[0])}
                className="inline-flex shrink-0 items-center gap-1.5 rounded-lg px-2.5 py-1.5 font-medium transition hover:bg-white/12 active:scale-[0.98] disabled:opacity-40"
              >
                {detailActionBusy === "avatar" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <UserCheck className="h-3.5 w-3.5" />}
                {tr("设为头像", "Set as avatar")}
              </button>
            )}
            <button
              onClick={clearSelection}
              className="ml-0.5 shrink-0 rounded-lg p-1 text-white/50 transition hover:bg-white/10 hover:text-white"
              title={tr("取消选择 (Esc)", "Clear selection (Esc)")}
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        )}
      </div>
    );
  }

  const adjustKind = kindFilter === "all" ? "person" : kindFilter;

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-ink">{tr("人物与宠物", "People & Pets")}</h1>
          <p className="mt-0.5 text-xs text-ink-3">
            {tr(`共 ${n(entities.length)} 位，点击头像可浏览照片、命名或合并`, `${n(entities.length)} groups · click to browse, name, or merge`)}
          </p>
        </div>

        <div className="flex items-center gap-2">
          <div className="flex rounded-lg bg-hover p-1 text-xs font-medium">
            {[
              { id: "all" as const, label: tr("全部", "All") },
              { id: "person" as const, label: tr("人物", "People") },
              { id: "pet" as const, label: tr("宠物", "Pets") },
            ].map((item) => (
              <button
                key={item.id}
                onClick={() => setKindFilter(item.id)}
                className={`rounded-lg px-3 py-1 transition ${
                  kindFilter === item.id ? "bg-surface text-ink shadow-xs" : "text-ink-2 hover:text-ink"
                }`}
              >
                {item.label}
              </button>
            ))}
          </div>

          <div ref={groupingRef} className="mora-mutate relative">
            <button
              onClick={() => setGroupingOpen((v) => !v)}
              className="inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-3 py-1.5 text-xs font-medium text-ink-2 transition hover:bg-hover hover:text-ink active:scale-[0.98]"
            >
              <SlidersHorizontal className="h-3.5 w-3.5" />
              {tr("分组灵敏度", "Grouping")}
            </button>
            {groupingOpen && (
              <div className="mora-popover absolute right-0 top-10 z-40 w-72 space-y-3 rounded-xl border border-hairline bg-surface p-3.5 text-xs text-ink shadow-xl">
                <div className="flex items-center justify-between">
                  <span className="font-medium">
                    {adjustKind === "person" ? tr("人物分组灵敏度", "People grouping") : tr("宠物分组灵敏度", "Pet grouping")}
                  </span>
                  <span className="text-[11px] text-ink-3">{reclustering ? tr("重新分组中…", "Regrouping…") : tr("保留已命名", "Keeps names")}</span>
                </div>
                <div className="flex items-center gap-3 text-[11px] text-ink-3">
                  <span>{tr("多合并", "Merge")}</span>
                  <input
                    type="range"
                    disabled={reclustering}
                    min={0.5}
                    max={0.95}
                    step={0.01}
                    value={threshold[adjustKind]}
                    onChange={(e) => setThreshold((t) => ({ ...t, [adjustKind]: Number(e.target.value) }))}
                    onPointerUp={() => recluster(adjustKind, threshold[adjustKind])}
                    onKeyUp={() => recluster(adjustKind, threshold[adjustKind])}
                    className="flex-1 accent-accent disabled:opacity-50"
                  />
                  <span>{tr("多拆分", "Split")}</span>
                </div>
              </div>
            )}
          </div>
        </div>
      </div>

      {entitiesError && entities.length > 0 && (
        <ErrorBanner message={tr(`无法刷新：${entitiesError}`, `Couldn't refresh: ${entitiesError}`)} onRetry={loadEntities} />
      )}

      {pair && (
        <div className="mora-mutate flex flex-wrap items-center justify-between gap-3 rounded-xl border border-hairline bg-surface px-4 py-2.5">
          <div className="flex items-center gap-2">
            <PairAvatar e={pair.entity_a} />
            <span className="text-ink-3">↔</span>
            <PairAvatar e={pair.entity_b} />
            <span className="ml-1 text-xs font-medium text-ink">
              {pair.entity_a.kind === "pet" ? tr("是同一只宠物吗？", "Same pet?") : tr("是同一个人吗？", "Same person?")}
            </span>
          </div>
          <div className="flex gap-1.5 text-xs">
            <button
              disabled={busyPair}
              onClick={() => answerPair(true)}
              className="rounded-lg bg-ink px-3 py-1.5 font-medium text-canvas transition hover:opacity-90 active:scale-[0.98] disabled:opacity-50"
            >
              <kbd className="mr-1 font-mono opacity-60">Y</kbd>
              {tr("合并", "Merge")}
            </button>
            <button
              disabled={busyPair}
              onClick={() => answerPair(false)}
              className="rounded-lg border border-hairline px-3 py-1.5 text-ink transition hover:bg-hover active:scale-[0.98] disabled:opacity-50"
            >
              <kbd className="mr-1 font-mono opacity-60">N</kbd>
              {tr("跳过", "Skip")}
            </button>
          </div>
        </div>
      )}

      {mergeSourceId && (
        <div className="flex items-center justify-between rounded-xl border border-accent/30 bg-accent-soft px-4 py-2.5 text-xs text-accent">
          <span>{tr("再点击另一个头像即可合并，或取消。", "Click another person or pet to merge, or cancel.")}</span>
          <button onClick={() => setMergeSourceId(null)} className="font-semibold underline">
            {tr("取消合并", "Cancel")}
          </button>
        </div>
      )}

      {loadingEntities ? (
        <div className="grid grid-cols-2 gap-5 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-6" aria-hidden>
          {Array.from({ length: 12 }).map((_, i) => (
            <div key={i} className="flex flex-col items-center rounded-2xl border border-hairline bg-surface p-4">
              <div className="h-24 w-24 animate-pulse rounded-full bg-surface-2" />
              <div className="mt-3 h-3 w-16 animate-pulse rounded-full bg-surface-2" />
              <div className="mt-1.5 h-2.5 w-10 animate-pulse rounded-full bg-surface-2" />
            </div>
          ))}
        </div>
      ) : entitiesError && entities.length === 0 ? (
        <ErrorBanner message={entitiesError} onRetry={loadEntities} />
      ) : entities.length === 0 ? (
        <div className="flex flex-col items-center justify-center py-24 text-center">
          <Users className="h-8 w-8 text-ink-3" />
          <p className="mt-3 text-sm font-medium text-ink">{tr("还没有识别出人物或宠物", "No people or pets detected yet")}</p>
          <p className="mt-1 text-xs text-ink-3">
            {tr("在“设置”中分析图库照片后，这里会自动按人物和宠物整理。", "Analyze your library in Settings to automatically group people and pets.")}
          </p>
        </div>
      ) : (
        <div className="grid grid-cols-2 gap-4 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-6">
          {displayedEntities.map((ent, idx) => {
            const defaultLabel =
              ent.kind === "person" ? tr(`添加姓名`, `Add name`) : `${speciesLabel(ent.species, tr)} #${idx + 1}`;
            const isMergeSource = mergeSourceId === ent.id;

            return (
              <div
                key={ent.id}
                className={`group flex flex-col items-center rounded-2xl border bg-surface p-4 text-center transition ${
                  isMergeSource ? "border-accent ring-2 ring-accent/30" : "border-hairline hover:shadow-md"
                }`}
              >
                <div
                  onClick={() => {
                    if (mergeSourceId && mergeSourceId !== ent.id) {
                      if (!busy) mergeInto(ent.id);
                    } else {
                      onSelectEntityId(ent.id);
                    }
                  }}
                  className="relative h-24 w-24 cursor-pointer"
                >
                  <div className="h-full w-full overflow-hidden rounded-full border-2 border-hairline bg-surface-2">
                    {ent.cover_detection_id ? (
                      <FadeImage
                        src={`/api/v1/detections/${ent.cover_detection_id}/crop`}
                        alt={ent.name ?? defaultLabel}
                        className="h-full w-full object-cover transition-[transform,opacity] duration-300 group-hover:scale-105"
                      />
                    ) : (
                      <div className="flex h-full w-full items-center justify-center text-ink-3">
                        {ent.kind === "pet" ? <PawPrint className="h-8 w-8" /> : <Users className="h-8 w-8" />}
                      </div>
                    )}
                  </div>
                  {ent.kind === "pet" && kindFilter === "all" && (
                    <span
                      title={speciesLabel(ent.species, tr)}
                      className="absolute bottom-0 right-0 flex h-6 w-6 items-center justify-center rounded-full border-2 border-surface bg-warm text-white shadow-xs"
                    >
                      <PawPrint className="h-3 w-3" />
                    </span>
                  )}
                </div>

                {editingId === ent.id ? (
                  <div className="mt-3 flex w-full items-center gap-1">
                    <input
                      autoFocus
                      value={nameDraft}
                      onChange={(e) => setNameDraft(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") saveName(ent.id);
                        else if (e.key === "Escape") setEditingId(null);
                      }}
                      placeholder={tr("输入名字…", "Enter name…")}
                      className="min-w-0 flex-1 rounded-lg border border-hairline-strong bg-surface px-2 py-1 text-xs text-ink outline-none placeholder:text-ink-3 focus:border-accent/60"
                    />
                    <button disabled={busy} onClick={() => saveName(ent.id)} className="rounded-lg bg-accent p-1.5 text-white transition active:scale-[0.96] disabled:opacity-50">
                      <Check className="h-3.5 w-3.5" />
                    </button>
                  </div>
                ) : (
                  <div className="mt-3 flex items-center gap-0.5">
                    <button
                      onClick={() => onSelectEntityId(ent.id)}
                      className={`max-w-[115px] truncate text-xs font-semibold hover:underline ${ent.name ? "text-ink" : "text-ink-3"}`}
                    >
                      {ent.name ?? defaultLabel}
                    </button>
                    <button
                      onClick={() => {
                        setEditingId(ent.id);
                        setNameDraft(ent.name ?? "");
                      }}
                      title={tr("重命名", "Rename")}
                      className="mora-mutate rounded-lg p-1.5 text-ink-3 transition hover:bg-hover hover:text-ink"
                    >
                      <Pencil className="h-3 w-3" />
                    </button>
                  </div>
                )}

                <div className="mt-0.5 flex items-center gap-1 text-[11px] text-ink-3">
                  <span>{tr(`${n(ent.asset_count)} 张`, `${n(ent.asset_count)} photos`)}</span>
                  <button
                    onClick={() => setMergeSourceId((prev) => (prev === ent.id ? null : ent.id))}
                    title={tr("与另一个分组合并", "Merge with another group")}
                    className="mora-mutate rounded-lg p-1.5 transition hover:bg-hover hover:text-accent"
                  >
                    <GitMerge className="h-3 w-3" />
                  </button>
                  <button
                    disabled={busy}
                    onClick={() => hideEntity(ent)}
                    title={tr("隐藏此分组", "Hide")}
                    className="mora-mutate rounded-lg p-1.5 transition hover:bg-hover hover:text-ink disabled:opacity-50"
                  >
                    <EyeOff className="h-3 w-3" />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* Collapsible Hidden People & Pets Drawer */}
      <section className="mora-mutate rounded-2xl border border-hairline bg-surface">
        <button
          type="button"
          onClick={() => setShowHidden((v) => !v)}
          aria-expanded={showHidden}
          className="flex w-full items-center justify-between gap-3 px-4 py-3 text-left text-xs font-medium text-ink-2 transition hover:bg-hover hover:text-ink"
        >
          <span className="inline-flex items-center gap-2">
            <EyeOff className="h-3.5 w-3.5 text-ink-3" />
            {tr("已隐藏人物", "Hidden people")}
            {visibleHiddenEntities.length > 0 && (
              <span className="rounded-full bg-surface-2 px-2 py-0.5 text-[11px] tabular-nums text-ink-3">
                {n(visibleHiddenEntities.length)}
              </span>
            )}
          </span>
          <ChevronDown className={`h-4 w-4 text-ink-3 transition-transform duration-150 ${showHidden ? "rotate-180" : ""}`} />
        </button>

        {showHidden && (
          <div className="border-t border-hairline p-4">
            {loadingHidden && visibleHiddenEntities.length === 0 ? (
              <div className="flex items-center gap-2 py-4 text-xs text-ink-3">
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                {tr("正在加载已隐藏分组…", "Loading hidden groups…")}
              </div>
            ) : visibleHiddenEntities.length === 0 ? (
              <p className="py-2 text-xs text-ink-3">
                {tr("当前没有隐藏的人物或宠物。点击任意卡片上的隐藏图标即可收纳路人分组。", "No hidden people or pets. Hide any passerby cluster to keep this view tidy.")}
              </p>
            ) : (
              <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-6">
                {visibleHiddenEntities.map((ent) => (
                  <div
                    key={ent.id}
                    className="flex flex-col items-center rounded-2xl border border-hairline bg-surface-2/60 p-3.5 text-center"
                  >
                    <div className="h-16 w-16 overflow-hidden rounded-full border border-hairline bg-surface-2 opacity-80">
                      {ent.cover_detection_id ? (
                        <FadeImage
                          src={`/api/v1/detections/${ent.cover_detection_id}/crop`}
                          alt={entityName(ent, tr)}
                          className="h-full w-full object-cover"
                        />
                      ) : (
                        <div className="flex h-full w-full items-center justify-center text-ink-3">
                          {ent.kind === "pet" ? <PawPrint className="h-6 w-6" /> : <Users className="h-6 w-6" />}
                        </div>
                      )}
                    </div>
                    <div className="mt-2.5 max-w-full truncate text-xs font-medium text-ink">
                      {entityName(ent, tr)}
                    </div>
                    <div className="mt-0.5 text-[11px] text-ink-3">
                      {tr(`${n(ent.asset_count)} 张`, `${n(ent.asset_count)} photos`)}
                    </div>
                    <button
                      disabled={busy}
                      onClick={() => unhideEntity(ent)}
                      className="mt-2.5 inline-flex items-center gap-1 rounded-lg border border-hairline bg-surface px-2.5 py-1 text-xs font-medium text-ink transition hover:bg-hover active:scale-[0.98] disabled:opacity-50"
                    >
                      <Eye className="h-3.5 w-3.5" />
                      {tr("取消隐藏", "Unhide")}
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
      </section>
    </div>
  );
}

function PairAvatar({ e }: { e: EntityCluster }) {
  const { tr } = useI18n();
  return (
    <span className="flex items-center gap-1.5">
      <span className="h-9 w-9 overflow-hidden rounded-full bg-surface-2 ring-1 ring-hairline">
        {e.cover_detection_id && <img src={`/api/v1/detections/${e.cover_detection_id}/crop`} alt="" className="h-full w-full object-cover" />}
      </span>
      <span className="max-w-[90px] truncate text-[11px] text-ink-2">{entityName(e, tr)}</span>
    </span>
  );
}
