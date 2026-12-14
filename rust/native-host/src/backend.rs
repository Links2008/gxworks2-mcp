use crate::{runtime, Result};
use serde_json::{json, Value};
use std::{fs, path::Path};

pub(crate) fn choose(status: &Value, requested: &str) -> Result<&'static str> {
    match requested {
        "auto" | "direct-dll" if status["ready"] == true => Ok("direct-dll"),
        "auto" | "isolated-editor" if status["editorReady"] == true => Ok("isolated-editor"),
        "auto" | "isolated-editor" if status["editorTestEligible"] == true => {
            Err("请核验菜单并在这套安装上完成 gxworks2-compat.exe 四项编辑器自检".into())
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
pub(crate) fn compile(
    root: &Path,
    staged: &Path,
    saved: &Path,
    sfc: bool,
    log: &mut Value,
) -> Result<()> {
    let start = std::time::Instant::now();
    let desktop = crate::editor::Desktop::new(true)?;
    let status = runtime::preflight(root.to_str().ok_or("安装目录编码无效")?);
    if selected(&status)? != "isolated-editor" {
        return Err("隔离编辑器自检与安装不匹配".into());
    }
    log["backend"] = json!("isolated-editor");
    log["editorFingerprint"] = status["editorFingerprint"].clone();
    log["directBridgeUsed"] = json!(false);
    log["workspaceVersion"] = status["editorVersion"].clone();
    log["stage"] = json!("editor-compile");
    let local = staged.parent().ok_or("缺少临时目录")?.join("editor");
    fs::create_dir(&local).map_err(|e| e.to_string())?;
    let project = gxw_reader::project::Project::open(staged.to_str().ok_or("临时路径无效")?)?;
    if project.name.is_empty() || project.name.contains(['/', '\\', ':', '"', '\0']) {
        return Err("编辑器工程名称无效".into());
    }
    let copy = local.join(format!("{}.gxw", project.name));
    fs::copy(staged, &copy).map_err(|e| e.to_string())?;
    log["first"] = json!({});
    desktop.pass(root, &copy, sfc, true, &mut log["first"])?;
    fs::copy(&copy, saved).map_err(|e| e.to_string())?;
    log["checkStatus"] = json!("accepted");
    log["saveStatus"] = json!("saved");
    log["errors"] = json!(0);
    log["stage"] = json!("editor-reopen");
    let bytes = fs::read(saved).map_err(|e| e.to_string())?;
    let second = saved.with_file_name("reopened.gxw");
    fs::write(&second, &bytes).map_err(|e| e.to_string())?;
    log["reopen"] = json!({});
    desktop.pass(root, &second, sfc, false, &mut log["reopen"])?;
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
pub(crate) fn compile(_: &Path, _: &Path, _: &Path, _: bool, _: &mut Value) -> Result<()> {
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
