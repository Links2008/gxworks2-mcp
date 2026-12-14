//! Digests captured from the original offline server with the same inputs.
//! The test and all code it invokes run without Python.
use gx_author::Workspace;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[test]
fn existing_project_authoring_contract() {
    let folder = tempfile::tempdir().unwrap();
    let app = Workspace::new(folder.path());
    let call = |name: &str, args: Value| app.call(name, &args).unwrap().unwrap();
    let cases: Vec<Value> = serde_json::from_str(include_str!("legacy_author_cases.json")).unwrap();
    let mut failures = Vec::new();
    for case in cases {
        let project = case["args"]["name"].as_str().unwrap();
        let created = call("gx_program_create", case["args"].clone());
        assert!(created["il"].is_string(), "{project}: {created}");
        let mut actual = call(
            "gx_program_read",
            json!({"name":project,"include":"il,ascii,logic,rungs,sfc"}),
        );
        actual["lint"] = call("gx_lint_program", json!({"name":project}));
        actual["where"] = call("gx_where_used", json!({"name":project}));
        actual["deviceUsage"] = call("gx_device_usage", json!({"name":project}));
        for (field, expected) in case["hashes"].as_object().unwrap() {
            let mut value = actual[field].clone();
            if project == "numeric-and-mode" && field == "sfc" {
                // The old coil-only view omitted this data instruction. Verify
                // the exact addition, then compare the rest to the legacy hash.
                assert_eq!(value["steps"][1]["state"], "S20");
                assert_eq!(
                    value["steps"][1]["actions"],
                    json!([{"instruction":"DMOV D2 D50","when":"S20"}])
                );
                value["steps"][1]["actions"] = json!([]);
            }
            value.sort_all_objects();
            let actual_hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&value).unwrap()));
            if expected != &Value::String(actual_hash) {
                failures.push(format!("{project}/{field}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "differing reference outputs: {failures:?}"
    );
}
