use crate::{fingerprints, Result};
use fs2::FileExt;
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn installation(explicit: &str) -> Result<PathBuf> {
    if !explicit.is_empty() {
        return Ok(explicit.into());
    }
    if let Some(p) = env::var_os("GXWORKS2_INSTALL_ROOT") {
        return Ok(PathBuf::from(p));
    }
    #[cfg(windows)]
    {
        use winreg::{
            enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY},
            RegKey,
        };
        let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
        for view in [KEY_WOW64_32KEY, KEY_WOW64_64KEY] {
            let Ok(products) = machine.open_subkey_with_flags(
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
                KEY_READ | view,
            ) else {
                continue;
            };
            for name in products.enum_keys().flatten() {
                let Ok(product) = products.open_subkey_with_flags(name, KEY_READ | view) else {
                    continue;
                };
                if product
                    .get_value::<String, _>("DisplayName")
                    .ok()
                    .as_deref()
                    != Some("GX Works2")
                {
                    continue;
                }
                if let Ok(dir) = product.get_value::<String, _>("InstallLocation") {
                    let path = PathBuf::from(dir);
                    if path.is_absolute()
                        && path
                            .join("Easysocket/CodeGenerator/ECCodeGeneratorFX2.dll")
                            .is_file()
                    {
                        return Ok(path);
                    }
                }
            }
        }
    }
    Err(
        "未找到已验证的 GX Works2 安装根目录，请提供 installation_root 或 GXWORKS2_INSTALL_ROOT"
            .into(),
    )
}

pub(crate) fn preflight(explicit: &str) -> Value {
    let version = fingerprints::GX_WORKS2_VERSION;
    let root = match installation(explicit) {
        Ok(root) if root.is_absolute() => root,
        Ok(_) => {
            return json!({"ready":false,"verifiedProfile":version,"libraries":[],"error":"GX Works2 安装根目录须为绝对路径"})
        }
        Err(error) => {
            return json!({"ready":false,"verifiedProfile":version,"libraries":[],"error":error})
        }
    };
    let libraries: Vec<_> = [fingerprints::FX_COMPILER, fingerprints::WORKSPACE,
        fingerprints::PROJECT_OPERATION, fingerprints::COMPILER_ADAPTER].iter().map(|library| {
        let path = root.join(library.path);
        match fs::read(&path) {
            Ok(bytes) => {
                let actual = gxw_reader::project::sha(&bytes);
                let status = if actual == library.sha256 { "match" } else { "mismatch" };
                json!({"path":path,"status":status,"expectedSha256":library.sha256,"actualSha256":actual})
            }
            Err(error) => {
                let status = if error.kind() == std::io::ErrorKind::NotFound { "missing" } else { "unreadable" };
                json!({"path":path,"status":status,"expectedSha256":library.sha256,"error":error.to_string()})
            }
        }
    }).collect();
    json!({"root":root,"verifiedProfile":version,"ready":libraries.iter().all(|item| item["status"] == "match"),"libraries":libraries})
}
pub(crate) fn reopen(root: &Path, scratch: &Path, gxw: &[u8], hdb: &[u8]) -> Result<Value> {
    let fresh = scratch.join("reopen");
    fs::create_dir(&fresh).map_err(|e| e.to_string())?;
    fs::write(fresh.join("input.gxw"), gxw).map_err(|e| e.to_string())?;
    let opened = call(
        root,
        &json!({"projectDirectory":fresh,"ladderMode":"reopen"}),
    )?;
    if opened["ok"] != true || opened["opened"] != true {
        return Err(opened["error"]
            .as_str()
            .unwrap_or("原生进程没有成功重开")
            .to_owned());
    }
    if fs::read(fresh.join("opened-hdb.bin")).map_err(|e| e.to_string())? != hdb {
        return Err("原生重开工程数据与保存结果不一致".into());
    }
    Ok(opened)
}

#[cfg(windows)]
fn compiler_environment(cmd: &mut Command) {
    if env::var_os("COMMONPROGRAMFILES(X86)").is_some_and(|s| !s.is_empty()) {
        return;
    }
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    #[link(name = "shell32")]
    extern "system" {
        fn SHGetFolderPathW(hwnd: isize, id: i32, token: isize, flags: u32, out: *mut u16) -> i32;
    }
    let mut path = [0u16; 260];
    if unsafe { SHGetFolderPathW(0, 0x2c, 0, 0, path.as_mut_ptr()) } == 0 {
        if let Some(n) = path.iter().position(|v| *v == 0).filter(|v| *v > 0) {
            cmd.env("COMMONPROGRAMFILES(X86)", OsString::from_wide(&path[..n]));
        }
    }
}
pub fn path() -> Result<PathBuf> {
    if let Some(explicit) = env::var_os("GXWORKS2_NATIVE_BRIDGE").filter(|s| !s.is_empty()) {
        return checked_bridge(PathBuf::from(explicit), "GXWORKS2_NATIVE_BRIDGE");
    }
    let exe = env::current_exe().map_err(|e| format!("读取 MCP 程序路径失败: {e}"))?;
    checked_bridge(
        exe.with_file_name("gxworks2-native-bridge.exe"),
        "MCP 程序同目录",
    )
}
fn checked_bridge(path: PathBuf, source: &str) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err(format!(
            "{source} 指定的原生桥必须使用绝对路径: {}",
            path.display()
        ));
    }
    let meta = fs::metadata(&path)
        .map_err(|e| format!("查找 i686 原生桥失败（{source}） {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("i686 原生桥路径不是文件: {}", path.display()));
    }
    Ok(path)
}
fn marker_value(value: &str) -> &str {
    value
        .trim_start_matches('\u{feff}')
        .trim_end_matches(['\r', '\n'])
}
fn cleanup_worker(directory: &Path, pid: u32) -> Result<()> {
    let marker = directory.join("native-temp-path.txt");
    let recorded = match fs::read_to_string(&marker) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("读取原生临时目录记录 {}: {e}", marker.display())),
    };
    let local = env::var_os("LOCALAPPDATA").ok_or("无法确认原生临时目录（缺少 LOCALAPPDATA）")?;
    let base = PathBuf::from(local).join("MITSUBISHI/SWnDN-GPPW2/Project/DZTempData");
    cleanup_record(directory, pid, &base, Path::new(marker_value(&recorded)))
}
fn cleanup_record(directory: &Path, pid: u32, base: &Path, recorded: &Path) -> Result<()> {
    let id = pid.to_string();
    if !recorded.is_absolute() || recorded.file_name() != Some(std::ffi::OsStr::new(&id)) {
        return Err(format!(
            "临时目录与本次子进程 PID 不符: {}",
            recorded.display()
        ));
    }
    let expected = base.join(&id);
    if recorded != expected {
        let parent = recorded.parent().ok_or("原生目录缺少父目录")?;
        if parent
            .canonicalize()
            .map_err(|e| format!("核对记录父目录 {}: {e}", parent.display()))?
            != base
                .canonicalize()
                .map_err(|e| format!("核对原生临时根目录 {}: {e}", base.display()))?
        {
            return Err(format!("临时目录与归属范围不符: {}", recorded.display()));
        }
    }
    let meta = match fs::symlink_metadata(&expected) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("检查原生 PID 目录 {}: {e}", expected.display())),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(format!("保留原生目录重解析点 {}", expected.display()));
        }
    }
    if !meta.is_dir() || meta.is_symlink() {
        return Err("原生 PID 路径不是普通目录".into());
    }
    let actual = match expected.canonicalize() {
        Ok(path) => path,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && disappeared(&expected) => {
            return Ok(())
        }
        Err(e) => return Err(format!("解析原生目录 {}: {e}", expected.display())),
    };
    let parent = base
        .canonicalize()
        .map_err(|e| format!("解析临时根目录 {}: {e}", base.display()))?;
    if actual != parent.join(&id) {
        return Err("原生目录解析结果越界".into());
    }
    let mark = actual.join("gxworks2-mcp-owner.txt");
    let owner = match fs::read_to_string(&mark) {
        Ok(owner) => owner,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && disappeared(&actual) => return Ok(()),
        Err(e) => return Err(format!("核对原生归属记录 {}: {e}", mark.display())),
    };
    let owner = Path::new(marker_value(&owner));
    if !owner.is_absolute()
        || owner
            .canonicalize()
            .map_err(|e| format!("解析本次请求归属 {}: {e}", owner.display()))?
            != directory
                .canonicalize()
                .map_err(|e| format!("解析当前请求 {}: {e}", directory.display()))?
    {
        return Err("原生临时目录不属于本次请求".into());
    }
    match fs::remove_dir_all(&actual) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && disappeared(&actual) => Ok(()),
        Err(e) => Err(format!("回收已确认归属的目录 {}: {e}", actual.display())),
    }
}

// GX can delete the marker before the PID directory. Observe only the validated
// path; an existing unmarked or replaced directory is kept.
fn disappeared(path: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_millis(750);
    loop {
        match fs::symlink_metadata(path) {
            Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
            Ok(_) if Instant::now() >= deadline => return false,
            Ok(_) => thread::sleep(Duration::from_millis(25)),
        }
    }
}
pub fn call(root: &Path, request: &Value) -> Result<Value> {
    let binary = path()?;
    let lock_path = env::temp_dir().join("gxworks2-mcp-native1620.lock");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("打开原生编译锁 {}: {e}", lock_path.display()))?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match lock.try_lock_exclusive() {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(30))
            }
            Err(e) => return Err(format!("原生编译器正在使用：{e}")),
        }
    }
    let mut cmd = Command::new(&binary);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
        compiler_environment(&mut cmd);
    }
    let input = serde_json::to_vec(request).map_err(|e| e.to_string())?;
    if input.len() > 8_388_608 {
        return Err("原生请求超出 8 MiB".into());
    }
    let cwd = request["projectDirectory"]
        .as_str()
        .map(Path::new)
        .or_else(|| binary.parent())
        .ok_or("辅助程序没有可用工作目录")?;
    if !cwd.is_absolute() || !cwd.is_dir() {
        return Err(format!("辅助程序工作目录无效: {}", cwd.display()));
    }
    let dll_dir = root.join("Easysocket/CodeGenerator");
    let mut child = cmd
        .current_dir(cwd)
        .arg(&dll_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            format!(
                "启动 i686 原生桥 {} 失败（工作目录 {}，库目录 {}）: {e}",
                binary.display(),
                cwd.display(),
                dll_dir.display()
            )
        })?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let send = thread::spawn(move || stdin.write_all(&input));
    let capture = thread::spawn(move || {
        let mut data = Vec::new();
        stdout.take(8_388_609).read_to_end(&mut data).map(|_| data)
    });
    let errors = thread::spawn(move || {
        let mut data = Vec::new();
        stderr.take(65_536).read_to_end(&mut data).map(|_| data)
    });
    let pid = child.id();
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if started.elapsed() < Duration::from_secs(15) => {
                thread::sleep(Duration::from_millis(10))
            }
            outcome => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("原生进程超时或等待失败：{outcome:?}"));
            }
        }
    };
    let written = send.join();
    let output = capture.join();
    let stderr = errors.join();
    let cleanup = request["projectDirectory"]
        .as_str()
        .map_or(Ok(()), |d| cleanup_worker(Path::new(d), pid));
    let outcome = (|| -> Result<Value> {
        let status = status?;
        written
            .map_err(|_| "原生请求发送线程失败")?
            .map_err(|e| e.to_string())?;
        let output = output
            .map_err(|_| "读取原生回执失败")?
            .map_err(|e| e.to_string())?;
        if output.len() > 8_388_608 {
            return Err("原生回执超出 8 MiB".into());
        }
        let stderr = stderr.ok().and_then(|r| r.ok()).unwrap_or_default();
        let diagnostic = String::from_utf8_lossy(&stderr);
        let mut result: Value = serde_json::from_slice(&output)
            .map_err(|e| format!("原生回执解析失败 ({status}): {e}; {diagnostic}"))?;
        if !result.is_object() {
            return Err(format!("原生回执不是对象 ({status})"));
        }
        if !status.success() && result["ok"] != false {
            return Err(format!("原生进程异常 {status}: {diagnostic}"));
        }
        result["nativeMs"] = (started.elapsed().as_secs_f64() * 1000.0).into();
        Ok(result)
    })();
    finish(outcome, cleanup)
}

fn finish(outcome: Result<Value>, cleanup: Result<()>) -> Result<Value> {
    match (outcome, cleanup) {
        (value, Ok(())) => value,
        (Ok(mut report), Err(error)) => {
            report["cleanupError"] = error.into();
            Ok(report)
        }
        (Err(primary), Err(cleanup)) => Err(format!("{primary}; 临时目录清理也失败: {cleanup}")),
    }
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
