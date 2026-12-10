use gxw_reader::{project::Project, tokens};
use serde_json::{json, Value};
use std::{fs, path::Path};

fn invoke(args: Value) -> Value {
    gx_native_host::call("gx_build_ladder", &args)
        .unwrap()
        .unwrap()
}

#[test]
fn refusal_preserves_existing_output() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("existing.gxw");
    fs::write(&target, "preserve").unwrap();
    for confirm in [false, true] {
        let answer =
            invoke(json!({"confirm":confirm,"cpu":"FX3U","path":target,"il":"LD M0\nOUT M1\nEND"}));
        assert_eq!(answer["ok"], false);
        assert_eq!(fs::read(&target).unwrap(), b"preserve");
    }
}

// Run with GXWORKS2_LADDER_NATIVE_TEST_ROOT and GXWORKS2_NATIVE_BRIDGE set.
#[test]
#[ignore = "requires the GX Works2 1.620 installation and i686 bridge"]
fn offline_fx3u_build_and_cold_reopen() {
    let install = std::env::var_os("GXWORKS2_LADDER_NATIVE_TEST_ROOT")
        .expect("set GXWORKS2_LADDER_NATIVE_TEST_ROOT");
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("定时器.gxw");
    let il = "LD X0\nOUT T0 K5\nLD T0\nOUT M0\nEND";
    let v = invoke(
        json!({"cpu":"FX3U","confirm":true,"path":target,"il":il,"installation_root":Path::new(&install)}),
    );
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["nativeProjectCompile"]["reopenStatus"], "verified");
    assert_eq!(v["nativeProjectCompile"]["errors"], 0);
    let mut p = Project::open(target.to_str().unwrap()).unwrap();
    for e in p.entries.clone() {
        if !matches!(e.name.as_str(), "MAIN.Program.pou" | "MAIN.res") {
            continue;
        }
        let raw = p.payload(&e).unwrap();
        let decoded = if e.name == "MAIN.res" {
            tokens::main_res(&raw, &p.cpu, &p.encoding)
        } else {
            tokens::pou(&raw, &p.cpu, &p.encoding)
        };
        assert_eq!(decoded["il"].as_str().unwrap().trim(), il);
    }
    let bad = dir.path().join("rejected.gxw");
    let v = invoke(
        json!({"cpu":"FX3U","confirm":true,"path":bad,"il":"LD X0\nOUT M40\nLD X1\nOUT M40\nEND","installation_root":Path::new(&install)}),
    );
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["nativeProjectCompile"]["checkStatus"], "rejected", "{v}");
    let locations = v["nativeProjectCompile"]["checkReports"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["sourceLocation"]["instructionNumber"].as_u64())
        .collect::<Vec<_>>();
    assert_eq!(locations, [2, 4], "{v}");
    assert!(!bad.exists());
}
