import { useCallback, useEffect, useState } from "react";
import { Film, Heart, Search, Sparkles, X } from "lucide-react";
import { Asset, SearchFacets, SearchHit, formatCamera } from "../types";

interface ExploreSearchViewProps {
  onOpenAsset: (asset: Asset, list: Asset[]) => void;
  initialQuery?: string;
}

const EXAMPLE_QUERIES = [
  "雪地里的石头教堂",
  "红色椅子上的猫",
  "戴红色贝雷帽的女孩",
  "航拍雪山",
  "ocean coast",
  "AFURI",
  "Leica Q3",
  "cat",
];

export function ExploreSearchView({ onOpenAsset, initialQuery = "" }: ExploreSearchViewProps) {
  const [query, setQuery] = useState(initialQuery);
  const [camera, setCamera] = useState("");
  const [tag, setTag] = useState("");
  const [year, setYear] = useState("");
  const [favoriteOnly, setFavoriteOnly] = useState(false);
  const [hasRecipeOnly, setHasRecipeOnly] = useState(false);
  const [facets, setFacets] = useState<SearchFacets | null>(null);
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    fetch("/api/v1/search/facets")
      .then((r) => r.json())
      .then(setFacets)
      .catch(() => {});
  }, []);

  const runSearch = useCallback(
    async (overrideQ?: string) => {
      const qVal = overrideQ !== undefined ? overrideQ : query;
      setLoading(true);
      try {
        const qs = new URLSearchParams();
        if (qVal.trim()) qs.set("q", qVal.trim());
        if (camera) qs.set("camera", camera);
        if (tag) qs.set("tag", tag);
        if (year) qs.set("year", year);
        if (favoriteOnly) qs.set("favorite", "true");
        if (hasRecipeOnly) qs.set("has_recipe", "true");
        const data: SearchHit[] = await fetch(`/api/v1/search?${qs.toString()}`).then((r) =>
          r.json()
        );
        setHits(data);
      } finally {
        setLoading(false);
      }
    },
    [query, camera, tag, year, favoriteOnly, hasRecipeOnly]
  );

  useEffect(() => {
    runSearch();
  }, [camera, tag, year, favoriteOnly, hasRecipeOnly, runSearch]);

  const hitAssets = hits.map((h) => h.asset);

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight">Explore &amp; AI Semantic Search</h1>
        <p className="mt-0.5 text-xs text-neutral-500">
          Multilingual SigLIP 2 vector search (Chinese / English / Japanese) + OCR text + EXIF
          facets powered by your RTX 3080 Ti GPU.
        </p>
      </div>

      {/* Big Semantic Search Bar */}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          runSearch();
        }}
        className="flex items-center gap-2 rounded-2xl border border-black/12 bg-white p-2 shadow-xs focus-within:border-[#8266FA]"
      >
        <Search className="ml-2.5 h-4 w-4 text-neutral-400" />
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder='Describe any photo in Chinese or English (e.g. "雪地里的教堂", "cat on red chair", "AFURI")…'
          className="flex-1 bg-transparent px-2 py-1.5 text-sm outline-none"
        />
        {query && (
          <button
            type="button"
            onClick={() => {
              setQuery("");
              runSearch("");
            }}
            className="rounded-lg p-1.5 text-neutral-400 hover:bg-neutral-100 hover:text-neutral-700"
          >
            <X className="h-4 w-4" />
          </button>
        )}
        <button
          type="submit"
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-xl bg-[#4E60EC] px-4 py-2 text-xs font-medium text-white hover:bg-[#3f4fd6]"
        >
          <Sparkles className="h-3.5 w-3.5" />
          {loading ? "Searching…" : "Search"}
        </button>
      </form>

      {/* Example Semantic Prompts */}
      <div className="flex flex-wrap items-center gap-1.5 text-xs">
        <span className="text-neutral-400">Try:</span>
        {EXAMPLE_QUERIES.map((ex) => (
          <button
            key={ex}
            onClick={() => {
              setQuery(ex);
              runSearch(ex);
            }}
            className="rounded-full border border-black/8 bg-white px-3 py-1 text-[11px] text-neutral-700 hover:border-[#8266FA]/40 hover:bg-[#8266FA]/6"
          >
            {ex}
          </button>
        ))}
      </div>

      {/* Facet Filter Bar */}
      {facets && (
        <div className="flex flex-wrap items-center gap-2 rounded-2xl border border-black/8 bg-white p-3.5 text-xs">
          <select
            value={camera}
            onChange={(e) => setCamera(e.target.value)}
            className="rounded-lg border border-black/10 bg-[#FDFBF8] px-2.5 py-1.5 text-xs"
          >
            <option value="">All Cameras ({facets.cameras.length})</option>
            {facets.cameras.map((c) => (
              <option key={c} value={c}>
                {c}
              </option>
            ))}
          </select>

          <select
            value={year}
            onChange={(e) => setYear(e.target.value)}
            className="rounded-lg border border-black/10 bg-[#FDFBF8] px-2.5 py-1.5 text-xs"
          >
            <option value="">All Years</option>
            {facets.years.map((y) => (
              <option key={y} value={y}>
                {y}
              </option>
            ))}
          </select>

          <button
            onClick={() => setFavoriteOnly((v) => !v)}
            className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1.5 font-medium ${
              favoriteOnly
                ? "bg-[#FF6B63] text-white"
                : "border border-black/10 bg-[#FDFBF8] text-neutral-700"
            }`}
          >
            <Heart className="h-3.5 w-3.5" />
            Favorites ({facets.favorites_count})
          </button>

          <button
            onClick={() => setHasRecipeOnly((v) => !v)}
            className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1.5 font-medium ${
              hasRecipeOnly
                ? "bg-[#8266FA] text-white"
                : "border border-black/10 bg-[#FDFBF8] text-neutral-700"
            }`}
          >
            <Film className="h-3.5 w-3.5" />
            Film Recipes ({facets.recipes_count})
          </button>

          {facets.tags.length > 0 && (
            <div className="flex flex-wrap items-center gap-1 border-l border-black/8 pl-2">
              {facets.tags.slice(0, 12).map(([t, cnt]) => (
                <button
                  key={t}
                  onClick={() => setTag((prev) => (prev === t ? "" : t))}
                  className={`rounded-full px-2.5 py-0.5 text-[11px] transition ${
                    tag === t
                      ? "bg-[#171826] text-white"
                      : "bg-black/[0.04] text-neutral-600 hover:bg-black/8"
                  }`}
                >
                  #{t} <span className="opacity-55">{cnt}</span>
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Results Grid */}
      <div className="text-xs text-neutral-500">
        Showing <span className="font-semibold text-[#171826]">{hits.length}</span> matching photos
        {facets ? ` · ${facets.indexed_count} indexed with SigLIP 2 AI` : ""}
      </div>

      <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5">
        {hits.map((hit) => {
          const filename = hit.asset.rel_path.split("/").pop() ?? hit.asset.rel_path;
          return (
            <div
              key={hit.asset.id}
              onClick={() => onOpenAsset(hit.asset, hitAssets)}
              className="group relative cursor-pointer overflow-hidden rounded-2xl border border-black/8 bg-white transition hover:-translate-y-0.5 hover:shadow-md"
            >
              <div
                className="aspect-[4/3] w-full overflow-hidden"
                style={{ backgroundColor: hit.asset.dominant_color ?? "#E8E5DF" }}
              >
                <img
                  src={`/api/v1/assets/${hit.asset.id}/thumb?size=480`}
                  alt={filename}
                  loading="lazy"
                  className="h-full w-full object-cover transition duration-300 group-hover:scale-[1.03]"
                />
              </div>

              {hit.match_reasons.length > 0 && query.trim() !== "" && (
                <div className="absolute left-2 top-2 flex flex-wrap gap-1">
                  {hit.match_reasons.slice(0, 2).map((reason) => (
                    <span
                      key={reason}
                      className="rounded-full bg-[#171826]/75 px-2 py-0.5 text-[10px] font-medium text-white backdrop-blur-xs"
                    >
                      {reason}
                    </span>
                  ))}
                </div>
              )}

              <div className="flex items-center justify-between bg-white px-2.5 py-2 text-[11px]">
                <span className="truncate font-medium">{filename}</span>
                <span className="ml-1 shrink-0 text-[10px] text-neutral-400">
                  {formatCamera(hit.asset)}
                </span>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
