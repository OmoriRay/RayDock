import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { errorText, send, useEvent, type Report, type Snapshot } from "./model";
import { trackWrite } from "./windowFlush";
import type { Point } from "./dockWave";
import { dropAction, type Bounds, type Route } from "./dragIntent";
export type Surface = { bounds: Bounds; group?: string; vertical: boolean; slots: { id: string; groupBounds?: Bounds; bounds: Bounds; center?: number }[] };
export type Preview = { point: Point; group: string | null; before: string | null };
type Publication = { key: string; surface: (Surface & { scale: number }) | null };

// Publish resting slots, never intermediate FLIP transforms. During a cross-window visit the
// receiving renderer also samples scroll, magnification and the moving drawer card each frame.
export function useDragSurface(read: () => Surface | null, preview: (p: Preview | null) => void, report: Report) {
  const latest = useRef({ read, preview });
  const queue = useRef<{ published: string; sending: boolean; pending?: Publication }>({ published: "", sending: false });
  const frame = useRef(0);
  const publish = useCallback(() => {
    const layout = latest.current.read();
    const surface = layout && { ...layout, scale: devicePixelRatio };
    const key = JSON.stringify(surface);
    const state = queue.current;
    if (!state.sending && key === state.published) return;
    state.pending = { key, surface };
    if (state.sending) return;
    state.sending = true;
    void (async () => {
      while (state.pending) {
        const next = state.pending;
        state.pending = undefined;
        if (next.key === state.published) continue;
        try {
          await send("drag_surface", { surface: next.surface });
          state.published = next.key;
        } catch (error) {
          report(errorText(error));
        }
      }
      state.sending = false;
    })();
  }, [report]);
  useLayoutEffect(() => { latest.current = { read, preview }; publish(); });
  useEvent("drag-preview", useCallback((p: Preview | null) => latest.current.preview(p), []), report);
  useEvent("drag-tracking", useCallback((active: boolean) => {
    cancelAnimationFrame(frame.current);
    if (active) {
      const tick = () => { publish(); frame.current = requestAnimationFrame(tick); };
      tick();
    }
  }, [publish]), report);
  useEffect(() => {
    // Capture runs before the viewport's scroll handler updates the resting slots.
    let scrollFrame = 0;
    const scroll = () => {
      cancelAnimationFrame(scrollFrame);
      scrollFrame = requestAnimationFrame(publish);
    };
    window.addEventListener("resize", publish);
    window.addEventListener("scroll", scroll, true);
    return () => {
      cancelAnimationFrame(scrollFrame);
      cancelAnimationFrame(frame.current);
      queue.current.pending = undefined;
      window.removeEventListener("resize", publish);
      window.removeEventListener("scroll", scroll, true);
    };
  }, [publish]);
}

export class PhysicalDrag {
  readonly token = crypto.randomUUID();
  private started: Promise<Route>;
  private stopped = false;

  constructor(id: string, parent: string | undefined, bounds: Bounds, size: number,
    private failed: (e: unknown) => void) {
    this.started = this.request({ phase: "begin", id, parent, bounds, size, scale: devicePixelRatio });
    void this.started.catch(e => { if (!this.stopped) failed(e); });
  }

  private request(request: Record<string, unknown>) {
    return send<Route>("drag_session", { token: this.token, request });
  }

  async drop(point: Point, group?: string) {
    this.stopped = true;
    await this.started;
    return this.request({ phase: "drop", point, group });
  }

  cancel() {
    this.stopped = true;
    void this.started.then(() => this.request({ phase: "cancel" }), () => undefined).catch(this.failed);
  }
}

// Keep the outgoing slot collapsed until this renderer observes the committed revision.
export function useDropCommit(revision: number) {
  const [outgoing, setOutgoing] = useState<{ id: string; revision: number }>();
  async function commitDrop(id: string, sourceGroup: string | undefined, route: Route, token: string) {
    const action = dropAction(id, sourceGroup, route);
    if (!action) return;
    const pending = { id, revision: Infinity };
    setOutgoing(pending);
    try {
      const saved = route.kind === "remove"
        ? await trackWrite(send<number | null>(action.command, { ...action.args, token }))
        : (await trackWrite(send<Snapshot>(action.command, action.args))).revision;
      setOutgoing(current => current !== pending ? current : saved === null ? undefined : { id, revision: saved });
    } catch (error) {
      setOutgoing(current => current === pending ? undefined : current);
      throw error;
    }
  }
  return { outgoing: outgoing && revision < outgoing.revision ? outgoing.id : undefined, commitDrop };
}
