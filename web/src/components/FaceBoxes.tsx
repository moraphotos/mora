import { useEffect, useState } from "react";
import { AssetDetection, EntityCluster } from "../types";
import { api } from "../api";
import { useI18n } from "../i18n";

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
        const label = d.entity_name ?? (d.kind === "person" ? tr("未命名", "Unnamed") : d.label);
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
          className="pointer-events-auto absolute z-20 w-56 space-y-2 rounded-xl border border-white/10 bg-[#14161D]/95 p-2.5 text-xs text-white shadow-2xl backdrop-blur"
          style={{
            left: `${Math.min(open.bbox[0] * 100, 70)}%`,
            // Below the box in the upper half, above it in the lower half, so the photo never clips it.
            ...(open.bbox[3] < 0.55 ? { top: `${open.bbox[3] * 100 + 1}%` } : { bottom: `${(1 - open.bbox[1]) * 100 + 1}%` }),
          }}
        >
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (name.trim()) patch({ new_name: name.trim() }, tr(`已标记为「${name.trim()}」`, `Tagged as “${name.trim()}”`));
            }}
          >
            <input
              autoFocus
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={open.kind === "person" ? tr("这是谁？输入名字后回车", "Who is this? Type and press Enter") : tr("宠物的名字", "Pet's name")}
              className="w-full rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1.5 outline-none placeholder-white/30 focus:border-white/25"
            />
          </form>
          <div className="mora-scroll max-h-40 overflow-y-auto">
            {entities
              .filter((e) => e.id !== open.entity_id && (!name || (e.name ?? "").toLowerCase().includes(name.toLowerCase())))
              .slice(0, 30)
              .map((e) => (
                <button
                  key={e.id}
                  onClick={() => patch({ entity_id: e.id }, tr(`已归入「${e.name ?? "未命名"}」`, `Moved to “${e.name ?? "Unnamed"}”`))}
                  className="flex w-full items-center gap-2 rounded-lg px-1.5 py-1 text-left hover:bg-white/10"
                >
                  {e.cover_detection_id ? (
                    <img src={`/api/v1/detections/${e.cover_detection_id}/crop`} alt="" className="h-6 w-6 rounded-full object-cover" />
                  ) : (
                    <span className="h-6 w-6 rounded-full bg-white/10" />
                  )}
                  <span className="truncate">{e.name ?? (e.kind === "person" ? tr("未命名", "Unnamed") : tr(`未命名${e.species}`, `Unnamed ${e.species}`))}</span>
                  <span className="ml-auto text-[10px] text-white/35">{e.asset_count}</span>
                </button>
              ))}
          </div>
          {open.entity_id && (
            <button
              onClick={() => patch(
                  { exclude_entity_id: open.entity_id },
                  tr(`不是「${open.entity_name ?? "这一组"}」· 已排除`, `Not “${open.entity_name ?? "this cluster"}” · excluded`)
                )}
              className="w-full rounded-lg border border-white/10 py-1 text-white/70 hover:bg-white/[0.08]"
            >
              {tr(`不是「${open.entity_name ?? "这一组"}」`, `Not ${open.entity_name ?? "this cluster"}`)}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
