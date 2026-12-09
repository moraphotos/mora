import { useEffect, useState } from "react";
import { MapPin, Star, Tag } from "lucide-react";
import { Album, Asset, AssetDetection, formatCamera } from "../types";
import { api, formatBytes } from "../api";

interface Props {
  asset: Asset;
  albums: Album[];
  onPatch: (patch: Record<string, unknown>, message?: string) => Promise<void>;
  onJumpToEntity: (entityId: string) => void;
  onToast: (msg: string) => void;
}

const SECTION = "text-[10px] font-semibold uppercase tracking-wider text-white/40";

export function AssetInfoPanel({ asset, albums, onPatch, onJumpToEntity, onToast }: Props) {
  const [caption, setCaption] = useState(asset.caption);
  const [newTag, setNewTag] = useState("");
  const [albumId, setAlbumId] = useState("");
  const [detections, setDetections] = useState<AssetDetection[]>([]);

  useEffect(() => {
    setCaption(asset.caption);
    api<AssetDetection[]>(`/assets/${asset.id}/detections`).then(setDetections).catch(() => setDetections([]));
  }, [asset.id, asset.caption]);

  async function addTag() {
    const clean = newTag.trim().replace(/^#/, "").toLowerCase();
    if (!clean) return;
    setNewTag("");
    await onPatch({ tags: Array.from(new Set([...asset.tags, clean])) }, `Added #${clean}`);
  }

  async function addToAlbum() {
    if (!albumId) return;
    await api(`/albums/${albumId}/assets`, { body: { asset_ids: [asset.id] } });
    onToast(`Added to “${albums.find((a) => a.id === albumId)?.title ?? "album"}”`);
  }

  const exposure = [asset.exif?.aperture, asset.exif?.shutter, asset.exif?.iso ? `ISO ${asset.exif.iso}` : null]
    .filter(Boolean)
    .join(" · ");

  return (
    <div className="mora-scroll flex-1 space-y-5 overflow-y-auto px-5 py-4 text-xs">
      <div className="space-y-2">
        <div className={SECTION}>Caption & Rating</div>
        <textarea
          rows={2}
          value={caption}
          onChange={(e) => setCaption(e.target.value)}
          onBlur={() => caption !== asset.caption && onPatch({ caption }, "Saved caption")}
          placeholder="Add a description or memory…"
          className="w-full rounded-lg border border-white/12 bg-black/30 px-3 py-2 text-xs text-white placeholder-white/30 outline-none focus:border-white/30"
        />
        <div className="flex items-center gap-0.5">
          {[1, 2, 3, 4, 5].map((n) => (
            <button key={n} onClick={() => onPatch({ rating: asset.rating === n ? 0 : n })} className="p-0.5 text-[#FFA563]">
              <Star className="h-4 w-4" fill={n <= asset.rating ? "currentColor" : "none"} />
            </button>
          ))}
          {asset.quality_score !== null && (
            <span className="ml-auto rounded-full bg-white/8 px-2 py-0.5 text-[10px] text-white/60">
              AI clarity {asset.quality_score.toFixed(0)}
            </span>
          )}
        </div>
      </div>

      {detections.length > 0 && (
        <div className="space-y-2">
          <div className={SECTION}>People & Pets</div>
          <div className="flex flex-wrap gap-1.5">
            {detections.map((d) => (
              <button
                key={d.id}
                onClick={() => d.entity_id && onJumpToEntity(d.entity_id)}
                className="flex items-center gap-2 rounded-full bg-white/8 py-1 pl-1 pr-3 hover:bg-white/14"
              >
                <img src={`/api/v1/detections/${d.id}/crop`} alt={d.label} className="h-6 w-6 rounded-full object-cover" />
                <span className="text-[11px]">{d.entity_name ?? (d.kind === "person" ? "Unnamed" : d.label)}</span>
              </button>
            ))}
          </div>
        </div>
      )}

      <div className="space-y-2">
        <div className={SECTION}>Tags</div>
        <div className="flex flex-wrap gap-1.5">
          {asset.tags.map((t) => (
            <span key={t} className="inline-flex items-center gap-1 rounded-full bg-white/8 px-2.5 py-0.5 text-[11px]">
              <Tag className="h-2.5 w-2.5 text-[#FFA563]" />
              {t}
              <button onClick={() => onPatch({ tags: asset.tags.filter((x) => x !== t) })} className="text-white/40 hover:text-white">
                ×
              </button>
            </span>
          ))}
        </div>
        <input
          value={newTag}
          onChange={(e) => setNewTag(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && addTag()}
          placeholder="Add tag and press Enter…"
          className="w-full rounded-lg border border-white/12 bg-black/30 px-2.5 py-1.5 text-xs outline-none focus:border-white/30"
        />
      </div>

      {asset.ocr_text && (
        <div className="space-y-1">
          <div className={SECTION}>OCR</div>
          <div className="rounded-lg bg-white/6 p-2.5 font-mono text-[11px] text-white/75">{asset.ocr_text}</div>
        </div>
      )}

      {albums.length > 0 && (
        <div className="space-y-1.5">
          <div className={SECTION}>Add to Album</div>
          <div className="flex gap-1.5">
            <select
              value={albumId}
              onChange={(e) => setAlbumId(e.target.value)}
              className="flex-1 rounded-lg border border-white/12 bg-black/30 px-2.5 py-1.5 text-xs"
            >
              <option value="">Choose album…</option>
              {albums.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.title}
                </option>
              ))}
            </select>
            <button disabled={!albumId} onClick={addToAlbum} className="rounded-lg bg-[#4E60EC] px-3 font-medium disabled:opacity-40">
              Add
            </button>
          </div>
        </div>
      )}

      <div className="space-y-1.5 border-t border-white/8 pt-3">
        <div className={SECTION}>Details</div>
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-[11px]">
          <dt className="text-white/40">File</dt>
          <dd className="truncate text-right">{asset.rel_path.split("/").pop()}</dd>
          <dt className="text-white/40">Camera</dt>
          <dd className="text-right">{formatCamera(asset) || "—"}</dd>
          <dt className="text-white/40">Lens</dt>
          <dd className="truncate text-right">{asset.exif?.lens ?? "—"}</dd>
          <dt className="text-white/40">Exposure</dt>
          <dd className="text-right">{exposure || "—"}</dd>
          <dt className="text-white/40">Size</dt>
          <dd className="text-right">
            {asset.width && asset.height ? `${asset.width} × ${asset.height}` : "—"}
            {asset.file_size ? ` · ${formatBytes(asset.file_size)}` : ""}
          </dd>
          <dt className="text-white/40">Taken</dt>
          <dd className="text-right">{asset.taken_at ? new Date(asset.taken_at).toLocaleString() : "—"}</dd>
          <dt className="text-white/40">GPS</dt>
          <dd className="flex items-center justify-end gap-1">
            {asset.latitude !== null && asset.longitude !== null ? (
              <>
                <MapPin className="h-3 w-3 text-[#FFA563]" />
                {asset.latitude.toFixed(4)}, {asset.longitude.toFixed(4)}
              </>
            ) : (
              "—"
            )}
          </dd>
        </dl>
      </div>
    </div>
  );
}
