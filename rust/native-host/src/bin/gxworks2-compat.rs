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
use gx_native_host::editor;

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
fn stage_chart(dir: &Path, path: &Path) -> Res<String> {
    use std::io::Read;
    let raw = fs::read(dir.join("samples/S6.gxw")).map_err(|_| "baseline_file")?;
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
    let mut block = stream(&mut changed, name)?;
    // The 1.620 fixture carries the conversion flag at 50. Only mark the staged POU pending.
    if block.get(50..54) != Some(&[1, 0, 0, 0]) {
        return Err("source_flag_unknown");
    }
    block[50] = 0;
    let mut history = Vec::new();
    changed
        .outer
        .open_stream("history.xml")
        .map_err(|_| "history")?
        .read_to_end(&mut history)
        .map_err(|_| "history")?;
    let xml = String::from_utf8(history).map_err(|_| "history")?;
    let mut existing = String::new();
    base.outer
        .open_stream("history.xml")
        .map_err(|_| "history")?
        .read_to_string(&mut existing)
        .map_err(|_| "history")?;
    let row = |s: &str| -> Res<String> {
        let at = s
            .find("<iProjectdataID>57</iProjectdataID>")
            .ok_or("item")?;
        let x = s[..at].rfind("<D_History ").ok_or("item")?;
        let y = at + s[at..].find("</D_History>").ok_or("item")?;
        Ok(s[x..y].to_owned())
    };
    let mut newrow = row(&xml)?;
    {
        use base64::{engine::general_purpose::STANDARD, Engine};
        use md5::{Digest, Md5};
        let old = STANDARD.encode(Md5::digest(stream(&mut changed, name)?));
        let now = STANDARD.encode(Md5::digest(&block));
        newrow = newrow.replace(&old, &now);
    }
    let updated = existing.replacen(&row(&existing)?, &newrow, 1);
    base.inner
        .create_stream(id)
        .map_err(|_| "source")?
        .write_all(&block)
        .map_err(|_| "source")?;
    let inner = base.inner.into_inner().into_inner();
    for (name, bytes) in [("_hdb", inner), ("history.xml", updated.into_bytes())] {
        base.outer
            .create_stream(name)
            .map_err(|_| "output")?
            .write_all(&bytes)
            .map_err(|_| "output")?;
    }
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
#[cfg(windows)]
fn one(root: &Path, dir: &Path, case: &str, digest: &str, run: bool, log: &mut Value) -> Res<()> {
    let sfc = case != "L";
    let source = dir.join("samples").join(format!("{case}.gxw"));
    let bytes = fs::read(&source).map_err(|_| "missing_fixture")?;
    if sha(&bytes) != digest {
        return Err("fixture_hash_mismatch");
    }
    let tmp = tempfile::Builder::new()
        .prefix("gxq")
        .tempdir()
        .map_err(|_| "temp_directory")?;
    let input = tmp.path().join(format!("{case}.gxw"));
    fs::write(&input, &bytes).map_err(|_| "copy_failed")?;
    let (before, resource) = inspect(&input, case)?;
    log["readVerified"] = json!(true);
    if sfc {
        let target = if case == "S2" {
            "Block.Program.pou"
        } else {
            "Block5.Program.pou"
        };
        let req = json!({"template_path":input,"transition_edit":{"block":target,"transition_number":0,"when":"M130"}});
        let draft = gx_native_host::preview_sfc_write(&req).map_err(|_| "sfc_preview")?;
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
        let r = gx_native_host::call(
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
        if expected == before || previous != resource {
            return Err("source_control_invalid");
        }
        log["offlineSourceEdit"] = json!(true);
        fs::copy(&changed, &input).map_err(|_| "stage_failure")?;
    }
    if case == "S6B" {
        let old = stage_chart(dir, &input)?;
        log["priorResourceSha256"] = json!(old);
        log["expectedResourceSha256"] = json!(resource);
        if old == resource || inspect(&input, case)?.0 != before {
            return Err("sfc_source_control_invalid");
        }
        log["offlineSourceEdit"] = json!(true);
    }
    let (expect, _) = inspect(&input, case)?;
    let candidate = input;
    let stage = tmp.path().join("editor");
    fs::create_dir(&stage).map_err(|_| "stage_failure")?;
    let input =
        gx_native_host::editor_fixture_path(&stage, &candidate).map_err(|_| "fixture_name")?;
    fs::copy(&candidate, &input).map_err(|_| "stage_failure")?;
    // No document supplied by the caller can reach the editor.
    let desktop = editor::Desktop::new(false)?;
    log["first"] = json!({});
    desktop.pass(
        root,
        &input,
        sfc,
        true,
        sfc && case != "S6B",
        &mut log["first"],
    )?;
    match gx_native_host::verify_editor_fixture(&candidate, &input, sfc) {
        Ok(changes) => {
            log["changedStreams"] = json!(changes);
            log["productionReadback"] = json!(true);
        }
        Err(reason) => {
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
        log["compileProof"] = json!(if case == "S6B" {
            "sfc_source_change_compiled"
        } else {
            "precompiled_resource_preserved"
        });
        if output != resource {
            log["compileProof"] = json!("resource_changed");
            return Err("compiled_resource_changed");
        }
    } else {
        let mut p = Project::open(input.to_str().unwrap()).map_err(|_| "ladder_readback")?;
        let main = stream(&mut p, "MAIN.res")?;
        let il = tokens::main_res(&main, &p.cpu, &p.encoding);
        if output == resource || il["decoded"] != true || il["il"] != expect {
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
    Ok(())
}
fn finish_report(
    result: &mut Value,
    receipt: Option<Result<(), String>>,
    mut save: impl FnMut(&Value) -> std::io::Result<()>,
) -> Result<(), Box<dyn std::error::Error>> {
    result["feedbackUrl"] = json!(
        "https://github.com/Links2008/gxworks2-mcp/issues/new?title=GX%20Works2%20Compatibility"
    );
    if let Some(status) = &receipt {
        result["summary"]["editorBackendVerified"] = json!(status.is_ok());
        if let Err(e) = status {
            result["receiptError"] = json!(e);
        }
    }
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
#[cfg(windows)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let mut root = String::new();
    let mut offline = false;
    let mut only = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--root" => root = args.next().ok_or("--root needs a registered path")?,
            "--offline" => offline = true,
            "--case" => {
                let c = args.next().ok_or("--case L|S2|S6|S6B")?;
                if !CASES.iter().any(|(known, _)| *known == c) {
                    return Err("unknown case".into());
                }
                only = Some(c);
            }
            "--help" => {
                println!("gxworks2-compat.exe [--offline] [--root DIR] [--case L|S2|S6|S6B]");
                return Ok(());
            }
            _ => return Err("unknown argument".into()),
        }
    }
    let dir = env::current_exe()?.parent().unwrap().to_owned();
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let report = dir.join(format!("GX-compat-{stamp}.json"));
    let mut file = fs::File::create_new(&report)?;
    let env = gx_native_host::installation_report(&root);
    let private = gx_native_host::portable_diagnostic(&root);
    let path = PathBuf::from(env["root"].as_str().unwrap_or(""));
    let can_run = env["editorTestEligible"] == true && !offline;
    let menus = can_run && env["menuVerified"] == true;
    let mut result = json!({"schema":3,"suite":"gxw2-compat-3","targetFamilies":["1.635","1.615"],"editorCandidatePattern":"1.xxx","sourceVersion":"1.620.0.1","environment":private,"offlineOnly":offline,
    "menuVerified":menus,"cases":[],"directBridgeTested":false,"simulated":false,"physicalPLC":false,
    "mode":if offline{"offline"}else if !can_run{"editor_not_eligible"}else if !menus{"menu_unverified"}else{"isolated_editor"}});
    let mut save = |result: &Value| -> std::io::Result<()> {
        use std::io::{Seek, SeekFrom};
        let data = serde_json::to_vec_pretty(result)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&data)?;
        file.set_len(data.len() as u64)?;
        file.sync_all()
    };
    println!("GX Works2 跨版本测试 | 仅使用内置样本，请勿启动其他 GX Works2 窗口。");
    println!(
        "检测版本 {}   模式 {}",
        env["detectedVersion"], result["mode"]
    );
    save(&result)?;
    for (case, digest) in CASES {
        if only.as_ref().is_some_and(|target| case != target) {
            continue;
        }
        println!("正在测试 {case} ...");
        let started = Instant::now();
        let mut log = json!({"sample":case,"inputSha256":digest});
        let response = one(&path, &dir, case, digest, menus, &mut log);
        log["result"] = json!(match &response {
            Ok(_) if menus => "editor_roundtrip_pass",
            Ok(_) => "offline_pass",
            Err(e) => *e,
        });
        log["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
        println!("{case}  {}", log["result"]);
        result["cases"].as_array_mut().unwrap().push(log);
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
        .filter(|v| v["first"]["exitWarning"] == 28379 || v["reopen"]["exitWarning"] == 28379)
        .count();
    let total = if only.is_some() { 1 } else { CASES.len() };
    result["summary"] = json!({"expected":total,"attempted":cases.len(),"editorPassed":passed,"casesWithExitWarning":warnings,
 "fullSuitePassed":passed==CASES.len(),"nativeBridgeAuthorizedByReport":false});
    result["finished"] = json!(true);
    let receipt = if passed == CASES.len() && menus && only.is_none() {
        let current = gx_native_host::installation_report(&root);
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
    println!("编辑器实测 {passed}/{total} 项通过，{warnings} 项出现退出提示。");
    println!("反馈入口 https://github.com/Links2008/gxworks2-mcp/issues/new");
    println!(
        "已生成 {}，请只回传该 JSON 文件。",
        report.file_name().unwrap().to_string_lossy()
    );
    Ok(())
}
#[cfg(windows)]
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1)
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows only");
}
