import { Component, Fragment, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useDragSurface, type Preview } from "./physicalDrag";
import { animateFrom, useDrawerTiles } from "./useDrawerTiles";
import { drawerShape } from "./drawerShape";
import { afterDrawerExit, drawerGridIndex, drawerPhase, morphFrame, type DrawerFrame } from "./drawerIntent";
import type { CSSProperties, PointerEvent, RefObject, ReactNode } from "react";
import { ChildIcon } from "./GroupCover";
import { Glyph } from "./Glyph";
import { OverlayScrollbar } from "./SettingsUi";
import { errorText, imageSource, send, useEvent } from "./model";
import type { Edge, Group, Report, Snapshot } from "./model";
import { drawerDropTarget } from "./fileDrop";
import { useFileDrop } from "./useFileDrop";

// Read layout slots in row-major order, including the placeholder. The first N slots
// always describe the original N insertion boundaries, even halfway through a FLIP.
function gridSlots(grid: HTMLElement, count: number) {
  const origin = grid.getBoundingClientRect();
  const scale = grid.offsetWidth ? origin.width / grid.offsetWidth : 1;
  return Array.from(grid.children).filter(child => !child.hasAttribute("data-detached")).map(child => {
    const b = child as HTMLElement;
    return new DOMRect(origin.left + b.offsetLeft * scale, origin.top + b.offsetTop * scale, b.offsetWidth * scale, b.offsetHeight * scale);
  }).sort((a, b) => a.top - b.top || a.left - b.left).slice(0, count);
}

type GridProps = { grid: RefObject<HTMLDivElement | null>; locked: boolean; preview: number | null;
  detached?: string; count: number; children: ReactNode };
class DrawerGrid extends Component<GridProps> {
  getSnapshotBeforeUpdate(prev: GridProps) {
    if (prev.preview === this.props.preview && prev.detached === this.props.detached && prev.count === this.props.count) return null;
    const buttons = this.props.grid.current!.querySelectorAll("button");
    return Array.from(buttons, b => [b, b.getBoundingClientRect()] as const);
  }
  componentDidUpdate(_: GridProps, __: unknown, first: [HTMLButtonElement, DOMRect][] | null) {
    for (const [button, rect] of first ?? []) {
      if (button.isConnected && !button.hasAttribute("data-lifted")) animateFrom(button, rect, 220);
    }
  }
  render() {
    return <div className="drawer-grid" ref={this.props.grid} data-unlocked={!this.props.locked}>
      {this.props.children}
    </div>;
  }
}

type View = DrawerFrame & { id: string; edge: Edge; generation: number; opening: number; closing: boolean;
  band: { width: number; height: number; backdrop: boolean }; continuous: boolean;
  columns: number; visibleRows: number; rowHeight: number };
type ViewUpdate = Omit<View, "band"> & Partial<Pick<View, "band">>;

function useDrawerView(report: Report) {
  const [view, setView] = useState<View | null>(null);
  useEffect(() => {
    let live = true;
    let revision = 0;
    let current: View | null = null;
    function commit(next: View | null) {
      current = next;
      setView(next);
    }
    function reload() {
      const request = ++revision;
      void send<View | null>("drawer_view").then(next => {
        if (live && request === revision) commit(next);
      }, e => { if (live) report(errorText(e)); });
    }
    const unlisten = listen<ViewUpdate | null>("drawer-view", ({ payload }) => {
      if (!live) return;
      revision++;
      if (!payload) { commit(null); return; }
      const band = payload.band ?? (current?.opening === payload.opening ? current.band : undefined);
      if (band) commit({ ...payload, band });
      else reload(); // A renderer joining an already visible session needs its band once.
    });
    void unlisten.then(() => { if (live && !revision) reload(); }, e => report(errorText(e)));
    return () => { live = false; void unlisten.then(stop => stop(), () => undefined); };
  }, [report]);
  return view;
}

export function GroupDrawer({ snapshot, message, report }: { snapshot: Snapshot; message: string; report: Report }) {
  const requested = useDrawerView(report);
  const { items, settings } = snapshot.config;
  const current = items.find(item => item.id === requested?.id);
  const previous = useRef<{ view: View; group: Group }>(undefined);
  useLayoutEffect(() => {
    if (requested && current?.kind === "group") previous.current = { view: requested, group: current };
    else if (!requested) previous.current = undefined;
  }, [current, requested]);
  // Group edits and drawer requests arrive independently. Keep the last complete
  // card until both halves of the switch are available, including during removal.
  const previousCard = previous.current?.view.opening === requested?.opening ? previous.current : undefined;
  const view = current?.kind === "group" || previousCard?.group.id === requested?.id
    ? requested : previousCard?.view;
  const group = current?.kind === "group" ? current : previousCard?.group;
  const theme = settings.settingsTheme;
  useLayoutEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    const update = () => { document.documentElement.dataset.theme = theme === "system" ? (media.matches ? "dark" : "light") : theme; };
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, [theme]);
  const shell = useRef<HTMLElement>(null);
  const card = useRef<HTMLDivElement>(null);
  const launchChild = useCallback((id: string) => {
    void send("launch_item", { id })
      .then(() => view?.generation !== undefined ? send("close_drawer", { generation: view.generation }) : undefined)
      .catch(e => report(errorText(e)));
  }, [view?.generation, report]);
  const { grid, children, tile, pressed, lifted, detachedId, suppressClick, clearTile, start, move, end } =
    useDrawerTiles(items, group, snapshot.revision, settings.positionLocked, shell, card, launchChild, report);
  const [externalIndex, setExternalIndex] = useState<number | null>(null);
  const [incoming, setIncoming] = useState<Preview | null>(null);
  useDragSurface(() => {
    if (!requested || requested.closing || requested.id !== group?.id || !card.current || !grid.current) return null;
    const bounds = card.current.getBoundingClientRect();
    const visible = detachedId ? children.filter(c => c.id !== detachedId) : children;
    const slots = gridSlots(grid.current, visible.length).map((bounds, i) => ({ id: visible[i].id, bounds }));
    return { group: requested.id, bounds, slots, vertical: false };
  }, setIncoming, report);
  const incomingIndex = incoming && group && incoming.group === group.id
    ? (incoming.before ? children.findIndex(i => i.id === incoming.before) : children.length) : null;
  const hover = useFileDrop(false, report, {
    scope: requested?.generation,
    locate(event) {
      const { clientX: x, clientY: y } = event;
      const target = drawerDropTarget(card.current?.getBoundingClientRect(),
        requested && !requested.closing && requested.id === group?.id ? group.id : undefined, x, y);
      if (!target || !grid.current) return null;
      const index = drawerGridIndex(gridSlots(grid.current, children.length), x, y, true);
      setExternalIndex(index);
      return { ...target, before: children[index]?.id };
    },
    clear() { setExternalIndex(null); },
  });
  useLayoutEffect(() => { clearTile(); }, [view?.opening, requested?.closing, clearTile]);
  useLayoutEffect(() => { if (tile.current && !tile.current.remove) clearTile(); }, [view?.id, clearTile, tile]);
  const generation = view?.generation;
  const opening = view?.opening;
  const closing = requested?.closing;
  const requestedGeneration = requested?.generation;
  const continuous = view?.continuous;
  const [painted, setPainted] = useState<number>();
  const [imageOpening, setImageOpening] = useState<number>();
  const ready = !!view && view === requested && view.id === group?.id && (!view.band.backdrop || imageOpening === opening);
  const path = useRef<SVGPathElement>(null);
  const canvas = useRef<SVGSVGElement>(null);
  const frame = useRef<{ opening: number; rect: DrawerFrame }>(undefined);
  useLayoutEffect(() => {
    if (!view || !card.current) { frame.current = undefined; return; }
    const paint = (rect: DrawerFrame) => {
      const shape = drawerShape(view.edge, rect.width, rect.height, rect.arrowOffset);
      path.current!.setAttribute("d", shape.path);
      path.current!.setAttribute("transform", `translate(${rect.cardX} ${rect.cardY})`);
      canvas.current!.style.setProperty("--drawer-origin", `${rect.cardX + shape.tipX}px ${rect.cardY + shape.tipY}px`);
      Object.assign(card.current!.style, {
        left: rect.cardX + "px", top: rect.cardY + "px", width: rect.width + "px",
        height: rect.height + "px", transformOrigin: shape.origin,
      });
      frame.current = { opening: view.opening, rect };
    };
    const from = frame.current;
    if (!from || from.opening !== view.opening || !view.continuous) { paint(view); return; }
    if (closing || (tile.current && !tile.current.remove)) return;
    const media = matchMedia("(prefers-reduced-motion: reduce)");
    if (media.matches || (from.rect.cardX === view.cardX && from.rect.cardY === view.cardY
      && from.rect.width === view.width && from.rect.height === view.height && from.rect.arrowOffset === view.arrowOffset)) {
      paint(view);
      return;
    }
    let raf = 0;
    const start = performance.now();
    const tick = (now: number) => {
      if (tile.current && !tile.current.remove) return;
      const rect = media.matches ? view : morphFrame(from.rect, view, now - start);
      paint(rect);
      if (rect !== view) raf = requestAnimationFrame(tick);
    };
    void send("drawer_activity", { generation: view.generation, morphing: true }).catch(e => report(errorText(e)));
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [view, closing, pressed, report]);

  useLayoutEffect(() => {
    if (!ready || closing || continuous || generation === undefined || opening === undefined) return;
    let live = true;
    let raf = 0;
    void send("drawer_activity", { generation, ready: true }).then(() => {
      if (live) raf = requestAnimationFrame(() => {
        raf = requestAnimationFrame(() => setPainted(opening));
      });
    }, e => report(errorText(e)));
    return () => { live = false; cancelAnimationFrame(raf); };
  }, [ready, closing, generation, opening, continuous, report]);
  useLayoutEffect(() => {
    if (closing && requestedGeneration !== undefined) return afterDrawerExit(requestedGeneration, token => {
      void send("finish_drawer_close", { generation: token }).catch(e => report(errorText(e)));
    });
  }, [closing, requestedGeneration, report]);
  useEvent("cancel-drawer-drag", useCallback((token: number) => {
    if (token === generation && tile.current) {
      suppressClick.current = true;
      clearTile();
    }
  }, [generation, clearTile, suppressClick, tile]), report);
  useEffect(() => {
    function key(event: KeyboardEvent) {
      if (event.key === "Escape" && generation !== undefined) {
        if (event.repeat) return;
        if (tile.current) {
          suppressClick.current = true;
          clearTile();
          return;
        }
        void send("close_drawer", { generation }).catch(e => report(errorText(e)));
      }
    }
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [generation, report]);
  useEffect(() => {
    if (generation !== undefined) void send("drawer_activity", { generation, dragging: hover, tileDragging: pressed }).catch(e => report(errorText(e)));
  }, [generation, hover, pressed, report]);
  const pointerInside = useRef(false);
  useLayoutEffect(() => { pointerInside.current = false; }, [opening, view?.id]);
  if (!view || group?.kind !== "group") return null;
  function activity(fields: { keyboard?: boolean; entered?: boolean }) {
    void send("drawer_activity", { generation, ...fields }).catch(e => report(errorText(e)));
  }
  function enter(event: PointerEvent) {
    const inside = !!(event.target as Element).closest("[data-drawer-hit]");
    if (inside && !pointerInside.current) activity({ entered: true });
    pointerInside.current = inside;
  }
  function close() { return send("close_drawer", { generation }); }
  function run(command: string, args: Record<string, unknown>, dismiss = false) {
    void send(command, args).then(() => dismiss ? close() : undefined).catch(e => report(errorText(e)));
  }
  const preview = hover ? externalIndex : incomingIndex;
  const placeholder = <span className="drawer-placeholder" aria-hidden="true" />;
  return <section ref={shell} key={opening} className="drawer-shell" data-edge={view.edge} data-hover={preview !== null && preview >= 0} onTransitionEnd={event => {
      if (closing && event.target === event.currentTarget && event.propertyName === "opacity"
        && getComputedStyle(event.currentTarget).opacity === "0")
        run("finish_drawer_close", { generation: requestedGeneration });
    }}
    data-phase={drawerPhase(!!closing, view.continuous, painted === opening)} aria-label={group.name}
    onPointerEnter={enter} onPointerMove={event => { enter(event); move(event); }}
    onPointerUp={event => end(event, false)} onPointerCancel={event => end(event, true)}
    onLostPointerCapture={event => end(event, true)}
    onKeyDown={event => { if (event.key !== "Escape") activity({ keyboard: true }); }}
    onPointerDown={event => {
      if (event.button === 2) return;
      if (event.target === event.currentTarget) void close().catch(e => report(errorText(e)));
      else activity({ keyboard: false });
    }} onPointerLeave={() => { pointerInside.current = false; activity({ keyboard: false }); }}>
    <svg ref={canvas} className="drawer-outline" width={view.band.width} height={view.band.height} aria-hidden="true">
      <defs>
        <path id="drawer-shape" ref={path} />
        <clipPath id="drawer-clip" clipPathUnits="userSpaceOnUse"><use href="#drawer-shape" className="drawer-bloom" /></clipPath>
        <linearGradient id="drawer-tint" x2=".34" y2="1">
          <stop stopColor="var(--drawer-glass-start)" /><stop offset="1" stopColor="var(--drawer-glass-end)" />
        </linearGradient>
        <linearGradient id="drawer-sheen" x2="0" y2=".025">
          <stop stopColor="var(--drawer-sheen)" /><stop offset="1" stopColor="var(--drawer-sheen)" stopOpacity="0" />
        </linearGradient>
      </defs>
      <use href="#drawer-shape" className="drawer-bloom drawer-base" />
      {view.band.backdrop && <image className="drawer-backdrop" clipPath="url(#drawer-clip)"
        width={view.band.width} height={view.band.height} preserveAspectRatio="none"
        href={imageSource("drawer-backdrop") + "/" + view.opening}
        onLoad={() => setImageOpening(view.opening)}
        onError={() => { setImageOpening(view.opening); report("无法加载分组抽屉背景。"); }} />}
      <use href="#drawer-shape" className="drawer-bloom" fill="url(#drawer-tint)" />
      <use href="#drawer-shape" className="drawer-bloom" fill="url(#drawer-sheen)" />
      <use href="#drawer-shape" className="drawer-bloom drawer-rim" />
    </svg>
    <div className="drawer-card drawer-bloom" data-drawer-hit="" ref={card}>
      <div key={group.id} className="drawer-content" style={{
        "--drawer-columns": view.columns, "--drawer-row-height": `${view.rowHeight}px`,
        "--drawer-viewport-height": `${view.visibleRows * view.rowHeight}px`,
      } as CSSProperties}><header><h1>{group.name}</h1></header>
    {message && <div role="alert" className="settings-error" title={message}>{message}</div>}
    <OverlayScrollbar><DrawerGrid grid={grid} locked={settings.positionLocked} preview={preview} detached={detachedId} count={children.length}>
      {children.map((item, i) => <Fragment key={item.id}>
      {preview === i && placeholder}
      <button data-child-id={item.id}
        title={item.name} data-lifted={lifted === item.id || undefined}
        data-detached={detachedId === item.id || undefined} onDragStart={event => event.preventDefault()}
        onPointerDown={event => start(event, item.id)}
        onContextMenu={event => {
          event.preventDefault();
          run("dock_menu", { id: item.id, position: { x: event.clientX, y: event.clientY } });
        }} onClick={event => { if (event.detail === 0) launchChild(item.id); }}>
        <span className="drawer-icon"><ChildIcon item={item} settings={settings} /></span><span>{item.name}</span>
      </button></Fragment>)}
      {preview === children.length && placeholder}
      <button style={{ order: children.length }}
        onClick={() => run("pick_group_files", { groupId: group.id })}><span className="drawer-icon drawer-add"><Glyph name="plus" /></span><span>添加</span></button>
    </DrawerGrid></OverlayScrollbar>
    <button className="drawer-edit" aria-label="编辑分组" title="编辑分组" onClick={() => run("show_editor", { id: group.id }, true)}><Glyph name="pencil" /></button>
    </div></div>
  </section>;
}
