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

fn environment() -> Result<Value, String> {
    let native = gx_native_host::installation_status();
    let simulator = gx_simulator::installation_status(native["root"].as_str());
    let workspace = gx_author::current_workspace()?;
    let result = json!({"ok":true,"toolProfile":"core","workspace":workspace.root,
        "offline":{"read":true,"preview":true},"nativeCompile":native,"simulator":simulator,"mcAddressing":tools::mc::profile_status()});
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
