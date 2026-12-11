//! The window menu (Restore, Move, Size, Minimize, Maximize, Close) of the main
//! window. The window has no native title bar, so Windows does not open this menu
//! by itself when the bar is right-clicked or Alt+Space is pressed; the page asks
//! for it and this module shows the system menu Windows keeps for the window.

use tauri::WebviewWindow;

/// Where the menu opens: at the pointer, or at a point of the page given in CSS pixels.
#[derive(Clone, Copy, Debug, serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MenuPoint {
    pub x: f64,
    pub y: f64,
}

/// A page point the menu may open at: finite and inside a sane window size.
pub fn valid_point(point: MenuPoint) -> bool {
    const LIMIT: f64 = 100_000.0;
    point.x.is_finite()
        && point.y.is_finite()
        && (0.0..=LIMIT).contains(&point.x)
        && (0.0..=LIMIT).contains(&point.y)
}

/// Shows the system menu on the window's own thread; the chosen command is posted back
/// to the window as WM_SYSCOMMAND, so Close still goes through the normal close request.
pub fn show(window: &WebviewWindow, at: Option<MenuPoint>) -> Result<(), ()> {
    #[cfg(windows)]
    {
        let handle = window.hwnd().map_err(|_| ())?.0 as isize;
        if handle == 0 {
            return Err(());
        }
        let scale = window.scale_factor().map_err(|_| ())?;
        let offset = at.map(|point| {
            (
                (point.x * scale).round() as i32,
                (point.y * scale).round() as i32,
            )
        });
        window
            .run_on_main_thread(move || track(handle, offset))
            .map_err(|_| ())
    }
    #[cfg(not(windows))]
    {
        let _ = (window, at);
        Err(())
    }
}

#[cfg(windows)]
fn track(handle: isize, offset: Option<(i32, i32)>) {
    use windows_sys::Win32::Foundation::{HWND, POINT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnableMenuItem, GetCursorPos, GetSystemMenu, IsIconic, IsZoomed, MF_BYCOMMAND, MF_ENABLED,
        MF_GRAYED, PostMessageW, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_MOVE, SC_RESTORE, SC_SIZE,
        SetForegroundWindow, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN,
        TrackPopupMenu, WM_SYSCOMMAND,
    };
    let hwnd = handle as HWND;
    // SAFETY: FFI boundary (#8). This runs on the thread that owns the window. The HWND
    // comes from Tauri and is only passed back to Win32; the menu handle belongs to
    // the window and is not destroyed here. `point` is initialized, aligned and
    // writable for each call; Win32 keeps no pointer to it.
    unsafe {
        let menu = GetSystemMenu(hwnd, 0);
        if menu.is_null() {
            return;
        }
        let maximized = IsZoomed(hwnd) != 0;
        let minimized = IsIconic(hwnd) != 0;
        // Windows sets these states itself only for a menu it opens; this one is opened here.
        for (command, enabled) in [
            (SC_RESTORE, maximized || minimized),
            (SC_MOVE, !maximized),
            (SC_SIZE, !maximized && !minimized),
            (SC_MINIMIZE, !minimized),
            (SC_MAXIMIZE, !maximized),
            (SC_CLOSE, true),
        ] {
            EnableMenuItem(
                menu,
                command,
                MF_BYCOMMAND | if enabled { MF_ENABLED } else { MF_GRAYED },
            );
        }
        let mut point = POINT { x: 0, y: 0 };
        match offset {
            Some((x, y)) => {
                point = POINT { x, y };
                if ClientToScreen(hwnd, &mut point) == 0 {
                    return;
                }
            }
            None => {
                if GetCursorPos(&mut point) == 0 {
                    return;
                }
            }
        }
        // A menu of a window that is not in front would not close on a click elsewhere.
        SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_TOPALIGN,
            point.x,
            point.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        if chosen != 0 {
            PostMessageW(hwnd, WM_SYSCOMMAND, chosen as usize, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MenuPoint, valid_point};

    #[test]
    fn menu_points_must_be_finite_and_inside_the_window_range() {
        assert!(valid_point(MenuPoint { x: 0.0, y: 40.0 }));
        assert!(valid_point(MenuPoint {
            x: 1200.5,
            y: 800.0
        }));
        assert!(!valid_point(MenuPoint { x: -1.0, y: 0.0 }));
        assert!(!valid_point(MenuPoint {
            x: f64::NAN,
            y: 0.0
        }));
        assert!(!valid_point(MenuPoint {
            x: 0.0,
            y: f64::INFINITY
        }));
        assert!(!valid_point(MenuPoint { x: 0.0, y: 1e9 }));
    }
}
