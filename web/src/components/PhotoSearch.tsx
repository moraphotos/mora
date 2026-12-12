import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Camera, Clock, MapPin, Search, Users, X } from "lucide-react";
import { api, formatPlace } from "../api";
import { useI18n } from "../i18n";
import { EntityCluster, SearchFacets, TimelineItem } from "../types";

const emptySearch = {
  query: "",
  camera: "",
  tag: "",
  year: "",
  entity: "",
  tripFolder: "",
  orientation: "",
  favoriteOnly: false,
  hasRecipeOnly: false,
};
type Criteria = typeof emptySearch;

function readRecent(key: string): string[] {
  try {
    const entries = JSON.parse(localStorage.getItem(key) ?? "[]");
    return Array.isArray(entries) ? entries.filter((s) => typeof s === "string").slice(0, 8) : [];
  } catch {
    return [];
  }
}

function rankEntities(list: EntityCluster[]) {
  const visible = list.filter((e) => !e.hidden && e.asset_count > 0).sort((a, b) => b.asset_count - a.asset_count);
  const named = visible.filter((e) => e.name);
  return [...named, ...visible.filter((e) => !e.name).slice(0, Math.max(0, 12 - named.length))];
}

export function usePhotoSearch(scope: string, timeline: TimelineItem[] | undefined, exploring: boolean, open: () => void) {
  const [criteria, setCriteria] = useState(emptySearch);
  const [composing, setComposing] = useState(false);
  const [requested, setRequested] = useState(false);
  const [facets, setFacets] = useState<SearchFacets | null>(null);
  const [entities, setEntities] = useState<EntityCluster[]>([]);
  const [facetsError, setFacetsError] = useState<string | null>(null);
  const topInput = useRef<HTMLInputElement>(null);
  const viewInput = useRef<HTMLInputElement>(null);
  const lastInput = useRef<HTMLInputElement | null>(null);
  const grid = useRef<HTMLDivElement>(null);
  const recentKey = `mora.search.recent:${scope}`;
  const [recent, setRecent] = useState(() => readRecent(recentKey));

  const remember = useCallback(
    (query: string) => {
      if (!query || query === recent[0]) return;
      const next = [query, ...recent.filter((s) => s !== query)].slice(0, 8);
      setRecent(next);
      try {
        localStorage.setItem(recentKey, JSON.stringify(next));
      } catch {
        // In-memory history is still available.
      }
    },
    [recent, recentKey]
  );

  const loadFacets = useCallback(() => {
    setFacetsError(null);
    Promise.all([api<SearchFacets>("/search/facets"), api<EntityCluster[]>("/entities")])
      .then(([f, list]) => {
        setFacets(f);
        setEntities(rankEntities(list));
      })
      .catch((e: Error) => setFacetsError(e.message || "network"));
  }, []);
  const enabled = requested || exploring;
  useEffect(() => {
    if (enabled && !facets) loadFacets();
  }, [enabled, facets, loadFacets]);

  // Older timelines may have geotagged trips but no resolved place names.
  const { lang } = useI18n();
  const { trips, places } = useMemo(() => {
    const counts = new Map<string, number>();
    const located = new Map<string, number>();
    const named = new Map<string, number>();
    if (enabled) {
      for (const item of timeline ?? []) {
        const place = formatPlace(item, lang);
        if (place) named.set(place, (named.get(place) ?? 0) + 1);
        const name = item.trip_folder?.trim();
        if (!name) continue;
        counts.set(name, (counts.get(name) ?? 0) + 1);
        if (item.has_gps) located.set(name, (located.get(name) ?? 0) + 1);
      }
    }
    const ranked = (map: Map<string, number>) => [...map.keys()].sort((a, b) => map.get(b)! - map.get(a)!);
    const places = named.size
      ? ranked(named).slice(0, 3).map(query => ({ label: query, filter: { query } }))
      : ranked(located).slice(0, 3).map(tripFolder => ({ label: tripFolder, filter: { tripFolder } }));
    return { trips: ranked(counts), places };
  }, [timeline, enabled, lang]);

  function focusInput() {
    (lastInput.current?.isConnected ? lastInput.current : viewInput.current)?.focus();
  }

  function update(patch: Partial<Criteria>) {
    setCriteria((prev) => ({ ...prev, ...patch }));
  }

  return {
    scope,
    criteria,
    update,
    clear: () => setCriteria(emptySearch),
    composing,
    setComposing,
    topInput,
    viewInput,
    lastInput,
    focusInput,
    grid,
    open,
    recent,
    remember,
    timeline,
    facets,
    entities,
    trips,
    places,
    facetsError,
    loadFacets,
    requestFacets: () => setRequested(true),
  };
}

export type PhotoSearch = ReturnType<typeof usePhotoSearch>;

export function SearchBox({ search, command }: { search: PhotoSearch; command?: React.ReactNode }) {
  const { tr } = useI18n();
  const {
    criteria: { query },
    update,
    composing,
    setComposing,
    entities,
    facets,
    places,
    recent,
  } = search;
  const input = command ? search.topInput : search.viewInput;
  const [show, setShow] = useState(false);
  const [draft, setDraft] = useState<string | null>(null);
  const people = entities.filter((e) => e.kind === "person").slice(0, 6);
  const cameras = facets?.cameras.slice(0, 3) ?? [];
  const chip = "max-w-full truncate rounded-lg bg-hover px-2.5 py-1.5 text-left hover:bg-accent-soft hover:text-accent";

  function choose(patch: Partial<Criteria>) {
    update(patch);
    search.open();
    input.current?.focus();
    setShow(false);
  }

  function changeQuery(query: string) {
    update({ query });
    setShow(!query);
    search.open();
  }

  return (
    <form
      className={`relative flex items-center gap-2 border bg-surface text-ink transition-colors focus-within:border-accent ${
        command ? "max-w-md min-w-0 flex-1 rounded-lg border-hairline px-3 py-1.5 text-xs" : "rounded-2xl border-hairline-strong p-2 shadow-xs"
      }`}
      onSubmit={(e) => {
        e.preventDefault();
        if (!composing) choose({ query });
      }}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) setShow(false);
      }}
    >
      <Search className={command ? "h-3.5 w-3.5 shrink-0 text-ink-3" : "ml-2.5 h-4 w-4 text-ink-3"} />
      <input
        ref={input}
        autoComplete="off"
        value={draft ?? query}
        onFocus={(e) => {
          search.lastInput.current = e.currentTarget;
          search.requestFacets();
          setShow(true);
        }}
        onClick={() => setShow(true)}
        onCompositionStart={(e) => {
          setComposing(true);
          setDraft(e.currentTarget.value);
        }}
        onCompositionEnd={(e) => {
          setComposing(false);
          setDraft(null);
          changeQuery(e.currentTarget.value);
        }}
        onChange={(e) => {
          if (draft !== null || (e.nativeEvent as InputEvent).isComposing) setDraft(e.target.value);
          else changeQuery(e.target.value);
        }}
        onKeyDown={(e) => {
          if (composing || e.nativeEvent.isComposing) return;
          if (e.key === "Escape") setShow(false);
          if (e.key === "ArrowDown" && search.grid.current) {
            e.preventDefault();
            search.grid.current.focus({ preventScroll: true });
          }
        }}
        placeholder={
          command
            ? tr("搜索照片、人物、地点或相机", "Search photos, people, places, cameras")
            : tr("搜索画面内容、图中文字、人物、相机或地点…", "Search scenes, text in photos, people, cameras, or places…")
        }
        className={`min-w-0 flex-1 bg-transparent outline-none placeholder:text-ink-3 ${command ? "" : "px-2 py-1.5 text-sm"}`}
      />
      {query && (
        <button
          type="button"
          onClick={() => {
            changeQuery("");
            input.current?.focus();
          }}
          className="shrink-0 rounded-lg p-0.5 text-ink-3 hover:bg-hover hover:text-ink"
        >
          <X className="h-4 w-4" />
        </button>
      )}
      {command ?? (
        <button
          type="submit"
          className="inline-flex items-center gap-1.5 rounded-lg bg-ink px-4 py-2 text-xs font-medium text-canvas hover:opacity-90"
        >
          <Search className="h-3.5 w-3.5" />
          {tr("搜索", "Search")}
        </button>
      )}
      {show && !query && !composing && recent.length + people.length + places.length + cameras.length > 0 && (
        <div
          className="mora-popover mora-scroll absolute left-0 top-full z-50 mt-2 max-h-[50vh] w-[min(32rem,calc(100vw-3rem))] space-y-3 overflow-y-auto rounded-xl border border-hairline bg-surface p-3 text-xs text-ink-2 shadow-xl"
          onMouseDown={(e) => e.preventDefault()}
        >
          {recent.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
              <Clock className="mx-1 h-4 w-4 text-ink-3" />
              {recent.map((q) => (
                <button type="button" key={q} className={chip} onClick={() => choose({ query: q })}>
                  {q}
                </button>
              ))}
            </div>
          )}
          {people.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
              <Users className="mx-1 h-4 w-4 text-ink-3" />
              {people.map((e) => (
                <button
                  key={e.id}
                  type="button"
                  onClick={() => choose({ entity: e.id })}
                  title={e.name || tr("未命名人物", "Unnamed person")}
                  className="inline-flex max-w-full items-center gap-1 rounded-full hover:bg-accent-soft hover:text-accent"
                >
                  {e.cover_detection_id && (
                    <img className="h-9 w-9 rounded-full object-cover" alt="" src={`/api/v1/detections/${e.cover_detection_id}/crop`} />
                  )}
                  {e.name ? <span className="truncate pr-2">{e.name}</span> : !e.cover_detection_id && <Users className="h-5 w-5" />}
                </button>
              ))}
            </div>
          )}
          {places.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
              <MapPin className="mx-1 h-4 w-4 text-ink-3" />
              {places.map(({ label, filter }) => (
                <button type="button" key={label} className={chip} onClick={() => choose(filter)}>
                  {label}
                </button>
              ))}
            </div>
          )}
          {cameras.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
              <Camera className="mx-1 h-4 w-4 text-ink-3" />
              {cameras.map((camera) => (
                <button type="button" key={camera} className={chip} onClick={() => choose({ camera })}>
                  {camera}
                </button>
              ))}
            </div>
          )}
        </div>
      )}
    </form>
  );
}
