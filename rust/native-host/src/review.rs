use crate::{
    arg, fingerprints::GX_WORKS2_VERSION as GX_VERSION, ladder, project, sfc, token, Result,
};
use gx_author::{parse_il, validate_instructions, Instruction, InstructionIndex};
use gxw_reader::{
    program_capabilities,
    project::{sha, Project, ST_CPUS},
    tokens,
};
use serde_json::{json, Value};
use std::{fs, path::Path};

const PREVIEW_TOOL: &str = "gx_gxw_patch_preview";
const SAVE_TOOL: &str = "gx_gxw_patch_save";

fn source_path(path: &str) -> Result<String> {
    let path = Path::new(path);
    if !path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("gxw"))
    {
        return Err("请选择已有的 .gxw 文件".into());
    }
    fs::canonicalize(path)
        .map_err(|err| format!("{}: {err}", path.display()))?
        .into_os_string()
        .into_string()
        .map_err(|_| "工程路径编码无效".into())
}

fn reviewed(
    project: &Project,
    index: &InstructionIndex<'_>,
    operations: &Value,
) -> Result<(Vec<Instruction>, Value)> {
    let mut edit = index.apply(operations)?;
    for change in &mut edit.changes {
        let added = change["added"].as_str().unwrap_or_default();
        if added.lines().any(|line| {
            ["#", "//", "(*", ";"]
                .iter()
                .any(|prefix| line.trim_start().starts_with(prefix))
        }) {
            return Err("原生梯形图补丁的注释需附在指令行末".into());
        }
        change.as_object_mut().unwrap().remove("addedIds");
    }
    let program = parse_il(&edit.il)?;
    let validation = validate_instructions(&program, &project.cpu);
    if validation["ok"] != true {
        return Err(format!("补丁后程序校验失败：{validation}"));
    }
    let encoded = token::encode_ladder(&program, &project.encoding, &project.cpu)?;
    let decoded = tokens::decode_tokens(&encoded, &project.cpu, &project.encoding);
    let roundtrip = parse_il(
        decoded["il"]
            .as_str()
            .ok_or("补丁后的 MAIN 源码不能完整读回")?,
    )?;
    if decoded["decoded"] != true
        || decoded["coverage"] != 1.0
        || program
            .iter()
            .map(|i| (token::semantic_body(i), &i.note))
            .ne(roundtrip.iter().map(|i| (token::semantic_body(i), &i.note)))
    {
        return Err("补丁后的指令或注释不能完整读回".into());
    }
    let review = json!([
        "gxw-reviewed-patch-v1",
        project.path,
        project.fingerprint,
        operations,
        edit.il
    ]);
    let id = sha(review.to_string().as_bytes());
    Ok((
        program,
        json!({"ok":true,"sourcePath":project.path,"cpu":project.cpu,
        "sourceSha256":project.fingerprint,"previewId":id,"changes":edit.changes,"validation":validation}),
    ))
}

pub(crate) fn preview(args: &Value) -> Result<Value> {
    let path = source_path(arg(args, "path")?)?;
    let mut source = Project::open(&path)?;
    if args
        .get("source_sha256")
        .is_some_and(|expected| *expected != source.fingerprint)
    {
        return Ok(json!({"ok":false,"code":"stale_source",
            "error":"原工程已变化，请重新读取和预览","nativeProcessCount":0}));
    }
    let il = project::reviewable_ladder(&mut source)?;
    let index = InstructionIndex::new(il.as_bytes(), &source.fingerprint)?;
    if !args["operations"].is_null() {
        return reviewed(&source, &index, &args["operations"]).map(|(_, review)| review);
    }
    let mut page = index.page(args)?;
    page["ok"] = true.into();
    page["sourcePath"] = json!(source.path);
    page["sourceSha256"] = json!(source.fingerprint);
    page["cpu"] = json!(source.cpu);
    Ok(page)
}

pub(crate) fn save(args: &Value, report: &mut Value) -> Result<Value> {
    let path = source_path(arg(args, "path")?)?;
    let expected = arg(args, "source_sha256")?;
    let preview_id = arg(args, "preview_id")?;
    for (field, value) in [("source_sha256", expected), ("preview_id", preview_id)] {
        if value.trim().is_empty() {
            return Ok(
                json!({"ok":false,"code":"missing_argument","field":field,"error":format!("补丁另存必须提供 {field}，请先预览"),"nativeProcessCount":0}),
            );
        }
    }
    let raw = fs::read(&path).map_err(|err| format!("{path}: {err}"))?;
    if sha(&raw) != expected {
        return Ok(
            json!({"ok":false,"code":"stale_source","error":"原工程已变化，请重新读取和预览"}),
        );
    }
    let mut source = Project::from_bytes(&path, raw)?;
    let il = project::reviewable_ladder(&mut source)?;
    let index = InstructionIndex::new(il.as_bytes(), &source.fingerprint)?;
    let (program, review) = reviewed(&source, &index, &args["operations"])?;
    if review["previewId"] != preview_id {
        return Ok(
            json!({"ok":false,"code":"stale_preview","error":"补丁与已审阅预览不同，请重新预览"}),
        );
    }
    let options = json!({"path":arg(args,"output_path")?,"template_path":path,
        "block":"MAIN.Program.pou","installation_root":arg(args,"installation_root")?});
    let mut result = ladder(
        &options,
        &program,
        &source.cpu,
        true,
        Some(expected),
        report,
    )?;
    for key in ["sourcePath", "sourceSha256", "previewId", "changes"] {
        result[key] = review[key].clone();
    }
    Ok(result)
}

pub(crate) fn capabilities(args: &Value) -> Result<Value> {
    let path = arg(args, "path")?;
    let check_native_sfc = args["native_sfc_preflight"] == true;
    if path.is_empty() {
        if check_native_sfc {
            return Err("原生 SFC 模板预检需要提供实际 .gxw 文件路径".into());
        }
        return Ok(
            json!({"ok":true,"readOnly":true,"editorTestFamilies":["1.615","1.620","1.635"],"editorCandidatePattern":"1.xxx","offlineLadderSourceCopy":{"tool":"gx_build_ladder","compile_native":false,"requiresCompile":true},"inventoryTool":"gx_gxw_inventory","profiles":[
                {"format":"simple-ladder","cpus":["FX3U/FX3UC"],"readTool":"gx_gxw_open",
                    "previewTool":PREVIEW_TOOL,"saveTool":SAVE_TOOL,"requiresSingleMain":true,"supportsStlRet":true,"deviceComments":"empty COMMENT.qcd","directDllVersion":GX_VERSION,"editorRequiresSelfTest":true},
                {"format":"simple-ladder","cpus":["FX2N/FX2NC","FX3G"],"acceptedCpuNames":["FX2N","FX2NC","FX3G","FX3GC","FX3GA","FX3GE"],"projectCpuByGroup":{"FX2N/FX2NC":["FX2N","FX2NC"],"FX3G":["FX3G","FX3GC","FX3GA","FX3GE"]},"xyRadix":8,"simulator":"fx","instructionScope":"basic logic, MOV, INC, T0..199, C0..199","requiresSingleMain":true,"buildTool":"gx_build_ladder","previewTool":PREVIEW_TOOL,"saveTool":SAVE_TOOL,"directDllVersion":GX_VERSION},
                {"format":"simple-ladder","cpus":["Q03UDV","Q04UDV","Q06UDV","Q13UDV","Q26UDV"],"xyRadix":16,"simulator":"q-simulator2","deviceAccess":true,"virtualWrites":["X","M","D"],"simulatorInputsRequirePid":true,"recording":true,"automaticRetest":true,"instructionScope":"basic logic, MOV, SM400 contacts, INC D","requiresSingleMain":true,"buildTool":"gx_build_ladder","previewTool":PREVIEW_TOOL,"saveTool":SAVE_TOOL,"directDllVersion":GX_VERSION},
                {"format":"native-sfc-graph","cpus":["FX3U/FX3UC"],"readTool":"gx_sfc_read",
                    "generateNewTool":"gx_sfc_write","requiresCompatibleTemplate":true,"directDllVersion":GX_VERSION,"editorRequiresSelfTest":true},
                {"format":"structured-text","cpus":ST_CPUS,"readTool":"gx_gxw_st_read","compareTool":"gx_gxw_st_compare"}
            ]}),
        );
    }
    let path = source_path(path)?;
    let mut source = Project::open(&path)?;
    let mut rows = program_capabilities(&mut source);
    for row in &mut rows {
        if row["name"] == "MAIN.Program.pou" && row["format"] == "simple-ladder" {
            match project::reviewable_ladder(&mut source) {
                Ok(_) => {
                    row["previewTool"] = PREVIEW_TOOL.into();
                    row["save"] = json!({"tool":SAVE_TOOL,"directDllVersion":GX_VERSION,"isolatedEditorSupported":source.cpu=="FX3U/FX3UC","editorRequiresSelfTest":source.cpu=="FX3U/FX3UC",
                        "requiresReview":true,"newFile":true});
                }
                Err(reason) => row["previewReason"] = reason.into(),
            }
        }
    }
    let mut result = json!({"ok":true,"readOnly":true,"path":source.path,"cpu":source.cpu,
        "sourceSha256":source.fingerprint,"programs":rows});
    if check_native_sfc {
        let (template, _) = sfc::inspect_template(&mut source);
        let runtime = crate::installation_report(arg(args, "installation_root")?);
        let existing = sfc::edit_preflight(&mut source);
        let editor = runtime["compileBackend"] == "isolated-editor";
        let template_allowed = !editor
            || project::stream(&mut source.outer, "Project.gd2").is_ok_and(|v| v.is_empty());
        let available = runtime["compileBackend"] != "unavailable" && template_allowed;
        let can_edit = existing["ready"] == true && available;
        let can_generate = template["ready"] == true
            && available
            && (!editor
                || gxw_reader::sfc::task_order(&mut source)
                    .is_ok_and(|order| order == ["Block.Program.pou", "Block1.Program.pou"]));
        result["nativeSfcPreflight"] = json!({"compileBackend":runtime["compileBackend"],"editorTemplateAllowed":template_allowed,
            "offlineEditPreview":existing["ready"],"editorTestEligible":runtime["editorTestEligible"],"ready":can_edit || can_generate,"canEdit":can_edit,"canGenerate":can_generate,"existing":existing,
            "template":template,"runtime":runtime,"nativeProcessCount":0,"computerUseCalls":0});
    }
    Ok(result)
}
