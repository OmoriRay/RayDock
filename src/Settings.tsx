import { customCssLimit, scopeCustomCss } from "./customCss";
import { ShapedIcon } from "./ShapedIcon";
import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { CSSProperties } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { SettingsWrites } from "./settingsWrites";
import { commitFocusedInput, trackWrite, windowFlush } from "./windowFlush";
import { version } from "../package.json";
import { Glyph } from "./Glyph";
import { Panel, CollapsibleRows, DockPreviewStage, IosSegmented, IosSelect, IosSliderRow, IosSwitch, OverlayScrollbar, ShelfPreview, SquircleIcon } from "./SettingsUi";
import { AssetRevision, customFamily, errorText, iconSource, imageSource, saveSettings, send, shelfShapes, shelfMaterials, uiFonts, useCommandState } from "./model";
import type { BackupSummary, RestoreResult, Monitor, Report, Settings as Preferences, SettingsPatch, SettingsView, Snapshot } from "./model";
import { IconLibrary } from "./IconLibrary";
import { ShortcutsManager } from "./ShortcutsManager";
import type { Destination } from "./ShortcutsManager";
import "./settings.css";

type Tab = "appearance" | "behavior" | "shortcuts" | "library";
type PageProps = { value: Preferences; update: (patch: SettingsPatch, debounce?: boolean) => void };
const shapeOptions = [["default", "默认"], ["rounded", "圆角矩形"], ["circle", "圆形"]] as const;
const edgeOptions = [["bottom", "底部"], ["top", "顶部"], ["left", "左侧"], ["right", "右侧"]] as const;
const themeOptions = [["light", "浅色"], ["dark", "深色"], ["system", "自动"]] as const;
const links = [
  { id: "appearance", label: "外观" }, { id: "behavior", label: "行为" }, { id: "shortcuts", label: "快捷方式" }, { id: "library", label: "图标库" },
] as const;

const cssExamples = [
  ["示例：流光描边", ".shelf {\n  outline: 1px solid #89dfff;\n  outline-offset: 2px;\n}"],
  ["示例：柔和光晕", ".dock-icon:hover, .dock-cell:hover .dock-icon {\n  filter: drop-shadow(0 0 8px #88a9ff9c);\n}"],
] as const;
const cssEncoder = new TextEncoder();

function CustomCssEditor({ value, update }: { value: string; update: PageProps["update"] }) {
  const [overflow, setOverflow] = useState(false);
  useEffect(() => setOverflow(false), [value]);
  const invalid = useMemo(() => Boolean(value.trim() && !scopeCustomCss(value)), [value]);
  const size = cssEncoder.encode(value).length;

  function accept(customCss: string, debounce = false) {
    const tooLong = cssEncoder.encode(customCss).length > customCssLimit;
    setOverflow(tooLong);
    if (!tooLong) update({ customCss }, debounce);
    return !tooLong;
  }

  return <details className="panel custom-css">
    <summary>
      <Glyph name="chevronRight" />
      <strong>高级自定义 CSS</strong>
      {value.trim() && !invalid && <span className="custom-css-enabled">已启用</span>}
    </summary>
    <div className="custom-css-body">
      <p>仅作用于 Dock 悬浮栏外观，不影响设置窗口，实时生效。</p>
      <ul className="custom-css-selectors" aria-label="常用选择器">
        <li><code>.shelf</code> 底座</li>
        <li><code>.dock-cell</code> 图标项</li>
        <li><code>.dock-tooltip</code> 提示</li>
        <li><code>.separator-line</code> 分隔线</li>
      </ul>
      <textarea aria-label="自定义 CSS" aria-describedby="custom-css-size" aria-invalid={overflow || invalid}
        rows={8} spellCheck={false} value={value} onChange={event => accept(event.target.value, true)}
        onKeyDown={event => {
          if (event.key !== "Tab" || event.shiftKey || event.ctrlKey || event.altKey || event.metaKey) return;
          event.preventDefault();
          const field = event.currentTarget;
          const { selectionStart: start, selectionEnd: end } = field;
          if (accept(value.slice(0, start) + "  " + value.slice(end), true)) {
            field.setRangeText("  ", start, end, "end");
          }
        }} />
      <p id="custom-css-size" className="custom-css-size" role={overflow || invalid ? "alert" : undefined}>
        {overflow ? "本次输入超过 64 KB，请缩短后重试。" : invalid ? "无法解析 CSS，样式未生效。" : size.toLocaleString() + " / 65,536 字节"}
      </p>
      <div className="custom-css-actions">
        {cssExamples.map(([label, css]) => <button key={label} type="button" className="secondary"
          onClick={() => accept(css)}>{label}</button>)}
        <button type="button" className="secondary" disabled={!value} onClick={() => accept("")}>清空样式</button>
      </div>
    </div>
  </details>;
}

function Appearance({ value, update, fonts, fontBusy, manageFont }: PageProps & {
  fonts: Snapshot["customFonts"]; fontBusy: boolean; manageFont: (file?: string) => void;
}) {
  const assetRevision = useContext(AssetRevision);
  return <>
    <DockPreviewStage value={value} />
    <section className="panel"><h2>底座形态</h2>
      <div className="shape-grid">
        {shelfShapes.map(([shape, name]) => <button key={shape} type="button" className="shape-card" aria-pressed={value.shelfShape === shape}
          onClick={() => update({ shelfShape: shape })}>
          <ShelfPreview shape={shape} material={value.shelfMaterial} /><strong>{name}</strong>
          {value.shelfShape === shape && <span className="selection-check" aria-hidden="true"><Glyph name="check" /></span>}
        </button>)}
      </div>
    </section>
    <Panel title="界面字体">
      <p className="font-detail">Dock 和设置共用此字体。可导入 TTF、OTF、WOFF 或 WOFF2 文件（最大 50 MB）。</p>
      <div className="font-options" role="group" aria-label="界面字体">
        {(Object.keys(uiFonts) as (keyof typeof uiFonts)[]).map(font =>
          <button type="button" key={font} aria-pressed={value.uiFont === font}
            disabled={fontBusy} style={{ fontFamily: uiFonts[font].family }} onClick={() => update({ uiFont: font, customFont: null })}>
            {uiFonts[font].label}
          </button>)}
        {fonts.map(font => <span className="custom-font" key={font.file}>
          <button type="button" disabled={fontBusy} title={font.file}
            aria-pressed={value.uiFont === "custom" && value.customFont === font.file}
            style={{ fontFamily: `${customFamily(font, assetRevision)}, ${uiFonts.modern.family}` }}
            onClick={() => update({ uiFont: "custom", customFont: font.file })}>{font.name}</button>
          <button type="button" className="remove-font" disabled={fontBusy} aria-label={`移除 ${font.file}`}
            onClick={event => { event.stopPropagation(); manageFont(font.file); }}>×</button>
        </span>)}
        <button type="button" className="import-font" disabled={fontBusy} onClick={() => manageFont()}>
          {fontBusy ? "处理中…" : "+ 导入字体"}
        </button>
      </div>
    </Panel>
    <Panel title="尺寸与形状">
      <IosSliderRow icon="size" label="图标大小" value={value.iconSize} min={32} max={96} unit=" px" onChange={iconSize => update({ iconSize }, true)} />
      <IosSliderRow icon="gap" label="图标间距" value={value.gap} min={0} max={28} unit=" px" onChange={gap => update({ gap }, true)} />
      <div className="ios-row"><SquircleIcon name="shape" /><span className="row-title">图标形状</span>
        <IosSegmented label="图标形状" options={shapeOptions} value={value.iconShape} onChange={iconShape => update({ iconShape })} />
      </div>
      <CollapsibleRows open={value.iconShape === "rounded"}>
        <IosSliderRow icon="radius" label="圆角半径" value={value.iconRadius} min={0} max={32} unit=" px" onChange={iconRadius => update({ iconRadius }, true)} />
      </CollapsibleRows>
      <IosSliderRow icon="dockRadius" label="底座圆角" value={value.dockRadius} min={0} max={32} unit=" px" onChange={dockRadius => update({ dockRadius }, true)} />
    </Panel>
    <Panel title="玻璃与透明度">
      <div className="ios-row"><SquircleIcon name="glass" /><span className="row-title">玻璃材质</span>
        <IosSegmented label="玻璃材质" options={shelfMaterials} value={value.shelfMaterial}
          disabled={value.shelfShape === "none"} onChange={shelfMaterial => update({ shelfMaterial })} />
      </div>
      <IosSliderRow icon="glass" label="底座不透明度" value={Math.round(value.opacity * 100)} min={0} max={100} unit="%" onChange={opacity => update({ opacity: opacity / 100 }, true)} />
      <IosSliderRow icon="iconOpacity" label="图标不透明度" value={Math.round(value.iconOpacity * 100)} min={20} max={100} unit="%" onChange={iconOpacity => update({ iconOpacity: iconOpacity / 100 }, true)} />
    </Panel>
    <Panel title="悬停波浪效果">
      <IosSwitch icon="wave" label="波浪放大" detail="指针经过时，附近的图标会浮起并放大。" checked={value.magnificationEnabled} update={magnificationEnabled => update({ magnificationEnabled })} />
      <CollapsibleRows open={value.magnificationEnabled}>
        <IosSliderRow icon="zoom" label="放大倍率" value={value.magnificationScale} min={1} max={1.85} step={0.01} unit="×" onChange={magnificationScale => update({ magnificationScale }, true)} />
        <IosSliderRow icon="ripple" label="波浪范围" value={value.magnificationRange} min={1} max={4.5} step={0.1} onChange={magnificationRange => update({ magnificationRange }, true)} />
        <IosSliderRow icon="lift" label="浮起距离" value={value.magnificationLift} min={0} max={24} unit=" px" onChange={magnificationLift => update({ magnificationLift }, true)} />
      </CollapsibleRows>
    </Panel>
    <CustomCssEditor value={value.customCss} update={update} />
  </>;
}

type BackupAction = "export" | "import";

function BackupPanel({ busy, status, run }: { busy: boolean; status: string; run: (action: BackupAction) => void }) {
  const [confirm, setConfirm] = useState(false);
  return <Panel title="备份与恢复">
    <div className="backup-panel">
      <p>打包导出或恢复当前配置、自定义图标与导入字体（.zip）。</p>
      {confirm && <p id="backup-confirm">恢复将覆盖当前配置、图标和字体。请选择要恢复的备份。</p>}
      <div className="backup-actions">
        <button type="button" className="secondary" disabled={busy || confirm} onClick={() => run("export")}>导出备份</button>
        {confirm ? <>
          <button type="button" className="secondary" aria-describedby="backup-confirm" onClick={() => { setConfirm(false); run("import"); }}>确认覆盖恢复</button>
          <button type="button" className="secondary" onClick={() => setConfirm(false)}>取消</button>
        </> : <button type="button" className="secondary" disabled={busy} onClick={() => setConfirm(true)}>导入恢复</button>}
      </div>
      <p role="status">{busy ? "处理中…" : status}</p>
    </div>
  </Panel>;
}

function Behavior({ value, update, report, backup }: PageProps & { report: Report; backup: React.ReactNode }) {
  const [monitors, setMonitors] = useState<Monitor[]>([]);
  const refresh = useCallback(() => {
    void send<Monitor[]>("monitors").then(setMonitors, error => report(errorText(error)));
  }, [report]);
  useEffect(() => {
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refresh]);
  return <>
    <Panel title="停靠与显示">
      <div className="ios-row"><SquircleIcon name="edge" /><span className="row-title">屏幕边缘</span>
        <IosSegmented label="屏幕边缘" value={value.edge} options={edgeOptions} onChange={edge => update({ edge, customPos: null })} />
      </div>
      <IosSliderRow icon="edgeOffset" label="边缘距离" value={value.edgeOffset} min={0} max={30} step={0.5} unit="%" onChange={edgeOffset => update({ edgeOffset, customPos: null }, true)} />
      <div className="ios-row"><SquircleIcon name="monitor" /><span className="row-title">显示器</span>
        <IosSelect ariaLabel="显示器" value={value.monitor ?? ""} onChange={monitor => update({ monitor: monitor || null, customPos: null })}
          options={[
            { value: "", label: "主显示器" },
            ...monitors.map(monitor => ({
              value: monitor.id,
              label: `${monitor.id.split("DISPLAY").at(-1)} · ${monitor.width} × ${monitor.height} · ${Math.round(monitor.dpi / 96 * 100)}%${monitor.primary ? " · 主显示器" : ""}`,
            })),
            ...(value.monitor && !monitors.some(monitor => monitor.id === value.monitor)
              ? [{ value: value.monitor, label: "显示器已断开，正在使用主显示器" }] : []),
          ]} />
      </div>
      <div className="ios-row"><SquircleIcon name="layer" /><span className="row-title">窗口层级</span>
        <IosSelect ariaLabel="窗口层级" value={value.zOrder} onChange={zOrder => update({ zOrder: zOrder as Preferences["zOrder"] })}
          options={[
            { value: "always_on_top", label: "始终置顶" },
            { value: "smart_avoid", label: "智能避让" },
            { value: "desktop_only", label: "仅在桌面显示" },
          ]} />
      </div>
    </Panel>
    <Panel title="窗口交互">
      <IosSwitch icon="eyeOff" label="自动隐藏" detail={value.customPos ? "将指针移到 Dock 的自定义位置即可显示。" : "将指针移到屏幕边缘即可显示 Dock。"}
        checked={value.autoHide} update={autoHide => update({ autoHide })} />
      <CollapsibleRows open={value.autoHide}>
        <IosSliderRow icon="timer" label="显示延迟" value={value.triggerDelay} min={0} max={2000} step={10} unit=" ms" onChange={triggerDelay => update({ triggerDelay }, true)} />
        <IosSliderRow icon="hourglass" label="隐藏延迟" value={value.leaveDebounce} min={0} max={3000} step={10} unit=" ms" onChange={leaveDebounce => update({ leaveDebounce }, true)} />
      </CollapsibleRows>
      <IosSwitch icon="lock" label="锁定面板" detail="解锁后，可拖动 Dock 底座调整位置，也可拖动图标或分隔符排序。" checked={value.positionLocked} update={positionLocked => update({ positionLocked })} />
      <div className="ios-row"><SquircleIcon name="anchor" /><span className="row-title">停靠位置</span>
        <button className="secondary" type="button" onClick={() => update({ customPos: null })}>恢复居中</button>
      </div>
      <IosSwitch icon="fullscreen" label="全屏避让" detail="让全屏游戏或视频覆盖 Dock。" checked={value.fullscreenSuppress} update={fullscreenSuppress => update({ fullscreenSuppress })} />
    </Panel>
    <Panel title="系统">
      <IosSwitch icon="autostart" label="随 Windows 启动" checked={value.autostart} update={autostart => update({ autostart })} />
    </Panel>
    {backup}
  </>;
}

function LibraryPage({ directory, report, update, onPick, selected }: {
  directory: string; report: Report; selected?: string; update: (patch: SettingsPatch) => void; onPick: (path: string) => void;
}) {
  const [location, setLocation] = useState(directory);
  useEffect(() => setLocation(directory), [directory]);
  async function browse() {
    try {
      const path = await send<string | null>("pick_folder");
      if (path) update({ libraryPath: path });
    } catch (error) {
      report(errorText(error));
    }
  }
  return <>
    <details className="library-folder"><summary>图标库文件夹</summary>
      <form className="inline-field" onSubmit={event => { event.preventDefault(); update({ libraryPath: location.trim() }); }}>
        <input aria-label="图标库文件夹" value={location} onChange={event => setLocation(event.target.value)} />
        <button className="secondary" type="button" onClick={() => void browse()}>浏览</button>
        <button className="primary" type="submit">应用</button>
      </form>
    </details>
    <IconLibrary selected={selected} directory={directory} report={report} onPick={onPick} />
  </>;
}

function WindowControls({ report }: { report: Report }) {
  const appWindow = getCurrentWindow();
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    const win = getCurrentWindow();
    let active = true;
    const refresh = () => win.isMaximized().then(result => { if (active) setMaximized(result); });
    const onError = (error: unknown) => report(errorText(error));
    const unlisten = win.onResized(() => { void refresh().catch(onError); });
    void unlisten.then(refresh).catch(onError);
    return () => { active = false; void unlisten.then(stop => stop(), () => undefined); };
  }, [report]);
  const buttons = [
    ["minimize", "最小化", () => appWindow.minimize()],
    [maximized ? "restore" : "maximize", maximized ? "还原" : "最大化", () => appWindow.toggleMaximize()],
    ["close", "关闭", () => appWindow.close()],
  ] as const;
  return <div className="window-controls" data-tauri-drag-region>{buttons.map(([icon, label, action]) =>
    <button type="button" key={icon === "restore" ? "maximize" : icon} className={icon} title={label} aria-label={label}
      onClick={() => void action().catch(error => report(errorText(error)))}><span className="window-dot"><Glyph name={icon} strokeWidth={2.4} /></span></button>)}</div>;
}

export function Settings({ snapshot: observed, report, message }: { snapshot: Snapshot; report: Report; message: string }) {
  const external = useCommandState<SettingsView>("settings_view", "settings-view", report);
  const [tab, setTab] = useState<Tab>("appearance");
  const [editor, setEditor] = useState<Destination>();
  const [route, setRoute] = useState(0);
  const editorFlush = useRef<() => Promise<void>>(undefined);
  const [pendingIcon, setPendingIcon] = useState<{ path: string }>();
  const [saved, setSaved] = useState<Snapshot>();
  const [fontBusy, setFontBusy] = useState(false);
  const [backupBusy, setBackupBusy] = useState(false);
  const [backupStatus, setBackupStatus] = useState("");
  const [draft, setDraft] = useState<SettingsPatch>({});
  const queue = useRef(Promise.resolve());
  function ordered<T>(task: () => Promise<T>) {
    const write = queue.current.then(task);
    queue.current = write.then(() => undefined, () => undefined);
    return write;
  }
  const accept = useCallback((next: Snapshot) => {
    setSaved(previous => previous && previous.revision > next.revision ? previous : next);
  }, []);
  const [writes] = useState(() => new SettingsWrites(
    update => ordered(async () => accept(await saveSettings(update))),
    setDraft, error => report(errorText(error)),
  ));
  const snapshot = saved && saved.revision > observed.revision ? saved : observed;
  const current = snapshot.config.settings;
  useEffect(() => setPendingIcon(undefined), [current.libraryPath]);

  const flush = useCallback((importing = false) => {
    commitFocusedInput();
    return Promise.all([importing ? writes.prepareImport() : writes.flush(), editorFlush.current?.()]).then(() => undefined);
  }, [writes]);

  useLayoutEffect(() => {
    windowFlush.settings = flush;
    return () => {
      delete windowFlush.settings;
      void trackWrite(flush()).catch(error => report(errorText(error)));
    };
  }, [flush, report]);

  const navigation = useRef(0);
  const navigate = useCallback((change: () => void) => {
    const request = ++navigation.current;
    void flush().then(() => {
      if (navigation.current === request) change();
    }, error => report(errorText(error)));
  }, [flush, report]);

  useEffect(() => {
    if (external) navigate(() => {
      setTab(external.page === "preferences" ? external.tab : "shortcuts");
      setRoute(value => value + 1);
      setEditor(external.page === "editor" ? { view: external } : undefined);
      setPendingIcon(undefined);
    });
  }, [external, navigate]);

  function update(patch: SettingsPatch, debounce = false) {
    writes.update({ kind: "patch", patch }, debounce);
  }

  function manageFont(file?: string) {
    setFontBusy(true);
    const change = flush().then(() => ordered(async () => {
      const next = file ? await send<Snapshot>("delete_font", { file }) : await send<Snapshot | null>("import_font");
      if (next) accept(next);
    }));
    void trackWrite(change).catch(error => report(errorText(error))).finally(() => setFontBusy(false));
  }

  function runBackup(action: BackupAction) {
    setBackupBusy(true);
    setBackupStatus("");
    const task = flush(action === "import").then(() => ordered(async () => {
      const result = action === "export" ? await send<BackupSummary | null>("export_backup")
        : await send<RestoreResult | null>("import_backup").then(restored => {
          if (restored) accept(restored.snapshot);
          return restored;
        });
      if (!result) return;
      const label = action === "export" ? "已导出备份" : "已恢复备份";
      setBackupStatus(label + "（含 " + result.icons + " 个图标、" + result.fonts + " 个字体）");
    }));
    void trackWrite(task).catch(error => report(errorText(error))).finally(() => setBackupBusy(false));
  }

  function restoreDefaults() {
    writes.update({ kind: "reset" });
  }

  function assign(shortcut: string) {
    if (!pendingIcon) return;
    setTab("shortcuts");
    setRoute(value => value + 1);
    setEditor({ view: { page: "editor", id: shortcut === "new" ? null : shortcut, relocate: false }, icon: pendingIcon });
    setPendingIcon(undefined);
  }

  const value: Preferences = { ...current, ...draft };
  useLayoutEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const resolve = () => {
      document.documentElement.dataset.theme = value.settingsTheme === "system"
        ? (media.matches ? "dark" : "light") : value.settingsTheme;
    };
    resolve();
    media.addEventListener("change", resolve);
    return () => media.removeEventListener("change", resolve);
  }, [value.settingsTheme]);
  return <div className="settings-shell" inert={backupBusy}>
    <aside className="sidebar">
      <div className="brand" data-tauri-drag-region><span><Glyph name="layers" /></span><div><strong>RayDock</strong><small>v{version}</small></div></div>
      <nav aria-label="设置页面" style={{ "--index": links.findIndex(link => link.id === tab) } as CSSProperties}>
        <span className="nav-pill" aria-hidden="true" />
        {links.map(link => <button key={link.id} type="button" aria-current={tab === link.id ? "page" : undefined} onClick={() => {
          navigate(() => { setTab(link.id); setRoute(value => value + 1); setEditor(undefined); setPendingIcon(undefined); });
        }}><SquircleIcon name={link.id} nav />{link.label}</button>)}
      </nav>
      <div className="theme-switch"><IosSegmented label="设置窗口主题" options={themeOptions}
        value={value.settingsTheme} onChange={settingsTheme => update({ settingsTheme })} /></div>
    </aside>
    <div className="settings-content">
      {tab === "shortcuts" ? <ShortcutsManager key={route} destination={editor} snapshot={snapshot}
        scanDirs={value.appScanDirs} onChangeScanDirs={appScanDirs => update({ appScanDirs })} report={report}
        accept={accept} flushRef={editorFlush} navigate={navigate} controls={<WindowControls report={report} />}
        message={message} /> : <>
        <header className="titlebar view-header" data-tauri-drag-region>
          <div className="title-drag" data-tauri-drag-region>
            <h1 data-tauri-drag-region>{links.find(link => link.id === tab)!.label}</h1>
          </div>
          {tab === "appearance" && <button className="secondary reset" type="button" onClick={restoreDefaults}>恢复默认设置</button>}
          <WindowControls report={report} />
        </header>
        {message && <div className="settings-error" role="alert">{message}</div>}
        {tab === "library" && pendingIcon && <div className="assign-icon">
          <img src={imageSource(pendingIcon.path)} alt="" />
          <div className="field">将所选图标应用到
            <IosSelect key={pendingIcon.path} autoOpen value="" ariaLabel="将所选图标应用到" placeholder="请选择快捷方式…"
              onChange={assign} options={[
                { value: "new", label: "新建快捷方式", icon: <Glyph name="plus" /> },
                ...snapshot.config.items.filter(item => item.kind === "shortcut").map(item => {
                  const src = iconSource(item);
                  return { value: item.id, label: item.name, icon: src ? <ShapedIcon iconSize={current.iconSize} src={src} shape={item.iconShape ?? current.iconShape} radius={item.iconRadius ?? current.iconRadius} /> : <Glyph name="box" /> };
                }),
              ]} />
          </div>
          <button className="text-button" aria-label="取消图标选择" onClick={() => setPendingIcon(undefined)}><Glyph name="close" /></button>
        </div>}
        <OverlayScrollbar key={tab}>
          {tab === "appearance" ? <Appearance value={value} update={update} fonts={snapshot.customFonts} fontBusy={fontBusy} manageFont={manageFont} />
            : tab === "behavior" ? <Behavior value={value} update={update} report={report}
              backup={<BackupPanel busy={backupBusy} status={backupStatus} run={runBackup} />} />
              : <LibraryPage selected={pendingIcon?.path} directory={current.libraryPath} update={update} report={report} onPick={path => setPendingIcon({ path })} />}
        </OverlayScrollbar>
      </>}
    </div>
  </div>;
}
