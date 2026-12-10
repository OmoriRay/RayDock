import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { listenForFileDrops, type LocateDrop } from "./fileDrop";
import { errorText, send, useEvent } from "./model";
import type { Report } from "./model";

export function useFileDrop(dock: boolean, report: Report, motion?: { locate: LocateDrop; clear?: () => void; scope?: number }) {
  const latest = useRef(motion);
  useLayoutEffect(() => { latest.current = motion; });
  const [hover, setHover] = useState(false);
  const scope = motion?.scope;
  useEffect(() => {
    const onError = (error: unknown) => report(errorText(error));
    return listenForFileDrops(active => {
      setHover(active);
      if (!active) latest.current?.clear?.();
      if (dock) void send("set_drop_hover", { active }).catch(onError);
    }, onError, event => latest.current?.locate(event));
  }, [dock, report, scope]);
  return hover;
}

export function useImportedIds(report: Report) {
  const [ids, setIds] = useState<ReadonlySet<string>>(new Set());
  const timers = useRef(new Set<number>());
  const imported = useCallback((id: string) => {
    setIds(previous => new Set(previous).add(id));
    const timer = window.setTimeout(() => {
      timers.current.delete(timer);
      setIds(previous => { const next = new Set(previous); next.delete(id); return next; });
    }, 400);
    timers.current.add(timer);
  }, []);
  useEvent("shortcut-imported", imported, report);
  useEffect(() => () => { for (const timer of timers.current) clearTimeout(timer); }, []);
  return ids;
}
