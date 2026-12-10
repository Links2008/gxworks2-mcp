#![cfg(windows)]
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND},
    System::{JobObjects::*, StationsAndDesktops::*, Threading::*},
    UI::WindowsAndMessaging::*,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Desktop(HDESK);
impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            CloseDesktop(self.0);
        }
    }
}
fn desktop_name(h: HDESK) -> String {
    let mut name = [0u16; 256];
    let mut size = 0;
    assert_ne!(
        unsafe {
            GetUserObjectInformationW(
                h as HANDLE,
                UOI_NAME,
                name.as_mut_ptr().cast(),
                512,
                &mut size,
            )
        },
        0
    );
    String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap()])
}
fn spawn(exe: &Path, args: &str, desktop: &str, dir: &Path, job: HANDLE) -> (Handle, u32) {
    let file = exe.to_str().unwrap();
    assert!(!file.contains('"'));
    let mut cmd = wide(&format!("\"{file}\" {args}"));
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of_val(&startup) as u32;
    let mut full = wide(&format!(r"WinSta0\{desktop}"));
    startup.lpDesktop = full.as_mut_ptr();
    let ok = unsafe {
        CreateProcessW(
            wide(file).as_ptr(),
            cmd.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_SUSPENDED | CREATE_NO_WINDOW,
            std::ptr::null(),
            wide(dir.to_str().unwrap()).as_ptr(),
            &startup,
            &mut pi,
        )
    };
    assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
    let proc = Handle(pi.hProcess);
    let thread = Handle(pi.hThread);
    if unsafe { AssignProcessToJobObject(job, proc.0) } == 0 {
        unsafe { TerminateProcess(proc.0, 1) };
        panic!("could not bind owned test process to job")
    }
    assert_ne!(unsafe { ResumeThread(thread.0) }, u32::MAX);
    (proc, pi.dwProcessId)
}
unsafe extern "system" fn frames(h: HWND, param: isize) -> i32 {
    let mut class = [0u16; 128];
    let n = unsafe { GetClassNameW(h, class.as_mut_ptr(), 128) };
    if String::from_utf16_lossy(&class[..n.max(0) as usize]) == "GXW2FrameWnd"
        && unsafe { IsWindowVisible(h) } != 0
    {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(h, &mut pid);
            (*(param as *mut Vec<u32>)).push(pid)
        }
    }
    1
}
fn frame_pids(h: HDESK) -> Vec<u32> {
    let mut v = vec![];
    unsafe { EnumDesktopWindows(h, Some(frames), &mut v as *mut _ as isize) };
    v.sort();
    v
}
#[test]
#[ignore = "starts only an owned GX Works2 instance on a separate desktop; set GXW_UI_TEST_EXE"]
fn isolated_desktop() {
    let app = std::env::var_os("GXW_UI_TEST_EXE").expect("GXW_UI_TEST_EXE");
    let exe = Path::new(&app);
    let dir = tempfile::tempdir().unwrap();
    let label = format!("GX_RUST_DESK_{}", std::process::id());
    let input = Desktop(unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS | DESKTOP_ENUMERATE) });
    assert!(!input.0.is_null());
    let original = frame_pids(input.0);
    let hidden = Desktop(unsafe {
        CreateDesktopW(
            wide(&label).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            0x1ff,
            std::ptr::null(),
        )
    });
    assert!(!hidden.0.is_null(), "{}", std::io::Error::last_os_error());
    assert_ne!(desktop_name(hidden.0), desktop_name(input.0));
    let job = Handle(unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) });
    assert!(!job.0.is_null());
    let mut lim: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    lim.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    assert_ne!(
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &lim as *const _ as _,
                std::mem::size_of_val(&lim) as u32,
            )
        },
        0
    );
    let (_app, pid) = spawn(exe, "", &label, dir.path(), job.0);
    fs::write(
        dir.path().join("owner.json"),
        json!({"desktop":label,"pid":pid}).to_string(),
    )
    .unwrap();
    let (child, _) = spawn(
        &std::env::current_exe().unwrap(),
        "--ignored --exact isolated_worker --nocapture",
        &label,
        dir.path(),
        job.0,
    );
    let rc = unsafe { WaitForSingleObject(child.0, 90000) };
    assert_eq!(
        rc,
        0,
        "isolated GUI test timed out; stage: {:?}",
        fs::read_to_string(dir.path().join("status"))
    );
    let mut code = 0;
    unsafe { GetExitCodeProcess(child.0, &mut code) };
    let msg = fs::read_to_string(dir.path().join("status")).unwrap_or_default();
    drop(job);
    assert_eq!(frame_pids(input.0), original);
    assert_eq!(code, 0, "worker: {msg}");
    println!("{msg}");
}
#[path = "support/fresh_project.rs"]
mod fresh_project;
use fresh_project::{class, descendants, fresh_test_project, hwnd, title};

#[test]
#[ignore = "internal subprocess of isolated_desktop"]
fn isolated_worker() {
    std::panic::set_hook(Box::new(|info| {
        let old = fs::read_to_string("status").unwrap_or_default();
        let _ = fs::write("status", format!("{old}\n{info}"));
    }));
    let owner: Value = serde_json::from_slice(
        &fs::read("owner.json").expect("run isolated_desktop, not the worker directly"),
    )
    .unwrap();
    let target = owner["pid"].as_u64().unwrap() as u32;
    let desk = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
    let input = Desktop(unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) });
    assert!(!input.0.is_null());
    assert_eq!(desktop_name(desk), owner["desktop"].as_str().unwrap());
    assert_ne!(desktop_name(desk), desktop_name(input.0));
    fs::write("status", "waiting for owned GX window").unwrap();
    let deadline = Instant::now() + Duration::from_secs(35);
    while frame_pids(desk) != vec![target] {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(200))
    }
    let folder = std::env::current_dir().unwrap();
    std::env::set_var("GXWORKS2_MCP_HOME", folder.join("workspace"));
    let mut records = vec![];
    let mut invoke = |name: &str, args: Value| -> Value {
        assert_eq!(frame_pids(desk), vec![target]);
        fs::write("status", format!("calling {name}; previous={records:?}")).unwrap();
        let r = gx_desktop::call(name, &args).unwrap().unwrap();
        records.push((name.to_owned(), r.clone()));
        fs::write("status", serde_json::to_string(&records).unwrap()).unwrap();
        if r.get("error").is_some() {
            let d = hwnd(target, "#32770");
            let mut extra = Vec::new();
            if !d.is_null() {
                extra.push(title(d));
                extra.extend(
                    descendants(d)
                        .into_iter()
                        .filter(|h| matches!(class(*h).as_str(), "Static" | "Button"))
                        .map(title),
                );
            }
            panic!("{name}: {r}; remaining dialog: {extra:?}")
        }
        r
    };
    let status = invoke("gx_workspace_status", json!({}));
    assert_eq!(status["process"]["running"], true);
    fresh_test_project(target, &folder);
    let prepared = gx_author::call(
        "gx_program_prepare",
        &json!({"name":"test","cpu":"FX3U","il":"LD X000\nOUT M32\nEND"}),
    )
    .unwrap()
    .unwrap();
    assert_eq!(prepared["prepared"], true);
    let imported = invoke(
        "gx_import_csv",
        json!({"csv_path":prepared["csv"],"title_hint":"fresh-test","confirm":true}),
    );
    assert_eq!(imported["content_verified"], false);
    let compiled = invoke("gx_compile_csv", json!({"title_hint":"fresh-test"}));
    assert_eq!(compiled["ok"], true);
    let verified = invoke(
        "gx_verify_import",
        json!({"name":"test","title_hint":"fresh-test"}),
    );
    assert_eq!(verified["verified"], true, "{verified}");
    let saved = invoke("gx_save_project", json!({"title_hint":"fresh-test"}));
    if saved["needsUserConfirmation"] == true {
        assert!(saved["prompt"]
            .as_str()
            .is_some_and(|s| s.contains("是否启用设置并保存")));
        let dlg = hwnd(target, "#32770");
        assert!(!dlg.is_null());
        let no = unsafe { GetDlgItem(dlg, 7) };
        assert!(!no.is_null() && title(no) == "否(&N)");
        unsafe { PostMessageW(no, BM_CLICK, 0, 0) };
    } else {
        assert_eq!(saved["ok"], true)
    }
    let path = folder.join("fresh-test.gxw");
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let inv = gxw_reader::call("gx_gxw_inventory", &json!({"path":path}))
            .unwrap()
            .unwrap();
        if inv["programStructure"].as_array().is_some_and(|r| {
            r.iter()
                .any(|b| b["name"] == "MAIN.res" && b["decode"]["il"] == "LD X0\nOUT M32\nEND")
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "saved GXW readback: {inv}");
        thread::sleep(Duration::from_millis(150));
    }
    let main = hwnd(target, "GXW2FrameWnd");
    assert!(!main.is_null());
    unsafe { PostMessageW(main, WM_COMMAND, 1025, 0) };
    let deadline = Instant::now() + Duration::from_secs(8);
    while title(main).contains("fresh-test") {
        assert!(Instant::now() < deadline, "close test project");
        thread::sleep(Duration::from_millis(100));
    }
    let reopened = invoke("gx_open_project", json!({"path":path}));
    assert!(
        reopened["ok"] == true
            || reopened["needsUserConfirmation"] == true
                && reopened["prompt"]
                    .as_str()
                    .is_some_and(|s| s.contains("是否打开该工程"))
    );
    fs::write(
        "status",
        serde_json::to_string(
            &json!({"savedMainReadback":"LD X0\nOUT M32\nEND","records":records}),
        )
        .unwrap(),
    )
    .unwrap();
}
