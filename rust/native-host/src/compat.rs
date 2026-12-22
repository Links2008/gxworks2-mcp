//! Portable compatibility checks on fixed regression files only. Never loads a foreign compiler ABI.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]
use gxw_reader::{
    project::{sha, word, Project},
    sfc, tokens,
};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
type Res<T> = Result<T, &'static str>;
#[cfg(windows)]
use crate::editor;

// Only the four published, synthetic FX3U fixtures are accepted. No user file argument.
const SAMPLES: [&[u8]; 4] = [
    include_bytes!("../../compat/samples/L.gxw"),
    include_bytes!("../../compat/samples/S2.gxw"),
    include_bytes!("../../compat/samples/S6.gxw"),
    include_bytes!("../../compat/samples/S6B.gxw"),
];
const CASES: [(&str, &str); 4] = [
    (
        "L",
        "145a12ac7d8b38d6fafe35504dfbca9c4ab019ff254f489e018511f973e3ab78",
    ),
    (
        "S2",
        "fa04d0b4061b171a8e8b2003508c27ed25adeb82015d62de0c036cb8149346fa",
    ),
    (
        "S6",
        "0ee9805faf2d623be678c28436db7daf3d78fbdbd772f6a528430581dbe77f29",
    ),
    (
        "S6B",
        "7e0bc2d06c77c42ee79af50f4e1535329de6b7e76ab263aa5fbd9aeb9eedb6b0",
    ),
];
fn stream(p: &mut Project, key: &str) -> Res<Vec<u8>> {
    let entries: Vec<_> = p
        .entries
        .iter()
        .filter(|e| !e.scrap && e.name == key)
        .cloned()
        .collect();
    if entries.len() != 1 {
        return Err("unexpected_registration");
    }
    p.payload(&entries[0]).map_err(|_| "unreadable_stream")
}
// Test-only source transplant. Both complete fixtures are hash-pinned, have no project seal,
// and were made in the same offline project. Never publish the temporary source candidate.
fn stage_chart(path: &Path, baseline: &[u8]) -> Res<String> {
    let raw = SAMPLES[2].to_vec();
    if sha(&raw) != CASES[2].1 || sha(&fs::read(path).map_err(|_| "reference_file")?) != CASES[3].1
    {
        return Err("fixture_hash_mismatch");
    }
    let mut base = Project::from_bytes("S6.gxw", raw).map_err(|_| "baseline")?;
    let mut changed = Project::open(path.to_str().ok_or("path")?).map_err(|_| "changed")?;
    let id = "57";
    let name = "Block5.Program.pou";
    for p in [&mut base, &mut changed] {
        if p.outer
            .open_stream("Project.gd2")
            .map_err(|_| "unknown_container")?
            .len()
            != 0
            || !p
                .entries
                .iter()
                .any(|e| !e.scrap && e.id == id && e.name == name)
        {
            return Err("layout");
        }
    }
    // Preserve the pinned, unsealed fixture container. Only import the
    // verified local program stream, never any other project metadata.
    let id_res = base
        .entries
        .iter()
        .find(|e| !e.scrap && e.name == "MAIN.res")
        .ok_or("no_resource")?
        .id
        .clone();
    let mut block = stream(&mut changed, name)?;
    let flag = tokens::payload_offset(&block)
        .map_err(|_| "source_flag_unknown")?
        .checked_sub(4)
        .ok_or("source_flag_unknown")?;
    if block.get(flag..flag + 4) != Some(&[1, 0, 0, 0]) {
        return Err("source_flag_unknown");
    }
    block[flag] = 0;
    let mut history =
        crate::project::stream(&mut base.outer, "history.xml").map_err(|_| "history")?;
    for (key, data) in [(id_res.as_str(), baseline), (id, block.as_slice())] {
        let old = crate::project::stream(&mut base.inner, key).map_err(|_| "fixture_stream")?;
        if old != data {
            history = crate::project::history(&history, key, &old, data)
                .map_err(|_| "fixture_history")?;
            crate::project::replace(&mut base.inner, key, data).map_err(|_| "fixture_replace")?;
        }
    }
    let inner = base.inner.into_inner().into_inner();
    crate::project::replace(&mut base.outer, "_hdb", &inner).map_err(|_| "output")?;
    crate::project::replace(&mut base.outer, "history.xml", &history).map_err(|_| "history")?;
    fs::write(path, base.outer.into_inner().into_inner()).map_err(|_| "output")?;
    Ok(inspect(path, "S6")?.1)
}
fn inspect(file: &Path, case: &str) -> Res<(Value, String)> {
    let mut p =
        Project::open(file.to_str().ok_or("path_encoding")?).map_err(|_| "gxw_container")?;
    if p.cpu != "FX3U/FX3UC" {
        return Err("cpu_mismatch");
    }
    let main = stream(&mut p, "MAIN.res")?;
    let offset = tokens::payload_offset(&main).map_err(|_| "resource_header")?;
    let size = word(&main, offset).map_err(|_| "resource_length")?;
    let bytes = main
        .get(offset + 4..)
        .and_then(|r| r.get(..size))
        .filter(|s| !s.is_empty())
        .ok_or("empty_resource")?;
    let source = if case == "L" {
        let raw = stream(&mut p, "MAIN.Program.pou")?;
        let il = tokens::pou(&raw, &p.cpu, &p.encoding);
        if il["decoded"] != true {
            return Err("ladder_decode");
        }
        il["il"].clone()
    } else {
        let names = sfc::task_order(&mut p).map_err(|_| "task_order")?;
        if names.len() != if case == "S2" { 2 } else { 6 } {
            return Err("block_count");
        }
        let mut blocks = vec![];
        for name in names {
            let b = sfc::block_with_encoding(&stream(&mut p, &name)?, &p.encoding)
                .map_err(|_| "sfc_decode")?;
            if b["topologyVerified"] != true || b["sourceReadback"] == false {
                return Err("sfc_unverified");
            }
            blocks.push(json!([name, b]));
        }
        json!(blocks)
    };
    Ok((source, sha(bytes)))
}
struct LocalS6 {
    res: Vec<u8>,
    digest: String,
    blocks: std::collections::BTreeMap<String, Vec<u8>>,
}
fn resource(file: &Path) -> Res<Vec<u8>> {
    let mut p =
        Project::open(file.to_str().ok_or("path_encoding")?).map_err(|_| "gxw_container")?;
    stream(&mut p, "MAIN.res")
}
fn blocks(file: &Path, log: &mut Value) -> Res<std::collections::BTreeMap<String, Vec<u8>>> {
    let mut p =
        Project::open(file.to_str().ok_or("path_encoding")?).map_err(|_| "gxw_container")?;
    let mut location = None;
    crate::sfc::compiled_blocks_traced(&mut p, &mut location).map_err(|_| {
        log["blockDiagnostic"] = json!(location);
        "compiled_block_mismatch"
    })
}
// Capture only the fixed, understood prefix. Offset 42 is the project code
// page; bytes beyond that field may contain unrelated application metadata.
fn project_prefix(bytes: &[u8]) -> Option<&[u8]> {
    let mut pos = 0;
    for _ in 0..3 {
        gxw_reader::project::text_field(bytes, &mut pos, Some(8192)).ok()?;
    }
    bytes.get(pos..pos + 46)
}
fn project_diff(a: &[u8], b: &[u8]) -> Value {
    let (Some(left), Some(right)) = (project_prefix(a), project_prefix(b)) else {
        return json!({"readable":false});
    };
    let changes: Vec<_> = left
        .iter()
        .zip(right)
        .enumerate()
        .filter_map(|(i, (x, y))| {
            (x != y).then(|| json!({"offset":i,"from":format!("{x:02X}"),"to":format!("{y:02X}")}))
        })
        .collect();
    json!({"readable":true,"bytes":46,"changes":changes})
}
fn fixture_diagnostics(before: &Path, after: &Path, sfc: bool, log: &mut Value) {
    if sfc {
        let _ = blocks(after, log);
    }
    let open = |path: &Path| Project::open(path.to_str()?).ok();
    let (Some(mut a), Some(mut b)) = (open(before), open(after)) else {
        return;
    };
    let project = |p: &mut Project| {
        let e = p
            .entries
            .iter()
            .find(|e| !e.scrap && e.name.ends_with(".prj"))?
            .clone();
        p.payload(&e).ok()
    };
    if let (Some(x), Some(y)) = (project(&mut a), project(&mut b)) {
        log["projectHeaderDiff"] = project_diff(&x, &y);
    }
    let ids = |p: &mut Project| {
        p.inner
            .walk()
            .filter(|e| e.is_stream())
            .map(|e| e.path().to_owned())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let (left, right) = (ids(&mut a), ids(&mut b));
    log["streamCounts"] =
        json!({"added":right.difference(&left).count(),"removed":left.difference(&right).count()});
}
fn changed_block(
    before: &std::collections::BTreeMap<String, Vec<u8>>,
    after: &std::collections::BTreeMap<String, Vec<u8>>,
) -> Res<Vec<String>> {
    if before.len() != 6 || before.keys().ne(after.keys()) {
        return Err("block_set_changed");
    }
    let changed: Vec<_> = before
        .iter()
        .filter_map(|(k, v)| (v != &after[k]).then_some(k.clone()))
        .collect();
    if changed != ["Block5.Program.pou"] {
        return Err("expected_only_block5_change");
    }
    Ok(changed)
}
// Skip both variable-length strings (potential identifiers). Report only
// differences in the fixed 42-byte header, never program or comment bytes.
fn header_diff(before: &[u8], after: &[u8]) -> Value {
    let field = |v: &[u8]| {
        tokens::payload_offset(v)
            .ok()
            .and_then(|n| v.get(n - 42..n))
            .map(Vec::from)
    };
    let (Some(a), Some(b)) = (field(before), field(after)) else {
        return json!({"readable":false});
    };
    let changes: Vec<_> = a
        .iter()
        .zip(b.iter())
        .enumerate()
        .filter_map(|(i, (x, y))| {
            (x != y).then(|| json!({"offset":i,"from":format!("{x:02X}"),"to":format!("{y:02X}")}))
        })
        .collect();
    json!({"readable":true,"bytes":42,"changes":changes})
}
#[cfg(windows)]
fn one(
    root: &Path,
    case: &str,
    digest: &str,
    run: bool,
    log: &mut Value,
    local: &mut Option<LocalS6>,
) -> Res<()> {
    let sfc = case != "L";
    let bytes = SAMPLES[CASES
        .iter()
        .position(|(name, _)| *name == case)
        .ok_or("unknown_fixture")?];
    if sha(bytes) != digest {
        return Err("fixture_hash_mismatch");
    }
    let tmp = tempfile::Builder::new()
        .prefix("gxq")
        .tempdir()
        .map_err(|_| "temp_directory")?;
    let input = tmp.path().join(format!("{case}.gxw"));
    fs::write(&input, &bytes).map_err(|_| "copy_failed")?;
    let (before, original_hash) = inspect(&input, case)?;
    log["readVerified"] = json!(true);
    if sfc {
        let target = if case == "S2" {
            "Block.Program.pou"
        } else {
            "Block5.Program.pou"
        };
        let req = json!({"template_path":input,"transition_edit":{"block":target,"transition_number":0,"when":"M130"}});
        let draft = crate::preview_sfc_write(&req).map_err(|_| "sfc_preview")?;
        if draft["afterIl"] != "LD M130" || draft["nativeProcessCount"] != 0 {
            return Err("preview_not_verified");
        }
        log["offlineEditPreview"] = json!(true);
    }
    if !run {
        return Ok(());
    }
    if !sfc {
        // Ensure MAIN.res must really be regenerated. Source-only output stays private.
        let changed = tmp.path().join("Ltest.gxw");
        let r = crate::call(
            "gx_build_ladder",
            &json!({"cpu":"FX3U","path":changed,"template_path":input,
       "il":"LD M100\nOUT M211\nLD M120\nOUT M201\nEND","confirm":true,"compile_native":false}),
        )
        .ok_or("source_tool")?
        .map_err(|_| "source_generation")?;
        if r["ok"] != true || r["requiresCompile"] != true {
            return Err("source_generation");
        }
        let (expected, previous) = inspect(&changed, case)?;
        if expected == before || previous != original_hash {
            return Err("source_control_invalid");
        }
        log["offlineSourceEdit"] = json!(true);
        fs::copy(&changed, &input).map_err(|_| "stage_failure")?;
    }
    if case == "S6B" {
        let base = local.as_ref().ok_or("local_s6_required")?;
        let old = stage_chart(&input, &base.res)?;
        log["baselineSha256"] = json!(base.digest);
        if old != base.digest || inspect(&input, case)?.0 != before {
            return Err("sfc_source_control_invalid");
        }
        log["offlineSourceEdit"] = json!(true);
    }
    let (expect, _) = inspect(&input, case)?;
    let candidate = input;
    let stage = tmp.path().join("editor");
    fs::create_dir(&stage).map_err(|_| "stage_failure")?;
    let input = crate::editor_fixture_path(&stage, &candidate).map_err(|_| "fixture_name")?;
    fs::copy(&candidate, &input).map_err(|_| "stage_failure")?;
    // No document supplied by the caller can reach the editor.
    let desktop = editor::Desktop::new(false)?;
    log["first"] = json!({});
    let initial_pass = desktop.pass(
        root,
        &input,
        sfc,
        true,
        sfc && case != "S6B",
        &mut log["first"],
    );
    if let (Ok(prior), Ok(now)) = (resource(&candidate), resource(&input)) {
        log["resourceHeaderDiff"] = header_diff(&prior, &now);
    }
    initial_pass?;
    match crate::verify_editor_fixture(&candidate, &input, sfc) {
        Ok(changes) => {
            log["changedStreams"] = json!(changes);
            log["productionReadback"] = json!(true);
        }
        Err(reason) => {
            fixture_diagnostics(&candidate, &input, sfc, log);
            log["productionReadback"] = json!(false);
            log["verificationError"] = json!(reason);
            return Err("production_readback_failed");
        }
    }
    let (after, output) = inspect(&input, case)?;
    if expect != after {
        return Err("source_or_topology_changed");
    }
    log["sourceReadback"] = json!(true);
    log["actualResourceSha256"] = json!(output);
    if sfc {
        let actual = blocks(&input, log)?;
        log["blockHashes"] = json!(actual
            .iter()
            .map(|(k, v)| (k, sha(v)))
            .collect::<std::collections::BTreeMap<_, _>>());
        if case == "S6B" {
            let base = local.as_ref().ok_or("local_s6_required")?;
            log["changedCompiledBlocks"] = json!(changed_block(&base.blocks, &actual)?);
            log["compileProof"] = json!("local_block5_only");
        } else {
            // A fresh editor process rebuilds the saved copy. Ignore only
            // container metadata, never the actual local program bytes.
            let repeat_dir = tmp.path().join("repeat");
            fs::create_dir(&repeat_dir).map_err(|_| "repeat_dir")?;
            let again = repeat_dir.join(input.file_name().ok_or("fixture_name")?);
            fs::copy(&input, &again).map_err(|_| "repeat_stage")?;
            log["repeat"] = json!({});
            desktop.pass(root, &again, true, true, true, &mut log["repeat"])?;
            crate::verify_editor_fixture(&input, &again, true).map_err(|e| {
                fixture_diagnostics(&input, &again, true, log);
                log["verificationError"] = json!(e);
                "repeat_verification_failed"
            })?;
            let (reread, second_hash) = inspect(&again, case)?;
            log["repeatResourceSha256"] = json!(second_hash);
            if reread != expect || second_hash != output || blocks(&again, log)? != actual {
                return Err("local_compile_not_idempotent");
            }
            log["idempotent"] = json!(true);
            log["compileProof"] = json!("local_idempotent");
        }
    } else {
        let mut p = Project::open(input.to_str().unwrap()).map_err(|_| "ladder_readback")?;
        let main = stream(&mut p, "MAIN.res")?;
        let il = tokens::main_res(&main, &p.cpu, &p.encoding);
        if output == original_hash || il["decoded"] != true || il["il"] != expect {
            return Err("ladder_build_not_proven");
        }
        log["compileProof"] = json!("modified_ladder_compiled");
    }
    let saved = fs::read(&input).map_err(|_| "read_after_save")?;
    let second = tmp.path().join(format!("R{case}.gxw"));
    fs::write(&second, &saved).map_err(|_| "copy_saved")?;
    log["reopen"] = json!({});
    desktop.pass(root, &second, sfc, false, false, &mut log["reopen"])?;
    if fs::read(&second).map_err(|_| "reopen_read")? != saved {
        return Err("reopen_mutated_copy");
    }
    log["reopenVerified"] = json!(true);
    for stage in ["first", "repeat", "reopen"] {
        if !log[stage].is_null()
            && (log[stage]["checkNoErrors"] != true
                || log[stage]["warnings"].as_u64().unwrap_or(0) != 0
                || log[stage]["exitCode"] != 0)
        {
            return Err("nonzero_diagnostics");
        }
    }
    log["zeroWarnings"] = json!(true);
    if case == "S6" {
        *local = Some(LocalS6 {
            res: resource(&input)?,
            digest: output,
            blocks: blocks(&input, log)?,
        });
    }
    Ok(())
}
// Reports can be attached to public issues. Keep only recognized UI terms;
// never retain free-form paths, project names, environment values or edit text.
pub(crate) fn safe_text(value: &str) -> String {
    static TERMS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
        r"(?i)GX Works2|MELSOFT|28379|程序检查|兼容|转换|错误|警告|失败|版本|工程|安全|打开|保存|确认|确定|取消|拒绝|权限|不存在|无法|文件|程式檢查|錯誤|失敗|轉換|儲存|開啟|確定|プログラムチェック|エラー|変換|保存|終了|キャンセル|프로그램|저장|완료|오류|경고|실패|취소|\b(?:yes|no|ok|cancel|close|warning|error|failed|completed|save|security|version|check|project|conversion|denied|access|invalid|timeout|not|found|missing)\b"
    ).unwrap()
    });
    let terms = TERMS
        .find_iter(value)
        .take(36)
        .map(|m| m.as_str())
        .collect::<Vec<_>>();
    if terms.is_empty() && !value.is_empty() {
        "[redacted]".into()
    } else {
        terms.join(" ")
    }
}
fn scrub(v: &mut Value) {
    match v {
        Value::Object(map) => {
            for (k, x) in map {
                if matches!(
                    k.as_str(),
                    "checkFailure"
                        | "conversionFailure"
                        | "verificationError"
                        | "receiptError"
                        | "checkSummary"
                ) {
                    if let Some(raw) = x.as_str() {
                        *x = json!(safe_text(raw));
                    }
                } else {
                    scrub(x);
                }
            }
        }
        Value::Array(a) => {
            for x in a {
                scrub(x);
            }
        }
        _ => (),
    }
}
fn feedback_link(r: &Value) -> String {
    let version = r["environment"]["installations"][0]["editorVersion"]
        .as_str()
        .unwrap_or("unknown");
    let version = if version.len() <= 32 && version.bytes().all(|v| v.is_ascii_digit() || v == b'.')
    {
        version
    } else {
        "unknown"
    };
    let rows = r["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            format!(
                "{} {}",
                v["sample"].as_str().unwrap_or("?"),
                v["result"].as_str().unwrap_or("?")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let body=format!("GX Works2 {version}\ngxw2-compat-4\n{rows}\nReceipt saved: {}\nPlease review and attach the local JSON report.",r["summary"]["editorBackendVerified"]==true);
    let encoded: String = body.bytes().map(|b| format!("%{b:02X}")).collect();
    format!("https://github.com/Links2008/gxworks2-mcp/issues/new?title=GX%20Works2%20{version}%20Compatibility&body={encoded}")
}

fn finish_report(
    result: &mut Value,
    receipt: Option<Result<(), String>>,
    mut save: impl FnMut(&Value) -> std::io::Result<()>,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(status) = &receipt {
        result["summary"]["editorBackendVerified"] = json!(status.is_ok());
        if let Err(e) = status {
            result["receiptError"] = json!(e);
        }
    }
    result["feedbackUrl"] = json!(feedback_link(result));
    save(result)?;
    if let Some(Err(error)) = receipt {
        return Err(error.into());
    }
    Ok(())
}

#[test]
fn failed_receipt_still_persists_completed_report() {
    let mut report = json!({"summary":{"fullSuitePassed":true},"finished":true});
    let mut disk = Value::Null;
    let failure = finish_report(
        &mut report,
        Some(Err("receipt write denied".into())),
        |result| {
            disk = result.clone();
            Ok(())
        },
    );
    assert!(failure.is_err());
    assert_eq!(disk["finished"], true);
    assert_eq!(disk["summary"]["fullSuitePassed"], true);
    assert_eq!(disk["summary"]["editorBackendVerified"], false);
    assert_eq!(disk["receiptError"], "receipt write denied");
    assert!(disk["feedbackUrl"].is_string());
}
fn open_report(
    requested: Option<&Path>,
    exe_dir: &Path,
    name: &str,
) -> std::io::Result<(PathBuf, fs::File)> {
    let create = |dir: &Path| {
        let file = dir.join(name);
        fs::File::create_new(&file).map(|handle| (file, handle))
    };
    if let Some(dir) = requested {
        fs::create_dir_all(dir)?;
        return create(dir);
    }
    match create(exe_dir) {
        Err(e)
            if e.kind() == std::io::ErrorKind::PermissionDenied
                || e.kind() == std::io::ErrorKind::ReadOnlyFilesystem =>
        {
            create(&env::current_dir()?)
        }
        result => result,
    }
}

#[cfg(windows)]
pub fn run(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    let mut report_dir = None;
    let mut root = String::new();
    let mut offline = false;
    let mut only = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--root" => root = args.next().ok_or("--root needs a registered path")?,
            "--offline" => offline = true,
            "--report-dir" => {
                let dir = args
                    .next()
                    .filter(|s| !s.trim().is_empty() && !s.starts_with("--"))
                    .ok_or("--report-dir needs a directory")?;
                if report_dir.replace(PathBuf::from(dir)).is_some() {
                    return Err("duplicate --report-dir".into());
                }
            }
            "--case" => {
                let c = args.next().ok_or("--case L|S2|S6|S6B")?;
                if !CASES.iter().any(|(known, _)| *known == c) {
                    return Err("unknown case".into());
                }
                only = Some(c);
            }
            "--help" => {
                println!(
                    "gxworks2-mcp.exe compat-test [--offline] [--root DIR] [--report-dir DIR] [--case L|S2|S6|S6B]"
                );
                return Ok(());
            }
            _ => return Err("unknown argument".into()),
        }
    }
    let dir = env::current_exe()?.parent().unwrap().to_owned();
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let name = format!("GX-compat-{stamp}-{}.json", std::process::id());
    let (report, mut file) = open_report(report_dir.as_deref(), &dir, &name)?;
    let env = crate::installation_report(&root);
    let private = crate::portable_diagnostic(&root);
    let path = PathBuf::from(env["root"].as_str().unwrap_or(""));
    let can_run = env["editorTestEligible"] == true && !offline;
    let menus = can_run && env["menuVerified"] == true;
    let mut result = json!({"schema":4,"finished":false,"suite":"gxw2-compat-4","targetFamilies":["1.635","1.615"],"editorCandidatePattern":"1.[0-9]{2,4}","sourceVersion":"1.620.0.1","environment":private,"offlineOnly":offline,
    "menuVerified":menus,"cases":[],"directBridgeTested":false,"simulated":false,"physicalPLC":false,
    "mode":if offline{"offline"}else if !can_run{"editor_not_eligible"}else if !menus{"menu_unverified"}else{"isolated_editor"}});
    let mut save = |result: &Value| -> std::io::Result<()> {
        use std::io::{Seek, SeekFrom};
        let mut shareable = result.clone();
        scrub(&mut shareable);
        let data = serde_json::to_vec_pretty(&shareable)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&data)?;
        file.set_len(data.len() as u64)?;
        file.sync_all()
    };
    println!("GX Works2 跨版本测试 | 仅使用内置样本，请勿启动其他 GX Works2 窗口。");
    println!(
        "检测版本 {}   模式 {}",
        env["editorVersion"], result["mode"]
    );
    save(&result)?;
    let mut local = None;
    for (case, digest) in CASES {
        if only.as_ref().is_some_and(|target| case != target) {
            continue;
        }
        println!("正在测试 {case} ...");
        let started = Instant::now();
        let mut log = json!({"sample":case,"inputSha256":digest});
        if case == "S6B" && menus && only.is_some() {
            let mut prerequisite = json!({});
            let ok = one(&path, "S6", CASES[2].1, true, &mut prerequisite, &mut local);
            log["baselineResult"] = json!(ok.err().unwrap_or("verified"));
        }
        let response = one(&path, case, digest, menus, &mut log, &mut local);
        log["result"] = json!(match &response {
            Ok(_) if menus => "editor_roundtrip_pass",
            Ok(_) => "offline_pass",
            Err(e) => *e,
        });
        log["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
        println!("{case}  {}", log["result"]);
        result["cases"].as_array_mut().unwrap().push(log);
        result["feedbackUrl"] = json!(feedback_link(&result));
        save(&result)?;
        if matches!(response, Err("gx_in_use" | "simulator_in_use")) {
            result["busy"] = json!(true);
            break;
        }
    }
    let cases = result["cases"].as_array().unwrap();
    let passed = cases
        .iter()
        .filter(|v| v["result"] == "editor_roundtrip_pass")
        .count();
    let warnings = cases
        .iter()
        .filter(|v| {
            ["first", "repeat", "reopen"]
                .iter()
                .any(|stage| v[*stage]["exitWarning"] == 28379)
        })
        .count();
    let total = if only.is_some() { 1 } else { CASES.len() };
    result["summary"] = json!({"expected":total,"attempted":cases.len(),"editorPassed":passed,"casesWithExitWarning":warnings,
 "fullSuitePassed":passed==CASES.len(),"nativeBridgeAuthorizedByReport":false});
    result["finished"] = json!(true);
    let receipt = if passed == CASES.len() && menus && only.is_none() {
        let current = crate::installation_report(&root);
        Some(
            if current["editorFingerprint"] != env["editorFingerprint"]
                || current["root"] != env["root"]
            {
                Err("测试期间安装环境变化，请重测".to_string())
            } else {
                editor::record_success(&current, &result["cases"])
            },
        )
    } else {
        None
    };
    finish_report(&mut result, receipt, &mut save)?;
    if menus {
        println!("编辑器实测 {passed}/{total} 项通过，{warnings} 项出现退出提示。");
    } else {
        println!("本轮只执行离线检查，未启动编辑器。");
    }
    println!(
        "反馈入口 {}",
        result["feedbackUrl"].as_str().unwrap_or_default()
    );
    println!("已生成 {}，请只回传该 JSON 文件。", report.display());
    if passed == CASES.len() && menus && only.is_none() {
        maybe_print_first_star_prompt();
    }
    Ok(())
}

/// 首次四项自检完整通过时输出一次中英文自适应的 GitHub Star 友好提示，并通过本地标记文件防重复。
#[cfg(windows)]
fn maybe_print_first_star_prompt() {
    if env::var("GXWORKS2_DISABLE_STAR_PROMPT").as_deref() == Ok("1") {
        return;
    }
    let Some(local) = env::var_os("LOCALAPPDATA") else {
        return;
    };
    let dir = PathBuf::from(local).join("GXWorks2-MCP");
    let _ = fs::create_dir_all(&dir);
    let marker = dir.join(".star-prompted");
    if fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
        .is_err()
    {
        return;
    }
    let zh = match env::var("GXWORKS2_MCP_LANG").or_else(|_| env::var("LANG")) {
        Ok(val) if val.to_ascii_lowercase().starts_with("zh") => true,
        Ok(val) if !val.is_empty() && !val.to_ascii_lowercase().starts_with('c') => false,
        _ => {
            unsafe extern "system" {
                fn GetUserDefaultUILanguage() -> u16;
            }
            (unsafe { GetUserDefaultUILanguage() } & 0x03ff) == 0x04
        }
    };
    if zh {
        println!("\n✅ GX Works2 MCP 已成功安装并通过自检！");
        println!("如果这个开源项目对你有所帮助，欢迎给原作者点一颗 ⭐ Star，你的支持是我持续更新的动力！");
        println!("👉 前往 GitHub 支持作者: https://github.com/Links2008/gxworks2-mcp");
    } else {
        println!("\n✅ GX Works2 MCP has been installed and verified!");
        println!("If this open-source project helps you, please consider giving it a ⭐ Star on GitHub — your support keeps updates coming!");
        println!("👉 Support the author on GitHub: https://github.com/Links2008/gxworks2-mcp");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redaction_removes_private_data_and_preserves_ui_terms() {
        let mut v = json!({"first":{"conversionFailure":r"GX Works2 版本错误 C:\Users\Alice\Customer.gxw 10.1.1.20","checkFailure":"bob@unit.test エラー"},"receiptError":"access denied: E:/secret"});
        scrub(&mut v);
        let text = v.to_string();
        for x in ["Alice", "Customer", "10.1.1.20", "bob", "secret"] {
            assert!(!text.contains(x));
        }
        assert!(text.contains("版本") && text.contains("エラー"));
    }
    #[test]
    fn local_delta_requires_exclusive_block5() {
        let mut blocks = std::collections::BTreeMap::new();
        for i in 0..6 {
            blocks.insert(format!("Block{i}.Program.pou"), vec![i]);
        }
        let mut candidate = blocks.clone();
        assert!(changed_block(&blocks, &candidate).is_err());
        candidate.get_mut("Block5.Program.pou").unwrap().push(0);
        assert!(changed_block(&blocks, &candidate).is_ok());
        candidate.get_mut("Block0.Program.pou").unwrap().push(0);
        assert!(changed_block(&blocks, &candidate).is_err());
    }
    #[test]
    fn s6_accepts_equivalent_variable_width_and_rejects_semantic_drift() {
        let mut p = Project::from_bytes("S6.gxw", SAMPLES[2].to_vec()).unwrap();
        let original = crate::sfc::compiled_blocks(&mut p).unwrap();
        let mut raw = stream(&mut p, "MAIN.res").unwrap();
        let offset = tokens::payload_offset(&raw).unwrap();
        let len = word(&raw, offset).unwrap();
        let id = p
            .entries
            .iter()
            .find(|e| e.name == "MAIN.res" && !e.scrap)
            .unwrap()
            .id
            .clone();
        let pos = offset
            + 4
            + raw[offset + 4..offset + 4 + len]
                .windows(4)
                .position(|v| v == [4, 0x90, 100, 4])
                .unwrap();
        raw.splice(pos..pos + 4, [5, 0x90, 100, 0, 5]);
        raw[offset..offset + 4].copy_from_slice(&((len + 1) as u32).to_le_bytes());
        crate::project::replace(&mut p.inner, &id, &raw).unwrap();
        let local = crate::sfc::compiled_blocks(&mut p).unwrap();
        assert_ne!(original, local);
        assert!(changed_block(&original, &local).is_err());
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("S6B.gxw");
        std::fs::write(&target, SAMPLES[3]).unwrap();
        stage_chart(&target, &raw).unwrap();
        assert_eq!(resource(&target).unwrap(), raw);
        raw[pos + 2] += 1;
        crate::project::replace(&mut p.inner, &id, &raw).unwrap();
        assert!(crate::sfc::compiled_blocks(&mut p).is_err());
    }

    #[test]
    fn diagnostic_locations_and_metadata_redaction() {
        let tmp = tempfile::tempdir().unwrap();
        let prior = tmp.path().join("private.gxw");
        let altered = tmp.path().join("altered.gxw");
        fs::write(&prior, SAMPLES[1]).unwrap();
        for (index, location) in [(0, "header"), (10, "block:1"), (usize::MAX, "trailer")] {
            let mut p = Project::from_bytes("fixture.gxw", SAMPLES[1].to_vec()).unwrap();
            let mut raw = stream(&mut p, "MAIN.res").unwrap();
            let off = tokens::payload_offset(&raw).unwrap();
            let len = word(&raw, off).unwrap();
            let id = p
                .entries
                .iter()
                .find(|e| e.name == "MAIN.res")
                .unwrap()
                .id
                .clone();
            raw[off + 4 + index.min(len - 1)] ^= 1;
            crate::project::replace(&mut p.inner, &id, &raw).unwrap();
            let prj = p
                .entries
                .iter()
                .find(|e| e.name.ends_with(".prj"))
                .unwrap()
                .clone();
            let mut metadata = p.payload(&prj).unwrap();
            let mut start = 0;
            for _ in 0..3 {
                gxw_reader::project::text_field(&metadata, &mut start, Some(8192)).unwrap();
            }
            metadata[start + 42] ^= 1;
            crate::project::replace(&mut p.inner, &prj.id, &metadata).unwrap();
            crate::project::replace(&mut p.outer, "_hdb", &p.inner.into_inner().into_inner())
                .unwrap();
            fs::write(&altered, p.outer.into_inner().into_inner()).unwrap();
            let mut log = json!({});
            fixture_diagnostics(&prior, &altered, true, &mut log);
            assert_eq!(log["blockDiagnostic"], location, "{log}");
            assert_eq!(log["projectHeaderDiff"]["changes"][0]["offset"], 42);
            assert!(!log.to_string().contains("private"));
            assert!(crate::verify_editor_fixture(&prior, &altered, true).is_err());
        }
    }
    #[test]
    fn report_directory_is_explicit_and_never_overwrites() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("reports");
        let (path, file) = open_report(Some(&dir), root.path(), "a.json").unwrap();
        assert_eq!(path, dir.join("a.json"));
        drop(file);
        assert!(open_report(Some(&dir), root.path(), "a.json").is_err());
        assert!(!root.path().join("a.json").exists());
    }
    #[test]
    fn embedded_samples_and_metadata_exclusion() {
        for ((_, hash), raw) in CASES.iter().zip(SAMPLES) {
            assert_eq!(sha(raw), *hash);
        }
        let mut p = Project::from_bytes("fixture.gxw", SAMPLES[1].to_vec()).unwrap();
        let raw = stream(&mut p, "MAIN.res").unwrap();
        let offset = tokens::payload_offset(&raw).unwrap();
        let mut changed = raw.clone();
        changed[offset - 8] ^= 1;
        assert_eq!(header_diff(&raw, &changed)["changes"][0]["offset"], 34);
        assert_eq!(
            header_diff(&raw, &changed)["changes"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}
