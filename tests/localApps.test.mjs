import assert from "node:assert/strict";
import test from "node:test";
import { addScanDir, filterApps, localAppPreview, localTargetKey, removeScanDir, reserveLocalTarget, scanDirLabel, scanDirsCacheKey, systemApps } from "../src/localApps.ts";

test("system catalog includes distinct launch targets and the available terminal", () => {
  for (const terminal of ["wt.exe", "cmd.exe"]) {
    const entries = systemApps(terminal);
    assert.equal(entries.length, 15);
    assert.equal(new Set(entries.map(app => app.target)).size, 15);
    assert.equal(filterApps(entries, "Terminal")[0].target, terminal);
    assert.equal(filterApps(entries, "截图")[0].target, "ms-screenclip:");
    assert.deepEqual(filterApps(entries, "  "), entries);
  }
});

test("search matches localized names, aliases and installed app identifiers", () => {
  const apps = systemApps("cmd.exe");
  for (const query of ["计算机", "我的电脑", "此电脑", " this  PC "]) {
    assert.deepEqual(filterApps(apps, query).map(app => app.name), ["此电脑"]);
  }
  assert.deepEqual(filterApps(apps, "不存在的应用"), []);
  const editor = { name: "编辑器", target: "shell:AppsFolder\\Contoso.Editor!App" };
  assert.deepEqual(filterApps([editor], "编辑 contoso"), [editor]);
});

test("local app additions reject equivalent existing or in-flight targets and allow retry after removal", () => {
  const key = localTargetKey(" shell:AppsFolder/Vendor.App!Main ");
  const pending = new Set();
  const existing = new Set([localTargetKey("SHELL:APPSFOLDER\\Vendor.App!Main")]);
  assert.equal(reserveLocalTarget(key, existing, pending), false);
  existing.clear();
  assert.equal(reserveLocalTarget(key, existing, pending), true);
  assert.equal(reserveLocalTarget(key, existing, pending), false);
  pending.delete(key);
  assert.equal(reserveLocalTarget(key, existing, pending), true);
});

test("launcher arguments distinguish installed, pending and already added shortcuts", () => {
  const target = "C:/Apps/Player.exe";
  const existing = new Set([localTargetKey(target)]);
  const pending = new Set();
  const launcher = localTargetKey(target, '--vm "Work A"');
  assert.equal(reserveLocalTarget(launcher, existing, pending), true);
  assert.equal(reserveLocalTarget(localTargetKey(target, '--vm "Work B"'), existing, pending), true);
  pending.clear();
  existing.add(localTargetKey("c:\\apps\\PLAYER.EXE", '  --vm\t  "Work A"  '));
  assert.equal(reserveLocalTarget(launcher, existing, pending), false);
  assert.equal(existing.has(localTargetKey(target, '--vm "work A"')), false);
  assert.equal(existing.has(localTargetKey(target, " ")), true);
});

test("previews use the original link when available", () => {
  const target = "C:/Apps/Player.exe";
  const iconSource = "C:/Apps/Work.lnk";
  assert.equal(localAppPreview({ target, iconSource }), "preview/" + iconSource);
  assert.equal(localAppPreview({ target }), "preview/" + target);
});

test("scan directories deduplicate case-insensitively, normalize slashes, and build stable cache keys", () => {
  let dirs = [];
  dirs = addScanDir(dirs, "D:/Apps/");
  dirs = addScanDir(dirs, "d:\\apps");
  dirs = addScanDir(dirs, "E:\\Tools\\Portable");
  assert.deepEqual(dirs, ["D:/Apps/", "E:\\Tools\\Portable"]);
  assert.equal(scanDirLabel("D:\\Apps\\"), "D:\\Apps");
  assert.equal(scanDirLabel("E:\\Tools\\My\\Portable\\"), "E:\\…\\Portable");
  assert.equal(
    scanDirsCacheKey(["E:\\Tools\\Portable", "D:/Apps/"]),
    scanDirsCacheKey(["d:\\apps", "e:/tools/portable\\"]),
  );
  assert.deepEqual(removeScanDir(dirs, "D:\\APPS"), ["E:\\Tools\\Portable"]);
});
