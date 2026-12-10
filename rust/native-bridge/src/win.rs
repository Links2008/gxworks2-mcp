use crate::Result;
use std::{
    ffi::{c_void, OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr,
};

pub type P = *mut c_void;
#[repr(C)]
#[derive(Default)]
struct Guid {
    a: u32,
    b: u16,
    c: u16,
    d: [u8; 8],
}
#[repr(C)]
#[derive(Default)]
struct Message {
    hwnd: P,
    msg: u32,
    wp: usize,
    lp: isize,
    time: u32,
    point: [i32; 2],
    private: u32,
}

#[link(name = "ole32")]
extern "system" {
    fn CLSIDFromString(name: *const u16, value: *mut Guid) -> i32;
    fn CoInitializeEx(reserved: P, mode: u32) -> i32;
    fn CoCreateInstance(
        class: *const Guid,
        outer: P,
        context: u32,
        iid: *const Guid,
        object: *mut P,
    ) -> i32;
}
#[link(name = "oleaut32")]
extern "system" {
    fn SysAllocStringLen(text: *const u16, len: u32) -> P;
    fn SysStringLen(value: P) -> u32;
    fn SysFreeString(value: P);
}
#[link(name = "kernel32")]
extern "system" {
    fn SetErrorMode(mode: u32) -> u32;
    fn GetCurrentProcess() -> P;
    fn TerminateProcess(process: P, code: u32) -> i32;
    fn SetDllDirectoryW(path: *const u16) -> i32;
    fn GetModuleHandleW(name: *const u16) -> P;
    fn GetModuleFileNameW(module: P, buffer: *mut u16, max: u32) -> u32;
    fn LoadLibraryExW(path: *const u16, file: P, flags: u32) -> P;
    fn GetProcAddress(module: P, name: *const u8) -> P;
}
#[link(name = "user32")]
extern "system" {
    fn PeekMessageW(msg: *mut Message, h: P, lo: u32, hi: u32, flags: u32) -> i32;
    fn TranslateMessage(msg: *const Message) -> i32;
    fn DispatchMessageW(msg: *const Message) -> isize;
}
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
pub fn suppress_dialogs() {
    unsafe {
        SetErrorMode(3);
    }
}
pub fn exit_worker(code: u32) -> ! {
    unsafe {
        TerminateProcess(GetCurrentProcess(), code);
    }
    std::process::exit(code as i32)
}
pub fn pump() {
    let mut msg = Message::default();
    unsafe {
        while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, 1) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
pub fn dll_dir(dir: &Path) -> Result<()> {
    if unsafe { SetDllDirectoryW(wide(dir.as_os_str()).as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}
pub fn verify_loaded(path: &Path) -> Result<()> {
    let name = path.file_name().ok_or("模块路径无效")?;
    let module = unsafe { GetModuleHandleW(wide(name).as_ptr()) };
    let mut buffer = vec![0; 32768];
    if module.is_null() {
        return Err(format!("原生模块没有加载：{}", path.display()));
    }
    let n =
        unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if n == 0 || n >= buffer.len() {
        return Err("无法确认已加载原生模块的路径".into());
    }
    let loaded = PathBuf::from(OsString::from_wide(&buffer[..n]));
    if loaded.canonicalize().map_err(|e| e.to_string())?
        != path.canonicalize().map_err(|e| e.to_string())?
    {
        return Err(format!(
            "加载的 {} 来自其他安装目录",
            name.to_string_lossy()
        ));
    }
    Ok(())
}
pub struct Library(P);
impl Library {
    pub fn load(path: &Path) -> Result<Self> {
        let h = unsafe { LoadLibraryExW(wide(path.as_os_str()).as_ptr(), ptr::null_mut(), 8) };
        if h.is_null() {
            Err(std::io::Error::last_os_error().to_string())
        } else {
            verify_loaded(path)?;
            Ok(Self(h))
        }
    }
    pub fn export(&self, name: &'static [u8]) -> Result<P> {
        let f = unsafe { GetProcAddress(self.0, name.as_ptr()) };
        if f.is_null() {
            Err(format!("缺少导出：{}", String::from_utf8_lossy(name)))
        } else {
            Ok(f)
        }
    }
}
pub fn check(label: &str, hr: i32, code: i32) -> Result<()> {
    if hr < 0 || code != 0 {
        Err(format!("{label}:{:08X}:{:08X}", hr as u32, code as u32))
    } else {
        Ok(())
    }
}
pub fn initialize() -> Result<()> {
    check(
        "CoInitializeEx",
        unsafe { CoInitializeEx(ptr::null_mut(), 2) },
        0,
    )
}
fn guid(text: &str) -> Result<Guid> {
    let mut id = Guid::default();
    check(
        "GUID",
        unsafe { CLSIDFromString(wide(OsStr::new(&format!("{{{text}}}"))).as_ptr(), &mut id) },
        0,
    )?;
    Ok(id)
}
pub fn create(class: &str, iid: &str) -> Result<P> {
    let mut p = ptr::null_mut();
    let class = guid(class)?;
    let iid = guid(iid)?;
    check(
        "CoCreateInstance",
        unsafe { CoCreateInstance(&class, ptr::null_mut(), 1, &iid, &mut p) },
        0,
    )?;
    if p.is_null() {
        return Err("原生 COM 对象为空".into());
    }
    Ok(p)
}
pub unsafe fn slot(p: P, offset: usize) -> Result<P> {
    if p.is_null() || offset % 4 != 0 {
        return Err("无效的本地 COM 对象".into());
    }
    let v = *(p as *const *const P);
    if v.is_null() {
        return Err("无效的本地 COM 接口".into());
    }
    let f = *v.add(offset / 4);
    if f.is_null() {
        return Err("接口方法为空".into());
    }
    Ok(f)
}
pub fn query(p: P, iid: &str) -> Result<P> {
    let id = guid(iid)?;
    let mut q = ptr::null_mut();
    unsafe {
        let f: unsafe extern "system" fn(P, *const Guid, *mut P) -> i32 =
            std::mem::transmute(slot(p, 0)?);
        check("QueryInterface", f(p, &id, &mut q), 0)?;
    }
    if q.is_null() {
        return Err("接口对象为空".into());
    }
    Ok(q)
}
pub struct Strings(Vec<P>);
impl Strings {
    pub fn new() -> Self {
        Self(Vec::new())
    }
    pub fn add(&mut self, s: &str) -> Result<P> {
        let text: Vec<_> = s.encode_utf16().collect();
        let p = unsafe {
            SysAllocStringLen(
                text.as_ptr(),
                text.len().try_into().map_err(|_| "字符串超界")?,
            )
        };
        if p.is_null() {
            return Err("BSTR 分配失败".into());
        }
        self.0.push(p);
        Ok(p)
    }
}
impl Drop for Strings {
    fn drop(&mut self) {
        for &p in &self.0 {
            unsafe {
                SysFreeString(p);
            }
        }
    }
}
pub unsafe fn text(p: P) -> Result<String> {
    if p.is_null() {
        return Ok(String::new());
    }
    let n = SysStringLen(p) as usize;
    if n > 16384 {
        return Err("原生文本超界".into());
    }
    String::from_utf16(std::slice::from_raw_parts(p as *const u16, n)).map_err(|e| e.to_string())
}
