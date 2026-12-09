import { useCallback, useEffect, useState } from "react";
import { ArrowLeft, Check, GitMerge, PawPrint, Pencil, Users } from "lucide-react";
import { Asset, EntityCluster, MergeSuggestion } from "../types";
import { api, isTyping } from "../api";
import { useI18n } from "../i18n";

/** Server defaults (`/entities/recluster`): faces 0.60, pets 0.72; allowed 0.50–0.95. */
const DEFAULT_THRESHOLD = { person: 0.6, pet: 0.72 };

type Tr = (zh: string, en: string) => string;

const SPECIES_ZH: Record<string, string> = { cat: "猫", dog: "狗", bird: "鸟", horse: "马", rabbit: "兔子", hamster: "仓鼠" };
const speciesLabel = (species: string, tr: Tr) => tr(SPECIES_ZH[species.toLowerCase()] ?? species, species);

const entityName = (e: EntityCluster, tr: Tr) =>
  e.name ?? (e.kind === "person" ? tr("未命名", "Unnamed") : tr(`未命名的${speciesLabel(e.species, tr)}`, `Unnamed ${e.species}`));

interface PeoplePetsViewProps {
  selectedEntityId: string | null;
  onSelectEntityId: (id: string | null) => void;
  onOpenAsset: (asset: Asset, list: Asset[]) => void;
  onToast: (msg: string) => void;
}

export function PeoplePetsView({
  selectedEntityId,
  onSelectEntityId,
  onOpenAsset,
  onToast,
}: PeoplePetsViewProps) {
  const { tr, locale } = useI18n();
  const n = (v: number) => v.toLocaleString(locale);
  const [kindFilter, setKindFilter] = useState<"all" | "person" | "pet">("all");
  const [entities, setEntities] = useState<EntityCluster[]>([]);
  const [entityAssets, setEntityAssets] = useState<Asset[]>([]);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [nameDraft, setNameDraft] = useState("");
  const [mergeSourceId, setMergeSourceId] = useState<string | null>(null);
  const [threshold, setThreshold] = useState(DEFAULT_THRESHOLD);
  const [reclustering, setReclustering] = useState(false);
  const [suggestions, setSuggestions] = useState<MergeSuggestion[]>([]);
  const [skipped, setSkipped] = useState<Set<string>>(new Set());

  const loadEntities = useCallback(async () => {
    const qs = kindFilter === "all" ? "" : `?kind=${kindFilter}`;
    const list: EntityCluster[] = await fetch(`/api/v1/entities${qs}`).then((r) => r.json());
    setEntities(list);
  }, [kindFilter]);

  useEffect(() => {
    loadEntities().catch(() => {});
  }, [loadEntities]);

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
      setEntities((prev) => [...prev.filter((e) => e.kind !== kind), ...list]);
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
    if (!pair) return;
    if (!same) return setSkipped((prev) => new Set(prev).add(pairKey(pair)));
    // Keep the named (or larger) cluster; fold the other into it.
    const { entity_a: a, entity_b: b } = pair;
    const [target, source] = !!b.name && !a.name ? [b, a] : !!a.name && !b.name ? [a, b] : a.asset_count >= b.asset_count ? [a, b] : [b, a];
    try {
      await api(`/entities/${source.id}/merge/${target.id}`, { method: "POST" });
      onToast(tr(`已合并到「${entityName(target, tr)}」`, `Merged into “${entityName(target, tr)}”`));
      setSuggestions((prev) => prev.filter((s) => ![s.entity_a.id, s.entity_b.id].includes(source.id)));
      await loadEntities();
      await loadSuggestions();
    } catch (e) {
      onToast((e as Error).message);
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

  useEffect(() => {
    if (!selectedEntityId) {
      setEntityAssets([]);
      return;
    }
    fetch(`/api/v1/entities/${selectedEntityId}/assets`)
      .then((r) => r.json())
      .then(setEntityAssets)
      .catch(() => setEntityAssets([]));
  }, [selectedEntityId]);

  async function saveName(entityId: string) {
    const res = await fetch(`/api/v1/entities/${entityId}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name: nameDraft }),
    });
    if (res.ok) {
      setEditingId(null);
      onToast(tr(`已保存名字「${nameDraft || "未命名"}」`, `Saved name “${nameDraft || "Unnamed"}”`));
      await loadEntities();
    }
  }

  async function mergeInto(targetId: string) {
    if (!mergeSourceId || mergeSourceId === targetId) return;
    const res = await fetch(`/api/v1/entities/${mergeSourceId}/merge/${targetId}`, {
      method: "POST",
    });
    if (res.ok) {
      setMergeSourceId(null);
      onToast(tr("已合并两个分组", "Clusters merged"));
      await loadEntities();
    }
  }

  const activeEntity = entities.find((e) => e.id === selectedEntityId) ?? null;

  if (selectedEntityId && activeEntity) {
    return (
      <div className="space-y-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-3">
            <button
              onClick={() => onSelectEntityId(null)}
              className="inline-flex items-center gap-1 rounded-xl border border-hairline bg-surface px-3 py-1.5 text-xs font-medium text-ink transition hover:bg-hover"
            >
              <ArrowLeft className="h-3.5 w-3.5" />
              {tr("全部人物与宠物", "All people & pets")}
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
              <p className="text-xs text-ink-3">
                {tr(`${n(entityAssets.length)} 张照片`, `${n(entityAssets.length)} photos`)} ·{" "}
                {activeEntity.kind === "person" ? tr("人物", "Person") : `${tr("宠物", "Pet")} · ${speciesLabel(activeEntity.species, tr)}`}
              </p>
            </div>
          </div>
        </div>

        <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5">
          {entityAssets.map((a) => (
            <div
              key={a.id}
              onClick={() => onOpenAsset(a, entityAssets)}
              className="cursor-pointer overflow-hidden rounded-2xl border border-hairline bg-surface transition hover:-translate-y-0.5 hover:shadow-md"
            >
              <div className="aspect-[4/3] overflow-hidden bg-surface-2">
                <img
                  src={`/api/v1/assets/${a.id}/thumb?size=480`}
                  alt={a.rel_path}
                  className="h-full w-full object-cover"
                />
              </div>
              <div className="truncate px-2.5 py-2 text-[11px] font-medium text-ink">
                {a.rel_path.split("/").pop()}
              </div>
            </div>
          ))}
        </div>
      </div>
    );
  }

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-ink">{tr("人物与宠物", "People & Pets")}</h1>
          <p className="mt-0.5 text-xs text-ink-3">
            {tr(
              "人脸识别（VGGFace2）与动物检测、视觉重识别（YOLOv8 + SigLIP 2），在你自己的 GPU 上自动聚类。",
              "Face recognition (VGGFace2) plus animal detection and visual Re-ID (YOLOv8 + SigLIP 2), clustered automatically on your own GPU.",
            )}
          </p>
        </div>

        <div className="flex items-center gap-2">
          <div className="flex rounded-xl bg-hover p-1 text-xs font-medium">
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
        </div>
      </div>

      <div className="flex flex-wrap items-stretch gap-3">
        {kindFilter !== "all" && (
          <div className="mora-mutate flex min-w-[260px] flex-1 flex-col justify-center rounded-xl border border-hairline bg-surface px-4 py-2.5">
            <div className="flex items-center justify-between text-[11px] text-ink-3">
              <span>{kindFilter === "person" ? tr("人脸分组", "Face grouping") : tr("宠物分组", "Pet grouping")}</span>
              <span>{reclustering ? tr("重新分组中…", "Regrouping…") : tr("已命名和已排除的会保留", "Locked names & exclusions are kept")}</span>
            </div>
            <div className="mt-1 flex items-center gap-3 text-[11px] text-ink-3">
              <span>{tr("多合并", "Merge more")}</span>
              <input
                type="range"
                min={0.5}
                max={0.95}
                step={0.01}
                value={threshold[kindFilter]}
                onChange={(e) => setThreshold((t) => ({ ...t, [kindFilter]: Number(e.target.value) }))}
                onPointerUp={() => recluster(kindFilter, threshold[kindFilter])}
                onKeyUp={() => recluster(kindFilter, threshold[kindFilter])}
                className="flex-1 accent-[var(--accent)]"
              />
              <span>{tr("多拆分", "Split more")}</span>
            </div>
          </div>
        )}
        {pair && (
          <div className="mora-mutate flex flex-1 items-center justify-between gap-3 rounded-xl border border-hairline bg-surface px-4 py-2.5">
            <div className="flex items-center gap-2">
              <PairAvatar e={pair.entity_a} />
              <span className="text-ink-3">↔</span>
              <PairAvatar e={pair.entity_b} />
              <span className="ml-1 text-xs font-medium text-ink">
                {pair.entity_a.kind === "pet" ? tr("是同一只宠物吗？", "Same pet?") : tr("是同一个人吗？", "Same person?")}
              </span>
            </div>
            <div className="flex gap-1.5 text-xs">
              <button onClick={() => answerPair(true)} className="rounded-lg bg-ink px-3 py-1.5 font-medium text-canvas transition hover:opacity-90">
                <kbd className="mr-1 font-mono opacity-60">Y</kbd>
                {tr("合并", "Merge")}
              </button>
              <button onClick={() => answerPair(false)} className="rounded-lg border border-hairline px-3 py-1.5 text-ink transition hover:bg-hover">
                <kbd className="mr-1 font-mono opacity-60">N</kbd>
                {tr("跳过", "Skip")}
              </button>
            </div>
          </div>
        )}
      </div>

      {mergeSourceId && (
        <div className="flex items-center justify-between rounded-xl border border-accent/30 bg-accent-soft px-4 py-2.5 text-xs text-accent">
          <span>{tr("再选一个分组，把它合并进去；或者取消。", "Select another cluster to merge into it, or cancel.")}</span>
          <button
            onClick={() => setMergeSourceId(null)}
            className="font-semibold underline"
          >
            {tr("取消合并", "Cancel merge")}
          </button>
        </div>
      )}

      {entities.length === 0 ? (
        <div className="rounded-3xl border border-dashed border-hairline-strong bg-surface py-20 text-center">
          <Users className="mx-auto h-8 w-8 text-ink-3" />
          <p className="mt-3 text-sm font-medium text-ink">{tr("还没有识别出人物或宠物。", "No faces or pets clustered yet.")}</p>
          <p className="mt-1 text-xs text-ink-3">
            {tr(
              "到“设置与算力 → 算力与索引”里启动 GPU 视觉索引，就能识别出人物和宠物。",
              "Open Settings & Compute → Compute & Indexing and start the GPU vision index to detect people and pets.",
            )}
          </p>
        </div>
      ) : (
        <div className="grid grid-cols-2 gap-5 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-6">
          {entities.map((ent, idx) => {
            const defaultLabel =
              ent.kind === "person" ? tr(`人物 #${idx + 1}`, `Person #${idx + 1}`) : `${speciesLabel(ent.species, tr)} #${idx + 1}`;
            const isMergeSource = mergeSourceId === ent.id;

            return (
              <div
                key={ent.id}
                className={`group flex flex-col items-center rounded-2xl border bg-surface p-4 text-center transition ${
                  isMergeSource
                    ? "border-accent ring-2 ring-accent/30"
                    : "border-hairline hover:shadow-md"
                }`}
              >
                <div
                  onClick={() => {
                    if (mergeSourceId && mergeSourceId !== ent.id) {
                      mergeInto(ent.id);
                    } else {
                      onSelectEntityId(ent.id);
                    }
                  }}
                  className="relative h-24 w-24 cursor-pointer"
                >
                  <div className="h-full w-full overflow-hidden rounded-full border-2 border-hairline bg-surface-2">
                    {ent.cover_detection_id ? (
                      <img
                        src={`/api/v1/detections/${ent.cover_detection_id}/crop`}
                        alt={ent.name ?? defaultLabel}
                        className="h-full w-full object-cover transition duration-300 group-hover:scale-105"
                      />
                    ) : (
                      <div className="flex h-full w-full items-center justify-center text-ink-3">
                        {ent.kind === "pet" ? <PawPrint className="h-8 w-8" /> : <Users className="h-8 w-8" />}
                      </div>
                    )}
                  </div>
                  <span
                    className={`absolute bottom-0 right-0 rounded-full border-2 border-[var(--bg-surface)] px-2 py-0.5 text-[9px] font-semibold text-white shadow-xs ${
                      ent.kind === "pet" ? "bg-[#E07A38]" : "bg-accent"
                    }`}
                  >
                    {ent.kind === "pet" ? speciesLabel(ent.species, tr) : tr("人脸", "face")}
                  </span>
                </div>

                {editingId === ent.id ? (
                  <div className="mt-3 flex w-full items-center gap-1">
                    <input
                      autoFocus
                      value={nameDraft}
                      onChange={(e) => setNameDraft(e.target.value)}
                      onKeyDown={(e) => e.key === "Enter" && saveName(ent.id)}
                      placeholder={tr("输入名字…", "Enter name…")}
                      className="min-w-0 flex-1 rounded-lg border border-hairline-strong bg-surface px-2 py-1 text-xs text-ink outline-none placeholder:text-ink-3 focus:border-accent/60"
                    />
                    <button
                      onClick={() => saveName(ent.id)}
                      className="rounded-lg bg-accent p-1 text-white"
                    >
                      <Check className="h-3.5 w-3.5" />
                    </button>
                  </div>
                ) : (
                  <div className="mt-3 flex items-center gap-1">
                    <button
                      onClick={() => onSelectEntityId(ent.id)}
                      className="max-w-[115px] truncate text-xs font-semibold text-ink hover:underline"
                    >
                      {ent.name ?? defaultLabel}
                    </button>
                    <button
                      onClick={() => {
                        setEditingId(ent.id);
                        setNameDraft(ent.name ?? "");
                      }}
                      title={tr("重命名", "Rename")}
                      className="rounded p-0.5 text-ink-3 hover:bg-hover hover:text-ink"
                    >
                      <Pencil className="h-3 w-3" />
                    </button>
                  </div>
                )}

                <div className="mt-0.5 flex items-center gap-2 text-[11px] text-ink-3">
                  <span>{tr(`${n(ent.asset_count)} 张`, `${n(ent.asset_count)} photos`)}</span>
                  <button
                    onClick={() => setMergeSourceId((prev) => (prev === ent.id ? null : ent.id))}
                    title={tr("与另一个分组合并", "Merge with another cluster")}
                    className="rounded p-0.5 hover:bg-hover hover:text-accent"
                  >
                    <GitMerge className="h-3 w-3" />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}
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
