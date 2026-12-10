import { useLayoutEffect, useRef, useState } from "react";
import type { MouseEvent, PointerEvent as ReactPointerEvent } from "react";
import type { Item } from "./model";
import { treeDragTarget } from "./groupTree";
import type { DetachSide, TreeRow, TreeTarget } from "./groupTree";

type Box = { left: number; top: number; width: number; height: number };
type Preview = { source: TreeRow; ids: Set<string>; target?: TreeTarget; top: number; indent: number };
type Gesture = {
  pointer: number; capture: HTMLElement; port: HTMLElement; list: HTMLElement;
  source?: TreeRow; ids: Set<string>; base: Set<string>;
  x: number; y: number; startX: number; startY: number; anchorY: number; grab: number;
  active: boolean; frame: number; time: number; side?: DetachSide; target?: TreeTarget;
  selection?: Set<string>;
};

export function useShortcutReorder(items: Item[], rows: TreeRow[], checked: ReadonlySet<string>,
  batch: boolean, enabled: boolean, select: (ids: Set<string>) => void,
  move: (ids: Set<string>, target: TreeTarget) => void) {
  const gesture = useRef<Gesture | null>(null);
  const consumed = useRef(false);
  const [marquee, setMarquee] = useState<{ box: Box; ids: Set<string> }>();
  const [preview, setPreview] = useState<Preview>();

  function update(drag: Gesture) {
    const rect = drag.list.getBoundingClientRect();
    const rowNodes = Array.from(drag.list.querySelectorAll<HTMLElement>(".shortcut-list-row"));
    if (!drag.source) {
      const anchor = rect.top + drag.anchorY;
      const left = Math.min(drag.startX, drag.x);
      const right = Math.max(drag.startX, drag.x);
      const top = Math.min(anchor, drag.y);
      const bottom = Math.max(anchor, drag.y);
      const ids = new Set(drag.base);
      rowNodes.forEach(node => {
        const r = node.getBoundingClientRect();
        if (r.left <= right && r.right >= left && r.top <= bottom && r.bottom >= top) ids.add(node.dataset.id!);
      });
      drag.selection = ids;
      setMarquee({ ids, box: { left: left - rect.left, top: top - rect.top, width: right - left, height: bottom - top } });
      return;
    }
    const bounds = rowNodes.map((node, i) => {
      const { top, bottom } = node.getBoundingClientRect();
      return { ...rows[i], top, bottom };
    });
    const port = drag.port.getBoundingClientRect();
    const inside = drag.x >= port.left && drag.x <= port.right && drag.y >= port.top - 32 && drag.y <= port.bottom + 32;
    const plan = inside ? treeDragTarget(items, bounds, drag.ids, drag.source, drag.y, drag.side) : {};
    drag.side = plan.side;
    drag.target = plan.target;
    const indent = plan.target?.group ? 20 * (1 - (plan.pull ?? 0)) : 0;
    const top = Math.max(port.top, Math.min(port.bottom - 40, drag.y - drag.grab));
    setPreview({ source: drag.source, ids: drag.ids, target: plan.target, indent, top: top - rect.top });
  }

  function frame(time: number) {
    const drag = gesture.current;
    if (!drag?.active) return;
    const port = drag.port.getBoundingClientRect();
    const edge = Math.min(40, port.height / 3);
    const speed = Math.min(1, Math.max(0, (drag.y - port.bottom + edge) / edge))
      - Math.min(1, Math.max(0, (port.top + edge - drag.y) / edge));
    const previous = drag.port.scrollTop;
    if (speed) drag.port.scrollTop += speed * Math.min(time - drag.time, 32) * .48;
    if (previous !== drag.port.scrollTop) update(drag);
    drag.time = time;
    drag.frame = requestAnimationFrame(frame);
  }

  function finish(drop: boolean) {
    const drag = gesture.current;
    if (!drag) return;
    gesture.current = null;
    cancelAnimationFrame(drag.frame);
    if (drag.capture.hasPointerCapture(drag.pointer)) drag.capture.releasePointerCapture(drag.pointer);
    consumed.current = drag.active || !drop;
    setPreview(undefined);
    setMarquee(undefined);
    if (!drop) return;
    if (!drag.source) select(drag.selection ?? drag.base);
    else if (drag.active && drag.target) move(drag.ids, drag.target);
  }
  const layout = JSON.stringify(rows.map(r => [r.item.id, r.parent?.id]));
  useLayoutEffect(() => {
    const cancel = () => finish(false);
    window.addEventListener("blur", cancel);
    return () => { window.removeEventListener("blur", cancel); cancel(); };
  }, [enabled, layout]);

  return { marquee, preview, gesture, cancel: () => finish(false), handlers: {
    onPointerDown(event: ReactPointerEvent<HTMLDivElement>) {
      if (!event.isPrimary || event.button !== 0 || gesture.current) return;
      consumed.current = false;
      const list = event.currentTarget;
      const element = event.target as HTMLElement;
      const button = element.closest<HTMLElement>("button");
      if (button && !button.matches(".shortcut-pick")) return;
      const row = button?.closest<HTMLElement>(".shortcut-list-row");
      const source = rows.find(r => r.item.id === row?.dataset.id);
      const modified = event.ctrlKey || event.metaKey;
      if (source && (modified || event.shiftKey)) return;
      const selected = source && checked.has(source.item.id);
      const lift = source && (!batch || selected);
      if (lift && !enabled) return;
      const capture = button ?? list;
      capture.setPointerCapture(event.pointerId);
      gesture.current = { pointer: event.pointerId, capture, list, port: list.closest("main")!,
        source: lift ? source : undefined, ids: selected ? new Set(checked) : new Set(source ? [source.item.id] : []),
        base: modified ? new Set(checked) : new Set(), x: event.clientX, y: event.clientY,
        startX: event.clientX, startY: event.clientY, anchorY: event.clientY - list.getBoundingClientRect().top,
        grab: row ? event.clientY - row.getBoundingClientRect().top : 0, active: false, frame: 0, time: 0 };
    },
    onPointerMove(event: ReactPointerEvent<HTMLDivElement>) {
      const drag = gesture.current;
      if (!drag || event.pointerId !== drag.pointer) return;
      drag.x = event.clientX;
      drag.y = event.clientY;
      if (!drag.active) {
        if (Math.hypot(drag.x - drag.startX, drag.y - drag.startY) < 5) return;
        drag.active = true;
        drag.time = performance.now();
        drag.frame = requestAnimationFrame(frame);
      }
      update(drag);
    },
    onPointerUp(event: ReactPointerEvent<HTMLDivElement>) {
      const drag = gesture.current;
      if (drag?.pointer !== event.pointerId) return;
      if (drag.active) { drag.x = event.clientX; drag.y = event.clientY; update(drag); }
      // A batch checkbox click uses the button's ordinary click handler.
      if (!drag.active && !drag.source && drag.capture !== drag.list) {
        finish(false);
        consumed.current = false;
      } else finish(true);
    },
    onPointerCancel(event: ReactPointerEvent<HTMLDivElement>) {
      if (gesture.current?.pointer === event.pointerId) finish(false);
    },
    onLostPointerCapture(event: ReactPointerEvent<HTMLDivElement>) {
      if (gesture.current?.capture === event.target) finish(false);
    },
    onClickCapture(event: MouseEvent) {
      if (consumed.current && event.detail) { event.preventDefault(); event.stopPropagation(); }
    },
  } };
}
