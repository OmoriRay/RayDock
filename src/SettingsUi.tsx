import { PerspectiveShelf } from "./PerspectiveShelf.tsx";
import { useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { ComponentProps, CSSProperties, PointerEvent, ReactNode } from "react";
import { Glyph } from "./Glyph";
import { waveLift, wavePointer, waveStrength } from "./dockWave";
import { ShapedIcon } from "./ShapedIcon";
import type { Settings, ShelfShape, ShelfMaterial } from "./model";

const badges = {
  appearance: ["palette", "#ec4899", "#FF2D55"],
  behavior: ["sliders", "#007AFF", "#32ADE6"],
  shortcuts: ["shortcuts", "#10b981"],
  library: ["image", "#f59e0b", "#FFCC00"],
  size: ["size", "#5856d6"],
  gap: ["gap", "#7c3aed"],
  shape: ["shape", "#ff2d55"],
  radius: ["radius", "#ec4899"],
  dockRadius: ["dockRadius", "#6366f1"],
  glass: ["drop", "#0ea5e9"],
  iconOpacity: ["iconOpacity", "#14b8a6"],
  wave: ["wave", "#ff9500"],
  zoom: ["zoom", "#f59e0b"],
  ripple: ["ripple", "#f97316"],
  lift: ["lift", "#ef4444"],
  edge: ["edge", "#007aff"],
  edgeOffset: ["edgeOffset", "#0891b2"],
  monitor: ["screen", "#2563eb"],
  layer: ["layers", "#34c759"],
  eyeOff: ["eyeOff", "#06b6d4"],
  timer: ["timer", "#f59e0b"],
  hourglass: ["hourglass", "#6366f1"],
  lock: ["lock", "#af52de"],
  anchor: ["anchor", "#0284c7"],
  fullscreen: ["fullscreen", "#10b981"],
  autostart: ["power", "#ff3b30"],
  admin: ["shield", "#f59e0b"],
} as const satisfies Record<string, readonly [ComponentProps<typeof Glyph>["name"], string, string?]>;
type Badge = keyof typeof badges;

type SelectOption = { value: string; label: string; icon?: ReactNode; disabled?: boolean };

export function IosSelect({ value, options, placeholder, ariaLabel, onChange, autoOpen = false, className = "" }: {
  value: string; options: SelectOption[]; placeholder?: string; ariaLabel?: string;
  onChange: (value: string) => void; autoOpen?: boolean; className?: string;
}) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const selected = options.find(option => option.value === value);
  const enabled = options.filter(option => !option.disabled);
  const initial = selected && !selected.disabled ? selected : enabled[0];
  const [open, setOpen] = useState(autoOpen);
  const [highlight, setHighlight] = useState(initial?.value);
  const active = enabled.find(option => option.value === highlight) ?? initial;
  const activeIndex = active ? options.indexOf(active) : -1;

  useLayoutEffect(() => {
    if (!open) return;
    trigger.current!.focus({ preventScroll: true });
    const dismiss = () => setOpen(false);
    const outside = (event: Event) => {
      if (event.target instanceof Node && menu.current?.contains(event.target)) return;
      if (event.type === "pointerdown" && trigger.current?.contains(event.target as Node)) return;
      dismiss();
    };
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("scroll", outside, true);
    window.addEventListener("resize", dismiss);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("scroll", outside, true);
      window.removeEventListener("resize", dismiss);
    };
  }, [open]);

  useLayoutEffect(() => {
    if (!open) return;
    const list = menu.current!;
    const rect = trigger.current!.getBoundingClientRect();
    const margin = 6;
    const width = Math.min(Math.max(rect.width, 180), window.innerWidth - margin * 2);
    list.style.width = width + "px";
    list.style.left = Math.max(margin, Math.min(rect.left, window.innerWidth - width - margin)) + "px";
    const height = Math.min(list.scrollHeight + 2, 280, window.innerHeight * 0.48);
    const below = window.innerHeight - rect.bottom - margin * 2;
    const above = rect.top - margin * 2;
    const flipped = below < height && above > below;
    list.dataset.flipped = String(flipped);
    list.style.maxHeight = Math.min(height, Math.max(0, flipped ? above : below)) + "px";
    list.style.top = (flipped ? rect.top - margin - list.offsetHeight : rect.bottom + margin) + "px";
  }, [open, options]);

  useLayoutEffect(() => {
    if (open && activeIndex >= 0) menu.current!.children[activeIndex].scrollIntoView({ block: "nearest" });
  }, [open, activeIndex]);

  function choose(option: SelectOption) {
    setOpen(false);
    onChange(option.value);
  }

  return <>
    <button type="button" ref={trigger} className={`ios-select ${className}`} role="combobox"
      aria-label={ariaLabel} aria-haspopup="listbox" aria-expanded={open} aria-controls={open ? id : undefined}
      aria-activedescendant={open && active ? `${id}-${activeIndex}` : undefined}
      onBlur={() => setOpen(false)} onClick={() => { setHighlight(initial?.value); setOpen(!open); }}
      onKeyDown={event => {
        if (event.key === "Escape" && open) {
          event.preventDefault();
          event.stopPropagation();
          setOpen(false);
          trigger.current!.focus();
        } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          const step = event.key === "ArrowDown" ? 1 : -1;
          const next = active && enabled[(enabled.indexOf(active) + step + enabled.length) % enabled.length];
          setHighlight(open ? next?.value : initial?.value);
          setOpen(true);
        } else if (open && (event.key === "Enter" || event.key === " ")) {
          event.preventDefault();
          if (active) choose(active);
        }
      }}>
      <span className={selected ? "" : "ios-select-placeholder"}>{selected?.label ?? placeholder}</span>
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
    </button>
    {open && createPortal(<div ref={menu} id={id} className="ios-select-menu" role="listbox" aria-label={ariaLabel}>
      {options.map((option, index) => <div key={option.value} id={`${id}-${index}`} role="option"
        aria-selected={option.value === value} aria-disabled={option.disabled} data-active={index === activeIndex}
        onMouseDown={event => event.preventDefault()} onPointerMove={() => !option.disabled && setHighlight(option.value)}
        onClick={() => !option.disabled && choose(option)}>
        {option.icon && <span className="ios-option-icon" aria-hidden="true">{option.icon}</span>}
        <span>{option.label}</span>
        {option.value === value && <Glyph className="ios-option-check" name="check" />}
      </div>)}
    </div>, document.body)}
  </>;
}

export function OverlayScrollbar({ children, as = "main" }: { children: ReactNode; as?: "main" | "div" }) {
  const main = useRef<HTMLElement | null>(null);
  const view = useRef<HTMLDivElement>(null);
  const track = useRef<HTMLDivElement>(null);
  const thumb = useRef<HTMLSpanElement>(null);
  const timer = useRef<number>(undefined);
  const drag = useRef<{ id: number; offset: number } | null>(null);
  const hovered = useRef(false);
  const [visible, setVisible] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [scrollable, setScrollable] = useState(false);

  function show() {
    window.clearTimeout(timer.current);
    setVisible(true);
  }

  function fadeAfter(delay: number) {
    window.clearTimeout(timer.current);
    if (!hovered.current && !drag.current) {
      timer.current = window.setTimeout(() => setVisible(false), delay);
    }
  }

  useLayoutEffect(() => {
    const port = main.current!;
    const rail = track.current!;
    const capsule = thumb.current!;
    function sync() {
      const range = port.scrollHeight - port.clientHeight;
      setScrollable(range > 1);
      if (range <= 1) return;
      const height = Math.min(rail.clientHeight, Math.max(36, rail.clientHeight * port.clientHeight / port.scrollHeight));
      capsule.style.height = `${height}px`;
      capsule.style.transform = `translate3d(0, ${port.scrollTop / range * (rail.clientHeight - height)}px, 0)`;
    }
    function onScroll() {
      sync();
      show();
      fadeAfter(900);
    }
    port.scrollTop = 0;
    sync();
    const observer = new ResizeObserver(sync);
    observer.observe(port);
    observer.observe(view.current!);
    port.addEventListener("scroll", onScroll);
    return () => {
      observer.disconnect();
      port.removeEventListener("scroll", onScroll);
      window.clearTimeout(timer.current);
    };
  }, []);

  function scrollToPointer(event: PointerEvent<HTMLDivElement>, offset: number) {
    const port = main.current!;
    const rail = event.currentTarget.getBoundingClientRect();
    const travel = rail.height - thumb.current!.getBoundingClientRect().height;
    if (travel > 0) port.scrollTop = (event.clientY - rail.top - offset) / travel * (port.scrollHeight - port.clientHeight);
  }

  const Tag = as;
  return <div className="settings-main-wrap">
    <Tag className="settings-main" ref={node => { main.current = node; }} tabIndex={0}>
      <div className="settings-view" ref={view}>{children}</div>
      <div className="overlay-track" ref={track} aria-hidden="true" data-scrollable={scrollable}
        data-visible={visible} data-dragging={dragging}
        onPointerEnter={() => { hovered.current = true; show(); }}
        onPointerLeave={() => { hovered.current = false; fadeAfter(600); }}
        onPointerDown={event => {
          if (!event.isPrimary || event.button !== 0) return;
          event.preventDefault();
          const rect = thumb.current!.getBoundingClientRect();
          const offset = event.target === thumb.current ? event.clientY - rect.top : rect.height / 2;
          drag.current = { id: event.pointerId, offset };
          event.currentTarget.setPointerCapture(event.pointerId);
          setDragging(true);
          show();
          scrollToPointer(event, offset);
        }}
        onPointerMove={event => {
          if (drag.current?.id === event.pointerId) scrollToPointer(event, drag.current.offset);
        }}
        onLostPointerCapture={() => {
          drag.current = null;
          setDragging(false);
          fadeAfter(600);
        }}>
        <span ref={thumb} className="overlay-thumb" />
      </div>
    </Tag>
  </div>;
}

export function SquircleIcon({ name, nav = false }: { name: Badge; nav?: boolean }) {
  const [glyph, start, end] = badges[name];
  return <span className={nav ? "squircle nav-icon" : "squircle"} style={{
    background: end ? `linear-gradient(135deg, ${start}, ${end})`
      : `linear-gradient(135deg, #ffffff38, transparent 75%), ${start}`,
  }}><Glyph name={glyph} /></span>;
}

export function IosSegmented<T extends string | undefined>({ label, options, value, onChange, disabled = false }: {
  label: string; options: readonly (readonly [T, string])[]; value: T; onChange: (value: T) => void; disabled?: boolean;
}) {
  const name = useId();
  return <div role="radiogroup" aria-label={label} aria-disabled={disabled} className="ios-segmented" style={{
    "--count": options.length, "--index": options.findIndex(([key]) => key === value),
  } as CSSProperties}>
    <span aria-hidden="true" className="segment-pill" />
    {options.map(([key, text]) => <label key={text}>
      <input type="radio" name={name} disabled={disabled} checked={key === value} onChange={() => onChange(key)} />
      <span>{text}</span>
    </label>)}
  </div>;
}

export function IosSwitch({ icon, label, detail, checked, update }: {
  icon: Badge; label: string; detail?: string; checked: boolean; update: (checked: boolean) => void;
}) {
  return <label className="ios-row switch-row">
    <SquircleIcon name={icon} /><span className="row-title">{label}{detail && <small>{detail}</small>}</span>
    <input className="ios-switch" type="checkbox" role="switch" checked={checked} onChange={e => update(e.target.checked)} />
  </label>;
}

export function IosSliderRow({ icon, label, value, min, max, step = 1, unit = "", onChange }: {
  icon: Badge; label: string; value: number; min: number; max: number; step?: number; unit?: string; onChange: (n: number) => void;
}) {
  const id = useId();
  const [draft, setDraft] = useState<string | null>(null);
  const pendingEdit = useRef<(() => void) | null>(null);
  const formatted = String(Number(value.toFixed(2)));

  function parseDraft(text: string) {
    const numeric = text.replace(/\s/g, "").replace(/(?:px|ms|%|×|x)$/i, "");
    const parsed = Number(numeric);
    return numeric && Number.isFinite(parsed) ? parsed : null;
  }

  function commit(next: number) {
    const clamped = Math.min(max, Math.max(min, next));
    const rounded = Number.isInteger(step) ? Math.round(clamped) : Math.round(clamped * 100) / 100;
    onChange(rounded);
    return rounded;
  }

  function finishEdit() {
    const commitEdit = pendingEdit.current;
    pendingEdit.current = null;
    commitEdit?.();
  }
  useLayoutEffect(() => finishEdit, []);

  return <div className="ios-row slider-row">
    <SquircleIcon name={icon} /><label className="row-title" htmlFor={id}>{label}</label>
    <input id={id} type="range" min={min} max={max} step={step} value={value} style={{
      "--fill": `${100 * (value - min) / (max - min)}%`,
    } as CSSProperties} onChange={e => onChange(e.target.valueAsNumber)} />
    <label className="slider-value">
      <input type="text" inputMode="decimal" aria-label={`${label}${unit ? ` (${unit.trim()})` : ""}`}
        value={draft ?? formatted}
        onFocus={e => e.currentTarget.select()}
        onClick={e => e.currentTarget.select()}
        onChange={e => {
          const text = e.currentTarget.value;
          setDraft(text);
          const parsed = parseDraft(text);
          pendingEdit.current = parsed === null ? null : () => commit(parsed);
        }}
        onBlur={() => {
          finishEdit();
          setDraft(null);
        }}
        onKeyDown={e => {
          if (e.key === "Enter" || e.key === "Escape") {
            e.preventDefault();
            if (e.key === "Escape") pendingEdit.current = null;
            e.currentTarget.blur();
          } else if (e.key === "ArrowUp" || e.key === "ArrowDown") {
            e.preventDefault();
            const base = parseDraft(e.currentTarget.value) ?? value;
            pendingEdit.current = null;
            setDraft(String(commit(base + (e.key === "ArrowUp" ? step : -step))));
          }
        }} />
      {unit && <span className="slider-unit">{unit}</span>}
    </label>
  </div>;
}

const apps = ["compass", "chat", "music", "photos", "mail"] as const;
const demoGlyphs = {
  compass: '<circle cx="24" cy="24" r="19" fill="none" stroke="white" stroke-width="3" stroke-dasharray="1 2.2"/><path fill="#ff544f" d="m37 10-9 17-8-7z"/><path fill="white" d="m11 38 9-18 8 7z"/>',
  chat: '<path fill="white" d="M24 9c-10 0-18 6-18 14 0 5 3 9 8 12l-2 6 9-4h3c10 0 18-6 18-14S34 9 24 9Z"/>',
  music: '<path fill="white" d="M19 13v18c-5-1-10 1-10 5s4 6 8 4c3-1 5-3 5-7V19l12-3v11c-5-1-10 1-10 5s4 6 8 4c3-1 5-3 5-7V8z"/>',
  photos: ["#ffbf29","#ff812d","#f24c65","#cc4ba3","#7979d4","#4faed2","#68bd71","#b4ce45"].map((color, i) =>
    `<ellipse cx="24" cy="14" rx="5.7" ry="10" fill="${color}" opacity=".85" transform="rotate(${i * 45} 24 24)"/>`).join(""),
  mail: '<rect x="5" y="11" width="38" height="27" rx="4" fill="white"/><path d="m6 13 18 14 18-14" fill="none" stroke="#4696f5" stroke-width="2.3"/>',
};
const demoColors = { compass: ["#31d9ff","#0873e9"], chat: ["#8cf979","#16bb48"], music: ["#ff7c94","#ed1952"], photos: ["#fffaf6","#fffaf6"], mail: ["#3673ed","#54c8ff"] };
const demoSources = apps.map(app => {
  const [top, bottom] = demoColors[app];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 48 48"><defs><linearGradient id="g" x2="0" y2="1"><stop stop-color="${top}"/><stop offset="1" stop-color="${bottom}"/></linearGradient></defs><rect width="48" height="48" fill="url(#g)"/><g transform="translate(2.4 2.4) scale(.9)">${demoGlyphs[app]}</g></svg>`;
  return "data:image/svg+xml," + encodeURIComponent(svg);
});

function DemoIcon({ app, settings }: { app: typeof apps[number]; settings?: Settings }) {
  const src = demoSources[apps.indexOf(app)];
  if (settings && settings.iconShape !== "default") {
    return <ShapedIcon src={src} shape={settings.iconShape} radius={settings.iconRadius} iconSize={settings.iconSize} />;
  }
  return <span className="demo-icon"><img src={src} alt="" draggable={false} /></span>;
}

export function ShelfPreview({ shape, material }: { shape: ShelfShape; material: ShelfMaterial }) {
  return <div className="shape-preview" aria-hidden="true"><div className="sample-rail" data-shelf-shape={shape} data-shelf-material={material}>
    <div className="shelf">{shape === "perspective" && <PerspectiveShelf edge="bottom" dockRadius={6} material={material} />}</div>
    {apps.slice(0, 3).map(app => <DemoIcon key={app} app={app} />)}
  </div></div>;
}

export function DockPreviewStage({ value }: { value: Settings }) {
  const edge = value.edge;
  const vertical = edge === "left" || edge === "right";
  const inward = edge === "top" || edge === "left" ? 1 : -1;
  const stage = useRef<HTMLDivElement>(null);
  const rail = useRef<HTMLDivElement>(null);
  const [span, setSpan] = useState(0);
  const [along, setAlong] = useState<number | null>(null);
  useLayoutEffect(() => {
    const el = stage.current!;
    const resize = () => setSpan(vertical ? el.clientHeight : el.clientWidth);
    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(el);
    return () => observer.disconnect();
  }, [vertical]);
  // Keep a fixed scale at each viewport width so every icon-size and gap step stays visible.
  // Reserve horizontal space for five 96px icons at maximum zoom, plus four 28px gaps.
  const padding = value.shelfShape === "perspective" ? 76 : 52;
  const scale = Math.min(.74, Math.max(0, span - padding) / (apps.length * 96 * 1.85 + (apps.length - 1) * 28));
  const size = value.iconSize * scale;
  const gap = value.gap * scale;
  const length = apps.length * size + (apps.length - 1) * gap;
  return <div className="preview-stage" data-edge={edge} data-shelf-shape={value.shelfShape} data-shelf-material={value.shelfMaterial} ref={stage} role="img" aria-label="实时 Dock 预览，移动指针可体验悬停效果"
    onPointerLeave={() => setAlong(null)} onPointerMove={e => {
      const rect = e.currentTarget.getBoundingClientRect();
      const start = vertical ? rect.top + (rect.height - length) / 2 : rect.left + (rect.width - length) / 2;
      const pos = wavePointer({ x: e.clientX, y: e.clientY }, rect, rail.current!.getBoundingClientRect(),
        start, length, vertical, Boolean((e.target as Element).closest(".preview-cell")));
      setAlong(pos === null ? null : pos - start);
    }}>
    <span className="preview-caption">实时预览</span>
    <div ref={rail} className="preview-rail" style={{
      "--icon": `${size}px`, "--glass": value.opacity, "--dock-radius": `${value.dockRadius * scale}px`, gap,
    } as CSSProperties}>
      <div className="shelf">
        {value.shelfShape === "perspective" && <PerspectiveShelf edge={edge} dockRadius={value.dockRadius * scale} material={value.shelfMaterial} />}
      </div>
      {apps.map((app, index) => {
        const wave = waveStrength(value.magnificationEnabled ? along : null, index * (size + gap) + size / 2,
          (size + gap) * value.magnificationRange || 1);
        const expanded = size * (1 + wave * (value.magnificationScale - 1));
        return <div key={app} className="preview-cell" style={{
          "--size": `${expanded}px`, "--lift": `${inward * waveLift(expanded - size, wave * value.magnificationLift * scale)}px`, opacity: value.iconOpacity,
        } as CSSProperties}>
          <DemoIcon app={app} settings={value} />
          <span className="dock-reflection"><span className="dock-mirror"><DemoIcon app={app} settings={value} /></span></span>
        </div>;
      })}
    </div>
  </div>;
}

export function Panel({ title, children }: { title: string; children: ReactNode }) {
  return <section className="panel"><h2>{title}</h2><div className="ios-group group-card">{children}</div></section>;
}

export function CollapsibleRows({ open, children }: { open: boolean; children: ReactNode }) {
  return <div className="collapsible-rows" inert={!open}><div>{children}</div></div>;
}

