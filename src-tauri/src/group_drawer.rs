use crate::{
    app::{Snapshot, State},
    config::{Edge, Result},
};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use uuid::Uuid;
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON},
        WindowsAndMessaging::{
            SetForegroundWindow, SetWindowPos, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
        },
    },
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Rect {
    fn screen(self, origin: (i32, i32), ratio: f64) -> Self {
        Self {
            x: f64::from(origin.0) + self.x * ratio,
            y: f64::from(origin.1) + self.y * ratio,
            width: self.width * ratio,
            height: self.height * ratio,
        }
    }

    fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            width: (self.x + self.width).max(other.x + other.width) - x,
            height: (self.y + self.height).max(other.y + other.height) - y,
        }
    }

    pub(crate) fn contains(self, point: POINT) -> bool {
        let (x, y) = (f64::from(point.x), f64::from(point.y));
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum OpenMode {
    Hover,
    External,
    Internal,
    Click,
    Keyboard,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    id: Uuid,
    generation: u64,
    opening: u64,
    edge: Edge,
    closing: bool,
    width: f64,
    height: f64,
    arrow_offset: f64,
    card_x: f64,
    card_y: f64,
    columns: usize,
    visible_rows: usize,
    row_height: f64,
    continuous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    band: Option<BandView>,
}

#[derive(Clone, Serialize)]
struct BandView {
    width: f64,
    height: f64,
    backdrop: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub struct DockGeometry {
    pub bounds: RECT,
    pub work: RECT,
    pub monitor: RECT,
    pub dpi: u32,
    pub edge: Edge,
    pub rail_limit: i32,
}

const MAX_COLUMNS: usize = 8;
const MAX_ROWS: usize = 6;
const COLUMN_PITCH: f64 = 76.;
const ROW_HEIGHT: f64 = 84.;
// Header (36), edit footer (36) and the margins outside the scrollport (10).
const CARD_CHROME_HEIGHT: f64 = 82.;
const CARD_INLINE_PADDING: f64 = 24.;
const ARROW_DEPTH: f64 = 8.;
const BAND_NEAR_MARGIN: f64 = 6.;
const BAND_FAR_MARGIN: f64 = 32.;
const SCREEN_MARGIN: f64 = 12.;
const FIT_EPSILON: f64 = 1e-6;

fn card_inline_padding(edge: Edge) -> f64 {
    CARD_INLINE_PADDING + if edge.vertical() { ARROW_DEPTH } else { 0. }
}

fn card_chrome_height(edge: Edge) -> f64 {
    CARD_CHROME_HEIGHT + if edge.vertical() { 0. } else { ARROW_DEPTH }
}

impl DockGeometry {
    fn scale(self) -> f64 {
        f64::from(self.dpi) / 96.
    }

    fn height_limit(self) -> f64 {
        (f64::from(self.work.bottom - self.work.top) * 0.72)
            .min((card_chrome_height(self.edge) + MAX_ROWS as f64 * ROW_HEIGHT) * self.scale())
    }

    fn band(self) -> Option<Rect> {
        let scale = self.scale();
        let gap = (5. * scale).ceil() as i32;
        let max_card_depth = if self.edge.vertical() {
            (card_inline_padding(self.edge) + MAX_COLUMNS as f64 * COLUMN_PITCH) * scale
        } else {
            self.height_limit()
        };
        // Reserve the bloom near the rail and room for the shadow on the inward side.
        let depth = (max_card_depth + (BAND_NEAR_MARGIN + BAND_FAR_MARGIN) * scale).ceil() as i32;
        let mut b = self.work;
        match self.edge {
            Edge::Top => {
                b.top = b.top.max(self.rail_limit + gap);
                b.bottom = b.bottom.min(b.top + depth);
            }
            Edge::Bottom => {
                b.bottom = b.bottom.min(self.rail_limit - gap);
                b.top = b.top.max(b.bottom - depth);
            }
            Edge::Left => {
                b.left = b.left.max(self.rail_limit + gap);
                b.right = b.right.min(b.left + depth);
            }
            Edge::Right => {
                b.right = b.right.min(self.rail_limit - gap);
                b.left = b.left.max(b.right - depth);
            }
        }
        let (w, h) = (b.right - b.left, b.bottom - b.top);
        (f64::from(w.min(h)) > 9. * scale).then_some(Rect {
            x: b.left.into(),
            y: b.top.into(),
            width: w.into(),
            height: h.into(),
        })
    }
}

struct Glass {
    opening: u64,
    shown: bool,
    band: Rect,
    bmp: Option<Vec<u8>>,
}

impl Glass {
    fn for_group(
        previous: Option<Self>,
        opening: u64,
        band: Rect,
        capture: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Self {
        previous.unwrap_or_else(|| Self {
            opening,
            band,
            shown: false,
            bmp: capture(),
        })
    }
}

#[derive(Default)]
struct Grace {
    outside_since: Option<Instant>,
    sibling: bool,
    last_inside_drawer: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum CloseCause {
    Leave,
    Dismiss,
    Deactivate,
    Removed,
}

struct Transition {
    menu_open: bool,
    generation: u64,
    closing: Option<CloseCause>,
}

impl Transition {
    fn change(&mut self, sequence: &AtomicU64, closing: Option<CloseCause>) -> bool {
        if (self.menu_open && closing == Some(CloseCause::Leave)) || self.closing == closing {
            return false;
        }
        self.generation = sequence.fetch_add(1, Ordering::Relaxed) + 1;
        self.closing = closing;
        true
    }
    fn can_invalidate(&self) -> bool {
        !self.menu_open
    }

    fn can_hide(&self, token: u64) -> bool {
        self.can_invalidate() && self.generation == token && self.closing.is_some()
    }
}

pub struct MenuHold(AppHandle, u64);
impl Drop for MenuHold {
    fn drop(&mut self) {
        let drawer = self.0.state::<Drawer>();
        let mut guard = drawer.session.lock().expect("drawer session");
        let Some(s) = guard.as_mut().filter(|s| s.group_token == self.1) else {
            return;
        };
        s.transition.menu_open = false;
        s.grace.outside_since = None;
        s.outside_press = false;
        // Explicit dismissal or removal may have arrived while tracking.
        if s.transition.closing.is_some() {
            drop(guard);
            if let Err(err) = emit_view(&self.0) {
                crate::app::report(&self.0, err.to_string());
            }
        }
    }
}

pub fn hold_menu(app: &AppHandle, group: Uuid) -> Result<MenuHold> {
    let drawer = app.state::<Drawer>();
    let mut guard = drawer.session.lock().expect("drawer session");
    let s = guard
        .as_mut()
        .filter(|s| {
            s.id == group
                && !matches!(
                    s.transition.closing,
                    Some(CloseCause::Deactivate | CloseCause::Removed)
                )
        })
        .ok_or("分组抽屉已关闭。")?;
    let changed = s.transition.change(&drawer.sequence, None);
    s.transition.menu_open = true;
    let hold = MenuHold(app.clone(), s.group_token);
    drop(guard);
    if changed {
        emit_view(app)?;
    }
    Ok(hold)
}

impl Grace {
    fn expired(&mut self, now: Instant, inside: bool) -> bool {
        if inside {
            self.outside_since = None;
            return false;
        }
        now.duration_since(*self.outside_since.get_or_insert(now))
            >= Duration::from_millis(if self.sibling || self.last_inside_drawer {
                35
            } else {
                75
            })
    }
}

struct Session {
    id: Uuid,
    mode: OpenMode,
    anchor: Rect,
    group_strip: Rect,
    layout: Layout,
    glass: Glass,
    placement_pending: bool,
    morph: Option<MorphBounds>,
    edge: Edge,
    grace: Grace,
    group_token: u64,
    layout_revision: u64,
    transition: Transition,
    keyboard: bool,
    dragging: bool,
    tile_dragging: bool,
    escape_held: bool,
    outside_press: bool,
}

#[derive(Default)]
pub struct Drawer {
    session: Mutex<Option<Session>>,
    dock: Mutex<Option<DockGeometry>>,
    sequence: AtomicU64,
    pub picking: AtomicBool,
}

fn window(app: &AppHandle) -> Result<WebviewWindow> {
    app.get_webview_window("group-drawer")
        .ok_or_else(|| "分组抽屉已关闭。".into())
}

fn focus_drawer(app: &AppHandle) -> Result<()> {
    let drawer = window(app)?;
    let _ = unsafe { SetForegroundWindow(HWND(drawer.hwnd()?.0)) };
    drawer.as_ref().set_focus()?;
    Ok(())
}

pub fn drop_card(app: &AppHandle) -> Option<(Uuid, Rect)> {
    app.state::<Drawer>()
        .session
        .lock()
        .expect("drawer session")
        .as_ref()
        .filter(|s| s.glass.shown && s.transition.closing.is_none())
        .map(|s| (s.id, s.drop_bounds(Instant::now())))
}

pub fn active(app: &AppHandle) -> Option<Uuid> {
    app.state::<Drawer>()
        .session
        .lock()
        .expect("drawer session")
        .as_ref()
        .map(|s| s.id)
}

#[tauri::command]
pub fn drawer_view(state: tauri::State<'_, Drawer>) -> Option<View> {
    state
        .session
        .lock()
        .expect("drawer session")
        .as_ref()
        .map(|s| s.view(true))
}

impl Session {
    fn view(&self, snapshot: bool) -> View {
        View {
            id: self.id,
            generation: self.transition.generation,
            opening: self.glass.opening,
            edge: self.edge,
            closing: self.transition.closing.is_some() && !self.transition.menu_open,
            width: self.layout.card.width / self.layout.scale,
            height: self.layout.card.height / self.layout.scale,
            arrow_offset: self.layout.arrow_offset,
            card_x: (self.layout.card.x - self.glass.band.x) / self.layout.scale,
            card_y: (self.layout.card.y - self.glass.band.y) / self.layout.scale,
            columns: self.layout.columns,
            visible_rows: self.layout.rows,
            row_height: self.layout.row_height,
            continuous: self.glass.shown
                && (self.glass.opening != self.transition.generation || self.morph.is_some()),
            band: (snapshot || self.placement_pending).then(|| BandView {
                width: self.glass.band.width / self.layout.scale,
                height: self.glass.band.height / self.layout.scale,
                backdrop: self.glass.bmp.is_some(),
            }),
        }
    }
}

fn emit_view(app: &AppHandle) -> tauri::Result<()> {
    let drawer = app.state::<Drawer>();
    let session = drawer.session.lock().expect("drawer session");
    app.emit("drawer-view", session.as_ref().map(|s| s.view(false)))
}

pub(crate) fn backdrop(app: &AppHandle, token: &str) -> Result<Vec<u8>> {
    let opening: u64 = token.parse()?;
    let state = app.state::<Drawer>();
    let guard = state.session.lock().expect("drawer session");
    let bmp = guard
        .as_ref()
        .filter(|s| s.glass.opening == opening)
        .and_then(|s| s.glass.bmp.as_ref())
        .ok_or("Expired drawer backdrop")?;
    Ok(bmp.clone())
}

pub(crate) fn dismiss(app: &AppHandle) -> Result<()> {
    request_close(app, CloseCause::Deactivate, |_| true)
}

pub(crate) fn dismiss_group(app: &AppHandle, id: Uuid) -> Result<()> {
    request_close(app, CloseCause::Dismiss, |s| s.id == id)
}

pub(crate) fn removed(app: &AppHandle, id: Uuid) -> Result<()> {
    request_close(app, CloseCause::Removed, |s| s.id == id)
}

fn request_close(
    app: &AppHandle,
    cause: CloseCause,
    matches: impl Fn(&Session) -> bool,
) -> Result<()> {
    let state = app.state::<Drawer>();
    let changed = state
        .session
        .lock()
        .expect("drawer session")
        .as_mut()
        .filter(|s| {
            matches(s)
                && s.transition.closing != Some(CloseCause::Removed)
                && (s.transition.closing != Some(CloseCause::Deactivate)
                    || cause == CloseCause::Removed)
        })
        .is_some_and(|s| s.transition.change(&state.sequence, Some(cause)));
    if changed {
        emit_view(app)?;
    }
    Ok(())
}

// The renderer acknowledges the generation after its exit transition. This command and
// native window placement run on the UI thread; an older acknowledgement cannot hide a new view.
#[tauri::command]
pub fn finish_drawer_close(app: AppHandle, generation: u64) -> std::result::Result<(), String> {
    finish_close(&app, generation).map_err(|e| e.to_string())
}
fn finish_close(app: &AppHandle, generation: u64) -> Result<()> {
    let state = app.state::<Drawer>();
    let mut guard = state.session.lock().expect("drawer session");
    let Some(s) = guard.as_mut().filter(|s| s.transition.can_hide(generation)) else {
        return Ok(());
    };
    if s.transition.closing == Some(CloseCause::Leave) {
        let mut point = POINT::default();
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point)?;
        }
        if s.inside(point, Instant::now())
            || s.tile_dragging
            || s.dragging
            || s.keyboard
            || state.picking.load(Ordering::Acquire)
            || app
                .state::<State>()
                .interaction
                .dropping
                .load(Ordering::Relaxed)
        {
            s.grace.outside_since = None;
            s.grace.sibling = false;
            s.transition.change(&state.sequence, None);
            drop(guard);
            emit_view(app)?;
            return Ok(());
        }
    }
    drop(guard);
    hide(app)
}

fn hide(app: &AppHandle) -> Result<()> {
    // Pair the raw HWND reveal with a native hide. The WebviewWindow was created hidden.
    let hwnd = HWND(window(app)?.hwnd()?.0);
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )?;
    }
    app.state::<Drawer>()
        .session
        .lock()
        .expect("drawer session")
        .take();
    emit_view(app)?;
    Ok(())
}

// Both Dock placement and drawer commands run on the UI thread.
pub fn update_dock(app: &AppHandle, geometry: Option<DockGeometry>) -> Result<()> {
    let drawer = app.state::<Drawer>();
    if *drawer.dock.lock().expect("dock geometry") != geometry {
        let session = drawer.session.lock().expect("drawer session");
        if session
            .as_ref()
            .is_some_and(|s| !s.transition.can_invalidate())
        {
            // Keep the old geometry so the next placement tick retries invalidation.
            return Ok(());
        }
        let open = session.is_some();
        drop(session);
        if open {
            hide(app)?;
        }
        *drawer.dock.lock().expect("dock geometry") = geometry;
    }
    Ok(())
}

pub fn blur(app: &AppHandle) -> Result<()> {
    let state = app.state::<Drawer>();
    if let Some(s) = state.session.lock().expect("drawer session").as_mut() {
        s.keyboard = false;
    }
    // Mouse presses can turn into Explorer drags before WebView2 gets dragenter.
    // The shared cursor sampler handles the release and the icon-to-drawer bridge.
    Ok(())
}

#[tauri::command]
pub fn drawer_activity(
    app: AppHandle,
    state: tauri::State<'_, Drawer>,
    generation: u64,
    keyboard: Option<bool>,
    dragging: Option<bool>,
    tile_dragging: Option<bool>,
    entered: Option<bool>,
    ready: Option<bool>,
    morphing: Option<bool>,
    sibling: Option<bool>,
) -> std::result::Result<(), String> {
    let mut changed = false;
    let mut placement = None;
    if let Some(s) = state
        .session
        .lock()
        .expect("drawer session")
        .as_mut()
        .filter(|s| s.transition.generation == generation)
    {
        if let Some(value) = sibling {
            s.grace.sibling = value;
            if value {
                s.grace.outside_since.get_or_insert_with(Instant::now);
            }
        }
        if ready == Some(true) && s.placement_pending && s.transition.closing.is_none() {
            placement = Some((s.glass.band, s.mode));
        }
        if morphing == Some(true) {
            if let Some(m) = &mut s.morph {
                m.until = Instant::now() + MORPH_TIME;
            }
        }
        if let Some(value) = keyboard {
            s.keyboard = value;
        }
        if let Some(value) = tile_dragging {
            if s.tile_dragging && !value {
                s.escape_held = unsafe { GetAsyncKeyState(VK_ESCAPE.0.into()) < 0 };
            }
            s.tile_dragging = value;
        }
        if let Some(value) = dragging {
            s.dragging = value;
        }
        if entered == Some(true)
            || dragging == Some(true)
            || tile_dragging == Some(true)
            || keyboard == Some(true)
        {
            s.grace.outside_since = None;
            s.grace.sibling = false;
            if s.transition.closing == Some(CloseCause::Leave)
                || (entered == Some(true) && s.transition.closing == Some(CloseCause::Dismiss))
            {
                changed = s.transition.change(&state.sequence, None);
            }
        }
    }
    if let Some((rect, mode)) = placement {
        let drawer = window(&app).map_err(|e| e.to_string())?;
        place_window(&drawer, rect, mode).map_err(|e| e.to_string())?;
        if let Some(s) = state.session.lock().expect("drawer session").as_mut() {
            s.glass.shown = true;
            s.placement_pending = false;
        }
        if mode != OpenMode::Hover {
            drawer.as_ref().set_focus().map_err(|e| e.to_string())?;
        }
    }
    if changed {
        emit_view(&app).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn close_drawer(app: AppHandle, generation: u64) -> std::result::Result<(), String> {
    request_close(&app, CloseCause::Dismiss, |s| {
        s.transition.generation == generation && !s.transition.menu_open
    })
    .map_err(|e| e.to_string())
}

// Called on the UI thread by the existing Dock cursor sampler, including during native OLE drags.
// Returns whether a session exists and whether the pointer is in the drawer or its bridge.
pub(crate) fn track_cursor(
    app: &AppHandle,
    point: POINT,
    now: Instant,
    dock_drag: bool,
    snapshot: &Snapshot,
) -> Result<(bool, bool)> {
    let state = app.state::<Drawer>();
    let mut guard = state.session.lock().expect("drawer session");
    let Some(s) = guard.as_mut() else {
        return Ok((false, false));
    };
    if s.transition.menu_open {
        return Ok((true, false));
    }
    let down = unsafe {
        GetAsyncKeyState(VK_LBUTTON.0.into()) < 0 || GetAsyncKeyState(VK_RBUTTON.0.into()) < 0
    };
    let escape = unsafe { GetAsyncKeyState(VK_ESCAPE.0.into()) < 0 };
    let escape_pressed = escape && !s.escape_held;
    s.escape_held = escape;
    if s.tile_dragging {
        s.grace.outside_since = None;
        s.outside_press = false;
        if escape_pressed && !window(app)?.is_focused()? {
            app.emit_to(
                "group-drawer",
                "cancel-drawer-drag",
                s.transition.generation,
            )?;
        }
        return Ok((true, true));
    }
    let layout_changed = !dock_drag
        && !s.dragging
        && s.transition.closing.is_none()
        && s.refresh_layout(&state, snapshot, now);
    // The bridge keeps the session alive without changing which end the pointer left.
    if s.layout.card.contains(point) {
        s.grace.last_inside_drawer = true;
        s.grace.sibling = false;
    } else if !s.grace.sibling && s.glass.band.contains(point) && s.hit_bounds(now).contains(point)
    {
        s.grace.last_inside_drawer = true;
    } else if !s.grace.sibling && s.anchor.contains(point) {
        s.grace.last_inside_drawer = false;
    }
    let inside = s.inside(point, now);
    let picking = state.picking.load(Ordering::Acquire);
    let outside_click = s.outside_press && !down && !inside;
    s.outside_press = down && !inside && !picking;
    let keep = inside || down || picking || s.keyboard || s.dragging || dock_drag;
    let next = if matches!(
        s.transition.closing,
        Some(CloseCause::Deactivate | CloseCause::Removed)
    ) {
        s.transition.closing
    } else if s.transition.closing == Some(CloseCause::Dismiss)
        || (!picking && (escape_pressed || (outside_click && !s.dragging && !dock_drag)))
    {
        Some(CloseCause::Dismiss)
    } else if s.grace.expired(now, keep)
        || (!keep && s.transition.closing == Some(CloseCause::Leave))
    {
        Some(CloseCause::Leave)
    } else {
        None
    };
    let in_drawer = s.glass.shown
        && next.is_none()
        && !s.grace.sibling
        && s.glass.band.contains(point)
        && s.hit_bounds(now).contains(point);
    if s.transition.change(&state.sequence, next) || layout_changed {
        drop(guard);
        emit_view(app)?;
    }
    Ok((true, in_drawer))
}

// Coordinates are physical desktop pixels throughout. Only dimensions and gap use monitor DPI.
#[derive(PartialEq)]
struct Layout {
    card: Rect,
    bridge: Rect,
    scale: f64,
    arrow_offset: f64,
    columns: usize,
    rows: usize,
    row_height: f64,
}

const MORPH_TIME: Duration = Duration::from_millis(170);

#[derive(Clone, Copy)]
struct MorphBounds {
    rect: Rect,
    until: Instant,
}

impl Session {
    fn refresh_layout(&mut self, state: &Drawer, snapshot: &Snapshot, now: Instant) -> bool {
        if self.layout_revision == snapshot.revision {
            return false;
        }
        self.layout_revision = snapshot.revision;
        let geometry = *state.dock.lock().expect("dock geometry");
        let (Some(geometry), Ok(group)) = (geometry, snapshot.config.group(self.id)) else {
            return false;
        };
        let Some(layout) = place(
            self.anchor,
            self.glass.band,
            geometry,
            group.children.len() + 1,
        ) else {
            return false;
        };
        if self.layout == layout {
            return false;
        }
        self.morph = self.switch_bounds(&layout, now);
        self.layout = layout;
        true
    }

    fn drop_bounds(&self, now: Instant) -> Rect {
        self.morph
            .filter(|m| now < m.until)
            .map_or(self.layout.card, |m| m.rect)
    }

    fn hit_bounds(&self, now: Instant) -> Rect {
        self.drop_bounds(now).union(self.layout.bridge)
    }

    fn switch_bounds(&self, layout: &Layout, now: Instant) -> Option<MorphBounds> {
        self.glass.shown.then(|| MorphBounds {
            rect: self.hit_bounds(now).union(layout.card).union(layout.bridge),
            until: now + MORPH_TIME,
        })
    }

    fn inside(&self, point: POINT, now: Instant) -> bool {
        if self.grace.sibling && !self.layout.card.contains(point) {
            return false;
        }
        self.group_strip.contains(point)
            || self.anchor.contains(point)
            || self.hit_bounds(now).contains(point)
    }
}

fn place(anchor: Rect, band: Rect, geometry: DockGeometry, tiles: usize) -> Option<Layout> {
    let edge = geometry.edge;
    let scale = geometry.scale();
    let margin = |side, opposite| {
        scale
            * if edge == side {
                BAND_NEAR_MARGIN
            } else if edge == opposite {
                BAND_FAR_MARGIN
            } else {
                SCREEN_MARGIN
            }
    };
    let left = band.x + margin(Edge::Left, Edge::Right);
    let right = band.x + band.width - margin(Edge::Right, Edge::Left);
    let top = band.y + margin(Edge::Top, Edge::Bottom);
    let bottom = band.y + band.height - margin(Edge::Bottom, Edge::Top);
    let available_width = (right - left) / scale;
    let available_height = (bottom - top).min(geometry.height_limit()) / scale;
    let inline_padding = card_inline_padding(edge);
    let chrome_height = card_chrome_height(edge);
    let grid_height = available_height - chrome_height;
    if available_width < inline_padding + 40. || grid_height < 56. {
        return None;
    }

    let preferred = ((tiles as f64 * 1.5).sqrt().ceil() as usize)
        .max(tiles.min(6))
        .clamp(3, MAX_COLUMNS);
    let fit = ((available_width - inline_padding + FIT_EPSILON) / COLUMN_PITCH).floor() as usize;
    let columns = preferred.min(fit.max(1));
    let row_height = ROW_HEIGHT.min(grid_height);
    let rows = tiles
        .div_ceil(columns)
        .min(MAX_ROWS)
        .min(((grid_height + FIT_EPSILON) / row_height).floor() as usize);
    let width = (inline_padding + columns as f64 * COLUMN_PITCH).min(available_width) * scale;
    let height = (chrome_height + rows as f64 * row_height) * scale;
    let cx = anchor.x + anchor.width / 2.;
    let cy = anchor.y + anchor.height / 2.;
    let x = match edge {
        Edge::Left => left,
        Edge::Right => right - width,
        _ => (cx - width / 2.)
            .round()
            .clamp(left, (right - width).max(left)),
    };
    let y = match edge {
        Edge::Top => top,
        Edge::Bottom => bottom - height,
        _ => (cy - height / 2.)
            .round()
            .clamp(top, (bottom - height).max(top)),
    };
    let card = Rect {
        x,
        y,
        width,
        height,
    };
    // Span the space back to the actual icon even when the wave has receded.
    let bridge = match edge {
        Edge::Top => Rect {
            y: (anchor.y + anchor.height).min(y),
            height: (y - anchor.y - anchor.height).max(0.),
            ..card
        },
        Edge::Bottom => Rect {
            y: y + height,
            height: (anchor.y - y - height).max(0.),
            ..card
        },
        Edge::Left => Rect {
            x: (anchor.x + anchor.width).min(x),
            width: (x - anchor.x - anchor.width).max(0.),
            ..card
        },
        Edge::Right => Rect {
            x: x + width,
            width: (anchor.x - x - width).max(0.),
            ..card
        },
    };
    Some(Layout {
        card,
        bridge,
        scale,
        arrow_offset: if edge.vertical() {
            (cy - card.y) / scale
        } else {
            (cx - card.x) / scale
        },
        columns,
        rows,
        row_height,
    })
}

#[tauri::command]
pub fn toggle_drawer(
    app: AppHandle,
    id: Uuid,
    anchor: Rect,
    group_strip: Rect,
    pixel_ratio: f64,
    mode: OpenMode,
) -> std::result::Result<(), String> {
    toggle(&app, id, anchor, group_strip, pixel_ratio, mode).map_err(|e| e.to_string())
}

fn toggle(
    app: &AppHandle,
    id: Uuid,
    anchor: Rect,
    group_strip: Rect,
    pixel_ratio: f64,
    mode: OpenMode,
) -> Result<()> {
    let state = app.state::<Drawer>();
    let dock_state = app.state::<State>();
    if dock_state.interaction.menu.load(Ordering::Acquire) {
        return Ok(());
    }
    // Both hover gestures share the non-activating window and the icon-to-card bridge.
    let internal = mode == OpenMode::Internal;
    let mode = if internal {
        if !crate::drag_session::can_spring_open(app, id) || state.picking.load(Ordering::Acquire) {
            return Ok(());
        }
        OpenMode::Hover
    } else if matches!(mode, OpenMode::Hover | OpenMode::External) {
        if !dock_state
            .interaction
            .allows_drawer_hover(mode == OpenMode::External)
            || state.picking.load(Ordering::Acquire)
        {
            return Ok(());
        }
        OpenMode::Hover
    } else {
        mode
    };
    let mut guard = state.session.lock().expect("drawer session");
    if mode == OpenMode::Hover
        && guard.as_ref().is_some_and(|s| {
            (!internal && s.tile_dragging) || s.transition.closing == Some(CloseCause::Deactivate)
        })
    {
        return Ok(());
    }
    if let Some(s) = guard.as_mut().filter(|s| s.id == id) {
        if s.transition.closing.is_none() && mode == OpenMode::Hover {
            return Ok(());
        }
        if s.transition.closing.is_none() && s.mode != OpenMode::Hover {
            drop(guard);
            return dismiss(app);
        }
        if s.transition.closing != Some(CloseCause::Removed) {
            s.mode = mode;
            s.keyboard = mode == OpenMode::Keyboard;
            s.grace = Grace::default();
            let changed = s.transition.change(&state.sequence, None);
            let focus = s.glass.shown && mode != OpenMode::Hover;
            drop(guard);
            if changed {
                emit_view(app)?;
            }
            if focus {
                focus_drawer(app)?;
            }
            return Ok(());
        }
    }
    drop(guard);
    let (tiles, layout_revision) = {
        let snapshot = dock_state.snapshot.read().expect("configuration lock");
        (
            snapshot.config.group(id)?.children.len() + 1,
            snapshot.revision,
        )
    };
    let Some(geometry) = *state.dock.lock().expect("dock geometry") else {
        return Ok(());
    };
    let mut guard = state.session.lock().expect("drawer session");
    let Some(band) = guard
        .as_ref()
        .map(|s| s.glass.band)
        .or_else(|| geometry.band())
    else {
        return Ok(());
    };
    let origin = (geometry.bounds.left, geometry.bounds.top);
    let anchor = anchor.screen(origin, pixel_ratio);
    let group_strip = group_strip.screen(origin, pixel_ratio);
    let Some(layout) = place(anchor, band, geometry, tiles) else {
        return Ok(());
    };
    let generation = state.sequence.fetch_add(1, Ordering::Relaxed) + 1;
    let now = Instant::now();
    let tile_dragging = internal && guard.as_ref().is_some_and(|s| s.tile_dragging);
    let morph = guard.as_ref().and_then(|s| s.switch_bounds(&layout, now));
    let glass = Glass::for_group(guard.take().map(|s| s.glass), generation, band, || {
        let capture = || -> Result<Vec<u8>> {
            // Let a preceding hide reach the compositor before sampling the desktop.
            unsafe {
                windows::Win32::Graphics::Dwm::DwmFlush()?;
            }
            crate::drawer_backdrop::capture(
                band.x as i32,
                band.y as i32,
                band.width as i32,
                band.height as i32,
                geometry.scale(),
            )
        };
        capture()
            .map_err(|e| crate::app::report(app, format!("Drawer backdrop: {e}")))
            .ok()
    });
    let placement_pending = !glass.shown;
    let focus = glass.shown && mode != OpenMode::Hover;
    *guard = Some(Session {
        id,
        mode,
        anchor,
        group_strip,
        layout,
        glass,
        placement_pending,
        morph,
        edge: geometry.edge,
        grace: Grace::default(),
        group_token: generation,
        layout_revision,
        transition: Transition {
            menu_open: false,
            generation,
            closing: None,
        },
        keyboard: mode == OpenMode::Keyboard,
        dragging: false,
        tile_dragging,
        escape_held: false,
        outside_press: false,
    });
    drop(guard);
    emit_view(app)?;
    if focus {
        focus_drawer(app)?;
    }
    Ok(())
}

fn place_window(drawer: &WebviewWindow, rect: Rect, mode: OpenMode) -> Result<()> {
    let mut flags = SWP_NOZORDER | SWP_SHOWWINDOW;
    if mode == OpenMode::Hover {
        flags |= SWP_NOACTIVATE;
    }
    crate::win32::positioning::place_physical(
        HWND(drawer.hwnd()?.0),
        None,
        (
            rect.x as i32,
            rect.y as i32,
            rect.width as i32,
            rect.height as i32,
        ),
        flags,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{PositionAnchor, ScreenPosition, Settings},
        win32::positioning,
    };
    #[test]
    fn switches_share_the_shown_window_and_backdrop_until_close() {
        let band = Rect {
            x: -200.,
            y: 8.,
            width: 600.,
            height: 374.,
        };
        let captures = std::cell::Cell::new(0);
        let open = |previous, generation| {
            Glass::for_group(previous, generation, band, || {
                captures.set(captures.get() + 1);
                Some(vec![captures.get()])
            })
        };
        let mut a = open(None, 1);
        assert!(!a.shown);
        a.shown = true;
        let bmp = a.bmp.as_ref().unwrap().as_ptr();
        let c = open(Some(open(Some(a), 2)), 3);
        assert!(c.shown);
        assert_eq!(c.opening, 1);
        assert_eq!(c.bmp.as_ref().unwrap().as_ptr(), bmp);
        let next = open(None, 4);
        assert_eq!(next.bmp.unwrap(), [2]);
        assert!(!next.shown);
    }

    #[test]
    fn band_tracks_offset_and_floating_rails_on_all_four_edges() {
        let bounds = RECT {
            left: -2400,
            top: 0,
            right: 0,
            bottom: 1600,
        };
        let work = RECT {
            top: 40,
            bottom: 1540,
            ..bounds
        };
        for dpi in [96, 110, 120, 137, 144, 192] {
            let monitor = positioning::Monitor {
                id: "secondary".into(),
                primary: false,
                width: 2400,
                height: 1600,
                dpi,
                bounds,
                work,
            };
            for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                let mut limits = Vec::new();
                for (offset, pos) in [
                    (0., None),
                    (12., None),
                    (
                        0.,
                        Some(ScreenPosition {
                            x: -1200,
                            y: 800,
                            anchor: PositionAnchor::Rail,
                        }),
                    ),
                ] {
                    let settings = Settings {
                        edge,
                        edge_offset: offset,
                        custom_pos: pos,
                        ..Settings::default()
                    };
                    let dock = positioning::layout(&settings, &[], &monitor);
                    let limit = positioning::drawer_rail_limit(dock, &settings, dpi);
                    let geometry = DockGeometry {
                        bounds: dock.bounds,
                        work,
                        monitor: bounds,
                        dpi,
                        edge,
                        rail_limit: limit,
                    };
                    let band = geometry.band().unwrap();
                    let scale = geometry.scale();
                    let gap = (5. * scale).ceil();
                    let rail = dock.visible;
                    match edge {
                        Edge::Top => {
                            assert_eq!(band.y, f64::from(limit) + gap);
                            assert!(limit >= rail.bottom);
                        }
                        Edge::Bottom => {
                            assert_eq!(band.y + band.height, f64::from(limit) - gap);
                            assert!(limit <= rail.top);
                        }
                        Edge::Left => {
                            assert_eq!(band.x, f64::from(limit) + gap);
                            assert!(limit >= rail.right);
                        }
                        Edge::Right => {
                            assert_eq!(band.x + band.width, f64::from(limit) - gap);
                            assert!(limit <= rail.left);
                        }
                    }
                    assert!(band.x >= work.left.into() && band.y >= work.top.into());
                    assert!(
                        band.x + band.width <= work.right.into()
                            && band.y + band.height <= work.bottom.into()
                    );
                    for (x, y, tiles) in [(-2370., 65., 3), (-1200., 800., 25), (-80., 1430., 49)] {
                        let anchor = Rect {
                            x,
                            y,
                            width: 50.,
                            height: 50.,
                        };
                        let layout = place(anchor, band, geometry, tiles).unwrap();
                        assert_eq!(band.union(layout.card), band);
                        assert!(layout.card.height <= geometry.height_limit() + 1e-8);
                        let css_height =
                            card_chrome_height(edge) + layout.rows as f64 * layout.row_height;
                        assert!((layout.card.height / scale - css_height).abs() < 1e-8);
                        let (origin, center) = if edge.vertical() {
                            (layout.card.y, y + 25.)
                        } else {
                            (layout.card.x, x + 25.)
                        };
                        assert!((origin + layout.arrow_offset * scale - center).abs() < 1e-8);
                    }
                    limits.push(limit);
                }
                assert_ne!(limits[0], limits[1]);
                assert_ne!(limits[1], limits[2]);
            }
        }
    }

    #[test]
    fn adaptive_capacity_fits_small_groups_and_six_full_rows_on_every_edge() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        for (edge, rail_limit) in [
            (Edge::Top, 95),
            (Edge::Bottom, 945),
            (Edge::Left, -1825),
            (Edge::Right, -95),
        ] {
            let geometry = DockGeometry {
                bounds: work,
                work,
                monitor: work,
                dpi: 96,
                edge,
                rail_limit,
            };
            let band = geometry.band().unwrap();
            let anchor = Rect {
                x: -1900.,
                y: 20.,
                width: 56.,
                height: 56.,
            };
            let small = place(anchor, band, geometry, 3).unwrap();
            let medium = place(anchor, band, geometry, 25).unwrap();
            let large = place(
                Rect {
                    x: -65.,
                    y: 990.,
                    ..anchor
                },
                band,
                geometry,
                49,
            )
            .unwrap();
            assert_eq!((small.columns, small.rows), (3, 1));
            assert_eq!((medium.columns, medium.rows), (7, 4));
            assert_eq!((large.columns, large.rows), (8, 6));
            assert_eq!(large.row_height, 84.);
            assert_eq!(small.card.height, card_chrome_height(edge) + 84.);
            assert_eq!(large.card.height, card_chrome_height(edge) + 504.);
            assert_eq!(band.union(small.card).union(large.card), band);
            assert!(large.card.width > small.card.width);
            // Both endpoint rectangles have room for the outward entry/bloom offset.
            for rect in [small.card, large.card] {
                let tip = match edge {
                    Edge::Top => rect.y - 5.28,
                    Edge::Bottom => rect.y + rect.height + 5.28,
                    Edge::Left => rect.x - 5.28,
                    Edge::Right => rect.x + rect.width + 5.28,
                };
                let (start, end) = if edge.vertical() {
                    (band.x, band.x + band.width)
                } else {
                    (band.y, band.y + band.height)
                };
                assert!(tip >= start && tip <= end);
            }
        }
    }

    #[test]
    fn narrow_side_and_short_work_area_keep_only_whole_rows() {
        let work = RECT {
            left: 0,
            top: 0,
            right: 1024,
            bottom: 728,
        };
        let geometry = DockGeometry {
            bounds: work,
            work,
            monitor: work,
            dpi: 96,
            edge: Edge::Left,
            rail_limit: 612,
        };
        let anchor = Rect {
            x: 535.,
            y: 625.,
            width: 64.,
            height: 64.,
        };
        let band = geometry.band().unwrap();
        let layout = place(anchor, band, geometry, 49).unwrap();
        assert_eq!((layout.columns, layout.rows), (4, 5));
        assert_eq!(
            layout.card.height,
            card_chrome_height(geometry.edge) + 5. * 84.
        );
        assert!(layout.card.height + 84. > geometry.height_limit());
        assert_eq!(band.union(layout.card), band);
    }

    #[test]
    fn chained_morph_keeps_swept_cards_and_bridge_until_grace_starts() {
        let band = Rect {
            x: 0.,
            y: 100.,
            width: 2400.,
            height: 640.,
        };
        let anchor = Rect {
            x: 1600.,
            y: 25.,
            width: 60.,
            height: 60.,
        };
        let work = RECT {
            left: 0,
            top: 0,
            right: 2400,
            bottom: 1280,
        };
        let geometry = DockGeometry {
            bounds: work,
            work,
            monitor: work,
            dpi: 96,
            edge: Edge::Top,
            rail_limit: 95,
        };
        let layout = place(anchor, band, geometry, 3).unwrap();
        let first = place(Rect { x: 50., ..anchor }, band, geometry, 49).unwrap();
        let mid = place(Rect { x: 800., ..anchor }, band, geometry, 25).unwrap();
        let start = Instant::now();
        let mut s = Session {
            id: Uuid::nil(),
            mode: OpenMode::Hover,
            anchor,
            group_strip: anchor,
            glass: Glass {
                opening: 1,
                shown: true,
                band,
                bmp: None,
            },
            placement_pending: false,
            morph: Some(MorphBounds {
                rect: first
                    .card
                    .union(first.bridge)
                    .union(mid.card)
                    .union(mid.bridge),
                until: start + MORPH_TIME,
            }),
            layout: mid,
            edge: Edge::Top,
            grace: Grace {
                last_inside_drawer: true,
                ..Default::default()
            },
            group_token: 2,
            layout_revision: 0,
            transition: Transition {
                menu_open: false,
                generation: 2,
                closing: None,
            },
            keyboard: false,
            dragging: false,
            tile_dragging: false,
            escape_held: false,
            outside_press: false,
        };
        let update = s.view(false);
        assert!(update.continuous && update.band.is_none());
        let snapshot = s.view(true);
        assert_eq!(snapshot.band.unwrap().width, band.width);
        s.morph = s.switch_bounds(&layout, start);
        s.layout = layout;
        let point = POINT { x: 400, y: 95 };
        let end = start + MORPH_TIME;
        assert!(s
            .drop_bounds(end - Duration::from_millis(1))
            .contains(point));
        assert_eq!(s.drop_bounds(end), s.layout.card);
        assert!(s.inside(point, end - Duration::from_millis(1)));
        assert!(!s.inside(point, end));
        assert!(s.inside(POINT { x: 1600, y: 95 }, end));
        // Hovering a sibling shortcut protruding into the wide bridge must still leave the drawer,
        // while moving into the actual drawer card keeps it open.
        s.grace.sibling = true;
        assert!(!s.inside(POINT { x: 1600, y: 95 }, end));
        assert!(s.inside(POINT { x: 1600, y: 120 }, end));
        s.grace.sibling = false;
        assert!(!s.grace.expired(end, false));
        assert!(!s.grace.expired(end + Duration::from_millis(34), false));
        assert!(s.grace.expired(end + Duration::from_millis(35), false));

        // Content growth in the first group keeps its original generation.
        s.transition.generation = s.glass.opening;
        s.morph = None;
        assert!(!s.view(false).continuous);
        s.morph = s.switch_bounds(&first, end);
        s.layout = first;
        let update = s.view(false);
        assert!(update.continuous && update.band.is_none());
        assert_eq!((update.columns, update.visible_rows), (8, 6));
    }
    #[test]
    fn held_menu_rejects_close_acknowledgements_until_released() {
        let sequence = AtomicU64::new(1);
        let mut t = Transition {
            menu_open: true,
            generation: 1,
            closing: None,
        };
        assert!(!t.change(&sequence, Some(CloseCause::Leave)));
        assert!(!t.can_invalidate());
        assert!(t.change(&sequence, Some(CloseCause::Removed)));
        assert!(!t.can_hide(t.generation));
        t.menu_open = false;
        assert!(t.can_invalidate());
        assert!(!t.can_hide(1));
        assert!(t.can_hide(t.generation));
    }

    #[test]
    fn cursor_bridge_cancels_grace_and_can_reverse_a_fade() {
        let mut grace = Grace::default();
        let start = Instant::now();
        let mut at = |ms, keep| grace.expired(start + Duration::from_millis(ms), keep);
        assert!(!at(0, false));
        assert!(!at(275, true));
        assert!(!at(2100, false));
        assert!(!at(2174, false));
        assert!(at(2175, false));
        assert!(!at(2450, true));
        for (sibling, last_inside_drawer) in [(true, false), (false, true)] {
            let mut grace = Grace {
                sibling,
                last_inside_drawer,
                ..Grace::default()
            };
            assert!(!grace.expired(start, false));
            assert!(!grace.expired(start + Duration::from_millis(34), false));
            assert!(grace.expired(start + Duration::from_millis(35), false));
        }
        let sequence = AtomicU64::new(1);
        let mut t = Transition {
            menu_open: true,
            generation: 1,
            closing: None,
        };
        assert!(!t.change(&sequence, Some(CloseCause::Leave)));
        assert!(!t.can_hide(t.generation));
        t.menu_open = false;
        t.change(&sequence, Some(CloseCause::Leave));
        let first = t.generation;
        assert!(t.can_hide(first));
        t.change(&sequence, None);
        assert!(!t.can_hide(first));
        t.change(&sequence, Some(CloseCause::Leave));
        assert!(!t.can_hide(first));
        assert!(t.can_hide(t.generation));
    }
}
