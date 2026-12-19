import test from "node:test";
import assert from "node:assert/strict";
import { opaqueBounds, coverFit, circleMask, maskRadius, shapeKey, rasterSize, shapedImage } from "../src/iconShape.ts";

test("dimensionless artwork uses a square raster while normal images retain their aspect", () => {
  for (const [naturalWidth, naturalHeight] of [[0, 0], [0, 48], [16, 0]]) {
    assert.deepEqual(rasterSize({ naturalWidth, naturalHeight }), { width: 256, height: 256 });
  }
  assert.deepEqual(rasterSize({ naturalWidth: 12, naturalHeight: 6 }), { width: 256, height: 128 });
});

test("a failed shape decode is evicted and can retry the same zero-size SVG", async t => {
  let attempts = 0;
  const draws = [];
  globalThis.Image = class {
    naturalWidth = 0;
    naturalHeight = 0;
    async decode() { if (++attempts === 1) throw Error("temporarily unavailable"); }
  };
  globalThis.document = { createElement: () => ({
    getContext: () => ({
      drawImage: (_, ...args) => draws.push(args), getImageData: () => ({ data: new Uint8ClampedArray(256 ** 2 * 4) }),
      clearRect() {}, beginPath() {}, roundRect() {}, fill() {},
    }),
    toDataURL: () => "png",
  }) };
  t.after(() => { delete globalThis.Image; delete globalThis.document; });
  const render = () => shapedImage("retry.svg", "rounded", 8);
  const first = render();
  assert.equal(render(), first);
  await assert.rejects(first, /temporarily unavailable/);
  assert.equal(await render(), "png");
  assert.deepEqual(draws, [[0, 0, 256, 256], [0, 0, 256, 256]]);
  assert.equal(attempts, 2);
});

test("opaque bounds exclude transparent padding and use exclusive right/bottom edges", () => {
  const pixels = new Uint8ClampedArray(10 * 10 * 4).fill(31);
  for (let y = 1; y < 9; y++) for (let x = 2; x < 10; x++) pixels[(y * 10 + x) * 4 + 3] = 32;
  const bounds = opaqueBounds(pixels, 10, 10);
  assert.deepEqual(bounds, { left: .2, top: .1, right: 1, bottom: .9 });
  const fit = coverFit(bounds);
  assert.ok(fit.scale * .8 > 1);
  assert.ok(Math.abs(fit.x + 10 * fit.scale) < 1e-10);
  assert.equal(fit.y, 0);
});

test("empty and degenerate bounds preserve identity and tiny art is clamped", () => {
  const identity = {scale: 1, x: 0, y: 0};
  assert.deepEqual(coverFit(opaqueBounds(new Uint8ClampedArray(16), 2, 2)), identity);
  assert.deepEqual(coverFit({left: .3, top: 0, right: .3, bottom: 1}), identity);
  assert.equal(coverFit({left: .45, top: .45, right: .55, bottom: .55}).scale, 1.55);
});

test("circle bleed moves the six-pixel outer rim past each tangent", () => {
  const bounds = {left: 12/256, top: 12/256, right: 244/256, bottom: 244/256};
  const circle = coverFit(bounds);
  assert.ok(Math.abs(232 * circle.scale / 256 - 1.06) < 1e-12);
  assert.ok((232 - 2 * 6) * circle.scale > 2 * circleMask.outerRadius);
  assert.ok(coverFit(bounds, "rounded").scale < circle.scale);
});

test("circle mask leaves two transparent pixels beyond its feathered rim", () => {
  assert.equal(circleMask.center, 128);
  assert.equal(circleMask.center - circleMask.outerRadius, 2);
  assert.equal(256 - circleMask.center - circleMask.outerRadius, 2);
  assert.equal(circleMask.innerRadius, 124.2);
});

test("rounded mask scales with baseline icon size and clamps to half the texture", () => {
  assert.equal(maskRadius(8, 64), 32);
  assert.equal(maskRadius(16, 64), 64);
  assert.equal(maskRadius(32, 32), 128);
  assert.equal(maskRadius(0, 48), 0);
});

test("cache separates revisions and rounded radii but reuses equivalent masks", () => {
  assert.equal(shapeKey("icon?v=1", "circle", 8), shapeKey("icon?v=1", "circle", 24));
  assert.notEqual(shapeKey("icon?v=1", "circle", 0), shapeKey("icon?v=2", "circle", 0));
  assert.notEqual(shapeKey("icon", "rounded", 32), shapeKey("icon", "rounded", 64));
  assert.notEqual(shapeKey("icon", "circle", 0), shapeKey("icon", "rounded", 0));
});
