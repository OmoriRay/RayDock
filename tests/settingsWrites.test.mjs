import assert from "node:assert/strict";
import test from "node:test";
import { SettingsWrites } from "../src/settingsWrites.ts";

const patch = values => ({ kind: "patch", patch: values });

test("close drains the debounce and waits for overlapping edits in order", async () => {
  const calls = [];
  const first = Promise.withResolvers();
  const writes = new SettingsWrites(async update => {
    calls.push(update);
    if (calls.length === 1) await first.promise;
  }, () => {}, assert.fail);
  writes.update(patch({ iconSize: 63 }), true);
  writes.update(patch({ iconSize: 64, gap: 0 }), true);
  const closing = writes.flush();
  await Promise.resolve();
  writes.update(patch({ opacity: 0, magnificationEnabled: false }), true);
  assert.deepEqual(calls, [patch({ iconSize: 64, gap: 0 })]);
  assert.equal(writes.flush(), closing);
  first.resolve();
  await closing;
  assert.deepEqual(calls[1], patch({ opacity: 0, magnificationEnabled: false }));
  await writes.flush();
  assert.equal(calls.length, 2);
});

test("failure rejects the close and preserves newer edits for retry", async () => {
  const first = Promise.withResolvers();
  const calls = [];
  let preview;
  const writes = new SettingsWrites(async update => {
    calls.push(structuredClone(update));
    if (calls.length === 1) await first.promise;
  }, current => { preview = current; }, assert.fail);
  writes.update(patch({ iconSize: 54, gap: 8 }), true);
  const closing = writes.flush();
  await Promise.resolve();
  writes.update(patch({ iconSize: 70, monitor: null }), true);
  first.reject(new Error("disk full"));
  await assert.rejects(closing, /disk full/);
  assert.deepEqual(preview, { iconSize: 70, gap: 8, monitor: null });
  await writes.flush();
  assert.deepEqual(calls[1], patch({ iconSize: 70, gap: 8, monitor: null }));
  assert.deepEqual(preview, {});
});

test("reset replaces unsent patches and orders later changes after the reset", async () => {
  const calls = [];
  const writes = new SettingsWrites(async update => { calls.push(update); }, () => {}, assert.fail);
  writes.update(patch({ gap: 5 }), true);
  writes.update({ kind: "reset" });
  writes.update(patch({ customFont: null, uiFont: "system" }), true);
  await writes.flush();
  assert.deepEqual(calls, [{ kind: "reset" }, patch({ customFont: null, uiFont: "system" })]);
});

test("import discards a failed retry and never replays it after restore", async () => {
  const calls = [];
  let draft;
  const writes = new SettingsWrites(async edit => {
    calls.push(edit);
    if (calls.length === 1) throw Error("disk full");
  }, next => { draft = next; }, assert.fail);
  writes.update(patch({ gap: 12 }), true);
  await assert.rejects(writes.flush(), /disk full/);
  await writes.prepareImport();
  assert.deepEqual(draft, {});
  await writes.flush();
  assert.equal(calls.length, 1);
  writes.update(patch({ gap: 5 }), true);
  await writes.prepareImport();
  assert.deepEqual(calls[1], patch({ gap: 5 }));
});

test("import waits for an in-flight failure and clears its preview", async () => {
  const save = Promise.withResolvers();
  const errors = [];
  let draft;
  const writes = new SettingsWrites(() => save.promise, next => { draft = next; }, e => errors.push(e));
  writes.update(patch({ edgeOffset: 8 }), true);
  const pending = writes.flush();
  const ready = writes.prepareImport();
  save.reject(Error("write failed"));
  await assert.rejects(pending, /write failed/);
  await ready;
  assert.deepEqual(draft, {});
  assert.equal(errors.length, 1);
  await writes.flush();
});
