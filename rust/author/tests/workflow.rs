use gx_author::Workspace;
use serde_json::{json, Value};
use std::fs;

#[test]
fn prepare_roundtrip_and_protection() {
    let folder = tempfile::tempdir().unwrap();
    let app = Workspace::new(folder.path());
    let run = |name: &str, args: Value| app.call(name, &args).unwrap().unwrap();
    let result = run(
        "gx_program_prepare",
        json!({"name":"motor","cpu":"FX3G","rungs":[{"logic":{"and":["X17",{"not":"X1"}]},"out":"T0","preset":"K5","comment":"计时"}],"preview":true}),
    );
    assert_eq!(result["prepared"], true, "{result}");
    assert_eq!(result["il"], "LD X17\nANI X1\nOUT T0 K5  // 计时\nEND");
    let file = result["csv"].as_str().unwrap();
    let content = fs::read(file).unwrap();
    assert!(content.starts_with(&[0xff, 0xfe]));
    assert_eq!(
        run("gx_program_import_csv", json!({"name":"motor","path":file}))["il"],
        result["il"]
    );
    let bad = run(
        "gx_program_prepare",
        json!({"name":"motor","cpu":"FX3G","il":"LD X18\nOUT M0\nEND","overwrite":true}),
    );
    assert_eq!(bad["prepared"], false);
    assert_eq!(fs::read(file).unwrap(), content);
    assert_eq!(
        run("gx_program_read", json!({"name":"motor"}))["il"],
        result["il"]
    );
}

#[test]
fn patch_versions_and_unchanged_line_ids() {
    let folder = tempfile::tempdir().unwrap();
    let app = Workspace::new(folder.path());
    let run = |tool: &str, args: Value| app.call(tool, &args).unwrap().unwrap();
    run(
        "gx_program_prepare",
        json!({"name":"p","cpu":"FX3U","il":"LD X0\nOUT M0\nEND"}),
    );
    let view = run("gx_program_slice", json!({"name":"p"}));
    let edits = json!({"name":"p","expected_version":view["version"],"operations":[{"op":"replace","target_id":view["instructions"][1]["id"],"il":"OUT M21"}]});
    let applied = run("gx_program_patch", edits.clone());
    assert_eq!(applied["applied"], true, "{applied}");
    assert_eq!(run("gx_program_patch", edits)["conflict"], true);
    let next = run("gx_program_slice", json!({"name":"p","start":1,"limit":1}));
    assert_eq!(next["instructions"][0]["id"], view["instructions"][1]["id"]);
    assert_eq!(next["instructions"][0]["il"], "OUT M21");
    assert_eq!(next["nextStart"], 2);
}

#[test]
fn signed_comparison_and_version_bound_handover() {
    let folder = tempfile::tempdir().unwrap();
    let app = Workspace::new(folder.path());
    let run = |tool: &str, args: Value| app.call(tool, &args).unwrap().unwrap();
    run(
        "gx_program_prepare",
        json!({"name":"p","cpu":"FX3U","il":"LDD< D0 K0\nOUT Y0\nEND"}),
    );
    let sampled = run(
        "gx_diagnose_output",
        json!({"name":"p","device":"Y0","snapshot":{"M8000":1,"Y0":0,"D0":65535,"D1":65535}}),
    );
    assert_eq!(
        sampled["writers"][0]["evidence"]["leftActual"], -1,
        "{sampled}"
    );
    assert_eq!(sampled["status"], "condition_disagrees");
    let bundle = run("gx_handover_export", json!({"name":"p"}));
    assert_eq!(bundle["evidenceCount"], 1, "{bundle}");
    let verified = run(
        "gx_handover_verify",
        json!({"name":"p","path":bundle["path"]}),
    );
    assert_eq!(verified["workspaceMatch"], true, "{verified}");
    assert_eq!(verified["sha256"], bundle["sha256"]);
    run(
        "gx_program_replace",
        json!({"name":"p","il":"LD X1\nOUT M1\nEND"}),
    );
    let mismatch = run(
        "gx_handover_verify",
        json!({"name":"p","path":bundle["path"]}),
    );
    assert_eq!(mismatch["status"], "workspace_mismatch");
    assert_eq!(
        run(
            "gx_handover_export",
            json!({"name":"p","path":bundle["path"]})
        )["ok"],
        false
    );
}

#[test]
fn data_dependencies_and_indirect_impact() {
    let folder = tempfile::tempdir().unwrap();
    let app = Workspace::new(folder.path());
    let run = |tool: &str, args: Value| app.call(tool, &args).unwrap().unwrap();
    for (name, k) in [("a", 1), ("b", 2)] {
        let il = format!("LD X0\nDMOV K{k} D100\nLDD= D100 K0\nOUT M30\nLD M30\nOUT Y0\nEND");
        assert_eq!(
            run(
                "gx_program_prepare",
                json!({"name":name,"cpu":"FX3U","il":il})
            )["prepared"],
            true
        );
    }
    let used = run("gx_where_used", json!({"name":"a","device":"D101"}));
    assert_eq!(used["sites"][0]["kind"], "W");
    assert_eq!(used["sites"][0]["implicit"], true);
    let impact = run(
        "gx_change_impact",
        json!({"before_name":"a","after_name":"b"}),
    );
    assert_eq!(impact["affectedOutputs"], json!(["Y0"]), "{impact}");
    let trace = run("gx_trace_device", json!({"name":"a","device":"Y0"}));
    assert_eq!(trace["writes"][0]["expands"]["M30"]["device"], "M30");
}

#[test]
fn sfc_parallel_transfer_and_structure_only_preview() {
    let folder = tempfile::tempdir().unwrap();
    let app = Workspace::new(folder.path());
    let run = |tool: &str, args: Value| app.call(tool, &args).unwrap().unwrap();
    let created = run(
        "gx_program_create",
        json!({"name":"s","cpu":"FX3U","sfc":{"initial":"S0","steps":[
        {"state":"S0","transitions":[{"to":["S20","S21"],"when":"X0"}]},{"state":"S20","actions":[{"out":"Y0"}]},{"state":"S21","actions":[{"out":"Y1"}]}]}}),
    );
    assert!(created["il"]
        .as_str()
        .unwrap()
        .contains("MPS\nSET S20\nMPP\nSET S21"));
    let data = run("gx_program_read", json!({"name":"s","include":"sfc"}));
    assert_eq!(
        data["sfc"]["steps"][0]["transitions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let preview = run(
        "gx_sfc_preview",
        json!({"table":{"cpu":"FX3U","initial":"home","startup":"restart_initial","reset":{"when":"X1","mode":"all_off_then_initial"},"steps":[{"id":"home","state":"S0","actions":["Y1"]}]}}),
    );
    assert_eq!(preview["valid"], true, "{preview}");
    assert_eq!(preview["runnable"], false);
    assert_eq!(preview["steps"][0]["outActions"], json!(["Y001"]));
}

#[test]
fn fx_limits_and_workspace_path_validation() {
    let folder = tempfile::tempdir().unwrap();
    let app = Workspace::new(folder.path());
    let run = |tool: &str, args: Value| app.call(tool, &args).unwrap().unwrap();
    for (cpu, edge, next) in [("FX2N", "267", "270"), ("FX3G", "177", "200")] {
        assert_eq!(
            run(
                "gx_program_prepare",
                json!({"name":cpu,"cpu":cpu,"il":format!("LD X{edge}\nOUT M0\nEND")})
            )["prepared"],
            true
        );
        assert_eq!(
            run(
                "gx_program_prepare",
                json!({"name":cpu,"cpu":cpu,"il":format!("LD X{next}\nOUT M0\nEND"),"overwrite":true})
            )["prepared"],
            false
        );
    }
    for bad in ["../escape", "C:evil", "NUL", "p/other", "trailing."] {
        assert!(run("gx_program_create", json!({"name":bad}))["error"].is_string());
    }
}

#[test]
fn overwrite_reports_only_installed_files_and_list_counts_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path());
    let args = json!({"name":"demo","cpu":"FX3U","il":"LD M1\nOUT M2\nEND","overwrite":true});
    ws.call("gx_program_create", &args).unwrap().unwrap();
    let root = dir.path().join("projects/demo");
    fs::write(root.join("devices.csv"), "M1,old").unwrap();
    let result = ws.call("gx_program_create", &args).unwrap().unwrap();
    assert_eq!(
        result["project"]["files"],
        json!(["program.il", "program.json"])
    );
    assert!(!root.join("devices.csv").exists());
    fs::write(
        root.join("program.il"),
        "; comment\n// hello\nLD M1\nOUT M2\nEND\n",
    )
    .unwrap();
    assert_eq!(ws.projects().unwrap()["projects"][0]["instructions"], 3);
    fs::write(root.join("program.json"), r#"{"cpu":""}"#).unwrap();
    assert!(gx_author::workspace::read_program(&root).is_err());
}

#[test]
fn special_d_diagnostics_accept_signed_pairs_without_crossing_banks() {
    let root = tempfile::tempdir().unwrap();
    let ws = Workspace::new(root.path());
    let run = |tool: &str, args: Value| ws.call(tool, &args).unwrap();
    run("gx_program_prepare",json!({"cpu":"FX3U","name":"axis","il":"LDD= D8340 K74565\nOUT M33\nLDD< D8350 K0\nOUT M34\nEND"})).unwrap();
    for (target, actual) in [("M33", 74565), ("M34", -70000)] {
        let d = run(
            "gx_diagnose_output",
            json!({"name":"axis","device":target,
            "snapshot":{"M8000":1,(target):1,"D8340":9029,"D8341":1,"D8350":-70000,"D8511":1},
            "snapshot_types":{"D8350":"int32"}}),
        )
        .unwrap();
        assert_eq!(d["writers"][0]["evidence"]["leftActual"], actual, "{d}");
        assert_eq!(d["status"], "active");
    }
    for invalid in ["D7999", "D8511", "D8512"] {
        let rejected=run("gx_diagnose_output",json!({"name":"axis","device":"M33","snapshot":{(invalid):1},"snapshot_types":{(invalid):"int32"}})).unwrap();
        assert_eq!(rejected["ok"], false, "{invalid} {rejected}");
        assert!(rejected["error"].is_string());
    }
}
