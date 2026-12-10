import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, Film, Heart, MapPin, PawPrint, Search, SlidersHorizontal, Users, X } from "lucide-react";
import { Asset, EntityCluster, SearchFacets, SearchHit, TimelineItem, Vault, formatCamera } from "../types";
import { api, media } from "../api";
import { MapPoint, memGet, memSet } from "../cache";
import { useI18n } from "../i18n";
import { ErrorBanner, FadeImage, useDismiss } from "../ui";

interface ExploreSearchViewProps {
  onOpenAsset: (asset: Asset, list: Asset[]) => void;
  initialQuery?: string;
}

const FACETS_KEY = "explore:facets:v1";
const ENTITIES_KEY = "explore:entities:v1";
const TRIPS_KEY = "explore:trips:v1";

const field =
  "rounded-lg border border-hairline bg-surface px-2.5 py-1.5 text-xs text-ink outline-none transition hover:border-hairline-strong focus:border-accent/50";
const toggleOff = "border border-hairline bg-surface text-ink-2 transition hover:bg-hover hover:text-ink";
const toggleOn = "border border-transparent bg-ink text-canvas";

function deriveTrips(items: { trip_folder?: string }[]): string[] {
  const counts = new Map<string, number>();
  for (const item of items) {
    const t = item.trip_folder?.trim();
    if (!t) continue;
    counts.set(t, (counts.get(t) ?? 0) + 1);
  }
  return [...counts.entries()].sort((a, b) => b[1] - a[1]).map(([name]) => name);
}

export function ExploreSearchView({ onOpenAsset, initialQuery = "" }: ExploreSearchViewProps) {
  const { tr, locale } = useI18n();
  const n = (v: number) => v.toLocaleString(locale);
  const [query, setQuery] = useState(initialQuery);
  const [debouncedQuery, setDebouncedQuery] = useState(initialQuery);
  const [camera, setCamera] = useState("");
  const [tag, setTag] = useState("");
  const [year, setYear] = useState("");
  const [entity, setEntity] = useState("");
  const [tripFolder, setTripFolder] = useState("");
  const [orientation, setOrientation] = useState("");
  const [favoriteOnly, setFavoriteOnly] = useState(false);
  const [hasRecipeOnly, setHasRecipeOnly] = useState(false);
  const [moreFiltersOpen, setMoreFiltersOpen] = useState(false);
  const [entityMenuOpen, setEntityMenuOpen] = useState(false);
  const [showAllTags, setShowAllTags] = useState(false);
  const [facets, setFacets] = useState<SearchFacets | null>(() => memGet<SearchFacets>(FACETS_KEY) ?? null);
  const [entities, setEntities] = useState<EntityCluster[]>(() => memGet<EntityCluster[]>(ENTITIES_KEY) ?? []);
  const [trips, setTrips] = useState<string[]>(() => {
    const cached = memGet<string[]>(TRIPS_KEY);
    if (cached) return cached;
    const pts = memGet<MapPoint[]>("map:points:v1");
    return pts ? deriveTrips(pts) : [];
  });
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const entityMenuRef = useRef<HTMLDivElement | null>(null);
  useDismiss(entityMenuRef, entityMenuOpen, () => setEntityMenuOpen(false));

  useEffect(() => {
    setQuery(initialQuery);
    setDebouncedQuery(initialQuery);
  }, [initialQuery]);

  useEffect(() => {
    const t = window.setTimeout(() => setDebouncedQuery(query), 280);
    return () => window.clearTimeout(t);
  }, [query]);

  /** Filters come from the library itself; if they fail, say so (search still works without them). */
  const [facetsError, setFacetsError] = useState<string | null>(null);
  const loadFacets = useCallback(() => {
    setFacetsError(null);
    Promise.all([api<SearchFacets>("/search/facets"), api<EntityCluster[]>("/entities")])
      .then(([f, list]) => {
        memSet(FACETS_KEY, f);
        setFacets(f);
        const visible = list.filter((e) => !e.hidden && e.asset_count > 0);
        const named = visible.filter((e) => !!e.name).sort((a, b) => b.asset_count - a.asset_count);
        const topUnnamed = visible
          .filter((e) => !e.name)
          .sort((a, b) => b.asset_count - a.asset_count)
          .slice(0, Math.max(0, 12 - named.length));
        const ranked = [...named, ...topUnnamed];
        memSet(ENTITIES_KEY, ranked);
        setEntities(ranked);
      })
      .catch((e: Error) => setFacetsError(e.message || "network"));

    // Derive distinct trip folders from cached map points / vault timelines, cached in memory.
    if (!memGet<string[]>(TRIPS_KEY)) {
      api<Vault[]>("/vaults")
        .then((vs) => Promise.all(vs.map((v) => api<TimelineItem[]>(`/vaults/${v.id}/timeline`).catch(() => []))))
        .then((lists) => {
          const derived = deriveTrips(lists.flat());
          memSet(TRIPS_KEY, derived);
          setTrips(derived);
        })
        .catch(() => {});
    }
  }, []);
  useEffect(loadFacets, [loadFacets]);

  const runSearch = useCallback(
    async (overrideQ?: string) => {
      const qVal = overrideQ !== undefined ? overrideQ : debouncedQuery;
      abortRef.current?.abort();
      const ctrl = new AbortController();
      abortRef.current = ctrl;
      setLoading(true);
      setError(null);
      try {
        const qs = new URLSearchParams();
        if (qVal.trim()) qs.set("q", qVal.trim());
        if (camera) qs.set("camera", camera);
        if (tag) qs.set("tag", tag);
        if (year) qs.set("year", year);
        if (entity) qs.set("entity", entity);
        if (tripFolder) qs.set("trip_folder", tripFolder);
        if (orientation) qs.set("orientation", orientation);
        if (favoriteOnly) qs.set("favorite", "true");
        if (hasRecipeOnly) qs.set("has_recipe", "true");
        const data = await api<SearchHit[]>(`/search?${qs.toString()}`, { signal: ctrl.signal });
        if (abortRef.current === ctrl) {
          const filtered =
            orientation === "square"
              ? data.filter((h) => {
                  const w = h.asset.width ?? 0;
                  const ht = h.asset.height ?? 0;
                  return w > 0 && ht > 0 && Math.abs(w - ht) / Math.max(w, ht) <= 0.08;
                })
              : data;
          setHits(filtered);
        }
      } catch (e) {
        if ((e as Error).name !== "AbortError" && abortRef.current === ctrl) {
          setError((e as Error).message);
        }
      } finally {
        if (abortRef.current === ctrl) setLoading(false);
      }
    },
    [debouncedQuery, camera, tag, year, entity, tripFolder, orientation, favoriteOnly, hasRecipeOnly]
  );

  useEffect(() => {
    runSearch();
    return () => abortRef.current?.abort();
  }, [runSearch]);

  const secondaryActiveCount =
    (tripFolder ? 1 : 0) + (camera ? 1 : 0) + (tag ? 1 : 0) + (favoriteOnly ? 1 : 0) + (hasRecipeOnly ? 1 : 0);
  const hasFilters = !!(query.trim() || year || entity || orientation || secondaryActiveCount > 0);
  const selectedEntity = useMemo(() => entities.find((e) => e.id === entity || (e.name && e.name === entity)) ?? null, [entities, entity]);

  const entityLabel = useCallback(
    (e: EntityCluster) => e.name || (e.kind === "pet" ? tr("未命名宠物", "Unnamed pet") : tr("未命名人物", "Unnamed person")),
    [tr]
  );

  function clearFilters() {
    setQuery("");
    setDebouncedQuery("");
    setCamera("");
    setTag("");
    setYear("");
    setEntity("");
    setTripFolder("");
    setOrientation("");
    setFavoriteOnly(false);
    setHasRecipeOnly(false);
  }

  // Dynamic suggestions derived from the user's real library rather than hardcoded demo words.
  const suggestions = useMemo(() => {
    const out: string[] = [];
    for (const e of entities.slice(0, 3)) {
      if (e.name) out.push(e.name);
    }
    for (const [t] of (facets?.tags ?? []).slice(0, 4)) {
      if (!out.includes(t)) out.push(t);
    }
    for (const c of (facets?.cameras ?? []).slice(0, 2)) {
      if (!out.includes(c)) out.push(c);
    }
    return out.slice(0, 7);
  }, [entities, facets]);

  const hitAssets = hits.map((h) => h.asset);
  const visibleTags = facets ? (showAllTags ? facets.tags : facets.tags.slice(0, 6)) : [];

  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-xl font-semibold tracking-tight text-ink">{tr("探索", "Explore")}</h1>
      </div>

      {/* Search Bar */}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          setDebouncedQuery(query);
          runSearch(query);
        }}
        className="flex items-center gap-2 rounded-2xl border border-hairline-strong bg-surface p-2 shadow-xs transition focus-within:border-accent"
      >
        <Search className="ml-2.5 h-4 w-4 text-ink-3" />
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={tr("搜索画面内容、图中文字、人物、相机或地点…", "Search scenes, text in photos, people, cameras, or places…")}
          className="min-w-0 flex-1 bg-transparent px-2 py-1.5 text-sm text-ink outline-none placeholder:text-ink-3"
        />
        {query && (
          <button
            type="button"
            onClick={() => {
              setQuery("");
              setDebouncedQuery("");
            }}
            className="rounded-lg p-1.5 text-ink-3 transition hover:bg-hover hover:text-ink"
          >
            <X className="h-4 w-4" />
          </button>
        )}
        <button
          type="submit"
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-lg bg-ink px-4 py-2 text-xs font-medium text-canvas transition hover:opacity-90 active:scale-[0.98] disabled:opacity-60"
        >
          <Search className="h-3.5 w-3.5" />
          {loading ? tr("搜索中…", "Searching…") : tr("搜索", "Search")}
        </button>
      </form>

      {/* Dynamic Suggestions from User's Library */}
      {suggestions.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 text-xs">
          <span className="text-ink-3">{tr("常用：", "Suggested:")}</span>
          {suggestions.map((ex) => (
            <button
              key={ex}
              onClick={() => {
                setQuery(ex);
                setDebouncedQuery(ex);
              }}
              className="rounded-full border border-hairline bg-surface px-3 py-1 text-xs text-ink-2 transition hover:border-accent/40 hover:bg-accent-soft hover:text-ink"
            >
              {ex}
            </button>
          ))}
        </div>
      )}

      {facetsError && !facets && (
        <ErrorBanner message={tr(`筛选条件暂时无法加载：${facetsError}`, `Filters are unavailable: ${facetsError}`)} onRetry={loadFacets} />
      )}

      {/* Clean Two-Tier Facet Filter Bar */}
      {(facets || entities.length > 0 || trips.length > 0) && (
        <div className="space-y-2.5 rounded-2xl border border-hairline bg-surface p-3 text-xs text-ink">
          {/* Primary Row: People & Pets, Year, Orientation, More Filters */}
          <div className="flex flex-wrap items-center gap-2">
            {entities.length > 0 && (
              <div ref={entityMenuRef} className="relative">
                <button
                  type="button"
                  onClick={() => setEntityMenuOpen((v) => !v)}
                  className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs font-medium transition ${
                    selectedEntity ? toggleOn : toggleOff
                  }`}
                >
                  {selectedEntity?.cover_detection_id ? (
                    <img
                      src={`/api/v1/detections/${selectedEntity.cover_detection_id}/crop`}
                      alt=""
                      className="h-4 w-4 rounded-full object-cover ring-1 ring-hairline"
                    />
                  ) : (
                    <Users className="h-3.5 w-3.5" />
                  )}
                  <span className="max-w-[120px] truncate">
                    {selectedEntity ? entityLabel(selectedEntity) : tr("人物与宠物", "People & Pets")}
                  </span>
                  <ChevronDown className="h-3.5 w-3.5 opacity-70" />
                </button>
                {entityMenuOpen && (
                  <div className="mora-popover absolute left-0 top-10 z-40 max-h-72 w-60 overflow-y-auto rounded-xl border border-hairline bg-surface p-1.5 text-xs text-ink shadow-xl">
                    <button
                      type="button"
                      onClick={() => {
                        setEntity("");
                        setEntityMenuOpen(false);
                      }}
                      className={`flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition ${
                        !entity ? "bg-accent-soft font-medium text-accent" : "text-ink-2 hover:bg-hover hover:text-ink"
                      }`}
                    >
                      <Users className="h-4 w-4 shrink-0 opacity-70" />
                      {tr("全部人物与宠物", "All people & pets")}
                    </button>
                    {entities.map((e) => {
                      const active = entity === e.id || (!!e.name && entity === e.name);
                      return (
                        <button
                          key={e.id}
                          type="button"
                          onClick={() => {
                            setEntity(e.id);
                            setEntityMenuOpen(false);
                          }}
                          className={`flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition ${
                            active ? "bg-accent-soft font-medium text-accent" : "text-ink hover:bg-hover"
                          }`}
                        >
                          <span className="flex h-6 w-6 shrink-0 items-center justify-center overflow-hidden rounded-full bg-surface-2 ring-1 ring-hairline">
                            {e.cover_detection_id ? (
                              <img
                                src={`/api/v1/detections/${e.cover_detection_id}/crop`}
                                alt=""
                                className="h-full w-full object-cover"
                              />
                            ) : e.kind === "pet" ? (
                              <PawPrint className="h-3 w-3 text-ink-3" />
                            ) : (
                              <Users className="h-3 w-3 text-ink-3" />
                            )}
                          </span>
                          <span className="min-w-0 flex-1 truncate">{entityLabel(e)}</span>
                          <span className="shrink-0 text-[11px] tabular-nums text-ink-3">{n(e.asset_count)}</span>
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>
            )}

            {facets && (
              <select
                aria-label={tr("年份", "Year")}
                value={year}
                onChange={(e) => setYear(e.target.value)}
                className={field}
              >
                <option value="">{tr("全部年份", "All years")}</option>
                {facets.years.map((y) => (
                  <option key={y} value={y}>
                    {y}
                  </option>
                ))}
              </select>
            )}

            <div className="inline-flex items-center rounded-lg border border-hairline bg-surface-2 p-0.5 text-xs">
              {(
                [
                  ["", tr("全部", "All")],
                  ["landscape", tr("横图", "Landscape")],
                  ["portrait", tr("竖图", "Portrait")],
                  ["square", tr("方图", "Square")],
                ] as const
              ).map(([val, label]) => (
                <button
                  key={val || "all"}
                  type="button"
                  onClick={() => setOrientation(val)}
                  className={`rounded-lg px-2.5 py-1 text-xs font-medium transition ${
                    orientation === val ? "bg-surface text-ink shadow-xs" : "text-ink-2 hover:text-ink"
                  }`}
                >
                  {label}
                </button>
              ))}
            </div>

            <button
              type="button"
              onClick={() => setMoreFiltersOpen((v) => !v)}
              aria-expanded={moreFiltersOpen}
              className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs font-medium transition ${
                moreFiltersOpen || secondaryActiveCount > 0 ? "border border-accent/40 bg-accent-soft text-accent" : toggleOff
              }`}
            >
              <SlidersHorizontal className="h-3.5 w-3.5" />
              {tr("更多筛选", "More filters")}
              {secondaryActiveCount > 0 && (
                <span className="rounded-full bg-accent px-1.5 py-px text-[11px] font-semibold leading-tight text-white tabular-nums">
                  {secondaryActiveCount}
                </span>
              )}
            </button>

            {hasFilters && (
              <button
                type="button"
                onClick={clearFilters}
                className="ml-auto rounded-lg px-2.5 py-1.5 text-xs font-medium text-ink-3 transition hover:bg-hover hover:text-ink"
              >
                {tr("清除筛选", "Clear filters")}
              </button>
            )}
          </div>

          {/* Secondary Row: Trip, Camera, Favorites, Film Recipes, Tags */}
          {(moreFiltersOpen || secondaryActiveCount > 0) && (
            <div className="flex flex-wrap items-center gap-2 border-t border-hairline pt-2.5">
              {trips.length > 0 && (
                <label className="inline-flex items-center gap-1.5 rounded-lg border border-hairline bg-surface px-2.5 py-1.5 text-xs text-ink-2">
                  <MapPin className="h-3.5 w-3.5 shrink-0 text-ink-3" />
                  <select
                    aria-label={tr("旅行", "Trip")}
                    value={tripFolder}
                    onChange={(e) => setTripFolder(e.target.value)}
                    className="max-w-[160px] bg-transparent text-xs text-ink outline-none"
                  >
                    <option value="">{tr("全部旅行", "All trips")}</option>
                    {trips.map((t) => (
                      <option key={t} value={t}>
                        {t}
                      </option>
                    ))}
                  </select>
                </label>
              )}

              {facets && facets.cameras.length > 0 && (
                <select
                  aria-label={tr("相机", "Camera")}
                  value={camera}
                  onChange={(e) => setCamera(e.target.value)}
                  className={field}
                >
                  <option value="">{tr(`全部相机（${facets.cameras.length}）`, `All cameras (${facets.cameras.length})`)}</option>
                  {facets.cameras.map((c) => (
                    <option key={c} value={c}>
                      {c}
                    </option>
                  ))}
                </select>
              )}

              {facets && (
                <>
                  <button
                    type="button"
                    onClick={() => setFavoriteOnly((v) => !v)}
                    className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1.5 text-xs font-medium ${favoriteOnly ? toggleOn : toggleOff}`}
                  >
                    <Heart className="h-3.5 w-3.5" fill={favoriteOnly ? "currentColor" : "none"} />
                    {tr(`收藏（${n(facets.favorites_count)}）`, `Favorites (${n(facets.favorites_count)})`)}
                  </button>

                  <button
                    type="button"
                    onClick={() => setHasRecipeOnly((v) => !v)}
                    className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1.5 text-xs font-medium ${hasRecipeOnly ? toggleOn : toggleOff}`}
                  >
                    <Film className="h-3.5 w-3.5" />
                    {tr(`胶片配方（${n(facets.recipes_count)}）`, `Film recipes (${n(facets.recipes_count)})`)}
                  </button>

                  {facets.tags.length > 0 && (
                    <div className="flex flex-wrap items-center gap-1 border-l border-hairline pl-2">
                      {visibleTags.map(([t, cnt]) => (
                        <button
                          key={t}
                          type="button"
                          onClick={() => setTag((prev) => (prev === t ? "" : t))}
                          className={`rounded-full px-2.5 py-0.5 text-[11px] transition ${
                            tag === t ? "bg-ink text-canvas" : "bg-hover text-ink-2 hover:bg-surface-2 hover:text-ink"
                          }`}
                        >
                          #{t} <span className="opacity-55">{cnt}</span>
                        </button>
                      ))}
                      {facets.tags.length > 6 && (
                        <button
                          type="button"
                          onClick={() => setShowAllTags((v) => !v)}
                          className="rounded-full px-2 py-0.5 text-[11px] text-ink-3 transition hover:bg-hover hover:text-ink"
                        >
                          {showAllTags ? tr("收起", "Less") : tr(`+${facets.tags.length - 6}`, `+${facets.tags.length - 6}`)}
                        </button>
                      )}
                    </div>
                  )}
                </>
              )}
            </div>
          )}
        </div>
      )}

      {/* Results Status */}
      <div className="flex items-center justify-between text-xs text-ink-3">
        <span>
          {tr(`找到 ${n(hits.length)} 张照片`, `Showing ${n(hits.length)} ${hits.length === 1 ? "photo" : "photos"}`)}
        </span>
      </div>

      {/* Results Grid / Error / Empty */}
      {error ? (
        <ErrorBanner message={tr(`搜索失败：${error}`, `Search failed: ${error}`)} onRetry={() => runSearch()} retrying={loading} />
      ) : loading && hits.length === 0 ? (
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
      ) : hits.length === 0 ? (
        <div className="flex flex-col items-center justify-center py-20 text-center">
          <Search className="h-8 w-8 text-ink-3" />
          <p className="mt-3 text-sm font-medium text-ink">{tr("没有匹配的照片", "No matching photos")}</p>
          <p className="mt-1 text-xs text-ink-3">
            {tr("可以换个关键词，或放宽筛选条件再试。", "Try different keywords or clear some filters.")}
          </p>
          {hasFilters && (
            <button
              onClick={clearFilters}
              className="mt-4 rounded-lg border border-hairline bg-surface px-3.5 py-1.5 text-xs font-medium text-ink transition hover:bg-hover"
            >
              {tr("清除全部筛选", "Clear all filters")}
            </button>
          )}
        </div>
      ) : (
        <div className={`grid grid-cols-2 gap-3 transition-opacity duration-150 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5 ${loading ? "opacity-60" : "opacity-100"}`}>
          {hits.map((hit) => {
            const filename = hit.asset.rel_path.split("/").pop() ?? hit.asset.rel_path;
            return (
              <div
                key={hit.asset.id}
                onClick={() => onOpenAsset(hit.asset, hitAssets)}
                className="group relative cursor-pointer overflow-hidden rounded-2xl border border-hairline bg-surface transition hover:-translate-y-0.5 hover:shadow-md"
              >
                <div
                  className="aspect-[4/3] w-full overflow-hidden"
                  style={{ backgroundColor: hit.asset.dominant_color ?? "var(--bg-surface-2)" }}
                >
                  <FadeImage
                    src={media.thumb(hit.asset.id, 480)}
                    alt={filename}
                    loading="lazy"
                    className="h-full w-full object-cover transition-[transform,opacity] duration-300 group-hover:scale-[1.03]"
                  />
                </div>

                <div className="flex items-center justify-between gap-2 bg-surface px-2.5 py-2 text-[11px] text-ink">
                  <span className="truncate font-medium">{filename}</span>
                  <span className="shrink-0 text-[11px] text-ink-3">{formatCamera(hit.asset)}</span>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
