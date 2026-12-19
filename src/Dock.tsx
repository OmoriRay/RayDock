import { scopeCustomCss } from "./customCss";
import { useDockHitRegions } from "./dockHitRegions";
import type { DockLayout } from "./dockHitRegions";
import { PerspectiveShelf } from "./PerspectiveShelf.tsx";
import { dragDetached, railBounds, type Bounds } from "./dragIntent";
import { DrawerIntent, groupHoverStrip } from "./drawerIntent";
import { GroupCover, ShortcutFace } from "./GroupCover";
import { PhysicalDrag, useDropCommit, useDragSurface } from "./physicalDrag";
import { useFileDrop, useImportedIds } from "./useFileDrop";
import { Component, useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ReactNode, RefObject, CSSProperties, KeyboardEvent, PointerEvent } from "react";
import { flushSync } from "react-dom";
import { Glyph } from "./Glyph";
import { trackWrite } from "./windowFlush";
import { advanceWaveRamp, dockGroupHit, dockHoverBounds, insertionSlot, partOffset, crossedDragThreshold, dragCenter, inBounds, inWaveShelf, waveGeometry, waveLift } from "./dockWave";
import type { Point } from "./dockWave";
import { errorText, iconBorderRadius, send, useCommandState, useEvent } from "./model";
import type { Item, Report, Snapshot } from "./model";

type Drag = {
  id: string;
  pointerId: number;
  anchor: Point;
  cell: HTMLElement;
  order: string[];
  initialOrder: string[];
  bounds: Bounds;
  session?: PhysicalDrag;
  finishing?: boolean;
  shortcut: boolean;
  remove: boolean;
  grabOffset: number;
  coordinate: number;
  active: boolean;
};
type Reorder = { sequence: number; ids: string[]; revision: number | null };

const point = (event: PointerEvent): Point => ({ x: event.clientX, y: event.clientY });
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
const spring = "cubic-bezier(0.34, 1.56, 0.64, 1)";
const launchLift = 12;
const tooltipGap = 8;
const easing = "cubic-bezier(0.22, 1, 0.36, 1)";
const axisStart = (rect: DOMRect, vertical: boolean) => vertical ? rect.top : rect.left;
const axisSize = (rect: DOMRect, vertical: boolean) => vertical ? rect.height : rect.width;
const mainTranslate = (offset: number, vertical: boolean) => vertical ? `0px ${offset}px` : `${offset}px 0px`;
const visualCenter = (rect: DOMRect, vertical: boolean) => axisStart(rect, vertical) + axisSize(rect, vertical) / 2;

function faceBounds(cell: HTMLElement) {
  return (cell.querySelector(".dock-icon-wave") ?? cell).getBoundingClientRect();
}

type PaintedWave = { layout: DockLayout; icons: Bounds; shelfScale: number };

function overWave(cursor: Point, rest: DockLayout, painted: PaintedWave | null, vertical: boolean) {
  if (!inBounds(cursor, rest.viewport)) return false;
  const current = painted?.layout === rest ? painted : null;
  const icons = current?.icons ?? rest.expanded;
  return (icons !== null && inBounds(cursor, icons)) || inWaveShelf(cursor, rest.shelfHit, {
    vertical, center: rest.shelfCenter, scale: current?.shelfScale ?? 1,
  });
}

function waveCenter(layout: DockLayout, cell: HTMLElement) {
  return layout.centers[layout.cells.indexOf(cell)] + (parseFloat(cell.style.getPropertyValue("--wave-shift")) || 0);
}

function followPointer(pending: Drag, layout: DockLayout, vertical: boolean) {
  const { viewport, baseStart, baseLength, cells, sizes } = layout;
  const scale = Number(pending.cell.style.getPropertyValue("--wave-scale")) || 1;
  const half = sizes[cells.indexOf(pending.cell)] * scale / 2;
  const center = dragCenter(pending.coordinate - pending.grabOffset, baseStart, baseLength, half,
    axisStart(viewport, vertical), axisSize(viewport, vertical), !reducedMotion.matches);
  pending.cell.style.translate = mainTranslate(center - waveCenter(layout, pending.cell), vertical);
}

function IconLayers({ artwork }: { artwork: React.ReactElement }) {
  return <>
    <span className="dock-reflection" aria-hidden="true" draggable={false}>
      <span className="dock-mirror">{artwork}</span>
    </span>
    <span className="dock-icon-motion"><span className="dock-icon-wave">
      <span className="dock-icon-glow" />
      {artwork}
    </span></span>
  </>;
}

type RailProps = { rail: RefObject<HTMLDivElement | null>; items: Item[]; vertical: boolean; children: ReactNode };

// Read old positions before React inserts the imported cells into the flex rail.
class DockRail extends Component<RailProps> {
  private shifts = new Map<HTMLElement, Animation>();

  getSnapshotBeforeUpdate(previous: RailProps) {
    if (this.props.items.length <= previous.items.length || reducedMotion.matches) return null;
    const positions = new Map<HTMLElement, number>();
    for (const cell of this.props.rail.current!.querySelectorAll<HTMLElement>("[data-cell]")) {
      positions.set(cell, visualCenter(cell.getBoundingClientRect(), this.props.vertical));
    }
    return positions;
  }

  componentDidUpdate(_: RailProps, __: unknown, positions: Map<HTMLElement, number> | null) {
    if (!positions) return;
    for (const [cell, first] of positions) {
      if (!cell.isConnected || cell.matches(".dragging,.settling")) continue;
      this.shifts.get(cell)?.cancel();
      this.shifts.delete(cell);
      const delta = first - visualCenter(cell.getBoundingClientRect(), this.props.vertical);
      if (Math.abs(delta) < 0.5) continue;
      const shift = cell.animate([{ translate: mainTranslate(delta, this.props.vertical) }, { translate: "0px 0px" }],
        { duration: 230, easing, composite: "add" });
      this.shifts.set(cell, shift);
      shift.onfinish = shift.oncancel = () => {
        if (this.shifts.get(cell) === shift) this.shifts.delete(cell);
      };
    }
  }

  render() { return <div className="dock-rail" ref={this.props.rail}>{this.props.children}</div>; }
}

export function Dock({ snapshot, report, message }: { snapshot: Snapshot; report: Report; message: string }) {
  const { settings, items } = snapshot.config;
  const customStyle = useRef<HTMLStyleElement>(null);
  useLayoutEffect(() => {
    const style = document.createElement("style");
    style.id = "raydock-custom-css";
    document.head.append(style);
    customStyle.current = style;
    return () => style.remove();
  }, []);
  const { customCss } = settings;
  useLayoutEffect(() => {
    customStyle.current!.textContent = scopeCustomCss(customCss);
  }, [customCss]);
  const vertical = settings.edge === "left" || settings.edge === "right";
  const surface = useRef<HTMLElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const rail = useRef<HTMLDivElement>(null);
  const shelf = useRef<HTMLDivElement>(null);
  const tooltip = useRef<HTMLSpanElement>(null);
  const drag = useRef<Drag | null>(null);
  const firstPositions = useRef(new Map<HTMLElement, number>());
  const slides = useRef(new Map<HTMLElement, Animation>());
  const settle = useRef<{ cell: HTMLElement; center: number; pointer: Point; animation?: Animation } | null>(null);
  const frame = useRef(0);
  const wave = useRef({ along: 0, time: 0, requestedAt: 0, ramp: { amount: 0, from: 0, target: 0, startedAt: 0 } });
  const hovering = useRef(false);
  const paintedWave = useRef<PaintedWave | null>(null);
  const pointer = useRef<Point | null>(null);
  const menuOpen = useRef(false);
  const movingShelf = useRef(false);
  const [intent] = useState(() => new DrawerIntent());
  const [springIntent] = useState(() => new DrawerIntent(200));
  const drawer = useCommandState<{ id: string; closing: boolean; generation: number } | null>("drawer_view", "drawer-view", report);
  const drawerId = drawer?.id;
  useEffect(() => () => { intent.leave(); springIntent.leave(); }, [intent, springIntent]);
  const reorderSequence = useRef(0);
  const saveTail = useRef<Promise<void>>(Promise.resolve());
  const [reorder, setReorder] = useState<Reorder | null>(null);
  const [dragOrder, setDragOrder] = useState<string[] | null>(null);
  const [dragging, setDragging] = useState<string | null>(null);
  const [removeWidth, setRemoveWidth] = useState(0);
  const [settling, setSettling] = useState<string | null>(null);
  const [pressed, setPressed] = useState<string | null>(null);
  const imported = useImportedIds(report);
  const { outgoing, commitDrop } = useDropCommit(snapshot.revision);
  const [slot, setSlot] = useState<number | null>(null);
  const [dropGroup, setDropGroup] = useState<{ id: string; name: string }>();
  const groupEntry = useRef<{ id: string; axis: number } | null>(null);
  const external = useRef(false);

  const optimisticOrder = reorder && (reorder.revision === null || snapshot.revision < reorder.revision)
    ? reorder.ids : null;
  const visibleOrder = dragOrder ?? optimisticOrder;
  const visibleItems = useMemo(() => {
    if (!visibleOrder || visibleOrder.length !== items.length) return items;
    const byId = new Map(items.map(item => [item.id, item]));
    const ordered = visibleOrder.map(id => byId.get(id));
    return ordered.every(item => item !== undefined) ? ordered : items;
  }, [items, visibleOrder]);

  // Match win32/positioning.rs. Reserve bottom headroom for the largest icon
  // shadow and growth even when magnification is off, so the rail stays put.
  const mainPadding = 120;
  const outerPadding = settings.edge === "bottom" ? 100 + Math.ceil(settings.iconSize * 0.425) : 104;
  const growth = settings.magnificationEnabled ? settings.iconSize * (settings.magnificationScale - 1) : 0;
  const maxLift = settings.magnificationEnabled ? waveLift(growth, settings.magnificationLift) : 0;
  const inwardPadding = Math.ceil(growth / 2) + maxLift + (vertical ? 132 : settings.edge === "top" ? 112 : 88);
  const inward = settings.edge === "top" || settings.edge === "left" ? 1 : -1;
  const extent = (settings.iconSize + settings.gap) * settings.magnificationRange;
  const zoom = settings.magnificationEnabled ? settings.magnificationScale : 1;
  const layout = useDockHitRegions(rail, scroll, shelf, {
    items: visibleItems, edge: settings.edge, shape: settings.shelfShape, radius: settings.dockRadius,
    shelfVisible: settings.opacity > 0, extent, zoom, reach: maxLift + growth / 2,
    captured: pressed !== null || dragging !== null, customCss, report,
  });
  const releaseExpandedHit = useCallback(() => {
    void send("dock_hit_regions", { regions: null }).catch(error => report(errorText(error)));
  }, [report]);

  const renderWave = useCallback((rest: DockLayout, active: Drag | null) => {
    const { along, ramp: { amount } } = wave.current;
    const { cells, sizes, centers, baseStart, baseLength, shelfLength } = rest;
    const motion = waveGeometry(centers, sizes, baseStart, baseLength, along, extent, amount, zoom);
    // Derive the painted bounds from the same transforms, without measuring the moving DOM.
    const crossSpan = vertical ? rest.resting.width : rest.resting.height;
    const crossCenter = (vertical ? rest.resting.left : rest.resting.top) + crossSpan / 2;
    let start = Infinity, end = -Infinity, near = Infinity, far = -Infinity;
    cells.forEach((cell, index) => {
      const { offset, scale, strength } = motion.cells[index];
      cell.style.setProperty("--wave-shift", `${offset}px`);
      const separator = cell.classList.contains("separator");
      const dragged = active?.cell === cell && amount > 0;
      const weight = dragged ? amount : strength;
      const sizeScale = separator ? 1 : dragged ? 1 + amount * (zoom - 1) : scale;
      const lift = separator ? 0 : weight * maxLift * inward;
      if (!separator) {
        cell.style.setProperty("--wave-scale", String(sizeScale));
        cell.style.setProperty("--wave-lift", `${lift}px`);
        cell.style.setProperty("--wave-shadow", String(weight));
      }
      const center = centers[index] + offset;
      const half = sizes[index] * sizeScale / 2;
      const crossHalf = crossSpan * sizeScale / 2;
      start = Math.min(start, center - half);
      end = Math.max(end, center + half);
      near = Math.min(near, crossCenter + lift - crossHalf);
      far = Math.max(far, crossCenter + lift + crossHalf);
    });
    const shelfScale = shelfLength ? 1 + motion.spread / shelfLength : 1;
    shelf.current!.style.setProperty("--shelf-scale", String(shelfScale));
    const icons = vertical ? { left: near, right: far, top: start, bottom: end }
      : { left: start, right: end, top: near, bottom: far };
    paintedWave.current = { layout: rest, icons: dockHoverBounds(icons, settings.edge), shelfScale };
    if (active && !active.remove) followPointer(active, rest, vertical);
  }, [extent, inward, maxLift, settings.edge, vertical, zoom]);

  const paintWave = useCallback(function paint(now: number) {
    frame.current = 0;
    const rest = layout.current;
    if (menuOpen.current || movingShelf.current || !rest) return;
    const cursor = drag.current?.remove ? null : pointer.current ?? settle.current?.pointer;
    const { viewport: rect, resting, expanded, baseStart, baseLength } = rest;
    const active = drag.current?.active ? drag.current : null;
    const enabled = expanded !== null;
    const busy = Boolean(active || settle.current || external.current);
    const wasHovering = hovering.current;
    const motion = wave.current;
    hovering.current = Boolean(cursor && inBounds(cursor, rect) && (inBounds(cursor, resting)
      || (wasHovering || motion.ramp.amount > 0) && overWave(cursor, rest, paintedWave.current, vertical)));
    if (expanded && wasHovering && !hovering.current && cursor && !busy) {
      pointer.current = null;
      releaseExpandedHit();
    }
    const target = Number(enabled && Boolean(cursor && (busy || hovering.current)));
    const goal = cursor && target
      ? Math.max(baseStart, Math.min(vertical ? cursor.y : cursor.x, baseStart + baseLength))
      : motion.along;
    const blend = 1 - Math.exp(-Math.max(1, Math.min(32, now - motion.time)) / 24);
    motion.along = !motion.ramp.amount || Math.abs(goal - motion.along) < .02 ? goal
      : motion.along + (goal - motion.along) * blend;
    let ramping = false;
    if (enabled) {
      ramping = advanceWaveRamp(motion.ramp, target, now, Math.max(motion.time, motion.requestedAt));
    } else if (motion.ramp.amount || motion.ramp.target) {
      Object.assign(motion.ramp, { amount: 0, from: 0, target: 0 });
    }
    motion.time = now;

    const label = tooltip.current!;
    const hovered = !busy && cursor && document.elementFromPoint(cursor.x, cursor.y)?.closest<HTMLElement>(".dock-cell");
    label.hidden = !hovered || hovered.hasAttribute("data-group") || Boolean(drag.current);
    if (!label.hidden && hovered) {
      const name = hovered.getAttribute("aria-label");
      if (label.textContent !== name) label.textContent = name;
      const cell = faceBounds(hovered);
      const clamp = (center: number, size: number, limit: number) =>
        Math.max(4, Math.min(center - size / 2, limit - size - 4));
      const width = label.offsetWidth;
      const height = label.offsetHeight;
      const x = vertical
        ? (inward > 0 ? cell.right + tooltipGap + launchLift : cell.left - tooltipGap - launchLift - width) - rect.left
        : clamp((cell.left + cell.right) / 2 - rect.left, width, rect.width);
      const y = vertical
        ? clamp((cell.top + cell.bottom) / 2 - rect.top, height, rect.height)
        : (inward > 0 ? cell.bottom + tooltipGap + launchLift : cell.top - tooltipGap - launchLift - height) - rect.top;
      label.style.left = `${x}px`;
      label.style.top = `${y}px`;
    }
    renderWave(rest, active);
    if (ramping || motion.along !== goal) frame.current = requestAnimationFrame(paint);
  }, [inward, layout, releaseExpandedHit, renderWave, vertical]);

  const queueWave = useCallback(() => {
    wave.current.requestedAt = performance.now();
    if (!frame.current) frame.current = requestAnimationFrame(paintWave);
  }, [paintWave]);
  useDragSurface(() => {
    if (!layout.current || settings.positionLocked) return null;
    const { viewport, resting, cells, sizes, centers } = layout.current;
    const bounds = railBounds(resting, viewport, vertical, drag.current?.anchor);
    const slots = items.length ? cells.map((cell, i) => {
      const rect = cell.getBoundingClientRect();
      const wave = cell.querySelector(".dock-icon-wave")?.getBoundingClientRect();
      const half = sizes[i] / 2;
      // Keep main-axis slot bounds immune to --part gap shifts while unioning lifted artwork on the cross axis.
      const slotRect = vertical
        ? {
          left: Math.min(rect.left, wave?.left ?? rect.left),
          right: Math.max(rect.right, wave?.right ?? rect.right),
          top: centers[i] - half,
          bottom: centers[i] + half,
        }
        : {
          left: centers[i] - half,
          right: centers[i] + half,
          top: Math.min(rect.top, wave?.top ?? rect.top),
          bottom: Math.max(rect.bottom, wave?.bottom ?? rect.bottom),
        };
      return {
        id: cell.dataset.cell!, center: centers[i],
        groupBounds: cell.hasAttribute("data-group") && wave ? railBounds(wave, viewport, vertical) : undefined,
        bounds: railBounds(slotRect, viewport, vertical),
      };
    }) : [];
    return { bounds, slots, vertical };
  }, preview => {
    external.current = !!preview;
    pointer.current = preview?.point ?? null;
    const target = preview?.group ? visibleItems.find(i => i.id === preview.group && i.kind === "group") : undefined;
    if (target?.kind === "group") {
      setSlot(null);
      setDropGroup(target);
      springIntent.enter(target.id, () => !external.current || menuOpen.current,
        id => toggleGroup(id, "internal"));
    } else {
      springIntent.leave();
      setDropGroup(undefined);
      const idx = visibleItems.findIndex(i => i.id === preview?.before);
      setSlot(preview ? (idx < 0 ? visibleItems.length : idx) : null);
    }
    queueWave();
  }, report);
  const dropping = useFileDrop(true, report, {
    locate(event) {
      if (drag.current || !rail.current) return undefined;
      intent.cancel();
      external.current = true;
      const cursor = { x: event.clientX, y: event.clientY };
      pointer.current = cursor;
      queueWave();
      const cells = Array.from(rail.current.querySelectorAll<HTMLElement>("[data-cell]"));
      const axis = vertical ? cursor.y : cursor.x;
      const bounds = cells.map(faceBounds);
      const entry = groupEntry.current;
      const groupIndex = bounds.findIndex((rect, i) => visibleItems[i]?.kind === "group"
        && dockGroupHit(cursor, vertical, rect, entry?.id === visibleItems[i].id ? entry.axis : undefined));
      const group = visibleItems[groupIndex];
      if (group?.kind === "group") {
        if (groupEntry.current?.id !== group.id) groupEntry.current = { id: group.id, axis };
        setSlot(null);
        setDropGroup(group);
        if (event.type !== "drop") springIntent.enter(group.id, () => !external.current || menuOpen.current,
          id => toggleGroup(id, "external"));
        return { group: group.id };
      }
      groupEntry.current = null;
      springIntent.leave();
      setDropGroup(undefined);
      if (settings.positionLocked || !items.length) { setSlot(null); return; }
      const index = insertionSlot(cursor, vertical, bounds.map(rect => visualCenter(rect, vertical)));
      setSlot(index);
      const before = cells[index]?.dataset.cell;
      return before ? { before } : undefined;
    },
    clear() {
      springIntent.leave();
      external.current = false;
      pointer.current = null;
      groupEntry.current = null;
      setDropGroup(undefined);
      setSlot(null);
      queueWave();
    },
  });
  const siblingSent = useRef<{ generation: number; value: boolean } | null>(null);
  const command = useCallback((name: string, args?: Record<string, unknown>) => {
    void send(name, args).catch(error => report(errorText(error)));
  }, [report]);
  const syncSibling = useCallback((value: boolean) => {
    if (!drawer) { siblingSent.current = null; return; }
    if (siblingSent.current?.generation === drawer.generation && siblingSent.current.value === value) return;
    siblingSent.current = { generation: drawer.generation, value };
    command("drawer_activity", { generation: drawer.generation, sibling: value });
  }, [command, drawer]);

  const clearHover = useCallback(() => {
    intent.leave();
    syncSibling(false);
    if (external.current || menuOpen.current || movingShelf.current || drag.current?.active) return;
    pointer.current = null;
    hovering.current = false;
    if (tooltip.current) tooltip.current.hidden = true;
    queueWave();
  }, [intent, queueWave, syncSibling]);
  useEvent("dock-hover-leave", clearHover, report);

  useEffect(() => {
    const visibilityChanged = () => { if (document.hidden) clearHover(); };
    document.addEventListener("visibilitychange", visibilityChanged);
    return () => {
      document.removeEventListener("visibilitychange", visibilityChanged);
    };
  }, [clearHover]);

  useEffect(() => {
    queueWave();
    return () => {
      if (frame.current) cancelAnimationFrame(frame.current);
      frame.current = 0;
    };
  }, [queueWave, visibleItems]);

  async function openMenu(id: string | null) {
    if (menuOpen.current || movingShelf.current || drag.current || external.current) return;
    clearHover();
    springIntent.leave();
    Object.assign(wave.current.ramp, { amount: 0, from: 0, target: 0 });
    if (layout.current) renderWave(layout.current, null);
    menuOpen.current = true;
    surface.current?.setAttribute("data-menu-open", "");
    try {
      await send("dock_menu", { id });
    } catch (error) {
      report(errorText(error));
    } finally {
      menuOpen.current = false;
      surface.current?.removeAttribute("data-menu-open");
      clearHover();
    }
  }

  const toggleGroup = useCallback((id: string, mode: "hover" | "external" | "internal" | "click" | "keyboard") => {
    const cell = rail.current?.querySelector<HTMLElement>('[data-cell="' + id + '"]');
    if (!cell) return;
    const anchor = cell.querySelector(".dock-icon-wave")!.getBoundingClientRect();
    const strip = [anchor];
    for (const next of [cell.previousElementSibling, cell.nextElementSibling]) {
      if (next?.hasAttribute("data-group")) strip.push(next.getBoundingClientRect());
    }
    void send("toggle_drawer", { id, anchor: anchor.toJSON(), groupStrip: groupHoverStrip(strip), pixelRatio: window.devicePixelRatio, mode })
      .catch(error => report(errorText(error)));
  }, [report]);

  const hoverGroup = useCallback((id: string, reentering: boolean) => {
    const blocked = () => !!(drag.current || settle.current || external.current || menuOpen.current);
    if (drawer?.id === id) {
      if (drawer.closing) {
        if (reentering && !blocked()) {
          intent.mark(id);
          command("drawer_activity", { generation: drawer.generation, entered: true });
        }
      } else {
        intent.mark(id);
      }
      return;
    }
    intent.enter(id, blocked, target => toggleGroup(target, "hover"), Boolean(drawer));
  }, [command, drawer, intent, toggleGroup]);

  const syncDrawerHover = useEffectEvent(() => {
    if (!drawer) { siblingSent.current = null; return; }
    if (drawer.closing || !pointer.current) return;
    if (drag.current || settle.current || external.current || menuOpen.current) return;
    const cell = document.elementFromPoint(pointer.current.x, pointer.current.y)?.closest<HTMLElement>(".dock-cell");
    const groupId = cell?.hasAttribute("data-group") ? cell.dataset.cell : undefined;
    if (groupId) {
      syncSibling(false);
      if (groupId !== drawer.id) {
        intent.rearm(groupId);
        hoverGroup(groupId, false);
      }
      return;
    }
    syncSibling(Boolean(cell));
  });
  useEffect(() => { syncDrawerHover(); }, [drawer?.id, drawer?.closing, drawer?.generation]);

  function launch(id: string, cell: HTMLElement, keyboard = false) {
    if (items.find(item => item.id === id)?.kind === "group") { intent.cancel(); toggleGroup(id, keyboard ? "keyboard" : "click"); return; }
    report("");
    command("launch_item", { id });
    if (!reducedMotion.matches) {
      const motion = cell.querySelector<HTMLElement>(".dock-icon-motion")!;
      const glow = cell.querySelector<HTMLElement>(".dock-icon-glow")!;
      const start = getComputedStyle(motion).translate;
      for (const animation of [...motion.getAnimations(), ...glow.getAnimations()]) animation.cancel();
      const offset = (distance: number) => vertical ? `${distance * inward}px 0` : `0 ${distance * inward}px`;
      cell.dataset.launching = "true";
      const bounce = motion.animate([
        { translate: start === "none" ? "0 0px" : start, offset: 0, easing: spring },
        { translate: offset(launchLift), offset: 0.25, easing: "ease-in" },
        { translate: "0 0px", offset: 0.56, easing: spring },
        { translate: offset(4), offset: 0.73, easing: "ease-in-out" },
        { translate: "0 0px", offset: 1 },
      ], 560);
      bounce.onfinish = () => { delete cell.dataset.launching; };
      glow.animate([{ opacity: 0 }, { opacity: 0.48, offset: 0.25 }, { opacity: 0 }], 560);
    }
  }

  function start(event: PointerEvent<HTMLButtonElement>, item: Item) {
    if (!event.isPrimary || event.button !== 0 || drag.current || menuOpen.current) return;
    intent.cancel();
    surface.current!.setPointerCapture(event.pointerId);
    setPressed(item.id);
    const rect = faceBounds(event.currentTarget);
    const coordinate = vertical ? event.clientY : event.clientX;
    const order = visibleItems.map(item => item.id);
    pointer.current = point(event);
    drag.current = {
      id: item.id, pointerId: event.pointerId, anchor: point(event), cell: event.currentTarget,
      bounds: railBounds(layout.current!.resting, layout.current!.viewport, vertical, point(event)),
      shortcut: item.kind === "shortcut", remove: false,
      order, initialOrder: order, active: false, coordinate,
      grabOffset: coordinate - axisStart(rect, vertical) - axisSize(rect, vertical) / 2,
    };
    queueWave();
  }

  function releasePress(pending: Drag) {
    drag.current = null;
    const dock = surface.current;
    if (dock?.hasPointerCapture(pending.pointerId)) dock.releasePointerCapture(pending.pointerId);
    setPressed(null);
    springIntent.leave();
    setDropGroup(undefined);
  }

  function stopSlides() {
    for (const animation of slides.current.values()) animation.cancel();
    slides.current.clear();
    firstPositions.current.clear();
  }

  function stopSettle() {
    const drop = settle.current;
    if (!drop) return;
    drop.animation?.cancel();
    drop.cell.style.removeProperty("translate");
    settle.current = null;
    setSettling(null);
  }

  // A removed cell or changed axis cannot be animated back into its old slot.
  const resetDrag = useEffectEvent(() => {
    const pending = drag.current;
    if (pending) {
      pending.session?.cancel();
      releasePress(pending);
      pending.cell.style.removeProperty("translate");
      setRemoveWidth(0);
      setDragging(null);
    }
    stopSettle();
    stopSlides();
    setDragOrder(null);
    clearHover();
  });
  const itemOrder = items.map(item => item.id).join(",");
  useLayoutEffect(() => {
    if (drag.current || settle.current) resetDrag();
  }, [itemOrder, settings.edge]);

  useLayoutEffect(() => {
    const pending = drag.current;
    if (settings.positionLocked && pending?.active) cancelDrag();
  }, [settings.positionLocked]);

  useEffect(() => () => {
    const pending = drag.current;
    pending?.session?.cancel();
    stopSlides();
    settle.current?.animation?.cancel();
  }, []);

  function track(pending: Drag) {
    followPointer(pending, layout.current!, vertical);
  }

  useLayoutEffect(() => {
    const pending = drag.current;
    const drop = settle.current;
    if (pending?.active || firstPositions.current.size || drop && !drop.animation) {
      renderWave(layout.current!, pending?.active ? pending : null);
    }
    for (const [cell, first] of firstPositions.current) {
      slides.current.get(cell)?.cancel();
      slides.current.delete(cell);
      const delta = first - visualCenter(cell.getBoundingClientRect(), vertical);
      if (!reducedMotion.matches && Math.abs(delta) > 0.01) {
        const animation = cell.animate([
          { translate: mainTranslate(delta, vertical) }, { translate: "0px 0px" },
        ], { duration: 240, easing });
        slides.current.set(cell, animation);
        animation.onfinish = () => {
          if (slides.current.get(cell) === animation) slides.current.delete(cell);
        };
      }
    }
    firstPositions.current.clear();

    if (!drop || drop.animation) return;
    const { cell, center } = drop;
    const offset = center - waveCenter(layout.current!, cell);
    cell.style.removeProperty("translate");
    const done = () => {
      if (settle.current !== drop) return;
      stopSettle();
      setDragOrder(null);
      queueWave();
    };
    if (reducedMotion.matches) return done();
    drop.animation = cell.animate([{ translate: mainTranslate(offset, vertical) }, { translate: "0px 0px" }],
      { duration: 180, easing });
    drop.animation.onfinish = done;
  }, [dragOrder, dragging, settling, vertical, layout, queueWave, renderWave]);

  function captureSiblings(dragged: HTMLElement) {
    const positions = new Map<HTMLElement, number>();
    if (!reducedMotion.matches) {
      for (const cell of rail.current!.querySelectorAll<HTMLElement>("[data-cell]")) {
        if (cell !== dragged) positions.set(cell, visualCenter(cell.getBoundingClientRect(), vertical));
      }
    }
    firstPositions.current = positions;
  }

  useEffect(() => {
    const motionChanged = () => {
      const pending = drag.current;
      if (reducedMotion.matches) {
        stopSlides();
        if (settle.current) {
          stopSettle();
          setDragOrder(null);
        }
      }
      if (pending?.active) track(pending);
      queueWave();
    };
    reducedMotion.addEventListener("change", motionChanged);
    return () => reducedMotion.removeEventListener("change", motionChanged);
  }, [vertical, inward, queueWave]);

  function setDetached(pending: Drag, detached: boolean) {
    if (pending.remove === detached) return;
    pending.remove = detached;
    setRemoveWidth(detached ? (pending.cell.classList.contains("separator") ? 16 : settings.iconSize) + settings.gap : 0);
    if (detached) { springIntent.leave(); setDropGroup(undefined); }
  }

  function groupAt(pending: Drag, cursor: Point) {
    if (!pending.shortcut || cursor.x < 0 || cursor.y < 0 || cursor.x >= innerWidth || cursor.y >= innerHeight) return;
    for (const cell of rail.current!.querySelectorAll<HTMLElement>("[data-group]")) {
      if (dockGroupHit(cursor, vertical, faceBounds(cell))) {
        const target = items.find(i => i.id === cell.dataset.cell);
        if (target?.kind === "group") return target;
      }
    }
  }

  const move = useEffectEvent((event: globalThis.PointerEvent) => {
    if (menuOpen.current || movingShelf.current) return;
    const pending = drag.current;
    if (pending && (pending.finishing || event.pointerId !== pending.pointerId)) return;
    const cursor = { x: event.clientX, y: event.clientY };
    const rest = layout.current;
    if (rest?.expanded && hovering.current && !pending && !external.current && !settle.current
      && !overWave(cursor, rest, paintedWave.current, vertical)) {
      clearHover();
      releaseExpandedHit();
      return;
    }
    pointer.current = cursor;
    if (settle.current) settle.current.pointer = pointer.current;
    queueWave();
    if (!pending) {
      if (event.pointerType === "mouse" && !external.current && !settle.current) {
        const cell = (event.target as Element | null)?.closest<HTMLElement>(".dock-cell");
        const groupId = cell?.hasAttribute("data-group") ? cell.dataset.cell : undefined;
        if (groupId) {
          syncSibling(false);
          hoverGroup(groupId, false);
        } else {
          intent.leave();
          syncSibling(Boolean(cell));
        }
      }
      return;
    }
    pending.coordinate = vertical ? event.clientY : event.clientX;
    if (!pending.active) {
      if (!crossedDragThreshold(pending.anchor, pointer.current)) return;
      if (settings.positionLocked) {
        releasePress(pending);
        return;
      }
      stopSettle();
      slides.current.get(pending.cell)?.cancel();
      slides.current.delete(pending.cell);
      pending.active = true;
      pending.session = new PhysicalDrag(pending.id, undefined, pending.bounds,
        pending.cell.classList.contains("separator") ? settings.iconSize : faceBounds(pending.cell).height, error => {
          report(errorText(error));
          if (drag.current === pending) cancelDrag();
        });
      flushSync(() => {
        setPressed(null);
        setDragging(pending.id);
        setDragOrder(pending.order);
      });
    }
    const bounds = railBounds(layout.current!.resting, layout.current!.viewport, vertical, pending.anchor);
    const remove = dragDetached(bounds, pointer.current, pending.remove);
    track(pending);
    const group = !pending.remove && groupAt(pending, pointer.current);
    setDropGroup(group || undefined);
    if (group) {
      springIntent.enter(group.id, () => drag.current !== pending || pending.remove,
        id => { if (pointer.current && groupAt(pending, pointer.current)?.id === id) toggleGroup(id, "internal"); });
      return;
    }
    springIntent.leave();
    if (pending.remove || remove) return;
    reorderAt(pending);
  });

  useEffect(() => {
    // The native sampler distinguishes the drawer/bridge from wallpaper on a cross-window exit.
    const leave = (event: globalThis.PointerEvent) => {
      if (event.relatedTarget === null && (!drawerId || drawer?.closing)) clearHover();
    };
    const movePointer = (event: globalThis.PointerEvent) => move(event);
    window.addEventListener("pointermove", movePointer);
    window.addEventListener("pointerout", leave);
    window.addEventListener("resize", queueWave);
    return () => {
      window.removeEventListener("pointermove", movePointer);
      window.removeEventListener("pointerout", leave);
      window.removeEventListener("resize", queueWave);
    };
  }, [clearHover, drawer?.closing, drawerId, queueWave]);

  function reorderAt(pending: Drag) {
    const { cells, centers } = layout.current!;
    const index = cells.filter((cell, i) => cell !== pending.cell && pending.coordinate > centers[i]).length;
    if (index === pending.order.indexOf(pending.id)) return;
    captureSiblings(pending.cell);
    const next = pending.order.filter(id => id !== pending.id);
    next.splice(index, 0, pending.id);
    pending.order = next;
    flushSync(() => setDragOrder(next));
  }

  async function saveOrder(pending: Drag) {
    const ids = pending.order;
    const sequence = ++reorderSequence.current;
    setReorder({ sequence, ids, revision: null });
    const save = trackWrite(saveTail.current.then(() => send<number>("reorder_items", { ids, expected: pending.initialOrder })));
    saveTail.current = save.then(() => undefined, () => undefined);
    try {
      const revision = await save;
      setReorder(current => current?.sequence === sequence ? { ...current, revision } : current);
    } catch (error) {
      setReorder(current => current?.sequence === sequence ? null : current);
      report(errorText(error));
    }
  }

  function endDrag(pending: Drag, cancelled: boolean) {
    setRemoveWidth(0);
    settle.current = {
      cell: pending.cell, center: visualCenter(pending.cell.getBoundingClientRect(), vertical),
      pointer: pointer.current ?? pending.anchor,
    };
    releasePress(pending);
    setDragging(null);
    setSettling(pending.id);
    if (pending.order.some((id, i) => id !== pending.initialOrder[i])) {
      if (cancelled) captureSiblings(pending.cell);
      else void saveOrder(pending);
    }
    setDragOrder(cancelled ? pending.initialOrder : null);
    queueWave();
  }

  function finish(event: PointerEvent<HTMLElement>, cancelled = false) {
    const pending = drag.current;
    if (!pending || event.pointerId !== pending.pointerId) return;
    if (!cancelled) pointer.current = point(event);
    if (pending.active) {
      if (pending.finishing) return;
      if (cancelled || settings.positionLocked) { cancelDrag(); return; }
      const cursor = point(event);
      const group = groupAt(pending, cursor);
      pending.finishing = true;
      springIntent.leave();
      void pending.session!.drop(cursor, group?.id).then(async route => {
        if (drag.current !== pending) return;
        if (route.kind === "local") {
          pending.coordinate = vertical ? cursor.y : cursor.x;
          reorderAt(pending);
          endDrag(pending, false);
          return;
        }
        releasePress(pending);
        setRemoveWidth(0);
        setDragging(null);
        setDragOrder(null);
        pending.cell.style.removeProperty("translate");
        stopSlides();
        queueWave();
        await commitDrop(pending.id, undefined, route, pending.session!.token);
      }).catch(e => {
        report(errorText(e));
        if (drag.current === pending) cancelDrag();
      });
      return;
    }
    releasePress(pending);
    queueWave();
    if (!cancelled && !crossedDragThreshold(pending.anchor, point(event))
      && items.some(item => item.id === pending.id && item.kind !== "separator")) {
      launch(pending.id, pending.cell);
    }
  }

  const cancelDrag = useEffectEvent(() => {
    const pending = drag.current;
    if (!pending) return;
    pending.session?.cancel();
    if (pending.active) endDrag(pending, true);
    else releasePress(pending);
  });
  const handoff = useEffectEvent(([token, detached]: [string, boolean]) => {
    const pending = drag.current;
    if (pending?.session?.token !== token || pending.finishing) return;
    setDetached(pending, detached);
    if (!detached && pointer.current && !groupAt(pending, pointer.current)) reorderAt(pending);
  });
  useEvent("drag-detached", useCallback((p: [string, boolean]) => handoff(p), []), report);
  useEvent("drag-cancelled", useCallback((token: string) => {
    if (drag.current?.session?.token === token) cancelDrag();
  }, []), report);
  // Desktop-only Dock windows may not receive DOM keyboard events.
  useEvent("cancel-dock-drag", useCallback(() => cancelDrag(), []), report);
  useEffect(() => {
    const escape = (event: globalThis.KeyboardEvent) => { if (event.key === "Escape") cancelDrag(); };
    window.addEventListener("keydown", escape);
    const blur = () => resetDrag();
    window.addEventListener("blur", blur);
    return () => {
      window.removeEventListener("keydown", escape);
      window.removeEventListener("blur", blur);
    };
  }, []);

  function keyboard(event: KeyboardEvent<HTMLButtonElement>, item: Item) {
    if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
      event.preventDefault();
      void openMenu(item.id);
    }
  }

  const hidden = removeWidth ? dragging : outgoing;
  const removedIndex = visibleItems.findIndex(item => item.id === hidden);
  const gapWidth = removeWidth || settings.iconSize + settings.gap;
  const style = {
    "--icon": `${settings.iconSize}px`, "--gap": `${settings.gap}px`,
    "--main-pad": `${mainPadding}px`, "--outer-pad": `${outerPadding}px`, "--inner-pad": `${inwardPadding}px`,
    "--wave-overflow": `${extent * (zoom - 1) / 2 + 26}px`,
    "--glass": settings.opacity, "--icon-opacity": settings.iconOpacity,
    "--icon-radius": `${settings.iconRadius}px`, "--dock-radius": `${settings.dockRadius}px`,
  } as CSSProperties;

  return <main ref={surface} className="dock" data-ray-dock="true" data-edge={settings.edge} data-shelf-shape={settings.shelfShape} data-shelf-material={settings.shelfMaterial} data-icon-shape={settings.iconShape}
    data-dropping={dropping} data-position-locked={settings.positionLocked} style={style}
    aria-label="RayDock 快捷方式"
    onDragStart={event => event.preventDefault()}
    onContextMenu={event => { event.preventDefault(); void openMenu(null); }}
    onPointerDown={event => {
      if (!settings.positionLocked && !drag.current && !menuOpen.current && event.isPrimary && event.button === 0 && event.pointerType === "mouse"
        && (event.target as Element).closest("[data-shelf-hit]")) {
        clearHover();
        movingShelf.current = true;
        void send("drag_dock").catch(error => report(errorText(error))).finally(() => {
          movingShelf.current = false;
          queueWave();
        });
      }
    }}
    onPointerUp={event => finish(event)}
    onPointerCancel={event => finish(event, true)}
    onLostPointerCapture={event => finish(event, true)}>
    <div className="dock-scroll" ref={scroll} onScroll={() => {
      if (drag.current?.active) track(drag.current);
      else queueWave();
    }}>
      <DockRail rail={rail} items={items} vertical={vertical}>
        <div className="shelf-frame" ref={shelf} aria-hidden="true">
          <div className="shelf" data-shelf-hit={settings.shelfShape === "capsule" && settings.opacity > 0 || undefined}>
            {settings.shelfShape === "perspective" && <PerspectiveShelf edge={settings.edge} dockRadius={settings.dockRadius} material={settings.shelfMaterial} interactive={settings.opacity > 0} />}
          </div>
        </div>
        {!items.length && <button className="dock-cell quick-add" type="button" aria-label="添加快捷方式"
          data-cell="add" onClick={() => command("show_editor")}>
          <IconLayers artwork={<span className="dock-icon dock-placeholder"><Glyph name="plus" /></span>} />
        </button>}
        {visibleItems.map((item, index) => {
          const separator = item.kind === "separator";
          const name = separator ? "分隔符" : item.name;
          return <button key={item.id} type="button" data-cell={item.id}
            data-group={item.kind === "group" || undefined}
            data-remove={item.id === hidden || undefined}
            data-group-target={dropGroup?.id === item.id || undefined}
            data-imported={imported.has(item.id) || undefined}
            data-gap-edge={slot === index ? "before" : slot === visibleItems.length && index + 1 === slot ? "after" : undefined}
            style={{
              "--part": `${removedIndex >= 0 ? Math.sign(removedIndex - index) * gapWidth / 2 : partOffset(index, slot, settings.iconSize + settings.gap)}px`,
              ...(!separator && item.iconShape ? {
                "--effective-icon-radius": iconBorderRadius(item.iconShape, (item.kind === "shortcut" && item.iconRadius != null) ? item.iconRadius : settings.iconRadius),
              } : {}),
            } as CSSProperties}
            data-pressed={pressed === item.id}
            className={`dock-cell${separator ? " separator" : ""}${dragging === item.id ? " dragging" : settling === item.id ? " settling" : ""}`}
            aria-label={name}
            onContextMenu={event => { event.preventDefault(); event.stopPropagation(); void openMenu(item.id); }}
            onKeyDown={event => keyboard(event, item)}
            onClick={event => { if (event.detail === 0 && !separator) launch(item.id, event.currentTarget, true); }}
            onPointerEnter={event => {
              if (event.pointerType !== "mouse") return;
              if (item.kind === "group") {
                syncSibling(false);
                hoverGroup(item.id, true);
                return;
              }
              intent.leave();
              syncSibling(true);
            }}
            onPointerLeave={event => {
              if (item.kind === "group") intent.leave(item.id);
              if (item.kind !== "group" && event.pointerType === "mouse") {
                const next = event.relatedTarget instanceof Element
                  ? event.relatedTarget.closest<HTMLElement>(".dock-cell") : null;
                if (!next || next.hasAttribute("data-group")) syncSibling(false);
              }
            }}
            onPointerDown={event => start(event, item)}>
            {separator ? <span className="separator-line" /> : item.kind === "group" ? <IconLayers artwork={<GroupCover className="dock-icon" group={item} settings={settings} />} /> : <IconLayers artwork={<ShortcutFace key={item.iconRevision} item={item} settings={settings} />} />}
          </button>;
        })}
      </DockRail>
    </div>
    <span className="dock-tooltip" ref={tooltip} aria-hidden="true" hidden />
    <span className="dock-chip drop-hint" aria-hidden={!dropping}>{dropGroup ? `添加到「${dropGroup.name}」` : settings.positionLocked ? "松手追加到末尾" : "松手即可添加"}</span>
    {message && <span className="dock-chip dock-error" role="status" title={message}>{message}</span>}
  </main>;
}
