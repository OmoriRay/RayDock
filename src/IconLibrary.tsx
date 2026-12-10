import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { CSSProperties } from "react";
import { Glyph } from "./Glyph";
import { OverlayScrollbar } from "./SettingsUi";
import { errorText, imageSource, send } from "./model";
import type { LibraryIcon, Report } from "./model";
import { filterLibraryIcons, gridColumns, virtualWindow } from "./virtualGrid";

const loadedIcons = new Set<string>();
function rememberLoaded(src: string) {
  if (loadedIcons.size > 6000) loadedIcons.clear();
  loadedIcons.add(src);
}

// WebView2 decodes SVG and WebP even on Windows installations without a WIC codec.
export async function iconPixels(path?: string) {
  if (!path || !/\.(svg|webp)$/i.test(path)) return undefined;
  const image = new Image();
  image.crossOrigin = "anonymous";
  image.src = imageSource(path);
  await image.decode();
  const scale = 256 / Math.max(image.naturalWidth, image.naturalHeight);
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(image.naturalWidth * scale));
  canvas.height = Math.max(1, Math.round(image.naturalHeight * scale));
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("无法转换图标。");
  ctx.drawImage(image, 0, 0, canvas.width, canvas.height);
  const pixels = ctx.getImageData(0, 0, canvas.width, canvas.height);
  return { width: pixels.width, height: pixels.height, rgba: Array.from(pixels.data) };
}

export function IconLibrary({ directory, report, onPick, selected, embedded = false }: {
  directory: string; report: Report; selected?: string; onPick: (path: string) => void; embedded?: boolean;
}) {
  const [scan, setScan] = useState<{ directory: string; icons: LibraryIcon[] }>();
  const icons = scan?.directory === directory ? scan.icons : undefined;
  const [query, setQuery] = useState("");
  const stageRef = useRef<HTMLDivElement>(null);
  const [metrics, setMetrics] = useState({ width: 600, viewportHeight: 500, scrollTop: 0 });
  const [fastScrolling, setFastScrolling] = useState(false);

  useEffect(() => {
    let active = true;
    void send<LibraryIcon[]>("library_icons").then(
      result => { if (active) setScan({ directory, icons: result }); },
      error => { if (active) { setScan({ directory, icons: [] }); report(errorText(error)); } },
    );
    return () => { active = false; };
  }, [directory, report]);

  const term = query.trim().toLowerCase();
  const match = useMemo(() => (icons ? filterLibraryIcons(icons, term) : undefined), [icons, term]);
  const total = match?.length ?? 0;
  const dirKey = useMemo(() => encodeURIComponent(directory), [directory]);

  useLayoutEffect(() => {
    const stage = stageRef.current;
    if (!stage || total === 0) return;
    const scroller = stage.closest<HTMLElement>(".settings-main");
    if (!scroller) return;

    let frame = 0;
    let idleTimer: number | undefined;
    let lastTop = embedded
      ? scroller.scrollTop
      : Math.max(0, scroller.getBoundingClientRect().top - stage.getBoundingClientRect().top);
    let lastTime = performance.now();

    const finishScroll = () => {
      idleTimer = undefined;
      const dragging = scroller.querySelector(".overlay-track[data-dragging='true']") !== null;
      if (dragging) {
        idleTimer = window.setTimeout(finishScroll, 80);
        return;
      }
      setFastScrolling(false);
    };

    const measure = () => {
      frame = 0;
      const width = stage.clientWidth || scroller.clientWidth;
      const viewportHeight = scroller.clientHeight || 500;
      const scrollTop = embedded
        ? scroller.scrollTop
        : Math.max(0, scroller.getBoundingClientRect().top - stage.getBoundingClientRect().top);
      const now = performance.now();
      const delta = Math.abs(scrollTop - lastTop);
      const speed = delta / Math.max(now - lastTime, 1);
      lastTop = scrollTop;
      lastTime = now;

      const dragging = scroller.querySelector(".overlay-track[data-dragging='true']") !== null;
      if (dragging || delta >= 160 || speed >= 2.2) {
        setFastScrolling(true);
        window.clearTimeout(idleTimer);
        idleTimer = window.setTimeout(finishScroll, 80);
      }

      setMetrics(prev => (
        prev.width === width
        && prev.viewportHeight === viewportHeight
        && Math.abs(prev.scrollTop - scrollTop) < 1
          ? prev
          : { width, viewportHeight, scrollTop }
      ));
    };
    const schedule = () => {
      if (!frame) frame = window.requestAnimationFrame(measure);
    };

    measure();
    const observer = new ResizeObserver(schedule);
    observer.observe(stage);
    observer.observe(scroller);
    if (scroller.firstElementChild) observer.observe(scroller.firstElementChild);
    scroller.addEventListener("scroll", schedule, { passive: true });
    return () => {
      observer.disconnect();
      scroller.removeEventListener("scroll", schedule);
      if (frame) window.cancelAnimationFrame(frame);
      window.clearTimeout(idleTimer);
      setFastScrolling(false);
    };
  }, [total, embedded]);

  useLayoutEffect(() => {
    const stage = stageRef.current;
    const scroller = stage?.closest<HTMLElement>(".settings-main");
    if (!stage || !scroller) return;
    if (embedded) {
      scroller.scrollTop = 0;
    } else {
      const scrolledPast = scroller.getBoundingClientRect().top - stage.getBoundingClientRect().top;
      if (scrolledPast > 0) scroller.scrollTop = Math.max(0, scroller.scrollTop - scrolledPast);
    }
  }, [term, embedded]);

  const columns = gridColumns(metrics.width);
  const windowRange = virtualWindow({
    total,
    columns,
    scrollTop: metrics.scrollTop,
    viewportHeight: metrics.viewportHeight,
    overscanRows: 2,
  });
  const visible = match ? match.slice(windowRange.startIndex, windowRange.endIndex) : [];

  async function localImage() {
    try {
      const path = await send<string | null>("pick_file", { icon: true });
      if (path) onPick(path);
    } catch (error) {
      report(errorText(error));
    }
  }

  const gridStage = <div className="icon-grid-stage" ref={stageRef} style={{ height: windowRange.totalHeight }}>
    <div className="icon-grid" aria-label="图标库" style={{
      gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`,
      transform: `translate3d(0, ${windowRange.offsetY}px, 0)`,
    }}>
      {visible.map(icon => {
        const src = `${imageSource(icon.path)}?d=${dirKey}`;
        const showImage = !fastScrolling || loadedIcons.has(src);
        return <button key={icon.path} className="icon-tile" type="button" title={icon.name}
          aria-pressed={selected === icon.path} onClick={() => onPick(icon.path)}>
          {showImage
            ? <img decoding="async" draggable={false} src={src} alt="" onLoad={() => rememberLoaded(src)} />
            : <span className="icon-skeleton" aria-hidden="true" />}
          <span className="icon-name">{icon.name.slice(icon.name.lastIndexOf("/") + 1)}</span>
          {selected === icon.path && <span className="selection-check" aria-hidden="true"><Glyph name="check" /></span>}
        </button>;
      })}
    </div>
  </div>;

  return <div className="library">
    <div className="library-tools">
      <label className="search-box"><Glyph name="search" />
        <input type="search" aria-label="搜索图标"
          placeholder={icons ? `搜索图标名，或 \\文件夹名 筛选（共 ${icons.length.toLocaleString()} 个）` : "搜索图标"}
          value={query} onChange={event => setQuery(event.target.value)} />
      </label>
      <button className="primary" onClick={() => void localImage()} type="button">选择本地图片</button>
    </div>
    {total > 0
      ? (embedded
        ? <div className="embedded-library-scroll" style={{ "--grid-height": `${windowRange.totalHeight + 12}px` } as CSSProperties}>
          <OverlayScrollbar as="div">{gridStage}</OverlayScrollbar>
        </div>
        : gridStage)
      : <div className="empty-library">
        <Glyph name="image" />
        <strong>{!icons ? "正在加载图标…" : icons.length ? "未找到匹配的图标" : "图标库中没有图标"}</strong>
        {icons?.length === 0 && <small>支持 PNG、ICO、SVG、WebP 和 JPEG，也可直接选择本地图片。</small>}
      </div>}
  </div>;
}
