import { useEffect, useState } from "react";
import { AssetDetection, EntityCluster } from "../types";
import { api } from "../api";
import { useI18n } from "../i18n";

const SPECIES_ZH: Record<string, string> = {
  cat: "猫",
  dog: "狗",
  bird: "鸟",
  horse: "马",
  sheep: "羊",
  cow: "牛",
  bear: "熊",
  pet: "宠物",
};

function speciesName(species: string | null | undefined, tr: (zh: string, en: string) => string): string {
  const key = (species ?? "pet").toLowerCase();
  return tr(SPECIES_ZH[key] ?? "宠物", species || "pet");
}

/**
 * Detected face / pet boxes over the photo (normalized x1,y1,x2,y2). Clicking a box opens an
 * inline popover: assign to an existing person/pet, type a new name, or exclude from its group.
 */
export function FaceBoxes({
  assetId,
  readOnly,
  onChanged,
  onToast,
}: {
  assetId: string;
  readOnly: boolean;
  onChanged: () => void;
  onToast: (msg: string) => void;
}) {
  const { tr } = useI18n();
  const [detections, setDetections] = useState<AssetDetection[]>([]);
  const [openId, setOpenId] = useState<string | null>(null);
  const [entities, setEntities] = useState<EntityCluster[]>([]);
  const [name, setName] = useState("");

  const load = () =>
    api<AssetDetection[]>(`/assets/${assetId}/detections`)
      .then(setDetections)
      .catch(() => setDetections([]));

  useEffect(() => {
    setOpenId(null);
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [assetId]);

  const open = detections.find((d) => d.id === openId) ?? null;

  useEffect(() => {
    if (!open) return;
    setName("");
    api<EntityCluster[]>(`/entities?kind=${open.kind === "person" ? "person" : "pet"}`)
      .then(setEntities)
      .catch(() => setEntities([]));
  }, [open?.id, open?.kind]);

  async function patch(body: Record<string, unknown>, msg: string) {
    if (!open) return;
    try {
      await api(`/detections/${open.id}`, { method: "PATCH", body });
      onToast(msg);
      setOpenId(null);
      await load();
      onChanged();
    } catch (e) {
      onToast((e as Error).message);
    }
  }

  return (
    <div className="pointer-events-none absolute inset-0 z-10" onClick={(e) => e.stopPropagation()}>
      {detections.map((d) => {
        const [x1, y1, x2, y2] = d.bbox;
        const label =
          d.entity_name ??
          (d.kind === "person" ? tr("未命名", "Unnamed") : speciesName(d.label, tr));
        const activeBox = openId === d.id;
        return (
          <button
            key={d.id}
            disabled={readOnly}
            onClick={() => setOpenId(activeBox ? null : d.id)}
            className={`group pointer-events-auto absolute rounded-[4px] border transition ${
              activeBox ? "border-white" : "border-white/45 hover:border-white"
            } disabled:cursor-default`}
            style={{
              left: `${x1 * 100}%`,
              top: `${y1 * 100}%`,
              width: `${(x2 - x1) * 100}%`,
              height: `${(y2 - y1) * 100}%`,
            }}
          >
            <span
              className={`absolute -bottom-5 left-0 whitespace-nowrap rounded-full bg-black/70 px-1.5 py-0.5 text-[11px] text-white backdrop-blur transition ${
                activeBox ? "opacity-100" : "opacity-85 [@media(hover:hover)]:opacity-0 [@media(hover:hover)]:group-hover:opacity-100"
              }`}
            >
              {label}
            </span>
          </button>
        );
      })}
      {open && (
        <div
          className="mora-popover pointer-events-auto absolute z-20 w-56 space-y-2 rounded-xl border border-white/10 bg-darkroom-panel/95 p-2.5 text-xs text-white shadow-2xl backdrop-blur"
          style={{
            left: `${Math.min(open.bbox[0] * 100, 70)}%`,
            ...(open.bbox[3] < 0.55
              ? { top: `${open.bbox[3] * 100 + 1}%` }
              : { bottom: `${(1 - open.bbox[1]) * 100 + 1}%` }),
          }}
        >
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (name.trim()) patch({ new_name: name.trim() }, tr(`已标记为“${name.trim()}”`, `Tagged as “${name.trim()}”`));
            }}
          >
            <input
              autoFocus
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={
                open.kind === "person"
                  ? tr("这是谁？输入名字后回车", "Who is this? Type and press Enter")
                  : tr("宠物的名字", "Pet's name")
              }
              className="w-full rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1.5 outline-none placeholder-white/35 focus:border-white/25"
            />
          </form>
          <div className="mora-scroll max-h-40 overflow-y-auto">
            {entities
              .filter((e) => e.id !== open.entity_id && (!name || (e.name ?? "").toLowerCase().includes(name.toLowerCase())))
              .slice(0, 30)
              .map((e) => (
                <button
                  key={e.id}
                  onClick={() =>
                    patch(
                      { entity_id: e.id },
                      tr(`已归入“${e.name ?? "未命名"}”`, `Moved to “${e.name ?? "Unnamed"}”`)
                    )
                  }
                  className="flex w-full items-center gap-2 rounded-lg px-1.5 py-1 text-left transition hover:bg-white/10"
                >
                  {e.cover_detection_id ? (
                    <img src={`/api/v1/detections/${e.cover_detection_id}/crop`} alt="" className="h-6 w-6 rounded-full object-cover" />
                  ) : (
                    <span className="h-6 w-6 rounded-full bg-white/10" />
                  )}
                  <span className="truncate">
                    {e.name ??
                      (e.kind === "person"
                        ? tr("未命名", "Unnamed")
                        : tr(`未命名的${speciesName(e.species, tr)}`, `Unnamed ${e.species ?? "pet"}`))}
                  </span>
                  <span className="ml-auto text-[11px] text-white/45">{e.asset_count}</span>
                </button>
              ))}
          </div>
          {open.entity_id && (
            <button
              onClick={() =>
                patch(
                  { exclude_entity_id: open.entity_id },
                  tr(
                    `已从“${open.entity_name ?? (open.kind === "person" ? "这个人" : "这只宠物")}”移出`,
                    `Removed from “${open.entity_name ?? (open.kind === "person" ? "this person" : "this pet")}”`
                  )
                )
              }
              className="w-full rounded-lg border border-white/10 py-1 text-white/75 transition hover:bg-white/[0.08]"
            >
              {open.entity_name
                ? tr(`不是“${open.entity_name}”`, `Not ${open.entity_name}`)
                : open.kind === "person"
                  ? tr("不是这个人", "Not this person")
                  : tr("不是这只宠物", "Not this pet")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
