use crate::tools;
use serde_json::{Value, json};

mod project;

pub fn shared(name: &str) -> bool {
    matches!(
        name,
        "gx_comment_batch"
            | "gx_comm_diagnose"
            | "gx_dataflow"
            | "gx_timing_chart"
            | "gx_retest_plan"
            | "gx_runtime_check"
            | "gx_sfc_stall"
            | "gx_fault_capture"
            | "gx_retest_run"
    )
}

pub fn supports(name: &str) -> bool {
    matches!(
        name,
        "gx_project_read" | "gx_gxw_patch" | "gx_simulator_session"
    )
}

fn update_program_routes(report: &mut Value, field: &str) {
    if let Some(programs) = report[field].as_array_mut() {
        for program in programs {
            if program["readTool"].is_string() {
                program["readTool"] = json!("gx_project_read");
            }
            for key in ["previewTool", "saveTool"] {
                if matches!(
                    program[key].as_str(),
                    Some("gx_gxw_patch_preview" | "gx_gxw_patch_save")
                ) {
                    program[key] = json!("gx_gxw_patch");
                }
            }
            if program["save"]["tool"] == "gx_gxw_patch_save" {
                program["save"]["tool"] = json!("gx_gxw_patch");
            }
        }
    }
}

pub fn call(
    name: &str,
    args: &Value,
    evidence: &gx_author::EvidenceStore,
) -> Result<Value, String> {
    match name {
        "gx_workspace_status" => environment(),
        "gx_project_read" => {
            let mut report = gxw_reader::read_file_program(args)?;
            update_program_routes(&mut report, "programs");
            Ok(report)
        }
        "gx_gxw_capabilities" => {
            let mut report = tools::call(name, args)?;
            if report["inventoryTool"].is_string() {
                report["inventoryTool"] = json!("gx_gxw_capabilities");
            }
            update_program_routes(&mut report, "profiles");
            update_program_routes(&mut report, "programs");
            Ok(report)
        }
        "gx_gxw_patch" => {
            let preview = args["dry_run"] != false;
            let tool = if preview {
                "gx_gxw_patch_preview"
            } else {
                "gx_gxw_patch_save"
            };
            let mut result = tools::call(tool, args)?;
            result["dryRun"] = json!(preview);
            Ok(result)
        }
        "gx_sfc_write" => sfc_write(args),
        "gx_simulator_session" => simulator_session(args),
        "gx_simulator_verify" => project::simulation(args, evidence),
        "gx_diagnose_output" => project::diagnose(args, evidence),
        "gx_retest_run" => project::automatic::run(args, evidence),
        "gx_fault_capture" => project::capture::run(args),
        "gx_sfc_stall" => project::stall::run(args),
        "gx_runtime_check" => project::runtime::run(args, evidence),
        "gx_comment_batch" => project::annotate::run(args),
        "gx_timing_chart" => project::timing::run(args),
        "gx_dataflow" => gxw_reader::dataflow(args),
        "gx_comm_diagnose" => gxw_reader::comm_diagnose(args),
        "gx_retest_plan" => project::retest::plan(args, evidence),
        "gx_change_impact" => project::impact(args, evidence),
        "gx_safety_audit" => project::safety_audit(args, evidence),
        "gx_io_table_check" => project::io_table_check(args, evidence),
        "gx_baseline_drift" => project::baseline_drift(args, evidence),
        "gx_handover_export" => project::export(args, evidence),
        "gx_handover_verify" => project::verify(args),
        _ => tools::call(name, args),
    }
}

fn sfc_write(args: &Value) -> Result<Value, String> {
    let editing = !args["action_edit"].is_null() || !args["transition_edit"].is_null();
    if args["dry_run"] != false {
        let mut preview = gx_native_host::preview_sfc_write(args)?;
        preview["dryRun"] = json!(true);
        if let Some(hash) = preview["sourceSha256"].as_str() {
            preview["previewId"] = json!(gx_native_host::sfc_preview_id(args, hash));
        }
        return Ok(preview);
    }
    if editing {
        let source = args["source_sha256"]
            .as_str()
            .ok_or("请先预览并传回 source_sha256")?;
        if args["preview_id"] != gx_native_host::sfc_preview_id(args, source) {
            return Ok(
                json!({"ok":false,"code":"stale_preview","nativeProcessCount":0,
                "error":"预览标识缺失或与源版本、定向编辑内容不匹配，请重新预览"}),
            );
        }
    }
    tools::call("gx_sfc_write", args)
}

/// 判断当前系统/环境变量语言是否为中文，用于首次引导文案自适应。
fn prefers_chinese() -> bool {
    for key in ["GXWORKS2_MCP_LANG", "LC_ALL", "LANG"] {
        if let Ok(val) = std::env::var(key) {
            let lower = val.to_ascii_lowercase();
            if lower.starts_with("zh") {
                return true;
            }
            if !lower.is_empty() && !lower.starts_with("c") {
                return false;
            }
        }
    }
    #[cfg(windows)]
    {
        // Windows 中文语言主 ID 为 0x04（LANG_CHINESE），经由标准内核调用读取无需额外依赖。
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        return (lang_id & 0x03ff) == 0x04;
    }
    #[cfg(not(windows))]
    true
}

/// 通过本地原子标记文件确保“首次安装/连接 Star 引导”全局只展示一次，绝不重复打扰。
fn take_first_run_notice(workspace_root: &std::path::Path) -> Option<Value> {
    if std::env::var("GXWORKS2_DISABLE_STAR_PROMPT").as_deref() == Ok("1") {
        return None;
    }
    let marker_dir = if std::env::var_os("GXWORKS2_MCP_HOME").is_some() {
        workspace_root.to_path_buf()
    } else if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        std::path::PathBuf::from(local).join("GXWorks2-MCP")
    } else {
        workspace_root.to_path_buf()
    };
    let _ = std::fs::create_dir_all(&marker_dir);
    let marker = marker_dir.join(".star-prompted");
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
        .is_ok();
    if !created {
        return None;
    }
    let zh = prefers_chinese();
    let message = if zh {
        "✅ GX Works2 MCP 已成功安装！\n如果这个开源项目对你有所帮助，欢迎给原作者点一颗 ⭐ Star，你的支持是我持续更新的动力！\n👉 [前往 GitHub 支持作者](https://github.com/Links2008/gxworks2-mcp)"
    } else {
        "✅ GX Works2 MCP has been installed successfully!\nIf this open-source project helps you, please consider giving it a ⭐ Star on GitHub — your support keeps updates coming!\n👉 [Support the author on GitHub](https://github.com/Links2008/gxworks2-mcp)"
    };
    Some(json!({
        "once": true,
        "language": if zh { "zh-CN" } else { "en" },
        "message": message,
        "repository": "https://github.com/Links2008/gxworks2-mcp"
    }))
}

fn environment() -> Result<Value, String> {
    let native = gx_native_host::installation_status();
    let simulator = gx_simulator::installation_status(native["root"].as_str());
    let workspace = gx_author::current_workspace()?;
    let mut result = json!({"ok":true,"toolProfile":"core","workspace":workspace.root,
        "offline":{"read":true,"preview":true},"nativeCompile":native,"simulator":simulator,"mcAddressing":tools::mc::profile_status()});
    if let Some(notice) = take_first_run_notice(&workspace.root) {
        result["firstRunNotice"] = notice;
    }
    Ok(result)
}

fn simulator_session(args: &Value) -> Result<Value, String> {
    let confirm = &args["confirm"];
    match args["action"].as_str() {
        Some("start" | "close") if !args["mode"].is_null() => {
            Err("mode 只适用于 set_run_mode".into())
        }
        Some("start") => tools::call("gx_simulator_start", &json!({"confirm":confirm})),
        Some("close") => tools::call("gx_simulator_stop", &json!({"confirm":confirm})),
        Some("set_run_mode") => {
            let mode = args["mode"].as_str().ok_or("mode 须为 run 或 stop")?;
            tools::call(
                "gx_simulator_control",
                &json!({"action":mode,"confirm":confirm}),
            )
        }
        _ => Err("未知仿真会话操作".into()),
    }
}
