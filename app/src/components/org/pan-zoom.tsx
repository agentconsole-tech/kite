// A pan-and-zoom viewport for a drawing of known size: the Map and agent-built
// maps. It replaced Excalidraw's read-only canvas. The content (an <img> of a
// Rust-drawn SVG, or the Map's own <svg>) is placed at its natural size and
// moved with one CSS transform, so nothing re-renders while you pan.
// On open and on "Fit" it shows the whole drawing, never zoomed past 100%.
// Drag to pan; wheel to scroll; ⌘/Ctrl + wheel or pinch to zoom at the pointer.
// A Rust-drawn picture uses light-theme colours, so in dark mode it is
// inverted the way Excalidraw's dark theme was (`invertInDark`); the Map draws
// with theme colours itself and turns that off.

import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { Maximize2, Minus, Plus } from 'lucide-react';
import { useAppStore } from '../../stores/app-store';

const MIN_ZOOM = 0.1;
const MAX_ZOOM = 4;
/** Space kept around the drawing when fitting, in screen px. */
const FIT_MARGIN = 24;

/** Where the content's top-left sits on screen and how much it's scaled. */
interface View {
  x: number;
  y: number;
  zoom: number;
}

/** The drawing's light-colour inversion for dark mode (Excalidraw's own filter). */
export const DARK_DRAWING_FILTER = 'invert(93%) hue-rotate(180deg)';

/**
 * A pannable, zoomable box around `children`, which must be drawn at
 * `width` × `height` px. `resetKey` refits when it changes (a new drawing).
 * Clicks on the content still reach it: a press only becomes a pan once it moves.
 */
export function PanZoom({
  width,
  height,
  resetKey,
  invertInDark = true,
  children,
}: {
  width: number;
  height: number;
  resetKey?: string | number;
  /** Invert a light-colour picture in dark mode (default); off for theme-aware content. */
  invertInDark?: boolean;
  children: ReactNode;
}) {
  const dark = useAppStore((s) => s.theme) !== 'light' && invertInDark;
  const box = useRef<HTMLDivElement>(null);
  const [view, setView] = useState<View>({ x: 0, y: 0, zoom: 1 });
  const drag = useRef<{ x: number; y: number; vx: number; vy: number; moved: boolean } | null>(null);
  /** The last press panned, so the click it ends is swallowed. */
  const panned = useRef(false);

  const fit = useCallback(() => {
    const el = box.current;
    if (!el || width <= 0 || height <= 0) return;
    const { clientWidth: w, clientHeight: h } = el;
    const zoom = Math.min(1, (w - FIT_MARGIN * 2) / width, (h - FIT_MARGIN * 2) / height);
    const z = Math.max(MIN_ZOOM, zoom);
    setView({ zoom: z, x: (w - width * z) / 2, y: Math.max(FIT_MARGIN, (h - height * z) / 2) });
  }, [width, height]);

  // Fit on open and for a new drawing; a resize of the pane keeps the user's view.
  useEffect(fit, [fit, resetKey]);

  const zoomAt = useCallback((factor: number, cx: number, cy: number) => {
    setView((v) => {
      const zoom = Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, v.zoom * factor));
      const k = zoom / v.zoom;
      return { zoom, x: cx - (cx - v.x) * k, y: cy - (cy - v.y) * k };
    });
  }, []);

  // Wheel is attached natively: React's onWheel is passive, so it can't stop page zoom.
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      if (e.ctrlKey || e.metaKey) {
        const r = el.getBoundingClientRect();
        zoomAt(Math.exp(-e.deltaY * 0.01), e.clientX - r.left, e.clientY - r.top);
      } else {
        setView((v) => ({ ...v, x: v.x - e.deltaX, y: v.y - e.deltaY }));
      }
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [zoomAt]);

  const center = (factor: number) => {
    const el = box.current;
    if (el) zoomAt(factor, el.clientWidth / 2, el.clientHeight / 2);
  };

  return (
    <div
      ref={box}
      className={`relative h-full w-full overflow-hidden select-none cursor-grab active:cursor-grabbing ${invertInDark ? 'bg-white' : 'bg-background'}`}
      style={dark ? { filter: DARK_DRAWING_FILTER } : undefined}
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        panned.current = false;
        drag.current = { x: e.clientX, y: e.clientY, vx: view.x, vy: view.y, moved: false };
      }}
      onPointerMove={(e) => {
        const d = drag.current;
        if (!d) return;
        const dx = e.clientX - d.x;
        const dy = e.clientY - d.y;
        if (!d.moved && Math.hypot(dx, dy) < 4) return;
        if (!d.moved) {
          d.moved = true;
          (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
        }
        setView((v) => ({ ...v, x: d.vx + dx, y: d.vy + dy }));
      }}
      onPointerUp={() => {
        panned.current = drag.current?.moved ?? false;
        drag.current = null;
      }}
      onClickCapture={(e) => {
        // The click that ends a pan must not open whatever is under the pointer.
        if (panned.current) e.stopPropagation();
      }}
    >
      <div
        style={{ position: 'absolute', left: 0, top: 0, width, height, transform: `translate(${view.x}px, ${view.y}px) scale(${view.zoom})`, transformOrigin: '0 0' }}
      >
        {children}
      </div>
      <div
        className="absolute bottom-3 right-3 flex items-center gap-0.5 rounded-lg border border-border bg-card p-0.5 shadow-sm"
        // Controls are UI, not drawing: undo the dark-mode inversion for them.
        style={dark ? { filter: DARK_DRAWING_FILTER } : undefined}
        onPointerDown={(e) => e.stopPropagation()}
      >
        <button className="rounded p-1.5 text-muted-foreground hover:bg-accent/10 hover:text-foreground" aria-label="Zoom out" onClick={() => center(1 / 1.25)}>
          <Minus size={13} />
        </button>
        <span className="w-10 text-center text-[11px] tabular-nums text-muted-foreground">{Math.round(view.zoom * 100)}%</span>
        <button className="rounded p-1.5 text-muted-foreground hover:bg-accent/10 hover:text-foreground" aria-label="Zoom in" onClick={() => center(1.25)}>
          <Plus size={13} />
        </button>
        <button className="rounded p-1.5 text-muted-foreground hover:bg-accent/10 hover:text-foreground" aria-label="Fit to view" onClick={fit}>
          <Maximize2 size={13} />
        </button>
      </div>
    </div>
  );
}

/** An SVG string as a `data:` URL for an `<img>`. */
export function svgDataUrl(svg: string): string {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}
