import { useCallback, useEffect, useState } from "react";
import { Film, Heart, Search, X } from "lucide-react";
import { Asset, SearchFacets, SearchHit, formatCamera } from "../types";
import { useI18n } from "../i18n";

interface ExploreSearchViewProps {
  onOpenAsset: (asset: Asset, list: Asset[]) => void;
  initialQuery?: string;
}

const EXAMPLE_QUERIES = {
  zh: ["雪地里的石头教堂", "红色椅子上的猫", "戴红色贝雷帽的女孩", "航拍雪山", "海岸线", "AFURI", "Leica Q3"],
  en: ["stone church in the snow", "cat on a red chair", "girl in a red beret", "aerial snowy mountains", "ocean coast", "AFURI", "Leica Q3"],
};

const field = "rounded-lg border border-hairline bg-surface px-2.5 py-1.5 text-xs text-ink outline-none focus:border-accent/50";
const toggleOff = "border border-hairline bg-surface text-ink-2 hover:bg-hover";

export function ExploreSearchView({ onOpenAsset, initialQuery = "" }: ExploreSearchViewProps) {
  const { tr, locale, lang } = useI18n();
  const n = (v: number) => v.toLocaleString(locale);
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
        <h1 className="text-xl font-semibold tracking-tight text-ink">{tr("探索与语义搜索", "Explore & Semantic Search")}</h1>
        <p className="mt-0.5 text-xs text-ink-3">
          {tr(
            "多语言 SigLIP 2 向量搜索（中文、英文、日文），结合 OCR 文字与 EXIF 筛选，全部由你自己的 GPU 计算。",
            "Multilingual SigLIP 2 vector search (Chinese, English, Japanese) plus OCR text and EXIF facets, all computed on your own GPU.",
          )}
        </p>
      </div>

      {/* Big Semantic Search Bar */}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          runSearch();
        }}
        className="flex items-center gap-2 rounded-2xl border border-hairline-strong bg-surface p-2 shadow-xs transition focus-within:border-accent"
      >
        <Search className="ml-2.5 h-4 w-4 text-ink-3" />
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={tr("用一句话描述照片，例如“雪地里的教堂”“红色椅子上的猫”“AFURI”…", "Describe any photo — e.g. “church in the snow”, “cat on a red chair”, “AFURI”…")}
          className="min-w-0 flex-1 bg-transparent px-2 py-1.5 text-sm text-ink outline-none placeholder:text-ink-3"
        />
        {query && (
          <button
            type="button"
            onClick={() => {
              setQuery("");
              runSearch("");
            }}
            className="rounded-lg p-1.5 text-ink-3 hover:bg-hover hover:text-ink"
          >
            <X className="h-4 w-4" />
          </button>
        )}
        <button
          type="submit"
          disabled={loading}
          className="inline-flex items-center gap-1.5 rounded-xl bg-accent px-4 py-2 text-xs font-medium text-white transition hover:opacity-90 disabled:opacity-60"
        >
          <Search className="h-3.5 w-3.5" />
          {loading ? tr("搜索中…", "Searching…") : tr("搜索", "Search")}
        </button>
      </form>

      {/* Example Semantic Prompts */}
      <div className="flex flex-wrap items-center gap-1.5 text-xs">
        <span className="text-ink-3">{tr("试试：", "Try:")}</span>
        {EXAMPLE_QUERIES[lang].map((ex) => (
          <button
            key={ex}
            onClick={() => {
              setQuery(ex);
              runSearch(ex);
            }}
            className="rounded-full border border-hairline bg-surface px-3 py-1 text-[11px] text-ink-2 transition hover:border-accent/40 hover:bg-accent-soft hover:text-ink"
          >
            {ex}
          </button>
        ))}
      </div>

      {/* Facet Filter Bar */}
      {facets && (
        <div className="flex flex-wrap items-center gap-2 rounded-2xl border border-hairline bg-surface p-3.5 text-xs text-ink">
          <select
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

          <select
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

          <button
            onClick={() => setFavoriteOnly((v) => !v)}
            className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1.5 font-medium ${
              favoriteOnly
                ? "border border-transparent bg-[#FF6B63] text-white"
                : toggleOff
            }`}
          >
            <Heart className="h-3.5 w-3.5" />
            {tr(`收藏（${n(facets.favorites_count)}）`, `Favorites (${n(facets.favorites_count)})`)}
          </button>

          <button
            onClick={() => setHasRecipeOnly((v) => !v)}
            className={`inline-flex items-center gap-1 rounded-lg px-2.5 py-1.5 font-medium ${
              hasRecipeOnly
                ? "border border-transparent bg-[#8266FA] text-white"
                : toggleOff
            }`}
          >
            <Film className="h-3.5 w-3.5" />
            {tr(`胶片配方（${n(facets.recipes_count)}）`, `Film recipes (${n(facets.recipes_count)})`)}
          </button>

          {facets.tags.length > 0 && (
            <div className="flex flex-wrap items-center gap-1 border-l border-hairline pl-2">
              {facets.tags.slice(0, 12).map(([t, cnt]) => (
                <button
                  key={t}
                  onClick={() => setTag((prev) => (prev === t ? "" : t))}
                  className={`rounded-full px-2.5 py-0.5 text-[11px] transition ${
                    tag === t
                      ? "bg-ink text-canvas"
                      : "bg-hover text-ink-2 hover:bg-surface-2 hover:text-ink"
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
      <div className="text-xs text-ink-3">
        {lang === "zh" ? (
          <>
            找到 <span className="font-semibold text-ink">{n(hits.length)}</span> 张匹配的照片
            {facets ? ` · 已用 SigLIP 2 索引 ${n(facets.indexed_count)} 张` : ""}
          </>
        ) : (
          <>
            Showing <span className="font-semibold text-ink">{n(hits.length)}</span> matching photos
            {facets ? ` · ${n(facets.indexed_count)} indexed with SigLIP 2` : ""}
          </>
        )}
      </div>

      <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5">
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

              <div className="flex items-center justify-between bg-surface px-2.5 py-2 text-[11px] text-ink">
                <span className="truncate font-medium">{filename}</span>
                <span className="ml-1 shrink-0 text-[10px] text-ink-3">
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
