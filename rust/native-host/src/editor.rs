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
        .join("GXWorks2-MCP/editor-v4")
        .join(id))
}

// DPAPI protects integrity at rest for the current Windows account. This is
// a compatibility receipt, not an authorization boundary against that account.
fn protect(bytes: &[u8], seal: bool) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Security::Cryptography::*;
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().map_err(|_| "receipt_size")?,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return Err("无法验证本用户的自检记录".into());
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        windows_sys::Win32::Foundation::LocalFree(out.pbData.cast());
        Ok(v)
    }
}
fn regular_receipt(path: &Path) -> Result<(), String> {
    use std::os::windows::fs::MetadataExt;
    for item in path.ancestors().take(3) {
        match fs::symlink_metadata(item) {
            Ok(m)
                if m.file_attributes() & 0x400 != 0
                    || (item == path && (!m.is_file() || m.len() > 65536)) =>
            {
                return Err("自检记录路径不安全".into())
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    Ok(())
}
fn valid_cases(cases: &Value) -> bool {
    let Some(rows) = cases.as_array() else {
        return false;
    };
    let expected = [
        (
            "L",
            "145a12ac7d8b38d6fafe35504dfbca9c4ab019ff254f489e018511f973e3ab78",
            "modified_ladder_compiled",
        ),
        (
            "S2",
            "fa04d0b4061b171a8e8b2003508c27ed25adeb82015d62de0c036cb8149346fa",
            "local_idempotent",
        ),
        (
            "S6",
            "0ee9805faf2d623be678c28436db7daf3d78fbdbd772f6a528430581dbe77f29",
            "local_idempotent",
        ),
        (
            "S6B",
            "7e0bc2d06c77c42ee79af50f4e1535329de6b7e76ab263aa5fbd9aeb9eedb6b0",
            "local_block5_only",
        ),
    ];
    let clean = |pass: &Value| {
        pass["checkNoErrors"] == true
            && pass["exitCode"] == 0
            && pass["checkOptions"] == json!([12001, 12002, 12003, 12004, 12005])
            && pass["checkOptionsRestored"] == true
            && (pass["warnings"].is_null() || pass["warnings"] == 0)
    };
    rows.len() == expected.len()
        && rows.iter().zip(expected).all(|(v, (label, hash, proof))| {
            v["sample"] == label
                && v["inputSha256"] == hash
                && v["result"] == "editor_roundtrip_pass"
                && v["compileProof"] == proof
                && v["readVerified"] == true
                && v["zeroWarnings"] == true
                && (!matches!(label, "S2" | "S6")
                    || (v["idempotent"] == true
                        && v["repeat"]["saveObserved"] == true
                        && v["repeat"]["conversionCommand"] == 1185
                        && clean(&v["repeat"])
                        && v["repeatResourceSha256"] == v["actualResourceSha256"]
                        && v["actualResourceSha256"]
                            .as_str()
                            .is_some_and(|s| s.len() == 64)))
                && (label != "S6B"
                    || (v["changedCompiledBlocks"] == json!(["Block5.Program.pou"])
                        && v["baselineSha256"] == rows[2]["actualResourceSha256"]
                        && v["actualResourceSha256"] != v["baselineSha256"]))
                && v["productionReadback"] == true
                && v["reopenVerified"] == true
                && v["first"]["saveObserved"] == true
                && v["first"]["conversionCommand"]
                    == if matches!(label, "S2" | "S6") || v["first"]["oldProjectNotice"] == true {
                        1185
                    } else {
                        1183
                    }
                && ["first", "reopen"].iter().all(|key| clean(&v[*key]))
        })
}
pub(crate) fn verified(root: &Path, fingerprint: &str) -> bool {
    let Ok(path) = receipt_path(root) else {
        return false;
    };
    if regular_receipt(&path).is_err() {
        return false;
    }
    let Some(record) = fs::read(&path)
        .ok()
        .filter(|v| v.len() <= 65536)
        .and_then(|v| protect(&v, false).ok())
        .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
    else {
        return false;
    };
    record["version"] == 4
        && record["install"] == path.file_name().unwrap().to_string_lossy().as_ref()
        && record["fingerprint"] == fingerprint
        && valid_cases(&record["cases"])
}
pub fn record_success(status: &Value, cases: &Value) -> Result<(), String> {
    if status["editorTestEligible"] != true || status["menuVerified"] != true || !valid_cases(cases)
    {
        return Err("四项自检证据不完整".into());
    }
    let path = receipt_path(Path::new(status["root"].as_str().ok_or("安装目录缺失")?))?;
    regular_receipt(&path)?;
    let data = json!({"version":4,"install":path.file_name().unwrap().to_string_lossy(),"fingerprint":status["editorFingerprint"].as_str().ok_or("缺少安装指纹")?,"cases":cases});
    let bytes = protect(data.to_string().as_bytes(), true)?;
    let dir = path.parent().ok_or("自检目录缺失")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    regular_receipt(&path)?;
    let temp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    fs::write(temp.path(), bytes).map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
fn pause(ms: u64) {
    thread::sleep(Duration::from_millis(ms))
}
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
struct Desk(HDESK);
impl Drop for Desk {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseDesktop(self.0);
            }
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
                "fxsimrun2.exe" | "simmanager.exe" | "qnxsimrun2.exe" | "qnudsimrun2.exe"
                | "qnsimrun2.exe" | "qutesimrun.exe" => return Err("simulator_in_use"),
                "gxworks2-native-bridge.exe" => return Err("compiler_busy"),
                _ => {}
            }
            if Process32NextW(snap, &mut e) == 0 {
                break;
            }
        }
    }
    Ok(())
}
// Accept numeric warning summaries only with explicit zero errors.
fn warning_summary(s: &str) -> Option<u32> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(?:程序检查已完成|program check completed|checking program completed)?[\s,，。.:：]*0\s*(?:个错误|errors?|\(errors\)|error\(s\))[\s,，。.:：]*([0-9]+)\s*(?:个警告|warnings?|warning\(s\))[\s,，。.]*$").unwrap()
    });
    static LOCALIZED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
        r"^(?:(?:プログラムチェックが完了しました|程式檢查已完成|프로그램\s*체크가\s*완료되었습니다)[。,，.\s]*)?(?:(?:エラー|오류|에러|錯誤)\s*[:：]?\s*0\s*(?:件|個|개)?|0\s*(?:件|個|개)?\s*(?:エラー|오류|에러|錯誤))[\s,，。、.:：]+(?:(?:警告|ワーニング|경고)\s*[:：]?\s*([0-9]+)\s*(?:件|個|개)?|([0-9]+)\s*(?:件|個|개)?\s*(?:警告|ワーニング|경고))[\s,，。.]*$").unwrap()
    });
    let c = RE
        .captures(s.trim())
        .or_else(|| LOCALIZED.captures(s.trim()))?;
    c.get(1).or_else(|| c.get(2))?.as_str().parse().ok()
}
fn pane_errors(context: bool, summary: Option<&str>) -> Option<u32> {
    if !context {
        return None;
    }
    // IDs 20019..20021 in GD2MainFrmCompileResult. Reject reordered,
    // duplicate or truncated fields rather than trusting a numeric prefix.
    let mut counts = [0u32; 3];
    for (i, field) in summary?.split([',', '，']).enumerate() {
        let (key, value) = field.split_once([':', '：'])?;
        let valid = match i {
            0 => matches!(
                norm(key).as_str(),
                "error" | "errors" | "错误" | "錯誤" | "エラー" | "오류" | "에러"
            ),
            1 => key.trim().eq_ignore_ascii_case("warning"),
            2 => key.trim().eq_ignore_ascii_case("checkwarning"),
            _ => false,
        };
        let value = value.trim();
        if !valid || !value.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        counts[i] = value.parse().ok()?;
    }
    Some(counts[0])
}

fn no_check_errors(message: &str) -> bool {
    let line = message
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let line = line.trim_end_matches(['.', '。']);
    for (heading, results) in [
        (
            "程序检查已完成",
            &["无错误", "无错误和警告", "无错误，无警告"][..],
        ),
        ("程式檢查已完成", &["無錯誤", "無錯誤和警告"][..]),
        (
            "プログラムチェックが完了しました",
            &[
                "エラーはありませんでした",
                "エラー・警告はありませんでした",
                "エラー・ワーニングはありませんでした",
            ][..],
        ),
        (
            "프로그램 체크가 완료되었습니다",
            &[
                "에러는 없었습니다",
                "오류가 없습니다",
                "오류 및 경고가 없습니다",
            ][..],
        ),
        (
            "checking program completed",
            &[
                "no error found",
                "no errors found",
                "no errors or warnings",
                "no errors or warnings found",
            ][..],
        ),
        (
            "program check completed",
            &[
                "no error",
                "no errors",
                "no error found",
                "no errors found",
                "no errors or warnings",
                "no errors or warnings found",
            ][..],
        ),
    ] {
        if let Some(body) = line.strip_prefix(heading) {
            return results.contains(&body.trim_start_matches(['.', '。', ' ', ':', '：']));
        }
    }
    matches!(
        line,
        "no errors or warnings"
            | "no errors or warnings found"
            | "エラー・警告はありませんでした"
            | "エラー・ワーニングはありませんでした"
    )
}

fn dialog_category(message: &str) -> &'static str {
    let s = message.to_lowercase();
    let has = |terms: &[&str]| terms.iter().any(|term| s.contains(term));
    if s.contains("windows")
        && s.contains("gx works2")
        && s.contains("unicode")
        && has(&[
            "语言选择",
            "語言選擇",
            "language selected",
            "言語の選択",
            "언어 선택",
        ])
    {
        "language_mismatch_dialog"
    } else if has(&["安全", "security", "セキュリティ", "보안"]) {
        "security_dialog"
    } else if has(&["版本", "version", "バージョン", "버전"]) {
        "version_dialog"
    } else {
        "unknown_dialog"
    }
}

// Match the informative first sentence, plus the explicit recompile request
// and the cross-reference footer of GD2DataMng resource 10145.
fn old_project_notice(message: &str) -> bool {
    let s = message
        .to_lowercase()
        .split_whitespace()
        .collect::<String>();
    [
        ("本工程是在旧版本的gxworks2中创建的工程，因此以未编译状态打开。","请再次编译工程","交叉参照"),
        ("becausethisprojectiscreatedwiththeoldversionofgxworks2,itopensinuncompelledstate.","pleasecompiletheprojectagain","crossreference"),
        ("becausethisprojectiscreatedwiththeoldversionofgxworks2,itopensinuncompiledstate.","pleasecompiletheprojectagain","crossreference"),
        ("このプロジェクトは、旧バージョンのgxworks2で作成されたプロジェクトのため、未コンパイル状態で開きます。","再度コンパイル","クロスリファレンス"),
        ("該工程是在舊版本的gxworks2中建立的工程，因此以未編譯狀態開啟工程。","請再次編譯工程","交互參照"),
        ("이프로젝트는오래된버전gxworks2로작성된프로젝트이므로미컴파일상태에서엽니다.","다시컴파일","크로스레퍼런스"),
    ].iter().any(|(start,request,end)|s.starts_with(start)&&s.contains(request)&&s.ends_with(end))
}

fn norm(s: &str) -> String {
    s.split('\t')
        .next()
        .unwrap_or("")
        .replace('（', "(")
        .replace('）', ")")
        .replace('&', "")
        .replace(' ', "")
        .to_lowercase()
}
// Only use offline commands whose localized labels and numeric resource IDs agree.
pub fn verified_menus(root: &Path) -> (Vec<String>, Vec<String>) {
    let mut verified = Vec::new();
    let mut skipped = Vec::new();
    unsafe {
        let Ok(files) = fs::read_dir(root.join("GPPW2")) else {
            return (verified, skipped);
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
                skipped.push(lang.to_owned());
                continue;
            }
            let menu = LoadMenuW(lib, 128usize as *const u16);
            let flags = menu_flags(menu);
            if !menu.is_null() {
                DestroyMenu(menu);
            }
            FreeLibrary(lib);
            if flags != 15 {
                skipped.push(lang.to_owned());
                continue;
            }
            verified.push(lang.to_owned());
        }
    }
    verified.sort();
    skipped.sort();
    (verified, skipped)
}

unsafe fn menu_flags(menu: HMENU) -> u8 {
    if menu.is_null() {
        return 0;
    }
    let mut flags = 0;
    for i in 0..GetMenuItemCount(menu) {
        let sub = GetSubMenu(menu, i);
        if sub.is_null() {
            continue;
        }
        for k in 0..GetMenuItemCount(sub) {
            let mut b = [0u16; 300];
            GetMenuStringW(sub, k as u32, b.as_mut_ptr(), 300, MF_BYPOSITION);
            flags |= menu_flag(GetMenuItemID(sub, k), &norm(&label(&b)));
        }
    }
    flags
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
enum InputDesktop {
    Visible(String),
    Locked,
}

fn session_locked() -> bool {
    use windows_sys::Win32::System::RemoteDesktop::*;
    let mut data = null_mut();
    let mut len = 0;
    unsafe {
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut data,
            &mut len,
        ) == 0
            || data.is_null()
        {
            return false;
        }
        let locked = if len as usize >= std::mem::size_of::<WTSINFOEXW>() {
            let info = data.cast::<WTSINFOEXW>().read_unaligned();
            info.Level == 1
                && info.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32
        } else {
            false
        };
        WTSFreeMemory(data.cast());
        locked
    }
}
fn inaccessible_input(code: i32, locked: bool) -> Res<InputDesktop> {
    if code == windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32 && locked {
        Ok(InputDesktop::Locked)
    } else {
        Err("input_desktop_unavailable")
    }
}
fn input_identity() -> Res<InputDesktop> {
    let input = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    if input.is_null() {
        let error = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        return inaccessible_input(error, session_locked());
    }
    let input = Desk(input);
    Ok(InputDesktop::Visible(deskname(input.0)?))
}

pub struct Desktop {
    desk: Desk,
    input_locked: bool,
    name: String,
    allow_editor: bool,
    _lock: fs::File,
}
impl Desktop {
    pub fn new(allow_editor: bool) -> Res<Self> {
        let lock = crate::runtime::compiler_lock().map_err(|_| "compiler_busy")?;
        available(allow_editor)?;
        let input = input_identity()?;
        Self::create(allow_editor, lock, input)
    }
    fn create(allow_editor: bool, lock: fs::File, input: InputDesktop) -> Res<Self> {
        use windows_sys::Win32::Security::Cryptography::{
            BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        };
        let caller = deskname(unsafe { GetThreadDesktop(GetCurrentThreadId()) })?;
        // CreateDesktopW can return an existing desktop. Use a fresh unpredictable
        // name and never switch desktops, including during workstation lock.
        let mut nonce = [0u8; 16];
        if unsafe {
            BCryptGenRandom(
                null_mut(),
                nonce.as_mut_ptr(),
                16,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } != 0
        {
            return Err("desktop_name_failed");
        }
        let name = format!("GXW2_Compat_{:032x}", u128::from_le_bytes(nonce));
        let desk = Desk(unsafe {
            CreateDesktopW(wide(&name).as_ptr(), null(), null(), 0, 0x10000000, null())
        });
        if desk.0.is_null()
            || deskname(desk.0)? != name
            || caller.eq_ignore_ascii_case(&name)
            || matches!(&input,InputDesktop::Visible(other) if other.eq_ignore_ascii_case(&name))
        {
            return Err("desktop_isolation");
        }
        Ok(Self {
            desk,
            input_locked: matches!(input, InputDesktop::Locked),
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
        rebuild_all: bool,
        log: &mut Value,
    ) -> Res<()> {
        available(self.allow_editor)?;
        log["lockedInputAtCreation"] = json!(self.input_locked);
        let app = unsafe { self.start(root, file) }?;
        let began = Instant::now();
        let require_menu = !verified_menus(root).1.is_empty();
        let mut result = app.inspect(file, sfc, save, rebuild_all, require_menu, log);
        if result.is_err() && log.get("blockedDialog").is_none() {
            if let Some(d) = app
                .dialogs()
                .into_iter()
                .find(|d| app.actionable(*d))
                .or_else(|| app.dialogs().into_iter().next())
            {
                app.describe_dialog(d, log);
            }
        }
        if let Err(err) = app.close(log) {
            log["cleanup"] = json!(err);
            if result.is_ok() {
                result = Err(err);
            }
        }
        if result.is_ok() && save {
            gxw_reader::project::Project::open(file.to_str().ok_or("path_encoding")?)
                .map_err(|_| "saved_container_invalid")?;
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
fn checked(h: HWND) -> Res<bool> {
    let mut n = 0;
    if unsafe {
        SendMessageTimeoutW(
            h,
            BM_GETCHECK,
            0,
            0,
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            450,
            &mut n,
        )
    } == 0
        || n > 1
    {
        return Err("check_state_unavailable");
    }
    Ok(n == 1)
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
                if checked(button)? {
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
                || s.contains("一部の処理が正常に終了しませんでした")
                || s.contains("部份處理未能正常結束")
                || s.contains("일부 처리가 정상적으로 종료하지 않았습니다")
                || s.contains("some operation ended incorrectly"))
        {
            log["exitWarning"] = json!(28379);
            self.click(h, if self.button(h, 1).is_ok() { 1 } else { 2 })?;
        } else {
            let code = dialog_category(&s);
            log["dialogClass"] = json!(code);
            self.describe_dialog(h, log);
            return Err(code);
        }
        self.wait_dialog_gone(h)
    }
    fn responsive(&self, h: HWND) -> bool {
        let mut result = 0;
        self.owns(h)
            && unsafe {
                GetWindowLongW(h, GWL_STYLE) as u32 & WS_DISABLED == 0
                    && SendMessageTimeoutW(h, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 400, &mut result)
                        != 0
            }
    }
    fn wait_idle(&self, h: HWND) -> Res<()> {
        let until = Instant::now() + Duration::from_secs(8);
        let mut idle = None;
        while Instant::now() < until {
            if !self.owns(h) {
                return Err("editor_closed");
            }
            if self.dialogs().is_empty() && self.responsive(h) {
                if idle.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(400) {
                    return Ok(());
                }
            } else {
                idle = None;
            }
            pause(80);
        }
        Err("frame_not_idle")
    }
    fn check_errors(&self, h: HWND) -> Option<u32> {
        // GX Works2 1.620 reports errors in the output pane, sometimes with
        // no result dialog. Never treat an empty or zero count as success.
        let mut context = false;
        let mut summary = None;
        for child in self.windows(Some(h)) {
            if class(child) != "Edit" {
                continue;
            }
            match unsafe { GetDlgCtrlID(child) } {
                10010 => {
                    context = matches!(
                        norm(&text(child)).as_str(),
                        "程序检查"
                            | "checkprogram"
                            | "programcheck"
                            | "程式檢查"
                            | "プログラムチェック"
                            | "프로그램체크"
                    )
                }
                10013 => summary = Some(text(child)),
                _ => (),
            }
        }
        pane_errors(context, summary.as_deref())
    }
    fn actionable(&self, d: HWND) -> bool {
        [1, 3, 4, 5, 6, 7]
            .into_iter()
            .any(|id| self.button(d, id).is_ok_and(|b| self.responsive(b)))
    }
    fn describe_dialog(&self, d: HWND, log: &mut Value) {
        if self.owns(d) {
            let children: Vec<_> = self.windows(Some(d)).into_iter().take(48).collect();
            let controls:Vec<_>=children.iter().enumerate().map(|(i,&child)|{
                let kind=class(child);
                let safe_class=match kind.as_str() {"Button"|"Static"|"Edit"|"ComboBox"|"SysListView32"|"SysTreeView32"|"msctls_progress32"=>kind.as_str(),_=>"other"};
                let parent=unsafe{GetParent(child)};
                let parent_index=children.iter().position(|&v|v==parent);
                let caption=matches!(safe_class,"Button"|"Static").then(||crate::compat::safe_text(&text(child)));
                json!({"index":i,"parent":parent_index,"id":unsafe{GetDlgCtrlID(child)},"class":safe_class,"text":caption})
            }).collect();
            log["blockedDialog"] = json!({"title":crate::compat::safe_text(&text(d)),
                "message":crate::compat::safe_text(&self.message(d)),"controls":controls});
        }
    }
    fn wait_dialog_gone(&self, d: HWND) -> Res<()> {
        let end = Instant::now() + Duration::from_secs(6);
        while self.alive() && self.dialogs().contains(&d) {
            if Instant::now() >= end {
                return Err("dialog_not_closed");
            }
            pause(80);
        }
        Ok(())
    }
    fn finish_check(&self, dialog: HWND, restore_single: bool, log: &mut Value) -> Res<()> {
        if restore_single {
            self.select_scope(dialog, 12012, "selection_restore_failed")?;
            log["singleBlockRestored"] = json!(true);
        }
        if self.dialogs().contains(&dialog) {
            if self.dialogs().len() != 1 || !self.responsive(dialog) {
                return Err("check_dialog_busy");
            }
            self.click(dialog, 2)?;
            self.wait_dialog_gone(dialog)?;
        }
        if !self.dialogs().is_empty() {
            return Err("check_not_closed");
        }
        Ok(())
    }
    fn set_check(&self, dialog: HWND, id: i32, want: bool) -> Res<()> {
        let end = Instant::now() + Duration::from_secs(5);
        let mut clicked = false;
        while Instant::now() < end {
            if self.dialogs().as_slice() == [dialog] && self.responsive(dialog) {
                let button = self.button(dialog, id)?;
                if checked(button)? == want {
                    return Ok(());
                }
                if !clicked && self.responsive(button) {
                    self.click(dialog, id)?;
                    clicked = true;
                }
            }
            pause(70);
        }
        Err("check_option_not_confirmed")
    }
    fn run_check(&self, h: HWND, dialog: HWND, log: &mut Value, restore: &mut Vec<i32>) -> Res<()> {
        for id in 12001..=12005 {
            if !checked(self.button(dialog, id)?)? {
                let button = self.button(dialog, id)?;
                if !self.responsive(button) {
                    log["disabledCheckOption"] = json!(id);
                    return Err("check_option_disabled");
                }
                self.set_check(dialog, id, true)?;
                restore.push(id);
            }
        }
        let mut checks = Vec::new();
        for id in 12001..=12005 {
            if !checked(self.button(dialog, id)?)? {
                return Err("incomplete_check_options");
            }
            checks.push(id);
        }
        log["checkOptions"] = json!(checks);
        log["temporarilyEnabled"] = json!(restore);
        let run = self.button(dialog, 12013)?;
        let capt = norm(&text(run));
        if !["执行", "execute", "実行", "執行", "실행"]
            .iter()
            .any(|word| capt.contains(word))
        {
            return Err("check_button_layout");
        }
        let previous = self.check_errors(h);
        let mut stable_error = None;
        let mut busy = false;
        self.click(dialog, 12013)?;
        let end = Instant::now() + Duration::from_secs(25);
        loop {
            if !self.alive() || !self.owns(h) {
                return Err("editor_closed");
            }
            let dialogs = self.dialogs();
            let ready = dialogs.as_slice() == [dialog]
                && self.responsive(dialog)
                && self
                    .button(dialog, 12013)
                    .is_ok_and(|button| self.responsive(button));
            if !ready {
                busy = true;
            }
            let errors = if ready { self.check_errors(h) } else { None };
            if let Some(count) = errors.filter(|n| *n > 0 && (busy || previous != Some(*n))) {
                let (last, since) = stable_error.get_or_insert_with(|| (count, Instant::now()));
                if *last != count {
                    *last = count;
                    *since = Instant::now();
                }
                if since.elapsed() >= Duration::from_millis(400) {
                    log["errors"] = json!(count);
                    log["checkFailure"] = json!(format!("Error: {count}"));
                    log["checkResultSource"] = json!("program_check_pane");
                    return Err("program_check_failed");
                }
            } else {
                stable_error = None;
            }
            for answer in dialogs.into_iter().filter(|v| *v != dialog) {
                let s = self.message(answer);
                let warnings = warning_summary(&s);
                if let Some(count) = warnings {
                    log["warnings"] = json!(count);
                    log["checkSummary"] = json!(s.chars().take(512).collect::<String>());
                }
                if warnings.is_some() || no_check_errors(&s) {
                    let id = if self.button(answer, 2).is_ok() { 2 } else { 1 };
                    self.click(answer, id)?;
                    self.wait_dialog_gone(answer)?;
                    log["checkResultSource"] = json!("result_dialog");
                    return Ok(());
                }
                if [
                    "发现错误",
                    "个错误",
                    "错误数",
                    "个警告",
                    "errors found",
                    "error(s)",
                    "warning(s)",
                    "エラーがあり",
                    "個錯誤",
                    "오류가 있",
                    "エラー",
                    "警告",
                    "ワーニング",
                    "錯誤",
                    "경고",
                    "에러",
                    "오류",
                ]
                .iter()
                .any(|m| s.contains(m))
                {
                    log["checkFailure"] = json!(s.chars().take(512).collect::<String>());
                    if self.button(answer, 1).is_ok() {
                        self.click(answer, 1)?;
                    } else if self.button(answer, 2).is_ok() {
                        self.click(answer, 2)?;
                    }
                    self.wait_dialog_gone(answer)?;
                    return Err("program_check_failed");
                }
                if self.actionable(answer) {
                    self.describe_dialog(answer, log);
                    return Err("unknown_check_dialog");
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
    }
    fn inspect(
        &self,
        file: &Path,
        sfc: bool,
        save: bool,
        rebuild_all: bool,
        require_menu: bool,
        log: &mut Value,
    ) -> Res<()> {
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
            if !dialogs.is_empty() {
                if let Some(d) = dialogs.into_iter().find(|d| self.actionable(*d)) {
                    let message = self.message(d);
                    if old_project_notice(&message) {
                        // A re-open that is still uncompiled is not verification.
                        if !save
                            || log["oldProjectNotice"] == true
                            || self.dialogs().len() != 1
                            || self.button(d, 1).is_err()
                            || (2..=7).any(|id| self.button(d, id).is_ok())
                        {
                            self.describe_dialog(d, log);
                            return Err("uncompiled_open_unverified");
                        }
                        self.click(d, 1)?;
                        self.wait_dialog_gone(d)?;
                        log["oldProjectNotice"] = json!(true);
                    } else {
                        self.known(d, "open", log)?;
                    }
                }
            } else if let Some(h) = self.frame() {
                let title = text(h).to_lowercase();
                let filename = file
                    .file_name()
                    .ok_or("path_encoding")?
                    .to_string_lossy()
                    .to_lowercase();
                if title.contains(&filename) && self.responsive(h) {
                    pause(1000);
                    if self.dialogs().is_empty() {
                        break h;
                    }
                }
            }
            pause(130);
        };
        log["opened"] = json!(true);
        if require_menu && unsafe { menu_flags(GetMenu(h)) } != 15 {
            return Err("active_menu_unverified");
        }
        if save {
            log["stage"] = json!("convert");
            available(true)?;
            // Materialize dirty source before rebuilding every program. On 1.620
            // a rebuild alone may keep the previous MAIN.res for a new chart.
            let commands: &[usize] = if rebuild_all || log["oldProjectNotice"] == true {
                &[1183, 1185]
            } else {
                &[1183]
            };
            log["commands"] = json!(commands);
            for &command in commands {
                self.post(h, WM_COMMAND, command)?;
                log["conversionCommand"] = json!(command);
                log["conversionRequested"] = json!(true);
                let converted = Instant::now();
                let mut idle = None;
                loop {
                    if converted.elapsed() > Duration::from_secs(45) {
                        return Err("conversion_dialog");
                    }
                    if !self.owns(h) || !self.alive() {
                        return Err("editor_closed");
                    }
                    let dialogs = self.dialogs();
                    for &d in &dialogs {
                        let message = self.message(d);
                        if self.actionable(d) {
                            self.describe_dialog(d, log);
                            log["conversionFailure"] =
                                json!(message.chars().take(512).collect::<String>());
                            return Err("conversion_dialog");
                        }
                    }
                    if dialogs.is_empty() && self.responsive(h) {
                        if idle.get_or_insert_with(Instant::now).elapsed()
                            >= Duration::from_millis(1500)
                        {
                            break;
                        }
                    } else {
                        idle = None;
                    }
                    pause(200);
                }
            }
        }
        log["stage"] = json!("program_check");
        self.post(h, WM_COMMAND, 1124)?;
        let end = Instant::now() + Duration::from_secs(10);
        let dialog = loop {
            if !self.owns(h) {
                return Err("editor_closed");
            }
            let dialogs = self.dialogs();
            if let Some(d) = dialogs.iter().copied().find(|h| {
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
                    && self.button(*h, 12013).is_ok()
            }) {
                break d;
            }
            if let Some(d) = dialogs.into_iter().find(|d| self.actionable(*d)) {
                self.describe_dialog(d, log);
                return Err("unexpected_check_prompt");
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
            restore_single = checked(self.button(dialog, 12012)?)?;
            if restore_single == checked(all)? {
                return Err("check_scope_ambiguous");
            }
            self.select_scope(dialog, 12011, "all_blocks_not_selected")?;
            log["allBlocksSelected"] = json!(true);
        }
        let mut restore = Vec::new();
        let result = self.run_check(h, dialog, log, &mut restore);
        let mut restored = true;
        for id in restore.iter().rev() {
            if self.set_check(dialog, *id, false).is_err() {
                restored = false;
            }
        }
        log["checkOptionsRestored"] = json!(restored);
        let cleanup = self.finish_check(dialog, restore_single, log);
        if let Err(e) = cleanup {
            log["checkCleanup"] = json!(e);
        }
        result?;
        if !restored {
            return Err("check_option_restore_failed");
        }
        cleanup?;
        log["checkNoErrors"] = json!(true);
        self.wait_idle(h)?;
        if save {
            log["stage"] = json!("save");
            let old = fs::metadata(file)
                .and_then(|v| v.modified())
                .map_err(|_| "metadata")?;
            self.post(h, WM_COMMAND, 1026)?;
            let end = Instant::now() + Duration::from_secs(45);
            let mut last = None;
            let mut stable = Instant::now();
            loop {
                if !self.alive() || !self.owns(h) {
                    return Err("editor_closed");
                }
                let dialogs = self.dialogs();
                if !dialogs.is_empty() {
                    last = None;
                    if let Some(d) = dialogs.into_iter().find(|d| self.actionable(*d)) {
                        self.known(d, "save", log)?;
                    }
                } else if fs::metadata(file)
                    .and_then(|v| v.modified())
                    .is_ok_and(|now| now != old)
                    && self.responsive(h)
                {
                    let fingerprint = fs::metadata(file)
                        .ok()
                        .and_then(|m| Some((m.len(), m.modified().ok()?)));
                    if fingerprint != last || fingerprint.is_none() {
                        last = fingerprint;
                        stable = Instant::now();
                    } else if stable.elapsed() >= Duration::from_millis(850)
                        && self.dialogs().is_empty()
                    {
                        break;
                    }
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
            self.wait_idle(h)?;
            self.post(h, WM_CLOSE, 0)?;
        }
        let end = Instant::now() + Duration::from_secs(34);
        while self.alive() {
            // A blank helper may precede the actual 28379 message. Some
            // localized builds use IDCANCEL as their only acknowledgement.
            if let Some(d) = self.dialogs().into_iter().find(|d| {
                (self.button(*d, 1).is_ok() || self.button(*d, 2).is_ok())
                    && !self.message(*d).trim().is_empty()
            }) {
                self.known(d, "close", log)?;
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
    fn only_a_known_lock_can_explain_inaccessible_input() {
        assert!(matches!(
            inaccessible_input(5, true),
            Ok(InputDesktop::Locked)
        ));
        assert!(inaccessible_input(5, false).is_err());
        assert!(inaccessible_input(6, true).is_err());
        assert_eq!(pane_errors(true, Some("Error: 2")), Some(2));
        assert_eq!(pane_errors(false, Some("Error: 2")), None);
        assert_eq!(pane_errors(true, Some("Error: 2 warnings")), None);
        assert_eq!(pane_errors(true, Some("Warning: 2")), None);
    }

    #[test]
    #[ignore = "inject only the locked input decision; execute GX Works2 on an actual separate desktop"]
    fn editor_real_injected_lock() {
        let root = crate::runtime::installation("").unwrap();
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("fx3u-blank.gxw");
        let candidate = crate::call(
            "gx_build_ladder",
            &json!({"cpu":"FX3U","path":file,
            "il":"LD X0\nOUT M40\nEND","confirm":true,"compile_native":false}),
        )
        .unwrap()
        .unwrap();
        assert_eq!(candidate["ok"], true);
        let InputDesktop::Visible(original) = input_identity().unwrap() else {
            panic!("test requires visible session")
        };
        let desktop = Desktop::create(
            false,
            crate::runtime::compiler_lock().unwrap(),
            inaccessible_input(5, true).unwrap(),
        )
        .unwrap();
        assert_ne!(original, desktop.name);
        let mut first = json!({});
        let mut second = json!({});
        desktop
            .pass(&root, &file, false, true, false, &mut first)
            .unwrap();
        let bytes = fs::read(&file).unwrap();
        desktop
            .pass(&root, &file, false, false, false, &mut second)
            .unwrap();
        assert_eq!(bytes, fs::read(&file).unwrap());
        assert_eq!(first["saveObserved"], true);
        for report in [&first, &second] {
            assert_eq!(report["lockedInputAtCreation"], true);
            assert_eq!(report["exitCode"], 0);
            assert_eq!(report["checkNoErrors"], true);
        }
        assert!(matches!(input_identity(),Ok(InputDesktop::Visible(name)) if name==original));
        println!("injected lock branch: {first} {second}");
    }

    #[test]
    #[ignore = "requires verified isolated editor backend and local GX Works2 1.620"]
    fn editor_real_pane_rejection() {
        assert_eq!(
            std::env::var("GXWORKS2_COMPILE_BACKEND").as_deref(),
            Ok("isolated-editor")
        );
        let tmp = tempfile::tempdir().unwrap();
        for (il, count) in [
            ("LD X0\nOUT M40\nLD X1\nOUT M40\nEND", 2),
            ("AND X0\nOUT M10\nEND", 1),
        ] {
            let out = tmp.path().join("denied.gxw");
            let result = crate::call(
                "gx_build_ladder",
                &json!({"cpu":"FX3U","path":out,"il":il,"confirm":true}),
            )
            .unwrap()
            .unwrap();
            let receipt = &result["nativeProjectCompile"];
            assert_eq!(result["ok"], false, "{result}");
            assert_eq!(receipt["errors"], count, "{result}");
            assert_eq!(receipt["checkStatus"], "rejected");
            assert_eq!(receipt["first"]["exitCode"], 0);
            assert!(!out.exists());
        }
    }

    #[test]
    fn rejects_plaintext_and_altered_receipts() {
        let raw = b"fake-fingerprint";
        assert!(protect(raw, false).is_err());
        let mut sealed = protect(raw, true).unwrap();
        assert_eq!(protect(&sealed, false).unwrap(), raw);
        let last = sealed.len() - 1;
        sealed[last] ^= 1;
        assert!(protect(&sealed, false).is_err());
        assert!(!valid_cases(&json!([{}, {}, {}, {}])));
    }
    #[test]
    fn unknown_language_does_not_discard_other_resources() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("GPPW2");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("GD2_RC_9876.dll"), b"not a menu").unwrap();
        let (known, unknown) = verified_menus(tmp.path());
        assert!(known.is_empty());
        assert_eq!(unknown, ["9876"]);
    }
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
        app.inspect(&observer, false, false, false, false, &mut info)
            .unwrap();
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

#[test]
fn summary_requires_unambiguous_zero_errors() {
    assert_eq!(warning_summary("0 个错误，2 个警告"), Some(2));
    assert_eq!(warning_summary("0 error(s), 3 warning(s)"), Some(3));
    assert_eq!(warning_summary("10 个错误，2 个警告"), None);
    assert_eq!(warning_summary("2 个警告"), None);
    for text in [
        "エラー 0 件、警告 2 件",
        "0 個錯誤，2 個警告",
        "오류 0개, 경고 2개",
    ] {
        assert_eq!(warning_summary(text), Some(2), "{text}");
        assert_eq!(warning_summary(&text.replace('0', "10")), None);
    }
    assert_eq!(norm("转换（&C）"), "转换(c)");
}

#[test]
fn compound_counts_and_negated_messages_are_strict() {
    for s in [
        "Error: 2",
        "Error: 2, Warning: 1",
        "Error: 2, Warning: 1, CheckWarning: 0",
    ] {
        assert_eq!(pane_errors(true, Some(s)), Some(2));
    }
    for s in [
        "Error: 2, Warning:",
        "Error: 1, CheckWarning: 3",
        "Error: 1, Warning: 0, Warning: 0",
        "Error: -2",
        "Error: 2xyz",
        "Error: 2, Warning: 0, CheckWarning: 0,Other: 1",
    ] {
        assert!(pane_errors(true, Some(s)).is_none(), "{s}");
    }
    assert_eq!(
        warning_summary("Checking program completed.\n0 errors, 2 warnings"),
        Some(2)
    );
    assert_eq!(warning_summary("エラー 0 件、ワーニング 2 件"), Some(2));
    assert!(no_check_errors(
        "Checking program completed.\nNo errors or warnings."
    ));
    assert!(no_check_errors("エラー・警告はありませんでした。"));
    assert!(!no_check_errors(
        "Checking program completed. No error found. Warning: 2"
    ));
    assert!(!no_check_errors(
        "エラー・警告はありませんでした。エラー 2 件"
    ));
    assert!(!old_project_notice("旧版本的GX Works2：请编译"));
    assert_eq!(dialog_category("旧バージョン"), "version_dialog");
    assert_eq!(dialog_category("보안 설정"), "security_dialog");
}

#[test]
#[ignore = "requires five GX Works2 language resource sets"]
fn match_installed_localized_messages() {
    let folder = crate::runtime::installation("").unwrap().join("GPPW2");
    let message = |dll: &str, lang: u32, id: u32| unsafe {
        let name = folder.join(format!("{dll}_RC_{lang}.dll"));
        let lib = LoadLibraryExW(
            wide(name.to_str().unwrap()).as_ptr(),
            null_mut(),
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        );
        assert!(!lib.is_null(), "{name:?}");
        let mut buf = [0u16; 4096];
        let n = LoadStringW(lib, id, buf.as_mut_ptr(), buf.len() as i32);
        FreeLibrary(lib);
        assert!(n > 0, "{name:?} {id}");
        label(&buf)
    };
    for lang in [936, 1252, 932, 950, 949] {
        for id in 20019..=20021 {
            let source = message("GD2MainFrmCompileResult", lang, id);
            let text = source.replacen("%d", "2", 1).replace("%d", "1");
            assert_eq!(pane_errors(true, Some(&text)), Some(2), "{lang}/{id}");
        }
        assert!(no_check_errors(&message("GD2Ctrl", lang, 15322)), "{lang}");
        assert!(
            old_project_notice(&message("GD2DataMng", lang, 10145)),
            "{lang}"
        );
        assert_eq!(
            dialog_category(&message("GD2Ctrl", lang, 15348)),
            "language_mismatch_dialog",
            "{lang}"
        );
        println!("validated {lang}: 20019/20020/20021/15322/10145/15348");
    }
}
