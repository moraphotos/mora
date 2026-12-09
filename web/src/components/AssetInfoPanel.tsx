import { useEffect, useState } from "react";
import { MapPin, Star, Tag } from "lucide-react";
import { Album, Asset, AssetDetection, formatCamera } from "../types";
import { api, formatBytes } from "../api";
import { useI18n } from "../i18n";

interface Props {
  asset: Asset;
  albums: Album[];
  onPatch: (patch: Record<string, unknown>, message?: string) => Promise<void>;
  onJumpToEntity: (entityId: string) => void;
  onToast: (msg: string) => void;
  /** Bumped when a face/pet box is reassigned in the photo overlay. */
  detectionsKey?: number;
}

const SECTION = "text-[10.5px] font-semibold uppercase tracking-[0.08em] text-white/45";
const FIELD = "w-full rounded-lg border border-white/10 bg-white/[0.05] px-3 py-2 text-xs text-white placeholder-white/30 outline-none focus:border-white/25";

/** Photo details inside the lightbox's dark `#14161D` drawer. */
export function AssetInfoPanel({ asset, albums, onPatch, onJumpToEntity, onToast, detectionsKey }: Props) {
  const { tr, locale } = useI18n();
  const [caption, setCaption] = useState(asset.caption);
  const [newTag, setNewTag] = useState("");
  const [albumId, setAlbumId] = useState("");
  const [detections, setDetections] = useState<AssetDetection[]>([]);

  useEffect(() => {
    setCaption(asset.caption);
    api<AssetDetection[]>(`/assets/${asset.id}/detections`).then(setDetections).catch(() => setDetections([]));
  }, [asset.id, asset.caption, detectionsKey]);

  async function addTag() {
    const clean = newTag.trim().replace(/^#/, "").toLowerCase();
    if (!clean) return;
    setNewTag("");
    await onPatch({ tags: Array.from(new Set([...asset.tags, clean])) }, tr(`已添加 #${clean}`, `Added #${clean}`));
  }

  async function addToAlbum() {
    if (!albumId) return;
    try {
      await api(`/albums/${albumId}/assets`, { body: { asset_ids: [asset.id] } });
      const title = albums.find((a) => a.id === albumId)?.title ?? tr("相册", "album");
      onToast(tr(`已加入「${title}」`, `Added to “${title}”`));
    } catch (e) {
      onToast((e as Error).message);
    }
  }

  const unnamed = (d: AssetDetection) => d.entity_name ?? (d.kind === "person" ? tr("未命名", "Unnamed") : d.label);
  const exposure = [asset.exif?.aperture, asset.exif?.shutter, asset.exif?.iso ? `ISO ${asset.exif.iso}` : null].filter(Boolean).join(" · ");

  const rows: [string, React.ReactNode][] = [
    [tr("文件", "File"), <span className="truncate">{asset.rel_path.split("/").pop()}</span>],
    [tr("相机", "Camera"), formatCamera(asset) || "—"],
    [tr("镜头", "Lens"), <span className="truncate">{asset.exif?.lens ?? "—"}</span>],
    [tr("曝光", "Exposure"), exposure || "—"],
    [
      tr("尺寸", "Size"),
      <>
        {asset.width && asset.height ? `${asset.width} × ${asset.height}` : "—"}
        {asset.file_size ? ` · ${formatBytes(asset.file_size)}` : ""}
      </>,
    ],
    [tr("拍摄时间", "Taken"), asset.taken_at ? new Date(asset.taken_at).toLocaleString(locale) : "—"],
    [
      tr("位置", "GPS"),
      asset.latitude !== null && asset.longitude !== null ? (
        <span className="inline-flex items-center gap-1">
          <MapPin className="h-3 w-3 text-[#FFA563]" />
          {asset.latitude.toFixed(4)}, {asset.longitude.toFixed(4)}
        </span>
      ) : (
        "—"
      ),
    ],
  ];

  return (
    <div className="mora-scroll min-h-0 flex-1 space-y-5 overflow-y-auto px-4 py-4 text-xs text-white">
      <div className="space-y-2">
        <div className={SECTION}>{tr("描述与评分", "Caption & Rating")}</div>
        <textarea
          rows={2}
          value={caption}
          onChange={(e) => setCaption(e.target.value)}
          onBlur={() => caption !== asset.caption && onPatch({ caption }, tr("描述已保存", "Saved caption"))}
          placeholder={tr("写一句描述或回忆…", "Add a description or memory…")}
          className={`mora-mutate ${FIELD}`}
        />
        <div className="mora-mutate flex items-center gap-0.5">
          {[1, 2, 3, 4, 5].map((n) => (
            <button
              key={n}
              onClick={() => onPatch({ rating: asset.rating === n ? 0 : n })}
              className="p-0.5 text-[#FFA563] transition hover:scale-110"
              title={tr(`${n} 星`, `${n} star${n > 1 ? "s" : ""}`)}
            >
              <Star className="h-4 w-4" fill={n <= asset.rating ? "currentColor" : "none"} />
            </button>
          ))}
        </div>
      </div>

      {detections.length > 0 && (
        <div className="space-y-2">
          <div className={SECTION}>{tr("人物与宠物", "People & Pets")}</div>
          <div className="flex flex-wrap gap-1.5">
            {detections.map((d) => (
              <button
                key={d.id}
                onClick={() => d.entity_id && onJumpToEntity(d.entity_id)}
                className="flex items-center gap-2 rounded-full bg-white/[0.07] py-1 pl-1 pr-3 transition hover:bg-white/[0.13]"
              >
                <img src={`/api/v1/detections/${d.id}/crop`} alt="" className="h-6 w-6 rounded-full object-cover" />
                <span className="text-[11px]">{unnamed(d)}</span>
              </button>
            ))}
          </div>
        </div>
      )}

      <div className="space-y-2">
        <div className={SECTION}>{tr("标签", "Tags")}</div>
        {asset.tags.length > 0 && (
          <div className="flex flex-wrap gap-1.5">
            {asset.tags.map((t) => (
              <span key={t} className="inline-flex items-center gap-1 rounded-full bg-white/[0.07] px-2.5 py-0.5 text-[11px]">
                <Tag className="h-2.5 w-2.5 text-[#FFA563]" />
                {t}
                <button
                  onClick={() => onPatch({ tags: asset.tags.filter((x) => x !== t) })}
                  className="mora-mutate text-white/40 hover:text-white"
                  title={tr("移除标签", "Remove tag")}
                >
                  ×
                </button>
              </span>
            ))}
          </div>
        )}
        <input
          value={newTag}
          onChange={(e) => setNewTag(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && addTag()}
          placeholder={tr("输入标签后按回车…", "Add tag and press Enter…")}
          className={`mora-mutate ${FIELD} py-1.5`}
        />
      </div>

      {asset.ocr_text && (
        <div className="space-y-1.5">
          <div className={SECTION}>{tr("图中文字", "Text in photo")}</div>
          <div className="rounded-lg bg-white/[0.05] p-2.5 font-mono text-[11px] text-white/75">{asset.ocr_text}</div>
        </div>
      )}

      {albums.length > 0 && (
        <div className="mora-mutate space-y-1.5">
          <div className={SECTION}>{tr("加入相册", "Add to Album")}</div>
          <div className="flex gap-1.5">
            <select value={albumId} onChange={(e) => setAlbumId(e.target.value)} className={`${FIELD} flex-1 py-1.5 [&>option]:bg-[#14161D]`}>
              <option value="">{tr("选择相册…", "Choose album…")}</option>
              {albums.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.title}
                </option>
              ))}
            </select>
            <button
              disabled={!albumId}
              onClick={addToAlbum}
              className="rounded-lg bg-white/[0.1] px-3 font-medium text-white transition hover:bg-white/[0.18] disabled:opacity-35"
            >
              {tr("加入", "Add")}
            </button>
          </div>
        </div>
      )}

      <div className="space-y-2 border-t border-white/8 pt-4">
        <div className={SECTION}>{tr("详细信息", "Details")}</div>
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-[11px]">
          {rows.map(([k, v]) => (
            <div key={k} className="contents">
              <dt className="text-white/40">{k}</dt>
              <dd className="flex min-w-0 justify-end text-right text-white/85">{v}</dd>
            </div>
          ))}
        </dl>
      </div>
    </div>
  );
}
