type MaskShape = "circle" | "rounded";
const size = 256;
// Leave two transparent texels beyond each tangent for bilinear filtering.
export const circleMask = { center: size / 2, innerRadius: 124.2, outerRadius: size / 2 - 2 } as const;
type Bounds = { left: number; top: number; right: number; bottom: number };

export function opaqueBounds(pixels: Uint8ClampedArray, width: number, height: number): Bounds | undefined {
  let left = width, top = height, right = 0, bottom = 0;
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      if (pixels[(y * width + x) * 4 + 3] < 32) continue;
      left = Math.min(left, x);
      top = Math.min(top, y);
      right = Math.max(right, x + 1);
      bottom = Math.max(bottom, y + 1);
    }
  }
  if (left >= right || top >= bottom) return undefined;
  return { left: left / width, top: top / height, right: right / width, bottom: bottom / height };
}

export function coverFit(bounds?: Bounds, shape: MaskShape = "circle") {
  const identity = { scale: 1, x: 0, y: 0 };
  if (!bounds) return identity;
  const shortest = Math.min(bounds.right - bounds.left, bounds.bottom - bounds.top);
  if (!(shortest > 0)) return identity;
  const scale = Math.min(1.55, (shape === "circle" ? 1.06 : 1.015) / shortest);
  return { scale, x: (1 - bounds.left - bounds.right) * 50 * scale, y: (1 - bounds.top - bounds.bottom) * 50 * scale };
}

export function maskRadius(radius: number, iconSize: number) {
  return Math.max(0, Math.min(size / 2, size * radius / iconSize));
}

export function shapeKey(src: string, shape: MaskShape, radius: number) {
  return JSON.stringify([src, shape, shape === "circle" ? 0 : radius]);
}

const cache = new Map<string, Promise<string>>();

export function rasterSize({ naturalWidth, naturalHeight }: HTMLImageElement) {
  if (!naturalWidth || !naturalHeight) return { width: size, height: size };
  const ratio = size / Math.max(naturalWidth, naturalHeight);
  return { width: naturalWidth * ratio, height: naturalHeight * ratio };
}

async function render(src: string, shape: MaskShape, radius: number) {
  const image = new Image();
  image.crossOrigin = "anonymous";
  image.src = src;
  await image.decode();
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = size;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Canvas unavailable");
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = "high";
  const { width: w, height: h } = rasterSize(image);
  ctx.drawImage(image, (size - w) / 2, (size - h) / 2, w, h);
  const fit = coverFit(opaqueBounds(ctx.getImageData(0, 0, size, size).data, size, size), shape);
  ctx.clearRect(0, 0, size, size);
  ctx.drawImage(image, (size - w * fit.scale) / 2 + fit.x * size / 100,
    (size - h * fit.scale) / 2 + fit.y * size / 100, w * fit.scale, h * fit.scale);
  ctx.globalCompositeOperation = "destination-in";
  if (shape === "circle") {
    const { center, innerRadius, outerRadius } = circleMask;
    const rim = ctx.createRadialGradient(center, center, innerRadius, center, center, outerRadius);
    rim.addColorStop(0, "black");
    rim.addColorStop(1, "transparent");
    ctx.fillStyle = rim;
    ctx.fillRect(0, 0, size, size);
  } else {
    ctx.beginPath();
    ctx.roundRect(0, 0, size, size, radius);
    ctx.fill();
  }
  return canvas.toDataURL("image/png");
}

export function shapedImage(src: string, shape: MaskShape, radius: number) {
  const key = shapeKey(src, shape, radius);
  const result = cache.get(key) ?? render(src, shape, radius).catch(error => {
    if (cache.get(key) === result) cache.delete(key);
    throw error;
  });
  cache.delete(key);
  cache.set(key, result);
  if (cache.size > 256) cache.delete(cache.keys().next().value!);
  return result;
}
