//! A dedicated desktop and job for each editor pass. Never attach to a user window.
use super::{json, Res, Value};
use std::{
    fs,
    path::Path,
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FreeLibrary, HANDLE, HWND, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::*, JobObjects::*, LibraryLoader::*, StationsAndDesktops::*,
        Threading::*,
    },
    UI::WindowsAndMessaging::*,
};
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn pause(ms: u64) {
    thread::sleep(Duration::from_millis(ms))
}
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Desk(HDESK);
impl Drop for Desk {
    fn drop(&mut self) {
        unsafe {
            CloseDesktop(self.0);
        }
    }
}
fn label(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|v| *v == 0).unwrap_or(b.len())])
}
fn deskname(d: HDESK) -> Res<String> {
    let mut buf = [0; 256];
    let mut size = 0;
    if d.is_null()
        || unsafe {
            GetUserObjectInformationW(
                d as HANDLE,
                UOI_NAME,
                buf.as_mut_ptr().cast(),
                512,
                &mut size,
            )
        } == 0
    {
        return Err("desktop_identity");
    };
    Ok(label(&buf))
}
fn available() -> Res<()> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Err("process_snapshot");
        };
        let _h = Handle(snap);
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of_val(&e) as u32;
        if Process32FirstW(snap, &mut e) == 0 {
            return Err("process_snapshot");
        }
        loop {
            if matches!(
                label(&e.szExeFile).to_ascii_lowercase().as_str(),
                "gd2.exe" | "fxsimrun2.exe" | "simmanager.exe"
            ) {
                return Err("gx_in_use");
            }
            if Process32NextW(snap, &mut e) == 0 {
                break;
            }
        }
    }
    Ok(())
}
fn norm(s: &str) -> String {
    s.split('\t')
        .next()
        .unwrap_or("")
        .replace('&', "")
        .replace(' ', "")
        .to_lowercase()
}
// Only use offline commands whose localized labels and numeric resource IDs agree.
pub fn menu_ok(root: &Path) -> bool {
    unsafe {
        for lang in ["936", "1252"] {
            let path = root.join(format!("GPPW2/GD2_RC_{lang}.dll"));
            let lib = LoadLibraryExW(
                wide(&path.to_string_lossy()).as_ptr(),
                null_mut(),
                LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
            );
            if lib.is_null() {
                continue;
            }
            let menu = LoadMenuW(lib, 128usize as *const u16);
            let mut flags = 0;
            if !menu.is_null() {
                for i in 0..GetMenuItemCount(menu) {
                    let sub = GetSubMenu(menu, i);
                    if sub.is_null() {
                        continue;
                    }
                    for k in 0..GetMenuItemCount(sub) {
                        let mut b = [0u16; 300];
                        GetMenuStringW(sub, k as u32, b.as_mut_ptr(), 300, MF_BYPOSITION);
                        let text = norm(&label(&b));
                        match GetMenuItemID(sub, k) {
                            1026 if text == "save" || text.starts_with("保存(") => flags |= 1,
                            1124 if text.contains("程序检查")
                                || text.contains("checkprogram")
                                || text.contains("programcheck") =>
                            {
                                flags |= 2
                            }
                            1183 if !text.contains("run")
                                && (text.starts_with("转换(")
                                    || text == "build"
                                    || text == "convert") =>
                            {
                                flags |= 4
                            }
                            1185 if !text.contains("run")
                                && (text.contains("全部编译") || text.contains("rebuildall")) =>
                            {
                                flags |= 8
                            }
                            _ => {}
                        }
                    }
                }
                DestroyMenu(menu);
            }
            FreeLibrary(lib);
            if flags == 15 {
                return true;
            }
        }
    }
    false
}
pub struct Desktop {
    desk: Desk,
    name: String,
}
impl Desktop {
    pub fn new() -> Res<Self> {
        available()?;
        let name = format!("GXW2_Compat_{}_{}", std::process::id(), unsafe {
            GetCurrentThreadId()
        });
        let desk = Desk(unsafe {
            CreateDesktopW(wide(&name).as_ptr(), null(), null(), 0, 0x10000000, null())
        });
        let input =
            Desk(unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS | DESKTOP_ENUMERATE) });
        if deskname(desk.0)? != name || deskname(input.0)? == name {
            return Err("desktop_isolation");
        };
        Ok(Self { desk, name })
    }
    pub fn pass(
        &self,
        root: &Path,
        file: &Path,
        sfc: bool,
        save: bool,
        log: &mut Value,
    ) -> Res<()> {
        available()?;
        let app = unsafe { self.start(root, file) }?;
        let began = Instant::now();
        let mut result = app.inspect(file, sfc, save, log);
        if let Err(err) = app.close(log) {
            log["cleanup"] = json!(err);
            if result.is_ok() {
                result = Err(err);
            }
        }
        log["elapsedMs"] = json!(began.elapsed().as_millis() as u64);
        result
    }
    unsafe fn start(&self, root: &Path, file: &Path) -> Res<App<'_>> {
        let exe = root.join("GPPW2/GD2.exe");
        let exe = exe.to_str().ok_or("path_encoding")?;
        let arg = file.to_str().ok_or("path_encoding")?;
        if arg.contains('"') || exe.contains('"') || arg.encode_utf16().count() > 196 {
            return Err("path_length");
        }
        let job = Handle(CreateJobObjectW(null(), null()));
        let mut limit: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limit.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if job.0.is_null()
            || SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &limit as *const _ as _,
                std::mem::size_of_val(&limit) as u32,
            ) == 0
        {
            return Err("job_setup");
        }
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of_val(&si) as u32;
        let mut desk = wide(&format!("WinSta0\\{}", self.name));
        si.lpDesktop = desk.as_mut_ptr();
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let mut line = wide(&format!("\"{exe}\" \"{arg}\""));
        let cwd = wide(&file.parent().unwrap().to_string_lossy());
        if CreateProcessW(
            wide(exe).as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_SUSPENDED | CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS,
            null(),
            cwd.as_ptr(),
            &si,
            &mut pi,
        ) == 0
        {
            return Err("editor_launch");
        }
        let proc = Handle(pi.hProcess);
        let thread = Handle(pi.hThread);
        if AssignProcessToJobObject(job.0, proc.0) == 0 {
            TerminateProcess(proc.0, 1);
            return Err("job_assignment");
        }
        if ResumeThread(thread.0) == u32::MAX {
            return Err("editor_resume");
        }
        Ok(App {
            desktop: self,
            pid: pi.dwProcessId,
            proc,
            _job: job,
        })
    }
}
struct App<'a> {
    desktop: &'a Desktop,
    pid: u32,
    proc: Handle,
    _job: Handle,
}
unsafe extern "system" fn collect(h: HWND, p: isize) -> i32 {
    if IsWindowVisible(h) != 0 {
        (*(p as *mut Vec<HWND>)).push(h);
    }
    1
}
fn class(h: HWND) -> String {
    let mut buf = [0u16; 120];
    unsafe { GetClassNameW(h, buf.as_mut_ptr(), 120) };
    label(&buf)
}
fn text(h: HWND) -> String {
    let mut buf = [0u16; 800];
    let mut n = 0;
    unsafe {
        SendMessageTimeoutW(
            h,
            WM_GETTEXT,
            800,
            buf.as_mut_ptr() as isize,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            450,
            &mut n,
        )
    };
    label(&buf)
}
fn checked(h: HWND) -> bool {
    let mut n = 0;
    unsafe {
        SendMessageTimeoutW(h, BM_GETCHECK, 0, 0, SMTO_ABORTIFHUNG, 450, &mut n) != 0 && n == 1
    }
}
impl App<'_> {
    fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.proc.0, 0) == 258 }
    }
    fn owns(&self, h: HWND) -> bool {
        let mut pid = 0;
        let tid = unsafe { GetWindowThreadProcessId(h, &mut pid) };
        pid == self.pid
            && self.alive()
            && deskname(unsafe { GetThreadDesktop(tid) }).ok().as_ref() == Some(&self.desktop.name)
    }
    fn windows(&self, parent: Option<HWND>) -> Vec<HWND> {
        let mut v: Vec<HWND> = vec![];
        let p = &mut v as *mut _ as isize;
        unsafe {
            if let Some(h) = parent {
                EnumChildWindows(h, Some(collect), p);
            } else {
                EnumDesktopWindows(self.desktop.desk.0, Some(collect), p);
            }
        }
        v.retain(|h| self.owns(*h));
        v
    }
    fn post(&self, h: HWND, m: u32, w: usize) -> Res<()> {
        if !self.owns(h) || unsafe { PostMessageW(h, m, w, 0) } == 0 {
            Err("private_window_changed")
        } else {
            Ok(())
        }
    }
    fn button(&self, h: HWND, id: i32) -> Res<HWND> {
        let b = unsafe { GetDlgItem(h, id) };
        if b.is_null()
            || !self.owns(b)
            || class(b) != "Button"
            || unsafe { IsWindowVisible(b) } == 0
        {
            return Err("control_layout");
        }
        Ok(b)
    }
    fn click(&self, h: HWND, id: i32) -> Res<()> {
        self.post(self.button(h, id)?, BM_CLICK, 0)
    }
    fn frame(&self) -> Option<HWND> {
        self.windows(None)
            .into_iter()
            .find(|h| class(*h) == "GXW2FrameWnd")
    }
    fn dialogs(&self) -> Vec<HWND> {
        self.windows(None)
            .into_iter()
            .filter(|h| class(*h) == "#32770")
            .collect()
    }
    fn message(&self, h: HWND) -> String {
        self.windows(Some(h))
            .into_iter()
            .filter(|h| class(*h) == "Static")
            .map(|h| text(h))
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    }
    fn known(&self, h: HWND, stage: &str, log: &mut Value) -> Res<()> {
        let s = self.message(h);
        if stage == "open"
            && (s.contains("试图打开的工程为未设置安全性检查")
                || ((s.contains("security check") || s.contains("security verification"))
                    && s.contains("open")
                    && s.contains("project")))
        {
            self.click(h, 6)?;
            log["fixtureOpenPrompt"] = json!(true);
        } else if stage == "save"
            && (s.contains("是否启用设置并保存")
                || (s.contains("enable")
                    && (s.contains("security check") || s.contains("security verification"))
                    && s.contains("save")))
        {
            self.click(h, 7)?;
            log["settingsUnchanged"] = json!(true);
        } else if stage == "close"
            && (s.contains("部分处理未能正常结束")
                || s.contains("some operation ended incorrectly"))
        {
            log["exitWarning"] = json!(28379);
            self.click(h, 2)?;
        } else {
            let code = if s.contains("版本") || s.contains("version") {
                "version_dialog"
            } else if s.contains("安全") || s.contains("security") {
                "security_dialog"
            } else {
                "unknown_dialog"
            };
            log["dialogClass"] = json!(code);
            return Err(code);
        }
        pause(360);
        Ok(())
    }
    fn inspect(&self, file: &Path, sfc: bool, save: bool, log: &mut Value) -> Res<()> {
        log["stage"] = json!("open");
        let deadline = Instant::now() + Duration::from_secs(28);
        let h = loop {
            if !self.alive() {
                return Err("early_exit");
            }
            if Instant::now() > deadline {
                return Err("open_timeout");
            }
            let dialogs = self.dialogs();
            if let Some(d) = dialogs.first() {
                if !self.message(*d).is_empty() {
                    self.known(*d, "open", log)?
                }
            } else if let Some(h) = self.frame() {
                if text(h)
                    .to_lowercase()
                    .contains(&file.file_name().unwrap().to_string_lossy().to_lowercase())
                {
                    pause(1000);
                    if self.dialogs().is_empty() {
                        break h;
                    }
                }
            }
            pause(130);
        };
        log["opened"] = json!(true);
        if save {
            log["stage"] = json!("convert");
            self.post(
                h,
                WM_COMMAND,
                if sfc && file.file_stem().unwrap() != "S6B" {
                    1185
                } else {
                    1183
                },
            )?;
            log["conversionRequested"] = json!(true);
            pause(1300);
            let converted = Instant::now();
            while !self.dialogs().is_empty() {
                if converted.elapsed() > Duration::from_secs(10) {
                    return Err("conversion_dialog");
                }
                pause(200);
            }
        }
        log["stage"] = json!("program_check");
        self.post(h, WM_COMMAND, 1124)?;
        let end = Instant::now() + Duration::from_secs(10);
        let dialog = loop {
            if let Some(d) = self.dialogs().into_iter().find(|h| {
                let s = norm(&text(*h));
                s.contains("程序检查") || s.contains("checkprogram") || s.contains("programcheck")
            }) {
                break d;
            }
            if Instant::now() > end {
                return Err("program_check_unavailable");
            }
            pause(140);
        };
        pause(350);
        let mut restore_single = false;
        if sfc {
            let all = self.button(dialog, 12011)?;
            restore_single = !checked(all) && checked(self.button(dialog, 12012)?);
            if !checked(all) {
                self.click(dialog, 12011)?;
                pause(250);
            }
            if !checked(all) {
                return Err("all_blocks_not_selected");
            }
            log["allBlocksSelected"] = json!(true);
        }
        let mut checks = vec![];
        for id in [12001, 12002, 12003, 12004, 12005] {
            if let Ok(box_) = self.button(dialog, id) {
                if checked(box_) {
                    checks.push(id);
                }
            }
        }
        if !checks.contains(&12001) {
            return Err("instruction_check_not_selected");
        }
        log["checkOptions"] = json!(checks);
        let run = self.button(dialog, 12013)?;
        let capt = norm(&text(run));
        if !(capt.contains("执行") || capt.contains("execute")) {
            return Err("check_button_layout");
        }
        self.click(dialog, 12013)?;
        let end = Instant::now() + Duration::from_secs(25);
        loop {
            if let Some(answer) = self.dialogs().into_iter().find(|v| *v != dialog) {
                let s = self.message(answer);
                if s.contains("程序检查已完成") && s.contains("无错误")
                    || s.contains("check") && s.contains("complet") && s.contains("no error")
                {
                    let id = if self.button(answer, 2).is_ok() { 2 } else { 1 };
                    self.click(answer, id)?;
                    pause(360);
                    break;
                }
                // Progress and result windows can overlap. A progress label is not a verdict.
                if !s.is_empty() {
                    log["pendingCheckDialog"] = json!(true);
                }
            }
            if Instant::now() > end {
                return Err("program_check_timeout");
            }
            pause(160)
        }
        log["checkNoErrors"] = json!(true);
        if self.dialogs().contains(&dialog) {
            if restore_single {
                self.click(dialog, 12012)?;
                pause(180);
                if !checked(self.button(dialog, 12012)?) {
                    return Err("selection_restore_failed");
                }
            }
            self.click(dialog, 2)?;
            pause(450)
        }
        if !self.dialogs().is_empty() {
            return Err("check_not_closed");
        }
        if save {
            log["stage"] = json!("save");
            let old = fs::metadata(file)
                .and_then(|v| v.modified())
                .map_err(|_| "metadata")?;
            self.post(h, WM_COMMAND, 1026)?;
            let end = Instant::now() + Duration::from_secs(24);
            loop {
                if let Some(d) = self.dialogs().first() {
                    if !self.message(*d).is_empty() {
                        self.known(*d, "save", log)?;
                    }
                } else if fs::metadata(file)
                    .and_then(|v| v.modified())
                    .is_ok_and(|now| now != old)
                    && !text(h).is_empty()
                {
                    pause(650);
                    break;
                }
                if Instant::now() > end {
                    return Err("save_not_observed");
                }
                pause(180);
            }
            log["saveObserved"] = json!(true);
        }
        log["stage"] = json!("finished");
        Ok(())
    }
    fn close(&self, log: &mut Value) -> Res<()> {
        if self.alive() && !self.dialogs().is_empty() {
            // Never close the frame underneath a live modal dialog.
            return Err("unhandled_dialog_in_private_job");
        }
        if let Some(h) = self.frame() {
            self.post(h, WM_CLOSE, 0)?;
        }
        let end = Instant::now() + Duration::from_secs(34);
        while self.alive() {
            if let Some(d) = self.dialogs().first() {
                if !self.message(*d).is_empty() {
                    self.known(*d, "close", log)?;
                }
            }
            if Instant::now() > end {
                return Err("exit_timeout");
            }
            pause(130);
        }
        let mut code = 1;
        unsafe { GetExitCodeProcess(self.proc.0, &mut code) };
        log["exitCode"] = json!(code);
        if code != 0 {
            Err("editor_exit_error")
        } else {
            Ok(())
        }
    }
}
