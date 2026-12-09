import { useCallback, useEffect, useState } from "react";
import { ArrowLeft, Check, GitMerge, PawPrint, Pencil, Users } from "lucide-react";
import { Asset, EntityCluster, MergeSuggestion } from "../types";
import { api, isTyping } from "../api";

/** Server defaults (`/entities/recluster`): faces 0.60, pets 0.72; allowed 0.50–0.95. */
const DEFAULT_THRESHOLD = { person: 0.6, pet: 0.72 };

const entityName = (e: EntityCluster) => e.name ?? (e.kind === "person" ? "Unnamed" : `Unnamed ${e.species}`);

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
      onToast(`已合并到「${entityName(target)}」`);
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
      onToast(`Saved name "${nameDraft || "Unnamed"}"`);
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
      onToast("Merged face/pet clusters cleanly");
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
              className="inline-flex items-center gap-1 rounded-xl border border-black/10 bg-white px-3 py-1.5 text-xs font-medium hover:bg-neutral-50"
            >
              <ArrowLeft className="h-3.5 w-3.5" />
              All People &amp; Pets
            </button>
            {activeEntity.cover_detection_id && (
              <img
                src={`/api/v1/detections/${activeEntity.cover_detection_id}/crop`}
                alt={activeEntity.name ?? activeEntity.species}
                className="h-12 w-12 rounded-full border border-black/10 object-cover"
              />
            )}
            <div>
              <h1 className="text-lg font-semibold">
                {activeEntity.name ??
                  (activeEntity.kind === "person"
                    ? "Unnamed Person"
                    : `Unnamed ${activeEntity.species}`)}
              </h1>
              <p className="text-xs text-neutral-500">
                {entityAssets.length} photos · {activeEntity.kind} ({activeEntity.species})
              </p>
            </div>
          </div>
        </div>

        <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4 xl:grid-cols-5">
          {entityAssets.map((a) => (
            <div
              key={a.id}
              onClick={() => onOpenAsset(a, entityAssets)}
              className="cursor-pointer overflow-hidden rounded-2xl border border-black/8 bg-white transition hover:-translate-y-0.5 hover:shadow-md"
            >
              <div className="aspect-[4/3] overflow-hidden bg-neutral-100">
                <img
                  src={`/api/v1/assets/${a.id}/thumb?size=480`}
                  alt={a.rel_path}
                  className="h-full w-full object-cover"
                />
              </div>
              <div className="truncate px-2.5 py-2 text-[11px] font-medium">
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
          <h1 className="text-xl font-semibold tracking-tight">People &amp; Pets</h1>
          <p className="mt-0.5 text-xs text-neutral-500">
            Face recognition (VGGFace2) + animal detection &amp; visual Re-ID (YOLOv8 + SigLIP 2)
            clustered automatically on your RTX 3080 Ti.
          </p>
        </div>

        <div className="flex items-center gap-2">
          <div className="flex rounded-xl bg-black/[0.04] p-1 text-xs font-medium">
            {[
              { id: "all" as const, label: "All" },
              { id: "person" as const, label: "People" },
              { id: "pet" as const, label: "Pets" },
            ].map((item) => (
              <button
                key={item.id}
                onClick={() => setKindFilter(item.id)}
                className={`rounded-lg px-3 py-1 transition ${
                  kindFilter === item.id ? "bg-white text-[#171826] shadow-xs" : "text-neutral-600"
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
          <div className="mora-mutate flex min-w-[260px] flex-1 flex-col justify-center rounded-xl border border-black/8 bg-white px-4 py-2.5">
            <div className="flex items-center justify-between text-[11px] text-neutral-500">
              <span>{kindFilter === "person" ? "Face" : "Pet"} grouping</span>
              <span>{reclustering ? "Regrouping…" : "Locked names & exclusions are kept"}</span>
            </div>
            <div className="mt-1 flex items-center gap-3 text-[11px] text-neutral-400">
              <span>Merge more</span>
              <input
                type="range"
                min={0.5}
                max={0.95}
                step={0.01}
                value={threshold[kindFilter]}
                onChange={(e) => setThreshold((t) => ({ ...t, [kindFilter]: Number(e.target.value) }))}
                onPointerUp={() => recluster(kindFilter, threshold[kindFilter])}
                onKeyUp={() => recluster(kindFilter, threshold[kindFilter])}
                className="flex-1 accent-[#4E60EC]"
              />
              <span>Split more</span>
            </div>
          </div>
        )}
        {pair && (
          <div className="mora-mutate flex flex-1 items-center justify-between gap-3 rounded-xl border border-black/8 bg-white px-4 py-2.5">
            <div className="flex items-center gap-2">
              <PairAvatar e={pair.entity_a} />
              <span className="text-neutral-300">↔</span>
              <PairAvatar e={pair.entity_b} />
              <span className="ml-1 text-xs font-medium">{pair.entity_a.kind === "pet" ? "Same pet?" : "Same person?"}</span>
            </div>
            <div className="flex gap-1.5 text-xs">
              <button onClick={() => answerPair(true)} className="rounded-lg bg-[#171826] px-3 py-1.5 font-medium text-white hover:bg-neutral-800">
                Y 合并
              </button>
              <button onClick={() => answerPair(false)} className="rounded-lg border border-black/10 px-3 py-1.5 hover:bg-neutral-50">
                N 跳过
              </button>
            </div>
          </div>
        )}
      </div>

      {mergeSourceId && (
        <div className="flex items-center justify-between rounded-xl border border-[#4E60EC]/30 bg-[#4E60EC]/8 px-4 py-2.5 text-xs text-[#2B37A3]">
          <span>Select another cluster to merge into it, or cancel.</span>
          <button
            onClick={() => setMergeSourceId(null)}
            className="font-semibold underline"
          >
            Cancel Merge
          </button>
        </div>
      )}

      {entities.length === 0 ? (
        <div className="rounded-3xl border border-dashed border-black/12 bg-white py-20 text-center">
          <Users className="mx-auto h-8 w-8 text-neutral-300" />
          <p className="mt-3 text-sm font-medium text-neutral-700">
            No faces or pets clustered yet.
          </p>
          <p className="mt-1 text-xs text-neutral-400">
            Go to GPU &amp; Plugins and click &ldquo;Index Entire Library on GPU&rdquo; to detect
            people and pets.
          </p>
        </div>
      ) : (
        <div className="grid grid-cols-2 gap-5 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-6">
          {entities.map((ent, idx) => {
            const defaultLabel =
              ent.kind === "person" ? `Person #${idx + 1}` : `${ent.species} #${idx + 1}`;
            const isMergeSource = mergeSourceId === ent.id;

            return (
              <div
                key={ent.id}
                className={`group flex flex-col items-center rounded-2xl border bg-white p-4 text-center transition ${
                  isMergeSource
                    ? "border-[#4E60EC] ring-2 ring-[#4E60EC]/30"
                    : "border-black/8 hover:shadow-md"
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
                  <div className="h-full w-full overflow-hidden rounded-full border-2 border-black/8 bg-neutral-100">
                    {ent.cover_detection_id ? (
                      <img
                        src={`/api/v1/detections/${ent.cover_detection_id}/crop`}
                        alt={ent.name ?? defaultLabel}
                        className="h-full w-full object-cover transition duration-300 group-hover:scale-105"
                      />
                    ) : (
                      <div className="flex h-full w-full items-center justify-center text-neutral-400">
                        {ent.kind === "pet" ? <PawPrint className="h-8 w-8" /> : <Users className="h-8 w-8" />}
                      </div>
                    )}
                  </div>
                  <span
                    className={`absolute bottom-0 right-0 rounded-full border-2 border-white px-2 py-0.5 text-[9px] font-semibold text-white shadow-xs ${
                      ent.kind === "pet" ? "bg-[#FFA563]" : "bg-[#4E60EC]"
                    }`}
                  >
                    {ent.kind === "pet" ? ent.species : "face"}
                  </span>
                </div>

                {editingId === ent.id ? (
                  <div className="mt-3 flex w-full items-center gap-1">
                    <input
                      autoFocus
                      value={nameDraft}
                      onChange={(e) => setNameDraft(e.target.value)}
                      onKeyDown={(e) => e.key === "Enter" && saveName(ent.id)}
                      placeholder="Enter name…"
                      className="min-w-0 flex-1 rounded-lg border border-black/15 px-2 py-1 text-xs"
                    />
                    <button
                      onClick={() => saveName(ent.id)}
                      className="rounded-lg bg-[#4E60EC] p-1 text-white"
                    >
                      <Check className="h-3.5 w-3.5" />
                    </button>
                  </div>
                ) : (
                  <div className="mt-3 flex items-center gap-1">
                    <button
                      onClick={() => onSelectEntityId(ent.id)}
                      className="max-w-[115px] truncate text-xs font-semibold text-[#171826] hover:underline"
                    >
                      {ent.name ?? defaultLabel}
                    </button>
                    <button
                      onClick={() => {
                        setEditingId(ent.id);
                        setNameDraft(ent.name ?? "");
                      }}
                      title="Rename"
                      className="rounded p-0.5 text-neutral-400 hover:bg-neutral-100 hover:text-neutral-700"
                    >
                      <Pencil className="h-3 w-3" />
                    </button>
                  </div>
                )}

                <div className="mt-0.5 flex items-center gap-2 text-[11px] text-neutral-400">
                  <span>{ent.asset_count} photos</span>
                  <button
                    onClick={() => setMergeSourceId((prev) => (prev === ent.id ? null : ent.id))}
                    title="Merge with another cluster"
                    className="rounded p-0.5 hover:bg-neutral-100 hover:text-[#4E60EC]"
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
  return (
    <span className="flex items-center gap-1.5">
      <span className="h-9 w-9 overflow-hidden rounded-full bg-neutral-100 ring-1 ring-black/8">
        {e.cover_detection_id && <img src={`/api/v1/detections/${e.cover_detection_id}/crop`} alt="" className="h-full w-full object-cover" />}
      </span>
      <span className="max-w-[90px] truncate text-[11px] text-neutral-600">{entityName(e)}</span>
    </span>
  );
}
