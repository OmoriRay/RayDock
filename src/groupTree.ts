import type { Group, Item } from "./model";

export type TreeRow = { item: Item; parent?: Group };
export function treeRows(items: Item[], expanded: ReadonlySet<string>, query: string, collapsedMatches?: ReadonlySet<string>): TreeRow[] {
  const text = query.trim().toLowerCase();
  const matches = (item: Item) => (item.kind === "separator" ? "分隔符" : item.kind === "group"
    ? item.name : item.name + " " + item.path).toLowerCase().includes(text);
  const rows: TreeRow[] = [];
  for (const item of items) {
    const match = matches(item);
    if (item.kind !== "group") { if (match) rows.push({ item }); continue; }
    const children = match ? item.children : item.children.filter(matches);
    if (!match && !children.length) continue;
    rows.push({ item });
    if (text ? !collapsedMatches?.has(item.id) : expanded.has(item.id)) rows.push(...children.map(child => ({ item: child, parent: item })));
  }
  return rows;
}

export type RowBounds = TreeRow & { top: number; bottom: number };
export type TreeTarget = { id: string; zone: "before" | "inside" | "after"; group?: string; before?: string };
export type DetachSide = "above" | "below";

export function rowGroup(row?: TreeRow) {
  return row?.parent ?? (row?.item.kind === "group" ? row.item : undefined);
}

export function rangeSelection(rows: TreeRow[], anchor: string | undefined, id: string) {
  const start = rows.findIndex(row => row.item.id === anchor);
  const end = rows.findIndex(row => row.item.id === id);
  return new Set((start < 0 ? rows.slice(end, end + 1) : rows.slice(Math.min(start, end), Math.max(start, end) + 1))
    .map(row => row.item.id));
}

// Rows stay in their original layout while the lifted preview follows the pointer.
export function treeDragTarget(items: Item[], rows: RowBounds[], ids: ReadonlySet<string>, source: TreeRow,
  y: number, previous?: DetachSide): { target?: TreeTarget; side?: DetachSide; pull?: number } {
  function slot(row: TreeRow, after: boolean, topLevel = false): TreeTarget {
    const group = topLevel ? undefined : row.parent;
    const item = topLevel ? row.parent ?? row.item : row.item;
    const siblings = group?.children ?? items;
    const index = siblings.findIndex(i => i.id === item.id) + Number(after);
    const before = siblings.slice(index).find(i => !ids.has(i.id))?.id;
    const line = after && item.kind === "group" ? rows.filter(r => r.parent?.id === item.id).at(-1)?.item : undefined;
    return { id: line?.id ?? item.id, zone: after ? "after" : "before", group: group?.id, before };
  }

  let side: DetachSide | undefined;
  if (source.parent && ids.size === 1) {
    const header = rows.find(r => r.item.id === source.parent!.id)!;
    const last = rows.filter(r => r.parent?.id === header.item.id).at(-1)!;
    const above = header.top - y;
    const below = y - last.bottom;
    side = above >= (previous === "above" ? 6 : 22) ? "above"
      : below >= (previous === "below" ? 6 : 22) ? "below" : undefined;
    if (!side && (y < header.bottom || below > 0)) {
      const first = rows.find(r => r.parent?.id === header.item.id)!;
      const distance = Math.max(0, above, below);
      return { target: slot(below > 0 ? last : first, below > 0), pull: distance / (distance + 18) };
    }
    // Reserve a reachable slot beside the group even when adjacent rows touch it.
    if (side && Math.max(above, below) < 38) return { target: slot(header, side === "below", true), side };
  }

  if (y < rows[0].top) return { target: slot(rows[0], false, true), side };
  const last = rows[rows.length - 1];
  if (y > last.bottom) return { target: slot(last, true, true), side };
  const row = rows.find(r => y <= r.bottom)!;
  const fraction = (y - row.top) / (row.bottom - row.top);
  const group = rowGroup(row);
  const canEmbed = ids.size > 1 ? items.some(item => (item.kind === "shortcut" && ids.has(item.id))
    || (item.kind === "group" && item.children.some(child => ids.has(child.id)))) : source.item.kind === "shortcut";
  if (group) {
    if (row.parent && ids.size === 1) return canEmbed ? { target: slot(row, fraction >= .5), side } : {};
    if (row.parent || (fraction >= .22 && fraction <= .78)) {
      if (canEmbed) return { target: { id: group.id, zone: "inside", group: group.id }, side };
      if (ids.size > 1) return {};
    }
  }
  return { target: slot(row, fraction >= .5, true), side };
}
