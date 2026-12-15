use gx_author::{parse_il, validate_instructions, Workspace};
use serde_json::{json, Value};

fn run(ws: &Workspace, name: &str, args: Value) -> Value {
    ws.call(name, &args).unwrap().unwrap()
}
fn create(ws: &Workspace, name: &str, il: &str) {
    let v = run(
        ws,
        "gx_program_create",
        json!({"name":name,"cpu":"FX3U","il":il}),
    );
    assert!(v["error"].is_null(), "{v}");
}

#[test]
fn motion_does_not_block_independent_diagnostics() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace::new(tmp.path());
    let il = include_str!("../../native-host/tests/fixtures/fx-parallel.il");
    create(&ws, "before", il);
    create(&ws, "after", &il.replace("K70000", "K72000"));
    for (target, snapshot) in [
        ("M60", json!({"M8000":1,"S60":1,"X5":0,"M60":0})),
        ("Y0", json!({"M8000":1,"S20":1,"M100":0,"Y0":0})),
    ] {
        let d = run(
            &ws,
            "gx_diagnose_output",
            json!({"name":"before","device":target,"snapshot":snapshot}),
        );
        assert_eq!(d["status"], "blocked", "{d}");
        assert_eq!(d["unsupportedInstructions"], json!([]));
    }
    let impact = run(
        &ws,
        "gx_change_impact",
        json!({"before_name":"before","after_name":"after"}),
    );
    assert_eq!(impact["affectedDevices"], json!(["Y0", "Y4"]), "{impact}");
    assert_eq!(impact["analysisComplete"], true);
    assert_eq!(impact["indexedReferences"], json!(["D100Z0"]));
    let seq = run(
        &ws,
        "gx_program_read",
        json!({"name":"before","include":"sfc"}),
    );
    let steps = seq["sfc"]["steps"].as_array().unwrap();
    for (name, mnemonic) in [("S0", "MOV"), ("S20", "DDRVI"), ("S40", "DZRN")] {
        let step = steps.iter().find(|v| v["state"] == name).unwrap();
        assert!(step["actions"][0]["instruction"]
            .as_str()
            .unwrap()
            .starts_with(mnemonic));
    }
    for name in ["S29", "S49"] {
        let step = steps.iter().find(|v| v["state"] == name).unwrap();
        assert_eq!(
            step["transitions"][0]["requiresStates"],
            json!(["S29", "S49"])
        );
    }
}

#[test]
fn interval_writes_include_pulse_and_group_forms() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace::new(tmp.path());
    create(&ws,"ranges","LD X0\nZRSTP M0 M31\nLD X1\nBMOVP D0 K4M32 K2\nLD X2\nFMOVP K0 K4M64 K4\nLD X3\nDSZR X2 X3 Y1 Y5\nLD X4\nDFROMP K0 K1 D100 K1\nEND");
    for name in [
        "M0", "M7", "M31", "M32", "M63", "M64", "M127", "Y1", "Y5", "D100", "D101",
    ] {
        let result = run(&ws, "gx_where_used", json!({"name":"ranges","device":name}));
        assert_eq!(result["sites"][0]["kind"], "W", "{name} {result}");
    }
    for (name, status) in [
        ("M14", "history_required"),
        ("M39", "unsupported_context"),
        ("M117", "unsupported_context"),
        ("M128", "no_writer"),
    ] {
        let diagnostic = run(
            &ws,
            "gx_diagnose_output",
            json!({"name":"ranges","device":name,"snapshot":{(name):0,"M8000":1,"X0":1,"X1":1,"X2":1}}),
        );
        assert_eq!(diagnostic["status"], status, "{name} {diagnostic}");
    }
}

#[test]
fn fx_limits_apply_in_workspace() {
    for sample in [
        "MOV K8M0 D210",
        "MOV D8000Z0 D10",
        "MOV K4X378 D0",
        "MOV D100Z9 D1",
        "MOV K4Y377 D2",
        "MOV K4M7679 D0",
    ] {
        let v = validate_instructions(&parse_il(&format!("LD X0\n{sample}\nEND")).unwrap(), "FX3U");
        assert_eq!(v["ok"], false, "{sample} {v}");
    }
    for op in ["AND", "ANI", "OR", "ORI"] {
        let v = validate_instructions(
            &parse_il(&format!("STL S0\n{op} X0\nOUT Y0\nRET\nEND")).unwrap(),
            "FX3U",
        );
        assert_eq!(v["ok"], false, "{v}");
    }
    for n in [8, 9] {
        let states = (1..=n).map(|i| format!("STL S{i}\n")).collect::<String>();
        let v = validate_instructions(
            &parse_il(&format!("{states}OUT Y0\nRET\nEND")).unwrap(),
            "FX3U",
        );
        assert_eq!(v["ok"], n == 8, "{v}");
    }
    let p = parse_il("STL S29\nSTL S49\nOUT T0 K10\nLD X0\nSET S60\nSTL S60\nOUT T0 K20\nRET\nEND")
        .unwrap();
    let v = validate_instructions(&p, "FX3U").to_string();
    assert!(
        v.contains("STL_TIMER_REUSE")
            && v.contains("S29 → S60")
            && v.contains("S49 → S60")
            && !v.contains("WRITE_TIMER_COUNTER_RESET"),
        "{v}"
    );
}

#[test]
fn comparison_outputs_use_cpu_radix_and_transfer_counts_use_words() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace::new(tmp.path());
    create(&ws, "io", "LD X0\nCMP D0 D10 Y6\nLD X1\nZCP D0 D10 D20 Y17\nLD X2\nFROM K0 K1 D30 K2\nLD X3\nTOP K0 K1 D40 K2\nLD X4\nDFROMP K0 K1 D100 K2\nLD X5\nDTO K0 K1 D200 K2\nEND");
    let sites = run(&ws, "gx_where_used", json!({"name":"io"}));
    let basic = run(&ws, "gx_device_usage", json!({"name":"io"}));
    for (device, kind) in [
        ("Y6", "W"),
        ("Y7", "W"),
        ("Y10", "W"),
        ("Y20", "W"),
        ("Y21", "W"),
        ("D31", "W"),
        ("D41", "R"),
        ("D101", "W"),
        ("D102", "W"),
        ("D103", "W"),
        ("D203", "R"),
    ] {
        assert_eq!(sites["usage"][device][0]["kind"], kind, "{device} {sites}");
        // The legacy summary only lists the explicit comparison operand.
        if device.starts_with('D') || device == "Y6" {
            assert!(basic[device].is_array(), "{device} {basic}");
        }
    }
    for device in ["Y8", "Y18", "D32", "D42", "D104", "D204"] {
        assert!(
            sites["usage"][device].is_null() && basic[device].is_null(),
            "{device}"
        );
    }
    run(
        &ws,
        "gx_program_create",
        json!({"name":"q","cpu":"Q","il":"LD X0\nCMP D0 D10 Y6\nEND"}),
    );
    let q = run(&ws, "gx_where_used", json!({"name":"q","device":"Y8"}));
    assert_eq!(q["sites"][0]["kind"], "W");
}

#[test]
fn high_indexed_ranges_stay_analyzable() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace::new(tmp.path());
    let il = "LD X0\nDMOV D7999Z0 D200\nLD X1\nBMOV D7995Z0 D100 K10\nLD X2\nOUT Y0\nEND";
    create(&ws, "hi", il);
    create(&ws, "changed", &il.replace("K10", "K9"));
    let sites = run(&ws, "gx_where_used", json!({"name":"hi"}));
    assert_eq!(sites["usage"]["D7999"][0]["indexed"], true);
    assert_eq!(sites["usage"]["Z0"].as_array().unwrap().len(), 2);
    assert!(sites["usage"]["D8000"].is_null());
    assert_eq!(sites["usage"]["D109"][0]["kind"], "W");
    let d = run(
        &ws,
        "gx_diagnose_output",
        json!({"name":"hi","device":"Y0","snapshot":{"X2":0,"Y0":0}}),
    );
    assert_eq!(d["status"], "blocked", "{d}");
    let impact = run(
        &ws,
        "gx_change_impact",
        json!({"before_name":"hi","after_name":"changed"}),
    );
    assert_eq!(
        impact["indexedReferences"],
        json!(["D7995Z0", "D7999Z0"]),
        "{impact}"
    );
    assert_eq!(impact["analysisComplete"], false);
}
