import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, Maximize, Minimize, Pause, Play, X } from "lucide-react";
import { formatPlace, media } from "../api";
import { fetchAssetCached, prefetchImage } from "../cache";
import { useI18n } from "../i18n";
import type { Asset } from "../types";
import { usePresence } from "../ui";

export type Slideshow = { ids: string[]; index: number };
export type PlaySlides = (ids: string[], index?: number) => void;

export function SlideshowModal({ show, onClose }: { show: Slideshow | null; onClose: () => void }) {
  const { mounted, state } = usePresence(!!show);
  const last = useRef(show);
  if (show) last.current = show;
  return mounted && last.current ? <Player show={last.current} state={state} onClose={onClose} /> : null;
}

function Player({ show, state, onClose }: { show: Slideshow; state: string; onClose: () => void }) {
  const { lang, locale, tr } = useI18n();
  const dialog = useRef<HTMLDialogElement>(null);
  const stage = useRef<HTMLDivElement>(null);
  const hideTimer = useRef<number>(0);
  const [controls, setControls] = useState(true);
  const [fullscreen, setFullscreen] = useState(false);
  const [playing, setPlaying] = useState(true);
  const [seconds, setSeconds] = useState(6);
  const [position, setPosition] = useState({ index: show.index, sequence: 0 });
  const { index } = position;
  const [asset, setAsset] = useState<Asset>();
  const { ids } = show;
  const id = ids[index];
  const [displayed, setDisplayed] = useState(position);
  const [previous, setPrevious] = useState<typeof position>();
  const move = useCallback((step: number) => {
    if (ids.length > 1) setPosition(({ index, sequence }) => ({
      index: (index + step + ids.length) % ids.length,
      sequence: sequence + 1,
    }));
  }, [ids]);
  const wake = useCallback(() => {
    setControls(true);
    window.clearTimeout(hideTimer.current);
    hideTimer.current = window.setTimeout(() => setControls(false), 2500);
  }, []);

  useLayoutEffect(() => {
    const modal = dialog.current!;
    const screen = stage.current;
    modal.showModal();
    screen?.focus({ preventScroll: true });
    wake();
    const changed = () => setFullscreen(document.fullscreenElement === screen);
    document.addEventListener("fullscreenchange", changed);
    return () => {
      document.removeEventListener("fullscreenchange", changed);
      window.clearTimeout(hideTimer.current);
      if (document.fullscreenElement === screen) document.exitFullscreen().catch(() => {});
      modal.close();
    };
  }, [wake]);

  async function toggleFullscreen() {
    try {
      if (document.fullscreenElement === stage.current) await document.exitFullscreen();
      else await stage.current?.requestFullscreen?.();
    } catch {
      // The modal still fills the viewport when fullscreen is denied.
    }
  }

  useEffect(() => {
    if (!playing || ids.length < 2) return;
    const timer = window.setTimeout(() => move(1), seconds * 1000);
    return () => window.clearTimeout(timer);
  }, [index, seconds, playing, move, ids.length]);

  useEffect(() => {
    let active = true;
    fetchAssetCached(id).then(a => { if (active) setAsset(a); }).catch(() => {});
    for (let n = 1; n <= 2 && n < ids.length; n++) {
      prefetchImage(media.thumb(ids[(index + n) % ids.length], 1440));
    }
    return () => { active = false; };
  }, [id, ids, index]);

  // Keep the last visible frame underneath until the incoming preview decodes.
  const frames = displayed === position ? (previous ? [previous, position] : [position]) : [displayed, position];
  const current = asset?.id === id ? asset : undefined;
  const date = current?.taken_at ?? current?.created_at;
  const caption = [current?.caption, current && formatPlace(current, lang), date && new Date(date).toLocaleDateString(locale)]
    .filter(Boolean).join(" · ");
  const button = "rounded-full p-2.5 text-xs text-white/90 transition hover:bg-white/15 focus-visible:outline-white";
  const playLabel = playing ? tr("暂停", "Pause") : tr("播放", "Play");
  const fullLabel = fullscreen ? tr("退出全屏", "Exit fullscreen") : tr("全屏", "Fullscreen");

  return (
    <dialog
      ref={dialog}
      data-state={state}
      aria-modal="true"
      data-layer
      aria-label={tr("幻灯片放映", "Slideshow")}
      className="mora-backdrop fixed inset-0 m-0 h-dvh max-h-none w-full max-w-none overflow-hidden bg-black p-0 text-white backdrop:bg-black"
      onCancel={e => { e.preventDefault(); onClose(); }}
      onKeyDown={e => {
        e.stopPropagation();
        wake();
        if (e.key === "Escape") onClose();
        else if (e.key === " ") setPlaying(p => !p);
        else if (e.key === "ArrowLeft") move(-1);
        else if (e.key === "ArrowRight") move(1);
        else if (!e.metaKey && !e.ctrlKey && e.key.toLowerCase() === "f") void toggleFullscreen();
        else return;
        e.preventDefault();
      }}
    >
      <div ref={stage} tabIndex={-1} className="relative h-full w-full overflow-hidden bg-black outline-none" onPointerMove={wake} onPointerDown={wake}>
        {frames.map(frame => (
          <Slide key={frame.sequence} id={ids[frame.index]} playing={playing} seconds={seconds}
            onReady={frame === position && position !== displayed ? () => {
              setPrevious(displayed);
              setDisplayed(position);
            } : undefined} />
        ))}
        <div className={`mora-slide-controls absolute inset-x-0 bottom-0 flex flex-col items-center gap-3 bg-gradient-to-t from-black/75 to-transparent pt-14 transition-opacity duration-300 has-[:focus-visible]:opacity-100 ${controls ? "" : "pointer-events-none opacity-0"}`}
          onFocus={wake}>
          {caption && <p className="max-w-[90%] truncate text-xs text-white/90">{caption}</p>}
          <div className="flex items-center rounded-full border border-white/15 bg-black/70 px-1 py-1 text-xs backdrop-blur-lg sm:gap-1 sm:px-2">
            <button className={button} title={tr("上一张", "Previous")} onClick={() => move(-1)}><ChevronLeft size={18} /></button>
            <button className={button} title={playLabel} aria-label={playLabel} onClick={() => setPlaying(p => !p)}>
              {playing ? <Pause size={18} /> : <Play size={18} />}
            </button>
            <button className={button} title={tr("下一张", "Next")} onClick={() => move(1)}><ChevronRight size={18} /></button>
            <button className={`${button} min-w-11 tabular-nums`} title={tr("切换间隔", "Change interval")}
              aria-label={tr(`切换间隔，当前 ${seconds} 秒`, `Change interval, currently ${seconds} seconds`)}
              onClick={() => setSeconds(s => s === 4 ? 6 : s === 6 ? 10 : 4)}>{seconds}s</button>
            {document.fullscreenEnabled && (
              <button className={button} title={fullLabel} onClick={toggleFullscreen}>
                {fullscreen ? <Minimize size={17} /> : <Maximize size={17} />}
              </button>
            )}
            <button className={button} title={tr("退出放映", "Exit slideshow")} onClick={onClose}><X size={18} /></button>
          </div>
        </div>
      </div>
    </dialog>
  );
}

function Slide({ id, playing, seconds, onReady }: { id: string; playing: boolean; seconds: number; onReady?: () => void }) {
  const [ready, setReady] = useState(false);
  const [sharp, setSharp] = useState(false);
  const errors = useRef(0);
  const [unavailable, setUnavailable] = useState(false);
  const { tr } = useI18n();
  const loaded = () => {
    if (!ready) onReady?.();
    setReady(true);
  };
  function failed() {
    if (++errors.current === 2) {
      setUnavailable(true);
      loaded();
    }
  }
  return (
    <div className={`absolute inset-0 bg-black transition-opacity duration-700 ${ready ? "opacity-100" : "opacity-0"}`}>
      <div className="mora-slide-frame absolute inset-0" style={{ animationDuration: `${seconds + 1}s`, animationPlayState: playing ? "running" : "paused" }}>
        <img alt="" src={media.thumb(id, 480)} onLoad={loaded} onError={failed}
          className="absolute inset-0 h-full w-full object-contain" />
        <img alt="" src={media.thumb(id, 1440)} onLoad={() => { setSharp(true); loaded(); }}
          onError={failed} className={`absolute inset-0 h-full w-full object-contain transition-opacity duration-300 ${sharp ? "opacity-100" : "opacity-0"}`} />
        {unavailable && !sharp && <p className="absolute inset-0 grid place-items-center text-sm text-white/70">{tr("无法载入预览", "Preview unavailable")}</p>}
      </div>
    </div>
  );
}
