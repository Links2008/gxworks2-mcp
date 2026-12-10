use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::{StationsAndDesktops::*, Threading::*},
    UI::WindowsAndMessaging::*,
};
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
pub fn hwnd(pid: u32, class: &str) -> HWND {
    let mut result = (pid, class, Vec::<HWND>::new());
    unsafe extern "system" fn cb(h: HWND, lp: isize) -> i32 {
        let data = unsafe { &mut *(lp as *mut (u32, &str, Vec<HWND>)) };
        let mut pid = 0;
        let mut b = [0u16; 128];
        let n = unsafe { GetClassNameW(h, b.as_mut_ptr(), 128) };
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if pid == data.0
            && unsafe { IsWindowVisible(h) } != 0
            && String::from_utf16_lossy(&b[..n.max(0) as usize]) == data.1
        {
            data.2.push(h)
        }
        1
    }
    unsafe {
        EnumDesktopWindows(
            GetThreadDesktop(GetCurrentThreadId()),
            Some(cb),
            &mut result as *mut _ as isize,
        )
    };
    if result.2.len() == 1 {
        result.2[0]
    } else {
        std::ptr::null_mut()
    }
}
fn bounded<T>(desc: &str, f: impl Fn() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t.elapsed() < Duration::from_secs(12), "{desc}");
        thread::sleep(Duration::from_millis(100))
    }
}
pub fn descendants(h: HWND) -> Vec<HWND> {
    unsafe extern "system" fn cb(h: HWND, p: isize) -> i32 {
        if unsafe { IsWindowVisible(h) } != 0 {
            unsafe { (*(p as *mut Vec<HWND>)).push(h) }
        }
        1
    }
    let mut v = vec![];
    unsafe { EnumChildWindows(h, Some(cb), &mut v as *mut _ as isize) };
    v
}
fn msg(h: HWND, m: u32, w: usize, l: isize) -> usize {
    let mut result = 0;
    assert_ne!(
        unsafe { SendMessageTimeoutW(h, m, w, l, SMTO_ABORTIFHUNG, 1000, &mut result) },
        0
    );
    result
}
pub fn title(h: HWND) -> String {
    let mut v = [0u16; 512];
    let mut n = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            h,
            WM_GETTEXT,
            512,
            v.as_mut_ptr() as isize,
            SMTO_ABORTIFHUNG,
            1000,
            &mut n,
        )
    };
    if ok == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&v[..n.min(512)])
}
pub fn class(h: HWND) -> String {
    let mut v = [0u16; 80];
    let n = unsafe { GetClassNameW(h, v.as_mut_ptr(), 80) };
    String::from_utf16_lossy(&v[..n.max(0) as usize])
}
fn select_choice(d: HWND, choices: &[&str]) -> bool {
    for h in descendants(d)
        .into_iter()
        .filter(|h| class(*h) == "ComboBox")
    {
        for choice in choices {
            let index = msg(
                h,
                CB_FINDSTRINGEXACT,
                usize::MAX,
                wide(choice).as_ptr() as isize,
            );
            if index >= msg(h, CB_GETCOUNT, 0, 0) || index > 65535 {
                continue;
            }
            if title(h) == *choice {
                return true;
            }
            assert_eq!(msg(h, CB_SETCURSEL, index, 0), index);
            unsafe {
                msg(
                    GetParent(h),
                    WM_COMMAND,
                    ((CBN_SELCHANGE as usize) << 16) | GetDlgCtrlID(h) as usize,
                    h as isize,
                );
            }
            return true;
        }
    }
    false
}
pub fn fresh_test_project(target: u32, folder: &Path) {
    let main = hwnd(target, "GXW2FrameWnd");
    assert!(!main.is_null());
    assert!(hwnd(target, "#32770").is_null());
    // Command 1023 is the New Project item in menu resource 128 of 1.620W.
    unsafe { PostMessageW(main, WM_COMMAND, 1023, 0) };
    let d = bounded("new project dialog", || {
        let h = hwnd(target, "#32770");
        (!h.is_null()).then_some(h)
    });
    fs::write(
        "status",
        format!(
            "new project: {} {:?}",
            title(d),
            descendants(d)
                .iter()
                .filter(|h| class(**h) == "ComboBox")
                .map(|h| title(*h))
                .collect::<Vec<_>>()
        ),
    )
    .unwrap();
    assert!(matches!(title(d).as_str(), "新建" | "新建工程"));
    assert!(select_choice(d, &["FXCPU"]));
    fs::write(
        "status",
        format!(
            "new FX series selected: {:?}",
            descendants(d)
                .iter()
                .filter(|h| class(**h) == "ComboBox")
                .map(|h| {
                    let count = msg(*h, CB_GETCOUNT, 0, 0);
                    (
                        title(*h),
                        (0..count.min(100))
                            .map(|i| {
                                let len = msg(*h, CB_GETLBTEXTLEN, i, 0);
                                if len > 512 {
                                    return String::new();
                                }
                                let mut buf = vec![0u16; len + 1];
                                let n = msg(*h, CB_GETLBTEXT, i, buf.as_mut_ptr() as isize);
                                String::from_utf16_lossy(&buf[..n.min(len)])
                            })
                            .collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>()
        ),
    )
    .unwrap();
    assert!(select_choice(d, &["FX3U/FX3UC", "FX3U(C)", "FX3U"]));
    assert!(select_choice(d, &["简单工程"]));
    assert!(select_choice(d, &["梯形图"]));
    let button = unsafe { GetDlgItem(d, 1) };
    assert!(!button.is_null() && title(button) == "确定");
    unsafe { PostMessageW(button, BM_CLICK, 0, 0) };
    bounded("new program", || {
        let t = title(main);
        (t.contains("MAIN") || t.contains("[PRG]")).then_some(())
    });
    fs::write("status", format!("fresh project {}", title(main))).unwrap();
    // Use the native Save As route on the new unnamed engineering project.
    unsafe { PostMessageW(main, WM_COMMAND, 1027, 0) };
    let (dialog, edit, ok) = bounded("save-as editor", || {
        let dlg = hwnd(target, "#32770");
        if dlg.is_null() {
            return None;
        }
        let fields: Vec<_> = descendants(dlg)
            .into_iter()
            .filter(|h| class(*h) == "Edit" && unsafe { GetDlgCtrlID(*h) } == 1148)
            .collect();
        let ok = unsafe { GetDlgItem(dlg, 1) };
        (fields.len() == 1 && !ok.is_null()).then(|| (dlg, fields[0], ok))
    });
    let path = folder.join("fresh-test.gxw");
    let p = path.to_str().unwrap();
    assert_ne!(msg(edit, WM_SETTEXT, 0, wide(p).as_ptr() as isize), 0);
    assert_eq!(title(edit), p);
    unsafe { PostMessageW(ok, BM_CLICK, 0, 0) };
    bounded("saved new program", || {
        let h = hwnd(target, "#32770");
        if !h.is_null() {
            let controls = descendants(h)
                .into_iter()
                .filter(|w| {
                    matches!(
                        class(*w).as_str(),
                        "Edit" | "Button" | "Static" | "ComboBox"
                    )
                })
                .map(|w| (unsafe { GetDlgCtrlID(w) }, class(w), title(w)))
                .collect::<Vec<_>>();
            fs::write(
                "status",
                format!("save-as dialog {} {controls:?}", title(h)),
            )
            .unwrap();
            // The fixture may be saved using the current GX setting. Decline the offer
            // to change the user's global security-check configuration.
            if controls
                .iter()
                .any(|(_, c, t)| c == "Static" && t.contains("是否启用设置并保存"))
            {
                let no = unsafe { GetDlgItem(h, 7) };
                if !no.is_null() && title(no) == "否(&N)" {
                    unsafe { PostMessageW(no, BM_CLICK, 0, 0) };
                }
            }
        } else {
            fs::write(
                "status",
                format!(
                    "after save: {}; files {:?}",
                    title(main),
                    fs::read_dir(folder)
                        .unwrap()
                        .flatten()
                        .map(|e| e.file_name())
                        .collect::<Vec<_>>()
                ),
            )
            .unwrap();
        }
        (path.is_file() && unsafe { IsWindow(dialog) } == 0).then_some(())
    });
    fs::write("status", format!("new project saved: {}", title(main))).unwrap();
}
