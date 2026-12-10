import assert from "node:assert/strict";
import test from "node:test";
import { dragDetached, dropAction, railBounds } from "../src/dragIntent.ts";
import { drawerGridIndex } from "../src/drawerIntent.ts";
import { dockGroupHit, insertionSlot } from "../src/dockWave.ts";

test("a lifted press stays attached across a scrolled rail and can leave either end", () => {
  const viewport = { left: 0, right: 300, top: 0, bottom: 220 };
  const rail = { left: -250, right: 600, top: 150, bottom: 198 };
  const bounds = railBounds(rail, viewport, false, { x: 40, y: 100 });
  assert.deepEqual(bounds, { left: 0, right: 300, top: 100, bottom: 198 });
  let detached = false;
  for (const [x, y, expected] of [
    [295, 100, false], [335, 110, false], [336, 110, true],
    [325, 110, true], [324, 110, false], [-36, 150, true], [-24, 150, false],
  ]) {
    detached = dragDetached(bounds, { x, y }, detached);
    assert.equal(detached, expected);
  }
  const vertical = railBounds({ left: 50, right: 98, top: -200, bottom: 400 }, viewport, true, { x: 130, y: 10 });
  assert.deepEqual(vertical, { left: 50, right: 130, top: 0, bottom: 220 });
});

test("drawer and rail previews produce one move with the exact destination anchor, including append", () => {
  const grid = [
    { left: 0, right: 40, top: 0, bottom: 50 }, { left: 40, right: 80, top: 0, bottom: 50 },
    { left: 0, right: 40, top: 50, bottom: 100 },
  ];
  const children = ["a", "b", "c"];
  for (const [x, y, expected] of [[5, 5, "a"], [30, 5, "b"], [0, 70, "c"], [25, 70, undefined]]) {
    const before = children[drawerGridIndex(grid, x, y, true)];
    assert.deepEqual(dropAction("tool", undefined, { kind: "move", group: "work", before }), {
      command: "move_shortcut", args: { id: "tool", sourceGroup: undefined, groupId: "work", before: expected },
    });
  }
  for (const [x, expected] of [[8, "work"], [100, "end"], [180, undefined]]) {
    const before = ["work", "end"][insertionSlot({ x, y: 15 }, false, [90, 150])];
    assert.deepEqual(dropAction("tool", "work", { kind: "move", group: null, before }), {
      command: "move_shortcut", args: { id: "tool", sourceGroup: "work", groupId: null, before: expected },
    });
  }
});

test("center release embeds, a pass beyond the group resumes reorder, and blocked drops make no write", () => {
  const group = { left: 10, right: 110, top: 20, bottom: 80 };
  const release = x => dockGroupHit({ x, y: 50 }, false, group)
    ? { kind: "move", group: "g" } : { kind: "local" };
  assert.equal(dropAction("a", undefined, release(60)).command, "move_shortcut");
  assert.equal(dropAction("a", undefined, release(111)), undefined);
  assert.equal(dropAction("g", undefined, { kind: "blocked" }), undefined);
  assert.deepEqual(dropAction("a", "g", { kind: "remove" }), {
    command: "remove_dragged_item", args: { id: "a", groupId: "g" },
  });
  assert.deepEqual(dropAction("a", "g1", { kind: "move", group: "g2" }), {
    command: "move_shortcut", args: { id: "a", sourceGroup: "g1", groupId: "g2", before: undefined },
  });
  assert.deepEqual(dropAction("a", "g1", { kind: "move", group: "g2", before: "b" }), {
    command: "move_shortcut", args: { id: "a", sourceGroup: "g1", groupId: "g2", before: "b" },
  });
});

