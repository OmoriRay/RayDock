use crate::{
    config::{Result, SettingsWindowState as Bounds},
    win32::positioning::{intersection, monitors, Monitor},
};
use tauri::{utils::config::WindowConfig, AppHandle, Manager, WebviewWindow};
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, SetWindowPos, SWP_NOACTIVATE,
            SWP_NOZORDER,
        },
    },
};

fn dimensions(app: &AppHandle) -> &WindowConfig {
    app.config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "settings")
        .expect("settings config")
}

fn usable(b: Bounds, dpi: u32, config: &WindowConfig) -> bool {
    let scale = f64::from(dpi) / 96.0;
    b.x != -32000
        && b.y != -32000
        && b.width <= i32::MAX as u32
        && b.height <= i32::MAX as u32
        && f64::from(b.width) >= (config.min_width.unwrap_or(1.0) * scale).round()
        && f64::from(b.height) >= (config.min_height.unwrap_or(1.0) * scale).round()
}

fn placement(saved: Option<Bounds>, screens: &[Monitor], config: &WindowConfig) -> Result<Bounds> {
    if let Some(b) = saved {
        let rect = RECT {
            left: b.x,
            top: b.y,
            right: b.x.saturating_add_unsigned(b.width),
            bottom: b.y.saturating_add_unsigned(b.height),
        };
        let best = screens
            .iter()
            .map(|m| {
                let r = intersection(rect, m.work);
                let area = (i64::from(r.right) - i64::from(r.left)).max(0)
                    * (i64::from(r.bottom) - i64::from(r.top)).max(0);
                (area, m)
            })
            .max_by_key(|(area, _)| *area);
        let title_visible = screens.iter().any(|m| {
            let r = intersection(rect, m.work);
            r.top == b.y
                && r.right.saturating_sub(r.left) >= 120
                && r.bottom.saturating_sub(r.top) >= 32
        });
        if title_visible && best.is_some_and(|(_, m)| usable(b, m.dpi, config)) {
            return Ok(b);
        }
    }
    let primary = screens.first().ok_or("无法确定设置窗口所在的显示器。")?;
    let scale = f64::from(primary.dpi) / 96.0;
    let r = primary.work;
    let fit = |size: f64, min: Option<f64>, available: i32| {
        ((size * scale).round() as i32)
            .min(available)
            .max((min.unwrap_or(1.0) * scale).round() as i32)
    };
    let width = fit(config.width, config.min_width, r.right - r.left);
    let height = fit(config.height, config.min_height, r.bottom - r.top);
    Ok(Bounds {
        x: r.left + ((r.right - r.left - width) / 2).max(0),
        y: r.top + ((r.bottom - r.top - height) / 2).max(0),
        width: width as u32,
        height: height as u32,
        maximized: false,
    })
}

pub fn restore(window: &WebviewWindow, saved: Option<Bounds>) -> Result<Bounds> {
    let b = placement(saved, &monitors()?, dimensions(window.app_handle()))?;
    if window.is_maximized()? {
        window.unmaximize()?;
    }
    let hwnd = HWND(window.hwnd()?.0);
    // Set the outer frame directly. A cross-DPI move can resize it during WM_DPICHANGED.
    let apply = || unsafe {
        SetWindowPos(
            hwnd,
            None,
            b.x,
            b.y,
            b.width as i32,
            b.height as i32,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
    };
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    apply()?;
    if dpi != unsafe { GetDpiForWindow(hwnd) } {
        apply()?;
    }
    Ok(b)
}

pub fn capture(app: &AppHandle, hwnd: HWND, previous: Option<Bounds>) -> Result<Option<Bounds>> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return Ok(previous);
        }
        if IsZoomed(hwnd).as_bool() {
            return Ok(previous.map(|b| Bounds {
                maximized: true,
                ..b
            }));
        }
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect)?;
        let b = Bounds {
            x: rect.left,
            y: rect.top,
            width: rect.right.saturating_sub(rect.left).max(0) as u32,
            height: rect.bottom.saturating_sub(rect.top).max(0) as u32,
            maximized: false,
        };
        Ok(if usable(b, GetDpiForWindow(hwnd), dimensions(app)) {
            Some(b)
        } else {
            previous
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_physical_outer_bounds_or_centers_on_the_primary_work_area() -> Result<()> {
        // Use the shipped constraints so the test tracks future config changes.
        let app: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json"))?;
        let config: WindowConfig = serde_json::from_value(app["app"]["windows"][1].clone())?;
        let screen = |left, right, dpi, primary| {
            let bounds = RECT {
                left,
                top: 0,
                right,
                bottom: 1440,
            };
            Monitor {
                id: format!("display-{left}"),
                primary,
                width: right - left,
                height: 1440,
                dpi,
                bounds,
                work: RECT { top: 40, ..bounds },
            }
        };
        let screens = [screen(0, 1920, 96, true), screen(-2560, 0, 144, false)];
        let fallback = Bounds {
            x: 500,
            y: 370,
            width: 920,
            height: 740,
            maximized: false,
        };
        let exact = Bounds {
            x: -2551,
            y: 120,
            width: 1080,
            height: 840,
            maximized: true,
        };
        assert_eq!(placement(None, &screens, &config)?, fallback);
        assert_eq!(placement(Some(exact), &screens, &config)?, exact);
        assert_eq!(placement(Some(exact), &screens[..1], &config)?, fallback);
        let partial = Bounds {
            x: 1800,
            y: 1408,
            ..exact
        };
        assert_eq!(placement(Some(partial), &screens, &config)?, partial);
        for invalid in [
            Bounds {
                width: 1079,
                ..exact
            },
            Bounds {
                height: 839,
                ..exact
            },
            Bounds { height: 0, ..exact },
            Bounds {
                width: u32::MAX,
                ..exact
            },
            Bounds {
                x: i32::MAX,
                ..exact
            },
            Bounds { x: -32000, ..exact },
            Bounds { x: 1801, ..exact },
            Bounds { x: 1919, ..exact },
            Bounds { y: 39, ..exact },
            Bounds { y: 1409, ..exact },
            Bounds { x: 1920, ..exact },
            Bounds {
                y: 40 - 840,
                ..exact
            },
        ] {
            assert_eq!(placement(Some(invalid), &screens, &config)?, fallback);
        }
        assert!(placement(Some(exact), &[], &config).is_err());
        Ok(())
    }
}
