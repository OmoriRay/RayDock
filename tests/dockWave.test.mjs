import { dragDetached } from "../src/dragIntent.ts";
import { waveLift } from "../src/dockWave.ts";
import assert from "node:assert/strict";
import test from "node:test";
import { advanceWaveRamp, dockGroupHit, dockHoverBounds, inBounds, inWaveShelf, insertionSlot, partOffset, baseSlots, crossedDragThreshold, dragCenter, waveGeometry, wavePointer, waveStrength } from "../src/dockWave.ts";

test("32 px shortcuts magnify on each axis and stay expanded when hovered above the base rail", () => {
  const iconSize = 32;
  const gap = 10;
  const extent = (iconSize + gap) * 2.4;
  const baseStart = 40;
  const center = baseStart + iconSize / 2;
  const viewport = { left: 0, top: 0, right: 200, bottom: 200 };

  for (const vertical of [false, true]) {
    const rail = vertical
      ? { left: 70, right: 70 + iconSize, top: baseStart, bottom: baseStart + iconSize }
      : { left: baseStart, right: baseStart + iconSize, top: 70, bottom: 70 + iconSize };
    const at = (along, across, overShortcut = false) => wavePointer(
      vertical ? { x: across, y: along } : { x: along, y: across },
      viewport, rail, baseStart, iconSize, vertical, overShortcut,
    );

    const peak = waveStrength(at(center, 86), center, extent);
    assert.equal(iconSize + peak * iconSize * (1.45 - 1), 46.4);
    assert.equal(waveStrength(at(center, 60, true), center, extent), peak);
    assert.ok(waveStrength(at(baseStart - 3, 86, true), center, extent) > 0);
    assert.equal(waveStrength(at(center, 60), center, extent), 0);
    assert.equal(waveStrength(at(center, 200, true), center, extent), 0);
  }
});

test("a captured press on the lifted area tolerates small movement at release", () => {
  const press = { x: 56, y: 60 };
  const restingTop = 70;
  const liftedTop = 50;
  const liftedSize = 46.4;
  const pressedTop = liftedTop + liftedSize * (1 - 0.88) / 2;
  const edgePress = { x: press.x, y: liftedTop + 1 };

  assert.ok(press.y < restingTop);
  assert.ok(edgePress.y < pressedTop);
  assert.equal(crossedDragThreshold(edgePress, edgePress), false);
  assert.equal(crossedDragThreshold(press, { x: 59, y: 64 }), false);
  assert.equal(crossedDragThreshold(press, { x: 56, y: 66 }), true);
});

test("drag follows the grab point through mixed slots and resists both rail ends", () => {
  // Two 48px shortcuts and a 16px separator, with two 8px gaps.
  const center = (pointer, half, motion = true) => dragCenter(pointer, 140, 128, half, 0, 440, motion);
  for (const half of [24, 8]) {
    const first = 140 + half;
    const last = 268 - half;
    for (const pointer of [first, 180, 210, last]) assert.equal(center(pointer, half), pointer);
    assert.equal(center(first - 16, half), first - 8);
    assert.equal(center(last + 16, half), last + 8);
    assert.ok(center(-10000, half) >= first - 16);
    assert.ok(center(10000, half) <= last + 16);
    assert.equal(center(-10000, half, false), first);
    assert.equal(center(10000, half, false), last);
  }
});

test("a scrolled drag stays inside the fade mask including artwork radius", () => {
  const center = pointer => dragCenter(pointer, -200, 800, 32, 10, 300, true);
  assert.equal(center(-500), 10 + 24 + 32);
  assert.equal(center(125), 125);
  assert.equal(center(1000), 310 - 24 - 32);
});

test("mixed base slot centers follow order, padding and scroll without magnified dimensions", () => {
  assert.deepEqual(baseSlots([48, 16, 48], 8, 10, 440, 120).centers, [190, 230, 270]);
  assert.deepEqual(baseSlots([16, 48, 48], 8, -60, 200, 120).centers, [68, 108, 164]);
});

test("one-pixel sweep across mixed slots keeps distant icons and the shelf steady", () => {
  const sizes = [52, 52, 16, 52, 52, 52, 52, 52, 16, 52, 52, 16, 52, 52, 52, 52, 52];
  const { centers, baseStart, baseLength } = baseSlots(sizes, 10, 71.99, 0, 0);
  const extent = 62 * 2.4;
  const end = baseStart + baseLength;
  let previousLeft = -Infinity;
  let previousRight = Infinity;
  for (let x = Math.ceil(baseStart + extent + sizes[0]); x < end; x++) {
    const wave = waveGeometry(centers, sizes, baseStart, baseLength, x, extent, 1, 1.6);
    assert.equal(wave.cells[0].scale, 1);
    const left = centers[0] + wave.cells[0].offset;
    assert.ok(left >= previousLeft - 1e-10 && (previousLeft === -Infinity || left - previousLeft <= .31));
    assert.ok(wave.spread <= previousRight + 1e-10);
    if (x < end - extent) {
      assert.ok(Math.abs(left - (centers[0] - extent * .3)) < 1e-10);
      assert.ok(Math.abs(wave.spread - extent * .6) < 1e-10);
    }
    for (let i = 1; i < sizes.length; i++) {
      const previous = centers[i - 1] + wave.cells[i - 1].offset + sizes[i - 1] * wave.cells[i - 1].scale / 2;
      const next = centers[i] + wave.cells[i].offset - sizes[i] * wave.cells[i].scale / 2;
      assert.ok(next - previous >= 10 - 1e-10);
    }
    previousLeft = left;
    previousRight = wave.spread;
  }
});

test("wave enter and exit stay monotonic at 15 fps even after idling at either endpoint", () => {
  const ramp = { amount: 0, from: 0, target: 0, startedAt: 0 };
  const frames = (target, start) => [12, 66, 132, 150].map(offset => {
    const running = advanceWaveRamp(ramp, target, start + offset, start);
    const { cells, spread } = waveGeometry([24], [48], 0, 48, 24, 100, ramp.amount, 1.6);
    return { amount: ramp.amount, scale: cells[0].scale, spread, running };
  });
  const enter = frames(1, 5000);
  const exit = frames(0, 9000);
  for (const [target, samples] of [[1, enter], [0, exit]]) {
    assert.ok(Math.abs(samples[0].amount - (1 - target)) < .2);
    assert.ok(samples[1].amount > .15 && samples[1].amount < .85);
    assert.equal(samples.at(-1).amount, target);
    assert.equal(samples.at(-1).running, false);
    for (const metric of ["amount", "scale", "spread"]) {
      for (let i = 1; i < samples.length; i++) {
        assert.ok(target ? samples[i][metric] > samples[i - 1][metric] : samples[i][metric] < samples[i - 1][metric]);
      }
    }
  }
  assert.equal(exit.at(-1).scale, 1);
  assert.equal(exit.at(-1).spread, 0);
});

test("wave retargets from the displayed amount when the cursor returns mid-exit", () => {
  const ramp = { amount: 1, from: 0, target: 1, startedAt: 0 };
  advanceWaveRamp(ramp, 0, 1064, 1048);
  const onScreen = ramp.amount;
  assert.ok(onScreen > 0 && onScreen < 1);
  assert.equal(advanceWaveRamp(ramp, 1, 1075, 1075), true);
  assert.equal(ramp.amount, onScreen);
  advanceWaveRamp(ramp, 1, 1091, 1075);
  assert.ok(ramp.amount > onScreen && ramp.amount < 1);
  assert.equal(advanceWaveRamp(ramp, 1, 1225, 1075), false);
  assert.equal(ramp.amount, 1);
});

test("painted hover margins keep icon gaps interactive and follow the shelf silhouette", () => {
  const icons = { left: 84, right: 812, top: 380, bottom: 462 };
  const bounds = dockHoverBounds(icons, "bottom");
  assert.deepEqual(bounds, { left: 80, right: 816, top: 373, bottom: 469 });
  assert.ok(inBounds({ x: 813, y: 405 }, bounds));
  assert.ok(!inBounds({ x: 817, y: 405 }, bounds));
  assert.ok(!inBounds({ x: 79, y: 405 }, bounds));
  assert.ok(!inBounds({ x: 402, y: 372 }, bounds));
  for (let x = icons.left; x < icons.right; x++) {
    assert.ok(inBounds({ x, y: 424 }, bounds));
  }
  assert.deepEqual(dockHoverBounds(icons, "left"), { left: 77, right: 819, top: 376, bottom: 466 });
  const shelf = { shape: "perspective", outline: [[104, 438], [792, 438], [824, 474], [72, 474]] };
  const wave = { vertical: false, center: 448, scale: 1.1 };
  // The front lip is visible below the icon but cannot extend the hover region above it.
  assert.ok(inWaveShelf({ x: 860, y: 473 }, shelf, wave));
  assert.ok(!inWaveShelf({ x: 860, y: 405 }, shelf, wave));
  assert.ok(!inWaveShelf({ x: 870, y: 473 }, shelf, wave));
});

test("external file drops negotiate copy or link without requesting a file move", async () => {
  const { fileDropEffect } = await import("../src/fileDrop.ts");
  for (const allowed of ["all", "uninitialized", "copy", "copyLink", "copyMove"]) assert.equal(fileDropEffect(allowed), "copy");
  for (const allowed of ["link", "linkMove"]) assert.equal(fileDropEffect(allowed), "link");
  for (const allowed of ["move", "none"]) assert.equal(fileDropEffect(allowed), "none");
});

test("external insertion bisects each cell along the dock axis, including both ends", () => {
  for (const vertical of [false, true]) {
    for (const [coordinate, expected] of [[-1,0],[19,0],[20,1],[34,1],[45,2],[99,2]]) {
      const point = vertical ? {x: 999, y: coordinate} : {x: coordinate, y: 999};
      assert.equal(insertionSlot(point, vertical, [20,45]), expected);
      assert.equal(insertionSlot(point, vertical, []), 0);
    }
  }
});

test("external gap offsets reserve one pitch and relax to zero", () => {
  for (const [slot, expected] of [[null,[0,0]],[0,[24,24]],[1,[-24,24]],[2,[-24,-24]]]) {
    assert.deepEqual([0,1].map(index => partOffset(index, slot, 48)), expected);
  }
});

test("physical detach uses the nearest point on the card, including corners", () => {
  const rect = { left: 10, right: 110, top: 20, bottom: 120 };
  for (const [x,y] of [[-26,40],[146,40],[20,-16],[20,156]]) {
    assert.equal(dragDetached(rect,{x,y},false), true);
  }
  const at = (x,y,p) => dragDetached(rect,{x,y},p);
  assert.equal(at(145,40,false),false);
  assert.equal(at(135,40,true),true);
  assert.equal(at(134,40,true),false);
  assert.equal(at(50,50,true),false);
  assert.equal(at(140,144,false),true);
});

test("group drop zones follow the middle 64% of the lifted icon on either Dock axis", () => {
  for (const vertical of [false, true]) {
    const rect = vertical ? { top: 100, bottom: 150, left: 20, right: 70 }
      : { left: 100, right: 150, top: 20, bottom: 70 };
    const hit = (axis, cross, entry) => dockGroupHit(vertical ? { x: cross, y: axis } : { x: axis, y: cross }, vertical, rect, entry);
    assert.equal(hit(109, 50), true);
    assert.equal(hit(141, 50), true);
    assert.equal(hit(108, 50), false);
    assert.equal(hit(142, 50), false);
    assert.equal(hit(125, 19), false);
    assert.equal(hit(102, 50, 102), true);
    assert.equal(hit(105, 50, 102), false);
  }
});

test("native file-drop bridge uses the final pointer target and passes the original files", async t => {
  const { listenForFileDrops } = await import("../src/fileDrop.ts");
  const doc = new EventTarget();
  const sent = [];
  const hover = [];
  const files = [new File(["shortcut"], "Example.lnk")];
  const original = [globalThis.document, globalThis.window];
  globalThis.document = doc;
  globalThis.window = { clearTimeout, chrome: { webview: {
    postMessageWithAdditionalObjects: (message, objects) => sent.push([message, objects]),
  } } };
  const stop = listenForFileDrops(active => hover.push(active), assert.fail, e => e.targetLocation);
  t.after(() => {
    stop();
    if (original[0] === undefined) delete globalThis.document; else globalThis.document = original[0];
    if (original[1] === undefined) delete globalThis.window; else globalThis.window = original[1];
  });
  function dispatch(type, targetLocation, effectAllowed = "copy") {
    const event = Object.assign(new Event(type, { cancelable: true }), {
      targetLocation, dataTransfer: { files, types: ["Files"], effectAllowed },
    });
    doc.dispatchEvent(event);
    assert.ok(event.defaultPrevented);
  }
  dispatch("dragover", { before: "top" });
  dispatch("drop", { group: "folder" });
  dispatch("drop", { group: "folder", before: "child" });
  dispatch("drop", { before: "top" });
  dispatch("drop", undefined);
  dispatch("drop", undefined, "move");
  assert.deepEqual(sent.map(([message]) => message), ["raydock:file-drop/group/folder",
    "raydock:file-drop/group/folder/child", "raydock:file-drop/top", "raydock:file-drop/"]);
  assert.ok(sent.every(([, objects]) => objects === files));
  assert.deepEqual(hover, [true, false, false, false, false]);
});

test("drawer drops recheck the painted card and bind the group at drop time", async t => {
  const { drawerDropTarget, listenForFileDrops } = await import("../src/fileDrop.ts");
  const doc = new EventTarget();
  const sent = [], hover = [], files = [new File(["test"], "file.txt")];
  const original = [globalThis.document, globalThis.window];
  globalThis.document = doc;
  globalThis.window = { clearTimeout, chrome: { webview: {
    postMessageWithAdditionalObjects: (message, objects) => sent.push([message, objects]),
  } } };
  let group = "a";
  let rect = { left: 100, right: 300, top: 20, bottom: 80 };
  const stop = listenForFileDrops(active => hover.push(active), assert.fail,
    event => drawerDropTarget(rect, group, event.clientX, event.clientY));
  t.after(() => {
    stop();
    if (original[0] === undefined) delete globalThis.document; else globalThis.document = original[0];
    if (original[1] === undefined) delete globalThis.window; else globalThis.window = original[1];
  });
  function at(type, x, y) {
    const dataTransfer = { types: ["Files"], files, effectAllowed: "copy" };
    doc.dispatchEvent(Object.assign(new Event(type, { cancelable: true }), { clientX: x, clientY: y, dataTransfer }));
    return dataTransfer.dropEffect;
  }
  assert.equal(at("dragenter", 99, 20), "none");
  assert.equal(at("dragover", 100, 20), "copy");
  assert.equal(at("dragover", 300, 79), "none");
  assert.equal(at("drop", 100, 80), "none");
  assert.equal(at("dragenter", 150, 40), "copy");
  rect = { left: 300, right: 500, top: 50, bottom: 150 };
  group = "b";
  assert.equal(at("drop", 150, 40), "none");
  assert.equal(at("drop", 305, 55), "copy");
  group = undefined;
  assert.equal(at("drop", 305, 55), "none");
  assert.deepEqual(sent, [["raydock:file-drop/group/b", files]]);
  assert.deepEqual(hover, [true, false, true, false, false]);
});
test("magnification keeps the outer artwork edge within the resting rail", () => {
  for (const growth of [0, 8, 32, 81.6]) {
    for (const lift of [0, 6, 24]) {
      assert.ok(growth / 2 - waveLift(growth, lift) <= 0);
      assert.ok(waveLift(growth, lift) >= lift);
    }
  }
});
