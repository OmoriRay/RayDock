import test from "node:test";
import assert from "node:assert/strict";
import { drawerShape } from "../src/drawerShape.ts";
import { afterDrawerExit, DrawerIntent, drawerGridIndex, drawerPhase, groupHoverStrip, morphFrame, moveDrawerTile } from "../src/drawerIntent.ts";

test("spring loading requires one uninterrupted 260ms visit to the same group", t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const intent = new DrawerIntent(260);
  const opened = [];
  const enter = id => intent.enter(id, () => false, id => opened.push(id));
  enter("quick drop");
  t.mock.timers.tick(190);
  intent.leave();
  enter("a");
  t.mock.timers.tick(120);
  enter("b");
  t.mock.timers.tick(259);
  enter("b");
  assert.deepEqual(opened, []);
  t.mock.timers.tick(1);
  enter("b");
  t.mock.timers.tick(260);
  assert.deepEqual(opened, ["b"]);
});

test("row-major insertion bisects tiles while a lifted child moves into a whole slot", () => {
  const order = ["a", "b", "c", "d", "e"];
  const slots = order.map((_, i) => ({
    left: (i % 3) * 42, right: (i % 3) * 42 + 40,
    top: Math.floor(i / 3) * 60, bottom: Math.floor(i / 3) * 60 + 60,
  }));
  assert.equal(drawerGridIndex([], 80, 0, true), 0);
  assert.equal(drawerGridIndex(slots, 110, -1, true), 0);
  assert.equal(drawerGridIndex(slots, 19, 70, true), 3);
  assert.equal(drawerGridIndex(slots, 20, 70, true), 4);
  assert.equal(drawerGridIndex(slots, 120, 10, true), 3);
  assert.equal(drawerGridIndex(slots, 110, 70, true), 5);
  const down = moveDrawerTile(order, "a", drawerGridIndex(slots, 24, 70, false));
  assert.deepEqual(down, ["b", "c", "d", "a", "e"]);
  assert.deepEqual(moveDrawerTile(down, "a", drawerGridIndex(slots, 10, 12, false)), order);
});

test("the native hover strip spans gaps between adjacent groups on both rail axes", () => {
  const a = { left: 10, top: 20, right: 70, bottom: 80 };
  assert.deepEqual(groupHoverStrip([a]), { x: 10, y: 20, width: 60, height: 60 });
  assert.deepEqual(groupHoverStrip([a, { left: 76, top: 26, right: 124, bottom: 74 }]),
    { x: 10, y: 20, width: 114, height: 60 });
  assert.deepEqual(groupHoverStrip([a, { left: 16, top: -35, right: 64, bottom: 13 }]),
    { x: 10, y: -35, width: 60, height: 115 });
});

test("only a fresh opening blooms; a switch during entry or exit snaps the shell to full opacity", () => {
  assert.equal(drawerPhase(false, false, false), "entering");
  assert.equal(drawerPhase(false, false, true), "open");
  assert.equal(drawerPhase(false, true, false), "steady");
  assert.equal(drawerPhase(true, true, true), "closing");
  assert.equal(drawerPhase(false, true, true), "steady");
});

test("one closed outline has four rounded corners and a single rounded arrow at its transform origin", () => {
  for (const [edge, base, origin] of [
    ["top", "L92 8.5", "100px 0px"], ["bottom", "L108 149.5", "100px 158px"],
    ["left", "L8.5 108", "0px 100px"], ["right", "L471.5 92", "480px 100px"],
  ]) {
    const shape = drawerShape(edge, 480, 158, 100);
    assert.equal(shape.origin, origin);
    assert.ok(shape.path.includes(base));
    assert.equal(shape.path.match(/[MAQZ]/g).sort().join(""), "AAAAMQZ");
    assert.ok(shape.path.endsWith("Z"));
    const side = edge === "left" || edge === "right" ? 158 : 480;
    assert.equal(drawerShape(edge, 480, 158, -5).offset, 30);
    assert.equal(drawerShape(edge, 480, 158, side + 5).offset, side - 30);
  }
});

test("hover waits 45 ms, switches directly and cannot reopen on a cancelled visit", t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const intent = new DrawerIntent();
  const opened = [];
  const enter = (id, switching = false) => intent.enter(id, () => false, id => opened.push(id), switching);
  enter("a");
  t.mock.timers.tick(44);
  assert.deepEqual(opened, []);
  t.mock.timers.tick(1);
  enter("b", true);
  assert.deepEqual(opened, ["a", "b"]);
  enter("c", true);
  assert.deepEqual(opened, ["a", "b", "c"]);
  enter("d");
  intent.cancel();
  enter("d");
  t.mock.timers.tick(45);
  assert.deepEqual(opened, ["a", "b", "c"]);
});

test("dragging, reorder or menu interaction suppresses pending or newly entered hover", t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const intent = new DrawerIntent();
  let blocked = true;
  const enter = () => intent.enter("a", () => blocked, () => assert.fail("unexpected open"));
  enter();
  blocked = false;
  t.mock.timers.tick(45);
  intent.leave();
  enter();
  blocked = true;
  t.mock.timers.tick(45);
  intent.leave();
  blocked = false;
  enter();
  intent.leave();
  t.mock.timers.tick(45);
});

test("re-entry cancels the pending exit; the next close acknowledges only its own generation", t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const hidden = [];
  const cancel = afterDrawerExit(2, token => hidden.push(token));
  t.mock.timers.tick(75);
  cancel();
  afterDrawerExit(4, token => hidden.push(token));
  t.mock.timers.tick(89);
  assert.deepEqual(hidden, []);
  t.mock.timers.tick(1);
  assert.deepEqual(hidden, [4]);
});

test("a chained morph starts at the painted frame and reaches every target coordinate at 170ms", () => {
  const a = { cardX: 20, cardY: 100, width: 400, height: 300, arrowOffset: 55 };
  const b = { cardX: 540, cardY: 40, width: 460, height: 340, arrowOffset: 100 };
  const c = { cardX: 100, cardY: 80, width: 420, height: 220, arrowOffset: 70 };
  const mid = morphFrame(a, b, 50);
  const fraction = (mid.cardX - a.cardX) / (b.cardX - a.cardX);
  assert.ok(fraction > .8 && fraction < 1);
  for (const key of Object.keys(a)) assert.ok(Math.abs(mid[key] - (a[key] + fraction * (b[key] - a[key]))) < 1e-8);
  assert.equal(morphFrame(mid, c, 0), mid);
  assert.equal(morphFrame(mid, c, 170), c);
});

test("leaving a previous group does not cancel a newly entered group or lock out recovery after temporary block", t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const intent = new DrawerIntent();
  const opened = [];
  let blocked = true;
  // Temporary block should not lock out subsequent hover once unblocked.
  intent.enter("openai", () => blocked, id => opened.push(id), true);
  assert.deepEqual(opened, []);
  blocked = false;
  intent.enter("openai", () => blocked, id => opened.push(id), true);
  assert.deepEqual(opened, ["openai"]);

  // Out-of-order leave from an adjacent group must not cancel the new group's pending open.
  intent.enter("next", () => false, id => opened.push(id), false);
  intent.leave("openai");
  t.mock.timers.tick(45);
  assert.deepEqual(opened, ["openai", "next"]);
});

test("switching retries after cooldown or explicit rearm, while cancelled or marked visits stay quiet", t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const intent = new DrawerIntent();
  const opened = [];
  intent.enter("openai", () => false, id => opened.push(id), true);
  // Within cooldown, repeated pointermove does not spam switch IPC.
  intent.enter("openai", () => false, id => opened.push(id), true);
  assert.deepEqual(opened, ["openai"]);
  // After cooldown, still stuck on another drawer retries once.
  t.mock.timers.tick(150);
  intent.enter("openai", () => false, id => opened.push(id), true);
  assert.deepEqual(opened, ["openai", "openai"]);
  // Explicit rearm (e.g. out-of-order drawer-view arrived for another group) switches immediately.
  intent.rearm("openai");
  intent.enter("openai", () => false, id => opened.push(id), true);
  assert.deepEqual(opened, ["openai", "openai", "openai"]);
  // Cancel prevents retry or rearm until pointer leaves.
  intent.cancel();
  intent.rearm("openai");
  t.mock.timers.tick(150);
  intent.enter("openai", () => false, id => opened.push(id), true);
  assert.deepEqual(opened, ["openai", "openai", "openai"]);
  // Mark records current already-open group so Esc dismiss does not auto-reopen on pointermove.
  intent.leave("openai");
  intent.mark("other");
  intent.enter("other", () => false, id => opened.push(id), false);
  t.mock.timers.tick(45);
  assert.deepEqual(opened, ["openai", "openai", "openai"]);
});
