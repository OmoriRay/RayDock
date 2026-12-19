import { GroupCover } from "./GroupCover";
import { GroupEditor } from "./GroupEditor";
import { rangeSelection, rowGroup, treeRows } from "./groupTree";
import { ShapedIcon } from "./ShapedIcon";
import { useFileDrop, useImportedIds } from "./useFileDrop";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { MouseEvent, ReactNode, RefObject } from "react";
import { LocalAppPicker } from "./LocalAppPicker";
import { Glyph } from "./Glyph";
import { IconLibrary, iconPixels } from "./IconLibrary";
import { CollapsibleRows, IosSegmented, IosSelect, IosSliderRow, IosSwitch, OverlayScrollbar, Panel, SquircleIcon } from "./SettingsUi";
import { errorText, iconBorderRadius, iconSource, imageSource, send, useEvent } from "./model";
import type { IconShape, Item, Report, SettingsView, Shortcut, Snapshot } from "./model";
import { useShortcutReorder } from "./useShortcutReorder";
import { trackWrite } from "./windowFlush";

export type Destination = { view: Extract<SettingsView, { page: "editor" }>; icon?: { path: string } };
type FlushRef = RefObject<(() => Promise<void>) | undefined>;
const shortcutShapeOptions = [[undefined, "跟随全局"], ["default", "默认"], ["rounded", "圆角矩形"], ["circle", "圆形"]] as const;

function Editor({ initial, icon, relocate, snapshot, report, cancel, remove, onSaved, flushRef, savingEditor }: {
  initial?: Shortcut; icon?: string; relocate: boolean; snapshot: Snapshot; report: Report;
  savingEditor: RefObject<boolean>; cancel: () => void; remove: () => void; onSaved: (saved: Snapshot, id: string) => void; flushRef: FlushRef;
}) {
  const [item] = useState(initial);
  const [name, setName] = useState(item?.name ?? "");
  const [path, setPath] = useState(item?.path ?? "");
  const [workingDir, setWorkingDir] = useState(item?.workingDir ?? "");
  const [args, setArgs] = useState(item?.args ?? "");
  const [runAsAdmin, setRunAsAdmin] = useState(item?.runAsAdmin ?? false);
  const [selected, setSelected] = useState(icon);
  const [resetIcon, setResetIcon] = useState(false);
  const { settings } = snapshot.config;
  const [iconShape, setIconShape] = useState(item?.iconShape);
  const [radius, setRadius] = useState(item?.iconRadius);
  const latestRadius = useRef(radius);
  const iconRadius = radius ?? settings.iconRadius;
  const borderRadius = iconBorderRadius(iconShape ?? settings.iconShape, iconShape ? iconRadius : settings.iconRadius);
  const [picker, setPicker] = useState(false);
  const [saving, setSaving] = useState(false);
  const pending = useRef<Promise<void>>(undefined);
  const autoName = useRef("");
  const [preview, setPreview] = useState<{ path: string; url: string }>();
  const mounted = useRef(false);
  const previewUrl = useRef<string>(undefined);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (previewUrl.current) URL.revokeObjectURL(previewUrl.current);
    };
  }, []);
  const targetPath = path.trim();
  const hasScheme = /^[a-z][a-z0-9+.-]+:/i.test(targetPath);
  const direct = !hasScheme && !/\.lnk$/i.test(targetPath);
  const image = selected ? imageSource(selected) : preview?.path === path && (!item?.customIcon || resetIcon) ? preview.url
    : !resetIcon && initial ? iconSource(initial) : undefined;

  async function selectTarget(folder: boolean) {
    try {
      const target = await send<[string, string, number[] | null] | null>("pick_target", { folder, initialDir: path });
      if (!target || !mounted.current) return;
      const [next, display, bytes] = target;
      setPath(next);
      if (!item && (!name || name === autoName.current)) setName(display);
      autoName.current = display;
      if (previewUrl.current) URL.revokeObjectURL(previewUrl.current);
      previewUrl.current = bytes ? URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type: "image/png" })) : undefined;
      setPreview(previewUrl.current ? { path: next, url: previewUrl.current } : undefined);
    } catch (error) { report(errorText(error)); }
  }
  async function openLocation() {
    try {
      await send("open_target_location", { path: targetPath });
    } catch (error) { report(errorText(error)); }
  }
  async function browseWorkingDir() {
    try {
      const folder = await send<string | null>("pick_folder", { initialDir: workingDir.trim() || path });
      if (folder) setWorkingDir(folder);
    } catch (error) { report(errorText(error)); }
  }

  const dirty = () => item ? name !== item.name || path !== item.path || workingDir !== item.workingDir
    || args !== item.args || runAsAdmin !== !!item.runAsAdmin || selected !== undefined
    || (resetIcon && item.customIcon) || iconShape !== item.iconShape || latestRadius.current !== item.iconRadius
    : Boolean(path.trim());

  function save() {
    if (pending.current) return pending.current;
    savingEditor.current = true;
    setSaving(true);
    pending.current = trackWrite(iconPixels(selected).then(pixels => send<Snapshot>("save_item", { draft: {
      expected: item, id: item?.id, name, path, workingDir: direct ? workingDir : "", args: direct ? args : "",
      iconPath: selected, iconPixels: pixels, resetIcon, relocate, iconShape, runAsAdmin,
      iconRadius: iconShape === "rounded" ? latestRadius.current : iconShape === item?.iconShape ? item?.iconRadius : undefined,
    } })).then(saved => {
      onSaved(saved, item?.id ?? saved.config.items.at(-1)!.id);
      report("");
    }).catch(error => {
      pending.current = undefined;
      setSaving(false);
      throw error;
    }).finally(() => { savingEditor.current = false; }));
    return pending.current;
  }
  useLayoutEffect(() => {
    flushRef.current = () => pending.current ?? (dirty() ? save() : Promise.resolve());
    return () => { flushRef.current = undefined; };
  });
  return (
    <Panel title={relocate ? "重新定位目标" : item ? "快捷方式信息" : "添加快捷方式"}>
      <form className="editor-form" inert={saving} onSubmit={event => { event.preventDefault(); void save().catch(error => report(errorText(error))); }}>
        <div className="editor-icon">
          <div className="editor-icon-preview" style={{ borderRadius }}>{image ? <ShapedIcon iconSize={settings.iconSize} src={image} shape={iconShape ?? settings.iconShape} radius={iconShape ? iconRadius : settings.iconRadius} /> : <Glyph name="box" />}</div>
          <div className="editor-icon-actions">
            <button type="button" className="secondary" onClick={() => setPicker(value => !value)} aria-expanded={picker}>{picker ? "关闭图标库" : "更换图标"}</button>
            {(selected || item?.customIcon) && !resetIcon && <button type="button" className="text-button"
              onClick={() => { setSelected(undefined); setResetIcon(true); }}>使用目标图标</button>}
          </div>
        </div>
        {picker && <IconLibrary embedded selected={selected} directory={snapshot.config.settings.libraryPath} report={report}
          onPick={path => { setSelected(path); setResetIcon(false); }} />}
        <label className="field">名称
          <input value={name} onChange={event => setName(event.target.value)} placeholder="默认使用目标名称" />
        </label>
        <div className="field">
          <label htmlFor="shortcut-path">目标</label>
          <div className="inline-field shortcut-target">
            <input id="shortcut-path" autoFocus={relocate} required value={path} onChange={event => setPath(event.target.value)} placeholder="C:\Apps\Tool.exe 或 https://example.com" />
            <div className="inline-field">
              <button className="secondary" type="button" onClick={() => void selectTarget(false)}>选文件</button>
              <button className="secondary" type="button" onClick={() => void selectTarget(true)}>选文件夹</button>
              <button className="secondary" type="button" disabled={!targetPath || hasScheme} onClick={() => void openLocation()}>打开位置</button>
            </div>
          </div>
        </div>
        {direct && <>
          <div className="field"><label htmlFor="working-dir">工作目录</label>
            <div className="inline-field">
              <input id="working-dir" value={workingDir} onChange={event => setWorkingDir(event.target.value)} placeholder="默认使用可执行文件所在的文件夹" />
              <button type="button" className="secondary" onClick={() => void browseWorkingDir()}>浏览</button>
            </div>
          </div>
          <label className="field">启动参数<input value={args} onChange={event => setArgs(event.target.value)} /></label>
        </>}
        <div className="ios-row"><SquircleIcon name="shape" /><span className="row-title">图标形状</span>
          <IosSegmented label="快捷方式图标形状" value={iconShape} options={shortcutShapeOptions} onChange={setIconShape} />
        </div>
        <CollapsibleRows open={iconShape === "rounded"}>
          <IosSliderRow icon="radius" label="圆角半径" value={iconRadius} min={0} max={32} unit=" px"
            onChange={value => { latestRadius.current = value; setRadius(value); }} />
        </CollapsibleRows>
        <IosSwitch icon="admin" label="始终以管理员身份运行" detail="点击 Dock 图标时自动以管理员身份运行"
          checked={runAsAdmin} update={setRunAsAdmin} />
        <div className="form-actions">
          {item && <button className="secondary danger" type="button" onClick={remove}>移除快捷方式</button>}
          <button className="secondary" type="button" onClick={cancel} disabled={saving}>取消</button>
          <button className="primary" type="submit" disabled={saving}>{saving ? "正在保存…" : "保存快捷方式"}</button>
        </div>
      </form>
    </Panel>
  );
}


function Thumbnail({ item, settings }: { item: Item; settings: Snapshot["config"]["settings"] }) {
  if (item.kind === "group") return <span className="shortcut-thumb"><GroupCover group={item} settings={settings} /></span>;
  const src = item.kind === "shortcut" && iconSource(item);
  return <span className="shortcut-thumb" style={src ? { borderRadius: iconBorderRadius(item.iconShape ?? settings.iconShape, item.iconRadius ?? settings.iconRadius) } : undefined}>{src ? <ShapedIcon iconSize={settings.iconSize} src={src} shape={item.iconShape ?? settings.iconShape} radius={item.iconRadius ?? settings.iconRadius} />
    : item.kind === "shortcut" ? <Glyph name="box" /> : "─"}</span>;
}

type Action = { kind: "delete" | "add_separator" | "add_group" } | { kind: "shape"; shape: IconShape | null }
  | { kind: "admin"; enabled: boolean };

export function ShortcutsManager({ destination, snapshot, scanDirs, onChangeScanDirs, report, accept, flushRef, navigate, controls, message }: {
  destination?: Destination; snapshot: Snapshot; scanDirs: string[]; onChangeScanDirs: (dirs: string[]) => void;
  report: Report; accept: (next: Snapshot) => void; flushRef: FlushRef;
  navigate: (change: () => void) => void; controls: ReactNode; message: string;
}) {
  const items = snapshot.config.items;
  // null opens the new-item form. undefined leaves the details pane empty.
  const [selection, setSelection] = useState<string | null | undefined>(destination ? destination.view.id : items[0]?.id);
  const groups = items.filter(item => item.kind === "group");
  const parent = groups.find(group => group.children.some(child => child.id === selection));
  const active = parent?.children.find(child => child.id === selection) ?? items.find(item => item.id === selection);
  const [expanded, setExpanded] = useState(() => new Set(parent ? [parent.id] : []));
  const [collapsedMatches, setCollapsedMatches] = useState(new Set<string>());
  const [externalGroup, setExternalGroup] = useState<string>();
  const list = useRef<HTMLDivElement>(null);
  const anchor = useRef<string | undefined>(selection ?? undefined);
  const [intent, setIntent] = useState(destination);
  const activeRow = useRef<HTMLDivElement>(null);
  const [generation, setGeneration] = useState(0);
  const [query, setQuery] = useState("");
  const [localPicker, setLocalPicker] = useState<string | null>();
  const pickerGroup = groups.find(group => group.id === localPicker);
  const [batchMode, setBatch] = useState(false);
  const [selectionIds, setChecked] = useState(() => new Set(selection ? [selection] : []));
  const [confirmation, setConfirmation] = useState<string>();
  const [busy, setBusy] = useState(false);
  const imported = useImportedIds(report);

  const savingEditor = useRef(false);
  const editorFlush = useRef<() => Promise<void>>(undefined);
  const deleting = useRef<Promise<void>>(undefined);
  useLayoutEffect(() => {
    flushRef.current = () => deleting.current ?? editorFlush.current?.() ?? Promise.resolve();
    return () => { flushRef.current = undefined; };
  }, [flushRef]);
  const normalized = query.trim().toLowerCase();
  const rows = treeRows(items, expanded, query, collapsedMatches);
  const visible = rows.map(row => row.item);
  const selected = items.flatMap<Item>(item => item.kind === "group" ? [item, ...item.children] : [item])
    .filter(item => selectionIds.has(item.id));
  const checked = new Set(selected.map(item => item.id));
  const batch = batchMode || selected.length > 1;
  const dropHover = useFileDrop(false, report, {
    locate(event) {
      const node = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>(".shortcut-list-row");
      const group = node && list.current?.contains(node) ? rowGroup(rows.find(row => row.item.id === node.dataset.id)) : undefined;
      setExternalGroup(group?.id);
      return group ? { group: group.id } : undefined;
    },
    clear() { setExternalGroup(undefined); },
  });
  const [focusImport, setFocusImport] = useState<[string, string, number]>();
  useEvent<[string, string, number]>("focus-group-import", setFocusImport, report);
  useEffect(() => {
    if (!focusImport || snapshot.revision < focusImport[2]) return;
    const [group, id] = focusImport;
    setFocusImport(undefined);
    if (groups.some(g => g.id === group && g.children.some(child => child.id === id))) {
      navigate(() => { setQuery(""); expand(group); select(id); });
    }
  }, [focusImport, snapshot.revision, navigate]);
  const shortcuts = selected.filter(item => item.kind === "shortcut");
  const allChecked = visible.length > 0 && visible.every(item => checked.has(item.id));
  const commonShape = shortcuts[0]?.iconShape ?? "global";
  const commonAdmin = !!shortcuts[0]?.runAsAdmin;
  const selectionKey = selected.map(item => item.id).join(",");
  const index = items.findIndex(item => item.id === active?.id);

  useLayoutEffect(() => {
    if (!batch) activeRow.current?.scrollIntoView({ block: "nearest" });
  }, [active?.id, batch]);
  useEffect(() => {
    if (selection && !active && !intent) {
      const survivor = selected[0]?.id;
      if (batch || survivor) setSelection(survivor);
      else select(items[0]?.id);
    }
  }, [active, batch, intent, items, selection, selectionIds]);

  function select(id: string | null | undefined) {
    setSelection(id);
    anchor.current = id ?? undefined;
    setChecked(new Set(id ? [id] : []));
    setIntent(undefined);
    setGeneration(value => value + 1);
    setBatch(false);
    setConfirmation(undefined);
  }
  function applySelection(ids: Set<string>) {
    const id = ids.has(selection ?? "") ? selection : ids.values().next().value;
    setChecked(ids);
    setSelection(id);
    setIntent(undefined);
    setConfirmation(undefined);
  }
  function clickRow(event: MouseEvent, item: Item) {
    const { id } = item;
    const modified = event.ctrlKey || event.metaKey;
    if (event.shiftKey) {
      const range = rangeSelection(rows, anchor.current, id);
      const next = modified ? new Set([...checked, ...range]) : range;
      navigate(() => applySelection(next));
    } else if (modified || batchMode) {
      const next = new Set(checked);
      if (!next.delete(id)) next.add(id);
      navigate(() => { applySelection(next); anchor.current = id; });
    } else navigate(() => {
      select(id);
      if (item.kind === "group" && !batch) toggleGroup(id);
    });
  }
  function toggleGroup(id: string) {
    if (!window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      const header = list.current?.querySelector<HTMLElement>(`[data-id="${id}"]`);
      const children = list.current?.querySelectorAll<HTMLElement>(`[data-parent="${id}"]`);
      const lastChild = children?.item(children.length - 1);
      if (header && lastChild) {
        const margin = getComputedStyle(header).marginBottom;
        const height = lastChild.getBoundingClientRect().bottom - header.getBoundingClientRect().bottom;
        header.animate([{ marginBottom: `calc(${margin} + ${height}px)` }, { marginBottom: margin }], { duration: 150, easing: "ease-out" });
      }
    }
    const update = normalized ? setCollapsedMatches : setExpanded;
    update(previous => {
      const next = new Set(previous);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  }
  function perform(task: () => Promise<void>) {
    setBusy(true);
    report("");
    const write = trackWrite(task());
    void write.catch(error => report(errorText(error))).finally(() => setBusy(false));
    return write;
  }
  function manage(action: Action, ids: string[]) {
    const write = perform(async () => {
      const next = await send<Snapshot>("manage_items", { ids, action });
      accept(next);
      setConfirmation(undefined);
      if (action.kind === "add_separator" || action.kind === "add_group") {
        setQuery("");
        select(next.config.items.at(-1)!.id);
      } else if (action.kind === "delete") {
        setChecked(new Set());
        if (!batch) select(parent?.id ?? next.config.items[Math.min(index, next.config.items.length - 1)]?.id);
      }
    });
    if (action.kind === "delete") {
      deleting.current = write;
      const clear = () => { deleting.current = undefined; };
      void write.then(clear, clear);
    }
  }
  const reorder = useShortcutReorder(items, rows, checked, batchMode, !busy, ids => navigate(() => {
    applySelection(ids);
    anchor.current = ids.values().next().value;
  }), (ids, target) => navigate(() => {
    void perform(async () => {
      const next = await send<Snapshot>("manage_items", { ids: [...ids], action: {
        kind: "move", group: target.group, before: target.before,
      } });
      accept(next);
      if (target.group) expand(target.group);
      if (!anchor.current || !ids.has(anchor.current)) anchor.current = ids.values().next().value;
      applySelection(ids);
    });
  }));
  const marked = reorder.marquee?.ids ?? checked;
  const over = reorder.preview?.target;
  const targetGroup = groups.find(g => g.id === (externalGroup ?? (over?.zone === "inside" ? over.group : undefined)));
  function deleteActive() {
    if (!active) return;
    if (active.kind === "group" && active.children.length) setConfirmation(active.id);
    else manage({ kind: "delete" }, [active.id]);
  }
  function expand(id: string) {
    setExpanded(prev => { const next = new Set(prev); next.add(id); return next; });
  }
  function deleteChecked() {
    if ((selected.length > 1 || selected.some(item => item.kind === "group" && item.children.length)) && confirmation !== selectionKey) setConfirmation(selectionKey);
    else manage({ kind: "delete" }, selected.map(item => item.id));
  }
  useEffect(() => {
    function keydown(event: KeyboardEvent) {
      if (localPicker !== undefined || event.defaultPrevented || event.isComposing) return;
      if (event.key === "Escape" && reorder.gesture.current) {
        event.preventDefault();
        reorder.cancel();
        return;
      }
      const target = event.target;
      if (event.altKey || busy || document.body.inert || deleting.current || savingEditor.current || reorder.gesture.current ||
        (target instanceof HTMLElement && (target.closest("input,textarea,select") || target.isContentEditable))) return;
      if (event.ctrlKey || event.metaKey) {
        if (!event.shiftKey && event.key.toLowerCase() === "a" && visible.length) {
          event.preventDefault();
          if (!event.repeat) navigate(() => applySelection(new Set(visible.map(item => item.id))));
        }
        return;
      }
      if (event.key === "Escape" && (batch || checked.size)) {
        event.preventDefault();
        navigate(() => select(undefined));
        return;
      }
      const confirm = batch && confirmation === selectionKey && event.key === "Enter";
      if ((event.key !== "Delete" && !confirm) || (batch ? !selected.length : !active)) return;
      event.preventDefault();
      if (event.repeat) return;
      if (batch) deleteChecked();
      else deleteActive();
    }
    document.addEventListener("keydown", keydown);
    return () => document.removeEventListener("keydown", keydown);
  });

  return <>
    <header className="titlebar view-header" data-tauri-drag-region>
      <div className="title-drag" data-tauri-drag-region><h1 data-tauri-drag-region>快捷方式</h1>
        <small className="shortcut-count" data-tauri-drag-region>共 {items.length} 项</small></div>
      <div className="shortcut-actions" data-tauri-drag-region inert={busy}>
        <button className="primary" onClick={() => navigate(() => { select(null); setQuery(""); })}>+ 添加快捷方式</button>
        <button className="secondary" onClick={() => navigate(() => setLocalPicker(null))}>+ 本机应用</button>
        <button className="secondary" onClick={() => navigate(() => manage({ kind: "add_group" }, []))}>+ 分组</button>
        <button className="secondary" onClick={() => navigate(() => manage({ kind: "add_separator" }, []))}>+ 分隔符</button>
        <button className="secondary" aria-pressed={batch} onClick={() => navigate(() => {
          if (batch) select(active?.id);
          else { setChecked(new Set()); setConfirmation(undefined); setBatch(true); }
        })}>{batch ? "完成" : "批量管理"}</button>
      </div>{controls}
    </header>
    {localPicker !== undefined && <LocalAppPicker items={pickerGroup?.children ?? (localPicker === null ? items : [])}
      scanDirs={scanDirs} onChangeScanDirs={onChangeScanDirs} busy={busy} message={message} close={() => setLocalPicker(undefined)}
      add={({ name, target, workingDir = "", args = "", iconSource }) => perform(async () => {
        const next = await send<Snapshot>("save_item", { draft: { groupId: localPicker, name, path: target, workingDir, args, iconSource, resetIcon: false } });
        accept(next);
      })} />}
    {message && <div className="settings-error" role="alert">{message}</div>}
    <div className="shortcut-panes" data-drop-hover={dropHover && !externalGroup} inert={busy}>
      <section className="shortcut-master ios-group group-card" aria-label="Dock 项目">
        <label className="search-box"><Glyph name="search" />
          <input type="search" aria-label="搜索快捷方式" placeholder="搜索名称或路径" value={query} onChange={e => {
            setQuery(e.target.value); setCollapsedMatches(new Set());
          }} />
        </label>
        {batchMode && <div className="batch-bar"><button className="text-button" disabled={!visible.length}
          onClick={() => { setConfirmation(undefined); const next = new Set(checked);
            for (const item of visible) { if (allChecked) next.delete(item.id); else next.add(item.id); }
            applySelection(next);
          }}>{allChecked ? "取消全选" : "全选"}</button><small>已选 {selected.length} 项</small></div>}
        <OverlayScrollbar>
          <div ref={list} className="shortcut-list" data-reorderable={!busy} {...reorder.handlers}
            onDragStart={event => event.preventDefault()}>
          {rows.map(({ item, parent }) => {
            const open = item.kind === "group" ? normalized ? !collapsedMatches.has(item.id) : expanded.has(item.id) : undefined;
            return <div key={item.id} data-child={!!parent} data-parent={parent?.id} data-drop={targetGroup?.id === item.id ? "inside" : over?.id === item.id ? over.zone : undefined}
              data-group-region={!!parent && parent.id === targetGroup?.id || undefined}
              data-root-line={over?.id === item.id && !over.group || undefined}
              data-lifted={reorder.preview?.ids.has(item.id) || undefined}
              data-id={item.id} ref={!batch && item.id === active?.id ? activeRow : undefined}
              className="shortcut-list-row" data-imported={imported.has(item.id) || undefined} data-active={marked.has(item.id)}>
            {item.kind === "group" && <button className="tree-chevron" aria-label={"展开或折叠 " + item.name}
              aria-expanded={open} onClick={event => {
                if (!batch && !event.ctrlKey && !event.metaKey && !event.shiftKey) clickRow(event, item);
                else toggleGroup(item.id);
              }}><span aria-hidden="true">▸</span></button>}
            <button className="shortcut-pick" aria-pressed={marked.has(item.id)}
              aria-expanded={open}
              title={item.kind === "shortcut" ? item.path : item.kind === "group" ? item.name : "分隔符"} onClick={event => clickRow(event, item)}>
              {batchMode && <span className="batch-check">{marked.has(item.id) && <Glyph name="check" />}</span>}
              {item.kind !== "separator" ? <><Thumbnail settings={snapshot.config.settings} item={item} /><span className="shortcut-name">{item.name}</span>
                {item.kind === "group" && <small className="shortcut-count">{item.children.length}</small>}
                {item.kind === "shortcut" && item.runAsAdmin && <span className="admin-mark" aria-label="以管理员身份运行"><Glyph name="shield" /></span>}</>
                : <span className="shortcut-divider">分隔符</span>}
            </button>
          </div>; })}
          {reorder.marquee && <div aria-hidden="true" className="selection-marquee" style={reorder.marquee.box} />}
          {reorder.preview && <div aria-hidden="true" className="shortcut-lift" data-stack={reorder.preview.ids.size > 1}
            style={{ top: reorder.preview.top, marginInlineStart: reorder.preview.indent }}>
            <Thumbnail item={reorder.preview.source.item} settings={snapshot.config.settings} />
            <span className="shortcut-name">{reorder.preview.source.item.kind === "separator" ? "分隔符" : reorder.preview.source.item.name}</span>
            {reorder.preview.ids.size > 1 && <b>{reorder.preview.ids.size}</b>}
          </div>}
          {!visible.length && normalized && <p className="manager-hint">未找到匹配的项目</p>}
          </div>
        </OverlayScrollbar>
        {targetGroup && <div className="group-drop-hint" role="status">{externalGroup ? `添加到「${targetGroup.name}」`
          : `移入分组「${targetGroup.name}」 (${reorder.preview!.ids.size} 项)`}</div>}
      </section>
      <OverlayScrollbar key={batch ? "batch" : active?.id ?? "new"}>
        {batch ? !selected.length ? <div className="manager-empty group-card"><SquircleIcon name="shortcuts" />
          <p>请在左侧勾选要批量管理的项目</p></div> : <>
          <Panel title={`已选 ${selected.length} 项`}>
            <div className="batch-preview">{selected.slice(0, 8).map(item => <Thumbnail settings={snapshot.config.settings} key={item.id} item={item} />)}
              {selected.length > 8 && <small>+{selected.length - 8}</small>}</div>
            <div className="ios-row shortcut-actions">
              <button className="secondary danger" onClick={deleteChecked}>
                {confirmation === selectionKey ? `确认移除 ${selected.length} 项？` : `移除所选 (${selected.length})`}</button>
              {confirmation === selectionKey && <button className="secondary" onClick={() => setConfirmation(undefined)}>取消</button>}
            </div>
          </Panel>
          {!!shortcuts.length && <Panel title={`快捷方式设置 · ${shortcuts.length} 项`}>
            <div className="ios-row"><SquircleIcon name="shape" /><span className="row-title">图标形状</span>
              <IosSelect ariaLabel="批量设置图标形状" placeholder="多种形状"
                value={shortcuts.every(item => (item.iconShape ?? "global") === commonShape) ? commonShape : ""}
                options={shortcutShapeOptions.map(([shape, label]) => ({ value: shape ?? "global", label }))}
                onChange={shape => manage({ kind: "shape", shape: shape === "global" ? null : shape as IconShape }, shortcuts.map(item => item.id))} /></div>
            <div className="ios-row"><SquircleIcon name="admin" /><span className="row-title">始终以管理员身份运行</span>
              <IosSelect ariaLabel="批量设置以管理员身份运行" placeholder="设置不一致"
                value={shortcuts.every(item => !!item.runAsAdmin === commonAdmin) ? commonAdmin ? "on" : "off" : ""}
                options={[{ value: "on", label: "设为开启" }, { value: "off", label: "设为关闭" }]}
                onChange={v => manage({ kind: "admin", enabled: v === "on" }, shortcuts.map(item => item.id))} /></div>
          </Panel>}
        </> : active?.kind === "separator" ? <div className="manager-empty group-card">
          <SquircleIcon name="gap" /><strong>分隔符</strong><small>第 {index + 1} 项</small>
          <button className="secondary danger" onClick={() => manage({ kind: "delete" }, [active.id])}>移除分隔符</button>
        </div> : active?.kind === "group" ? <>
          <GroupEditor key={active.id} group={active} settings={snapshot.config.settings} accept={accept} report={report}
            flushRef={editorFlush} pickApps={() => navigate(() => setLocalPicker(active.id))} remove={deleteActive} />
          {confirmation === active.id && <div className="ios-row" role="alert">移除分组及其中的 {active.children.length} 个快捷方式？
            <button className="secondary danger" onClick={() => manage({ kind: "delete" }, [active.id])}>确认移除</button>
            <button className="secondary" onClick={() => setConfirmation(undefined)}>取消</button></div>}
        </> : active?.kind === "shortcut" || selection === null ? <>
          {parent && active && <button className="secondary" onClick={() => navigate(() => { void perform(async () => {
            accept(await send<Snapshot>("move_shortcut", { id: active.id })); select(active.id);
          }); })}>移出分组</button>}
          <Editor key={generation}
          initial={active} icon={intent?.icon?.path} relocate={!!intent?.view.relocate} snapshot={snapshot} report={report}
          flushRef={editorFlush} savingEditor={savingEditor} cancel={() => { select(active?.id); report(""); }}
          remove={() => active && manage({ kind: "delete" }, [active.id])}
          onSaved={(next, id) => { accept(next); select(id); if (!active) setQuery(""); }} /></>
          : <div className="manager-empty group-card"><SquircleIcon name="shortcuts" /><strong>{items.length ? "请选择项目" : "Dock 中还没有项目"}</strong>
            <p>{items.length ? "请在左侧选择项目。" : "点击“+ 添加快捷方式”添加第一个图标。"}</p></div>}
      </OverlayScrollbar>
    </div>
  </>;
}
