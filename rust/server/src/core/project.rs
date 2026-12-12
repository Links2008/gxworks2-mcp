use crate::tools;
use gx_author::{EvidenceStore, Workspace, workspace};
use gxw_reader::{LadderSource, ladder_source};
use serde_json::{Value, json};
use tempfile::TempDir;

type Result<T> = std::result::Result<T, String>;

fn text<'a>(args: &'a Value, field: &str) -> Result<&'a str> {
    args[field]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{field} 必须提供"))
}

fn scratch(evidence: &EvidenceStore) -> Result<(TempDir, Workspace)> {
    let temporary = tempfile::tempdir().map_err(|e| e.to_string())?;
    let ws = Workspace::file_session(temporary.path(), evidence);
    Ok((temporary, ws))
}

fn stage(ws: &mut Workspace, name: &str, path: &str, source: &LadderSource) -> Result<()> {
    ws.bind_source(
        name,
        std::path::Path::new(path),
        &source.block,
        &source.sha256,
    )?;
    let _guard = ws.lock(name)?;
    let folder = ws.project(name)?;
    let (mut files, _, _) = workspace::staged_program(
        &folder,
        name,
        &source.cpu,
        &source.block,
        &source.instructions,
    )?;
    if let Some(comments) = workspace::staged_comments(&folder, &source.comments)? {
        files.push(("devices.csv".into(), comments));
    }
    workspace::install(&folder, &files, true, false)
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

pub fn diagnose(args: &Value, evidence: &EvidenceStore) -> Result<Value> {
    let source = selected(args, "path")?;
    let (_directory, mut ws) = scratch(evidence)?;
    stage(&mut ws, "source", text(args, "path")?, &source)?;
    let request = json!({"name":"source","device":args["device"],"snapshot":args["snapshot"]});
    let mut result = if args["snapshot"].is_null() {
        ws.diagnose_live(&request, |devices| {
            tools::call("gx_simulator_read", &json!({"devices":devices}))
        })?
    } else {
        author(&ws, "gx_diagnose_output", &request)?
    };
    result["sourceSha256"] = json!(source.sha256);
    result["program"] = json!(source.block);
    Ok(result)
}

pub fn impact(args: &Value, evidence: &EvidenceStore) -> Result<Value> {
    let before = selected(args, "before_path")?;
    let after = selected(args, "after_path")?;
    let (_directory, mut ws) = scratch(evidence)?;
    stage(&mut ws, "before", text(args, "before_path")?, &before)?;
    stage(&mut ws, "after", text(args, "after_path")?, &after)?;
    let mut request = json!({"before_name":"before","after_name":"after"});
    if let Some(limit) = args.get("limit") {
        request["limit"] = limit.clone();
    }
    let mut result = author(&ws, "gx_change_impact", &request)?;
    result["beforeSourceSha256"] = json!(before.sha256);
    result["afterSourceSha256"] = json!(after.sha256);
    Ok(result)
}

pub fn export(args: &Value, evidence: &EvidenceStore) -> Result<Value> {
    let path = text(args, "path")?;
    let output = text(args, "output_path")?;
    let source = selected(args, "path")?;
    let (_directory, mut ws) = scratch(evidence)?;
    stage(&mut ws, "source", path, &source)?;
    let label = std::path::Path::new(path)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let binding = json!({"file":label,"block":source.block,"sha256":source.sha256});
    let mut result = ws.export_file_handover("source", output, &binding)?;
    result["sourceGxw"] = binding;
    Ok(result)
}

pub fn verify(args: &Value) -> Result<Value> {
    let (_directory, mut ws) = scratch(&EvidenceStore::default())?;
    let mut result = author(&ws, "gx_handover_verify", &json!({"path":args["path"]}))?;
    if result["ok"] != true || args["source_path"].is_null() {
        return Ok(result);
    }
    let block = result["sourceGxw"]["block"]
        .as_str()
        .ok_or("交接包缺少源 GXW 绑定")?;
    let source = ladder_source(text(args, "source_path")?, block)?;
    stage(&mut ws, "source", text(args, "source_path")?, &source)?;
    let (cpu, version) = ws.program_version("source")?;
    let same = result["sourceGxw"]["sha256"] == source.sha256
        && result["cpu"] == cpu
        && result["programSha256"] == version;
    result["sourceMatch"] = json!(same);
    if !same {
        result["ok"] = json!(false);
        result["status"] = json!("source_mismatch");
    }
    Ok(result)
}
