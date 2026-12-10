import assert from "node:assert/strict";
import test from "node:test";
import { filterLibraryIcons, gridColumns, ICON_GRID_GAP, ICON_TILE_HEIGHT, iconFileStem, virtualWindow } from "../src/virtualGrid.ts";

test("gridColumns mirrors CSS repeat(auto-fill, minmax(84px, 1fr)) with 8px gap", () => {
  assert.equal(gridColumns(0), 1);
  assert.equal(gridColumns(84), 1);
  assert.equal(gridColumns(175), 1);
  assert.equal(gridColumns(176), 2);
  assert.equal(gridColumns(728), 8);
  assert.equal(gridColumns(920), 10);
});

test("virtualWindow keeps DOM bounded across 15k icons at top, middle, and bottom", () => {
  const total = 15167;
  const columns = 8;
  const pitch = ICON_TILE_HEIGHT + ICON_GRID_GAP;

  const top = virtualWindow({ total, columns, scrollTop: 0, viewportHeight: 600 });
  assert.equal(top.startIndex, 0);
  assert.equal(top.offsetY, 0);
  assert.ok(top.endIndex > 60 && top.endIndex <= 120);
  assert.equal(top.totalHeight, Math.ceil(total / columns) * ICON_TILE_HEIGHT + (Math.ceil(total / columns) - 1) * ICON_GRID_GAP);

  const mid = virtualWindow({ total, columns, scrollTop: 80000, viewportHeight: 600 });
  assert.ok(mid.startIndex > 6000);
  assert.ok(mid.endIndex - mid.startIndex <= 140);
  assert.equal(mid.offsetY, (mid.startIndex / columns) * pitch);

  const bottom = virtualWindow({ total, columns, scrollTop: top.totalHeight + 5000, viewportHeight: 600 });
  assert.equal(bottom.endIndex, total);
  assert.ok(bottom.endIndex - bottom.startIndex <= 140);
});

test("virtualWindow handles empty and small libraries without overflow", () => {
  assert.deepEqual(
    virtualWindow({ total: 0, columns: 6, scrollTop: 200, viewportHeight: 500 }),
    { totalHeight: 0, startIndex: 0, endIndex: 0, offsetY: 0 },
  );
  const small = virtualWindow({ total: 5, columns: 6, scrollTop: 0, viewportHeight: 500 });
  assert.equal(small.totalHeight, ICON_TILE_HEIGHT);
  assert.equal(small.startIndex, 0);
  assert.equal(small.endIndex, 5);
  assert.equal(small.offsetY, 0);
});

test("filterLibraryIcons matches only icon filename stem, avoids mid-word false positives on short terms, and ranks exact/word hits first", () => {
  const icons = [
    { name: "dashboard-icons-main/webp/hatsh.webp" },
    { name: "dashboard-icons-main/png/azure-container-apps.png" },
    { name: "dashboard-icons-main/png/cloudflare-kawaii.png" },
    { name: "dashboard-icons-main/png/baidu.png" },
    { name: "dashboard-icons-main/png/openai.png" },
    { name: "dashboard-icons-main/png/claude-ai.png" },
    { name: "MBE图标包/ai-assistant.svg" },
    { name: "MBE图标包/ai.png" },
    { name: "tools/my.app.png" },
  ];
  assert.equal(iconFileStem("dashboard-icons-main/webp/hatsh.webp"), "hatsh");
  assert.equal(iconFileStem("tools/my.app.png"), "my.app");
  assert.deepEqual(
    filterLibraryIcons(icons, "AI").map(i => i.name),
    [
      "MBE图标包/ai.png",
      "dashboard-icons-main/png/claude-ai.png",
      "MBE图标包/ai-assistant.svg",
      "dashboard-icons-main/png/openai.png",
    ],
  );
  assert.deepEqual(filterLibraryIcons(icons, "webp"), []);
  assert.deepEqual(filterLibraryIcons(icons, "png"), []);
  assert.deepEqual(filterLibraryIcons(icons, "dashboard"), []);
  assert.deepEqual(filterLibraryIcons(icons, "baidu").map(i => i.name), ["dashboard-icons-main/png/baidu.png"]);
  assert.deepEqual(filterLibraryIcons(icons, "container").map(i => i.name), ["dashboard-icons-main/png/azure-container-apps.png"]);
  assert.deepEqual(filterLibraryIcons(icons, "hatsh").map(i => i.name), ["dashboard-icons-main/webp/hatsh.webp"]);
  assert.deepEqual(filterLibraryIcons(icons, "my.app").map(i => i.name), ["tools/my.app.png"]);
  assert.equal(filterLibraryIcons(icons, "   ").length, icons.length);
});

test("filterLibraryIcons supports \\folder and \\folder\\sub [name] filtering without leaking other folders", () => {
  const icons = [
    { name: "logo.png" },
    { name: "MBE图标包/_58.png" },
    { name: "MBE图标包/ai-assistant.svg" },
    { name: "dashboard-icons-main/png/openai.png" },
    { name: "dashboard-icons-main/svg/claude-ai.svg" },
    { name: "WindowsIcons-main/Icons/explorer.ico" },
  ];
  assert.deepEqual(
    filterLibraryIcons(icons, "\\MBE").map(i => i.name),
    ["MBE图标包/_58.png", "MBE图标包/ai-assistant.svg"],
  );
  assert.deepEqual(
    filterLibraryIcons(icons, "/mbe/").map(i => i.name),
    ["MBE图标包/_58.png", "MBE图标包/ai-assistant.svg"],
  );
  assert.deepEqual(
    filterLibraryIcons(icons, "\\MBE ai").map(i => i.name),
    ["MBE图标包/ai-assistant.svg"],
  );
  assert.deepEqual(
    filterLibraryIcons(icons, "\\dashboard\\svg").map(i => i.name),
    ["dashboard-icons-main/svg/claude-ai.svg"],
  );
  assert.deepEqual(
    filterLibraryIcons(icons, "\\dashboard\\png ai").map(i => i.name),
    ["dashboard-icons-main/png/openai.png"],
  );
  assert.deepEqual(
    filterLibraryIcons(icons, "\\windows").map(i => i.name),
    ["WindowsIcons-main/Icons/explorer.ico"],
  );
  assert.equal(filterLibraryIcons(icons, "\\").length, icons.length);
});
