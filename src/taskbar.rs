//! Export progress on the Windows taskbar button.
use gpui::Window;

#[cfg(windows)]
pub fn set(window: &Window, percent: Option<f64>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{ITaskbarList3, TBPF_NOPROGRESS, TBPF_NORMAL, TaskbarList},
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let hwnd = HWND(h.hwnd.get() as *mut _);
    // GPUI initialises COM on the UI thread.
    unsafe {
        let Ok(list) = CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER) else {
            return;
        };
        let _ = match percent {
            Some(p) => list
                .SetProgressState(hwnd, TBPF_NORMAL)
                .and_then(|_| list.SetProgressValue(hwnd, p.clamp(0., 100.) as u64, 100)),
            None => list.SetProgressState(hwnd, TBPF_NOPROGRESS),
        };
    }
}

#[cfg(not(windows))]
pub fn set(_: &Window, _: Option<f64>) {}
