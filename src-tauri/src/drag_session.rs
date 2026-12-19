use crate::{
    app::State,
    config::{Item, Result},
    group_drawer,
};
use serde::{Deserialize, Serialize};
use std::{
    sync::{atomic::Ordering, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use uuid::Uuid;
use windows::Win32::{
    Foundation::{GetLastError, SetLastError, ERROR_SUCCESS, HWND, POINT},
    Graphics::Gdi::ClientToScreen,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON},
        WindowsAndMessaging::*,
    },
};

const DOCK: &str = "dock";
const DRAWER: &str = "group-drawer";
const GHOST: &str = "drag-ghost";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Point {
    x: f64,
    y: f64,
}

#[derive(Clone, Copy, Deserialize)]
pub struct Bounds {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Bounds {
    fn contains(self, p: Point) -> bool {
        p.x >= self.left && p.x < self.right && p.y >= self.top && p.y < self.bottom
    }

    fn detached(self, p: Point, was: bool) -> bool {
        let dx = (self.left - p.x).max(p.x - self.right).max(0.);
        let dy = (self.top - p.y).max(p.y - self.bottom).max(0.);
        if was {
            dx.hypot(dy) > 24.
        } else {
            dx.hypot(dy) >= 36.
        }
    }
}

#[derive(Deserialize)]
struct Slot {
    id: Uuid,
    #[serde(rename = "groupBounds")]
    group_bounds: Option<Bounds>,
    center: Option<f64>,
    bounds: Bounds,
}

impl Slot {
    fn contains(&self, p: Point) -> bool {
        self.bounds.contains(p) || self.group_bounds.is_some_and(|bounds| bounds.contains(p))
    }
}

#[derive(Deserialize)]
pub struct Surface {
    bounds: Bounds,
    group: Option<Uuid>,
    vertical: bool,
    scale: f64,
    slots: Vec<Slot>,
}

impl Surface {
    fn group_hit(&self, p: Point, exclude: Option<Uuid>, sticky: Option<Uuid>) -> Option<Uuid> {
        if self.group.is_some() {
            return None;
        }
        let matches = |s: &Slot, stick: bool| {
            let Some(bounds) = s.group_bounds else {
                return false;
            };
            if Some(s.id) == exclude {
                return false;
            }
            let (start, end, axis, c_start, c_end, cross) = if self.vertical {
                (
                    bounds.top,
                    bounds.bottom,
                    p.y,
                    bounds.left,
                    bounds.right,
                    p.x,
                )
            } else {
                (
                    bounds.left,
                    bounds.right,
                    p.x,
                    bounds.top,
                    bounds.bottom,
                    p.y,
                )
            };
            if stick {
                cross >= c_start - 4.
                    && cross <= c_end + 4.
                    && axis >= start - 2.
                    && axis <= end + 2.
            } else {
                let inset = (end - start) * 0.14;
                bounds.contains(p) && axis >= start + inset && axis <= end - inset
            }
        };
        if let Some(id) = sticky {
            if self.slots.iter().any(|s| s.id == id && matches(s, true)) {
                return Some(id);
            }
        }
        self.slots.iter().find(|s| matches(s, false)).map(|s| s.id)
    }

    fn before(&self, p: Point) -> Option<Uuid> {
        self.slots
            .iter()
            .find(|s| {
                let r = s.bounds;
                if self.group.is_some() {
                    p.y < r.top || (p.y < r.bottom && p.x < (r.left + r.right) / 2.)
                } else if self.vertical {
                    p.y < s.center.unwrap_or((r.top + r.bottom) / 2.)
                } else {
                    p.x < s.center.unwrap_or((r.left + r.right) / 2.)
                }
            })
            .map(|s| s.id)
    }
}

#[derive(Default)]
pub struct Drags {
    active: Mutex<Option<Session>>,
    burn: Mutex<BurnState>,
    dock: Mutex<Option<Surface>>,
    drawer: Mutex<Option<Surface>>,
}

#[derive(Default)]
struct BurnState {
    burn_gen: u64,
    pending: Option<Removal>,
}

impl BurnState {
    fn advance(&mut self) -> u64 {
        self.pending = None;
        self.burn_gen += 1;
        self.burn_gen
    }

    fn current(&self, generation: u64) -> bool {
        self.burn_gen == generation
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Removal {
    token: Uuid,
    id: Uuid,
    parent: Option<Uuid>,
    point: POINT,
    generation: u64,
}

struct Session {
    token: Uuid,
    id: Uuid,
    parent: Option<Uuid>,
    shortcut: bool,
    item: Item,
    size: f64,
    source: Bounds,
    scale: f64,
    last_mode: Option<Route>,
    release_point: Option<POINT>,
    dock_preview: Option<Preview>,
    drawer_preview: Option<Preview>,
    sticky_group: Option<Uuid>,
    switched: bool,
    foreground: isize,
    released: Option<Instant>,
}

impl Session {
    fn owner(&self) -> &'static str {
        if self.parent.is_some() {
            DRAWER
        } else {
            DOCK
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Route {
    Local,
    Remove,
    Blocked,
    Move {
        group: Option<Uuid>,
        before: Option<Uuid>,
    },
}

fn route(
    detached: bool,
    shortcut: bool,
    exclude_group: Option<Uuid>,
    sticky_group: Option<Uuid>,
    destination: Option<(&Surface, Point)>,
) -> Route {
    if let Some((surface, p)) = destination {
        if shortcut {
            if let Some(group) = surface.group_hit(p, exclude_group, sticky_group) {
                return Route::Move {
                    group: Some(group),
                    before: None,
                };
            }
        }
        if surface.bounds.contains(p)
            || (surface.group.is_none() && surface.slots.iter().any(|slot| slot.contains(p)))
        {
            return if shortcut {
                Route::Move {
                    group: surface.group,
                    before: surface.before(p),
                }
            } else {
                Route::Blocked
            };
        }
    }
    if detached {
        Route::Remove
    } else {
        Route::Local
    }
}

#[derive(Clone, Copy, PartialEq, Serialize)]
struct Preview {
    point: Point,
    group: Option<Uuid>,
    before: Option<Uuid>,
}

#[derive(Clone, Copy, Serialize)]
struct Artwork<'a> {
    item: &'a Item,
    parent: Option<Uuid>,
    size: f64,
    remove: bool,
}

fn hwnd(app: &AppHandle, label: &str) -> Result<HWND> {
    Ok(HWND(
        app.get_webview_window(label)
            .ok_or("拖动窗口已关闭。")?
            .hwnd()?
            .0,
    ))
}

pub fn initialize(app: &AppHandle) -> Result<()> {
    let h = hwnd(app, GHOST)?;
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let flags = WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        SetLastError(ERROR_SUCCESS);
        if SetWindowLongPtrW(h, GWL_EXSTYLE, style | flags.0 as isize) == 0 {
            GetLastError().ok()?;
        }
        SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_HIDEWINDOW,
        )?;
    }
    Ok(())
}

#[tauri::command]
pub fn drag_surface(
    window: WebviewWindow,
    state: tauri::State<'_, Drags>,
    surface: Option<Surface>,
) {
    let slot = if window.label() == DOCK {
        &state.dock
    } else {
        &state.drawer
    };
    *slot.lock().expect("drag surface") = surface;
}

fn origin(h: HWND) -> Result<POINT> {
    let mut p = POINT::default();
    unsafe {
        ClientToScreen(h, &mut p).ok()?;
    }
    Ok(p)
}

fn local(p: POINT, origin: POINT, scale: f64) -> Point {
    Point {
        x: f64::from(p.x - origin.x) / scale,
        y: f64::from(p.y - origin.y) / scale,
    }
}

fn dock_source_route(detached: bool, group: Option<Uuid>, releasing: bool) -> Route {
    // Keep the source attached for spring-open hover until the actual drop.
    match group {
        Some(_) if releasing => Route::Move {
            group,
            before: None,
        },
        Some(_) => Route::Local,
        None if detached => Route::Remove,
        None => Route::Local,
    }
}

fn guard_drawer(route: Route, inside_envelope: bool) -> Route {
    if route == Route::Remove && inside_envelope {
        Route::Blocked
    } else {
        route
    }
}

fn sample(
    app: &AppHandle,
    state: &Drags,
    s: &mut Session,
    release: Option<(Point, Option<Uuid>)>,
) -> Result<Route> {
    let source = origin(hwnd(app, s.owner())?)?;
    let mut cursor = POINT::default();
    unsafe {
        GetCursorPos(&mut cursor)?;
    }
    // A release belongs to the captured pointer-up, even if IPC completes after the mouse moves.
    if let Some((p, _)) = release {
        cursor = POINT {
            x: source.x + (p.x * s.scale).round() as i32,
            y: source.y + (p.y * s.scale).round() as i32,
        };
    }

    let floating = s.last_mode.is_some_and(|route| route != Route::Local);
    let point = local(cursor, source, s.scale);
    let card = group_drawer::drop_card(app);
    if s.parent.is_some() && card.is_some_and(|(id, _)| Some(id) != s.parent) {
        s.switched = true;
    }
    let same_drawer = !s.switched && card.is_some_and(|(id, _)| Some(id) == s.parent);
    let mut source_group = None;
    let detached = if s.owner() == DOCK {
        let dock = state.dock.lock().expect("drag surface");
        if s.shortcut {
            // Pointer-up may precede the last frame's surface IPC.
            source_group = release
                .and_then(|(_, group)| group)
                .or_else(|| dock.as_ref()?.group_hit(point, None, None));
        }
        dock.as_ref().map_or_else(
            || s.source.detached(point, floating),
            |surface| {
                // Magnification expands the actual rail and lifts neighbors into the pointer's path.
                surface.bounds.detached(point, floating)
                    && s.source.detached(point, floating)
                    && !surface
                        .slots
                        .iter()
                        .any(|slot| slot.id != s.id && slot.contains(point))
            },
        )
    } else {
        !same_drawer || s.source.detached(point, floating)
    };
    let target_card = card.filter(|(id, _)| s.switched || Some(*id) != s.parent);
    let drawer_hwnd = hwnd(app, DRAWER)?;
    let drawer_surface = state.drawer.lock().expect("drag surface");
    let drawer_hit = if target_card.is_some() && unsafe { IsWindowVisible(drawer_hwnd) }.as_bool() {
        let origin = origin(drawer_hwnd)?;
        drawer_surface
            .as_ref()
            .filter(|t| {
                t.group == target_card.map(|(id, _)| id)
                    && t.bounds.right > t.bounds.left
                    && t.bounds.bottom > t.bounds.top
            })
            .map(|t| (t, local(cursor, origin, t.scale)))
    } else {
        None
    };
    let drawer_in_card = drawer_hit.is_some_and(|(t, p)| t.bounds.contains(p));
    let mut target_dock = false;
    let (route, preview_point) = if drawer_in_card {
        (
            route(detached, s.shortcut, None, None, drawer_hit),
            drawer_hit.map(|(_, p)| p),
        )
    } else if s.parent.is_some() {
        drop(drawer_surface);
        let dock_hwnd = hwnd(app, DOCK)?;
        let dock_surface = state.dock.lock().expect("drag surface");
        let dock_hit = if unsafe { IsWindowVisible(dock_hwnd) }.as_bool() {
            let origin = origin(dock_hwnd)?;
            dock_surface
                .as_ref()
                .filter(|t| {
                    t.group.is_none()
                        && t.bounds.right > t.bounds.left
                        && t.bounds.bottom > t.bounds.top
                })
                .map(|t| (t, local(cursor, origin, t.scale)))
        } else {
            None
        };
        let exclude = same_drawer.then_some(s.parent).flatten();
        let resolved = route(detached, s.shortcut, exclude, s.sticky_group, dock_hit);
        target_dock = matches!(resolved, Route::Move { .. });
        (resolved, dock_hit.map(|(_, p)| p))
    } else {
        (
            dock_source_route(detached, source_group, release.is_some()),
            None,
        )
    };
    // The grid can still be missing or cover only part of the swept card.
    let route = guard_drawer(
        route,
        target_card.is_some_and(|(_, rect)| rect.contains(cursor)),
    );
    if release.is_some() {
        s.release_point = Some(cursor);
        return Ok(route);
    }
    s.sticky_group = if target_dock {
        match route {
            Route::Move { group, .. } => group,
            _ => None,
        }
    } else {
        None
    };
    let next_preview = match (route, preview_point) {
        (Route::Move { group, before }, Some(point)) => Some(Preview {
            point,
            group,
            before,
        }),
        _ => None,
    };
    let (dock_preview, drawer_preview) = if target_dock {
        (next_preview, None)
    } else {
        (None, next_preview)
    };
    if dock_preview != s.dock_preview {
        app.emit_to(DOCK, "drag-preview", dock_preview)?;
        s.dock_preview = dock_preview;
    }
    let drawer_changed = match (s.drawer_preview, drawer_preview) {
        (Some(old), Some(new)) => old.group != new.group || old.before != new.before,
        _ => drawer_preview != s.drawer_preview,
    };
    if drawer_changed {
        app.emit_to(DRAWER, "drag-preview", drawer_preview)?;
        s.drawer_preview = drawer_preview;
    }
    let ghost = hwnd(app, GHOST)?;
    if route != Route::Local {
        if !floating || (s.last_mode == Some(Route::Remove)) != (route == Route::Remove) {
            app.emit_to(
                GHOST,
                "drag-artwork",
                Artwork {
                    item: &s.item,
                    parent: s.parent,
                    size: s.size,
                    remove: route == Route::Remove,
                },
            )?;
        }
        position_ghost(ghost, cursor, !floating)?;
    } else if floating {
        hide(app)?;
    }
    if floating != (route != Route::Local) {
        app.emit_to(s.owner(), "drag-detached", (s.token, route != Route::Local))?;
    }
    s.last_mode = Some(route);
    Ok(route)
}

fn position_ghost(ghost: HWND, cursor: POINT, show: bool) -> Result<()> {
    let mut r = Default::default();
    unsafe {
        GetWindowRect(ghost, &mut r)?;
        let x = cursor.x - (r.right - r.left) / 2;
        let y = cursor.y - (r.bottom - r.top) / 2;
        if show || r.left != x || r.top != y {
            SetWindowPos(
                ghost,
                Some(HWND_TOPMOST),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
        }
    }
    Ok(())
}

fn hide(app: &AppHandle) -> Result<()> {
    unsafe {
        let _ = ShowWindow(hwnd(app, GHOST)?, SW_HIDE);
    }
    Ok(())
}

fn clear_ghost(app: &AppHandle) -> Result<()> {
    hide(app)?;
    app.emit_to(GHOST, "drag-artwork", Option::<Artwork>::None)?;
    Ok(())
}

pub(crate) fn take_removal(
    app: &AppHandle,
    token: Uuid,
    id: Uuid,
    parent: Option<Uuid>,
) -> Option<Removal> {
    app.state::<Drags>()
        .burn
        .lock()
        .expect("drag burn")
        .pending
        .take_if(|r| r.token == token && r.id == id && r.parent == parent)
}

impl Removal {
    pub(crate) async fn before_dialog(self, app: &AppHandle) -> Result<()> {
        let (send, mut receive) = tauri::async_runtime::channel(1);
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let current = handle
                .state::<Drags>()
                .burn
                .lock()
                .expect("drag burn")
                .current(self.generation);
            let _ = send.try_send(if current { hide(&handle) } else { Ok(()) });
        })?;
        receive.recv().await.ok_or("拖动窗口已关闭。")?
    }

    pub(crate) fn complete(self, app: &AppHandle, removed: bool) -> Result<()> {
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let state = handle.state::<Drags>();
            let mut burn = state.burn.lock().expect("drag burn");
            if !burn.current(self.generation) {
                return;
            }
            let generation = burn.advance();
            let result = if removed {
                self.play(&handle, generation)
            } else {
                clear_ghost(&handle)
            };
            if let Err(err) = result {
                crate::app::report(&handle, err.to_string());
                if let Err(err) = clear_ghost(&handle) {
                    crate::app::report(&handle, err.to_string());
                }
            }
        })?;
        Ok(())
    }

    fn play(self, app: &AppHandle, generation: u64) -> Result<()> {
        app.emit_to(GHOST, "drag-burn", ())?;
        position_ghost(hwnd(app, GHOST)?, self.point, true)?;
        let handle = app.clone();
        std::thread::Builder::new()
            .name("drag-burn".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(460));
                let app = handle.clone();
                if let Err(err) = handle.run_on_main_thread(move || {
                    if app
                        .state::<Drags>()
                        .burn
                        .lock()
                        .expect("drag burn")
                        .current(generation)
                    {
                        if let Err(err) = clear_ghost(&app) {
                            crate::app::report(&app, err.to_string());
                        }
                    }
                }) {
                    crate::app::report(&handle, err.to_string());
                }
            })?;
        Ok(())
    }
}

fn finish(app: &AppHandle, s: Session, cancelled: bool, keep_art: bool) -> Result<()> {
    app.state::<State>()
        .interaction
        .reordering
        .store(false, Ordering::Release);
    let dock_preview = app.emit_to(DOCK, "drag-preview", Option::<Preview>::None);
    let drawer_preview = app.emit_to(DRAWER, "drag-preview", Option::<Preview>::None);
    let tracking = app.emit("drag-tracking", false);
    if !keep_art {
        clear_ghost(app)?;
    }
    if cancelled {
        app.emit_to(s.owner(), "drag-cancelled", s.token)?;
    }
    dock_preview?;
    drawer_preview?;
    tracking?;
    Ok(())
}

pub fn can_spring_open(app: &AppHandle, group: Uuid) -> bool {
    let shortcut_active = app
        .state::<Drags>()
        .active
        .lock()
        .expect("drag session")
        .as_ref()
        .is_some_and(|s| s.shortcut);
    shortcut_active && group_drawer::active(app) != Some(group)
}

pub fn cancel_owner(app: &AppHandle, label: &str) -> Result<()> {
    let Some(state) = app.try_state::<Drags>() else {
        return Ok(());
    };
    let mut active = state.active.lock().expect("drag session");
    if active.as_ref().is_some_and(|s| s.owner() == label) {
        finish(app, active.take().unwrap(), true, false)?;
    }
    let mut burn = state.burn.lock().expect("drag burn");
    if burn
        .pending
        .is_some_and(|r| (label == DRAWER) == r.parent.is_some())
    {
        burn.advance();
        clear_ghost(app)?;
    }
    Ok(())
}

// Schedule at most one UI-thread sample at a time. The compositor keeps moving the
// ghost even if the captured source WebView is occluded and its rAF is throttled.
fn start_sampler(app: AppHandle, token: Uuid) -> Result<()> {
    std::thread::Builder::new()
        .name("drag-ghost".into())
        .spawn(move || loop {
            let (send, receive) = std::sync::mpsc::sync_channel(1);
            let handle = app.clone();
            if app
                .run_on_main_thread(move || {
                    let result = tick(&handle, token);
                    let _ = send.send(result);
                })
                .is_err()
            {
                break;
            }
            match receive.recv() {
                Ok(Ok(true)) => std::thread::sleep(Duration::from_millis(12)),
                Ok(Err(e)) => {
                    crate::app::report(&app, e.to_string());
                    break;
                }
                _ => break,
            }
        })?;
    Ok(())
}

fn tick(app: &AppHandle, token: Uuid) -> Result<bool> {
    let state = app.state::<Drags>();
    let mut active = state.active.lock().expect("drag session");
    let Some(s) = active.as_mut().filter(|s| s.token == token) else {
        return Ok(false);
    };
    let now = Instant::now();
    let released = unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) >= 0 };
    if released && s.released.is_none() {
        s.released = Some(now);
    }
    if unsafe {
        GetAsyncKeyState(VK_ESCAPE.0.into()) < 0 || GetForegroundWindow().0 as isize != s.foreground
    } || app
        .state::<State>()
        .snapshot
        .read()
        .expect("configuration lock")
        .config
        .settings
        .position_locked
        || s.released
            .is_some_and(|t| !released || now.duration_since(t) > Duration::from_millis(180))
    {
        finish(app, active.take().unwrap(), true, false)?;
        return Ok(false);
    }
    // Keep the last preview in place while pointer-up is in transit from the owner.
    if !released {
        if let Err(e) = sample(app, &state, s, None) {
            finish(app, active.take().unwrap(), true, false)?;
            return Err(e);
        }
    }
    Ok(true)
}

#[derive(Deserialize)]
#[serde(tag = "phase", rename_all = "lowercase")]
pub enum Request {
    Begin {
        id: Uuid,
        parent: Option<Uuid>,
        bounds: Bounds,
        scale: f64,
        size: f64,
    },
    Drop {
        point: Point,
        group: Option<Uuid>,
    },
    Cancel,
}

#[tauri::command]
pub fn drag_session(
    app: AppHandle,
    window: WebviewWindow,
    token: Uuid,
    request: Request,
) -> std::result::Result<Route, String> {
    handle(&app, window.label(), token, request).map_err(|e| e.to_string())
}

fn handle(app: &AppHandle, owner: &str, token: Uuid, request: Request) -> Result<Route> {
    let state = app.state::<Drags>();
    let mut active = state.active.lock().expect("drag session");
    if let Request::Begin {
        id,
        parent,
        bounds,
        scale,
        size,
    } = request
    {
        let config = app.state::<State>().current();
        if config.settings.position_locked
            || config.parent(id) != parent
            || (owner == DRAWER) != parent.is_some()
        {
            return Err("拖动的项目已更改。".into());
        }
        let item = config
            .all_items()
            .find(|i| i.id() == id)
            .ok_or("拖动的项目已更改。")?
            .clone();
        if let Some(old) = active.take() {
            finish(app, old, true, false)?;
        }
        state.burn.lock().expect("drag burn").advance();
        hide(app)?;
        let s = Session {
            item,
            release_point: None,
            token,
            parent,
            id,
            scale,
            size,
            source: bounds,
            shortcut: config.shortcut(id).is_ok(),
            dock_preview: None,
            drawer_preview: None,
            sticky_group: None,
            switched: false,
            last_mode: None,
            foreground: unsafe { GetForegroundWindow() }.0 as isize,
            released: None,
        };
        app.emit("drag-tracking", true)?;
        // Preload artwork before the handoff while the window is still hidden.
        if let Err(e) = app.emit_to(
            GHOST,
            "drag-artwork",
            Artwork {
                item: &s.item,
                parent,
                size,
                remove: false,
            },
        ) {
            finish(app, s, true, false)?;
            return Err(e.into());
        }
        app.state::<State>()
            .interaction
            .reordering
            .store(true, Ordering::Release);
        *active = Some(s);
        if let Err(e) = start_sampler(app.clone(), token) {
            finish(app, active.take().unwrap(), true, false)?;
            return Err(e);
        }
        return Ok(Route::Local);
    }
    if matches!(request, Request::Cancel) {
        let mut burn = state.burn.lock().expect("drag burn");
        if burn.pending.is_some_and(|r| r.token == token) {
            burn.advance();
            clear_ghost(app)?;
        }
    }
    let Some(s) = active
        .as_mut()
        .filter(|s| s.token == token && s.owner() == owner)
    else {
        return Ok(Route::Blocked);
    };
    let result = match request {
        Request::Cancel => Ok(Route::Blocked),
        Request::Drop { point, group } => sample(app, &state, s, Some((point, group))),
        Request::Begin { .. } => unreachable!(),
    };
    let result = result.and_then(|route| {
        if route == Route::Remove {
            let mut burn = state.burn.lock().expect("drag burn");
            let point = s.release_point.expect("sampled release");
            if matches!(&s.item, Item::Group { group, .. } if !group.children.is_empty()) {
                hide(app)?;
            } else {
                position_ghost(hwnd(app, GHOST)?, point, true)?;
            }
            burn.pending = Some(Removal {
                token,
                id: s.id,
                parent: s.parent,
                point,
                generation: burn.burn_gen,
            });
        }
        Ok(route)
    });
    finish(
        app,
        active.take().unwrap(),
        result.is_err(),
        matches!(result, Ok(Route::Remove)),
    )?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: f64, top: f64, right: f64, bottom: f64) -> Bounds {
        Bounds {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn physical_cursor_resolves_drawer_rows_and_vertical_dock_slots_at_target_dpi() {
        let [a, b, c, group] = std::array::from_fn(|_| Uuid::new_v4());
        let mut surface = Surface {
            group: Some(group),
            scale: 1.5,
            vertical: false,
            bounds: rect(0., 0., 100., 100.),
            slots: vec![
                Slot {
                    id: a,
                    group_bounds: None,
                    center: None,
                    bounds: rect(0., 0., 50., 50.),
                },
                Slot {
                    id: b,
                    group_bounds: None,
                    center: None,
                    bounds: rect(50., 0., 100., 50.),
                },
                Slot {
                    id: c,
                    group_bounds: None,
                    center: None,
                    bounds: rect(0., 50., 50., 100.),
                },
            ],
        };
        let origin = POINT { x: -1500, y: -120 };
        let point = local(POINT { x: -1455, y: -90 }, origin, surface.scale);
        assert_eq!(point, Point { x: 30., y: 20. });
        for (point, before) in [
            (point, Some(b)),
            (Point { x: 0., y: 51. }, Some(c)),
            (Point { x: 30., y: 51. }, None),
        ] {
            assert_eq!(
                route(false, true, None, None, Some((&surface, point))),
                Route::Move {
                    group: Some(group),
                    before
                }
            );
        }
        assert_eq!(
            route(true, false, None, None, Some((&surface, point))),
            Route::Blocked
        );
        assert_eq!(
            route(
                true,
                true,
                None,
                None,
                Some((&surface, Point { x: 100., y: 20. }))
            ),
            Route::Remove
        );
        surface.group = None;
        surface.vertical = true;
        surface.slots.remove(1);
        assert_eq!(
            route(
                true,
                true,
                None,
                None,
                Some((&surface, Point { x: 5., y: 25. }))
            ),
            Route::Move {
                group: None,
                before: Some(c)
            }
        );
        surface.slots.clear();
        assert_eq!(
            route(true, true, None, None, Some((&surface, point))),
            Route::Move {
                group: None,
                before: None
            }
        );
    }

    #[test]
    fn drawer_drag_uses_sticky_group_hit_and_allows_returning_to_source_after_switch() {
        let [source_group, target_group, shortcut] = std::array::from_fn(|_| Uuid::new_v4());
        let dock = Surface {
            group: None,
            scale: 1.,
            vertical: false,
            bounds: rect(0., 0., 300., 60.),
            slots: vec![
                Slot {
                    id: source_group,
                    group_bounds: Some(rect(0., 0., 100., 60.)),
                    center: Some(50.),
                    bounds: rect(0., 0., 100., 60.),
                },
                Slot {
                    id: target_group,
                    group_bounds: Some(rect(100., 0., 200., 60.)),
                    center: Some(150.),
                    bounds: rect(100., 0., 200., 60.),
                },
                Slot {
                    id: shortcut,
                    group_bounds: None,
                    center: Some(250.),
                    bounds: rect(200., 0., 300., 60.),
                },
            ],
        };
        // Middle 72% (114..=186) enters target group.
        assert_eq!(
            route(
                true,
                true,
                Some(source_group),
                None,
                Some((&dock, Point { x: 115., y: 30. }))
            ),
            Route::Move {
                group: Some(target_group),
                before: None
            }
        );
        // Once locked, sticky hysteresis keeps the target across the full slot (and 2px buffer).
        assert_eq!(
            route(
                true,
                true,
                Some(source_group),
                Some(target_group),
                Some((&dock, Point { x: 102., y: 30. }))
            ),
            Route::Move {
                group: Some(target_group),
                before: None
            }
        );
        // Without sticky lock, the outer 14% edges place beside the group on the Dock rail.
        assert_eq!(
            route(
                true,
                true,
                Some(source_group),
                None,
                Some((&dock, Point { x: 105., y: 30. }))
            ),
            Route::Move {
                group: None,
                before: Some(target_group)
            }
        );
        // While still showing source group's drawer, hovering its own Dock icon places on Dock.
        assert_eq!(
            route(
                true,
                true,
                Some(source_group),
                None,
                Some((&dock, Point { x: 50., y: 30. }))
            ),
            Route::Move {
                group: None,
                before: Some(target_group)
            }
        );
        // After switching to another drawer (exclude = None), hovering back over source_group hits it again.
        assert_eq!(
            route(
                true,
                true,
                None,
                None,
                Some((&dock, Point { x: 50., y: 30. }))
            ),
            Route::Move {
                group: Some(source_group),
                before: None
            }
        );
    }

    #[test]
    fn lifted_group_beyond_rail_wins_without_moving_reorder_slots() {
        let group = Uuid::new_v4();
        let mut dock = Surface {
            group: None,
            scale: 1.,
            vertical: false,
            bounds: rect(0., 0., 100., 50.),
            slots: vec![Slot {
                id: group,
                center: Some(75.),
                bounds: rect(50., 0., 100., 50.),
                group_bounds: Some(rect(100., 100., 200., 200.)),
            }],
        };
        for vertical in [false, true] {
            dock.vertical = vertical;
            let p = Point { x: 150., y: 150. };
            let hit = dock.group_hit(p, None, None);
            assert!(dock.bounds.detached(p, false));
            assert_eq!(dock_source_route(true, hit, false), Route::Local);
            let expected = Route::Move {
                group: Some(group),
                before: None,
            };
            assert_eq!(dock_source_route(true, hit, true), expected);
            assert_eq!(route(true, true, None, None, Some((&dock, p))), expected);
            assert_eq!(dock.before(Point { x: 76., y: 76. }), None);
            let rim = Point { x: 105., y: 105. };
            assert_eq!(
                route(true, true, None, None, Some((&dock, rim))),
                Route::Move {
                    group: None,
                    before: None
                }
            );
        }
    }

    #[test]
    fn unsettled_drawer_blocks_only_destructive_routes_inside_swept_bounds() {
        assert_eq!(guard_drawer(Route::Remove, true), Route::Blocked);
        assert_eq!(guard_drawer(Route::Remove, false), Route::Remove);
        let valid = Route::Move {
            group: Some(Uuid::new_v4()),
            before: None,
        };
        assert_eq!(guard_drawer(valid, true), valid);
    }

    #[test]
    fn burn_generation_preempts_stale_timers_and_pending_removals() {
        let mut burn = BurnState::default();
        let first = burn.advance();
        assert!(burn.current(first));
        let token = Uuid::new_v4();
        let id = Uuid::new_v4();
        burn.pending = Some(Removal {
            token,
            id,
            parent: None,
            point: POINT { x: 10, y: 20 },
            generation: first,
        });
        let second = burn.advance();
        assert!(!burn.current(first));
        assert!(burn.current(second));
        assert!(burn.pending.is_none());
    }

    #[test]
    fn detach_has_hysteresis_on_all_edges_and_reattaches_to_the_source() {
        let source = rect(0., 0., 100., 100.);
        for (dx, dy) in [(1., 0.), (-1., 0.), (0., 1.), (0., -1.)] {
            let mut detached = false;
            for (d, expected) in [
                (35., Route::Local),
                (36., Route::Remove),
                (25., Route::Remove),
                (24., Route::Local),
            ] {
                let point = Point {
                    x: 50. + dx * (50. + d),
                    y: 50. + dy * (50. + d),
                };
                detached = source.detached(point, detached);
                assert_eq!(route(detached, true, None, None, None), expected);
            }
        }
    }
}
