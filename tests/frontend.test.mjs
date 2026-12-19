import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { setImmediate as tick } from "node:timers/promises";
import * as React from "react";
import * as jsx from "react/jsx-runtime";
import ts from "typescript";
import * as dockWave from "../src/dockWave.ts";
import * as dragIntent from "../src/dragIntent.ts";
import * as drawerIntent from "../src/drawerIntent.ts";
import * as customCss from "../src/customCss.ts";
import * as iconShape from "../src/iconShape.ts";
import { SettingsWrites } from "../src/settingsWrites.ts";

// Exercise the actual handlers without mounting WebView2. Each render reuses hook slots,
// so tests can flush before React has rendered a blur event's state update.
function fixture() {
  let index = 0;
  const slots = [];
  const ref = current => slots[index++] ??= { current };
  function memo(fn, deps) {
    const slot = ref();
    if (!slot.deps || !deps.every((v, i) => Object.is(v, slot.deps[i]))) {
      slot.current = fn();
      slot.deps = deps;
    }
    return slot.current;
  }
  function effect(run, deps) {
    const slot = ref();
    if (deps && slot.deps && deps.every((v, i) => Object.is(v, slot.deps[i]))) return;
    slot.stop?.();
    slot.stop = run();
    slot.deps = deps;
  }
  const react = {
    ...React, useRef: ref, useId: () => "field", useCallback: (fn, deps) => memo(() => fn, deps), useMemo: memo,
    useEffect: effect, useLayoutEffect: effect,
    useState(initial) {
      const state = ref(typeof initial === "function" ? initial() : initial);
      return [state.current, next => { state.current = typeof next === "function" ? next(state.current) : next; }];
    },
    useEffectEvent(fn) {
      const latest = ref(fn);
      latest.current = fn;
      return (...args) => latest.current(...args);
    },
  };
  const media = Object.assign(new EventTarget(), { matches: false });
  const window = Object.assign(new EventTarget(), { matchMedia: () => media, devicePixelRatio: 1 });
  const globals = { window, devicePixelRatio: 1, matchMedia: window.matchMedia, cancelAnimationFrame() {},
    document: Object.assign(new EventTarget(), { body: {}, documentElement: { dataset: {} } }) };
  const model = { useEvent() {}, useCommandState() {}, iconBorderRadius() {}, iconSource() {}, imageSource: path => path, errorText: String };
  const modules = {
    react, "react/jsx-runtime": jsx, "react-dom": { flushSync: fn => fn() },
    "./model": model, "./settingsWrites": { SettingsWrites }, "./customCss": customCss,
    "./windowFlush": { trackWrite: p => p, commitFocusedInput() {}, windowFlush: {} },
    "./dockWave": dockWave, "./dragIntent": dragIntent, "./drawerIntent": drawerIntent, "./iconShape": iconShape,
    "./IconLibrary": { iconPixels: async () => undefined },
  };
  function load(file, expose = "") {
    const source = readFileSync(new URL("../src/" + file, import.meta.url), "utf8");
    const { outputText } = ts.transpileModule(source + "\nexport {" + expose + "};", {
      fileName: file, compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX },
    });
    const out = {};
    new Function("exports", "require", ...Object.keys(globals), outputText)(out, id => modules[id] ?? {}, ...Object.values(globals));
    return out;
  }
  return { load, modules, model, window, globals, render(fn, props) { index = 0; return fn(props); },
    unmount() { for (const slot of slots) slot.stop?.(); } };
}

function nodes(tree) {
  if (Array.isArray(tree)) return tree.flatMap(nodes);
  return tree?.props ? [tree, ...nodes(tree.props.children)] : [];
}
const find = (tree, match) => nodes(tree).find(node => match(node.props)).props;

test("changing hover and drawer callbacks keeps the existing native subscription", async () => {
  const f = fixture();
  const listeners = [], events = [];
  f.modules["@tauri-apps/api/event"] = { listen: async (_, listener) => { listeners.push(listener); return () => {}; } };
  const { useEvent } = f.load("model.ts");
  for (const generation of [1, 2, 3]) {
    f.render(() => useEvent("dock-hover-leave", () => events.push(generation), () => {}));
    listeners[0]({ payload: null });
  }
  f.unmount();
  listeners[0]({ payload: null });
  assert.deepEqual(events, [1, 2, 3]);
  assert.equal(listeners.length, 1);
});

test("drag surfaces serialize, coalesce stale frames and read scroll geometry after capture", async () => {
  const f = fixture();
  const calls = [], first = Promise.withResolvers();
  let frame, top = 0;
  f.globals.requestAnimationFrame = fn => { frame = fn; return 1; };
  f.model.send = (_, { surface }) => { calls.push(surface.bounds.top); return first.promise; };
  const { useDragSurface } = f.load("physicalDrag.ts");
  const render = () => f.render(() => useDragSurface(() => ({ bounds: { top } }), () => {}, assert.fail));
  render();
  top = 10; render();
  top = 20; render();
  assert.deepEqual(calls, [0]);
  first.resolve();
  await tick();
  top = 30;
  f.window.dispatchEvent(new Event("scroll"));
  assert.deepEqual(calls, [0, 20]);
  top = 40; frame();
  assert.deepEqual(calls, [0, 20, 40]);
  f.unmount();
});

test("removal stays hidden until committed revision, cancellation and failure restore immediately", async () => {
  for (const result of [8, null, Error("failed")]) {
    const f = fixture(), save = Promise.withResolvers();
    f.model.send = (command, args) => {
      assert.equal(command, "remove_dragged_item");
      assert.equal(args.token, "token");
      return save.promise;
    };
    const { useDropCommit } = f.load("physicalDrag.ts");
    const done = f.render(useDropCommit, 6).commitDrop("id", undefined, { kind: "remove" }, "token");
    assert.equal(f.render(useDropCommit, 6).outgoing, "id");
    if (result instanceof Error) {
      save.reject(result);
      await assert.rejects(done, /failed/);
    } else {
      save.resolve(result);
      await done;
    }
    assert.equal(f.render(useDropCommit, 7).outgoing, result === 8 ? "id" : undefined);
    assert.equal(f.render(useDropCommit, 8).outgoing, undefined);
  }
});

test("long rails cover the entire wave and a zero-sized perspective viewBox skips sampling", () => {
  const f = fixture();
  f.globals.ResizeObserver = class { observe() {} disconnect() {} };
  f.globals.getComputedStyle = () => ({ width: "50", columnGap: "0" });
  const box = { left: 0, top: 0, right: 500, bottom: 50, width: 500, height: 50 };
  const current = Object.assign(new EventTarget(), {
    getBoundingClientRect: () => box,
    querySelectorAll: () => Array(10).fill({ classList: { contains: () => false } }),
    querySelector: () => ({ getTotalLength: () => 20, ownerSVGElement: { viewBox: { baseVal: { width: 0, height: 20 } } } }),
  });
  let sent;
  f.model.send = async (_, { regions }) => { sent = regions; };
  const { useDockHitRegions } = f.load("dockHitRegions.ts");
  useDockHitRegions({ current }, { current }, { current }, {
    edge: "bottom", shape: "perspective", shelfVisible: true, extent: 100, zoom: 1.5, reach: 20, report: assert.fail,
  });
  assert.equal(sent.shelf, null);
  assert.deepEqual([sent.expanded.left, sent.expanded.right], [-29, 529]);
});

test("typed shortcut radius is dirty and saved even before a blur rerender", async () => {
  const f = fixture(), flushRef = {};
  let saved;
  f.model.send = async (_, { draft }) => { saved = draft; return {}; };
  const { Editor } = f.load("ShortcutsManager.tsx", "Editor");
  const form = f.render(Editor, {
    initial: { id: "a", name: "A", path: "a.exe", args: "", workingDir: "", iconShape: "rounded", iconRadius: 1 },
    snapshot: { config: { settings: {} } }, savingEditor: {}, flushRef, onSaved() {}, report() {},
  });
  const radius = find(form, p => p.icon === "radius");
  const ui = fixture();
  const slider = ui.render(ui.load("SettingsUi.tsx").IosSliderRow, radius);
  const input = find(slider, p => p.inputMode === "decimal");
  input.onChange({ currentTarget: { value: "19" } });
  input.onBlur();
  await flushRef.current();
  assert.equal(saved.iconRadius, 19);
});

test("empty new targets allow navigation, and late picker results cannot allocate object URLs", async () => {
  const f = fixture(), flushRef = {}, picker = Promise.withResolvers();
  const calls = [];
  f.model.send = command => { calls.push(command); return picker.promise; };
  f.globals.URL = { createObjectURL: assert.fail };
  const { Editor } = f.load("ShortcutsManager.tsx", "Editor");
  const form = f.render(Editor, { icon: "chosen.svg", snapshot: { config: { settings: {} } }, flushRef, report: assert.fail });
  assert.equal(find(form, p => p.id === "shortcut-path").required, true);
  await flushRef.current();
  find(form, p => p.children === "选文件").onClick();
  f.unmount();
  picker.resolve(["target", "name", [1]]);
  await tick();
  assert.deepEqual(calls, ["pick_target"]);
});

test("shortcut pickers and Explorer use the current editor paths", () => {
  const f = fixture(), calls = [];
  f.model.send = async (command, args) => { calls.push([command, args]); };
  const { Editor } = f.load("ShortcutsManager.tsx", "Editor");
  const render = () => f.render(Editor, { snapshot: { config: { settings: {} } }, flushRef: {}, report: assert.fail });
  const change = (id, value) => find(render(), p => p.id === id).onChange({ target: { value } });
  const button = label => find(render(), p => p.children === label);
  for (const value of ["  ", " https://example.com", "SHELL:AppsFolder"]) {
    change("shortcut-path", value);
    assert.equal(button("打开位置").disabled, true);
  }
  const path = "D:\\Apps\\Tool.exe";
  change("shortcut-path", path);
  assert.equal(button("打开位置").disabled, false);
  for (const label of ["选文件", "选文件夹", "打开位置", "浏览"]) button(label).onClick();
  change("working-dir", "D:\\Data");
  button("浏览").onClick();
  assert.deepEqual(calls, [
    ["pick_target", { folder: false, initialDir: path }],
    ["pick_target", { folder: true, initialDir: path }],
    ["open_target_location", { path }],
    ["pick_folder", { initialDir: path }],
    ["pick_folder", { initialDir: "D:\\Data" }],
  ]);
});

test("group flush waits for the latest icon and shape, ignoring a superseded decode", async () => {
  const f = fixture(), flushRef = {}, first = Promise.withResolvers(), saving = Promise.withResolvers();
  const calls = [];
  f.modules["./IconLibrary"].iconPixels = path => path === "old" ? first.promise : Promise.resolve(path);
  f.model.send = async (_, { edit }) => { calls.push(edit); if (edit.kind === "icon") await saving.promise; };
  const { GroupEditor } = f.load("GroupEditor.tsx");
  const render = () => f.render(GroupEditor, { group: { id: "g" }, settings: {}, flushRef, report: assert.fail, accept() {} });
  find(render(), p => p.children === "更换图标").onClick();
  const form = render();
  const pick = find(form, p => p.embedded).onPick;
  pick("old");
  await tick();
  pick("new");
  find(form, p => p.ariaLabel === "分组图标形状").onChange("rounded");
  let done = false;
  const flush = flushRef.current().then(() => { done = true; });
  first.resolve("old");
  await tick();
  assert.deepEqual(calls, [{ kind: "icon", path: "new", pixels: "new" }]);
  assert.equal(done, false);
  saving.resolve();
  await flush;
  assert.equal(calls[1].kind, "shape");
});

test("library assignment stays outside scrolling content and backup locks tabs until completion", async () => {
  const f = fixture(), picker = Promise.withResolvers();
  f.model.send = () => picker.promise;
  f.modules["./SettingsUi"] = { OverlayScrollbar: "scroll" };
  const { Settings } = f.load("Settings.tsx");
  const props = { snapshot: { config: { items: [], settings: {} } }, report: assert.fail };
  const render = () => f.render(Settings, props);
  async function navigate(label) {
    find(render(), p => p.children?.[1] === label).onClick();
    await tick();
  }
  await navigate("图标库");
  find(render(), p => p.onPick).onPick("icon.svg");
  const tree = nodes(render());
  const bar = tree.find(node => node.props.className === "assign-icon");
  assert.ok(find(bar, p => p.autoOpen));
  assert.ok(tree.indexOf(bar) < tree.findIndex(node => node.type === "scroll"));
  await navigate("行为");
  find(render(), p => p.backup).backup.props.run("import");
  await tick();
  assert.equal(render().props.inert, true);
  picker.resolve(null);
  await tick();
  assert.equal(render().props.inert, false);
});

test("explicit placement clears custom coordinates and the edge slider debounces", () => {
  const f = fixture(), changes = [];
  f.model.send = async () => [];
  const { Behavior } = f.load("Settings.tsx", "Behavior");
  const tree = f.render(Behavior, { value: {}, update: (...args) => changes.push(args) });
  find(tree, p => p.icon === "edgeOffset").onChange(3.5);
  find(tree, p => p.label === "屏幕边缘").onChange("left");
  find(tree, p => p.ariaLabel === "显示器").onChange("");
  assert.deepEqual(changes, [[{ edgeOffset: 3.5, customPos: null }, true],
    [{ edge: "left", customPos: null }], [{ monitor: null, customPos: null }]]);
});

test("CSS overflow clears after external reset and malformed CSS reports a separate alert", () => {
  const f = fixture();
  const { CustomCssEditor } = f.load("Settings.tsx", "CustomCssEditor");
  const render = value => f.render(CustomCssEditor, { value, update: assert.fail });
  const status = value => find(render(value), p => p.id === "custom-css-size");
  find(render(" "), p => p.rows).onChange({ target: { value: "x".repeat(65537) } });
  assert.match(status(" ").children, /64 KB/);
  render("");
  assert.equal(status("").role, undefined);
  assert.match(status(".shelf {").children, /无法解析/);
});

test("icon import rasterizes SVGs with no intrinsic width or height at 256 square", async () => {
  const f = fixture();
  f.globals.Image = class { naturalWidth = 0; naturalHeight = 12; async decode() {} };
  f.globals.document.createElement = () => ({ getContext: () => ({
    drawImage() {}, getImageData: (_, __, width, height) => ({ width, height, data: [1] }),
  }) });
  assert.deepEqual(await f.load("IconLibrary.tsx").iconPixels("a.svg"), { width: 256, height: 256, rgba: [1] });
});

test("drawer close leaves detached tiles alone until the opening changes", async () => {
  const f = fixture(), tile = {};
  let update, clears = 0;
  f.modules["@tauri-apps/api/event"] = { listen: async (_, callback) => { update = callback; } };
  f.modules["./physicalDrag"] = { useDragSurface() {} };
  f.modules["./useFileDrop"] = { useFileDrop: () => false };
  const clearTile = () => { clears++; };
  f.modules["./useDrawerTiles"] = { useDrawerTiles: () => ({ tile, clearTile, children: [] }) };
  f.modules["./drawerIntent"] = { ...drawerIntent, afterDrawerExit() {} };
  f.model.send = async () => null;
  const { GroupDrawer } = f.load("GroupDrawer.tsx");
  const props = { snapshot: { config: { items: [{ kind: "group", id: "g" }], settings: {} } }, report: assert.fail };
  const show = (opening, closing) => {
    update({ payload: { opening, closing, id: "g", band: {}, continuous: true } });
    f.render(GroupDrawer, props);
  };
  f.render(GroupDrawer, props);
  show(1, false);
  tile.current = { remove: true };
  clears = 0;
  show(1, true);
  assert.equal(clears, 0);
  show(2, false);
  assert.equal(clears, 1);
  tile.current.remove = false;
  show(2, true);
  assert.equal(clears, 2);
});

test("Dock restarts the 3500 ms timeout for identical errors and cancels it on clear or unmount", t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const f = fixture();
  f.globals.location = { search: "" };
  f.globals.document.getElementById = () => ({});
  f.globals.document.documentElement.style = { setProperty() {} };
  f.modules["react-dom/client"] = { createRoot: () => ({ render() {} }) };
  f.modules["./windowFlush"].registerWindowFlush = async () => {};
  f.model.uiFonts = { modern: { family: "test" } };
  f.model.useCommandState = () => ({ config: { settings: {} } });
  const { App } = f.load("main.tsx", "App");
  const render = () => find(f.render(App), p => p.report);
  const { report } = render();
  report("missing");
  assert.equal(render().message, "missing");
  t.mock.timers.tick(3000);
  report("missing");
  render();
  t.mock.timers.tick(3499);
  assert.equal(render().message, "missing");
  t.mock.timers.tick(1);
  assert.equal(render().message, "");

  const clear = t.mock.method(globalThis, "clearTimeout");
  report("first");
  render();
  report("");
  assert.equal(render().message, "");
  assert.equal(clear.mock.callCount(), 1);
  report("second");
  render();
  f.unmount();
  assert.equal(clear.mock.callCount(), 2);
});

function dockFixture() {
  const f = fixture(), calls = [];
  let read, preview, cancelled = 0, style, paint;
  const rect = (left, width) => ({ left, right: left + width, top: 0, bottom: 50, height: 50, width });
  const cells = ["a", "g"].map((id, i) => ({
    dataset: { cell: id }, classList: { contains: () => false }, hasAttribute: name => Boolean(find(tree, p => p["data-cell"] === id)[name]),
    style: { setProperty() {}, getPropertyValue: () => "", removeProperty() { delete this.translate; } },
    getBoundingClientRect: () => rect(i * 50, 50),
    querySelector: () => ({ getBoundingClientRect: () => i === 1 ? rect(90, 100) : rect(0, 50) }),
  }));
  const layout = { current: { cells, expanded: null, resting: rect(0, 100), viewport: rect(0, 300),
    sizes: [50, 50], centers: [25, 75], baseStart: 0, baseLength: 100 } };
  Object.assign(f.globals, { innerWidth: 300, innerHeight: 200, requestAnimationFrame: callback => { paint = callback; return 1; } });
  Object.assign(f.globals.document, { createElement: () => ({}), head: { append: s => { style = s; } } });
  f.modules["./dockHitRegions"] = { useDockHitRegions: () => layout };
  f.modules["./useFileDrop"] = { useFileDrop: () => false, useImportedIds: () => new Set() };
  f.modules["./physicalDrag"] = {
    useDropCommit: () => ({}), useDragSurface: (r, p) => { read = r; preview = p; },
    PhysicalDrag: class { cancel() { cancelled++; } async drop() { return { kind: "local" }; } },
  };
  f.model.send = async (name, args) => { calls.push([name, args]); return 2; };
  const { Dock } = f.load("Dock.tsx");
  const config = { items: [{ id: "a", kind: "shortcut", name: "App" }, { id: "g", kind: "group", name: "Folder" }],
    settings: { edge: "bottom", iconSize: 50, gap: 0, customCss: "" } };
  const render = () => f.render(Dock, { snapshot: { config }, report: assert.fail });
  const tree = render();
  return { f, calls, cells, config, render, tree, read, preview, style, paintFrame: () => paint(performance.now()),
    get cancelled() { return cancelled; } };
}

test("Dock tooltip shows shortcut names and hides on group hover before the drawer opens", () => {
  const { f, cells, tree, paintFrame } = dockFixture();
  const label = { style: {}, hidden: true, offsetWidth: 40, offsetHeight: 20 };
  find(tree, p => p.className === "dock-tooltip").ref.current = label;
  find(tree, p => p.className === "shelf-frame").ref.current = { style: { setProperty() {} } };
  function hover(index) {
    const cell = cells[index];
    const props = find(tree, p => p["data-cell"] === cell.dataset.cell);
    cell.getAttribute = name => props[name];
    f.globals.document.elementFromPoint = () => ({ closest: () => cell });
    f.window.dispatchEvent(Object.assign(new Event("pointermove"), { clientX: index * 50 + 25, clientY: 25 }));
    paintFrame();
    return props;
  }
  hover(0);
  assert.equal(label.hidden, false);
  assert.equal(label.textContent, "App");
  assert.equal(hover(1)["aria-label"], "Folder");
  assert.equal(label.hidden, true);
});

test("Dock publishes visual groups, appends unknown previews and guards reorder and cancellation", async () => {
  const dock = dockFixture();
  const { f, calls, cells, config, render, tree, read, preview, style } = dock;
  assert.equal(style.id, "raydock-custom-css");
  const group = read().slots[1];
  assert.equal(group.center, 75);
  assert.equal(group.bounds.right, 100);
  assert.equal(group.groupBounds.right, 190);
  preview({ point: { x: 10, y: 10 }, before: "removed" });
  assert.equal(find(render(), p => p["data-cell"] === "g")["data-gap-edge"], "after");
  preview(null);
  tree.props.ref.current = { setPointerCapture() {}, hasPointerCapture: () => false };
  find(tree, p => p.rail).rail.current = { querySelectorAll: selector => selector === "[data-group]" ? [cells[1]] : cells };
  const drag = () => {
    find(tree, p => p["data-cell"] === "a").onPointerDown({ isPrimary: true, button: 0, clientX: 10, clientY: 10, currentTarget: cells[0] });
    f.window.dispatchEvent(Object.assign(new Event("pointermove"), { clientX: 84, clientY: 10 }));
  };
  drag();
  f.window.dispatchEvent(new Event("blur"));
  assert.equal(cells[0].style.translate, undefined);
  drag();
  config.settings.edge = "top";
  render();
  drag();
  config.items.reverse();
  render();
  assert.equal(dock.cancelled, 3);
  config.items.reverse();
  render();
  drag();
  tree.props.onPointerUp({ clientX: 84, clientY: 10 });
  await tick();
  assert.deepEqual(calls, [["reorder_items", { ids: ["g", "a"], expected: ["a", "g"] }]]);
});

test("stale rail animation callbacks cannot delete a replacement and tiny shifts release their entry", () => {
  const f = fixture();
  const { DockRail } = f.load("Dock.tsx", "DockRail");
  const rail = new DockRail({ vertical: false });
  const cell = { isConnected: true, matches: () => false, getBoundingClientRect: () => ({ left: 0, width: 10 }),
    animate: () => ({ cancel() {} }) };
  const shift = x => rail.componentDidUpdate(null, null, new Map([[cell, x]]));
  shift(25);
  const first = rail.shifts.get(cell);
  shift(15);
  first.onfinish();
  assert.equal(rail.shifts.size, 1);
  shift(5);
  assert.equal(rail.shifts.size, 0);
});

test("drawer shutdown acknowledgement waits for both active and queued reorders", async () => {
  const f = fixture(), first = Promise.withResolvers(), second = Promise.withResolvers();
  let channel, ack, count = 0;
  f.modules["@tauri-apps/api/core"] = { Channel: class {} };
  f.globals.HTMLInputElement = class {};
  f.model.send = async (command, args) => {
    if (command === "register_flush") channel = args.channel;
    if (command === "finish_flush") ack = args;
    if (command === "reorder_items") return ++count === 1 ? first.promise : second.promise;
  };
  f.modules["./windowFlush"] = f.load("windowFlush.ts");
  await f.modules["./windowFlush"].registerWindowFlush();
  f.modules["./physicalDrag"] = { useDropCommit: () => ({}) };
  f.window.matchMedia().matches = true;
  const { useDrawerTiles } = f.load("useDrawerTiles.ts");
  const rect = { left: 0, top: 0, right: 100, bottom: 100 };
  const element = { getBoundingClientRect: () => rect, getAnimations: () => [], isConnected: true,
    dataset: {}, style: { removeProperty() {} } };
  const tiles = useDrawerTiles([], undefined, 1, false, {}, { current: element }, null, assert.fail);
  tiles.grid.current = element;
  const reorder = async (id, other) => {
    tiles.tile.current = { button: element, buttons: [element], id, sourceGroupId: "group", active: true,
      original: [other, id], order: [id, other], slots: [rect], session: { drop: async () => ({ kind: "local" }) } };
    tiles.end({ clientX: 10, clientY: 10 }, false);
    await tick();
  };
  await reorder("b", "a");
  await reorder("a", "b");
  assert.equal(count, 1);
  const closing = channel.onmessage(7);
  first.resolve(2);
  await tick();
  assert.equal(count, 2);
  assert.equal(ack, undefined);
  second.resolve(3);
  await closing;
  assert.deepEqual(ack, { request: 7, error: null });
});
