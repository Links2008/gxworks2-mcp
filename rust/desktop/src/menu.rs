use crate::gui::{wide, Window};
use std::path::PathBuf;
use windows_sys::Win32::{
    Foundation::{CloseHandle, FreeLibrary},
    System::{
        LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE},
        Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION},
    },
    UI::WindowsAndMessaging::{
        DestroyMenu, GetMenuItemCount, GetMenuItemID, GetMenuStringW, GetSubMenu, LoadMenuW,
        MF_BYPOSITION,
    },
};

/// Resolve commands from the resource module beside the executable that owns this frame.
/// The same label appears in other editors (e.g. command 2423 is a verify-result CSV).
/// Require the witnessed menu, command ID, parent and leaf labels together.
pub fn resource_command(frame: Window, parents: &[&str], leaves: &[&str]) -> Option<usize> {
    let id = if leaves.contains(&"打开") {
        1024
    } else if leaves.contains(&"保存") {
        1026
    } else if leaves.contains(&"从CSV文件读取") {
        1877
    } else if leaves.contains(&"写入至CSV文件") {
        1878
    } else if leaves.contains(&"转换") {
        1183
    } else if leaves.contains(&"PLC读取") {
        1045
    } else {
        return None;
    };
    let res = if matches!(id, 1877 | 1878) { 134 } else { 128 };
    let parent = image_path(frame)?.parent()?.to_path_buf();
    for dll in [
        "GD2_RC_936.dll",
        "GD2_RC_1252.dll",
        "GD2_RC_932.dll",
        "GD2_RC_950.dll",
        "GD2_RC_949.dll",
    ] {
        let path = parent.join(dll);
        let h = unsafe {
            LoadLibraryExW(
                wide(path.to_str()?).as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
            )
        };
        if h.is_null() {
            continue;
        }
        let menu = unsafe { LoadMenuW(h, res as *const u16) };
        let mut found = false;
        if !menu.is_null() {
            for i in 0..unsafe { GetMenuItemCount(menu) } {
                if !crate::gui::matches_name(&caption(menu, i), parents) {
                    continue;
                }
                let sub = unsafe { GetSubMenu(menu, i) };
                if sub.is_null() {
                    continue;
                }
                for j in 0..unsafe { GetMenuItemCount(sub) } {
                    if unsafe { GetMenuItemID(sub, j) } == id
                        && crate::gui::matches_name(&caption(sub, j), leaves)
                    {
                        found = true;
                        break;
                    }
                }
            }
            unsafe {
                DestroyMenu(menu);
            }
        }
        unsafe {
            FreeLibrary(h);
        }
        if found {
            return Some(id as usize);
        }
    }
    None
}
fn caption(h: windows_sys::Win32::UI::WindowsAndMessaging::HMENU, i: i32) -> String {
    let mut b = [0u16; 256];
    let n = unsafe { GetMenuStringW(h, i as u32, b.as_mut_ptr(), 256, MF_BYPOSITION) };
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}
pub fn image_path(w: Window) -> Option<PathBuf> {
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, w.pid()) };
    if h.is_null() {
        return None;
    }
    let mut b = vec![0u16; 32768];
    let mut len = b.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(h, 0, b.as_mut_ptr(), &mut len) };
    unsafe {
        CloseHandle(h);
    }
    if ok == 0 {
        return None;
    }
    let path = PathBuf::from(String::from_utf16_lossy(&b[..len as usize]));
    path.file_name()?.to_str().and_then(|n| {
        ["GD2.exe", "GPPW2.exe"]
            .iter()
            .any(|s| s.eq_ignore_ascii_case(n))
            .then_some(path.clone())
    })
}
