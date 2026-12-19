use super::{
    fullscreen::{self, Foreground},
    positioning::{self, Layer, Placement},
};
use crate::{
    app::{Interaction, State},
    config::{Result, Settings, ZOrder},
};
use std::{
    sync::{atomic::Ordering, Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON},
        WindowsAndMessaging::{
            GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowRect, WindowFromPoint, GA_ROOT,
        },
    },
};

const UNSUPPRESS_DELAY: Duration = Duration::from_millis(220);
const TASKBAR_CLICK_COOLDOWN: Duration = Duration::from_millis(600);
const COVERAGE_INTERVAL: Duration = Duration::from_millis(128);

struct Coverage {
    sampled: Instant,
    foreground: isize,
    dock: RECT,
    covered: bool,
    top: Option<(isize, RECT)>,
}

impl Coverage {
    fn current(&self, now: Instant, foreground: HWND, dock: RECT) -> bool {
        now.duration_since(self.sampled) < COVERAGE_INTERVAL
            && self.foreground == foreground.0 as isize
            && self.dock == dock
    }

    fn sample(now: Instant, foreground: HWND, hwnd: HWND, dock: RECT) -> Result<Self> {
        let apps = fullscreen::visible_apps(hwnd)?;
        Ok(Self {
            sampled: now,
            foreground: foreground.0 as isize,
            dock,
            covered: apps
                .iter()
                .any(|&(_, bounds)| positioning::intersects(bounds, dock)),
            top: fullscreen::top_app(&apps, dock)
                .map(|(window, bounds)| (window.0 as isize, bounds)),
        })
    }
}

#[derive(Default)]
struct TaskbarClick {
    last_pressed: Option<Instant>,
}

impl TaskbarClick {
    fn update(&mut self, now: Instant, pressed_on_taskbar: bool) -> bool {
        if pressed_on_taskbar {
            self.last_pressed = Some(now);
        }
        self.last_pressed
            .is_some_and(|pressed| now.duration_since(pressed) < TASKBAR_CLICK_COOLDOWN)
    }
}

fn clicking_taskbar(cursor: POINT) -> bool {
    let pressed = [VK_LBUTTON, VK_RBUTTON]
        .into_iter()
        .any(|button| unsafe { GetAsyncKeyState(i32::from(button.0)) } < 0);
    pressed
        && unsafe {
            let root = GetAncestor(WindowFromPoint(cursor), GA_ROOT);
            fullscreen::taskbar(&fullscreen::window_class(root))
        }
}

#[derive(Default)]
struct Unsuppress {
    suppressed_by: Option<isize>,
    clear: Option<(isize, Instant)>,
}

impl Unsuppress {
    fn update(
        &mut self,
        now: Instant,
        kind: Foreground,
        target: HWND,
        covered: bool,
        suppressed: bool,
    ) -> bool {
        let target = target.0 as isize;
        if suppressed {
            self.suppressed_by = Some(target);
            self.clear = None;
        } else if !covered || matches!(kind, Foreground::Desktop | Foreground::Dock) {
            *self = Self::default();
        } else if matches!(kind, Foreground::Transition) {
            self.clear = None;
        } else if let Some(previous) = self.suppressed_by {
            let (window, since) = *self.clear.get_or_insert((target, now));
            if target == previous
                || (window == target && now.duration_since(since) >= UNSUPPRESS_DELAY)
            {
                *self = Self::default();
            } else if window != target {
                self.clear = Some((target, now));
            }
        }
        self.suppressed_by.is_some()
    }
}

#[derive(Default)]
struct AutoHide {
    shown: bool,
    pending: Option<Instant>,
}

struct Input {
    fullscreen: bool,
    layer: Layer,
    interacting: bool,
    in_edge: bool,
    in_dock: bool,
    edge_blocked: bool,
}

impl AutoHide {
    fn visible(&mut self, now: Instant, settings: &Settings, input: Input) -> bool {
        if !settings.auto_hide {
            self.shown = true;
            self.pending = None;
        } else if input.fullscreen || input.layer != Layer::Topmost {
            self.shown = false;
            self.pending = None;
        } else if input.interacting {
            self.shown = true;
            self.pending = None;
        } else if input.edge_blocked {
            self.shown = false;
            self.pending = None;
        } else if if self.shown {
            input.in_dock
        } else {
            !input.in_edge
        } {
            self.pending = None;
        } else {
            let delay = if self.shown {
                settings.leave_debounce
            } else {
                settings.trigger_delay
            };
            let since = *self.pending.get_or_insert(now);
            if now.duration_since(since) >= Duration::from_millis(u64::from(delay)) {
                self.shown = !self.shown;
                self.pending = None;
            }
        }
        self.shown
    }
}

struct Controller {
    monitors: Vec<positioning::Monitor>,
    refresh: Instant,
    auto_hide: AutoHide,
    fullscreen: Unsuppress,
    coverage: Option<Coverage>,
    taskbar_click: TaskbarClick,
    drag_escape: bool,
    promoted: bool,
    applied: Option<Placement>,
    reveal_until: Option<Instant>,
}

fn placement_paused(interaction: &Interaction, applied: &mut Option<Placement>) -> bool {
    if interaction.menu.load(Ordering::Acquire) || interaction.moving.load(Ordering::Acquire) {
        return true;
    }
    if interaction.position_dirty.swap(false, Ordering::Relaxed) {
        *applied = None;
    }
    false
}

impl Controller {
    fn tick(&mut self, app: &AppHandle) -> Result<bool> {
        let Some(dock) = app.get_webview_window("dock") else {
            return Ok(false);
        };
        let state = app.state::<State>();
        if placement_paused(&state.interaction, &mut self.applied) {
            return Ok(true);
        }
        let hwnd = HWND(dock.hwnd()?.0);
        let now = Instant::now();
        if now >= self.refresh {
            self.monitors = positioning::monitors()?;
            self.refresh = now + Duration::from_millis(750);
        }
        let snapshot = state.snapshot.read().expect("configuration lock");
        let config = &snapshot.config;
        let settings = &config.settings;
        let Some(monitor) =
            positioning::monitor_for_layout(settings, &config.items, &self.monitors)
        else {
            crate::group_drawer::update_dock(app, None)?;
            return Ok(true);
        };
        let layout = positioning::layout(settings, &config.items, monitor);
        let mut cursor = POINT::default();
        unsafe { GetCursorPos(&mut cursor)? };
        let taskbar_click = self.taskbar_click.update(now, clicking_taskbar(cursor));
        let foreground = unsafe { GetForegroundWindow() };
        let kind = fullscreen::classify(foreground, hwnd);
        let persistent_smart = !settings.auto_hide && settings.z_order == ZOrder::SmartAvoid;
        let dock_on_monitor = positioning::intersection(layout.visible, monitor.bounds);
        if settings.z_order == ZOrder::SmartAvoid || settings.fullscreen_suppress {
            if self
                .coverage
                .as_ref()
                .is_none_or(|c| !c.current(now, foreground, dock_on_monitor))
            {
                self.coverage = Some(Coverage::sample(now, foreground, hwnd, dock_on_monitor)?);
            }
        } else {
            self.coverage = None;
        }
        let local_app = self
            .coverage
            .as_ref()
            .and_then(|c| c.top)
            .map(|(window, bounds)| (HWND(window as *mut _), bounds));
        let suppressed = settings.fullscreen_suppress
            && local_app.is_some_and(|(window, bounds)| {
                fullscreen::suppressed(window, bounds, monitor.bounds)
            });
        let fullscreen = if settings.auto_hide {
            let (target, local_kind) = local_app
                .map(|(window, bounds)| (window, Foreground::App(bounds)))
                .unwrap_or((foreground, kind));
            self.fullscreen.update(
                now,
                local_kind,
                target,
                settings.fullscreen_suppress && local_app.is_some(),
                suppressed,
            )
        } else {
            self.fullscreen = Unsuppress::default();
            suppressed
        };
        let mut dock_covered = self.coverage.as_ref().is_some_and(|c| c.covered);
        if persistent_smart && !dock_covered {
            if let Some(window) = app.get_webview_window("settings") {
                if let Foreground::App(bounds) = fullscreen::classify(HWND(window.hwnd()?.0), hwnd)
                {
                    dock_covered = positioning::intersects(bounds, dock_on_monitor);
                }
            }
        }
        if state.reveal.swap(false, Ordering::Relaxed) {
            self.reveal_until = Some(now + Duration::from_millis(1500));
        }
        let reveal = self.reveal_until.is_some_and(|until| now < until);
        let (drawer_open, in_drawer) = crate::group_drawer::track_cursor(
            app,
            cursor,
            now,
            state.interaction.dropping.load(Ordering::Relaxed)
                || state.interaction.reordering.load(Ordering::Relaxed),
            &snapshot,
        )?;
        let mut layer = Layer::for_dock(settings, kind, dock_covered, fullscreen);
        if settings.auto_hide && settings.z_order != ZOrder::AlwaysOnTop {
            let drawer = if drawer_open && settings.z_order == ZOrder::DesktopOnly {
                app.get_webview_window("group-drawer")
                    .map(|w| w.hwnd())
                    .transpose()?
                    .map(|h| HWND(h.0))
            } else {
                None
            };
            layer = activation_layer(layer, foreground, unsafe { GetForegroundWindow() }, drawer);
        }
        let escape = state.interaction.reordering.load(Ordering::Acquire)
            && unsafe { GetAsyncKeyState(VK_ESCAPE.0.into()) < 0 };
        if escape && !self.drag_escape {
            dock.emit("cancel-dock-drag", ())?;
        }
        self.drag_escape = escape;
        let active = state.interaction.active();
        let focusable = settings.z_order != ZOrder::DesktopOnly && layer != Layer::Bottom;
        let hover_left = {
            let mut hit_test = state.dock_hit.lock().expect("Dock hit test");
            hit_test.resting_bounds = layout.visible;
            let left = hit_test.refresh(hwnd, cursor, active, in_drawer)?;
            layer = hover_layer(
                settings,
                layer,
                fullscreen,
                &mut self.promoted,
                active || drawer_open,
                || hit_test.genuine_hover(hwnd, cursor),
            );
            left
        };
        if hover_left {
            dock.emit("dock-hover-leave", ())?;
        }
        let interacting = active || reveal || drawer_open;
        let visible = self.auto_hide.visible(
            now,
            settings,
            Input {
                fullscreen,
                layer,
                interacting,
                in_edge: positioning::contains(layout.hot_zone, cursor),
                in_dock: positioning::contains(layout.hover_zone, cursor),
                edge_blocked: taskbar_click,
            },
        );
        let next = Placement {
            bounds: layout.bounds,
            visible,
            layer,
            focusable,
        };
        if drawer_open {
            let mut actual = Default::default();
            unsafe {
                GetWindowRect(hwnd, &mut actual)?;
            }
            if actual != next.bounds {
                crate::group_drawer::update_dock(app, None)?;
                self.applied = None;
            }
        }
        next.apply(hwnd, self.applied)?;
        crate::group_drawer::update_dock(
            app,
            (visible && !fullscreen).then(|| crate::group_drawer::DockGeometry {
                bounds: layout.bounds,
                monitor: monitor.bounds,
                work: monitor.work,
                dpi: monitor.dpi,
                edge: settings.edge,
                rail_limit: positioning::drawer_rail_limit(layout, settings, monitor.dpi),
            }),
        )?;
        self.applied = Some(next);
        Ok(true)
    }
}

fn hover_layer(
    settings: &Settings,
    base: Layer,
    fullscreen: bool,
    promoted: &mut bool,
    interacting: bool,
    hovered: impl FnOnce() -> bool,
) -> Layer {
    // Interactions can extend a genuine hover, never initiate one.
    *promoted = !settings.auto_hide
        && settings.z_order == ZOrder::SmartAvoid
        && !fullscreen
        && base == Layer::Bottom
        && ((*promoted && interacting) || hovered());
    if *promoted {
        Layer::Topmost
    } else {
        base
    }
}

fn activation_layer(
    layer: Layer,
    sampled: HWND,
    current: HWND,
    active_drawer: Option<HWND>,
) -> Layer {
    if active_drawer == Some(current) {
        Layer::Topmost
    } else if sampled != current {
        Layer::Normal
    } else {
        layer
    }
}

pub fn start(app: AppHandle) -> Result<()> {
    let mut controller = Controller {
        monitors: positioning::monitors()?,
        refresh: Instant::now() + Duration::from_millis(750),
        auto_hide: AutoHide::default(),
        fullscreen: Unsuppress::default(),
        coverage: None,
        taskbar_click: TaskbarClick::default(),
        drag_escape: false,
        promoted: false,
        applied: None,
        reveal_until: None,
    };
    if !controller.tick(&app)? {
        return Ok(());
    }
    let controller = Arc::new(Mutex::new(controller));
    std::thread::Builder::new()
        .name("dock-window".into())
        .spawn(move || {
            let mut previous_error = None;
            loop {
                let (controller, handle) = (controller.clone(), app.clone());
                let (send, receive) = std::sync::mpsc::sync_channel(1);
                if app
                    .run_on_main_thread(move || {
                        let result = controller
                            .lock()
                            .expect("window controller lock")
                            .tick(&handle);
                        let _ = send.send(result);
                    })
                    .is_err()
                {
                    break;
                }
                match receive.recv() {
                    Ok(Ok(true)) => previous_error = None,
                    Ok(Err(err)) => {
                        let message = err.to_string();
                        if previous_error.as_ref() != Some(&message) {
                            crate::app::report(&app, format!("Dock 窗口：{message}"));
                            previous_error = Some(message);
                        }
                    }
                    Ok(Ok(false)) | Err(_) => break,
                }
                std::thread::sleep(Duration::from_millis(32));
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_defers_placement_and_preserves_pending_refresh() {
        let interaction = Interaction::default();
        let mut applied = Some(Placement {
            bounds: RECT::default(),
            visible: true,
            layer: Layer::Bottom,
            focusable: false,
        });
        interaction.menu.store(true, Ordering::Relaxed);
        interaction.position_dirty.store(true, Ordering::Relaxed);
        assert!(placement_paused(&interaction, &mut applied));
        assert!(applied.is_some());
        assert!(interaction.position_dirty.load(Ordering::Relaxed));
        interaction.menu.store(false, Ordering::Release);
        assert!(!placement_paused(&interaction, &mut applied));
        assert!(applied.is_none());
        assert!(!interaction.position_dirty.load(Ordering::Relaxed));
    }

    #[test]
    fn covered_dock_promotes_only_from_genuine_smart_hover() {
        let mut promoted = false;
        let mut sample = |z_order, fullscreen, hovered, interacting| {
            let settings = Settings {
                auto_hide: false,
                z_order,
                ..Settings::default()
            };
            let base = Layer::for_dock(
                &settings,
                Foreground::App(RECT::default()),
                true,
                fullscreen,
            );
            hover_layer(
                &settings,
                base,
                fullscreen,
                &mut promoted,
                interacting,
                || hovered,
            )
        };
        let smart = ZOrder::SmartAvoid;
        assert_eq!(sample(smart, false, false, false), Layer::Bottom);
        assert_eq!(sample(smart, false, false, true), Layer::Bottom);
        assert_eq!(sample(smart, false, true, false), Layer::Topmost);
        assert_eq!(sample(smart, false, false, true), Layer::Topmost);
        assert_eq!(sample(smart, false, false, false), Layer::Bottom);
        assert_eq!(sample(smart, false, true, false), Layer::Topmost);
        assert_eq!(sample(smart, true, true, true), Layer::Bottom);
        assert_eq!(sample(smart, false, false, true), Layer::Bottom);
        assert_eq!(
            sample(ZOrder::DesktopOnly, false, true, false),
            Layer::Bottom
        );
    }

    #[test]
    fn coverage_expires_on_time_focus_or_dock_move() {
        let start = Instant::now();
        let dock = RECT::default();
        let window = HWND(1 as *mut _);
        let cached = Coverage {
            sampled: start,
            foreground: 1,
            dock,
            covered: false,
            top: None,
        };
        assert!(cached.current(start + Duration::from_millis(96), window, dock));
        assert!(!cached.current(start + COVERAGE_INTERVAL, window, dock));
        assert!(!cached.current(start, HWND::default(), dock));
        assert!(!cached.current(start, window, RECT { left: 1, ..dock }));
    }

    #[test]
    fn desktop_only_activation_keeps_only_the_live_drawer_and_yields_to_fullscreen() {
        let settings = Settings {
            auto_hide: true,
            z_order: ZOrder::DesktopOnly,
            ..Settings::default()
        };
        let drawer = HWND(1 as *mut _);
        let other = HWND(2 as *mut _);
        let base = Layer::for_dock(&settings, Foreground::App(RECT::default()), false, false);
        assert_eq!(activation_layer(base, drawer, drawer, None), Layer::Normal);
        assert_eq!(
            activation_layer(base, other, other, Some(drawer)),
            Layer::Normal
        );
        assert_eq!(
            activation_layer(Layer::Topmost, drawer, other, Some(drawer)),
            Layer::Normal
        );
        let mut hide = AutoHide::default();
        for sampled in [drawer, other] {
            let layer = activation_layer(base, sampled, drawer, Some(drawer));
            for fullscreen in [false, true] {
                assert_eq!(
                    hide.visible(
                        Instant::now(),
                        &settings,
                        Input {
                            fullscreen,
                            layer,
                            interacting: true,
                            in_edge: false,
                            in_dock: false,
                            edge_blocked: false,
                        }
                    ),
                    !fullscreen
                );
            }
        }
    }

    #[test]
    fn fullscreen_unsuppression_waits_220_ms_between_apps_when_coverage_remains() {
        let mut state = Unsuppress::default();
        let start = Instant::now();
        let app = Foreground::App(Default::default());
        let mut sample = |ms, kind, window, suppressed| {
            state.update(
                start + Duration::from_millis(ms),
                kind,
                HWND(window as *mut _),
                true,
                suppressed,
            )
        };
        assert!(sample(0, app, 1, true));
        assert!(sample(20, app, 2, false));
        assert!(sample(239, app, 2, false));
        assert!(sample(240, Foreground::Transition, 2, false));
        assert!(sample(250, app, 2, false));
        assert!(sample(469, app, 2, false));
        assert!(!sample(470, app, 2, false));
        assert!(sample(480, app, 1, true));
        assert!(!sample(490, app, 1, false));
    }

    #[test]
    fn persistent_dock_stays_visible_as_coverage_and_foreground_change() {
        let now = Instant::now();
        let app = Foreground::App(Default::default());
        for (z_order, uncovered_layer) in [
            (ZOrder::SmartAvoid, Layer::Topmost),
            (ZOrder::DesktopOnly, Layer::Bottom),
        ] {
            let settings = Settings {
                auto_hide: false,
                z_order,
                ..Settings::default()
            };
            let mut auto_hide = AutoHide::default();
            let mut input = Input {
                fullscreen: false,
                layer: Layer::Bottom,
                interacting: false,
                in_edge: false,
                in_dock: false,
                edge_blocked: true,
            };
            for (foreground, covered, expected_layer) in [
                (app, true, Layer::Bottom),
                (Foreground::Transition, true, Layer::Bottom),
                (Foreground::Desktop, true, Layer::Bottom),
                (Foreground::Dock, true, Layer::Bottom),
                (Foreground::Transition, false, uncovered_layer),
                (Foreground::Desktop, false, uncovered_layer),
                (app, false, uncovered_layer),
            ] {
                input.layer = Layer::for_dock(&settings, foreground, covered, false);
                assert_eq!(input.layer, expected_layer);
                assert!(auto_hide.visible(now, &settings, Input { ..input }));
            }
            input.fullscreen = true;
            input.layer = Layer::for_dock(&settings, app, false, true);
            assert_eq!(input.layer, Layer::Bottom);
            assert!(auto_hide.visible(now, &settings, Input { ..input }));
            input.fullscreen = false;
            assert!(auto_hide.visible(now, &settings, input));
        }
    }

    #[test]
    fn fullscreen_layers_always_on_top_resident_dock_below_the_game() {
        let settings = Settings::default();
        let foreground = Foreground::App(Default::default());
        assert_eq!(
            Layer::for_dock(&settings, foreground, false, true),
            Layer::Bottom
        );
        assert_eq!(
            Layer::for_dock(&settings, foreground, false, false),
            Layer::Topmost
        );
    }

    #[test]
    fn desktop_or_no_cover_clears_fullscreen_suppression_on_the_same_tick() {
        let now = Instant::now();
        let hwnd = HWND(1 as *mut _);
        let app = Foreground::App(Default::default());
        let settings = Settings {
            auto_hide: false,
            ..Settings::default()
        };
        for (foreground, covered) in [
            (Foreground::Desktop, true),
            (Foreground::Transition, false),
            (app, false),
        ] {
            let mut state = Unsuppress::default();
            let mut auto_hide = AutoHide::default();
            assert!(state.update(now, app, hwnd, true, true));
            let fullscreen = state.update(now, foreground, hwnd, covered, false);
            assert!(auto_hide.visible(
                now,
                &settings,
                Input {
                    fullscreen,
                    layer: Layer::for_dock(&settings, foreground, covered, fullscreen),
                    interacting: false,
                    in_edge: false,
                    in_dock: false,
                    edge_blocked: true,
                },
            ));
        }
    }

    #[test]
    fn taskbar_click_cancels_edge_timer_and_restarts_it_after_cooldown() {
        let mut click = TaskbarClick::default();
        let mut machine = AutoHide::default();
        let settings = Settings {
            auto_hide: true,
            ..Settings::default()
        };
        let start = Instant::now();
        let mut sample = |ms, pressed_on_taskbar| {
            let now = start + Duration::from_millis(ms);
            machine.visible(
                now,
                &settings,
                Input {
                    fullscreen: false,
                    layer: Layer::Topmost,
                    interacting: false,
                    in_edge: true,
                    in_dock: true,
                    edge_blocked: click.update(now, pressed_on_taskbar),
                },
            )
        };
        assert!(!sample(0, false));
        assert!(!sample(180, true));
        assert!(!sample(900, true)); // A held button refreshes the cooldown.
        assert!(!sample(1499, false));
        assert!(!sample(1500, false));
        assert!(!sample(1679, false));
        assert!(sample(1680, false));
        assert!(!sample(1681, true));
    }

    #[test]
    fn honors_delays_and_prioritizes_fullscreen_over_interaction() {
        let mut machine = AutoHide::default();
        let settings = Settings {
            auto_hide: true,
            ..Settings::default()
        };
        let start = Instant::now();
        let mut input = Input {
            fullscreen: false,
            layer: Layer::Topmost,
            interacting: false,
            in_edge: true,
            in_dock: true,
            edge_blocked: false,
        };
        assert!(!machine.visible(start, &settings, Input { ..input }));
        assert!(machine.visible(
            start + Duration::from_millis(180),
            &settings,
            Input { ..input }
        ));
        input.in_edge = false;
        input.in_dock = false;
        assert!(machine.visible(
            start + Duration::from_millis(200),
            &settings,
            Input { ..input }
        ));
        assert!(!machine.visible(
            start + Duration::from_millis(620),
            &settings,
            Input { ..input }
        ));
        input.interacting = true;
        assert!(machine.visible(
            start + Duration::from_millis(621),
            &settings,
            Input { ..input }
        ));
        input.layer = Layer::Normal;
        assert!(!machine.visible(
            start + Duration::from_millis(622),
            &settings,
            Input { ..input }
        ));
        input.layer = Layer::Topmost;
        input.fullscreen = true;
        assert!(!machine.visible(start + Duration::from_millis(623), &settings, input));
    }
}
