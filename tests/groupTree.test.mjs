import test from "node:test";
import assert from "node:assert/strict";
import { rangeSelection, rowGroup, treeDragTarget, treeRows } from "../src/groupTree.ts";

const top = { kind: "shortcut", id: "top", name: "Documents", path: "shell:Personal" };
const one = { kind: "shortcut", id: "one", name: "计算器", path: "calc.exe" };
const two = { kind: "shortcut", id: "two", name: "Terminal", path: "wt.exe" };
const group = { kind: "group", id: "folder", name: "工具", children: [one, two] };
const divider = { kind: "separator", id: "line" };
const items = [top, group, divider];

test("a matching group can collapse during search while its normal expansion survives", () => {
  const expanded = new Set([group.id]);
  const collapsedMatches = new Set([group.id]);
  assert.deepEqual(treeRows(items, expanded, "calc", collapsedMatches).map(row => row.item.id), [group.id]);
  assert.ok(treeRows(items, expanded, "", collapsedMatches).some(row => row.item.id === one.id));
});

test("tree search reveals matching children by name or target without changing expansion", () => {
  const ids = (query, expanded = []) => treeRows(items, new Set(expanded), query).map(r => r.item.id);
  assert.deepEqual(ids(""), ["top", "folder", "line"]);
  assert.deepEqual(ids("", ["folder"]), ["top", "folder", "one", "two", "line"]);
  assert.deepEqual(ids("CALC"), ["folder", "one"]);
  assert.deepEqual(ids("terminal"), ["folder", "two"]);
  assert.deepEqual(ids("工具"), ["folder", "one", "two"]);
  assert.deepEqual(ids("missing"), []);
});

const layout = (tree = items) => treeRows(tree, new Set(["folder"]), "")
  .map((row, i) => ({ ...row, top: i * 42, bottom: i * 42 + 40 }));
function plan(y, source = "one", ids = [source], previous, tree = items) {
  const rows = layout(tree);
  return treeDragTarget(tree, rows, new Set(ids), rows.find(row => row.item.id === source), y, previous);
}

test("group headers and expanded children resolve the same external file destination", () => {
  assert.deepEqual(layout().map(row => rowGroup(row)?.id), [undefined, "folder", "folder", "folder", undefined]);
  assert.equal(rowGroup(undefined), undefined);
});

test("a child detaches symmetrically with resistance, hysteresis and a top-level slot", () => {
  for (const [edge, sign, side, before, line] of [[42, -1, "above", "folder", "folder"], [166, 1, "below", "line", "two"]]) {
    const near = plan(edge + sign * 16);
    assert.equal(near.target.group, "folder");
    assert.ok(near.pull > 0 && near.pull < 1);
    const outside = plan(edge + sign * 22);
    assert.equal(outside.side, side);
    assert.equal(outside.target.group, undefined);
    assert.equal(outside.target.before, before);
    assert.equal(outside.target.id, line);
    assert.equal(plan(edge + sign * 9, "one", ["one"], side).side, side);
    assert.equal(plan(edge + sign * 4, "one", ["one"], side).target.group, "folder");
  }
  assert.equal(plan(215).target.before, undefined);
});

test("a child detaches below the final expanded group, including its only child", () => {
  for (const finalGroup of [group, { ...group, children: [one] }]) {
    const tree = [top, finalGroup];
    const last = layout(tree).at(-1);
    const { target } = plan(last.bottom + 24, "one", ["one"], undefined, tree);
    assert.deepEqual(target, { id: last.item.id, zone: "after", group: undefined, before: undefined });
  }
});

test("single and mixed selections resolve a destination without using a moving sibling as anchor", () => {
  assert.deepEqual(plan(60, "top").target, { id: "folder", zone: "inside", group: "folder" });
  assert.deepEqual(plan(86, "two").target, { id: "one", zone: "before", group: "folder", before: "one" });
  assert.deepEqual(plan(104, "top", ["top", "one", "line"]).target, { id: "folder", zone: "inside", group: "folder" });
  assert.deepEqual(plan(60, "line").target, { id: "folder", zone: "before", group: undefined, before: "folder" });
  assert.equal(plan(5, "one", ["one", "top"]).target.before, "folder");
  assert.equal(plan(104, "folder").target, undefined);
  assert.equal(plan(60, "line", ["line", "folder"]).target, undefined);
  assert.equal(plan(104, "line", ["line", "folder"]).target, undefined);
});

test("Shift selects a contiguous visible range in either direction", () => {
  const rows = layout();
  assert.deepEqual([...rangeSelection(rows, "line", "one")], ["one", "two", "line"]);
  assert.deepEqual([...rangeSelection(rows, "folder", "two")], ["folder", "one", "two"]);
  assert.deepEqual([...rangeSelection(rows, undefined, "one")], ["one"]);
});
