use crate::config::Result;
use serde::Deserialize;
use tauri::{Manager, WebviewWindow};
use windows::Win32::{
    Foundation::{GetLastError, SetLastError, COLORREF, ERROR_SUCCESS, HWND, POINT, RECT},
    Graphics::Gdi::ClientToScreen,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
        WindowsAndMessaging::{
            GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
            GWL_EXSTYLE, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SWP_NOZORDER, WS_EX_LAYERED, WS_EX_TRANSPARENT,
        },
    },
};

#[derive(Clone, Copy, Deserialize)]
struct Rect {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Rect {
    fn valid(self) -> bool {
        [self.left, self.top, self.right, self.bottom]
            .into_iter()
            .all(f64::is_finite)
            && self.left <= self.right
            && self.top <= self.bottom
    }

    fn contains(self, x: f64, y: f64) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    fn rounded_contains(self, x: f64, y: f64, radius: f64) -> bool {
        if !self.contains(x, y) {
            return false;
        }
        let r = radius
            .min((self.right - self.left) / 2.)
            .min((self.bottom - self.top) / 2.);
        let dx = x - x.clamp(self.left + r, self.right - r);
        let dy = y - y.clamp(self.top + r, self.bottom - r);
        dx * dx + dy * dy <= r * r
    }
}

#[derive(Deserialize)]
#[serde(tag = "shape", rename_all = "lowercase")]
enum Shelf {
    Capsule { bounds: Rect, radius: f64 },
    Perspective { outline: Vec<[f64; 2]> },
}

impl Shelf {
    fn contains(&self, x: f64, y: f64) -> bool {
        match self {
            Self::Capsule { bounds, radius } => bounds.rounded_contains(x, y, *radius),
            Self::Perspective { outline } => {
                let mut inside = false;
                for (&[ax, ay], &[bx, by]) in outline.iter().zip(outline.iter().cycle().skip(1)) {
                    if (ay > y) != (by > y) && x < ax + (bx - ax) * (y - ay) / (by - ay) {
                        inside = !inside;
                    }
                }
                inside
            }
        }
    }
}

#[derive(Deserialize)]
struct ShelfWave {
    vertical: bool,
    center: f64,
    scale: f64,
}

impl ShelfWave {
    fn contains(&self, shelf: &Shelf, x: f64, y: f64) -> bool {
        let (along, across) = if self.vertical { (y, x) } else { (x, y) };
        // Match the renderer's 4px track-end and 7px cross-axis margins.
        [0., -4., 4.].into_iter().any(|shift| {
            let base = self.center + (along + shift - self.center) / self.scale;
            [0., -7., 7.].into_iter().any(|offset| {
                if self.vertical {
                    shelf.contains(across + offset, base)
                } else {
                    shelf.contains(base, across + offset)
                }
            })
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockHitRegions {
    scale: f64,
    viewport: Rect,
    resting: Rect,
    expanded: Option<Rect>,
    shelf: Option<Shelf>,
    shelf_wave: Option<ShelfWave>,
    captured: bool,
}

impl DockHitRegions {
    fn contains(&self, hwnd: HWND, point: POINT, hovered: bool) -> Result<(bool, bool)> {
        let mut origin = POINT::default();
        unsafe {
            ClientToScreen(hwnd, &mut origin).ok()?;
        }
        Ok(self.hit(
            f64::from(point.x - origin.x) / self.scale,
            f64::from(point.y - origin.y) / self.scale,
            hovered,
        ))
    }

    fn hit(&self, x: f64, y: f64, hovered: bool) -> (bool, bool) {
        if !self.viewport.contains(x, y) {
            return (false, false);
        }
        let hover = self.resting.contains(x, y)
            || (hovered
                && (self.expanded.is_some_and(|rect| rect.contains(x, y))
                    || self
                        .shelf_wave
                        .as_ref()
                        .zip(self.shelf.as_ref())
                        .is_some_and(|(wave, shelf)| wave.contains(shelf, x, y))));
        (
            hover
                || self
                    .shelf
                    .as_ref()
                    .is_some_and(|shelf| shelf.contains(x, y)),
            hover,
        )
    }

    pub fn captured(&self, left_down: bool) -> bool {
        self.captured && left_down
    }

    fn valid(&self) -> bool {
        self.scale.is_finite()
            && self.scale > 0.
            && self.viewport.valid()
            && self.resting.valid()
            && self.expanded.is_none_or(Rect::valid)
            && self.shelf_wave.as_ref().is_none_or(|wave| {
                wave.center.is_finite() && wave.scale.is_finite() && wave.scale >= 1.
            })
            && match &self.shelf {
                Some(Shelf::Capsule { bounds, radius }) => {
                    bounds.valid() && radius.is_finite() && *radius >= 0.
                }
                Some(Shelf::Perspective { outline }) => (3..=256).contains(&outline.len()),
                None => true,
            }
    }
}

#[tauri::command]
pub fn dock_hit_regions(
    window: WebviewWindow,
    regions: Option<DockHitRegions>,
) -> std::result::Result<(), String> {
    if regions.as_ref().is_some_and(|regions| !regions.valid()) {
        return Err("Dock 命中区域无效。".into());
    }
    let state = window.state::<crate::app::State>();
    let mut hit_test = state.dock_hit.lock().expect("Dock hit test");
    if let Some(regions) = regions {
        hit_test.regions = Some(regions);
    } else {
        // Release expanded hover at the painted edge without sending per-frame bounds.
        hit_test.release_hover();
    }
    Ok(())
}

#[derive(Default)]
pub struct DockHitTest {
    regions: Option<DockHitRegions>,
    pub resting_bounds: RECT,
    hit: bool,
    layered: Option<bool>,
    hovered: bool,
    exit_pending: bool,
}

impl DockHitTest {
    fn release_hover(&mut self) {
        self.hovered = false;
    }

    pub fn genuine_hover(&mut self, hwnd: HWND, cursor: POINT) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, WindowFromPoint, GA_ROOT};

        if !self.hit {
            return false;
        }
        let on_dock = unsafe { GetAncestor(WindowFromPoint(cursor), GA_ROOT) == hwnd };
        // Passing behind another window must not arm the expanded hover area.
        if !on_dock {
            self.release_hover();
        }
        on_dock
    }

    pub fn begin_menu(&mut self, hwnd: HWND) -> Result<()> {
        self.release_hover();
        self.exit_pending = false;
        self.apply(hwnd, false)?;
        Ok(())
    }

    // Notify the renderer of a pass-through exit after any drawer crossing ends.
    pub fn refresh(
        &mut self,
        hwnd: HWND,
        cursor: POINT,
        active: bool,
        in_drawer: bool,
    ) -> Result<bool> {
        if active {
            self.hit = false;
            self.exit_pending = false;
            self.apply(hwnd, false)?;
            return Ok(false);
        }
        let (hit, hovered, captured) = match &self.regions {
            Some(regions) => {
                let (hit, hovered) = regions.contains(hwnd, cursor, self.hovered && !in_drawer)?;
                let captured =
                    regions.captured(unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) < 0 });
                (hit, hovered, captured)
            }
            None => (
                super::positioning::contains(self.resting_bounds, cursor),
                false,
                false,
            ),
        };
        self.hit = hit;
        self.hovered = hovered && !in_drawer;
        let ignore = pass_through(hit, captured);
        let changed = self.apply(hwnd, ignore)?;
        self.exit_pending = ignore && (changed || self.exit_pending);
        Ok(!in_drawer && std::mem::take(&mut self.exit_pending))
    }

    fn apply(&mut self, hwnd: HWND, ignore: bool) -> Result<bool> {
        let transparent = WS_EX_TRANSPARENT.0 as isize;
        let layered = WS_EX_LAYERED.0 as isize;
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let original_layered = *self.layered.get_or_insert(style & layered != 0);
            let next = if ignore {
                style | transparent | layered
            } else if original_layered {
                style & !transparent
            } else {
                style & !(transparent | layered)
            };
            if next == style {
                return Ok(false);
            }
            // Preserve the other extended styles managed by native positioning.
            SetLastError(ERROR_SUCCESS);
            if SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next) == 0 {
                GetLastError().ok()?;
            }
            if ignore && style & layered == 0 {
                // Initialize the newly layered HWND at full window opacity.
                if let Err(err) = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA) {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
                    return Err(err.into());
                }
            }
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
            )?;
        }
        Ok(true)
    }
}

fn pass_through(hit: bool, captured: bool) -> bool {
    !hit && !captured
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{
        core::{w, PCWSTR},
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW, WS_POPUP,
        },
    };

    #[test]
    fn native_menu_suspends_headroom_pass_through_until_dismissed() -> Result<()> {
        struct HiddenWindow(HWND);
        impl Drop for HiddenWindow {
            fn drop(&mut self) {
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }
        let window = HiddenWindow(unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                400,
                240,
                None,
                None,
                None,
                None,
            )?
        });
        let hwnd = window.0;
        let style = || unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        let baseline = style();
        let transparent = WS_EX_TRANSPARENT.0 as isize;
        let regions = serde_json::from_value(serde_json::json!({
            "scale": 1.,
            "viewport": {"left":0,"top":0,"right":400,"bottom":240},
            "resting": {"left":85,"top":160,"right":315,"bottom":205},
            "expanded": {"left":32,"top":100,"right":368,"bottom":205},
            "captured": false
        }))?;
        let mut hit_test = DockHitTest {
            regions: Some(regions),
            ..Default::default()
        };
        let headroom = POINT { x: 176, y: 110 };
        assert!(hit_test.refresh(hwnd, headroom, false, false)?);
        assert_ne!(style() & transparent, 0);

        let resting = POINT { x: 176, y: 175 };
        assert!(!hit_test.refresh(hwnd, resting, false, false)?);
        for x in 85..315 {
            assert!(!hit_test.refresh(hwnd, POINT { x, y: 110 }, false, false)?);
            assert_eq!(style(), baseline);
        }
        for x in [56, 344] {
            // The renderer saw the pointer 14px past the visible edge, still inside the peak envelope.
            let outside = POINT { x, y: 175 };
            assert!(!hit_test.refresh(hwnd, outside, false, false)?);
            hit_test.release_hover();
            assert!(hit_test.refresh(hwnd, outside, false, false)?);
            assert_ne!(style() & transparent, 0);
            assert!(!hit_test.refresh(hwnd, resting, false, false)?);
        }
        let just_outside = POINT { x: 369, y: 175 };
        assert!(hit_test.refresh(hwnd, just_outside, false, false)?);
        assert_ne!(style() & transparent, 0);
        assert!(!hit_test.refresh(hwnd, just_outside, false, false)?);
        assert!(!hit_test.refresh(hwnd, resting, false, false)?);
        assert_eq!(style(), baseline);

        assert!(!hit_test.refresh(hwnd, headroom, false, true)?);
        assert_ne!(style() & transparent, 0);
        assert!(hit_test.refresh(hwnd, headroom, false, false)?);
        assert!(!hit_test.refresh(hwnd, headroom, false, false)?);
        assert!(!hit_test.refresh(hwnd, resting, false, false)?);

        hit_test.begin_menu(hwnd)?;
        assert_eq!(style(), baseline);
        assert!(!hit_test.refresh(hwnd, headroom, true, false)?);
        assert!(!hit_test.refresh(hwnd, POINT { x: 330, y: 45 }, true, false)?);
        assert_eq!(style(), baseline);

        assert!(hit_test.refresh(hwnd, headroom, false, false)?);
        assert_ne!(style() & transparent, 0);
        assert!(!hit_test.refresh(hwnd, resting, false, false)?);
        assert_eq!(style(), baseline);
        Ok(())
    }

    #[test]
    fn hit_envelope_keeps_gaps_and_headroom_interactive_only_during_hover() {
        let regions: DockHitRegions = serde_json::from_value(serde_json::json!({
            "scale": 1.5,
            "viewport": {"left": 0, "top":0, "right": 400, "bottom": 240},
            "resting": {"left":110,"top":140,"right":290,"bottom":192},
            "expanded": {"left":90,"top":86,"right":310,"bottom":203},
            "shelf": {"shape":"perspective","outline":[[104,158],[296,158],[315,203],[85,203]]},
            "captured":true
        }))
        .unwrap();
        for (x, y) in [(176., 110.), (88., 160.), (176., 210.)] {
            assert_eq!(regions.hit(x, y, false), (false, false));
        }
        let (hit, hovered) = regions.hit(160., 141., false);
        assert!(!pass_through(hit, false));
        for x in 110..290 {
            assert_eq!(regions.hit(x as f64, 145., hovered), (true, true));
            assert_eq!(regions.hit(x as f64, 86., hovered), (true, true));
        }
        let (hit, hovered) = regions.hit(180., 85., hovered);
        assert!(pass_through(hit, false));
        assert_eq!(regions.hit(180., 110., hovered), (false, false));
        assert_eq!(regions.hit(95., 190., false), (true, false));
        assert!(!pass_through(hit, true));
        assert!(regions.captured(true));
        assert!(!regions.captured(false));
    }

    #[test]
    fn capsule_excludes_transparent_rounded_corners() {
        let shelf = Shelf::Capsule {
            bounds: Rect {
                left: 30.,
                top: 70.,
                right: 140.,
                bottom: 114.,
            },
            radius: 22.,
        };
        assert!(!shelf.contains(31., 71.));
        assert!(shelf.contains(31., 92.));
        assert!(shelf.contains(90., 71.));
    }

    #[test]
    fn shelf_wings_do_not_extend_the_icon_hover_at_a_different_height() {
        let regions: DockHitRegions = serde_json::from_value(serde_json::json!({
            "scale": 1.,
            "viewport": {"left":0,"top":0,"right":400,"bottom":240},
            "resting": {"left":110,"top":155,"right":290,"bottom":200},
            "expanded": {"left":80,"top":115,"right":320,"bottom":205},
            "shelf": {"shape":"perspective","outline":[[82,168],[318,168],[344,210],[56,210]]},
            "shelfWave": {"vertical":false,"center":200.,"scale":1.2},
            "captured":false
        }))
        .unwrap();
        for x in [31., 369.] {
            assert_eq!(regions.hit(x, 209., true), (true, true));
            assert_eq!(regions.hit(x, 165., true), (false, false));
        }
        for x in [20., 380.] {
            assert_eq!(regions.hit(x, 209., true), (false, false));
        }
        assert_eq!(regions.hit(319., 145., true), (true, true));
        assert_eq!(regions.hit(321., 145., true), (false, false));
    }
}
