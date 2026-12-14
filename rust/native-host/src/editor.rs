//! A dedicated desktop and job for each editor pass. Never attach to a user window.
use serde_json::{json, Value};
type Res<T> = std::result::Result<T, &'static str>;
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

fn receipt_path(root: &Path) -> Res<std::path::PathBuf> {
    let home = std::env::var_os("LOCALAPPDATA").ok_or("missing_localappdata")?;
    let root = root.canonicalize().map_err(|_| "installation_root")?;
    let id = gxw_reader::project::sha(root.to_string_lossy().to_lowercase().as_bytes());
    Ok(std::path::PathBuf::from(home)
        .join("GXWorks2-MCP/editor-v1")
        .join(id))
}

pub(crate) fn verified(root: &Path, fingerprint: &str) -> bool {
    receipt_path(root)
        .ok()
        .and_then(|path| fs::read_to_string(path).ok())
        .is_some_and(|s| s == fingerprint)
}

pub fn record_success(status: &Value) -> Result<(), String> {
    if status["editorTestEligible"] != true || status["menuVerified"] != true {
        return Err("不满足编辑器自检条件".into());
    }
    let path = receipt_path(Path::new(status["root"].as_str().ok_or("安装目录缺失")?))?;
    let fingerprint = status["editorFingerprint"]
        .as_str()
        .ok_or("编辑器指纹缺失")?;
    let dir = path.parent().ok_or("自检目录缺失")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let temp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    fs::write(temp.path(), fingerprint).map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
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
fn available(allow_editor: bool) -> Res<()> {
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
            match label(&e.szExeFile).to_ascii_lowercase().as_str() {
                "gd2.exe" if !allow_editor => return Err("gx_in_use"),
                "fxsimrun2.exe" | "simmanager.exe" => return Err("simulator_in_use"),
                _ => {}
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
pub fn verified_menus(root: &Path) -> Vec<String> {
    let mut verified = Vec::new();
    unsafe {
        let Ok(files) = fs::read_dir(root.join("GPPW2")) else {
            return verified;
        };
        for file in files.flatten() {
            let path = file.path();
            let filename = file.file_name().to_string_lossy().to_ascii_lowercase();
            let Some(lang) = filename
                .strip_prefix("gd2_rc_")
                .and_then(|s| s.strip_suffix(".dll"))
            else {
                continue;
            };
            if lang.is_empty() || !lang.bytes().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let lib = LoadLibraryExW(
                wide(&path.to_string_lossy()).as_ptr(),
                null_mut(),
                LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
            );
            if lib.is_null() {
                return vec![];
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
                        flags |= menu_flag(GetMenuItemID(sub, k), &text);
                    }
                }
                DestroyMenu(menu);
            }
            FreeLibrary(lib);
            if flags != 15 {
                return vec![];
            }
            verified.push(lang.to_owned());
        }
    }
    verified.sort();
    verified
}

fn menu_flag(id: u32, name: &str) -> u8 {
    let name = name.trim_end_matches("...").trim_end_matches('…');
    match (id, name) {
        (1026, "save" | "保存(s)" | "上書き保存(s)" | "儲存(s)" | "저장(s)") => 1,
        (
            1124,
            "checkprogram"
            | "programcheck"
            | "程序检查(g)"
            | "プログラムチェック(g)"
            | "程式檢查(g)"
            | "프로그램체크(g)",
        ) => 2,
        (
            1183,
            "build"
            | "convert"
            | "转换(+编译)(b)"
            | "変換(+コンパイル)(b)"
            | "轉換(+編譯)(b)"
            | "변환(+컴파일)(b)",
        ) => 4,
        (
            1185,
            "rebuildall"
            | "转换(+全部编译)(全部程序)(r)"
            | "変換(+全コンパイル)(すべてのプログラム)(r)"
            | "轉換(+全部編譯)(全部程式)(r)"
            | "변환(+모두컴파일)(모든프로그램)(r)",
        ) => 8,
        _ => 0,
    }
}
pub struct Desktop {
    desk: Desk,
    name: String,
    allow_editor: bool,
    _lock: fs::File,
}
impl Desktop {
    pub fn new(allow_editor: bool) -> Res<Self> {
        let lock = crate::runtime::compiler_lock().map_err(|_| "compiler_busy")?;
        available(allow_editor)?;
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
        Ok(Self {
            desk,
            name,
            allow_editor,
            _lock: lock,
        })
    }
    pub fn pass(
        &self,
        root: &Path,
        file: &Path,
        sfc: bool,
        save: bool,
        log: &mut Value,
    ) -> Res<()> {
        available(self.allow_editor)?;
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
    // BM_CLICK is posted asynchronously. While a result dialog is closing,
    // its owner can still be disabled and ignore clicks on its radio buttons.
    fn select_scope(&self, dialog: HWND, id: i32, failure: &'static str) -> Res<()> {
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut posted = false;
        while Instant::now() < deadline {
            let dialogs = self.dialogs();
            if !dialogs.contains(&dialog) {
                return Err(failure);
            }
            let button = self.button(dialog, id)?;
            if dialogs.len() == 1
                && [dialog, button]
                    .iter()
                    .all(|h| unsafe { GetWindowLongW(*h, GWL_STYLE) as u32 & WS_DISABLED == 0 })
            {
                if checked(button) {
                    return Ok(());
                }
                if !posted {
                    self.post(button, BM_CLICK, 0)?;
                    posted = true;
                }
            }
            pause(75);
        }
        Err(failure)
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
                || s.contains(
                    "開こうとしているプロジェクトはセキュリティチェックが設定されていない",
                )
                || s.contains("嘗試開啟的工程為未設定安全性檢查")
                || s.contains("열려고 하는 프로젝트는 보안 체크가 설정되어 있지 않는")
                || ((s.contains("security check") || s.contains("security verification"))
                    && s.contains("open")
                    && s.contains("project")))
        {
            self.click(h, 6)?;
            log["fixtureOpenPrompt"] = json!(true);
        } else if stage == "save"
            && (s.contains("是否启用设置并保存")
                || s.contains("設定を有効にして保存しますか")
                || s.contains("啟用設定並儲存嗎")
                || s.contains("설정을 유효로 하고 저장하시겠습니까")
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
            available(true)?;
            self.post(
                h,
                WM_COMMAND,
                if sfc && !self.desktop.allow_editor && file.file_stem().unwrap() != "S6B" {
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
                [
                    "程序检查",
                    "checkprogram",
                    "programcheck",
                    "プログラムチェック",
                    "程式檢查",
                    "프로그램체크",
                ]
                .iter()
                .any(|word| s.contains(word))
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
            restore_single = checked(self.button(dialog, 12012)?);
            if restore_single == checked(all) {
                return Err("check_scope_ambiguous");
            }
            self.select_scope(dialog, 12011, "all_blocks_not_selected")?;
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
        if !["执行", "execute", "実行", "執行", "실행"]
            .iter()
            .any(|word| capt.contains(word))
        {
            return Err("check_button_layout");
        }
        self.click(dialog, 12013)?;
        let end = Instant::now() + Duration::from_secs(25);
        loop {
            if let Some(answer) = self.dialogs().into_iter().find(|v| *v != dialog) {
                let s = self.message(answer);
                if s.contains("程序检查已完成") && s.contains("无错误")
                    || s.contains("プログラムチェックが完了しました")
                        && s.contains("エラーはありませんでした")
                    || s.contains("程式檢查已完成") && s.contains("無錯誤")
                    || s.contains("프로그램 체크가 완료되었습니다")
                        && s.contains("에러는 없었습니다")
                    || s.contains("check") && s.contains("complet") && s.contains("no error")
                {
                    let id = if self.button(answer, 2).is_ok() { 2 } else { 1 };
                    self.click(answer, id)?;
                    let until = Instant::now() + Duration::from_secs(6);
                    while self.dialogs().contains(&answer) {
                        if Instant::now() >= until {
                            return Err("check_result_not_closed");
                        }
                        pause(80);
                    }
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
        if restore_single {
            self.select_scope(dialog, 12012, "selection_restore_failed")?;
            log["singleBlockRestored"] = json!(true);
        }
        if self.dialogs().contains(&dialog) {
            self.click(dialog, 2)?;
            let until = Instant::now() + Duration::from_secs(6);
            while self.dialogs().contains(&dialog) && Instant::now() < until {
                pause(80);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localized_commands_require_the_right_id_and_caption() {
        assert_eq!(menu_flag(1026, &norm("上書き保存(&S)")), 1);
        assert_eq!(menu_flag(1124, &norm("程式檢查(&G)...")), 2);
        assert_eq!(menu_flag(1183, &norm("變更")), 0);
        assert_eq!(menu_flag(1185, &norm("RUN")), 0);
        assert_eq!(menu_flag(1026, &norm("&Build")), 0);
    }

    #[test]
    #[ignore = "explicit two-desktop acceptance with the pinned ladder fixture"]
    fn editor_real_coexistence() {
        assert_eq!(
            std::env::var("GXWORKS2_COMPILE_BACKEND").as_deref(),
            Ok("isolated-editor")
        );
        let sample =
            std::path::PathBuf::from(std::env::var_os("GXW_EDITOR_SAMPLES").unwrap()).join("L.gxw");
        let original = fs::read(sample).unwrap();
        assert_eq!(
            gxw_reader::project::sha(&original),
            "145a12ac7d8b38d6fafe35504dfbca9c4ab019ff254f489e018511f973e3ab78"
        );
        let temp = tempfile::tempdir().unwrap();
        let observer = temp.path().join("observer.gxw");
        fs::write(&observer, &original).unwrap();
        let root = crate::runtime::installation("").unwrap();
        let desktop = Desktop::new(false).unwrap();
        let app = unsafe { desktop.start(&root, &observer) }.unwrap();
        let mut info = json!({});
        app.inspect(&observer, false, false, &mut info).unwrap();
        let frame = app.frame().unwrap();
        let title = text(frame);
        assert!(title.contains("observer.gxw"));
        fs2::FileExt::unlock(&desktop._lock).unwrap();
        let output = temp.path().join("parallel.gxw");
        let result = std::thread::spawn(move || {
            crate::call(
                "gx_build_ladder",
                &json!({"path":output,"cpu":"FX3U","il":"LD X0\nOUT M45\nEND","confirm":true}),
            )
            .unwrap()
            .unwrap()
        })
        .join()
        .unwrap();
        assert!(app.owns(frame));
        assert_eq!(text(frame), title);
        assert!(app.dialogs().is_empty());
        assert_eq!(fs::read(&observer).unwrap(), original);
        app.close(&mut info).unwrap();
        println!("observer unchanged: {info}; compile: {result}");
        assert_eq!(result["ok"], true);
        assert_eq!(result["compileBackend"], "isolated-editor");
        assert_eq!(result["nativeProjectCompile"]["reopenStatus"], "verified");
    }
}
