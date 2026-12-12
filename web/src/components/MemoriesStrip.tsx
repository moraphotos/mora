import { useEffect, useState } from "react";
import { Play, X } from "lucide-react";
import { api, formatPlace, media } from "../api";
import { useI18n } from "../i18n";
import type { MemoriesResponse } from "../types";
import type { PlaySlides } from "./SlideshowModal";

function localDate() {
  const now = new Date();
  return [now.getFullYear(), String(now.getMonth() + 1).padStart(2, "0"), String(now.getDate()).padStart(2, "0")].join("-");
}

export function MemoriesStrip({ onOpen, onPlay }: { onOpen: (ids: string[], index: number) => void; onPlay: PlaySlides }) {
  const { lang, locale, tr } = useI18n();
  const [date, setDate] = useState(localDate);
  const [data, setData] = useState<MemoriesResponse>();
  const key = `mora.memories.dismissed.${date}`;

  useEffect(() => {
    const update = () => setDate(localDate());
    const now = new Date();
    const midnight = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
    const timer = window.setTimeout(update, midnight.getTime() - now.getTime() + 100);
    document.addEventListener("visibilitychange", update);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", update);
    };
  }, [date]);

  useEffect(() => {
    try { if (localStorage.getItem(key)) return; } catch { /* Private browsing. */ }
    const controller = new AbortController();
    api<MemoriesResponse>(`/memories/on-this-day?date=${date}&window_days=3`, { signal: controller.signal })
      .then(result => { if (!controller.signal.aborted) setData(result); })
      .catch(() => {});
    return () => controller.abort();
  }, [key, date]);

  const groups = data?.date === date ? data.groups.filter(group => group.items.length) : [];
  if (!groups.length) return null;

  return (
    <section>
      <div className="mb-1 flex items-center justify-between">
        <h2 className="text-sm font-medium text-ink">{tr("往年今日", "On This Day")}</h2>
        <button className="rounded-full p-2 text-xs text-ink-2 hover:bg-hover" title={tr("今天不再显示", "Dismiss for today")}
          onClick={() => {
            setData(undefined);
            try { localStorage.setItem(key, "1"); } catch { /* Hide for this visit. */ }
          }}><X size={15} /></button>
      </div>
      <div className="mora-scroll flex gap-3 overflow-x-auto p-1">
        {groups.map(group => {
          const ids = group.items.map(item => item.id);
          const ago = group.years_ago;
          const title = tr(`${ago} 年前 · ${group.year}`, `${ago} ${ago === 1 ? "year" : "years"} ago · ${group.year}`);
          const subtitle = (lang === "zh" ? group.subtitle_zh || group.subtitle_en : group.subtitle_en || group.subtitle_zh)
            || formatPlace(group.items[0], lang);
          return (
            <div key={group.year} className="relative aspect-[16/10] w-[70vw] max-w-[264px] shrink-0">
              <button className="absolute inset-0 overflow-hidden rounded-xl bg-darkroom-bg text-left text-white" onClick={() => onOpen(ids, 0)}>
                <img src={media.thumb(group.cover_asset_id)} alt="" className="h-full w-full object-cover" />
                <span className="absolute inset-0 flex flex-col justify-end bg-gradient-to-t from-black/85 via-black/25 to-transparent p-3 pr-14">
                  <span className="text-sm font-semibold">{title}</span>
                  {subtitle && <span className="mt-0.5 truncate text-xs text-white/90">{subtitle}</span>}
                  <span className="mt-1 text-[11px] text-white/80">{tr(`${group.total_count} 张`, `${group.total_count.toLocaleString(locale)} ${group.total_count === 1 ? "photo" : "photos"}`)}</span>
                </span>
              </button>
              <button className="absolute bottom-2 right-2 rounded-full bg-black/40 p-3 text-xs text-white backdrop-blur transition hover:bg-black/70"
                title={tr("播放幻灯片", "Slideshow")} aria-label={tr(`播放幻灯片，${title}`, `Slideshow, ${title}`)} onClick={() => onPlay(ids)}>
                <Play size={16} fill="currentColor" />
              </button>
            </div>
          );
        })}
      </div>
    </section>
  );
}
