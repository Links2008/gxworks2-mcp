use gx_author::Workspace;
use serde_json::{json, Value};
use std::io::Read;
#[test]
fn offline_review_regressions() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace::new(tmp.path().join("workspace"));
    let call = |tool: &str, args: Value| ws.call(tool, &args).unwrap().unwrap();
    for (name, il) in [
        ("words", "LD X0\nDMOV K1 D10\nLD X1\nDMOV K2 D11\nEND"),
        ("aligned", "LD X0\nDMOV K1 D10\nLD X1\nDMOV K2 D12\nEND"),
        ("mixed", "LD X0\nDMOV K1 D10\nLD X1\nMOV K2 D11\nEND"),
        ("base", "LD X0\nANI Y1\nOUT Y0\nEND"),
        ("changed", "LD X0\nORI Y1\nOUT Y0\nEND"),
        ("extra", "LD X0\nANI Y1\nOR X2\nOUT Y0\nEND"),
        ("plain", "LD X0\nOUT Y0\nEND"),
        ("series", "LD X0\nAND M8000\nOUT Y0\nEND"),
        ("branches", "LD X0\nOR X1\nOUT Y0\nEND"),
        ("serial_in_branch", "LD X0\nAND M8000\nOR X1\nOUT Y0\nEND"),
        ("parallel", "LD X0\nOR M8000\nOUT Y0\nEND"),
    ] {
        let p = call(
            "gx_program_prepare",
            json!({"name":name,"cpu":"FX3U","il":il}),
        );
        assert_eq!(p["prepared"], true, "{p}");
    }
    for n in ["words", "aligned", "mixed"] {
        let a = call("gx_safety_audit", json!({"name":n}));
        assert_eq!(a["passed"], n == "aligned", "{a}");
        assert_eq!(a["checks"]["wordOverlap"], usize::from(n != "aligned"));
        println!(
            "word {n} passed={} overlap={} blockers={}",
            a["passed"], a["checks"]["wordOverlap"], a["blockers"]
        );
    }
    for (a, b) in [
        ("base", "changed"),
        ("base", "extra"),
        ("branches", "serial_in_branch"),
        ("plain", "series"),
        ("plain", "parallel"),
    ] {
        let r = call("gx_baseline_drift", json!({"before_name":a,"after_name":b}));
        assert_eq!(
            r["riskLevel"],
            if b == "series" || b == "serial_in_branch" {
                "low"
            } else {
                "high"
            },
            "{r}"
        );
        println!(
            "drift {a}->{b} risk={} findings={}",
            r["riskLevel"], r["findings"]
        );
    }
    for (target, addr) in [("extra", "Y0"), ("plain", "Y0"), ("plain", "Y5")] {
        let a = call(
            "gx_safety_audit",
            json!({"name":target,"critical_outputs":[addr],"estop_devices":["X7"],"mutex_pairs":[[addr,"Y1"]]}),
        );
        assert_eq!(a["passed"], false, "{a}");
        if addr == "Y5" {
            assert!(a["coverage"]["unresolved"]
                .as_array()
                .unwrap()
                .contains(&json!("Y5")));
        }
        println!(
            "audit {target} {addr} passed={} blockers={} checks={}",
            a["passed"], a["blockerCount"], a["checks"]
        );
    }
    for csv in [
        "device,direction\nX0,input\nY0,output\nY5,output",
        "device,direction\nX0,typo\nY0,output",
    ] {
        let v = call("gx_io_table_check", json!({"name":"plain","io_csv":csv}));
        assert_eq!(v["consistent"], false, "{v}");
        println!("io consistent={} counts={}", v["consistent"], v["counts"]);
    }
    let valid = call(
        "gx_io_table_check",
        json!({"name":"plain","spare_devices":["Y5"],"io_csv":"device,direction\nX0,input\nY0,output\nY5,output"}),
    );
    assert_eq!(valid["consistent"], true, "{valid}");
    let path = tmp.path().join("audit.zip");
    let a = call(
        "gx_safety_audit",
        json!({"name":"base","estop_devices":["X7"]}),
    );
    let out = call("gx_handover_export", json!({"name":"base","path":path}));
    assert_eq!(out["ok"], true, "{out}");
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let mut read = |file: &str| {
        let mut s = String::new();
        zip.by_name(file).unwrap().read_to_string(&mut s).unwrap();
        serde_json::from_str::<Value>(&s).unwrap()
    };
    let report = read("静态检查.json");
    let ev = read("归档证据.json");
    assert_eq!(a["passed"], false);
    assert_eq!(report["safetyAudit"]["passed"], false);
    assert_eq!(ev[0]["result"], report["safetyAudit"]);
    assert_eq!(out["auditSummary"]["auditId"], a["archiveEvidenceId"]);
    let checked = call("gx_handover_verify", json!({"path":path}));
    assert_eq!(checked["auditSummary"]["status"], "failed", "{checked}");
    let other = call(
        "gx_handover_export",
        json!({"name":"aligned","path":tmp.path().join("other.zip")}),
    );
    assert_eq!(other["auditSummary"]["status"], "passed", "{other}");
    let no = call(
        "gx_handover_export",
        json!({"name":"series","path":tmp.path().join("not-evaluated.zip")}),
    );
    assert_eq!(no["auditSummary"]["status"], "not_evaluated", "{no}");
    println!(
        "export auditedPass={} reportedPass={} archivedPass={} archivedCount={}",
        a["passed"],
        report["safetyAudit"]["passed"],
        ev[0]["result"]["passed"],
        ev.as_array().unwrap().len()
    );
}
