import { ImgHTMLAttributes, RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";
import { AlertCircle, RotateCcw } from "lucide-react";
import { useI18n } from "./i18n";

/**
 * Keeps an overlay mounted briefly while closing so CSS exit animations play cleanly.
 */
export function usePresence(open: boolean, exitMs = 140): { mounted: boolean; state: "open" | "closed" } {
  const [mounted, setMounted] = useState(open);
  useEffect(() => {
    if (open) {
      setMounted(true);
      return;
    }
    const timer = window.setTimeout(() => setMounted(false), exitMs);
    return () => window.clearTimeout(timer);
  }, [open, exitMs]);
  return { mounted, state: open ? "open" : "closed" };
}

/**
 * Dismiss a popover/dropdown on outside pointerdown or Escape key.
 */
export function useDismiss(ref: RefObject<HTMLElement | null>, open: boolean, onClose: () => void) {
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: PointerEvent) => {
      // `[data-layer]`: a portaled sheet opened from inside the popover still belongs to it.
      if ((e.target as Element).closest?.("[data-layer]")) return;
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [ref, open, onClose]);
}

/**
 * Smoothly fades newly decoded images in while showing already-cached images immediately.
 */
export function FadeImage({ className = "", onLoad, ...props }: ImgHTMLAttributes<HTMLImageElement>) {
  const ref = useRef<HTMLImageElement | null>(null);
  const [loaded, setLoaded] = useState(false);

  useLayoutEffect(() => {
    const img = ref.current;
    if (img && img.complete && img.naturalWidth > 0) {
      setLoaded(true);
    } else {
      setLoaded(false);
    }
  }, [props.src]);

  return (
    <img
      ref={ref}
      {...props}
      onLoad={(e) => {
        setLoaded(true);
        onLoad?.(e);
      }}
      className={`${className} transition-opacity duration-200 ease-out ${loaded ? "opacity-100" : "opacity-0"}`}
    />
  );
}

type Pt = { x: number; y: number };
export type Zoom = { s: number; x: number; y: number };
const NO_ZOOM: Zoom = { s: 1, x: 0, y: 0 };

/**
 * Touch gestures for a photo stage: horizontal swipe (when not zoomed), double-tap 2× zoom,
 * two-finger pinch (1×–4×) and one-finger pan while zoomed. Mouse and pen input are left alone.
 * Spread `handlers` on the stage (with `touch-none`), put `bindTarget` (as ref) + `style` on the element that scales.
 */
export function useStageGestures({ enabled, onSwipe, resetKey }: { enabled: boolean; onSwipe: (dir: 1 | -1) => void; resetKey: unknown }) {
  const [zoom, setZoom] = useState<Zoom>(NO_ZOOM);
  const [dragging, setDragging] = useState(false);
  const zoomRef = useRef(zoom);
  zoomRef.current = zoom;
  const targetRef = useRef<HTMLElement | null>(null);
  const bindTarget = (el: HTMLElement | null) => {
    targetRef.current = el;
  };
  const pts = useRef(new Map<number, Pt>());
  const g = useRef<
    | { kind: "one"; id: number; start: Pt; from: Zoom; at: number; moved: boolean }
    | { kind: "pinch"; d0: number; m0: Pt; from: Zoom; c: Pt }
    | null
  >(null);
  const lastTap = useRef<{ at: number; p: Pt } | null>(null);
  /** When the last drag / pinch / double-tap ended, so the click the browser fires after it can be ignored. */
  const gestureEnd = useRef(0);

  useEffect(() => {
    setZoom(NO_ZOOM);
    pts.current.clear();
    g.current = null;
  }, [resetKey]);
  useEffect(() => {
    if (!enabled) setZoom(NO_ZOOM);
  }, [enabled]);

  /** Untransformed centre of the target: its rect centre minus the current pan. */
  const centre = (): Pt => {
    const r = targetRef.current?.getBoundingClientRect();
    if (!r) return { x: 0, y: 0 };
    return { x: r.left + r.width / 2 - zoomRef.current.x, y: r.top + r.height / 2 - zoomRef.current.y };
  };
  const clamp = (z: Zoom): Zoom => {
    const el = targetRef.current;
    const s = Math.min(4, Math.max(1, z.s));
    if (!el || s <= 1.001) return NO_ZOOM;
    const mx = (el.offsetWidth * (s - 1)) / 2;
    const my = (el.offsetHeight * (s - 1)) / 2;
    return { s, x: Math.max(-mx, Math.min(mx, z.x)), y: Math.max(-my, Math.min(my, z.y)) };
  };
  const startOne = (id: number, p: Pt, moved: boolean) => {
    g.current = { kind: "one", id, start: p, from: zoomRef.current, at: performance.now(), moved };
  };

  const handlers = {
    onPointerDown: (e: React.PointerEvent) => {
      if (!enabled || e.pointerType !== "touch") return;
      // Buttons on the stage (prev/next, layer strip, compare divider) keep their own taps.
      if ((e.target as HTMLElement).closest("button, a, input, select, [data-no-gesture]")) return;
      // Touch pointers are implicitly captured by their target, so moves keep bubbling here without explicit capture.
      pts.current.set(e.pointerId, { x: e.clientX, y: e.clientY });
      const list = [...pts.current.values()];
      if (list.length === 1) startOne(e.pointerId, list[0], false);
      else if (list.length === 2) {
        const [a, b] = list;
        g.current = {
          kind: "pinch",
          d0: Math.hypot(a.x - b.x, a.y - b.y) || 1,
          m0: { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 },
          from: zoomRef.current,
          c: centre(),
        };
        setDragging(true);
      }
    },
    onPointerMove: (e: React.PointerEvent) => {
      if (!pts.current.has(e.pointerId)) return;
      pts.current.set(e.pointerId, { x: e.clientX, y: e.clientY });
      const cur = g.current;
      if (!cur) return;
      if (cur.kind === "one" && cur.id === e.pointerId) {
        const dx = e.clientX - cur.start.x;
        const dy = e.clientY - cur.start.y;
        if (!cur.moved && Math.hypot(dx, dy) > 10) cur.moved = true;
        if (cur.moved && cur.from.s > 1) {
          setDragging(true);
          setZoom(clamp({ s: cur.from.s, x: cur.from.x + dx, y: cur.from.y + dy }));
        }
      } else if (cur.kind === "pinch") {
        const [a, b] = [...pts.current.values()];
        if (!b) return;
        const s = Math.min(4, Math.max(1, (cur.from.s * Math.hypot(a.x - b.x, a.y - b.y)) / cur.d0));
        const m = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
        // Keep the point that started under the fingers under the fingers.
        const qx = (cur.m0.x - cur.c.x - cur.from.x) / cur.from.s;
        const qy = (cur.m0.y - cur.c.y - cur.from.y) / cur.from.s;
        setZoom(clamp({ s, x: m.x - cur.c.x - s * qx, y: m.y - cur.c.y - s * qy }));
      }
    },
    onPointerUp: (e: React.PointerEvent) => {
      if (!pts.current.has(e.pointerId)) return;
      pts.current.delete(e.pointerId);
      const cur = g.current;
      const rest = [...pts.current.entries()];
      if (cur?.kind === "pinch") {
        gestureEnd.current = performance.now();
        if (rest.length === 1) startOne(rest[0][0], rest[0][1], true);
        else g.current = null;
        if (!rest.length) setDragging(false);
        return;
      }
      g.current = null;
      setDragging(false);
      if (!cur || cur.id !== e.pointerId) return;
      const dx = e.clientX - cur.start.x;
      const dy = e.clientY - cur.start.y;
      if (cur.moved) gestureEnd.current = performance.now();
      if (!cur.moved && performance.now() - cur.at < 300) {
        const p = { x: e.clientX, y: e.clientY };
        const prev = lastTap.current;
        if (prev && performance.now() - prev.at < 300 && Math.hypot(p.x - prev.p.x, p.y - prev.p.y) < 30) {
          lastTap.current = null;
          gestureEnd.current = performance.now();
          if (zoomRef.current.s > 1) setZoom(NO_ZOOM);
          else {
            const c = centre();
            setZoom(clamp({ s: 2, x: c.x - p.x, y: c.y - p.y }));
          }
        } else lastTap.current = { at: performance.now(), p };
      } else if (cur.moved && cur.from.s <= 1 && Math.abs(dx) > 50 && Math.abs(dx) > Math.abs(dy) * 1.2) {
        onSwipe(dx < 0 ? 1 : -1);
      }
    },
    onPointerCancel: (e: React.PointerEvent) => {
      pts.current.delete(e.pointerId);
      if (!pts.current.size) {
        g.current = null;
        setDragging(false);
      }
    },
  };

  /** Pair with a `transition-transform` class; the inline `transition: none` keeps fingers and pixels locked together. */
  const style: React.CSSProperties = {
    transform: zoom.s > 1 ? `translate3d(${zoom.x}px, ${zoom.y}px, 0) scale(${zoom.s})` : undefined,
    transition: dragging ? "none" : undefined,
  };

  /** True right after a gesture: use in `onClickCapture` to swallow the synthetic click that follows it. */
  const justGestured = () => performance.now() - gestureEnd.current < 350;

  return { zoomed: zoom.s > 1, handlers, bindTarget, style, justGestured };
}

/**
 * Touch long-press (350 ms, cancelled by a >10 px move). `bind(fn)` goes on the element;
 * `consume()` in its onClick returns true once when the press that just ended was a long-press.
 */
export function useLongPress(ms = 350) {
  const press = useRef<{ timer: number; x: number; y: number } | null>(null);
  const fired = useRef(false);
  const cancel = () => {
    if (press.current) window.clearTimeout(press.current.timer);
    press.current = null;
  };
  const bind = (onLongPress: () => void) => ({
    onPointerDown: (e: React.PointerEvent) => {
      if (e.pointerType !== "touch") return;
      fired.current = false;
      cancel();
      press.current = {
        x: e.clientX,
        y: e.clientY,
        timer: window.setTimeout(() => {
          press.current = null;
          fired.current = true;
          onLongPress();
          navigator.vibrate?.(10);
        }, ms),
      };
    },
    onPointerMove: (e: React.PointerEvent) => {
      const p = press.current;
      if (p && Math.hypot(e.clientX - p.x, e.clientY - p.y) > 10) cancel();
    },
    onPointerUp: cancel,
    onPointerCancel: cancel,
    onContextMenu: (e: React.MouseEvent) => {
      if (fired.current) e.preventDefault();
    },
  });
  const consume = () => {
    const f = fired.current;
    fired.current = false;
    return f;
  };
  return { bind, consume };
}

/** Calm inline failure state with a Retry button — never an empty library pretending all is well. */
export function ErrorBanner({ message, onRetry, retrying = false, className = "" }: { message: string; onRetry: () => void; retrying?: boolean; className?: string }) {
  const { tr } = useI18n();
  return (
    <div role="alert" className={`flex items-center gap-3 rounded-xl border border-danger/25 bg-danger/5 px-4 py-3 text-xs text-ink ${className}`}>
      <AlertCircle className="h-4 w-4 shrink-0 text-danger" />
      <div className="min-w-0 flex-1">
        <div className="font-medium">{tr("加载失败", "Couldn't load")}</div>
        <div className="truncate text-ink-3">{message}</div>
      </div>
      <button
        disabled={retrying}
        onClick={onRetry}
        className="inline-flex shrink-0 items-center gap-1.5 rounded-lg border border-hairline bg-surface px-3 py-1.5 font-medium text-ink transition hover:bg-hover active:scale-[0.98] disabled:opacity-50"
      >
        <RotateCcw className={`h-3.5 w-3.5 ${retrying ? "animate-spin" : ""}`} />
        {tr("重试", "Retry")}
      </button>
    </div>
  );
}
