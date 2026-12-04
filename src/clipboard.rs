//! Puts a file on the clipboard, as copying it in Explorer does.
use std::path::Path;

/// DROPFILES (its size, a point, two flags: the names are wide), then the names, each ended by 0, then 0.
fn payload(file: &Path) -> Vec<u8> {
    let path = file.to_string_lossy();
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    let mut v: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|n| n.to_le_bytes()).collect();
    v.extend(path.encode_utf16().chain([0, 0]).flat_map(|c| c.to_le_bytes()));
    v
}

#[cfg(windows)]
pub fn copy_file(file: &Path) -> bool {
    use windows::Win32::{
        Foundation::{GlobalFree, HANDLE},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        },
    };
    const CF_HDROP: u32 = 15;
    let bytes = payload(file);
    unsafe {
        // Another program may hold it for a moment.
        let open = (0..10).any(|_| {
            let ok = OpenClipboard(None).is_ok();
            if !ok {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            ok
        });
        if !open {
            return false;
        }
        let done = (|| {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).ok()?;
            let at = GlobalLock(memory) as *mut u8;
            if at.is_null() {
                let _ = GlobalFree(Some(memory));
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len());
            let _ = GlobalUnlock(memory);
            // The clipboard owns the memory once this succeeds.
            if EmptyClipboard().is_err() || SetClipboardData(CF_HDROP, Some(HANDLE(memory.0))).is_err() {
                let _ = GlobalFree(Some(memory));
                return None;
            }
            Some(())
        })();
        let _ = CloseClipboard();
        done.is_some()
    }
}

#[cfg(not(windows))]
pub fn copy_file(_: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_file_in_explorers_format() {
        let v = payload(Path::new(r"\\?\C:\Ö b\x.mp4"));
        assert_eq!(v[..20], [20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]);
        let text: Vec<u16> = v[20..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&text).unwrap(), "C:\\Ö b\\x.mp4\0\0");
    }

    /// The real clipboard, but of a private window station: the user's own is not touched.
    /// Alone, because the whole process moves there: `cargo test -- --ignored clipboard`.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn windows_reads_it_back() {
        use windows::Win32::System::{DataExchange::*, StationsAndDesktops::*};
        use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
        use windows::core::PCWSTR;
        unsafe {
            let station = CreateWindowStationW(PCWSTR::null(), 0, 0x37f, None).unwrap();
            SetProcessWindowStation(station).unwrap();
            let file = std::env::temp_dir().join("trimmify ğ.mp4");
            assert!(copy_file(&file));
            OpenClipboard(None).unwrap();
            let h = GetClipboardData(15).unwrap();
            let mut buf = [0u16; 600];
            assert_eq!(DragQueryFileW(HDROP(h.0), u32::MAX, None), 1);
            let n = DragQueryFileW(HDROP(h.0), 0, Some(&mut buf)) as usize;
            assert_eq!(String::from_utf16_lossy(&buf[..n]), file.to_string_lossy());
            CloseClipboard().unwrap();
        }
    }
}
