use serde_json::json;

// Separate integration-test process: environment and cwd mutations cannot
// affect any other integration test or the MCP service.
#[cfg(windows)]
#[test]
#[ignore = "requires GX Works2 1.620 registered on this machine and an i686 bridge"]
fn resolves_installation_and_compiles_from_a_filtered_background_environment() {
    std::env::remove_var("GXWORKS2_INSTALL_ROOT");
    std::env::remove_var("COMMONPROGRAMFILES(X86)");
    let directory = tempfile::tempdir().unwrap();
    let current = std::env::current_dir().unwrap();
    std::env::set_current_dir(directory.path()).unwrap();
    let output = directory.path().join("自动定位.gxw");
    let result = gx_native_host::call(
        "gx_build_ladder",
        &json!({"cpu":"FX3U","path":output,"confirm":true,"il":"LD X0\nOUT M7\nEND"}),
    )
    .unwrap()
    .unwrap();
    std::env::set_current_dir(current).unwrap();
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["compiledReadback"], true);
    assert_eq!(result["nativeProjectCompile"]["reopenStatus"], "verified");
}
