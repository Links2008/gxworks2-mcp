pub(super) mod annotate;
pub(super) mod automatic;
pub(super) mod capture;
pub(super) mod retest;
pub(super) mod runtime;
pub(super) mod stall;
pub(super) mod timing;
use crate::tools;
use gx_author::{EvidenceStore, Workspace};
use gxw_reader::{LadderSource, ladder_source};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, String>;

fn text<'a>(args: &'a Value, field: &str) -> Result<&'a str> {
    args[field]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{field} 必须提供"))
}

fn scratch(evidence: &EvidenceStore) -> Workspace {
    Workspace::file_session(&std::env::temp_dir(), evidence)
}

fn stage(ws: &mut Workspace, name: &str, path: &str, source: LadderSource) -> Result<()> {
    ws.bind_source(
        name,
        std::path::Path::new(path),
        &source.block,
        &source.sha256,
    )?;
    ws.bind_snapshot(name, source.snapshot);
    Ok(())
}

fn author(ws: &Workspace, tool: &str, args: &Value) -> Result<Value> {
    ws.call(tool, args).ok_or_else(|| format!("缺少 {tool}"))?
}

fn selected(args: &Value, path_field: &str) -> Result<LadderSource> {
    ladder_source(
        text(args, path_field)?,
        args["program"].as_str().unwrap_or_default(),
    )
}

pub fn simulation(args: &Value, evidence: &EvidenceStore) -> Result<Value> {
    if args["path"].is_null() {
        if !args["program"].is_null() {
            return Err("program 需要 path".into());
        }
        return tools::call("gx_simulator_verify", args);
    }
    let path = text(args, "path")?;
    let source = selected(args, "path")?;
    if !source.literal_warnings.is_null() {
        return Err("旧版常量风险，先核对源工程".into());
    }
    if args
        .get("source_sha256")
        .is_some_and(|v| *v != source.sha256)
    {
        return Err("source_changed".into());
    }
    let hash = source.sha256.clone();
    let block = source.block.clone();
    let mut ws = scratch(evidence);
    stage(&mut ws, "source", path, source)?;
    let (cpu, version) = ws.program_version("source")?;
    let mut request = args.clone();
    let obj = request.as_object_mut().ok_or("缺少参数")?;
    obj.remove("path");
    obj.remove("program");
    let mut pinned = request.clone();
    pinned["expected_cpu"] = json!(cpu);
    let mut result = tools::call("gx_simulator_verify", &pinned)?;
    result["programMatchVerified"] = json!(false);
    result["sourceSha256"] = json!(hash);
    result["program"] = json!(block);
    result["scenario"] = request;
    if !selected(args, "path").is_ok_and(|s| s.sha256 == hash && s.block == block) {
        result["archiveWarning"] = json!("验证后文件变更或无法读回，未关联证据");
        return Ok(result);
    }
    ws.record_simulation("source", &cpu, &version, &mut result)?;
    Ok(result)
}

pub fn diagnose(args: &Value, evidence: &EvidenceStore) -> Result<Value> {
    let source = selected(args, "path")?;
    let mut ws = scratch(evidence);
    let hash = source.sha256.clone();
    let block = source.block.clone();
    let chart = source.snapshot.chart.is_some();
    let warnings = source.literal_warnings.clone();
    stage(&mut ws, "source", text(args, "path")?, source)?;
    let request = json!({"name":"source","device":args["device"],"snapshot":args["snapshot"],"snapshot_types":args["snapshot_types"]});
    if args["snapshot"].is_null() && !args["snapshot_types"].is_null() {
        return Err("snapshot_types 需要同时提供 snapshot".into());
    }
    let mut result = if args["snapshot"].is_null() {
        ws.diagnose_live(&request, |devices| {
            tools::call("gx_simulator_read", &json!({"devices":devices}))
        })?
    } else {
        author(&ws, "gx_diagnose_output", &request)?
    };
    result["sourceSha256"] = json!(hash);
    result["program"] = json!(block);
    if !warnings.is_null() {
        result["literalWarnings"] = warnings;
    }
    if chart {
        result["analysisScope"] = json!("仅本块动作与当前活动步，实际转移和其他块写入需独立核对");
        if result["status"] == "no_writer" {
            result["status"] = json!("no_writer_in_block");
        }
    }
    Ok(result)
}

pub fn impact(args: &Value, evidence: &EvidenceStore) -> Result<Value> {
    let before = selected(args, "before_path")?;
    let after = selected(args, "after_path")?;
    let mut ws = scratch(evidence);
    let before_hash = before.sha256.clone();
    let after_hash = after.sha256.clone();
    let warnings = json!({"before":before.literal_warnings,"after":after.literal_warnings});
    stage(&mut ws, "before", text(args, "before_path")?, before)?;
    stage(&mut ws, "after", text(args, "after_path")?, after)?;
    let mut request = json!({"before_name":"before","after_name":"after"});
    if let Some(limit) = args.get("limit") {
        request["limit"] = limit.clone();
    }
    let mut result = author(&ws, "gx_change_impact", &request)?;
    result["beforeSourceSha256"] = json!(before_hash);
    result["afterSourceSha256"] = json!(after_hash);
    if !warnings["before"].is_null() || !warnings["after"].is_null() {
        result["literalWarnings"] = warnings;
        result["literalReviewRequired"] = json!(true);
    }
    Ok(result)
}

pub fn safety_audit(args: &Value, evidence: &EvidenceStore) -> Result<Value> {
    let source = selected(args, "path")?;
    let mut ws = scratch(evidence);
    let hash = source.sha256.clone();
    let block = source.block.clone();
    let warnings = source.literal_warnings.clone();
    stage(&mut ws, "source", text(args, "path")?, source)?;
    let mut request = json!({"name":"source"});
    for key in [
        "mutex_pairs",
        "estop_devices",
        "critical_outputs",
        "estop_active_low",
    ] {
        if let Some(val) = args.get(key) {
            request[key] = val.clone();
        }
    }
    if !warnings.is_null() {
        request["_unverified_literals"] = json!(true);
    }
    let mut result = author(&ws, "gx_safety_audit", &request)?;
    result["sourceSha256"] = json!(hash);
    result["program"] = json!(block);
    if !warnings.is_null() {
        result["literalWarnings"] = warnings;
        result["passed"] = json!(false);
        result["riskLevel"] = json!("high");
    }
    Ok(result)
}

pub fn io_table_check(args: &Value, evidence: &EvidenceStore) -> Result<Value> {
    let source = selected(args, "path")?;
    let mut ws = scratch(evidence);
    let hash = source.sha256.clone();
    let block = source.block.clone();
    stage(&mut ws, "source", text(args, "path")?, source)?;
    let mut result = author(
        &ws,
        "gx_io_table_check",
        &json!({"name":"source","io_csv":args["io_csv"],"spare_devices":args["spare_devices"]}),
    )?;
    result["sourceSha256"] = json!(hash);
    result["program"] = json!(block);
    Ok(result)
}

pub fn baseline_drift(args: &Value, evidence: &EvidenceStore) -> Result<Value> {
    let before = selected(args, "baseline_path")?;
    let after = selected(args, "current_path")?;
    let mut ws = scratch(evidence);
    let before_hash = before.sha256.clone();
    let after_hash = after.sha256.clone();
    stage(&mut ws, "before", text(args, "baseline_path")?, before)?;
    stage(&mut ws, "after", text(args, "current_path")?, after)?;
    let mut result = author(
        &ws,
        "gx_baseline_drift",
        &json!({"before_name":"before","after_name":"after"}),
    )?;
    result["baselineSourceSha256"] = json!(before_hash);
    result["currentSourceSha256"] = json!(after_hash);
    Ok(result)
}

pub fn export(args: &Value, evidence: &EvidenceStore) -> Result<Value> {
    let path = text(args, "path")?;
    let output = text(args, "output_path")?;
    let source = selected(args, "path")?;
    if !source.literal_warnings.is_null() {
        return Err("存在旧版常量截断风险，先核对原始 IL 并重新生成工程再交接".into());
    }
    let mut ws = scratch(evidence);
    let label = std::path::Path::new(path)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let mut binding = json!({"file":label,"block":source.block,"sha256":source.sha256});
    if let Some(chart) = &source.snapshot.chart {
        binding["sfc"] = chart.clone();
    }
    stage(&mut ws, "source", path, source)?;
    let mut result = ws.export_file_handover("source", output, &binding, args)?;
    result["sourceGxw"] = binding;
    Ok(result)
}

pub fn verify(args: &Value) -> Result<Value> {
    let mut ws = scratch(&EvidenceStore::default());
    let mut result = author(&ws, "gx_handover_verify", &json!({"path":args["path"]}))?;
    if result["ok"] != true || args["source_path"].is_null() {
        return Ok(result);
    }
    let block = result["sourceGxw"]["block"]
        .as_str()
        .ok_or("交接包缺少源 GXW 绑定")?;
    let source = ladder_source(text(args, "source_path")?, block)?;
    let matches_source = result["sourceGxw"]["sha256"] == source.sha256
        && result["sourceGxw"].get("sfc") == source.snapshot.chart.as_ref();
    stage(&mut ws, "source", text(args, "source_path")?, source)?;
    let (cpu, version) = ws.program_version("source")?;
    let same = matches_source && result["cpu"] == cpu && result["programSha256"] == version;
    result["sourceMatch"] = json!(same);
    if !same {
        result["ok"] = json!(false);
        result["status"] = json!("source_mismatch");
    }
    Ok(result)
}
