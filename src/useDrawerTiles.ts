import { useEffect, useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { PointerEvent, RefObject } from "react";
import { flushSync } from "react-dom";
import { dragDetached } from "./dragIntent";
import { crossedDragThreshold } from "./dockWave";
import { drawerGridIndex, moveDrawerTile } from "./drawerIntent";
import { useDropCommit, PhysicalDrag } from "./physicalDrag";
import { trackWrite } from "./windowFlush";
import { errorText, send, useEvent, type Group, type Item, type Report } from "./model";

type Press = {
  id: string; sourceGroupId: string; pointer: number; button: HTMLButtonElement; x: number; y: number;
  grabX: number; grabY: number; original: string[]; order: string[];
  cursor: { x: number; y: number }; session?: PhysicalDrag; finishing?: boolean;
  buttons: HTMLButtonElement[]; slots: DOMRect[]; active: boolean; remove: boolean;
};
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
const tileButtons = (grid: HTMLElement) => Array.from(grid.querySelectorAll<HTMLButtonElement>("[data-child-id]"));
const shift = (x: number, y: number) => `${x}px ${y}px`;

export function animateFrom(button: HTMLButtonElement, first: DOMRect, duration: number) {
  button.getAnimations().find(animation => animation.id === "drawer-slot")?.cancel();
  if (reducedMotion.matches) return;
  const last = button.getBoundingClientRect();
  if (first.left === last.left && first.top === last.top) return;
  button.animate([{ translate: shift(first.left - last.left, first.top - last.top) }, { translate: "0px 0px" }],
    { id: "drawer-slot", duration, easing: "cubic-bezier(0.22, 1, 0.36, 1)" });
}

export function useDrawerTiles(items: Item[], group: Group | undefined, revision: number, locked: boolean,
  shell: RefObject<HTMLElement | null>, card: RefObject<HTMLDivElement | null>,
  onLaunch: (id: string) => void, report: Report) {
  const { outgoing, commitDrop } = useDropCommit(revision);
  const grid = useRef<HTMLDivElement>(null);
  const tile = useRef<Press | null>(null);
  const suppressClick = useRef(false);
  const [pressed, setPressed] = useState(false);
  const [lifted, setLifted] = useState<string>();
  const [detached, setDetached] = useState(false);
  const [saved, setSaved] = useState<{ groupId: string; order: string[]; revision?: number }>();
  const children = useMemo(() => {
    const items = group?.children ?? [];
    if (!saved || saved.groupId !== group?.id || revision >= (saved.revision ?? Infinity)
      || items.length !== saved.order.length) return items;
    const byId = new Map(items.map(item => [item.id, item]));
    const ordered = saved.order.map(id => byId.get(id));
    return ordered.every(item => item !== undefined) ? ordered : items;
  }, [group, saved, revision]);
  const writes = useRef(Promise.resolve());

  const clearTile = useCallback(() => {
    const drag = tile.current;
    if (!drag) return;
    tile.current = null;
    drag.session?.cancel();
    if (shell.current?.hasPointerCapture(drag.pointer)) shell.current.releasePointerCapture(drag.pointer);
    if (drag.active) {
      for (const button of drag.buttons) {
        button.style.removeProperty("order");
        button.getAnimations().find(animation => animation.id === "drawer-slot")?.cancel();
      }
      drag.button.style.removeProperty("translate");
    }
    setPressed(false);
    setLifted(undefined);
    setDetached(false);
  }, [shell]);

  useLayoutEffect(() => {
    const drag = tile.current;
    if (!drag) return;
    const source = items.find(i => i.id === drag.sourceGroupId);
    const sourceChildren = source?.kind === "group" ? source.children : undefined;
    if ((locked && drag.active) || !sourceChildren || !sourceChildren.some(c => c.id === drag.id)
      || (!drag.remove && (!drag.button.isConnected || group?.id !== drag.sourceGroupId
        || drag.original.length !== children.length
        || drag.original.some((id, i) => id !== children[i].id)))) {
      suppressClick.current = true;
      clearTile();
    }
  }, [items, group?.id, children, locked, clearTile]);

  useEvent("drag-detached", useCallback(([token, detached]: [string, boolean]) => {
    const drag = tile.current;
    if (!drag || drag.finishing || drag.session?.token !== token) return;
    drag.remove = detached;
    flushSync(() => setDetached(detached));
    if (!detached && drag.button.isConnected) placeTile(drag, drag.cursor);
  }, [card]), report);
  useEvent("drag-cancelled", useCallback((token: string) => {
    if (tile.current?.session?.token === token) clearTile();
  }, [clearTile]), report);
  useEffect(() => {
    window.addEventListener("blur", clearTile);
    return () => { window.removeEventListener("blur", clearTile); clearTile(); };
  }, [clearTile]);

  function start(event: PointerEvent<HTMLButtonElement>, id: string) {
    if (event.button !== 0 || !event.isPrimary || tile.current || !group || !shell.current) return;
    const button = event.currentTarget;
    const rect = button.getBoundingClientRect();
    const order = children.map(item => item.id);
    shell.current.setPointerCapture(event.pointerId);
    tile.current = { id, sourceGroupId: group.id, cursor: { x: event.clientX, y: event.clientY }, pointer: event.pointerId, x: event.clientX, y: event.clientY, button,
      grabX: event.clientX - rect.left, grabY: event.clientY - rect.top, original: order, order,
      buttons: tileButtons(grid.current!), slots: [], active: false, remove: false };
    suppressClick.current = false;
    setPressed(true);
  }

  function move(event: PointerEvent<HTMLElement>) {
    const drag = tile.current;
    if (!drag || drag.finishing || event.pointerId !== drag.pointer) return;
    const point = { x: event.clientX, y: event.clientY };
    drag.cursor = point;
    if (!drag.active) {
      if (!crossedDragThreshold(drag, point)) return;
      suppressClick.current = true;
      if (locked) { clearTile(); return; }
      drag.active = true;
      drag.button.getAnimations().find(animation => animation.id === "drawer-slot")?.cancel();
      // The positioned grid is the offset parent. WAAPI transforms never move these slots.
      drag.slots = drag.buttons.map(b => new DOMRect(b.offsetLeft, b.offsetTop, b.offsetWidth, b.offsetHeight));
      drag.session = new PhysicalDrag(drag.id, drag.sourceGroupId, card.current!.getBoundingClientRect(),
        drag.button.querySelector(".drawer-icon")!.getBoundingClientRect().width, e => {
          report(errorText(e));
          if (tile.current === drag) clearTile();
        });
      setLifted(drag.id);
    }
    if (!drag.remove && drag.button.isConnected && !dragDetached(card.current!.getBoundingClientRect(), point, false)) placeTile(drag, point);
  }

  function placeTile(drag: Press, point: { x: number; y: number }) {
    const rect = card.current!.getBoundingClientRect();
    const origin = grid.current!.getBoundingClientRect();
    const x = point.x - origin.left, y = point.y - origin.top;
    if (point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom) {
      const index = drawerGridIndex(drag.slots, x, y, false);
      if (drag.order[index] !== drag.id) {
        drag.order = moveDrawerTile(drag.order, drag.id, index);
        const buttons = drag.buttons;
        const first = buttons.map(button => button.getBoundingClientRect());
        const ranks = new Map(drag.order.map((id, i) => [id, i]));
        for (const button of buttons) button.style.order = String(ranks.get(button.dataset.childId!));
        buttons.forEach((button, i) => { if (button !== drag.button) animateFrom(button, first[i], 220); });
      }
    }
    drag.button.style.translate = shift(x - drag.grabX - drag.button.offsetLeft, y - drag.grabY - drag.button.offsetTop);
  }

  function end(event: PointerEvent<HTMLElement>, cancel: boolean) {
    const drag = tile.current;
    if (!drag || drag.finishing || event.pointerId !== drag.pointer) return;
    if (!cancel) move(event);
    if (cancel) suppressClick.current = true;
    const clicked = !cancel && !drag.active && !suppressClick.current
      && !crossedDragThreshold(drag, { x: event.clientX, y: event.clientY });
    if (!drag.active || cancel || locked) {
      clearTile();
      if (clicked) onLaunch(drag.id);
      return;
    }
    const cursor = { x: event.clientX, y: event.clientY };
    const groupId = drag.sourceGroupId;
    drag.finishing = true;
    const session = drag.session!;
    void session.drop(cursor).then(async route => {
      if (tile.current !== drag) return;
      drag.session = undefined;
      if (route.kind === "local") {
        if (!drag.button.isConnected) { clearTile(); return; }
        if (drag.remove) flushSync(() => setDetached(false));
        placeTile(drag, cursor);
        settle(drag, groupId, cursor);
        return;
      }
      clearTile();
      await commitDrop(drag.id, groupId, route, session.token);
    }).catch(e => {
      report(errorText(e));
      if (tile.current === drag) clearTile();
    });
  }

  function settle(drag: Press, groupId: string, point: { x: number; y: number }) {
    const rect = card.current!.getBoundingClientRect();
    const inside = point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom;
    const changed = inside && drag.order.some((id, i) => id !== drag.original[i]);
    const buttons = drag.buttons;
    const first = buttons.map(button => button.getBoundingClientRect());
    flushSync(() => {
      clearTile();
      if (changed) setSaved({ groupId, order: drag.order });
    });
    buttons.forEach((button, i) => animateFrom(button, first[i], button === drag.button ? 160 : 220));
    if (!changed) return;
    writes.current = trackWrite(writes.current.then(() =>
      send<number>("reorder_items", { groupId, ids: drag.order, expected: drag.original })
    )).then(revision => {
      setSaved(last => last?.order === drag.order ? { ...last, revision } : last);
    }, error => {
      setSaved(last => last?.order === drag.order ? undefined : last);
      report(errorText(error));
    });
  }
  return { grid, children, tile, pressed, lifted, detachedId: detached ? lifted : outgoing, suppressClick, clearTile, start, move, end };
}
