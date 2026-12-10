import type { Edge } from "./model";

export function perspectiveShelfGeometry(width: number, height: number, edge: Edge, dockRadius: number) {
  const vertical = edge === "left" || edge === "right";
  const span = vertical ? height : width;
  const extent = vertical ? width : height;
  const start = Math.min(0.5, span / 2);
  const end = span - start;
  const far = Math.min(0.5, extent / 2);
  const front = extent - far;
  const lip = Math.min(2, (front - far) / 2);
  const crease = front - lip;
  const depth = Math.max(8, front - far);
  const slant = Math.min(Math.round(depth * 0.44), Math.floor(span * 0.24), 22);
  const rFar = Math.max(0, Math.min(dockRadius * 0.65, 8, depth * 0.35, Math.max(0, (end - start - 2 * slant) * 0.28)));
  const rFront = Math.max(0, Math.min(dockRadius * 0.55, 7, depth * 0.32, Math.max(0, (end - start) * 0.16)));

  // Construct in bottom-edge coordinates, then reflect or transpose every point together.
  function point(along: number, across: number): [number, number] {
    switch (edge) {
      case "bottom": return [along, across];
      case "top": return [along, extent - across];
      case "left": return [extent - across, along];
      case "right": return [across, along];
    }
  }

  const sideLength = Math.hypot(slant, front - far);
  const scale = rFar + rFront > sideLength ? sideLength / (rFar + rFront) : 1;
  const farCorner = rFar * scale;
  const frontCorner = rFront * scale;
  const dx = sideLength ? slant / sideLength : 0;
  const dy = sideLength ? (front - far) / sideLength : 0;
  const farInset = slant - dx * farCorner;
  const farY = far + dy * farCorner;
  const frontInset = dx * frontCorner;
  const frontY = front - dy * frontCorner;
  const deckPath = [
    `M ${point(start + frontCorner, front)}`,
    `Q ${point(start, front)} ${point(start + frontInset, frontY)}`,
    `L ${point(start + farInset, farY)} Q ${point(start + slant, far)} ${point(start + slant + farCorner, far)}`,
    `L ${point(end - slant - farCorner, far)} Q ${point(end - slant, far)} ${point(end - farInset, farY)}`,
    `L ${point(end - frontInset, frontY)} Q ${point(end, front)} ${point(end - frontCorner, front)} Z`,
  ].join(" ");
  const lipPath = [
    `M ${point(start, crease)} L ${point(end, crease)} L ${point(end, front)} L ${point(start, front)} Z`,
  ].join(" ");
  const [x1, y1] = point(span / 2, far);
  const [x2, y2] = point(span / 2, front);
  const [lipX, lipY] = point(span / 2, crease);
  return {
    deckPath, lipPath,
    gradAxis: { x1, y1, x2, y2 },
    lipAxis: { x1: lipX, y1: lipY, x2, y2 },
  };
}
