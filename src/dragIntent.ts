import type { Point } from "./dockWave";

export type Bounds = Pick<DOMRect, "left" | "top" | "right" | "bottom">;
export type Route = { kind: "local" | "remove" | "blocked" } | { kind: "move"; group: string | null; before?: string | null };

// Clip a scrolled rail to its actual viewport. A press on the lifted artwork
// keeps its cross-axis lane while the user glides along the Dock.
export function railBounds(rail: Bounds, viewport: Bounds, vertical: boolean, grab?: Point): Bounds {
  const x = vertical && grab ? grab.x : rail.left;
  const y = !vertical && grab ? grab.y : rail.top;
  return {
    left: Math.max(viewport.left, Math.min(rail.left, x)),
    right: Math.min(viewport.right, Math.max(rail.right, x)),
    top: Math.max(viewport.top, Math.min(rail.top, y)),
    bottom: Math.min(viewport.bottom, Math.max(rail.bottom, y)),
  };
}

export function dragDetached(rect: Bounds, p: Point, was: boolean) {
  const dx = Math.max(rect.left - p.x, 0, p.x - rect.right);
  const dy = Math.max(rect.top - p.y, 0, p.y - rect.bottom);
  return was ? Math.hypot(dx, dy) > 24 : Math.hypot(dx, dy) >= 36;
}

export function dropAction(id: string, sourceGroup: string | undefined, route: Route) {
  if (route.kind === "move") return { command: "move_shortcut", args: { id, sourceGroup, groupId: route.group, before: route.before } };
  if (route.kind === "remove") return { command: "remove_dragged_item", args: { id, groupId: sourceGroup } };
}

