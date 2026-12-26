use crate::Result;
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

mod discovery;
pub(crate) use discovery::{installation, portable, preflight};
#[path = "../../native-bridge/src/activity.rs"]
mod activity;
mod gate;
pub(crate) fn simulator_gate(starting: bool) -> Result<fs::File> {
    gate::simulator(starting)
}

const BRIDGE_ABORT: &str = "native_bridge_foreign_exception: GX 组件异常退出且没有回执，未发布结果";

fn retryable_abort(error: &str, age: Option<Duration>) -> bool {
    error == BRIDGE_ABORT && age.is_some_and(|age| age < Duration::from_secs(10))
}
fn editor_transition(error: &str, before: Option<&activity::Scene>) -> bool {
    if error != BRIDGE_ABORT {
        return false;
    }
    // A closing GD2 can disappear from the process list before the next
    // editor is visible. Observe this short transition only after an empty abort.
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        if let Ok(current) = activity::snapshot() {
            if retryable_abort(error, current.editor_age())
                || before.is_some_and(|p| {
                    p.editors != current.editors || p.simulators != current.simulators
                })
            {
                return true;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(100));
    }
}
pub(crate) fn ladder_call(root: &Path, dir: &Path, mode: &str) -> Result<Value> {
    let output = match mode {
        "compile" => "output.gxw",
        "reopen" => "opened-hdb.bin",
        _ => return Err("无效的梯形图编译阶段".into()),
    };
    project_call(root, dir, json!({"ladderMode":mode}), output)
}

pub(crate) fn sfc_call(root: &Path, dir: &Path, request: Value) -> Result<Value> {
    project_call(root, dir, request, "output.gxw")
}

// Both ladder and SFC initialize the same GX components. Keep the request
// intact across a possible retry and only rebind its private directory.
fn project_call(root: &Path, dir: &Path, mut request: Value, output: &str) -> Result<Value> {
    guarded_project(dir, output, |workspace| {
        request["projectDirectory"] = json!(workspace);
        call(root, &request)
    })
}

fn guarded_project(
    dir: &Path,
    output: &str,
    mut invoke: impl FnMut(&Path) -> Result<Value>,
) -> Result<Value> {
    let input = dir.join("input.gxw");
    let original = fs::read(&input).map_err(|e| e.to_string())?;
    let before = activity::snapshot().ok();
    let (first, reason) = match invoke(dir) {
        Ok(reply)
            if reply["ok"] == false
                && reply.get("cleanupError").is_none()
                && (reply["workspacePidCollision"] == true
                    || reply["project"]["workspacePidCollision"] == true) =>
        {
            (
                reply["error"]
                    .as_str()
                    .unwrap_or("原生临时目录已存在")
                    .to_owned(),
                "workspace_pid_collision",
            )
        }
        Ok(reply)
            if reply["ok"] == false
                && reply.get("cleanupError").is_none()
                && (reply["workspaceExternalTransition"] == true
                    || reply["project"]["workspaceExternalTransition"] == true) =>
        {
            (
                reply["error"]
                    .as_str()
                    .unwrap_or("外部 GX 组件切换")
                    .to_owned(),
                "external_gx_transition",
            )
        }
        Ok(result) => return Ok(result),
        Err(first) if editor_transition(&first, before.as_ref()) => {
            (first, "foreign_abort_during_gd2_transition")
        }
        Err(e) => return Err(e),
    };
    // Retry once in a new process and private copy. An existing PID directory
    // belongs to somebody else. Never inspect, clean or claim that directory.
    let fresh = tempfile::tempdir_in(dir).map_err(|e| e.to_string())?;
    let copy = fresh.path().join("input.gxw");
    let destination = dir.join(output);
    if destination.try_exists().map_err(|e| e.to_string())?
        || fs::read(&input).map_err(|e| e.to_string())? != original
    {
        return Err(format!("{first}；候选文件改变或已有部分输出，已拒绝复试"));
    }
    fs::write(&copy, &original).map_err(|e| e.to_string())?;
    if reason != "workspace_pid_collision" {
        thread::sleep(Duration::from_millis(1500));
    }
    let mut result = invoke(fresh.path()).map_err(|e| format!("{first}；独立副本复试失败 {e}"))?;
    let key = if reason == "workspace_pid_collision" {
        "workspaceRecovery"
    } else {
        "editorStartupRecovery"
    };
    result[key] = json!({"attempts":2,"reason":reason});
    if result["ok"] == true {
        if fs::read(&copy).map_err(|e| e.to_string())? != original {
            return Err("复试期间候选内容改变".into());
        }
        fs::hard_link(fresh.path().join(output), destination).map_err(|e| e.to_string())?;
    }
    Ok(result)
}

pub(crate) fn reopen_evidence(report: &mut Value, reopened: &Value) {
    for (from, to) in [
        ("editorStartupRecovery", "reopenStartupRecovery"),
        ("workspaceRecovery", "reopenWorkspaceRecovery"),
        ("editorStartupWaitMs", "reopenStartupWaitMs"),
        ("externalGxWaitMs", "reopenExternalGxWaitMs"),
    ] {
        if let Some(value) = reopened.get(from) {
            report[to] = value.clone();
        }
    }
}

pub(crate) fn retries(report: &Value) -> usize {
    [
        "editorStartupRecovery",
        "reopenStartupRecovery",
        "workspaceRecovery",
        "reopenWorkspaceRecovery",
    ]
    .iter()
    .filter(|k| report[**k].is_object())
    .count()
}

pub(crate) fn reopen(root: &Path, scratch: &Path, gxw: &[u8], hdb: &[u8]) -> Result<Value> {
    let fresh = scratch.join("reopen");
    fs::create_dir(&fresh).map_err(|e| e.to_string())?;
    fs::write(fresh.join("input.gxw"), gxw).map_err(|e| e.to_string())?;
    let opened = ladder_call(root, &fresh, "reopen")?;
    if opened["ok"] != true || opened["opened"] != true {
        let reason = opened["error"].as_str().unwrap_or("原生进程没有成功重开");
        if let Some(cleanup) = opened["cleanupError"].as_str() {
            return Err(format!("{reason}；临时目录核对失败，未再试：{cleanup}"));
        }
        return Err(reason.to_owned());
    }
    if fs::read(fresh.join("opened-hdb.bin")).map_err(|e| e.to_string())? != hdb {
        return Err("原生重开工程数据与保存结果不一致".into());
    }
    Ok(opened)
}

#[cfg(windows)]
fn shell_folder(id: i32) -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    #[link(name = "shell32")]
    extern "system" {
        fn SHGetFolderPathW(hwnd: isize, id: i32, token: isize, flags: u32, out: *mut u16) -> i32;
    }
    let mut path = [0u16; 260];
    if unsafe { SHGetFolderPathW(0, id, 0, 0, path.as_mut_ptr()) } != 0 {
        return None;
    }
    let n = path.iter().position(|v| *v == 0).filter(|v| *v > 0)?;
    Some(PathBuf::from(OsString::from_wide(&path[..n])))
}

#[cfg(windows)]
fn compiler_environment(cmd: &mut Command) {
    if env::var_os("COMMONPROGRAMFILES(X86)").is_some_and(|s| !s.is_empty()) {
        return;
    }
    if let Some(folder) = shell_folder(0x2c) {
        cmd.env("COMMONPROGRAMFILES(X86)", folder);
    }
}

fn same_profile_dir(configured: &Path, actual: &Path) -> bool {
    configured.is_absolute()
        && actual.is_absolute()
        && configured
            .canonicalize()
            .ok()
            .zip(actual.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}

pub(crate) const PROFILE_MISMATCH:&str="直接编译桥的 LOCALAPPDATA 与当前 Windows 用户的本地应用数据目录不一致或无法确认。请移除进程级覆盖并重启 MCP，或使用已自检的隔离编辑器。";
#[cfg(windows)]
fn profile_dir_matches() -> bool {
    // The COM workspace and the bridge must agree on the owner of DZTempData.
    // Do not redirect writes outside a caller's explicitly isolated profile.
    env::var_os("LOCALAPPDATA")
        .zip(shell_folder(0x1c))
        .is_some_and(|(env_path, folder)| same_profile_dir(Path::new(&env_path), &folder))
}
#[cfg(not(windows))]
fn profile_dir_matches() -> bool {
    false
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
const NORMAL_CLEANUP: Duration = Duration::from_millis(750);
fn cleanup_worker(directory: &Path, pid: u32) -> Result<()> {
    cleanup_with_grace(directory, pid, NORMAL_CLEANUP)
}
fn cleanup_with_grace(directory: &Path, pid: u32, grace: Duration) -> Result<()> {
    let marker = directory.join("native-temp-path.txt");
    let recorded = match fs::read_to_string(&marker) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("读取原生临时目录记录 {}: {e}", marker.display())),
    };
    let local = env::var_os("LOCALAPPDATA").ok_or("无法确认原生临时目录（缺少 LOCALAPPDATA）")?;
    let base = PathBuf::from(local).join("MITSUBISHI/SWnDN-GPPW2/Project/DZTempData");
    checked_cleanup(
        directory,
        pid,
        &base,
        Path::new(marker_value(&recorded)),
        grace,
    )
}
#[cfg(test)]
fn cleanup_record(directory: &Path, pid: u32, base: &Path, recorded: &Path) -> Result<()> {
    checked_cleanup(directory, pid, base, recorded, NORMAL_CLEANUP)
}
fn checked_cleanup(
    directory: &Path,
    pid: u32,
    base: &Path,
    recorded: &Path,
    grace: Duration,
) -> Result<()> {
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
        Err(e) if removal_finished(&expected, &e, grace) => return Ok(()),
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
        Err(e) if removal_finished(&expected, &e, grace) => return Ok(()),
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
        Err(e) if removal_finished(&actual, &e, grace) => return Ok(()),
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
        Err(e) if removal_finished(&actual, &e, grace) => Ok(()),
        Err(e) => Err(format!("回收已确认归属的目录 {}: {e}", actual.display())),
    }
}

// Windows can report access denied while the editor still has a pending
// delete. Never retry deletion. Only a confirmed missing PID directory
// resolves the race. Preserve the original error for a surviving path.
fn removal_finished(path: &Path, error: &std::io::Error, grace: Duration) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
    ) && disappeared(path, grace)
}
fn disappeared(path: &Path, grace: Duration) -> bool {
    let deadline = Instant::now() + grace;
    loop {
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            Err(e) if e.kind() != std::io::ErrorKind::PermissionDenied => return false,
            _ if Instant::now() >= deadline => return false,
            _ => thread::sleep(Duration::from_millis(25)),
        }
    }
}
fn native_timeout() -> Result<u64> {
    let seconds = match env::var("GXWORKS2_NATIVE_TIMEOUT_SECS") {
        Ok(v) => v
            .parse::<u64>()
            .ok()
            .filter(|s| (5..=300).contains(s))
            .ok_or("GXWORKS2_NATIVE_TIMEOUT_SECS 应为 5 至 300 秒")?,
        Err(env::VarError::NotPresent) => 60,
        Err(_) => return Err("原生编译超时配置编码无效".into()),
    };
    Ok(seconds)
}

pub(crate) fn compiler_lock() -> Result<fs::File> {
    Ok(gate::native()?.file)
}
fn lock_path() -> Result<PathBuf> {
    #[cfg(windows)]
    let home = shell_folder(0x1c).ok_or("无法确认当前用户的编译锁目录")?;
    #[cfg(not(windows))]
    let home = env::temp_dir();
    let dir = home.join("GXWorks2-MCP");
    fs::create_dir_all(&dir).map_err(|e| format!("创建编译锁目录失败 {e}"))?;
    Ok(dir.join("native-compile.lock"))
}
fn acquire_lock(lock_path: &Path, timeout: Duration) -> Result<fs::File> {
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|e| format!("打开原生编译锁 {}: {e}", lock_path.display()))?;
    let deadline = Instant::now() + timeout;
    loop {
        match lock.try_lock_exclusive() {
            Ok(()) => break,
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.raw_os_error().is_some_and(|code| {
                        Some(code) == fs2::lock_contended_error().raw_os_error()
                    }) =>
            {
                if Instant::now() >= deadline {
                    return Err(format!("原生编译器正在使用，等待超时：{e}"));
                }
                thread::sleep(Duration::from_millis(30))
            }
            Err(e) => return Err(format!("原生编译锁失败：{e}")),
        }
    }
    Ok(lock)
}

#[cfg(windows)]
fn child_job(child: &std::process::Child) -> Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let handle = OwnedHandle::from_raw_handle(job);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
            || AssignProcessToJobObject(job, child.as_raw_handle()) == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(handle)
    }
}
pub fn call(root: &Path, request: &Value) -> Result<Value> {
    let seconds = native_timeout()?;
    let status = preflight(root.to_str().ok_or("安装路径无效")?);
    if status["profileDirectoryMatches"] == false {
        return Err(PROFILE_MISMATCH.into());
    }
    let profile = status["matchedProfile"]
        .as_str()
        .ok_or("原生组件未匹配已验证配置，请运行 gxworks2-diagnose")?;
    let binary = path()?;
    let permit = gate::native()?;
    let _lock = permit.file;
    let mut cmd = Command::new(&binary);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
        compiler_environment(&mut cmd);
    }
    let mut request = request.clone();
    request["nativeProfile"] = json!(profile);
    request["expectedGxEditors"] = json!(permit.scene.editors);
    let input = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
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
    #[cfg(windows)]
    let job = match child_job(&child) {
        Ok(job) => Some(job),
        // An already exited child cannot run uncontained. Drain both pipes to
        // recover its startup error, but never send an unisolated request.
        Err(_) if matches!(child.try_wait(), Ok(Some(_))) => None,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("原生进程隔离失败 {e}"));
        }
    };
    #[cfg(windows)]
    let isolated = job.is_some();
    #[cfg(not(windows))]
    let isolated = true;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let send = thread::spawn(move || {
        if !isolated {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "原生桥在隔离完成前已退出",
            ));
        }
        stdin.write_all(&input)
    });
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
            Ok(None) if started.elapsed() < Duration::from_secs(seconds) => {
                thread::sleep(Duration::from_millis(10))
            }
            outcome => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("原生进程超时或等待失败：{outcome:?}"));
            }
        }
    };
    #[cfg(windows)]
    drop(job);
    let drain = Instant::now();
    while !(send.is_finished() && capture.is_finished() && errors.is_finished()) {
        if drain.elapsed() > Duration::from_secs(3) {
            let cleanup = request["projectDirectory"]
                .as_str()
                .map_or(Ok(()), |d| cleanup_worker(Path::new(d), pid));
            return finish(Err("原生进程管道关闭超时".into()), cleanup);
        }
        thread::sleep(Duration::from_millis(10));
    }
    let written = send.join();
    let output = capture.join();
    let stderr = errors.join();
    let outcome = (|| -> Result<Value> {
        let status = status?;
        let written = written
            .map_err(|_| "原生请求发送线程失败".to_string())
            .and_then(|r| r.map_err(|e| e.to_string()));
        let output = output
            .map_err(|_| "读取原生回执失败")?
            .map_err(|e| e.to_string())?;
        if output.len() > 8_388_608 {
            return Err("原生回执超出 8 MiB".into());
        }
        let stderr = stderr.ok().and_then(|r| r.ok()).unwrap_or_default();
        let mut result = bridge_receipt(status, &output, &stderr, written)?;
        if permit.editor_wait_ms > 0 {
            result["editorStartupWaitMs"] = json!(permit.editor_wait_ms);
        }
        if permit.waited_ms > 0 {
            result["externalGxWaitMs"] = json!(permit.waited_ms);
        }
        result["nativeMs"] = (started.elapsed().as_secs_f64() * 1000.0).into();
        Ok(result)
    })();
    // GX sometimes removes our marker and only drops the PID directory when
    // its own editor exits. Our worker has exited and its pipes are drained.
    // Never hold the lock needed for simulator stop during that observation.
    let transition = match &outcome {
        Ok(reply) => {
            reply["ok"] == false
                && (reply["workspaceExternalTransition"] == true
                    || reply["project"]["workspaceExternalTransition"] == true)
        }
        Err(e) => e == BRIDGE_ABORT,
    };
    let grace = if transition {
        drop(_lock);
        Duration::from_secs(seconds)
    } else {
        NORMAL_CLEANUP
    };
    let cleanup = request["projectDirectory"]
        .as_str()
        .map_or(Ok(()), |d| cleanup_with_grace(Path::new(d), pid, grace));
    finish(outcome, cleanup)
}

fn bridge_receipt(
    status: std::process::ExitStatus,
    output: &[u8],
    stderr: &[u8],
    written: Result<()>,
) -> Result<Value> {
    let diagnostic = String::from_utf8_lossy(stderr);
    if output.is_empty()
        && written.is_ok()
        && status.code().map(|v| v as u32) == Some(0xc0000409)
        && diagnostic.contains("Rust cannot catch foreign exceptions")
    {
        return Err(BRIDGE_ABORT.into());
    }
    let parsed = serde_json::from_slice::<Value>(output);
    // A structured rejection is authoritative even after a broken stdin.
    if matches!(&parsed,Ok(r) if r["ok"]==false && r["error"].as_str().is_some_and(|msg|!msg.is_empty()))
    {
        return parsed.map_err(|e| e.to_string());
    }
    written.map_err(|e| format!("原生请求发送失败 ({status}): {e}; {diagnostic}"))?;
    let result = parsed.map_err(|e| format!("原生回执解析失败 ({status}): {e}; {diagnostic}"))?;
    if !result.is_object() {
        return Err(format!("原生回执不是对象 ({status}): {diagnostic}"));
    }
    if !status.success() && result["ok"] != false {
        return Err(format!("原生进程异常 {status}: {diagnostic}"));
    }
    Ok(result)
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
