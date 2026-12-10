use serde_json::json;

#[test]
fn rejects_missing_confirmation() {
    let result = gx_native_host::call("gx_sfc_write", &json!({}))
        .unwrap()
        .unwrap();
    assert_eq!(result["ok"], false);
}

#[test]
#[ignore = "requires the GX Works2 1.620 installation and a two-block SFC template"]
fn build_two_block_sfc_and_read_back_edges() {
    let (Ok(root), Ok(template)) = (
        std::env::var("GXWORKS2_LADDER_NATIVE_TEST_ROOT"),
        std::env::var("GXWORKS2_SFC_TEST_TEMPLATE"),
    ) else {
        panic!("set GXWORKS2_LADDER_NATIVE_TEST_ROOT and GXWORKS2_SFC_TEST_TEMPLATE");
    };
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("顺序.gxw");
    let spec = json!({"initial":"S0","steps":[
        {"state":"S0","actions":[],"transitions":[{"to":"S20","when":"X0"}]},
        {"state":"S20","actions":[{"out":"M20","logic":"X1"}],"transitions":[{"to":"S0","when":"X2"},{"to":"S21","when":"X3"}]},
        {"state":"S21","actions":[],"transitions":[{"to":"S0","when":"X4"}]}
    ]});
    let args = json!({"confirm":true,"spec":spec,"path":output,"template_path":template,"installation_root":root});
    let output = gx_native_host::call("gx_sfc_write", &args)
        .unwrap()
        .unwrap();
    assert_eq!(output["ok"], true, "{output}");
    assert_eq!(output["nativeProjectCompile"]["errors"], 0);
    assert_eq!(output["nativeBindingsReadback"], true);
    assert_eq!(output["transitions"], 4);
}
