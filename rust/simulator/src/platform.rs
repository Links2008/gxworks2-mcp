use crate::{session::Session, Backend, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, BOOL, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
    UI::WindowsAndMessaging::{
        EnumChildWindows, GetClassNameW, GetDlgCtrlID, GetWindowTextW, GetWindowThreadProcessId,
        IsWindow, IsWindowVisible, PostMessageW, SendMessageTimeoutW, SMTO_ABORTIFHUNG,
    },
};
const ENGINE: &str = "4b401141a67a36c97b53bfd181b54255e0d320fa774cec7f151df55970658711";
const Q_ENGINE: &str = "ff679b6e96d38c3cea00892b6b1ecbfe2d0dd3b894addcc867e4e21bdb6db61e";
const FX_PATH: &str = "GX Simulator2/FXCPU/FXSimRun2.exe";
const Q_PATH: &str = "GX Simulator2/QCPU/QnXSimRun2.exe";
const GD2: &str = "aa8769de20e66b567e6844f480483b774cff4ba1464805de28ad59330dbcc55d";
const MANAGER: &str = "40cc359b6f6d7fdd05ddf89a2d31534244350fea8c882742feeebf01270a8e66";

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
fn utf16(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|v| *v == 0).unwrap_or(b.len())])
}
fn pids(name: &str) -> Result<Vec<u32>> {
    matching_pids(|exe| exe.eq_ignore_ascii_case(name))
}
fn simulator_ids() -> Result<Vec<u32>> {
    // Reject ambiguous installations and unhandled simulator types in the same snapshot.
    matching_pids(|exe| {
        [
            "FXSimRun2.exe",
            "QnXSimRun2.exe",
            "QnUDSimRun2.exe",
            "QnSimRun2.exe",
            "QuteSimRun.exe",
        ]
        .iter()
        .any(|x| exe.eq_ignore_ascii_case(x))
    })
}
fn matching_pids(matches: impl Fn(&str) -> bool) -> Result<Vec<u32>> {
    unsafe {
        let s = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if s == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let snap = Handle(s);
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of_val(&e) as u32;
        let mut ok = Process32FirstW(snap.0, &mut e);
        let mut out = vec![];
        while ok != 0 {
            if matches(&utf16(&e.szExeFile)) {
                out.push(e.th32ProcessID)
            }
            ok = Process32NextW(snap.0, &mut e);
        }
        Ok(out)
    }
}
fn image(pid: u32) -> Result<(Handle, PathBuf)> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | 0x100000, 0, pid);
        if h.is_null() {
            return Err("无法确认本地进程映像".into());
        }
        let handle = Handle(h);
        let mut buf = vec![0u16; 32768];
        let mut n = buf.len() as u32;
        if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok((handle, PathBuf::from(utf16(&buf[..n as usize]))))
    }
}
pub(crate) fn verified(path: &Path, expected: &str) -> Result<()> {
    if format!(
        "{:x}",
        Sha256::digest(std::fs::read(path).map_err(|e| e.to_string())?)
    ) != expected
    {
        return Err(format!("模拟器组件版本未核验: {}", path.display()));
    }
    Ok(())
}
fn component(path: &Path, expected: &str, mx: bool) -> Result<()> {
    if !mx {
        return verified(path, expected);
    }
    // Only the official COM path may use another build. The caller also
    // checks the registered directory and the live process/window owners.
    use std::os::windows::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() == 0 || meta.file_attributes() & 0x400 != 0 {
        return Err("模拟器组件路径或类型无效".into());
    }
    Ok(())
}
pub struct Engine {
    pub(crate) mx: bool,
    pub pid: u32,
    handle: Handle,
    pub path: PathBuf,
}
impl Engine {
    pub(crate) fn q_panel(&self) -> bool {
        self.path.ends_with(Q_PATH)
    }
    fn matches_install(&self, root: &Path) -> bool {
        self.path == root.join(if self.q_panel() { Q_PATH } else { FX_PATH })
    }
    pub fn bind_desktop(&self) -> Result<()> {
        self.check()?;
        let (_, expected) = frame()?;
        if !self.matches_install(&expected) {
            return Err("GX Works2 工程和虚拟 CPU 属于不同安装".into());
        }
        switches(&panel(self)?)?;
        Ok(())
    }
    pub(crate) fn check_handle(&self) -> Result<()> {
        if unsafe { WaitForSingleObject(self.handle.0, 0) } != 258 {
            return Err("虚拟 CPU 已退出".into());
        }
        Ok(())
    }
    pub fn check(&self) -> Result<()> {
        self.check_handle()?;
        if simulator_ids()? != [self.pid] {
            return Err("虚拟 CPU 实例已改变".into());
        }
        Ok(())
    }
    pub fn detect() -> Result<Option<Self>> {
        let ids = simulator_ids()?;
        if ids.is_empty() {
            return Ok(None);
        }
        if ids.len() != 1 {
            return Err("需要唯一 GX Simulator2 实例".into());
        }
        let (h, path) = image(ids[0])?;
        if !registered_engine(&path) {
            return Err("虚拟 CPU 路径不属于已登记的 GX Works2 安装".into());
        }
        let mx = Session::use_mx()?;
        if path.ends_with(Q_PATH) {
            if mx {
                return Err("QnX 仿真仅支持 builtin 模式".into());
            }
            verified(&path, Q_ENGINE)?;
        } else if path.ends_with(FX_PATH) {
            component(&path, ENGINE, mx)?;
        } else {
            return Err("未核验的虚拟 CPU 映像".into());
        }
        Ok(Some(Self {
            pid: ids[0],
            mx,
            handle: h,
            path,
        }))
    }
    pub fn require() -> Result<Self> {
        Self::detect()?.ok_or_else(|| "GX Simulator2 尚未运行".into())
    }
}
fn registered_engine(actual: &Path) -> bool {
    let relative = if actual.ends_with(Q_PATH) {
        Q_PATH
    } else if actual.ends_with(FX_PATH) {
        FX_PATH
    } else {
        return false;
    };
    use winreg::{
        enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY},
        RegKey,
    };
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let Ok(actual) = actual.canonicalize() else {
        return false;
    };
    for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        for (key, field) in [
            (
                r"SOFTWARE\MITSUBISHI\SWnDN-GPPW2\CurrentVersion",
                "InstallPath",
            ),
            (r"SOFTWARE\MITSUBISHI\SWnDN-GPPW2\App", "File Location"),
        ] {
            if let Ok(value) = hklm
                .open_subkey_with_flags(key, KEY_READ | view)
                .and_then(|k| k.get_value::<String, _>(field))
            {
                let path = PathBuf::from(value.trim().trim_matches('"'));
                let dir = if path
                    .file_name()
                    .is_some_and(|s| s.eq_ignore_ascii_case("GD2.exe"))
                {
                    path.parent().unwrap_or(&path)
                } else {
                    &path
                };
                if dir.is_absolute()
                    && [dir.to_owned(), dir.join("GPPW2")]
                        .iter()
                        .any(|d| d.join(relative).canonicalize().ok().as_ref() == Some(&actual))
                {
                    return true;
                }
            }
        }
        let Ok(uninstall) = hklm.open_subkey_with_flags(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            KEY_READ | view,
        ) else {
            continue;
        };
        for sub in uninstall.enum_keys().flatten() {
            let Ok(k) = uninstall.open_subkey(sub) else {
                continue;
            };
            if !k
                .get_value::<String, _>("DisplayName")
                .is_ok_and(|s| s.to_ascii_lowercase().contains("gx works2"))
            {
                continue;
            }
            let Ok(root) = k.get_value::<String, _>("InstallLocation") else {
                continue;
            };
            for dir in [PathBuf::from(&root), PathBuf::from(root).join("GPPW2")] {
                if dir.is_absolute()
                    && dir.join(relative).canonicalize().ok().as_ref() == Some(&actual)
                {
                    return true;
                }
            }
        }
    }
    false
}
#[derive(Clone)]
struct Window {
    h: HWND,
    pid: u32,
    kind: String,
    title: String,
    id: i32,
    visible: bool,
}
unsafe extern "system" fn visit(h: HWND, p: LPARAM) -> BOOL {
    let list = &mut *(p as *mut Vec<Window>);
    let mut title = [0u16; 2048];
    let mut class = [0u16; 256];
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    GetWindowTextW(h, title.as_mut_ptr(), title.len() as i32);
    GetClassNameW(h, class.as_mut_ptr(), class.len() as i32);
    list.push(Window {
        h,
        pid,
        kind: utf16(&class),
        title: utf16(&title),
        id: GetDlgCtrlID(h),
        visible: IsWindowVisible(h) != 0,
    });
    1
}
fn windows(parent: Option<HWND>) -> Vec<Window> {
    let mut v = Vec::new();
    unsafe {
        let p = &mut v as *mut _ as isize;
        if let Some(h) = parent {
            EnumChildWindows(h, Some(visit), p);
        } else {
            use windows_sys::Win32::System::StationsAndDesktops::{
                EnumDesktopWindows, GetThreadDesktop,
            };
            EnumDesktopWindows(GetThreadDesktop(GetCurrentThreadId()), Some(visit), p);
        }
    }
    v
}
fn message(w: &Window, msg: u32, wp: usize, lp: isize) -> Result<usize> {
    if unsafe { IsWindow(w.h) } == 0 {
        return Err("窗口已消失".into());
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(w.h, &mut pid) };
    if pid != w.pid {
        return Err("窗口所有者已改变".into());
    }
    let mut result = 0;
    if unsafe { SendMessageTimeoutW(w.h, msg, wp, lp, SMTO_ABORTIFHUNG, 2500, &mut result) } == 0 {
        return Err("模拟器控件无响应".into());
    }
    Ok(result)
}
fn simulation_label(caption: &str) -> bool {
    let name = caption
        .split('\t')
        .next()
        .unwrap_or("")
        .replace(['&', ' ', '　'], "")
        .to_lowercase();
    matches!(
        name.trim_end_matches("(s)"),
        "start/stopsimulation"
            | "模拟开始/停止"
            | "シミュレーション開始/停止"
            | "시뮬레이션시작/정지"
            | "開始/停止模擬"
    )
}
fn resource_language(folder: &Path, configured: std::io::Result<u32>) -> Option<u32> {
    let supported = [936, 950, 932, 949, 1252];
    match configured {
        Ok(code) => supported.contains(&code).then_some(code),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut choices = supported
                .into_iter()
                .filter(|code| folder.join(format!("GD2_RC_{code}.dll")).is_file());
            let code = choices.next()?;
            choices.next().is_none().then_some(code)
        }
        Err(_) => None,
    }
}

fn simulation_menu(frame: &Window, command: usize) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::FreeLibrary, System::LibraryLoader::*, UI::WindowsAndMessaging::*,
    };
    let Ok((_, exe)) = image(frame.pid) else {
        return false;
    };
    let Some(folder) = exe.parent() else {
        return false;
    };
    let configured = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\MITSUBISHI\SWnDN-GPPW2\App")
        .and_then(|k| k.get_value::<u32, _>("CodePage"));
    let Some(code) = resource_language(folder, configured) else {
        return false;
    };
    let path: Vec<u16> = folder
        .join(format!("GD2_RC_{code}.dll"))
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    unsafe {
        // Some GX Works2 frames use an MFC command bar instead of an HMENU.
        // Inspect only the language resource beside this registered editor.
        let dll = LoadLibraryExW(
            path.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        );
        if dll.is_null() {
            return false;
        }
        let menu = LoadMenuW(dll, 128usize as *const u16);
        let mut found = simulation_menu_items(menu);
        if command == 1251 {
            let mut text = [0u16; 128];
            let n = LoadStringW(dll, 1251, text.as_mut_ptr(), text.len() as i32);
            found = found && code == 936 && n > 0 && utf16(&text).trim() == "监视停止(全窗口)";
        }
        if !menu.is_null() {
            DestroyMenu(menu);
        }
        FreeLibrary(dll);
        found
    }
}
fn simulation_menu_items(menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        if menu.is_null() {
            return false;
        }
        for i in 0..GetMenuItemCount(menu) {
            let sub = GetSubMenu(menu, i);
            if sub.is_null() {
                continue;
            }
            for j in 0..GetMenuItemCount(sub) {
                if GetMenuItemID(sub, j) != 1677 {
                    continue;
                }
                let mut buf = [0u16; 256];
                GetMenuStringW(sub, j as u32, buf.as_mut_ptr(), 256, MF_BYPOSITION);
                return simulation_label(&utf16(&buf));
            }
        }
        false
    }
}
fn command(w: &Window, id: usize) -> Result<()> {
    if matches!(id, 1677 | 1251) && !simulation_menu(w, id) {
        return Err("无法核验 GX Works2 当前仿真或监视菜单，未发送命令".into());
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(w.h, &mut pid) };
    if pid != w.pid || unsafe { PostMessageW(w.h, 0x111, id, 0) } == 0 {
        return Err("无法发送到已核验的 GX 窗口".into());
    }
    Ok(())
}
fn frame() -> Result<(Window, PathBuf)> {
    let ids = pids("GD2.exe")?;
    let mut views: Vec<_> = windows(None)
        .into_iter()
        .filter(|w| w.visible && w.kind == "GXW2FrameWnd" && ids.contains(&w.pid))
        .collect();
    if views.len() != 1 {
        return Err("当前桌面需要唯一已打开工程的 GX Works2".into());
    }
    let w = views.pop().unwrap();
    if !w.title.to_lowercase().contains(".gxw") {
        return Err("请先打开要仿真的 GXW 工程".into());
    }
    let (_, exe) = image(w.pid)?;
    let mx = Session::use_mx()?;
    component(&exe, GD2, mx)?;
    let engine = exe
        .parent()
        .ok_or("GX 安装路径无效")?
        .join("GX Simulator2/FXCPU/FXSimRun2.exe");
    if !registered_engine(&engine) {
        return Err("编辑器和仿真器不属于已登记安装".into());
    }
    component(&engine, ENGINE, mx)?;
    component(
        &exe.parent()
            .unwrap()
            .join("GX Simulator2/Common/SimManager.exe"),
        MANAGER,
        mx,
    )?;
    Ok((w, exe.parent().unwrap().to_path_buf()))
}
fn panel(engine: &Engine) -> Result<Window> {
    let manager = engine
        .path
        .parent()
        .and_then(Path::parent)
        .ok_or("模拟器安装路径无效")?
        .join("Common/SimManager.exe");
    let mut views = vec![];
    for w in windows(None)
        .into_iter()
        .filter(|w| w.visible && w.title == "GX Simulator2")
    {
        if let Ok((_, p)) = image(w.pid) {
            if p == manager {
                component(&p, MANAGER, engine.mx)?;
                views.push(w)
            }
        }
    }
    if views.len() != 1 {
        return Err("未找到与虚拟 CPU 对应的唯一面板".into());
    }
    Ok(views.remove(0))
}
fn switches(panel: &Window) -> Result<(Window, Window)> {
    let buttons: Vec<_> = windows(Some(panel.h))
        .into_iter()
        .filter(|w| {
            w.pid == panel.pid
                && w.kind.eq_ignore_ascii_case("button")
                && matches!(w.id, 1008 | 1009)
        })
        .collect();
    if buttons.len() != 2 {
        return Err("模拟器开关结构不匹配".into());
    }
    let stop = buttons
        .iter()
        .find(|w| w.id == 1008 && w.title == "STOP")
        .ok_or("找不到 STOP 开关")?;
    let run = buttons
        .iter()
        .find(|w| w.id == 1009 && w.title == "RUN")
        .ok_or("找不到 RUN 开关")?;
    Ok((stop.clone(), run.clone()))
}
fn switch(mode: &(Window, Window)) -> Result<&'static str> {
    let stop = message(&mode.0, 0xf0, 0, 0)?;
    let run = message(&mode.1, 0xf0, 0, 0)?;
    Ok(match (stop, run) {
        (1, 0) => "stop",
        (0, 1) => "run",
        _ => "unknown",
    })
}
pub(crate) fn verify_mx_session(mx: &mut crate::mx::Mx) -> Result<()> {
    mx.ensure_instance()?;
    let state = switch(&switches(&panel(mx.engine())?)?)?;
    if !agrees(state, mx.read("M8000")?) {
        return Err("GX Simulator2 面板开关与 MX 的 M8000 读回不一致".into());
    }
    mx.ensure_instance()
}
fn agrees(state: &str, raw: i32) -> bool {
    matches!((state, raw), ("run", 1) | ("stop", 0))
}
#[test]
fn mx_must_confirm_the_simulated_switch() {
    assert!(agrees("run", 1) && agrees("stop", 0));
    assert!(!agrees("unknown", 0) && !agrees("run", 0) && !agrees("stop", 1) && !agrees("run", 2));
}
fn status_mx(mx: &mut Session) -> Result<Value> {
    mx.ensure_instance()?;
    let p = panel(mx.engine())?;
    let mode = switch(&switches(&p)?)?;
    let raw = mx.read("M8000")?;
    if raw != 0 && raw != 1 {
        return Err("M8000 位读回无效".into());
    }
    mx.ensure_instance()?;
    Ok(
        json!({"ok":true,"active":true,"pid":mx.pid(),"engine":mx.engine().path,"cpuSwitch":mode,"runState":if raw==1{"run"}else{"stop"},"engineSha256":if mx.engine().mx{None}else{Some(ENGINE)},"backend":if mx.engine().mx{"mx"}else{"builtin"},"physicalPlc":false}),
    )
}

pub(crate) fn installation_status(root: Option<&str>) -> Value {
    use winreg::{
        enums::{HKEY_CLASSES_ROOT, KEY_READ, KEY_WOW64_32KEY},
        RegKey,
    };
    let mx_registered = RegKey::predef(HKEY_CLASSES_ROOT)
        .open_subkey_with_flags(r"ActProgType.ActProgType\CLSID", KEY_READ | KEY_WOW64_32KEY)
        .and_then(|key| key.get_value::<String, _>(""))
        .is_ok();
    let backend = std::env::var("GXWORKS2_SIMULATOR_BACKEND").unwrap_or_else(|_| "builtin".into());
    let files = (|| {
        let root = PathBuf::from(root.ok_or("未发现 GX Works2 安装根目录")?);
        if !root.is_absolute() {
            return Err("安装根目录须为绝对路径".into());
        }
        let folder = if root.join("GD2.exe").is_file() {
            root
        } else {
            root.join("GPPW2")
        };
        let mx = Session::use_mx()?;
        if !registered_engine(&folder.join("GX Simulator2/FXCPU/FXSimRun2.exe")) {
            return Err("安装目录未登记".into());
        }
        for (relative, hash) in [
            ("GD2.exe", GD2),
            ("GX Simulator2/FXCPU/FXSimRun2.exe", ENGINE),
            ("GX Simulator2/Common/SimManager.exe", MANAGER),
        ] {
            component(&folder.join(relative), hash, mx)?;
        }
        Ok::<_, String>(())
    })();
    let suggestion = match (files.is_ok(), backend.as_str(), mx_registered) {
        (false, _, _) => "当前可使用离线读取和预览。仿真需要已验收的 GX Works2 引擎。",
        (true, "mx", false) => {
            "MX 后端需要已登记的 32 位 MX Component。内置后端仅支持已核验的引擎版本。"
        }
        (true, "mx" | "builtin", _) => "启动虚拟 CPU 后通过 gx_simulator_status 核对会话。",
        _ => "将 GXWORKS2_SIMULATOR_BACKEND 设置为 builtin 或 mx。",
    };
    json!({"backend":backend,"engineVerified":files.is_ok() && backend=="builtin","registeredComponents":files.is_ok(),"mxSessionVerified":false,"engineError":files.err(),
        "mxRegistered32Bit":mx_registered,"suggestion":suggestion})
}

fn q_status(e: &Engine) -> Result<Value> {
    e.bind_desktop()?;
    let mode = switch(&switches(&panel(e)?)?)?;
    e.check()?;
    let engine = Engine::require()?;
    if engine.pid != e.pid {
        return Err("Q 虚拟 CPU 已切换".into());
    }
    let session = crate::q_sim::QSession::connect(engine)?;
    let state = session.state()?;
    Ok(
        json!({"ok":true,"active":true,"pid":e.pid,"engine":e.path,"engineSha256":Q_ENGINE,
        "cpuSwitch":mode,"runState":state,"backend":"q-simulator2","deviceAccess":true,
        "cpu":session.cpu,"xyRadix":16,"physicalPlc":false}),
    )
}
fn engine_status(engine: Engine) -> Result<Value> {
    if engine.q_panel() {
        q_status(&engine)
    } else {
        status_mx(&mut Session::connect(engine, false)?)
    }
}
pub fn status() -> Result<Value> {
    match Engine::detect()? {
        None => Ok(json!({"ok":true,"active":false,"physicalPlc":false})),
        Some(engine) => engine_status(engine),
    }
}
pub fn control(action: &str) -> Result<Value> {
    if !matches!(action, "run" | "stop") {
        return Err("CPU操作仅支持run或stop".into());
    }
    let engine = Engine::require()?;
    if engine.q_panel() {
        let before = q_status(&engine)?;
        if before["cpuSwitch"] == action && before["runState"] == action {
            return Ok(before);
        }
        let p = panel(&engine)?;
        engine.check()?;
        set_switch(&p, action)?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            let state = q_status(&engine)?;
            if state["cpuSwitch"] == action && state["runState"] == action {
                return Ok(state);
            }
            thread::sleep(Duration::from_millis(100));
        }
        return Err("QnX 面板开关未确认".into());
    }
    let mut mx = Session::connect(engine, false)?;
    let before = status_mx(&mut mx)?;
    if before["runState"] == action && before["cpuSwitch"] == action {
        return Ok(before);
    }
    let p = panel(mx.engine())?;
    set_switch(&p, action)?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        mx.ensure_instance()?;
        let result = status_mx(&mut mx)?;
        if result["cpuSwitch"] == action && result["runState"] == action {
            return Ok(result);
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("虚拟 CPU 模式切换未通过 M8000 核验".into())
}
fn set_switch(p: &Window, action: &str) -> Result<()> {
    let buttons = switches(p)?;
    let run = action == "run";
    // Simulator2 radio controls and their owner only. No global input.
    message(&buttons.0, 0xf1, (!run) as usize, 0)?;
    message(&buttons.1, 0xf1, run as usize, 0)?;
    let active = if run { &buttons.1 } else { &buttons.0 };
    message(p, 0x111, active.id as usize, active.h as isize)?;
    Ok(())
}
fn dialogs(owner: u32) -> Vec<Window> {
    windows(None)
        .into_iter()
        .filter(|w| w.visible && w.pid == owner && w.kind == "#32770")
        .collect()
}
fn transfer_title(name: &str) -> bool {
    matches!(
        name.to_lowercase().replace([' ', '　'], "").as_str(),
        "plc写入"
            | "plc寫入"
            | "pc書込"
            | "pc書込み"
            | "pc書き込み"
            | "plc書込"
            | "plc書込み"
            | "plc書き込み"
            | "plc쓰기"
            | "writetoplc"
            | "plcwrite"
    )
}
fn q_transfer_verified(log: &str) -> bool {
    // Only the pinned Simplified Chinese QnX engine has a verified transfer profile.
    let mut parameters = false;
    let mut main = false;
    for row in log.lines() {
        if let Some((label, value)) = row.rsplit_once([':', '：']) {
            let key = label.split_whitespace().collect::<String>().to_uppercase();
            let done = value.trim() == "完成";
            match key.as_str() {
                "参数写入" if !parameters && done => parameters = true,
                "程序(MAIN)写入" if !main && done => main = true,
                "参数写入" | "程序(MAIN)写入" => return false,
                _ => {}
            }
        }
    }
    main && parameters
}
#[test]
fn q_requires_both_parameters_and_main() {
    assert!(q_transfer_verified(
        "参数 写入 : 完成\n程序 (MAIN) 写入 : 完成"
    ));
    assert!(!q_transfer_verified(
        "参数 写入 : 完成\n程序 (MAIN) 写入 : 取消"
    ));
    assert!(!q_transfer_verified("程序 (MAIN) 写入 : 完成"));
}
fn transfer_complete(log: &str) -> Result<bool> {
    let mut finished = false;
    let mut completed = false;
    for row in log.lines() {
        let Some((name, status)) = row.rsplit_once([':', '：']) else {
            continue;
        };
        let name = name.trim().to_lowercase();
        let status = status
            .trim()
            .trim_end_matches(['。', '.'])
            .trim_end()
            .to_lowercase();
        if [
            "错误",
            "失败",
            "error",
            "failed",
            "failure",
            "エラー",
            "失敗",
            "錯誤",
            "오류",
            "실패",
            "에러",
            "异常",
            "異常",
            "중단",
        ]
        .iter()
        .any(|s| status.starts_with(s))
        {
            return Err(format!("仿真传输失败：{row}"));
        }
        completed |= matches!(
            status.as_str(),
            "完成"
                | "完了"
                | "完了しました"
                | "正常に完了しました"
                | "완료하였습니다"
                | "완료했습니다"
                | "완료되었습니다"
                | "正常終了"
                | "완료"
                | "정상 완료"
                | "completed"
                | "complete"
                | "successfully completed"
        );
        finished |= transfer_title(&name)
            && matches!(
                status.as_str(),
                "结束"
                    | "結束"
                    | "終了"
                    | "終了しました"
                    | "종료"
                    | "종료하였습니다"
                    | "종료되었습니다"
                    | "end"
                    | "finished"
                    | "completed"
            );
    }
    Ok(completed && finished)
}

#[test]
fn transfer_matches_result_fields() {
    assert!(transfer_complete("程序 (错误处理) 写入 : 完成\r\nPLC写入 : 结束\r\n").unwrap());
    assert!(transfer_complete("Program (failure) : Completed\nWrite to PLC : End").unwrap());
    assert!(transfer_complete("程序 写入 : 失败\nPLC写入 : 结束").is_err());
    assert!(!transfer_complete("PLC写入 : 结束").unwrap());
}

// A multi-chart FX project can keep reading the virtual CPU after the
// manager closes. Only use the verified Simplified Chinese monitor command
// for this one confirmed project. Never act on a different frame or session.
fn monitor_state(title: &str) -> Option<bool> {
    if !title.starts_with('[') {
        return None;
    }
    let (_, mode) = title.split_once(']')?;
    let mode = mode.trim_start();
    if mode.starts_with("监视 执行中") {
        Some(false)
    } else if mode.starts_with("监视 停止中") {
        Some(true)
    } else {
        None
    }
}
fn project_monitors(w: &Window) -> Vec<(isize, bool)> {
    let mut views: Vec<_> = windows(Some(w.h))
        .into_iter()
        .filter(|c| c.pid == w.pid)
        .filter_map(|c| monitor_state(&c.title).map(|stopped| (c.h as isize, stopped)))
        .collect();
    views.sort_unstable();
    views
}
fn drain_monitors(w: &Window, e: &Engine) -> Result<usize> {
    if e.mx || e.q_panel() {
        return Ok(0);
    }
    let views = project_monitors(w);
    if views.len() < 2 {
        return Ok(0);
    }
    e.check()?;
    if !dialogs(w.pid).is_empty() {
        return Err("监视停止前已有对话框，未执行关闭".into());
    }
    if views.iter().any(|v| !v.1) {
        command(w, 1251)?;
    }
    let start = Instant::now();
    let mut stable = None;
    while start.elapsed() < Duration::from_secs(7) {
        thread::sleep(Duration::from_millis(100));
        let current = project_monitors(w);
        if current.len() >= views.len()
            && current.iter().all(|v| v.1)
            && views
                .iter()
                .all(|v| current.binary_search(&(v.0, true)).is_ok())
        {
            if stable.as_ref() == Some(&current) {
                let (again, install) = frame()?;
                if again.h != w.h
                    || again.pid != w.pid
                    || !e.matches_install(&install)
                    || !dialogs(w.pid).is_empty()
                    || project_monitors(w) != current
                {
                    return Err("停止监视期间目标或对话框变化，已取消关闭".into());
                }
                e.check()?;
                return Ok(current.len());
            }
            stable = Some(current);
        } else {
            stable = None;
        }
    }
    Err("多个监视窗口未全部停止，保留虚拟 CPU，请核对当前仿真状态".into())
}

#[test]
fn distinguish_running_stopped_and_unrelated_windows() {
    assert_eq!(
        monitor_state("[PRG]监视 执行中 001:Block1 (只读)"),
        Some(false)
    );
    assert_eq!(
        monitor_state("[PRG]监视 停止中 000:Block (只读)"),
        Some(true)
    );
    assert_eq!(monitor_state("[PRG]写入 监视 停止中"), None);
    assert_eq!(monitor_state("监视 停止中"), None);
}

fn monitoring(frame: &Window) -> bool {
    windows(Some(frame.h))
        .iter()
        .filter(|v| v.pid == frame.pid)
        .any(|v| {
            let title = v.title.to_lowercase();
            title.starts_with('[')
                && title.split_once(']').is_some_and(|(_, mode)| {
                    let mode = mode.trim_start();
                    mode.starts_with("监视")
                        || mode.starts_with("monitor")
                        || mode.starts_with("監視")
                        || mode.starts_with("モニタ")
                        || mode.starts_with("모니터")
                })
        })
}

// During rapid Simulator2 restarts GX can briefly present a generic
// application caption before it initializes the transfer dialog. Never send
// that window commands. A persistent generic dialog remains an error.
fn component_error(dialogs: &[Window]) -> Option<String> {
    // Read the fixed diagnostic only. Never acknowledge this or any unknown modal.
    for dlg in dialogs.iter().filter(|w| w.title == "MELSOFT应用程序") {
        for child in windows(Some(dlg.h))
            .into_iter()
            .filter(|w| w.pid == dlg.pid && w.kind == "Static")
            .take(6)
        {
            let mut buf = [0u16; 512];
            if message(&child, 0x000d, buf.len(), buf.as_mut_ptr() as isize).is_ok()
                && utf16(&buf).contains("<ES:02000006>")
            {
                return Some("gx_runtime_busy: MELSOFT ES:02000006，GX 提示重新启动。已保留对话框，请核对工程和虚拟 CPU 状态，未自动确认或重启".into());
            }
        }
    }
    None
}
fn settling_dialog(title: &str, age: Duration) -> bool {
    title == "MELSOFT应用程序" && age < Duration::from_millis(1500)
}
#[test]
fn startup_dialog_grace_is_bounded_and_specific() {
    assert!(settling_dialog("MELSOFT应用程序", Duration::ZERO));
    assert!(!settling_dialog(
        "MELSOFT应用程序",
        Duration::from_millis(1500)
    ));
    assert!(!settling_dialog("未识别的确认框", Duration::ZERO));
    assert!(!transfer_title("MELSOFT应用程序"));
}

pub fn start() -> Result<Value> {
    let (w, expected) = frame()?;
    let pending = dialogs(w.pid);
    if !pending.is_empty() {
        return Err(component_error(&pending).unwrap_or_else(|| "GX Works2 有待处理对话框".into()));
    }
    if let Some(e) = Engine::detect()? {
        if !e.matches_install(&expected) {
            return Err("虚拟 CPU 来自其他安装".into());
        }
        let mut seen = engine_status(e)?;
        seen["alreadyRunning"] = true.into();
        return Ok(seen);
    }
    Session::preflight()?;
    command(&w, 1677)?;
    let start = Instant::now();
    let mut collected = vec![];
    let mut acknowledged = None;
    let mut generic_since = None;
    while start.elapsed() < Duration::from_secs(30) {
        let pending = dialogs(w.pid);
        if pending.iter().any(|d| d.title == "MELSOFT应用程序") {
            let since = generic_since.get_or_insert_with(Instant::now);
            if settling_dialog("MELSOFT应用程序", since.elapsed()) {
                thread::sleep(Duration::from_millis(50));
                continue;
            }
            return Err(component_error(&pending).unwrap_or_else(|| {
                "仿真启动出现持续的 MELSOFT应用程序 对话框，未执行确认".into()
            }));
        }
        generic_since = None;
        for dlg in pending {
            // A native conversion/transfer progress window can precede the
            // final virtual transfer report. Observe only and wait for it to close.
            if matches!(
                dlg.title.as_str(),
                "进度状态"
                    | "進度狀態"
                    | "進捗状況"
                    | "進捗状態"
                    | "진행 상태"
                    | "진행상태"
                    | "Progress Status"
                    | "Progress"
            ) {
                continue;
            }
            if !transfer_title(&dlg.title) {
                return Err(format!("仿真启动出现未知对话框：{}", dlg.title));
            }
            if acknowledged == Some(dlg.h) {
                continue;
            }
            if let Some(log) = windows(Some(dlg.h))
                .into_iter()
                .find(|c| c.pid == w.pid && c.id == 3008)
            {
                let mut buf = [0u16; 8192];
                let _ = message(&log, 0x000d, buf.len(), buf.as_mut_ptr() as isize)?;
                let text = utf16(&buf);
                if transfer_complete(&text)? {
                    let Some(engine) = Engine::detect()? else {
                        continue;
                    };
                    if !engine.matches_install(&expected) {
                        return Err("传输报告对应的模拟器安装未核实".into());
                    }
                    if engine.q_panel() && !q_transfer_verified(&text) {
                        return Err("Q 仿真未核实参数及 MAIN 的传送完成回执".into());
                    }
                    collected.push(text);
                    command(&dlg, 3001)?;
                    acknowledged = Some(dlg.h);
                }
            }
        }
        if !collected.is_empty() && dialogs(w.pid).is_empty() && monitoring(&w) {
            if let Some(e) = Engine::detect()? {
                if !e.matches_install(&expected) {
                    return Err("仿真实例未匹配本次启动".into());
                }
                if panel(&e).is_ok() {
                    let mut report = engine_status(e)?;
                    if report["cpuSwitch"] != "unknown" && report["runState"] == report["cpuSwitch"]
                    {
                        if report["backend"] == "q-simulator2" {
                            report["transferScope"] = json!(["parameters", "MAIN"]);
                        }
                        report["transferReports"] = json!(collected);
                        report["transferConfirmed"] = true.into();
                        report["projectWindow"] = w.title.into();
                        return Ok(report);
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(100))
    }
    Err("仿真启动未在限时内完成传输与状态核验".into())
}
pub fn stop() -> Result<Value> {
    let Some(e) = Engine::detect()? else {
        return Ok(json!({"ok":true,"active":false,"alreadyStopped":true,"physicalPlc":false}));
    };
    let (w, expected) = frame()?;
    let pending = dialogs(w.pid);
    if !e.matches_install(&expected) || !pending.is_empty() {
        return Err(component_error(&pending)
            .unwrap_or_else(|| "保留当前工程/对话框，无法确认仿真停止目标".into()));
    }
    switches(&panel(&e)?)?;
    if e.mx {
        let mut mx = Session::connect(Engine::require()?, false)?;
        if mx.pid() != e.pid {
            return Err("虚拟 CPU 实例已改变".into());
        }
        status_mx(&mut mx)?;
    }
    if !monitoring(&w) {
        return Err("工程未处于仿真监视".into());
    }
    let stopped_views = drain_monitors(&w, &e)?;
    e.check()?;
    command(&w, 1677)?;
    if unsafe { WaitForSingleObject(e.handle.0, 20000) } != 0 {
        return Err("虚拟 CPU 未在限时内退出".into());
    }
    if !simulator_ids()?.is_empty() {
        return Err("模拟器实例已改变".into());
    }
    Ok(json!({"ok":true,"active":false,"physicalPlc":false,"stoppedMonitorWindows":stopped_views}))
}

#[test]
fn localized_transfer_requires_both_rows_and_denies_errors() {
    for (done, end, err) in [
        ("程式: 完成", "PLC寫入: 結束", "錯誤"),
        ("プログラム: 完了", "PLC書込: 終了", "エラー"),
        ("프로그램: 완료", "PLC 쓰기: 종료", "실패"),
    ] {
        assert!(transfer_complete(&format!("{done}\n{end}")).unwrap());
        assert!(!transfer_complete(end).unwrap());
        assert!(transfer_complete(&format!("{done}\nx: {err}\n{end}")).is_err());
    }
}
#[test]
fn only_com_permits_different_component_digest() {
    let f = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(f.path(), b"test version").unwrap();
    assert!(component(f.path(), ENGINE, false).is_err());
    assert!(component(f.path(), ENGINE, true).is_ok());
    assert!(!registered_engine(f.path()));
}

#[test]
fn simulator_menu_must_be_the_offline_toggle() {
    for label in [
        "&Start/Stop Simulation",
        "模拟开始/停止(&S)",
        "シミュレーション開始/停止(&S)",
        "시뮬레이션 시작/정지(&S)",
        "開始/停止模擬(&S)",
    ] {
        assert!(simulation_label(label));
    }
    assert!(!simulation_label("Write to PLC"));
}

#[test]
fn native_transfer_titles_and_completion_forms() {
    for name in ["PC書込", "PC書込み", "PC書き込み"] {
        assert!(transfer_title(name));
        assert!(transfer_complete(&format!("プログラム: 完了しました。\n{name}: 終了")).unwrap());
    }
    assert!(transfer_complete("프로그램: 완료하였습니다.\nPLC 쓰기: 종료").unwrap());
    assert!(!transfer_complete("プログラム: 完了しましたがエラーあり\nPC書込: 終了").unwrap());
    assert!(transfer_complete("プログラム: 失敗\nPC書込: 終了").is_err());
}

#[test]
fn resource_fallback_needs_exactly_one_language_and_a_missing_key() {
    use std::io::ErrorKind;
    let missing = || Err(std::io::Error::from(ErrorKind::NotFound));
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    assert_eq!(resource_language(path, missing()), None);
    std::fs::write(path.join("GD2_RC_932.dll"), b"sample").unwrap();
    assert_eq!(resource_language(path, missing()), Some(932));
    assert_eq!(resource_language(path, Ok(0)), None);
    assert_eq!(
        resource_language(path, Err(ErrorKind::PermissionDenied.into())),
        None
    );
    std::fs::write(path.join("GD2_RC_936.dll"), b"sample").unwrap();
    assert_eq!(resource_language(path, missing()), None);
    assert_eq!(resource_language(path, Ok(936)), Some(936));
}
