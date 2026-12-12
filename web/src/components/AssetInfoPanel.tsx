import { useEffect, useState } from "react";
import { Copy, Images, MapPin, Pencil, Star, Tag } from "lucide-react";
import { Album, Asset, AssetDetection, formatCamera } from "../types";
import { api, formatBytes, formatPlace } from "../api";
import { useI18n } from "../i18n";

interface Props {
  asset: Asset;
  albums: Album[];
  onPatch: (patch: Record<string, unknown>, message?: string) => Promise<void>;
  onJumpToPlace: (place: string) => void;
  onJumpToEntity: (entityId: string) => void;
  onJumpToAlbum?: (albumId: string) => void;
  onToast: (msg: string) => void;
  /** Bumped when a face/pet box is reassigned in the photo overlay. */
  detectionsKey?: number;
}

const SECTION = "text-xs font-medium text-white/60";
const FIELD = "w-full rounded-lg border border-white/10 bg-white/[0.05] px-3 py-2 text-xs text-white placeholder-white/35 outline-none focus:border-white/25";

function toLocalDatetimeInput(iso: string | null): string {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** Photo details inside the lightbox's dark drawer. */
export function AssetInfoPanel({ asset, albums, onPatch, onJumpToPlace, onJumpToEntity, onJumpToAlbum, onToast, detectionsKey }: Props) {
  const { tr, locale, lang } = useI18n();
  const place = formatPlace(asset, lang);
  const [caption, setCaption] = useState(asset.caption);
  const [newTag, setNewTag] = useState("");
  const [albumId, setAlbumId] = useState("");
  const [detections, setDetections] = useState<AssetDetection[]>([]);
  const [assetAlbums, setAssetAlbums] = useState<Album[]>([]);
  const [editingTime, setEditingTime] = useState(false);
  const [timeText, setTimeText] = useState("");
  const [editingGps, setEditingGps] = useState(false);
  const [latText, setLatText] = useState("");
  const [lngText, setLngText] = useState("");

  useEffect(() => {
    setCaption(asset.caption);
    setEditingTime(false);
    setTimeText(toLocalDatetimeInput(asset.taken_at));
    setEditingGps(false);
    setLatText(asset.latitude !== null ? String(asset.latitude) : "");
    setLngText(asset.longitude !== null ? String(asset.longitude) : "");
    api<AssetDetection[]>(`/assets/${asset.id}/detections`).then(setDetections).catch(() => setDetections([]));
    api<Album[]>(`/assets/${asset.id}/albums`).then(setAssetAlbums).catch(() => setAssetAlbums([]));
  }, [asset.id, asset.caption, asset.taken_at, asset.latitude, asset.longitude, detectionsKey]);

  async function saveTakenAt() {
    if (!timeText.trim()) {
      await onPatch({ taken_at: null }, tr("已清除拍摄时间", "Cleared capture time"));
      setEditingTime(false);
      return;
    }
    const d = new Date(timeText);
    if (Number.isNaN(d.getTime())) {
      onToast(tr("请输入有效的拍摄时间", "Enter a valid capture time"));
      return;
    }
    await onPatch({ taken_at: d.toISOString() }, tr("已更新拍摄时间", "Updated capture time"));
    setEditingTime(false);
  }

  function handleLatChange(val: string) {
    // Allow pasting "lat, lng" (or Chinese comma / space separated pair) directly into the first box.
    const parts = val.split(/[,，\s]+/).filter(Boolean);
    if (parts.length === 2 && Number.isFinite(Number(parts[0])) && Number.isFinite(Number(parts[1]))) {
      setLatText(parts[0]);
      setLngText(parts[1]);
      return;
    }
    setLatText(val);
  }

  async function saveGps() {
    const lat = Number(latText.trim());
    const lng = Number(lngText.trim());
    if (!Number.isFinite(lat) || !Number.isFinite(lng) || lat < -90 || lat > 90 || lng < -180 || lng > 180) {
      onToast(tr("请输入有效的经纬度（纬度 -90~90，经度 -180~180）", "Enter valid coordinates (lat -90..90, lng -180..180)"));
      return;
    }
    await onPatch({ latitude: lat, longitude: lng }, tr("已更新拍摄位置", "Updated location"));
    setEditingGps(false);
  }

  async function clearGps() {
    await onPatch({ latitude: null, longitude: null }, tr("已清除拍摄位置", "Cleared location"));
    setLatText("");
    setLngText("");
    setEditingGps(false);
  }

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
      onToast(tr(`已加入“${title}”`, `Added to “${title}”`));
      api<Album[]>(`/assets/${asset.id}/albums`).then(setAssetAlbums).catch(() => {});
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
    [
      tr("拍摄时间", "Taken"),
      editingTime ? (
        <div className="flex flex-col items-end gap-1.5">
          <input
            type="datetime-local"
            value={timeText}
            onChange={(e) => setTimeText(e.target.value)}
            className="rounded-lg border border-white/15 bg-white/[0.06] px-2 py-1 text-[11px] text-white outline-none focus:border-white/35 [color-scheme:dark]"
          />
          <div className="flex gap-1">
            <button onClick={() => setEditingTime(false)} className="rounded-lg px-2 py-0.5 text-xs text-white/55 hover:text-white">
              {tr("取消", "Cancel")}
            </button>
            <button onClick={saveTakenAt} className="rounded-lg bg-white/15 px-2 py-0.5 text-xs font-medium text-white hover:bg-white/25">
              {tr("保存", "Save")}
            </button>
          </div>
        </div>
      ) : (
        <span className="inline-flex items-center gap-1.5">
          <span>{asset.taken_at ? new Date(asset.taken_at).toLocaleString(locale) : "—"}</span>
          <button
            onClick={() => {
              setTimeText(toLocalDatetimeInput(asset.taken_at));
              setEditingTime(true);
            }}
            title={tr("编辑拍摄时间", "Edit capture time")}
            className="mora-mutate rounded-lg p-0.5 text-white/40 transition hover:bg-white/10 hover:text-white"
          >
            <Pencil className="h-3 w-3" />
          </button>
        </span>
      ),
    ],
    [
      tr("位置", "Location"),
      editingGps ? (
        <div className="flex flex-col items-end gap-1.5">
          <div className="flex gap-1">
            <input
              value={latText}
              onChange={(e) => handleLatChange(e.target.value)}
              placeholder={tr("纬度或 lat, lng", "Lat or lat, lng")}
              className="w-24 rounded-lg border border-white/15 bg-white/[0.06] px-1.5 py-0.5 text-right text-[11px] text-white outline-none focus:border-white/35"
            />
            <input
              value={lngText}
              onChange={(e) => setLngText(e.target.value)}
              placeholder={tr("经度", "Lng")}
              className="w-20 rounded-lg border border-white/15 bg-white/[0.06] px-1.5 py-0.5 text-right text-[11px] text-white outline-none focus:border-white/35"
            />
          </div>
          <div className="flex gap-1">
            {asset.latitude !== null && (
              <button onClick={clearGps} className="rounded-lg px-2 py-0.5 text-xs text-darkroom-danger/85 hover:bg-white/10 hover:text-darkroom-danger">
                {tr("清除", "Clear")}
              </button>
            )}
            <button onClick={() => setEditingGps(false)} className="rounded-lg px-2 py-0.5 text-xs text-white/55 hover:text-white">
              {tr("取消", "Cancel")}
            </button>
            <button onClick={saveGps} className="rounded-lg bg-white/15 px-2 py-0.5 text-xs font-medium text-white hover:bg-white/25">
              {tr("保存", "Save")}
            </button>
          </div>
        </div>
      ) : (
        <span className="inline-flex min-w-0 flex-col items-end gap-1">
          {place && (
            <button className="text-right text-xs font-medium text-darkroom-warm-soft hover:underline"
              title={tr("在探索中搜索此地点", "Search for this place in Explore")} onClick={() => onJumpToPlace(place)}>
              {place}
            </button>
          )}
          <span className="inline-flex items-center gap-1.5">
            {asset.latitude !== null && asset.longitude !== null ? (
              <span className="inline-flex items-center gap-1 tabular-nums">
                <MapPin className="h-3 w-3 text-darkroom-warm" />
                {asset.latitude.toFixed(4)}, {asset.longitude.toFixed(4)}
              </span>
            ) : (
              "—"
            )}
            <button
              onClick={() => setEditingGps(true)}
              title={tr("编辑位置", "Edit location")}
              className="mora-mutate rounded-lg p-0.5 text-white/40 transition hover:bg-white/10 hover:text-white"
            >
              <Pencil className="h-3 w-3" />
            </button>
          </span>
        </span>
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
              className="rounded-lg p-0.5 text-darkroom-warm transition-opacity hover:opacity-85"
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
                <Tag className="h-2.5 w-2.5 text-darkroom-warm" />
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
          <div className="flex items-center justify-between">
            <div className={SECTION}>{tr("图中文字", "Text in photo")}</div>
            <button
              onClick={() =>
                navigator.clipboard
                  ?.writeText(asset.ocr_text)
                  .then(() => onToast(tr("已复制图中文字", "Copied text from photo")))
                  .catch(() => {})
              }
              className="inline-flex items-center gap-1 rounded-lg px-1.5 py-0.5 text-[11px] text-white/55 transition hover:bg-white/10 hover:text-white"
            >
              <Copy className="h-3 w-3" />
              {tr("复制", "Copy")}
            </button>
          </div>
          <div className="select-text whitespace-pre-wrap rounded-lg bg-white/[0.05] p-2.5 text-xs leading-relaxed text-white/80">
            {asset.ocr_text}
          </div>
        </div>
      )}

      {assetAlbums.length > 0 && (
        <div className="space-y-2">
          <div className={SECTION}>{tr("所属相册", "In Albums")}</div>
          <div className="flex flex-wrap gap-1.5">
            {assetAlbums.map((alb) => (
              <button
                key={alb.id}
                onClick={() => onJumpToAlbum?.(alb.id)}
                className="inline-flex items-center gap-1.5 rounded-full bg-white/[0.07] px-2.5 py-1 text-[11px] text-white/90 transition hover:bg-white/[0.15]"
              >
                <Images className="h-3 w-3 text-darkroom-warm" />
                <span className="max-w-[180px] truncate">{alb.title}</span>
              </button>
            ))}
          </div>
        </div>
      )}

      {albums.length > 0 && (
        <div className="mora-mutate space-y-1.5">
          <div className={SECTION}>{tr("加入相册", "Add to Album")}</div>
          <div className="flex gap-1.5">
            <select value={albumId} onChange={(e) => setAlbumId(e.target.value)} className={`${FIELD} flex-1 py-1.5 [&>option]:bg-darkroom-panel`}>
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
