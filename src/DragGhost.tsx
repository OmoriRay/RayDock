import { useCallback, useState, type CSSProperties } from "react";
import { ChildIcon, GroupCover, ShortcutFace } from "./GroupCover";
import { iconBorderRadius, useEvent, type Item, type Report, type Snapshot } from "./model";

type Artwork = { item: Item; parent: string | null; size: number; remove: boolean };

// End offsets, diameter and ignition delay in CSS pixels / milliseconds.
type Puff = readonly [number, number, number, number];
const flames: Puff[] = [[-28, -15, 33, 18], [23, -24, 31, 25], [-11, -39, 35, 8], [16, 2, 27, 40], [3, -17, 39, 0]];
const smoke: Puff[] = [[-39, -34, 44, 62], [32, -36, 47, 68], [-17, -58, 53, 76], [12, -64, 46, 80], [3, -31, 56, 72], [42, -16, 34, 66]];
const embers: Puff[] = Array.from({ length: 12 }, (_, i) => {
  const angle = (i + .25) * Math.PI / 6;
  const reach = 48 + (i * 13) % 32;
  return [Math.cos(angle) * reach, Math.sin(angle) * reach, 2.5 + i % 4, 40 + i % 3 * 7];
});

function particles(kind: string, puffs: Puff[]) {
  return puffs.map(([x, y, size, delay], i) =>
    <i key={kind + i} className={kind} style={{
      "--x": x + "px", "--y": y + "px", "--size": size + "px", "--delay": delay + "ms",
      "--tilt": (i % 2 ? 18 : -24) + "deg",
    } as CSSProperties} />);
}

function BurnCloud() {
  return <div className="burn-cloud" aria-hidden="true">
    {particles("burn-smoke", smoke)}
    {particles("burn-flame", flames)}
    <i className="burn-core" />
    {particles("burn-ember", embers)}
  </div>;
}

export function DragGhost({ snapshot, report }: { snapshot?: Snapshot; report: Report }) {
  const [art, setArt] = useState<Artwork | null>(null);
  const [burning, setBurning] = useState(false);
  useEvent("drag-artwork", useCallback((next: Artwork | null) => {
    setBurning(false);
    setArt(next);
  }, []), report);
  useEvent("drag-burn", useCallback(() => setBurning(true), []), report);
  if (!art || !snapshot) return null;
  const { item } = art;
  const { settings } = snapshot.config;
  return <><div key={item.id} className="drag-ghost" data-remove={art.remove && !burning} data-burn={burning || undefined} style={{
    width: art.size, height: art.size, "--icon-opacity": settings.iconOpacity,
    "--effective-icon-radius": item.kind === "separator" ? 0 : iconBorderRadius(item.iconShape ?? settings.iconShape,
      item.kind === "shortcut" ? item.iconRadius ?? settings.iconRadius : settings.iconRadius),
  } as CSSProperties}>
    {item.kind === "group" ? <GroupCover className="dock-icon" group={item} settings={settings} />
      : item.kind === "separator" ? <span className="ghost-separator" data-edge={settings.edge} />
      : art.parent ? <ChildIcon item={item} settings={settings} /> : <ShortcutFace item={item} settings={settings} />}
    {art.remove && !burning && <span className="ghost-minus" aria-label="松手移除" />}
  </div>{burning && <BurnCloud />}</>;
}

