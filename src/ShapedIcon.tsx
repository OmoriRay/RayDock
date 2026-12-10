import { useContext, useEffect, useState } from "react";
import { AssetRevision } from "./model";
import type { IconShape } from "./model";
import { maskRadius, shapeKey, shapedImage } from "./iconShape";

export function ShapedIcon({ src: originalSrc, shape, radius, iconSize, className = "", onError }: {
  src: string; shape: IconShape; radius: number; iconSize: number; className?: string; onError?: () => void;
}) {
  const revision = useContext(AssetRevision);
  const separator = originalSrc.includes("?") ? "&" : "?";
  const src = revision && /^(?:https?:\/\/ray-icon\.localhost\/|ray-icon:\/\/)/.test(originalSrc)
    ? originalSrc + separator + "restore=" + revision : originalSrc;
  const corner = shape === "rounded" ? maskRadius(radius, iconSize) : 0;
  const key = shape === "default" ? undefined : shapeKey(src, shape, corner);
  const [ready, setReady] = useState<{ key: string; png: string }>();
  useEffect(() => {
    if (shape === "default" || !key) return;
    let current = true;
    void shapedImage(src, shape, corner).then(png => {
      if (current) setReady({ key, png });
    }, () => { /* Keep the CSS fallback if the source cannot be read. */ });
    return () => { current = false; };
  }, [src, shape, corner, key]);
  const png = ready && ready.key === key ? ready.png : undefined;
  const fallback = shape === "circle" ? "50%" : (corner / 256 * 100) + "%";
  return <img className={`shaped-icon ${className}`} data-shape={shape} src={png ?? src} alt="" draggable={false}
    style={{ borderRadius: png ? 0 : fallback }} onError={onError} />;
}
