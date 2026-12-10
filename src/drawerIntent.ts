type Slot = Pick<DOMRect, "left" | "right" | "top" | "bottom">;

// External files use the half-tile insertion boundary. A lifted tile occupies the whole target slot.
export function drawerGridIndex(slots: readonly Slot[], x: number, y: number, inserting: boolean) {
  for (let i = 0; i < slots.length; i++) {
    const slot = slots[i];
    if (y < slot.top) return i;
    if (y < slot.bottom && x < (inserting ? (slot.left + slot.right) / 2 : slot.right)) return i;
    if (!inserting && y < slot.bottom && slots[i + 1]?.top !== slot.top) return i;
  }
  return inserting ? slots.length : Math.max(0, slots.length - 1);
}

export function moveDrawerTile(order: readonly string[], id: string, index: number) {
  const next = order.filter(child => child !== id);
  next.splice(index, 0, id);
  return next;
}

// Include the adjacent group buttons so resting in their gap survives the native leave timer.
export function groupHoverStrip(buttons: readonly Slot[]) {
  const x = Math.min(...buttons.map(rect => rect.left));
  const y = Math.min(...buttons.map(rect => rect.top));
  return {
    x, y,
    width: Math.max(...buttons.map(rect => rect.right)) - x,
    height: Math.max(...buttons.map(rect => rect.bottom)) - y,
  };
}

// Each pointer visit can open once. A click or Esc on that visit cannot re-arm it.
export class DrawerIntent {
  private group?: string;
  private timer?: ReturnType<typeof setTimeout>;
  private cooldown?: ReturnType<typeof setTimeout>;
  private cancelled = false;
  private delay: number;

  constructor(delay = 45) { this.delay = delay; }

  private dispatch(id: string, open: (id: string) => void) {
    clearTimeout(this.cooldown);
    this.cooldown = setTimeout(() => { this.cooldown = undefined; }, 150);
    open(id);
  }

  enter(id: string, blocked: () => boolean, open: (id: string) => void, switching = false) {
    if (this.group === id) {
      if (switching && !this.cancelled && !this.timer && !this.cooldown && !blocked()) {
        this.dispatch(id, open);
      }
      return;
    }
    this.leave();
    if (blocked()) return;
    this.group = id;
    if (switching) { this.dispatch(id, open); return; }
    this.timer = setTimeout(() => {
      this.timer = undefined;
      if (this.group !== id) return;
      if (blocked()) { this.group = undefined; return; }
      this.dispatch(id, open);
    }, this.delay);
  }

  mark(id: string) {
    if (this.group === id) return;
    this.leave();
    this.group = id;
  }

  rearm(id: string) {
    if (this.group !== id || this.cancelled) return;
    clearTimeout(this.timer);
    clearTimeout(this.cooldown);
    this.timer = undefined;
    this.cooldown = undefined;
  }

  cancel() {
    clearTimeout(this.timer);
    clearTimeout(this.cooldown);
    this.timer = undefined;
    this.cooldown = undefined;
    if (this.group !== undefined) this.cancelled = true;
  }

  leave(id?: string) {
    if (id !== undefined && this.group !== id) return;
    clearTimeout(this.timer);
    clearTimeout(this.cooldown);
    this.timer = undefined;
    this.cooldown = undefined;
    this.group = undefined;
    this.cancelled = false;
  }
}

export function drawerPhase(closing: boolean, continuous: boolean, painted: boolean) {
  if (closing) return "closing";
  if (continuous) return "steady";
  return painted ? "open" : "entering";
}

// Keep the native window until the exit has painted. Rust rechecks this token at the HWND.
export function afterDrawerExit(generation: number, finish: (generation: number) => void) {
  const timer = setTimeout(() => finish(generation), 90);
  return () => clearTimeout(timer);
}

export type DrawerFrame = { cardX: number; cardY: number; width: number; height: number; arrowOffset: number };

// Solve x(t) for cubic-bezier(.22, 1, .36, 1), then evaluate y(t).
export function morphFrame(from: DrawerFrame, to: DrawerFrame, elapsed: number): DrawerFrame {
  if (elapsed <= 0) return from;
  if (elapsed >= 170) return to;
  let low = 0, high = 1;
  const x = elapsed / 170;
  for (let i = 0; i < 14; i++) {
    const t = (low + high) / 2;
    if (3 * (1 - t) * t * (.22 * (1 - t) + .36 * t) + t ** 3 < x) low = t;
    else high = t;
  }
  const progress = 1 - (1 - (low + high) / 2) ** 3;
  const mix = (a: number, b: number) => a + (b - a) * progress;
  return { cardX: mix(from.cardX, to.cardX), cardY: mix(from.cardY, to.cardY),
    width: mix(from.width, to.width), height: mix(from.height, to.height), arrowOffset: mix(from.arrowOffset, to.arrowOffset) };
}
