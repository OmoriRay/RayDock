import assert from "node:assert/strict";
import test from "node:test";
import { perspectiveShelfGeometry } from "../src/perspectiveShelf.ts";

function points(path) {
  assert.match(path, /^M [LQ .\d,e+-]+(?: Z)?$/);
  return [...path.matchAll(/([\d.e+-]+),([\d.e+-]+)/g)].map(([, x, y]) => [+x, +y]);
}

for (const [span, extent] of [[1024, 80], [76, 50], [24, 70], [2, 3], [0, 0]]) {
  test(`shelf paths mirror and transpose within ${span} × ${extent} pixels`, () => {
    const bottom = perspectiveShelfGeometry(span, extent, "bottom", 999);
    for (const edge of ["bottom", "top", "left", "right"]) {
      const vertical = edge === "left" || edge === "right";
      const w = vertical ? extent : span;
      const h = vertical ? span : extent;
      const geometry = perspectiveShelfGeometry(w, h, edge, 999);
      const orient = ([x, y]) => ({
        bottom: [x, y], top: [x, extent - y], left: [extent - y, x], right: [y, x],
      })[edge];
      assert.equal(geometry.deckPath.match(/[MLQZ]/g).join(""), "MQLQLQLQZ");
      assert.ok(geometry.lipPath.endsWith(" Z"));
      for (const path of ["deckPath", "lipPath"]) {
        const coords = points(geometry[path]);
        assert.deepEqual(coords, points(bottom[path]).map(orient));
        assert.ok(coords.every(([x, y]) => x >= 0 && x <= w && y >= 0 && y <= h));
      }
      const far = Math.min(.5, extent / 2);
      const front = extent - far;
      const crease = front - Math.min(2, (front - far) / 2);
      const start = Math.min(.5, span / 2);
      const end = span - start;
      assert.deepEqual(points(geometry.lipPath),
        [[start, crease], [end, crease], [end, front], [start, front]].map(orient));
      const { x1, y1, x2, y2 } = geometry.gradAxis;
      assert.deepEqual([x1, y1], orient([span / 2, far]));
      assert.deepEqual([x2, y2], orient([span / 2, front]));
      assert.deepEqual([geometry.lipAxis.x1, geometry.lipAxis.y1], orient([span / 2, crease]));
      assert.deepEqual([geometry.lipAxis.x2, geometry.lipAxis.y2], orient([span / 2, front]));
    }
  });
}

for (const [radius, frontCorner, farCorner] of [[0, 0, 0], [4, 2.2, 2.6], [18, 7, 8], [999, 7, 8]]) {
  test(`all four corners follow their edge tangents at dockRadius ${radius}`, () => {
    const { deckPath } = perspectiveShelfGeometry(200, 80, "bottom", radius);
    const side = Math.hypot(22, 79);
    const left = [
      [.5 + frontCorner, 79.5], [.5, 79.5],
      [.5 + frontCorner * 22 / side, 79.5 - frontCorner * 79 / side],
      [22.5 - farCorner * 22 / side, .5 + farCorner * 79 / side],
      [22.5, .5], [22.5 + farCorner, .5],
    ];
    const right = left.toReversed().map(([x, y]) => [200 - x, y]);
    const expected = [...left, ...right];
    const actual = points(deckPath);
    assert.equal(actual.length, expected.length);
    actual.forEach(([x, y], i) => {
      assert.ok(Math.abs(x - expected[i][0]) < 1e-10 && Math.abs(y - expected[i][1]) < 1e-10);
    });
  });
}

test("corner tangents stay ordered when a shallow shelf exhausts its slanted sides", () => {
  const { deckPath } = perspectiveShelfGeometry(24, 2, "bottom", 999);
  const p = points(deckPath);
  assert.ok(p[0][0] > p[1][0] && p[5][0] > p[4][0]);
  assert.ok(p[0][0] <= p[11][0] && p[5][0] <= p[6][0]);
  for (const [front, far] of [[p[2], p[3]], [p[9], p[8]]]) {
    assert.ok(front[1] >= far[1] - 1e-10);
    assert.ok(Math.hypot(front[0] - far[0], front[1] - far[1]) < 1e-10);
  }
});
