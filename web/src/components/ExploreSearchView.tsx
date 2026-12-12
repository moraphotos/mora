import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, Film, Heart, MapPin, PawPrint, Search, SlidersHorizontal, Users } from "lucide-react";
import { EntityCluster, PlaceSummary, SearchHit, TimelineItem, assetToItem } from "../types";
import { api, formatPlace, media } from "../api";
import { memGet, memSet } from "../cache";
import { useI18n } from "../i18n";
import { ErrorBanner, useDismiss } from "../ui";
import { PhotoSearch, SearchBox } from "./PhotoSearch";
import { SearchGrid } from "./SearchGrid";

interface ExploreSearchViewProps {
  search: PhotoSearch;
  onOpen: (ids: string[], index: number) => void;
}

const field =
  "rounded-lg border border-hairline bg-surface px-2.5 py-1.5 text-xs text-ink outline-none transition hover:border-hairline-strong focus:border-accent/50";
const toggleOff = "border border-hairline bg-surface text-ink-2 transition hover:bg-hover hover:text-ink";
const toggleOn = "border border-transparent bg-ink text-canvas";

function useResults({ scope, criteria, composing, timeline, remember }: PhotoSearch) {
  const { query, camera, tag, year, entity, tripFolder, orientation, favoriteOnly, hasRecipeOnly } = criteria;
  const q = query.trim();
  const params = new URLSearchParams();
  if (q) params.set("q", q);
  if (camera) params.set("camera", camera);
  if (tag) params.set("tag", tag);
  if (year) params.set("year", year);
  if (entity) params.set("entity", entity);
  if (tripFolder) params.set("trip_folder", tripFolder);
  if (orientation) params.set("orientation", orientation);
  if (favoriteOnly) params.set("favorite", "true");
  if (hasRecipeOnly) params.set("has_recipe", "true");
  const qs = params.toString();
  const key = `search:${scope}:${qs}`;
  const cached = (!qs && timeline) || memGet<TimelineItem[]>(key);
  const [previous, setPrevious] = useState<TimelineItem[]>();
  const [failure, setFailure] = useState<{ key: string; message: string }>();
  const [retry, setRetry] = useState(0);

  useEffect(() => {
    setFailure(undefined);
    if (composing) return;
    if (cached) {
      setPrevious(cached);
      remember(q);
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    const timer = window.setTimeout(async () => {
      try {
        const hits = await api<SearchHit[]>(`/search?${qs}`, { signal });
        if (signal.aborted) return;
        const items = hits.map((hit) => assetToItem(hit.asset));
        const result = orientation === "square"
          ? items.filter(({ width: w, height: h }) => w && h && Math.abs(w - h) / Math.max(w, h) <= 0.08)
          : items;
        memSet(key, result);
        setPrevious(result);
      } catch (e) {
        if (!signal.aborted) setFailure({ key, message: (e as Error).message });
      }
    }, 250);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [key, qs, q, orientation, composing, cached, retry, remember]);

  const error = failure?.key === key ? failure.message : null;
  return { items: cached ?? previous ?? timeline, loading: !cached && !error, error, retry: () => setRetry((n) => n + 1) };
}

export function ExploreSearchView({ search, onOpen }: ExploreSearchViewProps) {
  const { tr, locale } = useI18n();
  const n = (v: number) => v.toLocaleString(locale);
  const { criteria, update, clear: clearFilters, facets, entities, trips, facetsError, loadFacets } = search;
  const { query, camera, tag, year, entity, tripFolder, orientation, favoriteOnly, hasRecipeOnly } = criteria;
  const { items, loading, error, retry } = useResults(search);
  const [moreFiltersOpen, setMoreFiltersOpen] = useState(false);
  const [entityMenuOpen, setEntityMenuOpen] = useState(false);
  const [showAllTags, setShowAllTags] = useState(false);
  const entityMenuRef = useRef<HTMLDivElement | null>(null);
  useDismiss(entityMenuRef, entityMenuOpen, () => setEntityMenuOpen(false));

  const secondaryActiveCount =
    (tripFolder ? 1 : 0) + (camera ? 1 : 0) + (tag ? 1 : 0) + (favoriteOnly ? 1 : 0) + (hasRecipeOnly ? 1 : 0);
  const hasFilters = !!(year || entity || orientation || secondaryActiveCount > 0);
  const selectedEntity = useMemo(() => entities.find((e) => e.id === entity || (e.name && e.name === entity)) ?? null, [entities, entity]);

  const entityLabel = useCallback(
    (e: EntityCluster) => e.name || (e.kind === "pet" ? tr("未命名宠物", "Unnamed pet") : tr("未命名人物", "Unnamed person")),
    [tr]
  );

  const visibleTags = facets ? (showAllTags ? facets.tags : facets.tags.slice(0, 6)) : [];

  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-xl font-semibold tracking-tight text-ink">{tr("探索", "Explore")}</h1>
      </div>

      <SearchBox search={search} />
      {!query.trim() && !hasFilters && <Places onChoose={query => update({ query })} />}

      {facetsError && !facets && (
        <ErrorBanner message={tr(`筛选条件暂时无法加载：${facetsError}`, `Filters are unavailable: ${facetsError}`)} onRetry={loadFacets} />
      )}

      {/* Clean Two-Tier Facet Filter Bar */}
      {(!facetsError || facets || trips.length > 0) && (
        <div
          className="space-y-2.5 rounded-2xl border border-hairline bg-surface p-3 text-xs text-ink"
          onKeyDown={(e) => {
            if (e.key === "ArrowDown" && !entityMenuOpen && e.target instanceof HTMLButtonElement && search.grid.current) {
              e.preventDefault();
              search.grid.current.focus({ preventScroll: true });
            }
          }}
        >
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
                        update({ entity: "" });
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
                            update({ entity: e.id });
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
                onChange={(e) => update({ year: e.target.value })}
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
                  onClick={() => update({ orientation: val })}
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
                    onChange={(e) => update({ tripFolder: e.target.value })}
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
                  onChange={(e) => update({ camera: e.target.value })}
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
                    onClick={() => update({ favoriteOnly: !favoriteOnly })}
                    className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1.5 text-xs font-medium ${favoriteOnly ? toggleOn : toggleOff}`}
                  >
                    <Heart className="h-3.5 w-3.5" fill={favoriteOnly ? "currentColor" : "none"} />
                    {tr(`收藏（${n(facets.favorites_count)}）`, `Favorites (${n(facets.favorites_count)})`)}
                  </button>

                  <button
                    type="button"
                    onClick={() => update({ hasRecipeOnly: !hasRecipeOnly })}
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
                          onClick={() => update({ tag: tag === t ? "" : t })}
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

      <div aria-busy={loading} className={`space-y-5 transition-opacity duration-150 ${loading ? "opacity-60" : "opacity-100"}`}>
        <div className="h-4 text-xs text-ink-3">
          {items ? tr(`找到 ${n(items.length)} 张照片`, `Showing ${n(items.length)} ${items.length === 1 ? "photo" : "photos"}`) : loading && tr("搜索中…", "Searching…")}
        </div>
        {error ? (
          <ErrorBanner message={tr(`搜索失败：${error}`, `Search failed: ${error}`)} onRetry={retry} />
        ) : items?.length ? (
          <SearchGrid items={items} search={search} onOpen={onOpen} />
        ) : items && (
          <div className="flex flex-col items-center justify-center py-20 text-center">
            <Search className="h-8 w-8 text-ink-3" />
            <p className="mt-3 text-sm font-medium text-ink">{tr("没有匹配的照片", "No matching photos")}</p>
            <p className="mt-1 text-xs text-ink-3">
              {tr("可以换个关键词，或放宽筛选条件再试。", "Try different keywords or clear some filters.")}
            </p>
            {(hasFilters || query.trim()) && (
              <button
                onClick={clearFilters}
                className="mt-4 rounded-lg border border-hairline bg-surface px-3.5 py-1.5 text-xs font-medium text-ink transition hover:bg-hover"
              >
                {tr("清除全部筛选", "Clear all filters")}
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

function Places({ onChoose }: { onChoose: (query: string) => void }) {
  const { tr, locale, lang } = useI18n();
  const [places, setPlaces] = useState<PlaceSummary[]>([]);
  useEffect(() => {
    const controller = new AbortController();
    api<PlaceSummary[]>("/places?limit=16", { signal: controller.signal })
      .then(list => setPlaces(list.filter(p => p.place_name || p.place_name_zh)))
      .catch(() => {});
    return () => controller.abort();
  }, []);
  if (!places.length) return null;
  return (
    <section>
      <h2 className="mb-1 text-sm font-medium text-ink">{tr("地点", "Places")}</h2>
      <div className="mora-scroll flex gap-2 overflow-x-auto p-1">
        {places.map(place => {
          const name = formatPlace(place, lang)!;
          return (
            <button key={place.cover_asset_id} onClick={() => onChoose(name)}
              className="flex shrink-0 items-center gap-2 rounded-full border border-hairline bg-surface p-1 pr-3 text-xs text-ink transition hover:border-hairline-strong">
              <img alt="" src={media.thumb(place.cover_asset_id)} loading="lazy" className="size-8 rounded-full object-cover" />
              {name}
              <span className="tabular-nums text-ink-2">{place.count.toLocaleString(locale)}</span>
            </button>
          );
        })}
      </div>
    </section>
  );
}
