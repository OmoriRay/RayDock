import { useLayoutEffect, useEffectEvent, useRef } from "react";
import type { RefObject } from "react";
import { baseSlots, dockHoverBounds, waveGeometry } from "./dockWave";
import type { ShelfHit, ShelfWave } from "./dockWave";
import { errorText, send } from "./model";
import type { Edge, Item, Report, ShelfShape } from "./model";

type Box = Pick<DOMRect, "left" | "top" | "right" | "bottom">;
export type DockLayout = ReturnType<typeof baseSlots> & {
  cells: HTMLElement[];
  sizes: number[];
  viewport: DOMRect;
  resting: DOMRect;
  expanded: Box | null;
  shelfLength: number;
  shelfCenter: number;
  shelfHit: ShelfHit | null;
};

const box = ({ left, top, right, bottom }: Box) => ({ left, top, right, bottom });

function restingShelf(frame: HTMLElement, bounds: Box, shape: ShelfShape): ShelfHit | null {
  if (shape === "capsule") {
    const radius = parseFloat(getComputedStyle(frame.firstElementChild!).borderTopLeftRadius) || 0;
    return { shape, bounds: box(bounds), radius };
  }
  const path = frame.querySelector<SVGPathElement>("[data-shelf-hit]");
  const length = path?.getTotalLength() ?? 0;
  if (!path || !length) return null;
  const view = path.ownerSVGElement!.viewBox.baseVal;
  const x = (value: number) => bounds.left + value * (bounds.right - bounds.left) / view.width;
  const y = (value: number) => bounds.top + value * (bounds.bottom - bounds.top) / view.height;
  const count = Math.min(256, Math.max(3, Math.ceil(length / 6)));
  const outline = Array.from({ length: count }, (_, i): [number, number] => {
    const point = path.getPointAtLength(i * length / count);
    return [x(point.x), y(point.y)];
  });
  return { shape: "perspective", outline };
}

export function useDockHitRegions(
  rail: RefObject<HTMLDivElement | null>,
  viewport: RefObject<HTMLDivElement | null>,
  shelf: RefObject<HTMLDivElement | null>,
  { items, edge, shape, radius, shelfVisible, extent, zoom, reach, captured, customCss, report }: {
    items: Item[]; edge: Edge; shape: ShelfShape; radius: number; shelfVisible: boolean;
    extent: number; zoom: number; reach: number; captured: boolean; customCss: string; report: Report;
  },
) {
  const layout = useRef<DockLayout | null>(null);
  const motion = useRef(window.matchMedia("(prefers-reduced-motion: reduce)"));
  const sendError = useEffectEvent((error: unknown) => report(errorText(error)));
  const schedule = useRef<() => void>(() => {});
  const measure = useEffectEvent(() => {
    const vertical = edge === "left" || edge === "right";
    const resting = rail.current!.getBoundingClientRect();
    const view = viewport.current!.getBoundingClientRect();
    const cells = Array.from(rail.current!.querySelectorAll<HTMLElement>("[data-cell]"));
    const axis = vertical ? "height" : "width";
    const sizes = cells.map(cell => parseFloat(getComputedStyle(cell)[axis]));
    const gap = parseFloat(getComputedStyle(rail.current!)[vertical ? "rowGap" : "columnGap"]) || 0;
    const base = baseSlots(sizes, gap, vertical ? resting.top : resting.left, 0, 0);
    const shelfBounds = shelf.current!.getBoundingClientRect();
    const shelfHit = shelfVisible && shape !== "none" ? restingShelf(shelf.current!, shelfBounds, shape) : null;
    const shelfLength = shelfBounds[axis];
    const shelfCenter = (vertical ? shelfBounds.top : shelfBounds.left) + shelfLength / 2;
    let expanded: Box | null = null;
    let shelfWave: ShelfWave | null = null;
    if (!motion.current.matches && cells.some(cell => !cell.classList.contains("separator")) && (reach || zoom > 1)) {
      const { baseStart, baseLength } = base;
      // A cursor beyond either end is projected onto the end of the resting track.
      const halfSpread = waveGeometry([], [], baseStart, baseLength, baseStart, extent, 1, zoom).spread / 2;
      const maxIcons = {
        left: resting.left - (vertical ? edge === "right" ? reach : 0 : halfSpread),
        right: resting.right + (vertical ? edge === "left" ? reach : 0 : halfSpread),
        top: resting.top - (vertical ? halfSpread : edge === "bottom" ? reach : 0),
        bottom: resting.bottom + (vertical ? halfSpread : edge === "top" ? reach : 0),
      };
      expanded = dockHoverBounds(maxIcons, edge);
      if (shelfHit && shelfLength) {
        const scale = 1 + 2 * halfSpread / shelfLength;
        shelfWave = { vertical, center: shelfCenter, scale };
      }
    }
    layout.current = { ...base, cells, sizes, viewport: view, resting, expanded, shelfLength, shelfCenter, shelfHit };
    return { scale: window.devicePixelRatio, viewport: box(view), resting: box(resting), shelf: shelfHit, expanded, shelfWave, captured };
  });

  useLayoutEffect(() => {
    const scroll = viewport.current!;
    const track = rail.current!;
    const frame = shelf.current!;
    const reduced = motion.current;
    let published = "";
    let pending: { key: string; regions: ReturnType<typeof measure> } | undefined;
    let sending = false;
    let live = true;
    const update = () => {
      const regions = measure();
      const key = JSON.stringify(regions);
      if (!sending && published === key) return;
      pending = { key, regions };
      if (sending) return;
      sending = true;
      void (async () => {
        while (live && pending) {
          const next = pending;
          pending = undefined;
          if (published === next.key) continue;
          try {
            await send("dock_hit_regions", { regions: next.regions });
            published = next.key;
          } catch (error) {
            sendError(error);
          }
        }
        sending = false;
      })();
    };
    schedule.current = update;
    const observer = new ResizeObserver(update);
    for (const target of [scroll, track, frame]) observer.observe(target);
    scroll.addEventListener("scroll", update);
    window.addEventListener("resize", update);
    reduced.addEventListener("change", update);
    const watchResolution = () => window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    let resolution = watchResolution();
    const resolutionChanged = () => {
      resolution.removeEventListener("change", resolutionChanged);
      resolution = watchResolution();
      resolution.addEventListener("change", resolutionChanged);
      update();
    };
    resolution.addEventListener("change", resolutionChanged);
    return () => {
      live = false;
      schedule.current = () => {};
      observer.disconnect();
      scroll.removeEventListener("scroll", update);
      window.removeEventListener("resize", update);
      reduced.removeEventListener("change", update);
      resolution.removeEventListener("change", resolutionChanged);
    };
  }, [rail, viewport, shelf]);
  useLayoutEffect(() => {
    schedule.current();
  }, [items, edge, shape, radius, shelfVisible, extent, zoom, reach, captured, customCss]);
  return layout;
}
