import type { LocalApp } from "./model";
export type { LocalApp } from "./model";

export function systemApps(terminal: string): LocalApp[] {
  const entries = [
    ["此电脑", "shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}", "系统位置", "计算机 我的电脑 This PC Computer"],
    ["回收站", "shell:::{645FF040-5081-101B-9F08-00AA002F954E}", "系统位置", "Recycle Bin"],
    ["控制面板", "shell:::{26EE0668-A00A-44D7-9371-BEB064C98683}", "系统管理", "Control Panel"],
    ["Windows 设置", "ms-settings:", "系统管理", "系统设置 Settings"],
    ["文件资源管理器", "explorer.exe", "文件管理", "资源管理器 Explorer"],
    ["网络", "shell:::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}", "系统位置", "网上邻居 Network"],
    ["桌面", "shell:Desktop", "用户文件夹", "Desktop"],
    ["下载", "shell:Downloads", "用户文件夹", "Downloads"],
    ["文档", "shell:Personal", "用户文件夹", "Documents"],
    ["用户文件夹", "shell:Profile", "系统位置", "Profile"],
    ["任务管理器", "taskmgr.exe", "系统管理", "Task Manager"],
    ["计算器", "calc.exe", "系统工具", "Calculator"],
    ["记事本", "notepad.exe", "系统工具", "Notepad"],
    [terminal === "wt.exe" ? "Windows 终端" : "命令提示符", terminal, "系统工具", "终端 命令提示符 Terminal CMD"],
    ["截图工具", "ms-screenclip:", "系统工具", "Snipping Tool"],
  ];
  return entries.map(([name, target, subtitle, aliases]) => ({ name, target, subtitle, aliases }));
}

export function filterApps(apps: LocalApp[], query: string) {
  const words = query.toLowerCase().trim().split(/\s+/);
  return apps.filter(({ name, target, aliases }) => {
    const text = [name, target, aliases].join(" ").toLowerCase();
    return words.every(word => text.includes(word));
  });
}

export function localAppPreview(entry: LocalApp) {
  return "preview/" + (entry.iconSource || entry.target);
}

export function localTargetKey(target: string, args = "") {
  return JSON.stringify([target.trim().replaceAll("/", "\\").toLowerCase(), args.trim().replace(/\s+/g, " ")]);
}

export function reserveLocalTarget(key: string, existing: ReadonlySet<string>, pending: Set<string>) {
  if (existing.has(key) || pending.has(key)) return false;
  pending.add(key);
  return true;
}

export function scanDirKey(dir: string) {
  const normalized = dir.trim().replaceAll("/", "\\");
  return (normalized.length > 3 ? normalized.replace(/\\+$/, "") : normalized).toLowerCase();
}

export function addScanDir(dirs: readonly string[], dir: string) {
  const trimmed = dir.trim();
  const key = scanDirKey(trimmed);
  if (!key || dirs.some(existing => scanDirKey(existing) === key)) return [...dirs];
  return [...dirs, trimmed];
}

export function removeScanDir(dirs: readonly string[], dir: string) {
  const key = scanDirKey(dir);
  return dirs.filter(existing => scanDirKey(existing) !== key);
}

export function scanDirLabel(dir: string) {
  const cleaned = dir.trim().replaceAll("/", "\\").replace(/\\+$/, "");
  if (!cleaned) return dir;
  const parts = cleaned.split("\\").filter(Boolean);
  return parts.length <= 2 ? cleaned : `${parts[0]}\\…\\${parts[parts.length - 1]}`;
}

export function scanDirsCacheKey(dirs: readonly string[]) {
  return [...new Set(dirs.map(scanDirKey).filter(Boolean))].sort().join("\n");
}
