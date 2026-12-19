import { useLayoutEffect, useRef, useState } from "react";
import type { RefObject } from "react";
import { GroupCover } from "./GroupCover";
import { IconLibrary, iconPixels } from "./IconLibrary";
import { IosSelect, Panel } from "./SettingsUi";
import { errorText, send } from "./model";
import type { Group, Report, Settings, Snapshot } from "./model";
import { trackWrite } from "./windowFlush";

export function GroupEditor({ group, settings, accept, report, flushRef, pickApps, remove }: {
  group: Group; settings: Settings; accept: (snapshot: Snapshot) => void; report: Report;
  flushRef: RefObject<(() => Promise<void>) | undefined>; pickApps: () => void; remove: () => void;
}) {
  const [draft, setDraft] = useState<string>();
  const [library, setLibrary] = useState(false);
  const [picked, setPicked] = useState<string>();
  const pending = useRef(Promise.resolve());
  const dirty = useRef<{ value: string; queued?: boolean }>(undefined);
  const iconRequest = useRef(0);
  function edit(patch: Record<string, unknown>, image?: string) {
    const request = patch.kind === "icon" ? ++iconRequest.current : undefined;
    const superseded = () => request !== undefined && request !== iconRequest.current;
    const write = trackWrite(pending.current.catch(() => undefined).then(async () => {
      if (superseded()) return;
      const pixels = await iconPixels(image);
      if (superseded()) return;
      accept(await send<Snapshot>("edit_group", { id: group.id, edit: { ...patch, pixels } }));
    }));
    pending.current = write;
    void write.catch(error => {
      if (pending.current === write) pending.current = Promise.resolve();
      report(errorText(error));
    });
    return write;
  }
  function flush() {
    const name = dirty.current;
    if (!name || name.queued) return pending.current;
    name.queued = true;
    const write = edit({ kind: "name", value: name.value });
    void write.then(() => {
      if (dirty.current !== name) return;
      dirty.current = undefined;
      setDraft(undefined);
    }, () => { name.queued = false; });
    return write;
  }
  useLayoutEffect(() => {
    flushRef.current = flush;
    return () => { flushRef.current = undefined; };
  });
  useLayoutEffect(() => {
    if (draft === undefined || !draft.trim()) return;
    const timer = window.setTimeout(() => void flush(), 450);
    return () => clearTimeout(timer);
  }, [draft]);
  return <Panel title="分组信息"><div className="editor-form">
    <div className="editor-icon"><div className="editor-icon-preview"><GroupCover group={group} settings={settings} /></div>
      <div className="editor-icon-actions"><button type="button" className="secondary" aria-expanded={library} onClick={() => setLibrary(!library)}>{library ? "关闭图标库" : "更换图标"}</button>
      {group.icon && <button type="button" className="text-button" onClick={() => { setPicked(undefined); void edit({ kind: "icon", path: null }); }}>恢复 2×2 封面</button>}</div>
    </div>
    {library && <IconLibrary embedded selected={picked} directory={settings.libraryPath} report={report} onPick={path => {
      setPicked(path); void edit({ kind: "icon", path }, path);
    }} />}
    <label className="field">分组名称<input value={draft ?? group.name} onChange={e => {
      dirty.current = { value: e.target.value }; setDraft(e.target.value);
    }} onBlur={() => void flush()} /></label>
    <div className="ios-row"><span className="row-title">图标形状</span>
      <IosSelect ariaLabel="分组图标形状" value={group.iconShape ?? "global"}
        options={[{value:"global",label:"跟随全局"},{value:"default",label:"默认"},{value:"rounded",label:"圆角矩形"},{value:"circle",label:"圆形"}]}
        onChange={value => void edit({kind:"shape",value:value === "global" ? null : value})} />
    </div>
    <div className="form-actions"><button className="secondary" onClick={() => void trackWrite(send("pick_group_files", { groupId: group.id })).catch(e => report(errorText(e)))}>+ 添加文件到此分组</button>
      <button className="secondary" onClick={pickApps}>+ 添加本机应用到此分组</button>
      <button className="secondary danger" onClick={remove}>移除分组</button>
    </div>
  </div></Panel>;
}
