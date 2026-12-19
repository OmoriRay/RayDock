import { useCallback, useEffect, useLayoutEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { GroupDrawer } from "./GroupDrawer";
import { DragGhost } from "./DragGhost";
import { Dock } from "./Dock";
import { registerWindowFlush } from "./windowFlush";
import { Settings } from "./Settings";
import { AssetRevision, customFamily, imageSource, uiFonts, useCommandState, useEvent } from "./model";
import type { Snapshot } from "./model";
import "./styles.css";

const settingsWindow = new URLSearchParams(location.search).get("window") === "settings";
const drawerWindow = new URLSearchParams(location.search).get("window") === "drawer";
const ghostWindow = new URLSearchParams(location.search).get("window") === "ghost";
if (drawerWindow) document.documentElement.dataset.drawer = "true";
document.documentElement.dataset.window = settingsWindow || drawerWindow ? "settings" : "dock";
function textInput(target: EventTarget | null) {
  return target instanceof HTMLElement && (target.isContentEditable || target instanceof HTMLTextAreaElement
    || target instanceof HTMLInputElement && /^(text|search|url|email|tel|password|number)$/.test(target.type));
}
window.addEventListener("keydown", event => {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "a" && !textInput(document.activeElement))
    event.preventDefault();
});
// Suppress WebView2's default navigation if a file lands outside an import page.
window.addEventListener("drop", event => {
  if (event.dataTransfer?.types.includes("Files")) event.preventDefault();
});
if (drawerWindow) {
  document.addEventListener("contextmenu", event => event.preventDefault());
} else if (settingsWindow) {
  document.addEventListener("contextmenu", event => {
    if (!textInput(event.target)) event.preventDefault();
  });
}

function App() {
  const [notice, setNotice] = useState<{ text: string } | null>(null);
  const message = notice?.text ?? "";
  const report = useCallback((text: string) => setNotice(text ? { text } : null), []);
  useEvent("dock-error", report, report);
  const snapshot = useCommandState<Snapshot>("snapshot", "dock-config", report);
  useEffect(() => {
    if (!notice) return;
    const timer = setTimeout(() => setNotice(null), settingsWindow || drawerWindow || ghostWindow ? 6500 : 3500);
    return () => clearTimeout(timer);
  }, [notice]);

  const font = snapshot?.config.settings.uiFont ?? "modern";
  const active = font === "custom"
    ? snapshot?.customFonts.find(entry => entry.file === snapshot.config.settings.customFont)
    : undefined;
  const assetRevision = snapshot?.assetRevision ?? 0;
  const activeFamily = active && customFamily(active, assetRevision);
  useLayoutEffect(() => {
    const style = document.documentElement.style;
    style.setProperty("--ui-font", uiFonts[font === "custom" ? "modern" : font].family);
    if (!activeFamily) return;
    let current = true;
    void document.fonts.load(`14px ${activeFamily}`).then(faces => {
      if (current && faces.length) {
        style.setProperty("--ui-font", `${activeFamily}, "SF Pro Text", "PingFang SC", "Noto Sans SC", "Segoe UI Variable Text", "Microsoft YaHei UI", sans-serif`);
      }
    }, () => {
      if (current) report("无法加载所选字体，已使用现代柔黑。");
    });
    return () => { current = false; };
  }, [font, activeFamily, report]);

  if (ghostWindow) return <AssetRevision value={assetRevision}><DragGhost snapshot={snapshot} report={report} /></AssetRevision>;
  if (!snapshot) return message ? <div className="settings-error" role="alert">{message}</div> : null;
  const fonts = settingsWindow ? snapshot.customFonts : active ? [active] : [];
  return <AssetRevision value={assetRevision}>
    <style>{fonts.map(entry => {
      const url = `${imageSource("fonts")}/${encodeURIComponent(entry.file)}?v=${entry.version}&restore=${assetRevision}`;
      return `@font-face { font-family: ${customFamily(entry, assetRevision)}; src: url("${url}"); font-display: swap; }`;
    }).join("\n")}</style>
    {drawerWindow ? <GroupDrawer snapshot={snapshot} report={report} message={message} /> : settingsWindow
      ? <Settings snapshot={snapshot} report={report} message={message} />
      : <Dock snapshot={snapshot} report={report} message={message} />}
  </AssetRevision>;
}

const root = createRoot(document.getElementById("root")!);
void (ghostWindow ? Promise.resolve() : registerWindowFlush()).then(() => root.render(<App />),
  error => root.render(<div role="alert">{String(error)}</div>));
