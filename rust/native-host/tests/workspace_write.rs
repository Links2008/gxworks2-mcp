//! Exercise the named workspace entry point, using a process-local temporary home.
use gx_author::Workspace;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::{env, fs, path::Path};

static WORKSPACE_ENV: Mutex<()> = Mutex::new(());

fn write(args: Value) -> Value {
    gx_native_host::call("gx_write_project", &args)
        .unwrap()
        .unwrap()
}

#[test]
fn source_only_named_project_can_be_reopened_and_inspected() {
    let _environment = WORKSPACE_ENV.lock().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    env::set_var("GXWORKS2_MCP_HOME", tmp.path());
    let ws = Workspace::new(tmp.path());
    let expected = "LD X7\nOUT M40  // 许可\nEND";
    let created = ws
        .call(
            "gx_program_create",
            &json!({"cpu":"FX3U","name":"writer","il":expected}),
        )
        .unwrap()
        .unwrap();
    assert!(created["il"].is_string(), "{created}");
    let out = tmp.path().join("源码.gxw");
    let result = write(json!({"name":"writer","path":out,"confirm":true}));
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["requiresCompile"], true);
    assert_eq!(result["otherStreamsPreserved"], true);
    let project = gxw_reader::call("gx_gxw_open", &json!({"path":out}))
        .unwrap()
        .unwrap();
    let selected = project["decodedPrograms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "MAIN.Program.pou")
        .unwrap();
    assert_eq!(selected["il"].as_str().unwrap().trim(), expected);
    let contents = fs::read(&out).unwrap();
    assert_eq!(
        write(json!({"name":"writer","confirm":true,"path":out}))["ok"],
        false
    );
    assert_eq!(fs::read(out).unwrap(), contents);
}

#[test]
#[ignore = "requires local GX Works2 and the i686 bridge; run --test-threads=1"]
fn named_native_compile_rejects_invalid_first_contact() {
    let _environment = WORKSPACE_ENV.lock().unwrap();
    let install = env::var_os("GXWORKS2_LADDER_NATIVE_TEST_ROOT").expect("set installer root");
    let tmp = tempfile::tempdir().unwrap();
    env::set_var("GXWORKS2_MCP_HOME", tmp.path());
    let ws = Workspace::new(tmp.path());
    ws.call(
        "gx_program_create",
        &json!({"name":"fault","cpu":"FX3U","il":"AND X0\nOUT M40\nEND"}),
    )
    .unwrap()
    .unwrap();
    let output = tmp.path().join("应拒绝.gxw");
    let result = write(
        json!({"name":"fault","compile_native":true,"confirm":true,"path":output,"installation_root":Path::new(&install)}),
    );
    assert_eq!(result["ok"], false, "{result}");
    assert!(!output.exists());
    assert_eq!(
        result["nativeProjectCompile"]["checkStatus"], "rejected",
        "{result}"
    );
    assert!(result["nativeProjectCompile"]["checkReports"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["sourceLocation"]["status"] == "exact"
            && r["sourceLocation"]["instructionNumber"] == 1));
}
