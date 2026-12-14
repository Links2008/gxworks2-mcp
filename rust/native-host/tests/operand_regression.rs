use serde_json::json;
#[test]
#[ignore = "native GX Works2 and FX3U test installation required"]
fn audit_native_operands() {
    let root = std::env::var("GXWORKS2_LADDER_NATIVE_TEST_ROOT").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let mut failures = vec![];
    for (i, il) in [
        "ld x0\nout c200 k80000\nEND",
        "ld m0\nrst d10\nEND",
        "ld m1\nrst z0\nEND",
        "ld x0\ndinc d0\nld x1\nddec d4\nend",
        "ld x1\nddrvi k70000 k2000 y0 y4\nend",
        "ld x2\nddrva k70000 k2000 y0 y4\nend",
        "ld x0\nmov k5 v0\nend",
        "ld x2\nWDT\nEND",
    ]
    .iter()
    .enumerate()
    {
        let path = temp.path().join(format!("operand-{i}.gxw"));
        let result = gx_native_host::call(
            "gx_build_ladder",
            &json!({"cpu":"fx3u","il":il,"confirm":true,"path":path,"installation_root":root}),
        )
        .unwrap()
        .unwrap();
        let ok = result["compiledReadback"] == true
            && result["nativeProjectCompile"]["reopenStatus"] == "verified";
        println!("{i}: {ok} error={}", result["error"]);
        if !ok {
            failures.push((i, result));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
