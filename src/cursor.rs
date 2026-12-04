//! Diagonal resize arrows. GPUI on Windows draws `ResizeUpLeftDownRight` and
//! `ResizeUpRightDownLeft` as the plain arrow, so the window answers WM_SETCURSOR itself while
//! one is wanted.
use crate::crop::Grip;
use gpui::Window;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// 0: GPUI's own cursor, 1: ↖↘, 2: ↗↙.
static DIAGONAL: AtomicU8 = AtomicU8::new(0);

/// The diagonal arrow for a corner grip.
pub fn of(grip: Grip) -> u8 {
    match grip {
        Grip::Edge { left, right, top, bottom } if (left || right) && (top || bottom) => {
            if left == top { 1 } else { 2 }
        }
        _ => 0,
    }
}

/// Shows the arrow for `which` (see `of`) over the window, or GPUI's cursor again with 0.
pub fn diagonal(window: &Window, which: u8) {
    imp::install(window);
    if DIAGONAL.swap(which, Relaxed) != which && which != 0 {
        imp::show(which);
    }
}

#[cfg(windows)]
mod imp {
    use super::DIAGONAL;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::{
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::{HTCLIENT, IDC_SIZENESW, IDC_SIZENWSE, LoadCursorW, SetCursor, WM_SETCURSOR},
        },
    };

    static INSTALLED: AtomicBool = AtomicBool::new(false);

    pub fn install(window: &gpui::Window) {
        if INSTALLED.load(Relaxed) {
            return;
        }
        let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
        let hwnd = HWND(h.hwnd.get() as *mut _);
        if unsafe { SetWindowSubclass(hwnd, Some(proc), 0x0f7c, 0) }.as_bool() {
            INSTALLED.store(true, Relaxed);
        }
    }

    pub fn show(which: u8) {
        let name = if which == 1 { IDC_SIZENWSE } else { IDC_SIZENESW };
        if let Ok(c) = unsafe { LoadCursorW(None, name) } {
            unsafe { SetCursor(Some(c)) };
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        let which = DIAGONAL.load(Relaxed);
        if msg == WM_SETCURSOR && which != 0 && (l.0 & 0xffff) as u32 == HTCLIENT {
            show(which);
            return LRESULT(1);
        }
        unsafe { DefSubclassProc(hwnd, msg, w, l) }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn install(_: &gpui::Window) {}
    pub fn show(_: u8) {}
}
