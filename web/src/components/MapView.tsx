import { useEffect, useRef, useState } from "react";
import L from "leaflet";
import { MapPin } from "lucide-react";
import { Asset, formatCamera } from "../types";
import { useI18n } from "../i18n";

interface MapViewProps {
  onOpenAsset: (asset: Asset, list: Asset[]) => void;
}

export function MapView({ onOpenAsset }: MapViewProps) {
  const { tr, locale } = useI18n();
  const [geoAssets, setGeoAssets] = useState<Asset[]>([]);
  const [selectedAsset, setSelectedAsset] = useState<Asset | null>(null);
  const mapElRef = useRef<HTMLDivElement | null>(null);
  const mapRef = useRef<L.Map | null>(null);

  useEffect(() => {
    fetch("/api/v1/timeline?geotagged=true")
      .then((r) => r.json())
      .then(setGeoAssets)
      .catch(() => setGeoAssets([]));
  }, []);

  useEffect(() => {
    if (!mapElRef.current) return;
    if (!mapRef.current) {
      mapRef.current = L.map(mapElRef.current, {
        center: [35.6762, 139.6503],
        zoom: 3,
        scrollWheelZoom: true,
      });
      L.tileLayer(
        "https://server.arcgisonline.com/ArcGIS/rest/services/World_Street_Map/MapServer/tile/{z}/{y}/{x}",
        {
          attribution: "&copy; Esri &copy; OpenStreetMap",
          maxZoom: 18,
        }
      ).addTo(mapRef.current);
    }

    const map = mapRef.current;
    const markersLayer = L.layerGroup().addTo(map);
    const bounds: [number, number][] = [];

    for (const asset of geoAssets) {
      if (asset.latitude === null || asset.longitude === null) continue;
      bounds.push([asset.latitude, asset.longitude]);
      const icon = L.divIcon({
        className: "mora-map-pin",
        html: `<div style="width:48px;height:48px;border-radius:12px;overflow:hidden;border:2.5px solid #ffffff;box-shadow:0 6px 18px rgba(15,18,35,0.35);background:#171826;">
                 <img src="/api/v1/assets/${asset.id}/thumb?size=480" style="width:100%;height:100%;object-fit:cover;display:block;" />
               </div>`,
        iconSize: [48, 48],
        iconAnchor: [24, 24],
      });
      const marker = L.marker([asset.latitude, asset.longitude], { icon }).addTo(markersLayer);
      marker.on("click", () => {
        setSelectedAsset(asset);
      });
    }

    if (bounds.length > 0) {
      map.fitBounds(bounds, { padding: [50, 50], maxZoom: 12 });
    }

    return () => {
      markersLayer.remove();
    };
  }, [geoAssets]);

  useEffect(() => {
    return () => {
      if (mapRef.current) {
        mapRef.current.remove();
        mapRef.current = null;
      }
    };
  }, []);

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-end justify-between gap-2">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-ink">{tr("地点与世界地图", "Places & World Map")}</h1>
          <p className="mt-0.5 text-xs text-ink-3">
            {tr(
              `${geoAssets.length.toLocaleString(locale)} 张带定位的照片，按 EXIF GPS 坐标自动标在地图上。`,
              `${geoAssets.length.toLocaleString(locale)} geotagged photos plotted automatically from EXIF GPS coordinates.`,
            )}
          </p>
        </div>
      </div>

      <div className="relative overflow-hidden rounded-3xl border border-hairline bg-surface shadow-xs">
        <div ref={mapElRef} className="h-[580px] w-full" />

        {selectedAsset && (
          <div className="absolute bottom-4 left-4 z-[400] flex w-80 items-center gap-3 rounded-2xl border border-hairline bg-surface/95 p-3 text-ink shadow-xl backdrop-blur">
            <img
              src={`/api/v1/assets/${selectedAsset.id}/thumb?size=480`}
              alt={selectedAsset.rel_path}
              className="h-16 w-20 shrink-0 rounded-xl object-cover"
            />
            <div className="min-w-0 flex-1 text-xs">
              <div className="truncate font-semibold text-ink">
                {selectedAsset.rel_path.split("/").pop()}
              </div>
              <div className="mt-0.5 flex items-center gap-1 text-[11px] text-ink-3">
                <MapPin className="h-3 w-3 text-danger" />
                {selectedAsset.latitude?.toFixed(4)}, {selectedAsset.longitude?.toFixed(4)}
              </div>
              <div className="mt-0.5 text-[10px] text-ink-3">
                {formatCamera(selectedAsset)}
              </div>
              <button
                onClick={() => onOpenAsset(selectedAsset, geoAssets)}
                className="mt-1.5 rounded-lg bg-accent px-2.5 py-1 text-[11px] font-medium text-white transition hover:opacity-90"
              >
                {tr("在暗房中打开 →", "Open in Darkroom →")}
              </button>
            </div>
          </div>
        )}
      </div>

      {geoAssets.length > 0 && (
        <div className="flex gap-2.5 overflow-x-auto pb-2">
          {geoAssets.map((a) => (
            <button
              key={a.id}
              onClick={() => {
                setSelectedAsset(a);
                if (mapRef.current && a.latitude !== null && a.longitude !== null) {
                  mapRef.current.flyTo([a.latitude, a.longitude], 11, { duration: 0.8 });
                }
              }}
              className="flex shrink-0 items-center gap-2 rounded-xl border border-hairline bg-surface p-1.5 pr-3 text-left text-xs text-ink transition hover:border-accent/40"
            >
              <img
                src={`/api/v1/assets/${a.id}/thumb?size=480`}
                alt={a.rel_path}
                className="h-9 w-9 rounded-lg object-cover"
              />
              <div>
                <div className="max-w-[130px] truncate font-medium">
                  {a.rel_path.split("/")[0]}
                </div>
                <div className="text-[10px] text-ink-3">
                  {a.latitude?.toFixed(2)}, {a.longitude?.toFixed(2)}
                </div>
              </div>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
