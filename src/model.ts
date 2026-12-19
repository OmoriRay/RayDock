import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createContext, useEffect, useEffectEvent, useState } from "react";

export const shelfShapes = [
  ["perspective", "3D 透视台面"], ["capsule", "平面胶囊"], ["none", "无底座"],
] as const;
export const shelfMaterials = [
  ["crystal", "清透水晶"], ["frosted", "柔和磨砂"], ["liquid", "液态高光"],
] as const;

export const uiFonts = {
  modern: { label: "现代柔黑", family: '"SF Pro Text", "PingFang SC", "HarmonyOS Sans SC", "MiSans", "Noto Sans SC", "Segoe UI Variable Text", "Microsoft YaHei UI", sans-serif' },
  system: { label: "系统经典", family: '"Segoe UI Variable Text", "Segoe UI", "Microsoft YaHei UI", sans-serif' },
  rounded: { label: "轻盈等线", family: '"HarmonyOS Sans SC", "MiSans", "PingFang SC", "DengXian", "YouYuan", "Noto Sans SC", "Microsoft YaHei UI", sans-serif' },
  serif: { label: "雅致书卷", family: '"Noto Serif SC", "Source Han Serif SC", "Songti SC", "STSong", "KaiTi", "FangSong", Georgia, serif' },
  mono: { label: "极客等宽", family: '"JetBrains Mono", "Cascadia Code", "Cascadia Mono", "Consolas", "Noto Sans SC", "Microsoft YaHei UI", monospace' },
} as const;

export type Skin = "perspective-glass" | "macos-frosted" | "liquid-glass" | "floating-minimal";
export type ShelfShape = typeof shelfShapes[number][0];
export type ShelfMaterial = typeof shelfMaterials[number][0];
export type SettingsTheme = "light" | "dark" | "system";
export type IconShape = "default" | "rounded" | "circle";

export function iconBorderRadius(shape: IconShape, radius: number) {
  return shape === "rounded" ? `${radius}px` : shape === "circle" ? "50%" : "0px";
}
export type Edge = "bottom" | "top" | "left" | "right";
export type ZOrder = "always_on_top" | "smart_avoid" | "desktop_only";
export type Settings = {
  customCss: string;
  settingsTheme: SettingsTheme;
  uiFont: keyof typeof uiFonts | "custom";
  customFont: string | null;
  skin: Skin;
  shelfShape: ShelfShape;
  shelfMaterial: ShelfMaterial;
  iconSize: number;
  gap: number;
  opacity: number;
  iconOpacity: number;
  iconShape: IconShape;
  iconRadius: number;
  dockRadius: number;
  magnificationEnabled: boolean;
  magnificationScale: number;
  magnificationRange: number;
  magnificationLift: number;
  edge: Edge;
  edgeOffset: number;
  monitor: string | null;
  positionLocked: boolean;
  customPos: { x: number; y: number; anchor: "window" | "rail" } | null;
  zOrder: ZOrder;
  autoHide: boolean;
  triggerDelay: number;
  leaveDebounce: number;
  fullscreenSuppress: boolean;
  autostart: boolean;
  libraryPath: string;
  appScanDirs: string[];
};

export type LocalApp = {
  name: string;
  target: string;
  args?: string;
  workingDir?: string;
  iconSource?: string;
  subtitle?: string;
  aliases?: string;
};

export type Shortcut = {
  kind: "shortcut";
  id: string;
  name: string;
  path: string;
  workingDir: string;
  args: string;
  iconRevision: number;
  customIcon: boolean;
  runAsAdmin?: boolean;
  iconShape?: IconShape;
  iconRadius?: number;
};

export type Group = { kind: "group"; id: string; name: string; icon?: string; iconShape?: IconShape; children: Shortcut[] };
export type Item = Shortcut | Group | { kind: "separator"; id: string };
export type CustomFont = { file: string; name: string; version: string };
type SettingsWindowState = { x: number; y: number; width: number; height: number; maximized: boolean };
export type Snapshot = { config: { settings: Settings; items: Item[]; settingsWindow?: SettingsWindowState }; revision: number; assetRevision: number; customFonts: CustomFont[] };

export type BackupSummary = { icons: number; fonts: number };
export type RestoreResult = BackupSummary & { snapshot: Snapshot };
export const AssetRevision = createContext(0);

export function customFamily(font: CustomFont, assetRevision: number) {
  return CSS.escape(`RayDock-${font.file}-${font.version}-${assetRevision}`);
}
export type SettingsPatch = Partial<Settings>;
export type SettingsUpdate = { kind: "patch"; patch: SettingsPatch } | { kind: "reset" };
export type Monitor = { id: string; primary: boolean; width: number; height: number; dpi: number };
export type SettingsView = { page: "preferences"; tab: "behavior" | "appearance" } | { page: "editor"; id: string | null; relocate: boolean };
export type LibraryIcon = { name: string; path: string };
export type Report = (message: string) => void;

export async function send<T = void>(command: string, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(command, args);
}

export function saveSettings(update: SettingsUpdate): Promise<Snapshot> {
  return send("save_settings", { update });
}

export function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function useEvent<T>(name: string, onEvent: (payload: T) => void, report: Report) {
  const dispatch = useEffectEvent(onEvent);
  const failed = useEffectEvent((error: unknown) => report(errorText(error)));
  useEffect(() => {
    let live = true;
    const unlisten = listen<T>(name, ({ payload }) => {
      if (live) dispatch(payload);
    });
    unlisten.catch(failed);
    return () => {
      live = false;
      void unlisten.then(stop => stop(), () => undefined);
    };
  }, [name]);
}

export function useCommandState<T>(command: string, event: string, report: Report) {
  const [value, setValue] = useState<T>();
  useEffect(() => {
    let live = true;
    let revision = 0;
    const reload = () => {
      const request = ++revision;
      void send<T>(command).then(next => {
        if (live && request === revision) setValue(next);
      }, error => { if (live) report(errorText(error)); });
    };
    const unlisten = listen(event, reload);
    void unlisten.then(reload, error => report(errorText(error)));
    return () => {
      live = false;
      void unlisten.then(stop => stop(), () => undefined);
    };
  }, [command, event, report]);
  return value;
}

export function imageSource(path: string) {
  return convertFileSrc(path, "ray-icon");
}

export function iconSource(item: Shortcut) {
  return item.iconRevision > 0
    ? `${imageSource(item.id)}?v=${item.iconRevision}`
    : undefined;
}
