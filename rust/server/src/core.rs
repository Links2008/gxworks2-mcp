use crate::tools;
use serde_json::{Value, json};

mod project;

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

pub fn call(name: &str, args: &Value) -> Result<Value, String> {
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
        "gx_sfc_write" => {
            if args["dry_run"] != false {
                let mut result = gx_native_host::preview_sfc_write(args)?;
                result["dryRun"] = json!(true);
                return Ok(result);
            }
            if (!args["action_edit"].is_null() || !args["transition_edit"].is_null())
                && !args["source_sha256"].is_string()
            {
                return Err("请先预览，再提供相同的 source_sha256".into());
            }
            tools::call(name, args)
        }
        "gx_simulator_session" => simulator_session(args),
        "gx_diagnose_output" => project::diagnose(args),
        "gx_change_impact" => project::impact(args),
        "gx_handover_export" => project::export(args),
        "gx_handover_verify" => project::verify(args),
        _ => tools::call(name, args),
    }
}

fn environment() -> Result<Value, String> {
    let native = gx_native_host::installation_status();
    let simulator = gx_simulator::installation_status(native["root"].as_str());
    let workspace = gx_author::current_workspace()?;
    Ok(
        json!({"ok":true,"toolProfile":"core","workspace":workspace.root,
        "offline":{"read":true,"preview":true},"nativeCompile":native,"simulator":simulator}),
    )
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
