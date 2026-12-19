use crate::config::Result;
use std::cell::Cell;
use tauri::{menu::ContextMenu, LogicalPosition, PhysicalPosition};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, POINT, WPARAM},
        Graphics::Gdi::{ClientToScreen, ScreenToClient},
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::ReleaseCapture,
            WindowsAndMessaging::{
                BringWindowToTop, CreateWindowExW, GetForegroundWindow, PostMessageW, SendMessageW,
                SetForegroundWindow, ShowWindow, SW_HIDE, SW_SHOW, WM_CANCELMODE, WM_NULL,
                WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
};

fn owner() -> Result<HWND> {
    // The UI thread reuses this zero-sized window, hidden between popups.
    thread_local! { static OWNER: Cell<Option<HWND>> = const { Cell::new(None) }; }
    if let Some(hwnd) = OWNER.get() {
        return Ok(hwnd);
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )?
    };
    OWNER.set(Some(hwnd));
    Ok(hwnd)
}

struct VisibleOwner(HWND);

impl VisibleOwner {
    fn show(hwnd: HWND) -> Self {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        Self(hwnd)
    }
}

impl Drop for VisibleOwner {
    fn drop(&mut self) {
        unsafe {
            let _ = ShowWindow(self.0, SW_HIDE);
        }
    }
}

fn screen_point(source: HWND, point: LogicalPosition<f64>) -> Result<POINT> {
    let scale = unsafe { GetDpiForWindow(source) } as f64 / 96.;
    let point = point.to_physical::<i32>(scale);
    let mut screen = POINT {
        x: point.x,
        y: point.y,
    };
    unsafe { ClientToScreen(source, &mut screen).ok()? };
    Ok(screen)
}

pub(crate) fn show(
    source: HWND,
    menu: &impl ContextMenu,
    position: Option<LogicalPosition<f64>>,
) -> Result<()> {
    let hwnd = owner()?;
    unsafe {
        let _ = ReleaseCapture();
        SendMessageW(source, WM_CANCELMODE, None, None);
        let _visible = VisibleOwner::show(hwnd);
        // Cross-thread foreground changes can complete after this check.
        if !SetForegroundWindow(hwnd).as_bool() || GetForegroundWindow() != hwnd {
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
        // muda expects owner-client coordinates, or None for GetCursorPos.
        let position = match position {
            Some(point) => {
                let mut pt = screen_point(source, point)?;
                ScreenToClient(hwnd, &mut pt).ok()?;
                Some(PhysicalPosition::new(pt.x, pt.y).into())
            }
            None => None,
        };
        // muda resolves TPM_RETURNCMD recursively and emits Tauri's MenuEvent.
        menu.inner_context()
            .show_context_menu_for_hwnd(hwnd.0 as _, position);
        PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, GetWindowLongPtrW, IsWindowVisible, GWL_EXSTYLE, GWL_STYLE, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
    };

    #[test]
    fn owner_is_reused_hidden_and_activatable() -> Result<()> {
        let hwnd = owner()?;
        assert_eq!(owner()?, hwnd);
        unsafe {
            assert!(!IsWindowVisible(hwnd).as_bool());
            {
                let _visible = VisibleOwner::show(hwnd);
                assert!(IsWindowVisible(hwnd).as_bool());
            }
            assert!(!IsWindowVisible(hwnd).as_bool());
            assert_ne!(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_POPUP.0, 0);
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            assert_ne!(style & WS_EX_TOOLWINDOW.0, 0);
            assert_eq!(
                style & (WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT).0,
                0
            );
        }
        Ok(())
    }

    #[test]
    fn drawer_point_uses_source_dpi_and_signed_screen_origin() -> Result<()> {
        unsafe {
            let source = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                -600,
                120,
                400,
                240,
                None,
                None,
                None,
                None,
            )?;
            let dpi = GetDpiForWindow(source) as i32;
            let point = screen_point(source, LogicalPosition::new(96., 192.));
            DestroyWindow(source)?;
            let point = point?;
            assert_eq!((point.x, point.y), (-600 + dpi, 120 + 2 * dpi));
        }
        Ok(())
    }
}
