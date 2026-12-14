use crate::{flag, text, workspace, Result};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND as ComHwnd,
    System::{
        Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
        Ole::{OleInitialize, OleUninitialize},
    },
    UI::Accessibility::*,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM},
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
        Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
    UI::WindowsAndMessaging::*,
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Window(pub HWND);
impl Window {
    pub fn class(self) -> String {
        let mut b = [0u16; 256];
        let n = unsafe { GetClassNameW(self.0, b.as_mut_ptr(), 256) };
        String::from_utf16_lossy(&b[..n.max(0) as usize])
    }
    pub fn label(self) -> String {
        let mut b = vec![0u16; 8192];
        match self.send(WM_GETTEXT, b.len(), b.as_mut_ptr() as isize) {
            Ok(n) => String::from_utf16_lossy(&b[..n.min(b.len())]),
            Err(_) => String::new(),
        }
    }
    pub fn pid(self) -> u32 {
        let mut v = 0;
        unsafe { GetWindowThreadProcessId(self.0, &mut v) };
        v
    }
    pub fn enabled(self) -> bool {
        unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(self.0) != 0 }
    }
    pub fn visible(self) -> bool {
        unsafe { IsWindowVisible(self.0) != 0 }
    }
    pub fn id(self) -> i32 {
        unsafe { GetDlgCtrlID(self.0) }
    }
    pub fn send(self, msg: u32, w: usize, l: isize) -> Result<usize> {
        let mut value = 0;
        let ok = unsafe {
            SendMessageTimeoutW(
                self.0,
                msg,
                w,
                l,
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                1500,
                &mut value,
            )
        };
        if ok == 0 {
            Err(format!("GX Works2 控件消息超时或失败 ({msg})"))
        } else {
            Ok(value)
        }
    }
    pub fn post(self, msg: u32, w: usize, l: isize) -> Result<()> {
        if unsafe { PostMessageW(self.0, msg, w, l) } == 0 {
            Err(std::io::Error::last_os_error().to_string())
        } else {
            Ok(())
        }
    }
    pub fn children(self) -> Vec<Self> {
        all(Some(self))
            .into_iter()
            .filter(|h| unsafe { GetParent(h.0) == self.0 })
            .collect()
    }
    pub fn control(self, id: i32, class: &str, caption: Option<&str>) -> Result<Self> {
        let items: Vec<_> = self
            .children()
            .into_iter()
            .filter(|h| {
                h.id() == id && h.class() == class && caption.is_none_or(|s| h.label() == s)
            })
            .collect();
        if items.len() == 1 {
            Ok(items[0])
        } else {
            Err(format!("{} 控件未唯一识别: {id} {class}", self.label()))
        }
    }
    pub fn click(self) -> Result<()> {
        if !self.enabled() {
            return Err("目标按钮已禁用".into());
        }
        self.post(BM_CLICK, 0, 0)
    }
}
unsafe extern "system" fn collect(h: HWND, l: LPARAM) -> i32 {
    unsafe { (*(l as *mut Vec<Window>)).push(Window(h)) };
    1
}
pub fn all(parent: Option<Window>) -> Vec<Window> {
    let mut out = vec![];
    unsafe {
        if let Some(p) = parent {
            EnumChildWindows(p.0, Some(collect), &mut out as *mut _ as isize);
        } else {
            use windows_sys::Win32::System::{
                StationsAndDesktops::{EnumDesktopWindows, GetThreadDesktop},
                Threading::GetCurrentThreadId,
            };
            let desktop = GetThreadDesktop(GetCurrentThreadId());
            if !desktop.is_null() {
                EnumDesktopWindows(desktop, Some(collect), &mut out as *mut _ as isize);
            }
        }
    }
    out
}
pub fn dialogs(pid: u32) -> Vec<Window> {
    all(None)
        .into_iter()
        .filter(|h| h.pid() == pid && h.visible() && h.class() == "#32770")
        .collect()
}
fn pending(pid: u32) -> Option<Value> {
    for d in dialogs(pid) {
        let buttons = d
            .children()
            .into_iter()
            .filter(|w| w.visible() && w.enabled() && w.class() == "Button")
            .map(|w| w.label())
            .collect::<Vec<_>>();
        if buttons
            .iter()
            .any(|b| matches_name(b, &["是", "Yes", "确定", "OK", "保存", "Save"]))
        {
            let prompt = d
                .children()
                .into_iter()
                .filter(|w| w.class() == "Static")
                .map(|w| w.label())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            return Some(
                json!({"ok":false,"needsUserConfirmation":true,"dialog":d.label(),"prompt":prompt}),
            );
        }
    }
    None
}
pub fn wait<T>(seconds: f64, label: &str, mut check: impl FnMut() -> Option<T>) -> Result<T> {
    let t = Instant::now();
    loop {
        if let Some(value) = check() {
            return Ok(value);
        }
        if t.elapsed().as_secs_f64() >= seconds {
            return Err(format!("等待{label}超时"));
        }
        thread::sleep(Duration::from_millis(100))
    }
}
struct Lock(windows_sys::Win32::Foundation::HANDLE);
impl Lock {
    fn new(pid: u32) -> Result<Self> {
        let h = unsafe {
            CreateMutexW(
                std::ptr::null(),
                0,
                wide(&format!(r"Local\GXWorks2MCP.DesktopBridge.{pid}")).as_ptr(),
            )
        };
        if h.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        match unsafe { WaitForSingleObject(h, 0) } {
            0 | 128 => Ok(Self(h)),
            _ => {
                unsafe { CloseHandle(h) };
                Err("另一个 GX 桌面操作正在进行".into())
            }
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}
struct Apartment;
impl Apartment {
    fn new() -> Result<Self> {
        unsafe { OleInitialize(None) }.map_err(|e| e.to_string())?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { OleUninitialize() }
    }
}
pub struct Session {
    pub frame: Window,
    pub pid: u32,
    automation: IUIAutomation,
    _apartment: Apartment,
    _lock: Lock,
}
impl Session {
    pub fn attach(hint: &str) -> Result<Self> {
        let mut candidates = all(None).into_iter().filter(|w| {
            w.class() == "GXW2FrameWnd"
                && w.visible()
                && w.label().to_lowercase().contains(&hint.to_lowercase())
        });
        let frame = candidates.next().ok_or("未找到匹配的 GX Works2 主窗口")?;
        if candidates.next().is_some() {
            return Err("存在多个匹配的 GX Works2 窗口，请指定明确 title_hint".into());
        }
        let pid = frame.pid();
        let lock = Lock::new(pid)?;
        if crate::menu::image_path(frame).is_none() {
            return Err("未能核对 GX Works2 主窗口的进程身份".into());
        }
        if !dialogs(pid).is_empty() || !frame.enabled() {
            return Err("GX Works2 有未处理的窗口，请完成后重试".into());
        }
        let apartment = Apartment::new()?;
        let automation: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| e.to_string())?;
        use windows::core::Interface;
        if let Ok(options) = automation.cast::<IUIAutomation2>() {
            unsafe {
                options
                    .SetConnectionTimeout(2500)
                    .and_then(|_| options.SetTransactionTimeout(3000))
            }
            .map_err(|e| e.to_string())?;
        }
        Ok(Self {
            frame,
            pid,
            automation,
            _apartment: apartment,
            _lock: lock,
        })
    }
    pub fn element(&self, w: Window) -> Result<IUIAutomationElement> {
        unsafe { self.automation.ElementFromHandle(ComHwnd(w.0)) }.map_err(|e| e.to_string())
    }
    pub fn invoke(&self, el: &IUIAutomationElement) -> Result<()> {
        unsafe {
            el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                .and_then(|p| p.Invoke())
        }
        .map_err(|e| e.to_string())
    }
    fn find(
        &self,
        w: Window,
        kind: UIA_CONTROLTYPE_ID,
        names: &[&str],
    ) -> Result<IUIAutomationElement> {
        let root = self.element(w)?;
        let found = unsafe {
            let condition = self
                .automation
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &kind.0.into())
                .map_err(|e| e.to_string())?;
            let arr = root
                .FindAll(TreeScope_Descendants, &condition)
                .map_err(|e| e.to_string())?;
            let count = arr.Length().map_err(|e| e.to_string())?;
            (0..count).filter_map(|i| arr.GetElement(i).ok()).find(|e| {
                e.CurrentIsEnabled().is_ok_and(|v| v.as_bool())
                    && e.CurrentName()
                        .is_ok_and(|s| matches_name(&s.to_string(), names))
            })
        };
        found.ok_or_else(|| format!("无法定位可用控件 {}", names.join("/")))
    }
    pub fn menu(&self, top: &[&str], leaf: &[&str]) -> Result<&'static str> {
        if !dialogs(self.pid).is_empty() {
            return Err("GX Works2 有未处理的对话框".into());
        }
        if let Some(id) = crate::menu::resource_command(self.frame, top, leaf) {
            self.frame.post(WM_COMMAND, id, 0)?;
            return Ok("validated-resource-command");
        }
        let parent = self.find(self.frame, UIA_MenuItemControlTypeId, top)?;
        unsafe {
            parent
                .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                    UIA_ExpandCollapsePatternId,
                )
                .and_then(|p| p.Expand())
        }
        .map_err(|e| e.to_string())?;
        let item = wait(4., "菜单项", || {
            self.find(self.frame, UIA_MenuItemControlTypeId, leaf).ok()
        })?;
        self.invoke(&item)?;
        Ok("menu-leaf-invoke")
    }
    pub fn ladder(&self) -> Result<String> {
        let title = self.frame.label();
        if title.contains("[PRG]") || title.contains("MAIN") {
            Ok(title)
        } else {
            Err(format!("GX Works2 未显示打开的梯形图程序：{title}"))
        }
    }
    fn settle(&self, seconds: f64, action: &str) -> Result<()> {
        let begin = Instant::now();
        let mut quiet = None;
        loop {
            let ds = dialogs(self.pid);
            if ds.is_empty() && self.frame.enabled() {
                let since = quiet.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_millis(350) {
                    return Ok(());
                }
            } else {
                quiet = None
            }
            if begin.elapsed().as_secs_f64() > seconds {
                return Err(format!(
                    "{action}尚未结束，对话框 {:?}",
                    ds.iter().map(|w| w.label()).collect::<Vec<_>>()
                ));
            }
            thread::sleep(Duration::from_millis(80));
        }
    }
    fn file_dialog(&self, path: &Path) -> Result<()> {
        let (dialog, edit, button) = wait(6., "文件名输入框", || {
            let ds = dialogs(self.pid);
            if ds.len() != 1 {
                return None;
            }
            let d = ds[0];
            let open = d.control(1, "Button", None).ok()?;
            let hosts: Vec<_> = all(Some(d))
                .into_iter()
                .filter(|h| h.id() == 1148 && h.class() == "Edit" && h.visible())
                .collect();
            if hosts.len() != 1 {
                return None;
            }
            let edit = hosts[0];
            Some((d, edit, open))
        })
        .map_err(|e| {
            let info = dialogs(self.pid)
                .iter()
                .map(|d| {
                    format!(
                        "{} {:?}",
                        d.label(),
                        all(Some(*d))
                            .iter()
                            .filter(|w| w.visible()
                                && matches!(
                                    w.class().as_str(),
                                    "Edit" | "Button" | "ComboBox" | "ComboBoxEx32"
                                ))
                            .map(|w| (w.id(), w.class()))
                            .take(20)
                            .collect::<Vec<_>>()
                    )
                })
                .collect::<Vec<_>>();
            format!("{e} ({info:?})")
        })?;
        let filename = path.to_str().ok_or("文件路径无法表示")?;
        let u = wide(filename);
        if edit.send(WM_SETTEXT, 0, u.as_ptr() as isize)? == 0 || edit.label() != filename {
            return Err("文件名读回不一致".into());
        }
        button.click()?;
        wait(6., "文件窗口关闭", || {
            (!dialogs(self.pid).contains(&dialog)).then_some(())
        })
    }
    fn known_confirm(&self, fragments: &[&str]) -> Result<bool> {
        let start = Instant::now();
        loop {
            let ds = dialogs(self.pid);
            if ds.len() > 1 {
                return Err("GX Works2 同时出现多个对话框".into());
            }
            let scope = ds.first().copied().unwrap_or(self.frame);
            let prompt = all(Some(scope))
                .iter()
                .filter(|h| h.visible() && h.class() == "Static")
                .any(|h| {
                    fragments
                        .iter()
                        .any(|s| h.label().to_lowercase().contains(&s.to_lowercase()))
                });
            if prompt {
                let yes: Vec<_> = all(Some(scope))
                    .into_iter()
                    .filter(|h| {
                        h.visible()
                            && h.enabled()
                            && h.class() == "Button"
                            && matches_name(&h.label(), &["是", "yes", "确定", "ok"])
                    })
                    .collect();
                if yes.len() == 1 {
                    yes[0].click()?;
                    return Ok(true);
                }
                return Err("无法唯一核对本次文件操作的确认按钮，已保留窗口。".into());
            }
            if ds.len() == 1
                && all(Some(scope))
                    .iter()
                    .any(|w| w.visible() && w.id() == 1148 && w.class() == "Edit")
            {
                return Ok(false);
            }
            if !ds.is_empty() && start.elapsed() > Duration::from_millis(500) {
                return Err(format!("保留未识别的 GX Works2 对话框：{}", scope.label()));
            }
            if start.elapsed() > Duration::from_millis(1600) {
                return Ok(false);
            }
            thread::sleep(Duration::from_millis(130));
        }
    }
}
pub(crate) fn matches_name(name: &str, names: &[&str]) -> bool {
    let mut n = name
        .split('\t')
        .next()
        .unwrap_or("")
        .trim()
        .replace('&', "");
    n = n
        .trim_end_matches('.')
        .trim_end_matches('…')
        .trim()
        .to_owned();
    if n.ends_with(')') {
        if let Some(i) = n.rfind('(') {
            if n[i..].chars().count() == 3 {
                n.truncate(i)
            }
        }
    }
    names.iter().any(|s| s.eq_ignore_ascii_case(n.trim()))
}
pub fn export_csv(path: &Path, hint: &str) -> Result<()> {
    if path.exists() {
        return Err("读取回执的临时目标已存在".into());
    }
    let ses = Session::attach(hint)?;
    ses.ladder()?;
    ses.menu(
        &["编辑", "Edit"],
        &["写入至CSV文件", "Write to CSV File", "Write to CSV"],
    )?;
    let confirm = [
        "写入指定的文件",
        "写入到指定的文件",
        "将当前显示的梯形图写入至CSV文件",
        "write to the specified file",
    ];
    let before = ses.known_confirm(&confirm)?;
    ses.file_dialog(path)?;
    if !before && !path.is_file() {
        ses.known_confirm(&[
            "写入指定的文件",
            "写入到指定的文件",
            "将当前显示的梯形图写入至CSV文件",
            "write to the specified file",
        ])?;
    }
    ses.settle(10., "GX CSV 导出")?;
    wait(6., "GX 导出文件", || {
        fs::metadata(path).ok().filter(|m| m.len() > 0).map(|_| ())
    })
}

fn process_names() -> Result<Vec<String>> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    e.dwSize = std::mem::size_of_val(&e) as u32;
    let mut ok = unsafe { Process32FirstW(snap, &mut e) };
    let mut names = vec![];
    while ok != 0 {
        let n = String::from_utf16_lossy(
            &e.szExeFile[..e
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(e.szExeFile.len())],
        );
        if [
            "GD2.exe",
            "GPPW2.exe",
            "GX Works2 FastBoot.exe",
            "GX Works2 Startup.exe",
        ]
        .iter()
        .any(|s| s.eq_ignore_ascii_case(&n))
        {
            names.push(format!("{} ({})", n, e.th32ProcessID))
        }
        ok = unsafe { Process32NextW(snap, &mut e) };
    }
    unsafe { CloseHandle(snap) };
    Ok(names)
}
fn installation() -> Value {
    use winreg::{enums::*, RegKey};
    let mut dirs = vec![];
    if let Some(root) = std::env::var_os("GXWORKS2_INSTALL_ROOT") {
        dirs.push(PathBuf::from(&root).join("GPPW2"));
        dirs.push(PathBuf::from(root));
    }
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
    for access in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
        if let Ok(base) = machine.open_subkey_with_flags(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            KEY_READ | access,
        ) {
            for key in base.enum_keys().flatten() {
                if let Ok(k) = base.open_subkey(key) {
                    if k.get_value::<String, _>("DisplayName")
                        .is_ok_and(|s| s.contains("GX Works2"))
                    {
                        if let Ok(path) = k.get_value::<String, _>("InstallLocation") {
                            let d = PathBuf::from(path);
                            dirs.push(d.join("GPPW2"));
                            dirs.push(d)
                        }
                    }
                }
            }
        }
    }
    for d in &dirs {
        for n in ["GD2.exe", "GPPW2.exe"] {
            let e = d.join(n);
            if e.is_file() {
                return json!({"found":true,"directory":d,"executable":e});
            }
        }
    }
    json!({"found":false,"searched":dirs})
}
fn focused_ladder(session: &Session) -> Result<Window> {
    let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of_val(&info) as u32;
    let thread = unsafe { GetWindowThreadProcessId(session.frame.0, std::ptr::null_mut()) };
    if unsafe { GetGUIThreadInfo(thread, &mut info) } == 0
        || info.hwndFocus.is_null()
        || unsafe { IsChild(session.frame.0, info.hwndFocus) } == 0
    {
        return Err("无法确认 GX 梯形图编辑区焦点，请选择目标编辑器".into());
    }
    let focus = Window(info.hwndFocus);
    let in_editor = all(Some(session.frame)).into_iter().any(|v| {
        v.visible()
            && v.label().contains("[PRG]")
            && (v == focus || unsafe { IsChild(v.0, focus.0) } != 0)
    });
    if !in_editor {
        return Err("焦点不在可识别的 GX 程序编辑视图中".into());
    }
    Ok(focus)
}
fn paste(session: &Session, il: &str) -> Result<Value> {
    session.ladder()?;
    let focus = focused_ladder(session)?;
    let content = wide(il);
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, content.len() * 2);
        if h.is_null() {
            return Err("剪贴板分配失败".into());
        }
        let dst = GlobalLock(h) as *mut u16;
        if dst.is_null() {
            windows_sys::Win32::Foundation::GlobalFree(h);
            return Err("剪贴板锁定失败".into());
        }
        std::ptr::copy_nonoverlapping(content.as_ptr(), dst, content.len());
        GlobalUnlock(h);
        let owner = CreateWindowExW(
            0,
            wide("STATIC").as_ptr(),
            std::ptr::null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        if owner.is_null() || OpenClipboard(owner) == 0 {
            if !owner.is_null() {
                DestroyWindow(owner);
            }
            windows_sys::Win32::Foundation::GlobalFree(h);
            return Err("剪贴板被占用".into());
        }
        let transferred = EmptyClipboard() != 0 && !SetClipboardData(13, h).is_null();
        CloseClipboard();
        DestroyWindow(owner);
        if !transferred {
            windows_sys::Win32::Foundation::GlobalFree(h);
            return Err("剪贴板写入失败".into());
        }
    }
    if focus != focused_ladder(session)? {
        return Err("GX 编辑区焦点发生变化，粘贴已取消".into());
    }
    focus.send(WM_PASTE, 0, 0)?;
    Ok(
        json!({"ok":true,"window":session.frame.label(),"instructions":il.lines().filter(|s|!s.trim().is_empty()).count(),
        "method":"targeted-wm-paste","content_verified":false,"notes":["已向目标编辑器发送粘贴消息，内容读回需另行验证。"]}),
    )
}
pub fn call(name: &str, args: &Value) -> Result<Value> {
    let hint = text(args, "title_hint", "")?;
    if name == "gx_workspace_status" {
        let w = workspace()?;
        let names = process_names()?;
        let windows = all(None)
            .into_iter()
            .filter(|h| h.class() == "GXW2FrameWnd" && h.visible())
            .map(|h| h.label())
            .collect::<Vec<_>>();
        let auto = Apartment::new().and_then(|_a| {
            unsafe {
                CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            }
            .map(|_| ())
            .map_err(|e| e.to_string())
        });
        return Ok(
            json!({"workspace":w.root,"process":{"available":true,"running":!names.is_empty(),"raw":names.join(" | ")},
            "automation":{"platform":"windows","available":auto.is_ok(),"pywinauto":false,"implementation":"Windows UI Automation (Rust)",
            "clipboard":"Win32 Unicode","install":installation(),"windows":windows,"running":!names.is_empty(),
            "raw":names.join(" | "),"verified_route":"GX Works2 resource menu commands and scoped Win32 file dialogs"}}),
        );
    }
    if name == "gx_open_project" {
        let path = Path::new(text(args, "path", "")?)
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !path.is_file() {
            return Err("请选择一个 .gxw 工程文件".into());
        }
        let ses = Session::attach(hint)?;
        ses.menu(&["工程", "Project"], &["打开", "Open"])?;
        let display = legacy_path(&path);
        ses.file_dialog(Path::new(&display))?;
        let stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        return wait(12., "指定工程加载", || {
            if let Some(mut request) = pending(ses.pid) {
                request["requested"] = json!(display);
                return Some(request);
            }
            let t = ses.frame.label();
            (t.to_lowercase().contains(&stem) && dialogs(ses.pid).is_empty())
                .then(|| json!({"ok":true,"requested":display,"title":t}))
        });
    }
    if name == "gx_import_csv" {
        if !flag(args, "confirm", false)? {
            return Err("import requires confirm=true".into());
        }
        let local = text(args, "csv_path", "")?;
        let project = text(args, "project", "")?;
        let temp;
        let path = if local.is_empty() {
            if project.is_empty() {
                return Err("pass csv_path or project".into());
            }
            let ws = workspace()?;
            let _lock = ws.lock(project)?;
            let root = ws.project(project)?;
            let (cpu, p) = gx_author::workspace::read_program(&root)?;
            let data = gx_author::csvio::encode(&p, project, &cpu, "zh")?;
            temp = root.join(format!("{project}.import.csv"));
            gx_author::workspace::atomic_write(&temp, &data)?;
            temp.as_path()
        } else {
            Path::new(local)
        };
        let abs = path.canonicalize().map_err(|e| e.to_string())?;
        // Parse the CSV before exposing the destructive GX replacement confirmation.
        let input = fs::read(&abs).map_err(|e| e.to_string())?;
        let snapshot = tempfile::Builder::new()
            .prefix("gx-csv-import-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let csv = snapshot.path().join("program.csv");
        fs::write(&csv, &input).map_err(|e| e.to_string())?;
        gx_author::csvio::read(&csv)?;
        let ses = Session::attach(hint)?;
        let before = ses.ladder()?;
        ses.menu(
            &["编辑", "Edit"],
            &["从CSV文件读取", "Read from CSV File", "Read from CSV"],
        )?;
        let filename = legacy_path(&abs);
        ses.file_dialog(&csv)?;
        let confirmed = ses.known_confirm(&[
            "读取指定的文件内容",
            "读取指定文件",
            "read the contents of the specified file",
        ])?;
        ses.settle(12., "GX CSV 导入")?;
        let after = ses.frame.label();
        let step = regex::Regex::new(r"(?i)(\d+)\s*(?:步|steps?)").unwrap();
        let count = |title: &str| {
            step.captures(title)
                .and_then(|m| m[1].parse::<usize>().ok())
        };
        return Ok(
            json!({"ok":count(&before)!=count(&after),"content_verified":false,"verification_required":"gx_verify_import",
            "title_before":before,"title_after":after,"steps_before":count(&before),"steps_after":count(&after),"confirmed_dialog":confirmed,
            "confirmations":if confirmed{vec!["是"]}else{vec![]},"csv":filename,"dialog":{"ok":true,"method":"win32-file-dialog"},
            "next":"gx_compile_csv and gx_verify_import"}),
        );
    }
    let ses = Session::attach(hint)?;
    if name == "gx_compile_csv" {
        ses.ladder()?;
        let method = ses.menu(
            &["转换/编译", "Transform/Compile", "Build"],
            &["转换", "转换(+编译)", "Transform", "Convert"],
        )?;
        ses.settle(12., "GX 梯形图转换")?;
        return Ok(
            json!({"ok":true,"method":method,"title":ses.frame.label(),"compiledVerified":false}),
        );
    }
    if name == "gx_save_project" {
        ses.menu(&["工程", "Project"], &["保存", "Save"])?;
        let begin = Instant::now();
        return wait(10., "GX 保存", || {
            if let Some(request) = pending(ses.pid) {
                return Some(request);
            }
            (begin.elapsed()>Duration::from_millis(550)&&dialogs(ses.pid).is_empty()&&ses.frame.enabled())
                .then(||json!({"ok":true,"window":ses.frame.label(),"action":"menu-save","fileVerified":false,
                              "note":"已提交保存命令，文件状态需读回核对。"}))
        });
    }
    if name == "gx_paste_ladder" {
        let ws = workspace()?;
        let root = ws.project(text(args, "name", "")?)?;
        let il = fs::read_to_string(root.join("program.il")).map_err(|e| e.to_string())?;
        return paste(&ses, &il);
    }
    Err("unknown desktop action".into())
}
fn legacy_path(path: &Path) -> String {
    let v = path.to_string_lossy();
    if let Some(p) = v.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{p}")
    } else {
        v.strip_prefix(r"\\?\").unwrap_or(&v).to_owned()
    }
}
