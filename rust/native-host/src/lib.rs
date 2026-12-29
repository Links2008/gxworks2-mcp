//! Local-only GXW authoring and verified 32-bit compiler handoff.
mod backend;
#[cfg(windows)]
pub mod compat;
mod diagnostics;
#[cfg(windows)]
pub mod editor;
#[path = "../../native-bridge/src/fingerprints.rs"]
mod fingerprints;
mod notice;
pub use notice::take_first_run_notice;
mod project;
mod review;
mod runtime;
mod sfc;
mod token;
use gx_author::{workspace, Instruction, Workspace};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};
use tempfile::{NamedTempFile, TempDir};

pub type Result<T> = std::result::Result<T, String>;

pub fn sfc_preview_id(a: &Value, source: &str) -> String {
    sfc::preview_id(a, source)
}

pub fn preview_sfc_write(args: &Value) -> Result<Value> {
    sfc::preview_write(args)
}

#[cfg(windows)]
pub fn editor_fixture_path(dir: &Path, input: &Path) -> Result<PathBuf> {
    let project = gxw_reader::project::Project::open(input.to_str().ok_or("路径无效")?)?;
    backend::editor_path(dir, &project.name)
}

#[cfg(windows)]
pub fn verify_editor_fixture(before: &Path, saved: &Path, sfc: bool) -> Result<Vec<String>> {
    if sfc {
        sfc::verify_editor_fixture(before, saved)
    } else {
        project::verify_saved_mode(before, saved, true).map(|(_, changes)| changes)
    }
}

/// Serialize simulator startup/shutdown with editor and DLL compilation.
/// The caller must not take this lock for sampling or ordinary device I/O.
pub fn simulator_transition_guard(starting: bool) -> Result<fs::File> {
    runtime::simulator_gate(starting)
}

pub fn portable_diagnostic(root: &str) -> Value {
    runtime::portable(root)
}

pub fn installation_report(explicit: &str) -> Value {
    let mut status = runtime::preflight(explicit);
    match backend::selected(&status) {
        Ok(backend) => status["compileBackend"] = json!(backend),
        Err(message) => {
            status["compileBackend"] = json!("unavailable");
            status["compileHint"] = json!(message);
        }
    }
    status
}

pub fn installation_status() -> Value {
    let mut status = installation_report("");
    status.as_object_mut().unwrap().remove("editorFingerprint");
    status["ready"] = json!(status["compileBackend"] != "unavailable");
    status
}

pub const TOOLS: &[&str] = &[
    "gx_build_ladder",
    "gx_write_project",
    "gx_sfc_preview",
    "gx_sfc_write",
    "gx_gxw_capabilities",
    "gx_gxw_patch_preview",
    "gx_gxw_patch_save",
];
fn ladder_template(cpu: &str) -> Result<&'static [u8]> {
    match gx_author::native_ladder_group(cpu) {
        Some("FX3U/FX3UC") => Ok(TEMPLATE),
        Some("FX2N/FX2NC") => Ok(include_bytes!(
            "../../../src/gxworks2_mcp/data/fx2n-ladder.gxw"
        )),
        Some("FX3G") => Ok(include_bytes!(
            "../../../src/gxworks2_mcp/data/fx3g-ladder.gxw"
        )),
        Some("Q03UDV") => Ok(include_bytes!(
            "../../../src/gxworks2_mcp/data/q03udv-ladder.gxw"
        )),
        Some("Q06UDV") => Ok(include_bytes!(
            "../../../src/gxworks2_mcp/data/q06udv-ladder.gxw"
        )),
        Some("Q04UDV") => Ok(include_bytes!(
            "../../../src/gxworks2_mcp/data/q04udv-ladder.gxw"
        )),
        Some("Q13UDV") => Ok(include_bytes!(
            "../../../src/gxworks2_mcp/data/q13udv-ladder.gxw"
        )),
        Some("Q26UDV") => Ok(include_bytes!(
            "../../../src/gxworks2_mcp/data/q26udv-ladder.gxw"
        )),
        _ => Err("缺少对应 CPU 的原生模板".into()),
    }
}
const TEMPLATE: &[u8] = include_bytes!("../../../src/gxworks2_mcp/data/fx3u-ladder.gxw");

fn arg<'a>(a: &'a Value, k: &str) -> Result<&'a str> {
    match a.get(k) {
        None => Ok(""),
        Some(v) => v.as_str().ok_or_else(|| format!("{k} 必须是字符串")),
    }
}
/// Only COMMENT.qcd and its project history may change. publish never clobbers an existing file.
pub fn comment_copy(path: &str, dest: &str, hash: &str, labels: &Value, apply: bool) -> Result<()> {
    let target = new_target(dest)?;
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if gxw_reader::project::sha(&bytes) != hash {
        return Err("source_changed".into());
    }
    let copy = project::rewrite_comments(bytes, labels, true)?;
    if apply {
        if gxw_reader::project::sha(&fs::read(path).map_err(|e| e.to_string())?) != hash {
            return Err("source_changed".into());
        }
        publish(&target, &copy)?;
    }
    Ok(())
}
pub(crate) fn new_target(path: &str) -> Result<PathBuf> {
    let p = Path::new(path);
    if !p
        .extension()
        .and_then(|v| v.to_str())
        .is_some_and(|v| v.eq_ignore_ascii_case("gxw"))
    {
        return Err("输出文件扩展名必须为 .gxw".into());
    }
    let p = std::path::absolute(p).map_err(|e| e.to_string())?;
    if fs::symlink_metadata(&p).is_ok() || !p.parent().is_some_and(Path::is_dir) {
        return Err("输出必须是已有目录中尚不存在的 .gxw 文件".into());
    }
    Ok(p)
}
pub(crate) fn publish(target: &Path, data: &[u8]) -> Result<()> {
    let mut staging =
        NamedTempFile::new_in(target.parent().ok_or("缺少输出目录")?).map_err(|e| e.to_string())?;
    staging
        .write_all(data)
        .and_then(|_| staging.flush())
        .map_err(|e| e.to_string())?;
    if fs::read(staging.path()).map_err(|e| e.to_string())? != data {
        return Err("发布副本与核验结果不一致".into());
    }
    staging
        .persist_noclobber(target)
        .map_err(|e| e.to_string())?;
    Ok(())
}
fn ladder(
    a: &Value,
    program: &[Instruction],
    cpu: &str,
    compile: bool,
    expected_template: Option<&str>,
    report: &mut Value,
) -> Result<Value> {
    let started = Instant::now();
    if compile {
        *report = json!({"stage":"preflight","compileStatus":"not_run","checkStatus":"not_run","saveStatus":"not_run","reopenStatus":"not_run"});
    }
    let cpu = cpu.trim().to_ascii_uppercase();
    let group = gx_author::native_ladder_group(&cpu).ok_or("不支持的原生工程类型")?;
    let target = new_target(arg(a, "path")?)?;
    let scratch = TempDir::new().map_err(|e| e.to_string())?;
    let dir = scratch.path();
    let reference = arg(a, "template_path")?;
    let original = if reference.is_empty() {
        ladder_template(&cpu)?.to_vec()
    } else {
        fs::read(reference).map_err(|e| e.to_string())?
    };
    if expected_template.is_some_and(|hash| gxw_reader::project::sha(&original) != hash) {
        return Err("原工程在预览核对后发生变化，请重新预览".into());
    }
    let template = dir.join("template.gxw");
    let annotated = project::with_comments(original.clone(), &a["device_comments"])?;
    fs::write(&template, &annotated).map_err(|e| e.to_string())?;
    let input = dir.join("input.gxw");
    let name = project::candidate(&template, &input, program, &cpu, arg(a, "block")?)?;
    let input_bytes = fs::read(&input).map_err(|e| e.to_string())?;
    let mut result = json!({"ok":true,"path":target,"block":name,"cpu":cpu,"projectCpu":group,"instructions":program.len(),"sourceReadback":true,"requiresCompile":!compile,"computerUseCalls":0});
    let data = if compile {
        let installed = runtime::installation(arg(a, "installation_root")?)?;
        let encoding = project::verify_single(&input)?;
        report["stage"] = "compile".into();
        let saved = dir.join("output.gxw");
        let editor = backend::use_editor(&installed)?;
        if editor {
            if group != "FX3U/FX3UC" {
                return Err(
                    "新增机型的原生编译需要匹配已核验的 GX Works2 1.620.0.1 直接编译组件".into(),
                );
            }
            project::verify_editor_access(&input)?;
            backend::compile(&installed, &input, &saved, false, false, report)?;
        } else {
            report["backend"] = json!("direct-dll");
            let built = runtime::ladder_call(&installed, dir, "compile")?;
            if let Some(rec) = built.as_object() {
                for (k, v) in rec {
                    if k != "ok" && k != "error" {
                        report[k] = v.clone();
                    }
                }
            }
            diagnostics::annotate(report, program, &encoding);
            if built["ok"] != true {
                return Err(built["error"].as_str().unwrap_or("原生编译失败").to_owned());
            }
            if built["compileStatus"] != "accepted"
                || built["checkStatus"] != "accepted"
                || built["saveStatus"] != "saved"
            {
                return Err("原生编译、检查或保存回执不完整".into());
            }
        }
        report["stage"] = "readback".into();
        let saved_bytes = fs::read(&saved).map_err(|e| e.to_string())?;
        let (hdb, changed) = project::verify_saved_mode(&input, &saved, editor)?;
        if editor {
            report["compileStatus"] = json!("accepted");
        } else {
            report["stage"] = "reopen".into();
            report["reopenStatus"] = "failed".into();
            let reopened = runtime::reopen(&installed, dir, &saved_bytes, &hdb)?;
            report["reopenTimingsMs"] = reopened["timingsMs"].clone();
            runtime::reopen_evidence(report, &reopened);
            if let Some(warning) = reopened.get("cleanupError") {
                report["reopenCleanupError"] = warning.clone();
            }
        }
        if fs::read(&input).map_err(|e| e.to_string())? != input_bytes
            || fs::read(&saved).map_err(|e| e.to_string())? != saved_bytes
        {
            return Err("验收期间候选或保存结果发生变化".into());
        }
        report["stage"] = "publish".into();
        report["reopenStatus"] = "verified".into();
        result["method"] = "native-gxw-ladder".into();
        result["compileBackend"] = report["backend"].clone();
        result["isolatedDesktop"] = json!(editor);
        result["changedStreams"] = json!(changed);
        result["compiledReadback"] = true.into();
        result["nativeProcessCount"] = json!(2 + runtime::retries(report));
        result["unrecognizedStreamsPreserved"] = true.into();
        result["sha256"] = gxw_reader::project::sha(&saved_bytes).into();
        saved_bytes
    } else {
        result["otherStreamsPreserved"] = true.into();
        result["method"] = "direct-gxw-source".into();
        input_bytes
    };
    if !reference.is_empty() && fs::read(reference).map_err(|e| e.to_string())? != original {
        return Err("验收期间模板发生改变".into());
    }
    if !a["device_comments"].is_null() {
        let mut read = gxw_reader::project::Project::from_bytes("verify.gxw", data.clone())?;
        let comments = gxw_reader::qcd::read(&mut read)?;
        if comments.len() != a["device_comments"].as_object().unwrap().len() {
            return Err("软元件注释读回数量不符".into());
        }
        result["deviceComments"] =
            json!({"stream":"COMMENT.qcd","count":comments.len(),"readback":true});
        comment_scope(&mut result, &a["device_comments"]);
    }
    publish(&target, &data)?;
    let duration = started.elapsed().as_secs_f64() * 1000.0;
    result["writeMs"] = duration.into();
    if compile {
        report["stage"] = "complete".into();
        report["totalMs"] = duration.into();
        result["nativeProjectCompile"] = report.clone();
    }
    Ok(result)
}
fn comment_scope(result: &mut Value, comments: &Value) {
    if comments.as_object().is_some_and(|map| {
        map.keys()
            .any(|k| k.trim().to_ascii_uppercase().starts_with(['V', 'Z']))
    }) {
        result["deviceCommentNotice"]=json!("Z/V 变址寄存器可在 MCP 读回，但本机 GX Works2 1.620 注释表不接受其独立地址查询。请在 D 等基址上另附索引用途。");
    }
}
fn build_ladder(args: &Value, report: &mut Value) -> Result<Value> {
    let dry_run = args["dry_run"] == true;
    if !dry_run && args["confirm"] != true {
        return Err("生成新的 .gxw 文件需要 confirm=true".into());
    }
    let cpu = arg(args, "cpu")?.trim().to_ascii_uppercase();
    let rungs = match args.get("rungs") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_array().ok_or("rungs 必须为列表")?.as_slice()),
    };
    let (instructions, validation) =
        gx_author::validate_ladder_input(arg(args, "il")?, rungs, &cpu)?;
    if validation["ok"] != true {
        return Ok(
            json!({"ok":false,"stage":"validate","error":"梯形图校验失败","validation":validation}),
        );
    }
    if !dry_run {
        if arg(args, "path")?.is_empty() {
            return Err("生成工程时必须指定新的 path".into());
        }
        let native = match args.get("compile_native") {
            None => true,
            Some(v) => v.as_bool().ok_or("compile_native 必须为布尔值")?,
        };
        let mut result = ladder(args, &instructions, &cpu, native, None, report)?;
        if !native {
            result["nativeProcessCount"] = json!(0);
            result["compiledReadback"] = json!(false);
            result["runnable"] = json!(false);
            result["stage"] = json!("source_only");
            result["next"] = json!("请在目标 GX Works2 中转换、检查并重新保存，未核验编译结果。");
        }
        return Ok(result);
    }
    let reference = arg(args, "template_path")?;
    let template = if reference.is_empty() {
        ladder_template(&cpu)?.to_vec()
    } else {
        fs::read(reference).map_err(|e| format!("读取梯形图模板失败：{e}"))?
    };
    let template = project::with_comments(template, &args["device_comments"])?;
    project::ladder_preflight(reference, template, &instructions, &cpu)?;
    let start = args["start"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0);
    let limit = args["limit"]
        .as_u64()
        .filter(|n| (1..=100).contains(n))
        .unwrap_or(24) as usize;
    let mut preview = gx_author::ladder_preview(&instructions, start, limit)?;
    preview["ok"] = true.into();
    preview["mode"] = "ladder_preview".into();
    preview["projectCpu"] = json!(gx_author::native_ladder_group(&cpu));
    preview["cpu"] = cpu.into();
    preview["validation"] = validation;
    preview["nativeSourceVerified"] = true.into();
    preview["requiresCompile"] = true.into();
    if !args["device_comments"].is_null() {
        preview["deviceComments"] = args["device_comments"].clone();
        comment_scope(&mut preview, &args["device_comments"]);
    }
    Ok(preview)
}

fn run(tool: &str, a: &Value, report: &mut Value) -> Result<Value> {
    match tool {
        "gx_gxw_capabilities" => return review::capabilities(a),
        "gx_gxw_patch_preview" => return review::preview(a),
        "gx_sfc_preview" => return sfc::preview(a),
        "gx_build_ladder" => return build_ladder(a, report),
        _ => {}
    }
    if a["confirm"] != true {
        return Err("生成新的 .gxw 文件需要 confirm=true".into());
    }
    if tool == "gx_gxw_patch_save" {
        return review::save(a, report);
    }
    if tool == "gx_sfc_write" {
        return sfc::write(a, report);
    }
    let home = env::var_os("GXWORKS2_MCP_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".gxworks2-mcp")))
        .ok_or("未配置 MCP 工作区")?;
    let ws = Workspace::new(home);
    let name = arg(a, "name")?;
    let project = ws.project(name)?;
    let _guard = ws.lock(name)?;
    let (cpu, instructions) = workspace::read_program(&project)?;
    let result = gx_author::checked_ladder(
        &instructions
            .iter()
            .map(|i| i.body())
            .collect::<Vec<_>>()
            .join("\n"),
        None,
        &cpu,
    )?;
    if result.len() != instructions.len() {
        return Err("工作区程序校验不一致".into());
    }
    ladder(
        a,
        &instructions,
        &cpu,
        a["compile_native"] == true,
        None,
        report,
    )
}
pub fn call(tool: &str, args: &Value) -> Option<Result<Value>> {
    if !TOOLS.contains(&tool) {
        return None;
    }
    let mut report = Value::Null;
    let start = Instant::now();
    let result = run(tool, args, &mut report).unwrap_or_else(|error| {
        let mut response = json!({"ok":false,"error":error});
        if report.is_object() {
            report["totalMs"] = (start.elapsed().as_secs_f64() * 1000.0).into();
            response["nativeProjectCompile"] = report;
        }
        response
    });
    Some(Ok(result))
}
