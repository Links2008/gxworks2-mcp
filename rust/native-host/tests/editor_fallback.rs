#![cfg(windows)]
use serde_json::{json, Value};
use std::path::PathBuf;

fn invoke(name: &str, args: &Value) -> Value {
    gx_native_host::call(name, args).unwrap().unwrap()
}

#[test]
#[ignore = "requires the installed editor and the completed four-sample self-test"]
fn editor_real_ladder() {
    assert_eq!(
        std::env::var("GXWORKS2_COMPILE_BACKEND").as_deref(),
        Ok("isolated-editor")
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("编辑器另存.gxw");
    let result = invoke(
        "gx_build_ladder",
        &json!({"path":path,"cpu":"FX3U","confirm":true,"il":"LD X0\nAND X1\nOUT M23\nEND"}),
    );
    println!("{result}");
    assert_eq!(result["ok"], true);
    assert_eq!(result["compileBackend"], "isolated-editor");
    assert_eq!(result["nativeProjectCompile"]["reopenStatus"], "verified");
    assert_eq!(result["compiledReadback"], true);
    assert!(path.is_file());
}

#[test]
#[ignore = "requires the installed editor and S2/S6 fixtures"]
fn editor_real_sfc() {
    let samples =
        PathBuf::from(std::env::var_os("GXW_EDITOR_SAMPLES").expect("set GXW_EDITOR_SAMPLES"));
    let dir = tempfile::tempdir().unwrap();
    for (case, block) in [("S2", "Block.Program.pou"), ("S6", "Block5.Program.pou")] {
        let source = samples.join(format!("{case}.gxw"));
        let output = dir.path().join(format!("saved-{case}.gxw"));
        let mut request = json!({"template_path":source,"path":output,"confirm":true,
            "transition_edit":{"block":block,"transition_number":0,"when":{"and":["X2","M130"]}}});
        let preview = gx_native_host::preview_sfc_write(&request).unwrap();
        request["source_sha256"] = preview["sourceSha256"].clone();
        request["preview_id"] =
            gx_native_host::sfc_preview_id(&request, preview["sourceSha256"].as_str().unwrap())
                .into();
        let result = invoke("gx_sfc_write", &request);
        println!("{result}");
        assert_eq!(result["ok"], true);
        assert_eq!(result["compileBackend"], "isolated-editor");
        assert_eq!(result["nativeProjectCompile"]["reopenStatus"], "verified");
        assert_eq!(result["compiledReadback"], true);
        assert_eq!(
            result["unchangedBlocks"].as_array().unwrap().len() + 1,
            result["blockCount"]
        );
    }
}

#[test]
#[ignore = "requires the registered editor and the verified two-block template"]
fn editor_real_generate() {
    let samples =
        PathBuf::from(std::env::var_os("GXW_EDITOR_SAMPLES").expect("set GXW_EDITOR_SAMPLES"));
    let tmp = tempfile::tempdir().unwrap();
    let output = tmp.path().join("new.gxw");
    let spec = json!({"initial":"S0","steps":[
        {"state":"S0","transitions":[{"to":"S20","when":"X0"},{"to":"S30","when":"X1"}]},
        {"state":"S20","actions":[{"out":"M20","logic":"X2"}],"transitions":[{"to":"S30","when":"X3"}]},
        {"state":"S30","transitions":[{"to":"S0","when":"X4"}]}
    ]});
    let result = invoke(
        "gx_sfc_write",
        &json!({"path":output,"confirm":true,
        "template_path":samples.join("S2.gxw"),"spec":spec}),
    );
    println!("{result}");
    assert_eq!(result["ok"], true);
    assert_eq!(result["compileBackend"], "isolated-editor");
    let view = gxw_reader::sfc::read_project(output.to_str().unwrap()).unwrap();
    assert_eq!(view["topologyVerified"], true);
    assert_eq!(result["transitions"], 4);
    let mut edit = json!({"template_path":output,"path":tmp.path().join("again.gxw"),
        "confirm":true,"action_edit":{"block":"Block.Program.pou","action_number":20,
        "rungs":[{"out":"M86","logic":"X6"}]}});
    let preview = gx_native_host::preview_sfc_write(&edit).unwrap();
    edit["source_sha256"] = preview["sourceSha256"].clone();
    edit["preview_id"] =
        gx_native_host::sfc_preview_id(&edit, preview["sourceSha256"].as_str().unwrap()).into();
    let again = invoke("gx_sfc_write", &edit);
    println!("{again}");
    assert_eq!(again["ok"], true);
    assert_eq!(again["unchangedBlocks"].as_array().unwrap().len(), 1);
}
