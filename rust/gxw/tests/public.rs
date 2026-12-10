use gxw_reader::call;
use serde_json::{json, Value};
use std::{env, fs};

fn run(name: &str, args: Value) -> Value {
    call(name, &args)
        .expect("tool registration")
        .expect("tool result")
}

#[test]
fn unknown_tool_is_not_claimed() {
    assert!(call("gx_nonexistent", &json!({})).is_none());
}

#[test]
fn invalid_page_and_file_are_reported() {
    let result = run("gx_gxw_st_read", json!({"path":"x.gxw","limit":0}));
    assert_eq!(result["ok"], false);
    assert!(result["error"].as_str().unwrap().contains("limit"));
    let result = run(
        "gx_gxw_st_read",
        json!({"path":"x.gxw","mode":"identifier","query":"abc.*"}),
    );
    assert_eq!(result["ok"], false);
    let result = run("gx_gxw_st_read", json!({"path":"invalid.csv"}));
    assert_eq!(result["ok"], false);
}

#[test]
fn fx_ladder_template_comments_can_be_read() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../src/gxworks2_mcp/data/fx3u-ladder.gxw"
    );
    let result = run("gx_gxw_comments", json!({"path":path}));
    assert!(result["comments"].is_object(), "{result}");
    assert!(result["qcdAvailable"].is_boolean());
    let refused = run("gx_gxw_st_read", json!({"path":path}));
    assert_eq!(refused["ok"], false);
    let inventory = run("gx_gxw_inventory", json!({"path":path}));
    assert_eq!(inventory["projectName"], "fx3u-blank");
    assert_eq!(inventory["programBodiesDecoded"], 2, "{inventory}");
    assert_eq!(inventory["coverage"]["innerStreams"], 46);
    let opened = run("gx_gxw_open", json!({"path":path}));
    assert_eq!(opened["editable"], true);
    assert!(opened["decodedPrograms"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p["il"] == "END"));
}

#[test]
fn source_import_is_transactional_and_keeps_registered_programs() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../src/gxworks2_mcp/data/fx3u-ladder.gxw"
    );
    let tmp = tempfile::tempdir().unwrap();
    let old = env::var_os("GXWORKS2_MCP_HOME");
    env::set_var("GXWORKS2_MCP_HOME", tmp.path());
    let args = json!({"path":path,"import_into":"from-gxw","program":"MAIN.Program.pou"});
    let imported = run("gx_gxw_open", args.clone());
    let repeated = run("gx_gxw_open", args);
    match old {
        Some(s) => env::set_var("GXWORKS2_MCP_HOME", s),
        None => env::remove_var("GXWORKS2_MCP_HOME"),
    }
    assert_eq!(imported["storeProject"], "from-gxw", "{imported}");
    assert_eq!(imported["selectedProgram"], "MAIN.Program.pou");
    assert!(repeated["importError"].is_string());
    let root = tmp.path().join("projects/from-gxw");
    assert_eq!(
        fs::read_to_string(root.join("program.il")).unwrap().trim(),
        "END"
    );
    assert!(root.join("gxw_manifest.json").is_file());
}

#[test]
#[ignore = "requires GXW_SFC_SAMPLE pointing to the two-block FX3U fixture"]
fn real_sfc_bindings() {
    let path = env::var_os("GXW_SFC_SAMPLE").expect("GXW_SFC_SAMPLE");
    let before = fs::read(&path).unwrap();
    let report = run("gx_sfc_read", json!({"path":path.to_str().unwrap()}));
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["topologyVerified"], true);
    let blocks = report["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0]["steps"].as_array().unwrap().len(), 10);
    assert_eq!(blocks[1]["transitions"].as_array().unwrap().len(), 1);
    assert_eq!(before, fs::read(path).unwrap());
}

/// GXW_REAL_Q_DIR can point at the two extracted MotionControl JEC samples.
#[test]
#[ignore = "requires GXW_REAL_Q_DIR pointing to the extracted MotionControl JEC projects"]
fn real_q_samples() {
    let dir = env::var_os("GXW_REAL_Q_DIR").expect("GXW_REAL_Q_DIR");
    for (name, cpu, symbol, expected, unreadable) in [
        ("MotionControl_JEC_FBs_Q_a.gxw", "Q06UDV", "Enable", 2, 2),
        ("ChangeMapping_Q_a.gxw", "Q03UDV", "bInitialize", 12, 3),
    ] {
        let path = std::path::Path::new(&dir).join(name);
        let original = fs::read(&path).unwrap();
        let find = json!({"path":path,"query":symbol,"mode":"identifier","limit":1});
        let first = run("gx_gxw_st_read", find.clone());
        assert_eq!(first["cpu"], cpu, "{first}");
        assert_eq!(first["totalOccurrences"], expected);
        let legacy = if cpu == "Q06UDV" {
            "st1.1.43d087d586fb20c1c40362ec7612dc87121f2fa11c4cbb32de835ddedd8af8a3"
        } else {
            "st1.1.46e397813e762bff95451bd3917bea712fe3ed0770ce0305cebe013c7119e125"
        };
        assert_eq!(first["nextCursor"], legacy);
        assert_eq!(
            first["skippedPrograms"].as_array().unwrap().len(),
            unreadable
        );
        let mut next = find;
        next["cursor"] = first["nextCursor"].clone();
        let second = run("gx_gxw_st_read", next);
        assert_ne!(second["matches"], first["matches"]);
        let same = run(
            "gx_gxw_st_compare",
            json!({"before_path":path,"after_path":path}),
        );
        assert_eq!(same["complete"], false);
        assert!(same["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["status"] == "unchanged" || b["status"] == "unavailable"));
        assert_eq!(original, fs::read(&path).unwrap());
    }
}
