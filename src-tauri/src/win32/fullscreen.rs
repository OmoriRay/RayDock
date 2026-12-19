use windows::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS},
    UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible, IsZoomed, GWL_EXSTYLE, GWL_STYLE, WS_CAPTION, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    },
};

use super::positioning::intersects;

pub fn window_class(hwnd: HWND) -> String {
    let mut class = [0; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut class) };
    String::from_utf16_lossy(&class[..len as usize])
}

pub fn taskbar(class: &str) -> bool {
    matches!(class, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
}

fn transient_shell(class: &str) -> bool {
    taskbar(class)
        || matches!(
            class,
            "TaskListThumbnailWnd"
                | "MultitaskingViewFrame"
                | "XamlExplorerHostIslandWindow"
                | "ForegroundStaging"
                | "NotifyIconOverflowWindow"
        )
}

#[derive(Clone, Copy)]
pub enum Foreground {
    Desktop,
    Dock,
    App(RECT),
    Transition,
}

pub fn classify(hwnd: HWND, dock: HWND) -> Foreground {
    if hwnd == dock {
        return Foreground::Dock;
    }
    if !visible(hwnd) {
        return Foreground::Transition;
    }
    classify_visible(hwnd)
}

fn click_through(extended: isize) -> bool {
    let mask = (WS_EX_LAYERED | WS_EX_TRANSPARENT).0 as isize;
    extended & mask == mask
}

fn visible(hwnd: HWND) -> bool {
    unsafe {
        !hwnd.is_invalid()
            && IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && !click_through(GetWindowLongPtrW(hwnd, GWL_EXSTYLE))
    }
}

fn classify_visible(hwnd: HWND) -> Foreground {
    let class = window_class(hwnd);
    if desktop(&class) {
        return Foreground::Desktop;
    }
    if class.is_empty() || transient_shell(&class) {
        return Foreground::Transition;
    }
    visible_bounds(hwnd).map_or(Foreground::Transition, Foreground::App)
}

fn desktop(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW")
}

pub fn visible_apps(dock: HWND) -> windows::core::Result<Vec<(HWND, RECT)>> {
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        let (dock, own_pid, apps) = &mut *(data.0 as *mut (HWND, u32, Vec<(HWND, RECT)>));
        if hwnd == *dock || !visible(hwnd) {
            return true.into();
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != *own_pid {
            if let Foreground::App(bounds) = classify_visible(hwnd) {
                apps.push((hwnd, bounds));
            }
        }
        true.into()
    }

    let mut search = (dock, std::process::id(), Vec::<(HWND, RECT)>::new());
    unsafe { EnumWindows(Some(visit), LPARAM(&mut search as *mut _ as isize))? };
    Ok(search.2)
}

pub fn top_app(apps: &[(HWND, RECT)], dock_on_monitor: RECT) -> Option<(HWND, RECT)> {
    apps.iter().copied().find(|(hwnd, bounds)| {
        if !intersects(*bounds, dock_on_monitor) {
            return false;
        }
        let extended = unsafe { GetWindowLongPtrW(*hwnd, GWL_EXSTYLE) };
        extended & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE).0 as isize == 0
    })
}

fn visible_bounds(window: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    unsafe {
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of_val(&cloaked) as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return None;
        }
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
        .or_else(|_| GetWindowRect(window, &mut rect))
        .ok()?;
    }
    Some(rect)
}

pub fn suppressed(window: HWND, bounds: RECT, monitor: RECT) -> bool {
    covers(bounds, monitor)
        && unsafe {
            !IsZoomed(window).as_bool()
                || GetWindowLongPtrW(window, GWL_STYLE) & WS_CAPTION.0 as isize
                    != WS_CAPTION.0 as isize
        }
}

fn covers(rect: RECT, monitor: RECT) -> bool {
    const TOLERANCE: i32 = 2;
    rect.left <= monitor.left + TOLERANCE
        && rect.top <= monitor.top + TOLERANCE
        && rect.right >= monitor.right - TOLERANCE
        && rect.bottom >= monitor.bottom - TOLERANCE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_layered_click_through_overlays_are_excluded() {
        let both = WS_EX_LAYERED | WS_EX_TRANSPARENT;
        assert!(click_through(both.0 as isize));
        assert!(click_through((both | WS_EX_TOOLWINDOW).0 as isize));
        for style in [WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_EX_NOACTIVATE] {
            assert!(!click_through(style.0 as isize));
        }
    }

    #[test]
    fn recognizes_transient_shell_classes_without_matching_desktop_or_apps() {
        for class in [
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "TaskListThumbnailWnd",
            "MultitaskingViewFrame",
            "XamlExplorerHostIslandWindow",
            "ForegroundStaging",
            "NotifyIconOverflowWindow",
        ] {
            assert!(transient_shell(class), "{class}");
        }
        for class in [
            "",
            "Progman",
            "WorkerW",
            "Chrome_WidgetWin_1",
            "CabinetWClass",
        ] {
            assert!(!transient_shell(class), "{class}");
        }
        assert!(desktop("Progman"));
        assert!(desktop("WorkerW"));
        assert!(!desktop("Shell_TrayWnd"));
        assert!(!desktop(""));
    }

    #[test]
    fn distinguishes_monitor_coverage_from_a_maximized_work_area() {
        let monitor = RECT {
            left: -1920,
            right: 0,
            top: 0,
            bottom: 1080,
        };
        assert!(covers(monitor, monitor));
        assert!(!covers(
            RECT {
                bottom: 1040,
                ..monitor
            },
            monitor
        ));
        assert!(!covers(
            RECT {
                left: 0,
                right: 1920,
                ..monitor
            },
            monitor
        ));
    }

    #[test]
    fn finds_the_covering_window_on_the_docks_monitor_in_z_order() {
        let monitor = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let other_monitor = RECT {
            left: 0,
            right: 1920,
            ..monitor
        };
        let dock = RECT {
            left: -1100,
            top: 980,
            right: -820,
            bottom: 1040,
        };
        let covering_window = RECT {
            top: 500,
            ..monitor
        };
        let hwnd = HWND::default();
        let apps = [
            (hwnd, other_monitor),
            (hwnd, covering_window),
            (hwnd, monitor),
        ];
        assert_eq!(top_app(&apps, dock).unwrap().1, covering_window);
        let (window, bounds) = top_app(&[(hwnd, other_monitor), (hwnd, monitor)], dock).unwrap();
        assert!(suppressed(window, bounds, monitor));
        assert!(!suppressed(window, bounds, other_monitor));
    }
}
