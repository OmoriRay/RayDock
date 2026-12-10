import { useContext, useState } from "react";
import { Glyph } from "./Glyph";
import { ShapedIcon } from "./ShapedIcon";
import { AssetRevision, iconBorderRadius, iconSource, imageSource } from "./model";
import type { Group, Settings, Shortcut } from "./model";

export function ShortcutFace({ item, settings }: { item: Shortcut; settings: Settings }) {
  const revision = useContext(AssetRevision);
  const [failed, setFailed] = useState<number>();
  const source = iconSource(item);
  return source && failed !== revision
    ? <ShapedIcon iconSize={settings.iconSize} className="dock-icon" src={source} shape={item.iconShape ?? settings.iconShape} radius={item.iconRadius ?? settings.iconRadius} onError={() => setFailed(revision)} />
    : <span className="dock-icon dock-placeholder"><Glyph name={/^https?:/i.test(item.path) ? "link" : "box"} /></span>;
}

export function ChildIcon({ item, settings }: { item: Shortcut; settings: Settings }) {
  const src = iconSource(item);
  return src ? <ShapedIcon src={src} shape={item.iconShape ?? settings.iconShape}
    radius={item.iconRadius ?? settings.iconRadius} iconSize={settings.iconSize} /> : <Glyph name="box" />;
}

export function GroupCover({ group, settings, className = "" }: { group: Group; settings: Settings; className?: string }) {
  if (group.icon) return <ShapedIcon className={className} src={imageSource(group.icon)}
    shape={group.iconShape ?? settings.iconShape} radius={settings.iconRadius} iconSize={settings.iconSize} />;
  const shape = group.iconShape ?? settings.iconShape;
  return <span className={"group-cover " + className} data-empty={!group.children.length}
    style={shape === "default" ? undefined : { borderRadius: iconBorderRadius(shape, settings.iconRadius) }}>
    {group.children.length ? group.children.slice(0, 4).map(child =>
      <span key={child.id}><ChildIcon item={child} settings={settings} /></span>) : <Glyph name="folder" />}
  </span>;
}
