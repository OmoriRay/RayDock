import type { Edge } from "./model";

export type Point = { x: number; y: number };
type Bounds = Pick<DOMRect, "left" | "top" | "right" | "bottom">;
export type ShelfHit = { shape: "capsule"; bounds: Bounds; radius: number }
  | { shape: "perspective"; outline: [number, number][] };
export type ShelfWave = { vertical: boolean; center: number; scale: number };

export type WaveRamp = { amount: number; from: number; target: number; startedAt: number };

const waveDuration = 150;
const waveEpsilon = .001;
const criticalStep = (t: number) => 1 - (1 + t) * Math.exp(-t);
const atEnd = criticalStep(5);

export function advanceWaveRamp(ramp: WaveRamp, target: number, now: number, changedAt: number) {
  if (target !== ramp.target) {
    ramp.from = ramp.amount;
    ramp.target = target;
    // Reserve visible frames even if the first paint is late.
    ramp.startedAt = Math.max(changedAt, now - 32);
  }
  if (ramp.amount === target) return false;

  const elapsed = Math.max(0, Math.min(waveDuration, now - ramp.startedAt));
  const progress = criticalStep(5 * elapsed / waveDuration) / atEnd;
  ramp.amount = ramp.from + (target - ramp.from) * progress;
  if (Math.abs(target - ramp.amount) < waveEpsilon) ramp.amount = target;
  return ramp.amount !== target;
}

export function crossedDragThreshold(anchor: Point, cursor: Point): boolean {
  return Math.hypot(cursor.x - anchor.x, cursor.y - anchor.y) >= 6;
}

function resistance(distance: number, limit: number): number {
  return limit * distance / (limit + Math.abs(distance));
}

// Use the dragged item's own end slots, even when a narrower separator changes places with it.
export function dragCenter(desired: number, railStart: number, railLength: number, half: number,
  viewportStart: number, viewportLength: number, motion: boolean): number {
  const end = Math.max(railStart + half, Math.min(desired, railStart + railLength - half));
  const center = end + (motion ? resistance(desired - end, 16) : 0);
  const inset = Math.min(24 + half, viewportLength / 2);
  return Math.max(viewportStart + inset, Math.min(center, viewportStart + viewportLength - inset));
}

export function wavePointer(
  cursor: Point, viewport: Bounds, rail: Bounds, baseStart: number, baseLength: number,
  vertical: boolean, overShortcut: boolean,
): number | null {
  if (cursor.x < viewport.left || cursor.x >= viewport.right
    || cursor.y < viewport.top || cursor.y >= viewport.bottom) return null;

  const along = vertical ? cursor.y : cursor.x;
  const across = vertical ? cursor.x : cursor.y;
  const inBaseRail = along >= baseStart && along < baseStart + baseLength
    && across >= (vertical ? rail.left : rail.top)
    && across < (vertical ? rail.right : rail.bottom);
  // The 2D hit on a lifted shortcut can extend outside the unexpanded rail.
  return inBaseRail || overShortcut ? along : null;
}

// A centered cell grows equally on both sides. Keep its outer edge on the rail.
export function waveLift(growth: number, lift: number) {
  return Math.max(growth / 2, lift);
}

export function waveStrength(along: number | null, center: number, extent: number): number {
  if (along === null) return 0;
  const distance = Math.min(1, Math.abs(center - along) / extent);
  return (Math.cos(distance * Math.PI) + 1) / 2;
}

// Integrate the cosine over resting coordinates so gaps and separators do not
// change the total spread as the pointer crosses them.
export function waveGeometry(centers: number[], sizes: number[], start: number, length: number,
  along: number, extent: number, amount: number, zoom: number) {
  const integral = (position: number) => {
    const x = Math.max(-extent, Math.min(extent, position - along));
    return (x + extent / Math.PI * Math.sin(x / extent * Math.PI)) / 2;
  };
  const before = integral(start);
  const after = integral(start + length);
  const middle = (before + after) / 2;
  const stretch = amount * (zoom - 1);
  return {
    spread: (after - before) * stretch,
    cells: centers.map((center, i) => {
      const half = sizes[i] / 2;
      const left = integral(center - half);
      const right = integral(center + half);
      const strength = amount * (right - left) / sizes[i];
      return { offset: ((left + right) / 2 - middle) * stretch, scale: 1 + strength * (zoom - 1), strength };
    }),
  };
}

export const inBounds = (point: Point, bounds: Bounds) => point.x >= bounds.left && point.x < bounds.right
  && point.y >= bounds.top && point.y < bounds.bottom;

const endMargin = 4;
const crossMargin = 7;

export function dockHoverBounds(icons: Bounds, edge: Edge): Bounds {
  const vertical = edge === "left" || edge === "right";
  const x = vertical ? crossMargin : endMargin;
  const y = vertical ? endMargin : crossMargin;
  return {
    left: icons.left - x, right: icons.right + x,
    top: icons.top - y, bottom: icons.bottom + y,
  };
}

function inShelf(point: Point, shelf: ShelfHit) {
  if (shelf.shape === "capsule") {
    const { bounds: rect, radius } = shelf;
    if (!inBounds(point, rect)) return false;
    const r = Math.min(radius, (rect.right - rect.left) / 2, (rect.bottom - rect.top) / 2);
    const dx = point.x - Math.max(rect.left + r, Math.min(point.x, rect.right - r));
    const dy = point.y - Math.max(rect.top + r, Math.min(point.y, rect.bottom - r));
    return dx * dx + dy * dy <= r * r;
  }
  let inside = false;
  const { outline } = shelf;
  for (let i = 0, previous = outline.length - 1; i < outline.length; previous = i++) {
    const [ax, ay] = outline[previous], [bx, by] = outline[i];
    if ((ay > point.y) !== (by > point.y) && point.x < ax + (bx - ax) * (point.y - ay) / (by - ay)) inside = !inside;
  }
  return inside;
}

export function inWaveShelf(point: Point, shelf: ShelfHit | null, wave: ShelfWave) {
  if (!shelf) return false;
  const along = wave.vertical ? point.y : point.x;
  const across = wave.vertical ? point.x : point.y;
  // Check the shelf silhouette only at the pointer's cross-axis position.
  for (const shift of [0, -endMargin, endMargin]) {
    const base = wave.center + (along + shift - wave.center) / wave.scale;
    for (const offset of [0, -crossMargin, crossMargin]) {
      if (inShelf(wave.vertical ? { x: across + offset, y: base } : { x: base, y: across + offset }, shelf)) return true;
    }
  }
  return false;
}

// Sample resting slots for both the wave and reorder thresholds, even during a slide.
export function baseSlots(sizes: number[], gap: number, viewportOrigin: number, viewportLength: number, padding: number) {
  const baseLength = sizes.reduce((sum, size) => sum + size, 0) + Math.max(0, sizes.length - 1) * gap;
  const baseStart = viewportOrigin + Math.max(padding, (viewportLength - baseLength) / 2);
  let start = baseStart;
  const centers = sizes.map(size => {
    const center = start + size / 2;
    start += size + gap;
    return center;
  });
  return { centers, baseStart, baseLength };
}

export function dockGroupHit(cursor: Point, vertical: boolean, rect: Bounds, entry?: number) {
  const cross = vertical ? cursor.x : cursor.y;
  if (cross < (vertical ? rect.left : rect.top) || cross > (vertical ? rect.right : rect.bottom)) return false;
  const [start, end] = vertical ? [rect.top, rect.bottom] : [rect.left, rect.right];
  const inset = (end - start) * .18;
  const axis = vertical ? cursor.y : cursor.x;
  // Closing a gap moves the icon. A stationary pointer should retain its target.
  return (axis >= start + inset && axis <= end - inset) || (entry !== undefined && Math.abs(axis - entry) <= 2);
}

export function insertionSlot(point: Point, vertical: boolean, midpoints: number[]) {
  const index = midpoints.findIndex(mid => (vertical ? point.y : point.x) < mid);
  return index < 0 ? midpoints.length : index;
}

export function partOffset(index: number, slot: number | null, pitch: number) {
  return slot === null ? 0 : (index < slot ? -pitch : pitch) / 2;
}


