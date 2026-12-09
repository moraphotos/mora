import { useEffect, useState } from "react";
import { AssetDetection, EntityCluster } from "../types";
import { api } from "../api";

/**
 * Detected face / pet boxes over the photo (normalized x1,y1,x2,y2). Clicking a box opens an
 * inline popover: assign to an existing person/pet, type a new name, or exclude from its cluster.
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
        const label = d.entity_name ?? (d.kind === "person" ? "Unnamed" : d.label);
        return (
          <button
            key={d.id}
            disabled={readOnly}
            onClick={() => setOpenId(openId === d.id ? null : d.id)}
            className={`group pointer-events-auto absolute rounded-[3px] border transition ${
              openId === d.id ? "border-white" : "border-white/45 hover:border-white"
            } disabled:cursor-default`}
            style={{ left: `${x1 * 100}%`, top: `${y1 * 100}%`, width: `${(x2 - x1) * 100}%`, height: `${(y2 - y1) * 100}%` }}
          >
            <span className="absolute -bottom-5 left-0 whitespace-nowrap rounded bg-black/65 px-1.5 py-0.5 text-[10px] text-white opacity-0 backdrop-blur transition group-hover:opacity-100">
              {label}
            </span>
          </button>
        );
      })}
      {open && (
        <div
          className="pointer-events-auto absolute z-20 w-56 space-y-2 rounded-xl bg-[#1B1F30]/95 p-2.5 text-xs text-white shadow-2xl ring-1 ring-white/10 backdrop-blur"
          style={{
            left: `${Math.min(open.bbox[0] * 100, 70)}%`,
            // Below the box in the upper half, above it in the lower half, so the photo never clips it.
            ...(open.bbox[3] < 0.55 ? { top: `${open.bbox[3] * 100 + 1}%` } : { bottom: `${(1 - open.bbox[1]) * 100 + 1}%` }),
          }}
        >
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (name.trim()) patch({ new_name: name.trim() }, `已标记为「${name.trim()}」`);
            }}
          >
            <input
              autoFocus
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={open.kind === "person" ? "Who is this?" : "Pet's name"}
              className="w-full rounded-lg border border-white/12 bg-black/30 px-2.5 py-1.5 outline-none placeholder-white/30 focus:border-white/30"
            />
          </form>
          <div className="mora-scroll max-h-40 overflow-y-auto">
            {entities
              .filter((e) => e.id !== open.entity_id && (!name || (e.name ?? "").toLowerCase().includes(name.toLowerCase())))
              .slice(0, 30)
              .map((e) => (
                <button
                  key={e.id}
                  onClick={() => patch({ entity_id: e.id }, `已归入「${e.name ?? "Unnamed"}」`)}
                  className="flex w-full items-center gap-2 rounded-lg px-1.5 py-1 text-left hover:bg-white/10"
                >
                  {e.cover_detection_id ? (
                    <img src={`/api/v1/detections/${e.cover_detection_id}/crop`} alt="" className="h-6 w-6 rounded-full object-cover" />
                  ) : (
                    <span className="h-6 w-6 rounded-full bg-white/10" />
                  )}
                  <span className="truncate">{e.name ?? (e.kind === "person" ? "Unnamed" : `Unnamed ${e.species}`)}</span>
                  <span className="ml-auto text-[10px] text-white/35">{e.asset_count}</span>
                </button>
              ))}
          </div>
          {open.entity_id && (
            <button
              onClick={() => patch({ exclude_entity_id: open.entity_id }, `不是「${open.entity_name ?? "this cluster"}」· 已排除`)}
              className="w-full rounded-lg border border-white/12 py-1 text-white/70 hover:bg-white/8"
            >
              Not {open.entity_name ?? "this cluster"}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
