import { useEffect, useRef, useState } from "react";
import { Glyph } from "./Glyph";
import { IosSegmented, OverlayScrollbar } from "./SettingsUi";
import { errorText, imageSource, send } from "./model";
import type { Item } from "./model";
import {
  addScanDir, filterApps, localAppPreview, localTargetKey, removeScanDir, reserveLocalTarget,
  scanDirLabel, scanDirsCacheKey, systemApps,
} from "./localApps";
import type { LocalApp } from "./localApps";

const tabs = [["system", "系统常用"], ["installed", "本机应用"]] as const;
let catalog: { key: string; promise: Promise<LocalApp[]> } | undefined;

export function LocalAppPicker({ items, scanDirs, onChangeScanDirs, add, close, busy, message }: {
  items: Item[]; scanDirs: string[]; onChangeScanDirs: (dirs: string[]) => void;
  add: (app: LocalApp) => Promise<void>; close: () => void; busy: boolean; message: string;
}) {
  const pending = useRef(new Set<string>());
  const dialog = useRef<HTMLDialogElement>(null);
  const [tab, setTab] = useState<"system" | "installed">("system");
  const [query, setQuery] = useState("");
  const [terminal, setTerminal] = useState("cmd.exe");
  const [installed, setInstalled] = useState<LocalApp[]>();
  const [loading, setLoading] = useState(false);
  const [pickingDir, setPickingDir] = useState(false);
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);
  const dirsKey = scanDirsCacheKey(scanDirs);
  const dirsRef = useRef(scanDirs);
  dirsRef.current = scanDirs;

  useEffect(() => {
    const panel = dialog.current!;
    panel.showModal();
    void send<string>("terminal_target").then(setTerminal, reason => setError(errorText(reason)));
    return () => panel.close();
  }, []);

  useEffect(() => {
    if (tab !== "installed") return;
    let active = true;
    setError("");
    if (!catalog || catalog.key !== dirsKey) {
      const requestKey = dirsKey;
      const promise = send<LocalApp[]>("installed_apps", { scanDirs: dirsRef.current }).catch(reason => {
        if (catalog?.promise === promise) catalog = undefined;
        throw reason;
      });
      catalog = { key: requestKey, promise };
    }
    setLoading(true);
    void catalog.promise.then(
      result => { if (active) { setInstalled(result); setLoading(false); } },
      reason => { if (active) { setError(errorText(reason)); setLoading(false); } },
    );
    return () => { active = false; };
  }, [tab, dirsKey, attempt]);

  async function addFolder() {
    if (pickingDir) return;
    setPickingDir(true);
    try {
      const picked = await send<string | null>("pick_folder");
      if (!picked) return;
      const next = addScanDir(dirsRef.current, picked);
      if (next.length !== dirsRef.current.length) {
        onChangeScanDirs(next);
      }
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setPickingDir(false);
    }
  }

  function refresh() {
    catalog = undefined;
    setAttempt(n => n + 1);
  }

  const entries = filterApps(tab === "system" ? systemApps(terminal) : installed ?? [], query);
  const existing = new Set(items.flatMap(item => item.kind === "shortcut" ? [localTargetKey(item.path, item.args)] : []));
  function pick(entry: LocalApp, key: string) {
    if (busy || !reserveLocalTarget(key, existing, pending.current)) return;
    const release = () => { pending.current.delete(key); };
    void add(entry).then(release, release);
  }
  return <dialog ref={dialog} className="local-picker" aria-labelledby="local-picker-title"
    onCancel={event => { event.preventDefault(); close(); }}
    onClick={event => {
      if (event.target !== event.currentTarget) return;
      const rect = event.currentTarget.getBoundingClientRect();
      if (event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom) close();
    }}>
    <header><h2 id="local-picker-title">添加本机应用</h2><button className="secondary" aria-label="关闭" onClick={close}>×</button></header>
    <IosSegmented label="应用来源" options={tabs} value={tab} onChange={setTab} />
    <label className="search-box"><Glyph name="search" /><input autoFocus type="search" value={query} aria-label="搜索本机应用"
      placeholder="搜索名称或关键词" onChange={event => setQuery(event.target.value)} /></label>
    {tab === "installed" && <div className="scan-dirs-bar">
      <div className="scan-dirs-head">
        <span className="scan-dirs-title"><Glyph name="folder" />自定义扫描目录</span>
        <div className="scan-dirs-actions">
          <button type="button" className="text-button" disabled={pickingDir} onClick={() => void addFolder()}>
            {pickingDir ? "选择中…" : "+ 添加目录"}
          </button>
          <button type="button" className="scan-refresh" disabled={loading} title="重新扫描本机应用"
            aria-label="重新扫描本机应用" onClick={refresh}><Glyph name="refresh" /></button>
        </div>
      </div>
      {scanDirs.length > 0
        ? <div className="scan-dir-chips">{scanDirs.map(dir => <span className="scan-dir-chip" key={dir} title={dir}>
          <span>{scanDirLabel(dir)}</span>
          <button type="button" aria-label={`移除扫描目录 ${dir}`}
            onClick={() => onChangeScanDirs(removeScanDir(scanDirs, dir))}>×</button>
        </span>)}</div>
        : <p className="scan-dirs-note">已自动扫描系统清单与各盘 Apps 目录，也可添加其他绿色软件文件夹。</p>}
    </div>}
    {(message || error) && <div role="alert">{message || error} {error && tab === "installed" && <button className="text-button" onClick={refresh}>重试</button>}</div>}
    <OverlayScrollbar key={tab}>
      {entries.map(entry => {
        const key = localTargetKey(entry.target, entry.args);
        const added = existing.has(key);
        const disabled = added || busy || pending.current.has(key);
        return <div className="local-app-row" key={key}>
          <span className="shortcut-thumb"><Glyph name="box" /><img src={imageSource(localAppPreview(entry))} loading="lazy" alt=""
            onLoad={event => { event.currentTarget.style.opacity = "1"; }} onError={event => { event.currentTarget.style.opacity = "0"; }} /></span>
          <span className="local-app-label"><strong>{entry.name}</strong><small title={entry.target}>{entry.subtitle ?? entry.target}</small></span>
          <button className="secondary" disabled={disabled} aria-disabled={disabled} data-added={added} onClick={() => pick(entry, key)}
            aria-label={entry.name + (added ? "，已添加" : "，添加")}>{added ? "✓ 已添加" : "+ 添加"}</button>
        </div>;
      })}
      {!entries.length && !error && <p className="manager-hint" role="status">{tab === "installed" && (loading || !installed) ? "正在扫描本机应用…" : "未找到匹配的项目"}</p>}
    </OverlayScrollbar>
  </dialog>;
}
