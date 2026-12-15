//! Optional regression for a GX Works2-created, then populated 3..6-block sample.
//! Set GXW_MULTIBLOCK_SAMPLE and run this target with --ignored. No GUI is launched.
use gx_native_host::{call, preview_sfc_write, sfc_preview_id};
use gxw_reader::{project::Project, sfc::task_order};
use serde_json::{json, Value};

fn invoke(args: &Value) -> Value {
    call("gx_sfc_write", args).unwrap().unwrap()
}
#[test]
#[ignore = "requires an FX3U sample produced by populate_native_charts"]
fn existing_multi_block_guards_and_plans() {
    let input = std::env::var("GXW_MULTIBLOCK_SAMPLE").unwrap();
    let mut p = Project::open(&input).unwrap();
    let order = task_order(&mut p).unwrap();
    assert!((3..=6).contains(&order.len()));
    let target = order.last().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("must-not-create.gxw");
    let original = std::fs::read(&input).unwrap();
    let mut args = json!({"template_path":input,"path":out,"confirm":true,
        "transition_edit":{"block":target,"transition_number":0,"when":"M300"}});
    let plan = preview_sfc_write(&args).unwrap();
    assert_eq!(plan["blockCount"], order.len());
    assert_eq!(plan["editedBlock"], *target);
    assert_eq!(plan["afterIl"], "LD M300");
    assert_eq!(plan["nativeProcessCount"], 0);
    args["source_sha256"] = plan["sourceSha256"].clone();
    let id = sfc_preview_id(&args, &p.fingerprint);
    assert_eq!(invoke(&args)["ok"], false);
    args["preview_id"] = json!(id);
    args["transition_edit"]["when"] = json!("M301");
    assert_eq!(invoke(&args)["ok"], false);
    args["transition_edit"]["to"] = json!("S0");
    assert!(preview_sfc_write(&args).is_err());
    args["transition_edit"] = json!({"block":order[1],"transition_number":0,"when":"M301"});
    assert!(preview_sfc_write(&args).is_err());
    args["transition_edit"]["block"] = json!("Nonexistent.Program.pou");
    assert!(preview_sfc_write(&args).is_err());
    assert!(!out.exists());
    assert_eq!(std::fs::read(input).unwrap(), original);
}

#[test]
#[ignore = "requires a populated multiblock sample and the 1.620 x86 bridge"]
fn existing_multi_block_roundtrip() {
    let input = std::env::var("GXW_MULTIBLOCK_SAMPLE").expect("GXW_MULTIBLOCK_SAMPLE");
    let source = std::fs::read(&input).unwrap();
    let mut p = Project::open(&input).unwrap();
    let order = task_order(&mut p).unwrap();
    assert!((3..=6).contains(&order.len()));
    let target = order.last().unwrap();
    let temp = tempfile::tempdir().unwrap();
    for (case, key, change) in [
        (
            "il",
            "action_edit",
            json!({"block":target,"action_number":18+order.len(),"il":"LD M320\nDMOV H12345 D120\nLD M8340\nOUT M321"}),
        ),
        (
            "rungs",
            "action_edit",
            json!({"block":target,"action_number":18+order.len(),"rungs":[{"logic":"M320","out":"M321"}]}),
        ),
        (
            "condition",
            "transition_edit",
            json!({"block":target,"transition_number":0,"when":"M322"}),
        ),
    ] {
        let out = temp.path().join(format!("{case}.gxw"));
        let mut request = json!({"template_path":input,"confirm":true,"path":out});
        request[key] = change;
        let plan = preview_sfc_write(&request).unwrap();
        assert_ne!(plan["beforeIl"], plan["afterIl"]);
        if case == "il" {
            assert_eq!(plan["afterIl"], request[key]["il"]);
            let mut conflict = request.clone();
            conflict[key]["rungs"] = json!([]);
            assert!(preview_sfc_write(&conflict).is_err());
        }
        request["source_sha256"] = plan["sourceSha256"].clone();
        request["preview_id"] = json!(sfc_preview_id(&request, &p.fingerprint));
        let report = invoke(&request);
        assert_eq!(report["ok"], true, "{report}");
        assert_eq!(
            report["unchangedBlocks"].as_array().unwrap().len(),
            order.len() - 1
        );
        let diff = report["compiledBlockDiff"].as_array().unwrap();
        assert_eq!(diff.len(), order.len());
        for (row, name) in diff.iter().zip(&order) {
            assert_eq!(row["name"], *name);
            assert_eq!(row["changed"], name == target);
            assert_eq!(row["beforeSha256"] == row["afterSha256"], name != target);
        }
        assert_eq!(report["nativeProjectCompile"]["reopenStatus"], "verified");
        assert_eq!(report["nativeProjectCompile"]["errors"], 0);
        assert_eq!(report["nativeProjectCompile"]["warnings"], 0);
        let mut reopened = Project::open(out.to_str().unwrap()).unwrap();
        assert_eq!(task_order(&mut reopened).unwrap(), order);
        for e in p
            .entries
            .clone()
            .iter()
            .filter(|e| !e.scrap && matches!(e.kind(), "pou" | "task"))
        {
            let a = p.payload(e).unwrap();
            let b = reopened.payload(e).unwrap();
            assert_eq!(a != b, e.name == *target);
        }
        assert_eq!(std::fs::read(&input).unwrap(), source);
    }
}
