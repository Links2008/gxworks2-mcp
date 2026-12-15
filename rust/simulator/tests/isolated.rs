#![cfg(windows)]
#[path = "../../desktop/tests/support/fresh_project.rs"]
mod fresh_project;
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
#[ignore = "dedicated GX Works2 1.620 virtual PLC observation on a private desktop"]
fn observe_virtual_cpu() {
    let exe = std::path::PathBuf::from(
        std::env::var_os("GXW_SIM_TEST_EXE").expect("set GXW_SIM_TEST_EXE"),
    );
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        gx_simulator::worker_run("gx_simulator_status", &json!({})).unwrap()["active"],
        false,
        "existing virtual CPU must not be disturbed"
    );
    let input = Desktop(unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS | DESKTOP_ENUMERATE) });
    let initial = frame_pids(input.0);
    let label = format!("GX_RustSimQA_{}", std::process::id());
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
    assert!(!hidden.0.is_null());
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
    let (_app, pid) = spawn(&exe, "", &label, dir.path(), job.0);
    fs::write(
        dir.path().join("owner.json"),
        json!({"pid":pid,"desktop":label}).to_string(),
    )
    .unwrap();
    let (child, _) = spawn(
        &std::env::current_exe().unwrap(),
        "--ignored --exact simulator_worker --nocapture",
        &label,
        dir.path(),
        job.0,
    );
    let rc = unsafe { WaitForSingleObject(child.0, 90000) };
    let mut code = 1;
    unsafe { GetExitCodeProcess(child.0, &mut code) };
    let report = format!(
        "{}\n{}",
        fs::read_to_string(dir.path().join("report.txt")).unwrap_or_default(),
        fs::read_to_string(dir.path().join("status")).unwrap_or_default()
    );
    drop(job);
    assert_eq!(initial, frame_pids(input.0));
    println!("{report}");
    assert_eq!(rc, 0, "{report}");
    assert_eq!(code, 0, "{report}");
}
#[derive(Clone, Debug)]
struct W {
    h: HWND,
    pid: u32,
    id: i32,
    class: String,
    title: String,
    visible: bool,
}
fn wtext(h: HWND) -> String {
    let mut b = [0u16; 8000];
    let n = unsafe { GetWindowTextW(h, b.as_mut_ptr(), b.len() as i32) };
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}
unsafe extern "system" fn observe(h: HWND, param: isize) -> i32 {
    let mut class = [0u16; 256];
    let n = GetClassNameW(h, class.as_mut_ptr(), 256);
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    (*(param as *mut Vec<W>)).push(W {
        h,
        pid,
        id: GetDlgCtrlID(h),
        class: String::from_utf16_lossy(&class[..n.max(0) as usize]),
        title: wtext(h),
        visible: IsWindowVisible(h) != 0,
    });
    1
}
fn wins(parent: Option<HWND>) -> Vec<W> {
    let mut v = vec![];
    let p = &mut v as *mut _ as isize;
    unsafe {
        if let Some(h) = parent {
            EnumChildWindows(h, Some(observe), p);
        } else {
            EnumDesktopWindows(GetThreadDesktop(GetCurrentThreadId()), Some(observe), p);
        }
    }
    v
}
fn transfer_log(h: HWND) -> String {
    let mut b = [0u16; 8192];
    let mut n = 0;
    unsafe {
        SendMessageTimeoutW(
            h,
            WM_GETTEXT,
            b.len(),
            b.as_mut_ptr() as isize,
            SMTO_ABORTIFHUNG,
            1500,
            &mut n,
        );
    }
    String::from_utf16_lossy(&b[..n.min(b.len())])
}
fn log(msg: &str) {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("report.txt")
        .unwrap();
    writeln!(f, "{msg}").unwrap();
}
#[test]
#[ignore = "internal isolated child"]
fn simulator_worker() {
    std::panic::set_hook(Box::new(|info| {
        log(&format!(
            "child failure: {info}; windows: {:?}",
            wins(None)
                .into_iter()
                .filter(|w| w.visible)
                .map(|w| (w.pid, w.class, w.title))
                .collect::<Vec<_>>()
        ));
    }));
    let owner: Value = serde_json::from_slice(&fs::read("owner.json").unwrap()).unwrap();
    let pid = owner["pid"].as_u64().unwrap() as u32;
    let here = desktop_name(unsafe { GetThreadDesktop(GetCurrentThreadId()) });
    let input = Desktop(unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) });
    assert_eq!(here, owner["desktop"]);
    assert_ne!(here, desktop_name(input.0));
    let start = Instant::now();
    while frame_pids(unsafe { GetThreadDesktop(GetCurrentThreadId()) }) != [pid] {
        assert!(start.elapsed() < Duration::from_secs(35));
        thread::sleep(Duration::from_millis(100));
    }
    let folder = std::env::current_dir().unwrap();
    fresh_project::fresh_test_project(pid, &folder);
    std::env::set_var("GXWORKS2_MCP_HOME", folder.join("workspace"));
    let prepared = gx_author::call(
        "gx_program_prepare",
        &json!({"name":"simtest","cpu":"FX3U","il":"LD X000\nOUT M32\nLD M8000\nDMOV K74565 D8340\nLD M8000\nDMOV K-70000 D8350\nLD M8000\nDMOV K305419896 D8510\nLDD= D8340 K74565\nOUT M33\nLDD< D8350 K0\nOUT M34\nLD M8000\nBMOV D8000 D100 K512\nLD M8000\nMOV K12345 D700\nEND"}),
    )
    .unwrap()
    .unwrap();
    assert_eq!(prepared["prepared"], true, "{prepared}");
    for (name, args) in [
        (
            "gx_import_csv",
            json!({"csv_path":prepared["csv"],"title_hint":"fresh-test","confirm":true}),
        ),
        ("gx_compile_csv", json!({"title_hint":"fresh-test"})),
        (
            "gx_verify_import",
            json!({"name":"simtest","title_hint":"fresh-test"}),
        ),
        ("gx_save_project", json!({"title_hint":"fresh-test"})),
    ] {
        let reply = gx_desktop::call(name, &args).unwrap().unwrap();
        log(&format!("{name}: {reply}"));
        assert!(reply.get("error").is_none());
        if name == "gx_verify_import" {
            assert_eq!(reply["verified"], true);
        }
    }
    assert!(
        wins(None).iter().any(|w| w.pid == pid
            && w.class == "GXW2FrameWnd"
            && w.title.to_lowercase().contains("fresh-test.gxw")),
        "owned test project"
    );
    assert_eq!(
        frame_pids(unsafe { GetThreadDesktop(GetCurrentThreadId()) }),
        [pid]
    );
    assert_eq!(
        gx_simulator::worker_run("gx_simulator_status", &json!({})).unwrap()["active"],
        false
    );
    let done = Instant::now();
    loop {
        let dialogs: Vec<_> = wins(None)
            .into_iter()
            .filter(|w| w.pid == pid && w.class == "#32770" && w.visible)
            .collect();
        if dialogs.is_empty() {
            break;
        }
        for dlg in dialogs {
            let controls = wins(Some(dlg.h));
            let content = controls
                .iter()
                .filter(|w| w.class == "Static")
                .map(|w| transfer_log(w.h))
                .collect::<Vec<_>>();
            assert!(
                content.iter().any(|s| s.contains("是否启用设置并保存")),
                "unexpected owned save dialog: {content:?}"
            );
            let no = controls
                .iter()
                .find(|w| w.id == 7 && w.class == "Button" && w.title == "否(&N)")
                .unwrap();
            unsafe {
                PostMessageW(no.h, BM_CLICK, 0, 0);
            }
        }
        assert!(done.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(120));
    }
    log("Bound dedicated GXW window; launching virtual CPU.");
    // All mutations are restricted to this disposable GX project and this unique
    // simulated CPU. Leave the virtual switch in STOP, then shut down normally.
    let call = |tool: &str, args: Value| {
        let result = gx_simulator::call(tool, &args).unwrap().unwrap();
        log(&format!("{tool}: {result}"));
        result
    };
    let started = call("gx_simulator_start", json!({"confirm":true}));
    assert_eq!(started["transferConfirmed"], true, "{started}");
    let target = started["pid"].clone();
    struct Simulation<'a>(&'a dyn Fn(&str, Value) -> Value, Value);
    impl Drop for Simulation<'_> {
        fn drop(&mut self) {
            if (self.0)("gx_simulator_status", json!({}))["pid"] == self.1 {
                let _ = (self.0)("gx_simulator_stop", json!({"confirm":true}));
            }
        }
    }
    let cleanup = Simulation(&call, target.clone());
    let run = call(
        "gx_simulator_control",
        json!({"confirm":true,"action":"run"}),
    );
    assert_eq!(run["runState"], "run");
    assert_eq!(run["pid"], target);
    let baseline = call(
        "gx_simulator_read",
        json!({"devices":["X0","X1","M32","M8000","D0","TN0","CN200"]}),
    );
    assert_eq!(baseline["pid"], target);
    assert_eq!(baseline["values"]["M8000"], 1);
    // The disposable ladder mirrors all special registers into D100..D611.
    // Compare in RUN: STOP can clear ordinary D registers. The clock and scan
    // registers can change between the BMOV scan and the two sampled words.
    thread::sleep(Duration::from_millis(400));
    let typed = call(
        "gx_simulator_read",
        json!({"devices":["D700","D8340","D8350","D8510","D8511","D610","D611","D440","D450"],
        "types":{"D8510":"uint32","D610":"uint32","D8340":"uint32","D8350":"int32","D440":"uint32","D450":"int32"}}),
    );
    assert_eq!(typed["pid"], target);
    assert_eq!(typed["values"]["D700"], 12345);
    for (dev, value) in [
        ("D8340", 74565),
        ("D440", 74565),
        ("D8350", -70000),
        ("D8510", 305419896),
        ("D8511", 4660),
        ("D610", 305419896),
        ("D611", 4660),
        ("D450", -70000),
    ] {
        assert_eq!(typed["values"][dev], value, "{dev}: {typed}");
    }
    for round in 0..2 {
        let mut nonzero = Vec::new();
        let mut different = Vec::new();
        for start in (0..512).step_by(128) {
            let devices: Vec<_> = (start..start + 128)
                .flat_map(|n| [format!("D{}", 100 + n), format!("D{}", 8000 + n)])
                .collect();
            let sample = gx_simulator::call("gx_simulator_read", &json!({"devices":devices}))
                .unwrap()
                .unwrap();
            assert_eq!(sample["pid"], target, "{sample}");
            for n in start..start + 128 {
                let mirror = sample["values"][format!("D{}", 100 + n)].as_u64().unwrap();
                let direct = sample["values"][format!("D{}", 8000 + n)].as_u64().unwrap();
                if direct != 0 {
                    nonzero.push(8000 + n);
                }
                if direct != mirror {
                    different.push(8000 + n);
                }
            }
        }
        log(&format!(
            "D8000 mirror round={round} words=512 nonzero={nonzero:?} different={different:?}"
        ));
        assert!(nonzero.contains(&8001));
        assert!(
            different.iter().all(|n| (8010..=8019).contains(n)),
            "{different:?}"
        );
        thread::sleep(Duration::from_millis(1100));
    }
    let steps = json!([{"inputs":{"X0":0,"X1":0},"expect":{"M32":0}},
    {"inputs":{"X0":1},"expect":{"X0":1,"M32":1},"hold_ms":80},
    {"inputs":{"X0":0},"expect":{"X0":0,"M32":0}}]);
    let checked = call(
        "gx_simulator_verify",
        json!({"confirm":true,"steps":steps,"forbid":[{"M8000":0,"M32":1}],"project_name":"simtest"}),
    );
    assert_eq!(checked["ok"], true, "{checked}");
    assert_eq!(checked["pid"], target);
    assert!(checked["archiveEvidenceId"].is_string());
    let pressed = call(
        "gx_simulator_press",
        json!({"confirm":true,"device":"X1","duration_ms":75}),
    );
    assert_eq!(pressed["pid"], target);
    assert_eq!(pressed["released"], true);
    let get = call("gx_simulator_read", json!({"devices":["X1","M32","M8000"]}));
    assert_eq!(get["values"], json!({"X1":0,"M32":0,"M8000":1}));
    let input = call(
        "gx_simulator_inputs",
        json!({"confirm":true,"values":{"X1":1}}),
    );
    assert_eq!(input["values"]["X1"], 1);
    assert_eq!(
        call(
            "gx_simulator_inputs",
            json!({"confirm":true,"values":{"X1":0}})
        )["values"]["X1"],
        0
    );
    let diagnostic = gx_simulator::diagnose(&json!({"name":"simtest","device":"M32"}));
    assert_eq!(diagnostic["status"], "blocked", "{diagnostic}");
    assert_eq!(diagnostic["sampling"]["pid"], target);
    for (device, expected) in [("M33", 74565), ("M34", -70000)] {
        let d = gx_simulator::diagnose(&json!({"name":"simtest","device":device}));
        assert_eq!(d["sampling"]["pid"], target, "{d}");
        assert_eq!(d["writers"][0]["evidence"]["leftActual"], expected, "{d}");
        assert_eq!(d["status"], "active", "{d}");
        log(&format!("Live diagnosis {device}: {expected} active"));
    }
    let stopped = call(
        "gx_simulator_control",
        json!({"confirm":true,"action":"stop"}),
    );
    assert_eq!(stopped["runState"], "stop");
    assert_eq!(stopped["cpuSwitch"], "stop");
    let end = call("gx_simulator_stop", json!({"confirm":true}));
    assert_eq!(end["active"], false, "{end}");
    drop(cleanup);
}
