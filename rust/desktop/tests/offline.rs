use gx_desktop::{call, serial_probe};
use serde_json::{json, Value};
use std::{env, fs};
fn run(n: &str, a: Value) -> Value {
    call(n, &a).unwrap().unwrap()
}
#[test]
fn confirmations_precede_gui_and_active_state() {
    for name in ["gx_import_csv", "gx_paste_ladder"] {
        assert!(run(name, json!({}))["error"]
            .as_str()
            .unwrap()
            .contains("confirm=true"));
    }
    assert!(call("not_a_tool", &json!({})).is_none());
    assert_eq!(
        serial_probe(&json!({"backend":"gxworks2","port":"COM0"}))["status"],
        "invalid_port"
    );
    assert_eq!(
        serial_probe(&json!({"backend":"gxworks2","port":"COM7","baud":1234}))["status"],
        "invalid_baud"
    );
}
#[test]
fn provided_csv_preserves_operand_order_and_provenance() {
    let temp = tempfile::tempdir().unwrap();
    let saved = env::var_os("GXWORKS2_MCP_HOME");
    env::set_var("GXWORKS2_MCP_HOME", temp.path());
    let want = "LD X0\nOUT T0 K5\nLD T0\nOUT M0\nEND";
    gx_author::call(
        "gx_program_create",
        &json!({"name":"desk","cpu":"FX3U","il":want}),
    )
    .unwrap()
    .unwrap();
    let csv = temp.path().join("provided.csv");
    let mut il = gx_author::parse_il(want).unwrap();
    let encode =
        |p: &[gx_author::Instruction]| gx_author::csvio::encode(p, "desk", "FX3U", "zh").unwrap();
    fs::write(&csv, encode(&il)).unwrap();
    let a = json!({"name":"desk","readback_path":csv});
    let good = run("gx_verify_import", a.clone());
    il[1].args[1] = "K6".into();
    fs::write(&csv, encode(&il)).unwrap();
    let bad = run("gx_verify_import", a);
    if let Some(v) = saved {
        env::set_var("GXWORKS2_MCP_HOME", v)
    } else {
        env::remove_var("GXWORKS2_MCP_HOME")
    }
    assert_eq!(good["matches"], true, "{good}");
    assert_eq!(good["verified"], false);
    assert_eq!(good["liveReadback"], false);
    assert_eq!(bad["differenceCount"], 1);
    assert_eq!(bad["differences"][0]["instructionIndex"], 2);
}
