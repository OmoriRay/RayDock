use super::fullscreen::Foreground;
use crate::config::{
    Edge, Item, PositionAnchor, Result, ScreenPosition, Settings, ShelfShape, ZOrder,
};
use serde::Serialize;
use windows::Win32::{
    Foundation::{GetLastError, SetLastError, ERROR_SUCCESS, HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
    UI::{
        HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, VK_LBUTTON},
        WindowsAndMessaging::{
            GetCursorPos, GetWindowLongPtrW, GetWindowRect, SendMessageW, SetWindowLongPtrW,
            SetWindowPos, GWL_EXSTYLE, HTCAPTION, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST,
            MONITORINFOF_PRIMARY, SET_WINDOW_POS_FLAGS, SWP_FRAMECHANGED, SWP_HIDEWINDOW,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
            SWP_SHOWWINDOW, WM_NCLBUTTONDOWN, WS_EX_NOACTIVATE,
        },
    },
};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    pub id: String,
    pub primary: bool,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
    #[serde(skip)]
    pub bounds: RECT,
    #[serde(skip)]
    pub(crate) work: RECT,
}

unsafe extern "system" fn enum_monitor(
    handle: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> windows::core::BOOL {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of_val(&info) as u32;
    let monitors = &mut *(data.0 as *mut Vec<Monitor>);
    let (mut dpi, mut dpi_y) = (96, 96);
    if !GetMonitorInfoW(handle, &mut info.monitorInfo).as_bool() {
        return false.into();
    }
    if GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y).is_err() {
        return false.into();
    }
    let bounds = info.monitorInfo.rcMonitor;
    let end = info
        .szDevice
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.szDevice.len());
    monitors.push(Monitor {
        id: String::from_utf16_lossy(&info.szDevice[..end]),
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        width: bounds.right - bounds.left,
        height: bounds.bottom - bounds.top,
        dpi,
        bounds,
        work: info.monitorInfo.rcWork,
    });
    true.into()
}

pub fn monitors() -> Result<Vec<Monitor>> {
    let mut monitors = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor),
            LPARAM(&mut monitors as *mut _ as isize),
        )
    }
    .ok()
    .map_err(|_| "无法获取 Windows 的显示器列表或 DPI。")?;
    monitors.sort_by(|a: &Monitor, b| b.primary.cmp(&a.primary).then(a.id.cmp(&b.id)));
    Ok(monitors)
}

pub fn select<'a>(monitors: &'a [Monitor], id: Option<&str>) -> Option<&'a Monitor> {
    id.and_then(|id| monitors.iter().find(|monitor| monitor.id == id))
        .or_else(|| monitors.first())
}

#[derive(Clone, Copy)]
pub struct Layout {
    pub bounds: RECT,
    pub visible: RECT,
    pub hot_zone: RECT,
    pub hover_zone: RECT,
}

pub fn drag_window(hwnd: HWND, settings: &Settings) -> Result<Option<ScreenPosition>> {
    let (mut cursor, mut before, mut after) = (POINT::default(), RECT::default(), RECT::default());
    unsafe {
        if GetAsyncKeyState(i32::from(VK_LBUTTON.0)) >= 0 {
            return Ok(None);
        }
        GetCursorPos(&mut cursor)?;
        GetWindowRect(hwnd, &mut before)?;
        ReleaseCapture()?;
        let mouse = u32::from(cursor.x as u16) | (u32::from(cursor.y as u16) << 16);
        // The native move loop returns when the button is released or the drag is cancelled.
        SendMessageW(
            hwnd,
            WM_NCLBUTTONDOWN,
            Some(WPARAM(HTCAPTION as usize)),
            Some(LPARAM(mouse as isize)),
        );
        GetWindowRect(hwnd, &mut after)?;
    }
    Ok((before.left != after.left || before.top != after.top)
        .then(|| rail_anchor(after, settings, unsafe { GetDpiForWindow(hwnd) })))
}

pub fn monitor_for_layout<'a>(
    settings: &Settings,
    items: &[Item],
    monitors: &'a [Monitor],
) -> Option<&'a Monitor> {
    settings
        .custom_pos
        .and_then(|pos| {
            let (mut x, mut y) = (pos.x, pos.y);
            if pos.anchor == PositionAnchor::Rail {
                match settings.edge {
                    Edge::Bottom => y = y.saturating_sub(1),
                    Edge::Right => x = x.saturating_sub(1),
                    Edge::Top | Edge::Left => {}
                }
            }
            monitors
                .iter()
                .find(|monitor| contains(monitor.bounds, POINT { x, y }))
                .or_else(|| {
                    monitors.iter().find(|monitor| {
                        let geometry = geometry(settings, items, monitor);
                        custom_bounds(settings, geometry, monitor).is_some()
                    })
                })
        })
        .or_else(|| select(monitors, settings.monitor.as_deref()))
}

pub fn migrate_position(settings: &mut Settings, items: &[Item], monitors: &[Monitor]) -> bool {
    let Some(pos) = settings
        .custom_pos
        .filter(|pos| pos.anchor == PositionAnchor::Window)
    else {
        return false;
    };
    let Some(monitor) = monitor_for_layout(settings, items, monitors) else {
        return false;
    };
    let geometry = geometry(settings, items, monitor);
    let bounds = window_bounds(pos.x, pos.y, geometry);
    settings.custom_pos = Some(rail_anchor(bounds, settings, monitor.dpi));
    true
}

fn px(dip: f64, dpi: u32) -> i32 {
    (dip * f64::from(dpi) / 96.0).ceil() as i32
}

fn outer_padding(settings: &Settings) -> f64 {
    if legacy_window_position(settings) {
        return (f64::from(settings.icon_size) * 0.68).ceil() + 12.0;
    }
    // Match Dock.tsx. Keep worst-case outward icon growth in the fixed padding.
    match settings.edge {
        Edge::Bottom => 100.0 + (f64::from(settings.icon_size) * 0.425).ceil(),
        _ => 104.0,
    }
}

fn legacy_window_position(settings: &Settings) -> bool {
    settings
        .custom_pos
        .is_some_and(|pos| pos.anchor == PositionAnchor::Window)
}

#[derive(Clone, Copy)]
struct Geometry {
    width: i32,
    height: i32,
    rail: i32,
    main_padding: i32,
}

fn geometry(settings: &Settings, items: &[Item], monitor: &Monitor) -> Geometry {
    let icon = f64::from(settings.icon_size);
    let outer_padding = outer_padding(settings);
    let legacy = legacy_window_position(settings);
    let main_padding = if legacy {
        outer_padding.max(40.0)
    } else {
        120.0
    };
    let edge = settings.edge;
    let (growth, lift) = if settings.magnification_enabled {
        (
            icon * (settings.magnification_scale - 1.0),
            f64::from(settings.magnification_lift),
        )
    } else {
        (0.0, 0.0)
    };
    // Legacy geometry preserves the rail's original screen position during migration.
    let inner_padding = (growth / 2.0).ceil()
        + if legacy { lift } else { lift.max(growth / 2.0) }
        + match edge {
            Edge::Left | Edge::Right => 132.0,
            _ if legacy => 52.0,
            Edge::Top => 112.0,
            Edge::Bottom => 88.0,
        };
    let inner_padding = if legacy {
        outer_padding.max(inner_padding)
    } else {
        inner_padding
    };
    let shortcuts = if items.is_empty() {
        1
    } else {
        items
            .iter()
            .filter(|item| !matches!(item, Item::Separator { .. }))
            .count()
    };
    let rail = if items.is_empty() {
        icon
    } else {
        let cells = items
            .iter()
            .map(|item| match item {
                Item::Separator { .. } => 16.0,
                _ => icon,
            })
            .sum::<f64>();
        cells + f64::from(settings.gap) * (items.len() - 1) as f64
    };
    // The cosine wave has area equal to its range in icon pitches. Sampling it at
    // least one pitch apart can add at most one peak (each side is monotonic).
    let wave_growth = growth * (settings.magnification_range + 1.0).min(shortcuts as f64);
    let (work_width, work_height) = (
        monitor.work.right - monitor.work.left,
        monitor.work.bottom - monitor.work.top,
    );
    let (max_length, max_depth) = if edge.vertical() {
        (work_height, work_width)
    } else {
        (work_width, work_height)
    };
    let length = px(rail + wave_growth + 2.0 * main_padding, monitor.dpi);
    // Keep the rail center on the same pixel as the headroom changes.
    let length = if legacy {
        length.min(max_length)
    } else {
        ((length + 1) & !1).min(max_length & !1)
    };
    let depth = px(icon + outer_padding + inner_padding, monitor.dpi);
    let depth = if legacy { depth.min(max_depth) } else { depth };
    let (width, height) = if edge.vertical() {
        (depth, length)
    } else {
        (length, depth)
    };
    Geometry {
        width,
        height,
        rail: px(rail, monitor.dpi),
        main_padding: px(main_padding, monitor.dpi),
    }
}

fn window_bounds(x: i32, y: i32, geometry: Geometry) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x.saturating_add(geometry.width),
        bottom: y.saturating_add(geometry.height),
    }
}

fn anchor_offset(width: i32, height: i32, settings: &Settings, dpi: u32) -> (i32, i32) {
    let outer = px(outer_padding(settings), dpi);
    match settings.edge {
        Edge::Bottom => (width / 2, height - outer),
        Edge::Top => (width / 2, outer),
        Edge::Left => (outer, height / 2),
        Edge::Right => (width - outer, height / 2),
    }
}

fn rail_anchor(bounds: RECT, settings: &Settings, dpi: u32) -> ScreenPosition {
    let (x, y) = anchor_offset(
        bounds.right - bounds.left,
        bounds.bottom - bounds.top,
        settings,
        dpi,
    );
    ScreenPosition {
        x: bounds.left.saturating_add(x),
        y: bounds.top.saturating_add(y),
        anchor: PositionAnchor::Rail,
    }
}

fn visible_bounds(bounds: RECT, geometry: Geometry, settings: &Settings, dpi: u32) -> RECT {
    let anchor = rail_anchor(bounds, settings, dpi);
    let icon = px(f64::from(settings.icon_size), dpi);
    let vertical = settings.edge.vertical();
    let (start, length) = if vertical {
        (bounds.top, geometry.height)
    } else {
        (bounds.left, geometry.width)
    };
    let main = start + ((length - geometry.rail) / 2).max(geometry.main_padding);
    let (main_pad, inner, outer) = if settings.opacity == 0.0 {
        (0.0, 0.0, 0.0)
    } else {
        match (settings.shelf_shape, vertical) {
            (ShelfShape::Perspective, _) => (17.0, 0.0, f64::from(settings.icon_size) * 0.24),
            (ShelfShape::Capsule, false) => (12.0, 8.0, 8.0),
            (ShelfShape::Capsule, true) => (8.0, 12.0, 12.0),
            (ShelfShape::None, _) => (0.0, 0.0, 0.0),
        }
    };
    let major_start = main - px(main_pad, dpi);
    let major_end = main + geometry.rail + px(main_pad, dpi);
    let inner = px(inner, dpi) + icon;
    let outer = px(outer, dpi);
    let rect = match settings.edge {
        Edge::Bottom => RECT {
            left: major_start,
            top: anchor.y - inner,
            right: major_end,
            bottom: anchor.y + outer,
        },
        Edge::Top => RECT {
            left: major_start,
            top: anchor.y - outer,
            right: major_end,
            bottom: anchor.y + inner,
        },
        Edge::Left => RECT {
            left: anchor.x - outer,
            top: major_start,
            right: anchor.x + inner,
            bottom: major_end,
        },
        Edge::Right => RECT {
            left: anchor.x - inner,
            top: major_start,
            right: anchor.x + outer,
            bottom: major_end,
        },
    };
    intersection(rect, bounds)
}

// Inner limit of both the painted rail and the fully magnified icon wave.
pub(crate) fn drawer_rail_limit(layout: Layout, settings: &Settings, dpi: u32) -> i32 {
    let anchor = rail_anchor(layout.bounds, settings, dpi);
    let icon = f64::from(settings.icon_size);
    let wave = if settings.magnification_enabled {
        let half_growth = icon * (settings.magnification_scale - 1.) / 2.;
        half_growth + f64::from(settings.magnification_lift).max(half_growth)
    } else {
        0.
    };
    let depth = px(icon + wave, dpi);
    match settings.edge {
        Edge::Top => layout.visible.bottom.max(anchor.y + depth),
        Edge::Bottom => layout.visible.top.min(anchor.y - depth),
        Edge::Left => layout.visible.right.max(anchor.x + depth),
        Edge::Right => layout.visible.left.min(anchor.x - depth),
    }
}

fn custom_bounds(settings: &Settings, geometry: Geometry, monitor: &Monitor) -> Option<RECT> {
    let pos = settings.custom_pos?;
    let (x, y) = match pos.anchor {
        PositionAnchor::Window => (pos.x, pos.y),
        PositionAnchor::Rail => {
            let (x, y) = anchor_offset(geometry.width, geometry.height, settings, monitor.dpi);
            (pos.x.saturating_sub(x), pos.y.saturating_sub(y))
        }
    };
    let bounds = window_bounds(x, y, geometry);
    let visible = match pos.anchor {
        PositionAnchor::Window => bounds,
        PositionAnchor::Rail if intersects(bounds, monitor.bounds) => {
            visible_bounds(bounds, geometry, settings, monitor.dpi)
        }
        PositionAnchor::Rail => return None,
    };
    intersects(visible, monitor.bounds).then_some(bounds)
}

pub fn layout(settings: &Settings, items: &[Item], monitor: &Monitor) -> Layout {
    let geometry = geometry(settings, items, monitor);
    if let Some(bounds) = custom_bounds(settings, geometry, monitor) {
        return Layout {
            bounds,
            visible: visible_bounds(bounds, geometry, settings, monitor.dpi),
            hot_zone: bounds,
            hover_zone: bounds,
        };
    }
    let edge = settings.edge;
    let work = monitor.work;
    let Geometry { width, height, .. } = geometry;
    // Measure the shelf's visible footprint relative to the padded window origin.
    let local = visible_bounds(
        window_bounds(0, 0, geometry),
        geometry,
        settings,
        monitor.dpi,
    );
    let (depth, footprint) = if edge.vertical() {
        (work.right - work.left, local.right - local.left)
    } else {
        (work.bottom - work.top, local.bottom - local.top)
    };
    let margin = (f64::from(depth) * (settings.edge_offset / 100.0)).round() as i32;
    let margin = margin.min((depth - footprint).max(0));
    let mut x = work.left + (work.right - work.left - width) / 2;
    let mut y = work.top + (work.bottom - work.top - height) / 2;
    match edge {
        Edge::Bottom => y = work.bottom - margin - local.bottom,
        Edge::Top => y = work.top + margin - local.top,
        Edge::Left => x = work.left + margin - local.left,
        Edge::Right => x = work.right - margin - local.right,
    }
    let bounds = RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    };
    let screen = monitor.bounds;
    let hot = px(3.0, monitor.dpi);
    let hot_zone = match edge {
        Edge::Bottom => RECT {
            top: screen.bottom - hot,
            bottom: screen.bottom,
            ..bounds
        },
        Edge::Top => RECT {
            top: screen.top,
            bottom: screen.top + hot,
            ..bounds
        },
        Edge::Left => RECT {
            left: screen.left,
            right: screen.left + hot,
            ..bounds
        },
        Edge::Right => RECT {
            left: screen.right - hot,
            right: screen.right,
            ..bounds
        },
    };
    let hover_zone = RECT {
        left: bounds.left.min(hot_zone.left),
        top: bounds.top.min(hot_zone.top),
        right: bounds.right.max(hot_zone.right),
        bottom: bounds.bottom.max(hot_zone.bottom),
    };
    Layout {
        bounds,
        visible: visible_bounds(bounds, geometry, settings, monitor.dpi),
        hot_zone,
        hover_zone,
    }
}

pub fn contains(rect: RECT, p: POINT) -> bool {
    (rect.left..rect.right).contains(&p.x) && (rect.top..rect.bottom).contains(&p.y)
}

pub fn intersects(a: RECT, b: RECT) -> bool {
    let overlap = intersection(a, b);
    overlap.left < overlap.right && overlap.top < overlap.bottom
}

pub fn intersection(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    }
}

pub fn allows_top(mode: ZOrder, foreground: Foreground, covered: bool) -> bool {
    match (mode, foreground) {
        (ZOrder::AlwaysOnTop, _) | (_, Foreground::Desktop) => true,
        (ZOrder::SmartAvoid, _) => !covered,
        (ZOrder::DesktopOnly, _) => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Topmost,
    Normal,
    Bottom,
}

impl Layer {
    pub fn for_dock(
        settings: &Settings,
        foreground: Foreground,
        covered: bool,
        fullscreen: bool,
    ) -> Self {
        if settings.auto_hide {
            return if allows_top(settings.z_order, foreground, covered) {
                Self::Topmost
            } else {
                Self::Normal
            };
        }
        match settings.z_order {
            _ if fullscreen => Self::Bottom,
            ZOrder::DesktopOnly => Self::Bottom,
            ZOrder::SmartAvoid if covered => Self::Bottom,
            ZOrder::SmartAvoid | ZOrder::AlwaysOnTop => Self::Topmost,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Placement {
    pub bounds: RECT,
    pub visible: bool,
    pub layer: Layer,
    pub focusable: bool,
}

impl Placement {
    pub fn apply(self, hwnd: HWND, previous: Option<Self>) -> windows::core::Result<()> {
        if previous == Some(self) {
            return Ok(());
        }
        let b = self.bounds;
        let (width, height) = (b.right - b.left, b.bottom - b.top);
        let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        if previous.is_none_or(|p| p.focusable != self.focusable) {
            // Keep the native visibility controlled by this placement when changing focus behavior.
            set_focusable(hwnd, self.focusable)?;
            flags |= SWP_FRAMECHANGED;
        }
        if previous.is_some_and(|p| p.bounds.left == b.left && p.bounds.top == b.top) {
            flags |= SWP_NOMOVE;
        }
        if previous.is_some_and(|p| {
            p.bounds.right - p.bounds.left == width && p.bounds.bottom - p.bounds.top == height
        }) {
            flags |= SWP_NOSIZE;
        }
        if previous.is_none_or(|p| p.visible != self.visible) {
            flags |= if self.visible {
                SWP_SHOWWINDOW
            } else {
                SWP_HIDEWINDOW
            };
        }
        let order = if previous.is_some_and(|p| p.layer == self.layer) {
            flags |= SWP_NOZORDER;
            None
        } else {
            Some(match self.layer {
                Layer::Topmost => HWND_TOPMOST,
                Layer::Normal => HWND_NOTOPMOST,
                Layer::Bottom => {
                    unsafe {
                        SetWindowPos(
                            hwnd,
                            Some(HWND_NOTOPMOST),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOMOVE | SWP_NOSIZE,
                        )?;
                    }
                    HWND_BOTTOM
                }
            })
        };
        place_physical(hwnd, order, (b.left, b.top, width, height), flags)
    }
}

pub(crate) fn place_physical(
    hwnd: HWND,
    order: Option<HWND>,
    (x, y, width, height): (i32, i32, i32, i32),
    flags: SET_WINDOW_POS_FLAGS,
) -> windows::core::Result<()> {
    apply_at_dpi(
        order,
        flags,
        || unsafe { GetDpiForWindow(hwnd) },
        |order, flags| unsafe { SetWindowPos(hwnd, order, x, y, width, height, flags) },
    )
}

fn apply_at_dpi(
    order: Option<HWND>,
    flags: SET_WINDOW_POS_FLAGS,
    mut dpi: impl FnMut() -> u32,
    mut apply: impl FnMut(Option<HWND>, SET_WINDOW_POS_FLAGS) -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    let before = dpi();
    apply(order, flags)?;
    if dpi() != before {
        // WM_DPICHANGED can replace the requested physical frame during the move.
        apply(None, SWP_NOACTIVATE | SWP_NOZORDER)?;
    }
    Ok(())
}

fn focus_style(style: isize, focusable: bool) -> isize {
    let no_activate = WS_EX_NOACTIVATE.0 as isize;
    if focusable {
        style & !no_activate
    } else {
        style | no_activate
    }
}

fn write_style(hwnd: HWND, style: isize) -> windows::core::Result<()> {
    unsafe {
        SetLastError(ERROR_SUCCESS);
        if SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style) == 0 {
            GetLastError().ok()?;
        }
    }
    Ok(())
}

fn set_focusable(hwnd: HWND, focusable: bool) -> windows::core::Result<()> {
    let style = unsafe {
        SetLastError(ERROR_SUCCESS);
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if style == 0 {
            GetLastError().ok()?;
        }
        style
    };
    let updated = focus_style(style, focusable);
    if updated != style {
        write_style(hwnd, updated)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn placement_focus_preserves_other_extended_style_bits() {
        let other = 0x80088;
        let original = other | WS_EX_NOACTIVATE.0 as isize;
        assert_eq!(focus_style(original, true), other);
        assert_eq!(focus_style(other, true), other);
        assert_eq!(focus_style(other, false), original);
    }

    #[test]
    fn only_cross_dpi_placement_reapplies_the_frame_without_activation_or_reordering() -> Result<()>
    {
        for (before, after) in [(96, 144), (144, 96), (144, 144)] {
            let mut readings = [before, after].into_iter();
            let mut calls = Vec::new();
            let first = SWP_SHOWWINDOW | SWP_NOSIZE;
            apply_at_dpi(
                Some(HWND_TOPMOST),
                first,
                || readings.next().unwrap(),
                |order, flags| {
                    calls.push((order, flags));
                    Ok(())
                },
            )?;
            assert_eq!(calls[0], (Some(HWND_TOPMOST), first));
            assert_eq!(calls.len(), if before == after { 1 } else { 2 });
            if before != after {
                assert_eq!(calls[1], (None, SWP_NOACTIVATE | SWP_NOZORDER));
            }
        }
        Ok(())
    }

    #[test]
    fn desktop_is_allowed_immediately_after_app_or_shell_focus() {
        let app = Foreground::App(RECT::default());
        for mode in [ZOrder::DesktopOnly, ZOrder::SmartAvoid] {
            assert!(!allows_top(mode, app, true));
            assert!(!allows_top(mode, Foreground::Transition, true));
            assert!(allows_top(mode, Foreground::Desktop, true));
        }
        assert!(!allows_top(ZOrder::DesktopOnly, app, false));
        assert!(allows_top(ZOrder::SmartAvoid, app, false));
        assert!(allows_top(
            ZOrder::SmartAvoid,
            Foreground::Transition,
            false
        ));
    }

    fn fixture_monitor() -> Monitor {
        Monitor {
            id: "primary".into(),
            primary: true,
            width: 1920,
            height: 1080,
            dpi: 144,
            bounds: RECT {
                left: -1920,
                top: 0,
                right: 0,
                bottom: 1080,
            },
            work: RECT {
                left: -1920,
                top: 0,
                right: 0,
                bottom: 1040,
            },
        }
    }

    #[test]
    fn lays_out_each_edge_in_physical_pixels_and_falls_back_to_primary() {
        let monitors = [fixture_monitor()];
        let monitor = select(&monitors, Some("unplugged")).unwrap();
        let mut settings = Settings::default();
        let b = layout(&settings, &[], monitor);
        assert_eq!(b.visible.bottom, 1019);
        assert_eq!(b.hot_zone.bottom, 1080);
        assert_eq!(b.bounds.right - b.bounds.left, 474);
        assert!(contains(b.hover_zone, POINT { x: -960, y: 1060 }));
        settings.edge = Edge::Top;
        assert_eq!(layout(&settings, &[], monitor).visible.top, 21);
        settings.edge = Edge::Left;
        assert_eq!(layout(&settings, &[], monitor).visible.left, -1882);
        settings.edge = Edge::Right;
        assert_eq!(layout(&settings, &[], monitor).visible.right, -38);
        settings.custom_pos = Some(ScreenPosition {
            x: -1520,
            y: 125,
            anchor: PositionAnchor::Window,
        });
        let custom_monitor = monitor_for_layout(&settings, &[], &monitors).unwrap();
        let custom = layout(&settings, &[], custom_monitor);
        assert_eq!((custom.bounds.left, custom.bounds.top), (-1520, 125));
        assert_eq!(custom.hot_zone, custom.bounds);
        settings.custom_pos = Some(ScreenPosition {
            x: 5000,
            y: 5000,
            anchor: PositionAnchor::Rail,
        });
        assert_eq!(layout(&settings, &[], monitor).visible.right, -38);
    }

    #[test]
    fn visible_edges_follow_work_area_percentage() {
        let monitor = fixture_monitor();
        for (edge_offset, horizontal_margin, vertical_margin) in
            [(0.0, 0, 0), (10.0, 104, 192), (30.0, 312, 576)]
        {
            for edge in [Edge::Bottom, Edge::Top, Edge::Left, Edge::Right] {
                let settings = Settings {
                    edge,
                    edge_offset,
                    ..Settings::default()
                };
                let dock = layout(&settings, &[], &monitor);
                let work = monitor.work;
                match edge {
                    Edge::Bottom => {
                        assert_eq!(dock.visible.bottom, work.bottom - horizontal_margin)
                    }
                    Edge::Top => assert_eq!(dock.visible.top, work.top + horizontal_margin),
                    Edge::Left => assert_eq!(dock.visible.left, work.left + vertical_margin),
                    Edge::Right => assert_eq!(dock.visible.right, work.right - vertical_margin),
                }
                assert_eq!(intersection(dock.hot_zone, dock.hover_zone), dock.hot_zone);
                assert_eq!(intersection(dock.visible, dock.hover_zone), dock.visible);
            }
        }
    }

    #[test]
    fn small_work_area_limits_margin_to_available_space() {
        let mut monitor = fixture_monitor();
        monitor.work.bottom = monitor.work.top + 110;
        let settings = Settings {
            edge_offset: 30.0,
            ..Settings::default()
        };
        let dock = layout(&settings, &[], &monitor);
        assert_eq!(dock.visible.top, monitor.work.top);
        assert!(dock.bounds.bottom > monitor.work.bottom);
    }

    #[test]
    fn migrates_legacy_position_and_preserves_rail_anchor_at_every_edge() {
        let mut monitor = fixture_monitor();
        let items = [Item::Separator {
            id: uuid::Uuid::new_v4(),
        }; 1];
        for dpi in [96, 120, 144, 192] {
            monitor.dpi = dpi;
            for edge in [Edge::Bottom, Edge::Top, Edge::Left, Edge::Right] {
                let mut settings = Settings {
                    edge,
                    custom_pos: Some(serde_json::from_str(r#"{"x":-1520,"y":125}"#).unwrap()),
                    magnification_scale: 1.0,
                    ..Settings::default()
                };
                let legacy = layout(&settings, &[], &monitor);
                let old_anchor = rail_anchor(legacy.bounds, &settings, dpi);
                assert!(migrate_position(
                    &mut settings,
                    &[],
                    std::slice::from_ref(&monitor)
                ));
                assert!(!migrate_position(
                    &mut settings,
                    &[],
                    std::slice::from_ref(&monitor)
                ));
                let migrated = layout(&settings, &[], &monitor);
                settings.magnification_scale = 1.85;
                let expanded = layout(&settings, &[], &monitor);
                assert_ne!(migrated.bounds, expanded.bounds);
                assert_eq!(migrated.visible, expanded.visible);
                let changed_items = layout(&settings, &items, &monitor);
                for placement in [migrated, expanded, changed_items] {
                    let anchor = rail_anchor(placement.bounds, &settings, dpi);
                    assert_eq!((anchor.x, anchor.y), (old_anchor.x, old_anchor.y));
                }
            }
        }
    }

    #[test]
    fn smart_avoid_ignores_windows_touching_only_transparent_headroom() {
        let monitor = fixture_monitor();
        let settings = Settings::default();
        let dock = layout(&settings, &[], &monitor);
        let app = RECT {
            bottom: dock.visible.top,
            ..monitor.bounds
        };
        assert!(intersects(dock.bounds, app));
        assert!(!intersects(dock.visible, app));
        assert!(intersects(
            dock.visible,
            RECT {
                bottom: app.bottom + 1,
                ..app
            }
        ));
    }

    #[test]
    fn saved_layer_modes_apply_to_the_same_maximized_window() -> Result<()> {
        let root = tempfile::tempdir()?;
        Config::load(root.path())?;
        let monitor = fixture_monitor();
        let foreground = Foreground::App(monitor.work);
        for (mode, expected) in [
            ("always_on_top", Layer::Topmost),
            ("smart_avoid", Layer::Bottom),
            ("desktop_only", Layer::Bottom),
        ] {
            let update = serde_json::from_value(serde_json::json!({
                "kind": "patch", "patch": {"zOrder": mode, "iconSize": 32}
            }))?;
            let config = Config::with_settings_update(root.path(), update)?;
            config.save(root.path())?;
            let dock = layout(&config.settings, &config.items, &monitor);
            let covered = intersects(dock.visible, monitor.work);
            assert!(covered);
            assert_eq!(
                Layer::for_dock(&config.settings, foreground, covered, false),
                expected
            );
        }
        Ok(())
    }
}
