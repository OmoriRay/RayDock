import { useId, useLayoutEffect, useRef, useState } from "react";
import type { Edge, ShelfMaterial } from "./model";
import { perspectiveShelfGeometry } from "./perspectiveShelf.ts";

const palettes = {
  crystal: {
    deck: [["0%", "rgba(255,255,255,.03)"], ["50%", "rgba(255,255,255,.07)"], ["88%", "rgba(255,255,255,.12)"], ["100%", "rgba(255,255,255,.18)"]],
    lip: [["0%", "rgba(255,255,255,0)"], ["25%", "rgba(255,255,255,.52)"], ["100%", "rgba(255,255,255,.84)"]],
    rim: [["0%", "rgba(255,255,255,.45)"], ["60%", "rgba(255,255,255,.70)"], ["100%", "rgba(255,255,255,.92)"]],
  },
  frosted: {
    deck: [["0%", "rgba(242,247,252,.22)"], ["55%", "rgba(220,230,242,.34)"], ["100%", "rgba(206,219,235,.44)"]],
    lip: [["0%", "rgba(255,255,255,0)"], ["35%", "rgba(245,250,255,.42)"], ["100%", "rgba(255,255,255,.64)"]],
    rim: [["0%", "rgba(255,255,255,.38)"], ["100%", "rgba(255,255,255,.68)"]],
  },
  liquid: {
    deck: [["0%", "rgba(235,250,255,.22)"], ["42%", "rgba(215,240,255,.08)"], ["78%", "rgba(235,250,255,.18)"], ["100%", "rgba(220,246,255,.32)"]],
    lip: [["0%", "rgba(225,248,255,0)"], ["25%", "rgba(225,248,255,.62)"], ["100%", "rgba(255,255,255,.94)"]],
    rim: [["0%", "rgba(235,250,255,.58)"], ["100%", "rgba(255,255,255,.96)"]],
  },
} as const;

function gradientStops(stops: readonly (readonly [string, string])[]) {
  return stops.map(([offset, color]) => <stop key={offset} offset={offset} stopColor={color} />);
}

export function PerspectiveShelf({ edge, dockRadius, material, interactive = false }: {
  edge: Edge; dockRadius: number; material: ShelfMaterial; interactive?: boolean;
}) {
  const palette = palettes[material];
  const svg = useRef<SVGSVGElement>(null);
  const id = useId();
  const [{ width, height }, setSize] = useState({ width: 0, height: 0 });
  useLayoutEffect(() => {
    const shelf = svg.current!.parentElement!;
    // Read the layout box before the observer delivers its first sample. The
    // Dock stretches the painted shelf without resizing its SVG coordinate space.
    const style = getComputedStyle(shelf);
    setSize({ width: parseFloat(style.width) || 0, height: parseFloat(style.height) || 0 });
    const observer = new ResizeObserver(([{ contentRect: { width, height } }]) => {
      setSize(current => current.width === width && current.height === height ? current : { width, height });
    });
    observer.observe(shelf);
    return () => observer.disconnect();
  }, []);

  const { deckPath, lipPath, gradAxis, lipAxis } =
    perspectiveShelfGeometry(width, height, edge, dockRadius);
  return <svg ref={svg} className="perspective-shelf" data-edge={edge} aria-hidden="true"
    width={width} height={height} viewBox={`0 0 ${width} ${height}`}>
    <defs>
      <clipPath id={id + "-clip"}><path d={deckPath} /></clipPath>
      <linearGradient id={id + "-deck"} gradientUnits="userSpaceOnUse" {...gradAxis}>
        {gradientStops(palette.deck)}
      </linearGradient>
      <linearGradient id={id + "-rim"} gradientUnits="userSpaceOnUse" {...gradAxis}>
        {gradientStops(palette.rim)}
      </linearGradient>
      <linearGradient id={id + "-lip"} gradientUnits="userSpaceOnUse" {...lipAxis}>
        {gradientStops(palette.lip)}
      </linearGradient>
      {material === "liquid" && <linearGradient id={id + "-sheen"} x2="80%" y2="100%">
        <stop offset="28%" stopColor="rgba(255,255,255,0)" />
        <stop offset="46%" stopColor="rgba(245,253,255,.16)" />
        <stop offset="58%" stopColor="rgba(255,255,255,0)" />
      </linearGradient>}
    </defs>
    <path d={deckPath} data-shelf-hit={interactive || undefined} fill={`url(#${id}-deck)`} />
    {material === "liquid" && <path d={deckPath} fill={`url(#${id}-sheen)`} />}
    <path d={lipPath} clipPath={`url(#${id}-clip)`} fill={`url(#${id}-lip)`} />
    <path d={deckPath} fill="none" stroke={`url(#${id}-rim)`} strokeWidth={1}
      strokeLinejoin="round" vectorEffect="non-scaling-stroke" />
  </svg>;
}
