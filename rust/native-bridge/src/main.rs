//! Isolated x86 host for the GX Works2 1.620.0.1 offline compiler.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[cfg(all(windows, target_arch = "x86"))]
mod activity;
#[cfg(all(windows, target_arch = "x86"))]
mod fingerprints;
#[cfg(all(windows, target_arch = "x86"))]
mod sfc;
#[cfg(all(windows, target_arch = "x86"))]
mod win;
#[cfg(all(windows, target_arch = "x86"))]
mod workspace;

pub(crate) type Result<T> = std::result::Result<T, String>;

pub(crate) fn checked_file(path: &Path, expected: &str) -> Result<()> {
    let raw = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let digest = format!("{:x}", Sha256::digest(raw));
    if digest != expected {
        return Err(format!("未经验证的原生库：{}", path.display()));
    }
    Ok(())
}

fn request_directory(request: &Value) -> Result<Option<PathBuf>> {
    let Some(dir) = request.get("projectDirectory") else {
        return Ok(None);
    };
    let dir = PathBuf::from(dir.as_str().ok_or("projectDirectory 必须是路径")?);
    if !dir.is_absolute() || !dir.is_dir() || !dir.join("input.gxw").is_file() {
        return Err("需要含 input.gxw 的独立绝对目录".into());
    }
    if [
        "workspace",
        "compiler",
        "output.gxw",
        "opened-hdb.bin",
        "native-temp-path.txt",
    ]
    .iter()
    .any(|entry| dir.join(entry).exists())
    {
        return Err("隔离目录已含原生输出".into());
    }
    Ok(Some(dir))
}

#[cfg(all(windows, target_arch = "x86"))]
fn run() -> Result<Value> {
    let directory = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("请指定 CodeGenerator 目录")?;
    if !directory.is_absolute() {
        return Err("编译器目录必须使用绝对路径".into());
    }
    // The directory must be the exact location covered by the profile, even for standalone calls.
    let compiler_filename = Path::new(fingerprints::FX_COMPILER.path)
        .file_name()
        .unwrap();
    let root = directory
        .parent()
        .and_then(Path::parent)
        .ok_or("无效安装目录")?;
    if directory.join(compiler_filename) != root.join(fingerprints::FX_COMPILER.path) {
        return Err("原生编译器路径与配置不符".into());
    }
    let mut input = Vec::new();
    io::stdin()
        .take(8_388_609)
        .read_to_end(&mut input)
        .map_err(|e| e.to_string())?;
    if input.len() > 8_388_608 {
        return Err("原生请求超出 8 MiB".into());
    }
    let request: Value = serde_json::from_slice(&input).map_err(|e| e.to_string())?;
    let (ui, project, locale) = fingerprints::language_settings();
    if !fingerprints::direct_language(ui, project, locale) {
        return Err("原生桥需要已核验的简中界面、工程代码页与语言配置".into());
    }
    let digests = fingerprints::PROFILES[0]
        .libs
        .iter()
        .map(|lib| {
            fs::read(root.join(lib.path))
                .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
                .map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>>>()?;
    let hashes: Vec<_> = digests.iter().map(String::as_str).collect();
    let profile = fingerprints::matched(&hashes).ok_or("原生组件组合不匹配")?;
    if profile.adapter != "fx-1620-x86"
        || profile.workspace_version != fingerprints::GX_WORKS2_VERSION
        || request
            .get("nativeProfile")
            .is_some_and(|v| v != profile.id)
    {
        return Err("原生桥适配器不匹配".into());
    }
    if request["blocks"]
        .as_array()
        .is_some_and(|b| b.len() > profile.max_blocks)
    {
        return Err("超出当前配置已核验的块数".into());
    }
    let scratch = request_directory(&request)?;
    let mut check = json!({});
    if let Err(error) = workspace::external_check(&request["expectedGxEditors"], &mut check) {
        check["ok"] = false.into();
        check["error"] = error.into();
        return Ok(check);
    }
    if let Some(mode) = request.get("ladderMode") {
        let reopen = match mode.as_str() {
            Some("compile") => false,
            Some("reopen") => true,
            _ => return Err("无效的梯形图操作".into()),
        };
        let mut receipt = json!({"ok":false, "stage":if reopen {"reopen"} else {"open"}});
        match workspace::run(
            root,
            scratch.as_deref().ok_or("缺少隔离目录")?,
            None,
            reopen,
            &mut receipt,
            &request["expectedGxEditors"],
        ) {
            Ok(()) => receipt["ok"] = true.into(),
            Err(e) => receipt["error"] = e.into(),
        }
        Ok(receipt)
    } else {
        let mut reply = sfc::run(&directory, root, scratch.as_deref(), &request)?;
        reply["nativeVersion"] = json!(profile.compiler_version);
        reply["nativeProfile"] = json!(profile.id);
        Ok(reply)
    }
}

#[cfg(not(all(windows, target_arch = "x86")))]
fn run() -> Result<Value> {
    Err("原生桥需要 32 位 Windows i686-pc-windows-msvc 构建".into())
}

fn main() {
    #[cfg(all(windows, target_arch = "x86"))]
    win::suppress_dialogs();
    let (result, status) = match run() {
        Ok(report) => (report, 0),
        Err(error) => (json!({"ok":false,"error":error}), 1),
    };
    let mut out = io::stdout().lock();
    let success = serde_json::to_writer(&mut out, &result).is_ok()
        && writeln!(out).is_ok()
        && out.flush().is_ok();
    let status = if success { status } else { 1 };
    #[cfg(all(windows, target_arch = "x86"))]
    win::exit_worker(status);
    #[cfg(not(all(windows, target_arch = "x86")))]
    std::process::exit(status as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_implicit_native_workspace() {
        assert!(request_directory(&json!({"projectDirectory":"."})).is_err());
        assert!(request_directory(&json!({"projectDirectory":12})).is_err());
        assert!(request_directory(&json!({})).unwrap().is_none());
    }
}
