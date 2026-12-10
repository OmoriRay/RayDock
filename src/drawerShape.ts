import type { Edge } from "./model";

// The border centreline sits half a pixel inside the captured rectangle.
export function drawerShape(edge: Edge, width: number, height: number, arrowOffset: number) {
  const depth = 8;
  const vertical = edge === "left" || edge === "right";
  const left = .5 + (edge === "left" ? depth : 0);
  const top = .5 + (edge === "top" ? depth : 0);
  const right = width - .5 - (edge === "right" ? depth : 0);
  const bottom = height - .5 - (edge === "bottom" ? depth : 0);
  const radius = Math.min(16, (right - left) / 2, (bottom - top) / 2);
  const length = vertical ? height : width;
  const margin = Math.min(radius + 14, length / 2);
  const offset = Math.max(margin, Math.min(length - margin, arrowOffset));
  const tipX = vertical ? (edge === "left" ? 0 : width) : offset;
  const tipY = vertical ? offset : (edge === "top" ? 0 : height);

  // Walk clockwise. The same rounded tip is projected onto each side's tangent and normal.
  function arrow(side: Edge, x: number, y: number, dx: number, dy: number) {
    if (edge !== side) return "";
    const p = (along: number, out: number) => [x + along * dx + out * dy, y + along * dy - out * dx].join(" ");
    return "L" + p(-8, 0) + "L" + p(-1.2, 7.4) + "Q" + p(0, 8.6) + " " + p(1.2, 7.4) + "L" + p(8, 0);
  }
  const arc = "A" + radius + " " + radius + " 0 0 1 ";
  const path = [
    "M" + (left + radius) + " " + top,
    arrow("top", offset, top, 1, 0), "H" + (right - radius), arc + right + " " + (top + radius),
    arrow("right", right, offset, 0, 1), "V" + (bottom - radius), arc + (right - radius) + " " + bottom,
    arrow("bottom", offset, bottom, -1, 0), "H" + (left + radius), arc + left + " " + (bottom - radius),
    arrow("left", left, offset, 0, -1), "V" + (top + radius), arc + (left + radius) + " " + top, "Z",
  ].join("");
  return { path, tipX, tipY, origin: tipX + "px " + tipY + "px", offset };
}
