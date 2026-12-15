use crate::{runtime, Result};
use serde_json::{json, Value};
use std::{fs, path::Path};

pub(crate) fn choose(status: &Value, requested: &str) -> Result<&'static str> {
    match requested {
        "auto" | "direct-dll" if status["ready"] == true => Ok("direct-dll"),
        "auto" | "isolated-editor" if status["editorReady"] == true => Ok("isolated-editor"),
        "auto" | "direct-dll"
            if status["profileDirectoryMatches"] == false
                && status["matchedProfile"].is_string() =>
        {
            Err(runtime::PROFILE_MISMATCH.into())
        }
        "auto" | "isolated-editor" if status["editorTestEligible"] == true => {
            Err("请核验菜单并在这套安装上完成 gxworks2-mcp.exe compat-test 四项编辑器自检".into())
        }
        "auto" | "isolated-editor" | "direct-dll" => {
            Err("原生组件未匹配已验证配置，请运行 gxworks2-diagnose".into())
        }
        _ => Err("GXWORKS2_COMPILE_BACKEND 须为 auto、direct-dll 或 isolated-editor".into()),
    }
}

pub(crate) fn selected(status: &Value) -> Result<&'static str> {
    let mode = match std::env::var("GXWORKS2_COMPILE_BACKEND") {
        Ok(mode) => mode,
        Err(std::env::VarError::NotPresent) => "auto".into(),
        Err(_) => return Err("GXWORKS2_COMPILE_BACKEND 编码无效".into()),
    };
    choose(status, &mode)
}

pub(crate) fn use_editor(root: &Path) -> Result<bool> {
    let status = runtime::preflight(root.to_str().ok_or("安装目录编码无效")?);
    Ok(selected(&status)? == "isolated-editor")
}

#[cfg(windows)]
#[test]
fn rejects_unsafe_names() {
    let dir = Path::new("C:/test");
    for n in [
        "CON", "com2.txt", "LPT1", "abc.", "abc ", "bad|", "a:b", "bad?", "x*", "..", "NUL",
    ] {
        assert!(editor_path(dir, n).is_err(), "{n}");
    }
    assert!(editor_path(dir, &"长".repeat(200)).is_err());
    assert!(editor_path(dir, "装配线").is_ok());
    for n in ["a%b", "a'b", "a,b", "a;b"] {
        assert!(editor_path(dir, n).is_err());
    }
    assert!(editor_path(dir, &"字".repeat(30)).is_ok());
    assert!(editor_path(dir, &"字".repeat(31)).is_err());
}
#[cfg(windows)]
pub(crate) fn editor_path(dir: &Path, name: &str) -> Result<std::path::PathBuf> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    if name.encode_utf16().count() > 30 {
        return Err("GX Works2 工程名不能超过 30 个 UTF-16 码元（不含扩展名）".into());
    }
    if name.trim().is_empty()
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| c.is_control() || r#"/\:"*?<>|%',;"#.contains(c))
        || reserved
    {
        return Err("工程名不是有效的 Windows 文件名，已拒绝自动重命名".into());
    }
    let copy = dir.join(format!("{name}.gxw"));
    if copy.to_string_lossy().encode_utf16().count() > 196 {
        return Err("编辑器临时路径超过 196 字符，请缩短工程名称或临时目录".into());
    }
    Ok(copy)
}
#[cfg(windows)]
pub(crate) fn compile(
    root: &Path,
    staged: &Path,
    saved: &Path,
    sfc: bool,
    rebuild_all: bool,
    log: &mut Value,
) -> Result<()> {
    let start = std::time::Instant::now();
    let desktop = crate::editor::Desktop::new(true)?;
    let status = runtime::preflight(root.to_str().ok_or("安装目录编码无效")?);
    if selected(&status)? != "isolated-editor" {
        return Err("隔离编辑器自检与安装不匹配".into());
    }
    log["backend"] = json!("isolated-editor");
    log["directBridgeUsed"] = json!(false);
    log["workspaceVersion"] = status["editorVersion"].clone();
    log["stage"] = json!("editor-compile");
    let local = staged.parent().ok_or("缺少临时目录")?.join("editor");
    fs::create_dir(&local).map_err(|e| e.to_string())?;
    // GD2 derives the internal .prj registration from the file stem on save.
    let project = gxw_reader::project::Project::open(staged.to_str().ok_or("临时路径无效")?)?;
    let copy = editor_path(&local, &project.name)?;
    fs::copy(staged, &copy).map_err(|e| e.to_string())?;
    log["first"] = json!({});
    if let Err(e) = desktop.pass(root, &copy, sfc, true, rebuild_all, &mut log["first"]) {
        if e == "program_check_failed" {
            log["checkStatus"] = json!("rejected");
            if let Some(count) = log["first"]["errors"].as_u64() {
                log["errors"] = json!(count);
            }
        }
        return Err(e.into());
    }
    fs::copy(&copy, saved).map_err(|e| e.to_string())?;
    log["checkStatus"] = json!("accepted");
    log["saveStatus"] = json!("saved");
    log["errors"] = json!(0);
    log["warnings"] = json!(log["first"]["warnings"].as_u64().unwrap_or(0));
    log["stage"] = json!("editor-reopen");
    let bytes = fs::read(saved).map_err(|e| e.to_string())?;
    let second = saved.with_file_name("reopened.gxw");
    fs::write(&second, &bytes).map_err(|e| e.to_string())?;
    log["reopen"] = json!({});
    desktop.pass(root, &second, sfc, false, false, &mut log["reopen"])?;
    if fs::read(second).map_err(|e| e.to_string())? != bytes
        || fs::read(saved).map_err(|e| e.to_string())? != bytes
    {
        return Err("独立重开时文件改变".into());
    }
    log["reopenStatus"] = json!("verified");
    log["elapsedMs"] = json!(start.elapsed().as_millis() as u64);
    log["exitWarningObserved"] =
        json!(log["first"]["exitWarning"] == 28379 || log["reopen"]["exitWarning"] == 28379);
    log["stage"] = json!("readback");
    Ok(())
}
#[cfg(not(windows))]
pub(crate) fn compile(_: &Path, _: &Path, _: &Path, _: bool, _: bool, _: &mut Value) -> Result<()> {
    Err("隔离编辑器需要 Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preference_and_separation() {
        let both = json!({"ready":true,"editorReady":true});
        assert_eq!(choose(&both, "auto").unwrap(), "direct-dll");
        assert_eq!(choose(&both, "isolated-editor").unwrap(), "isolated-editor");
        let editor = json!({"ready":false,"editorReady":true});
        assert_eq!(choose(&editor, "auto").unwrap(), "isolated-editor");
        assert!(choose(&editor, "direct-dll").is_err());
        assert!(choose(
            &json!({"editorTestEligible":true,"fullSuitePassed":true}),
            "auto"
        )
        .is_err());
        assert!(choose(&both, "unknown").is_err());
    }
}
