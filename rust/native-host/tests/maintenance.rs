use gxw_reader::project::Project;
use serde_json::{json, Value};
use std::path::Path;

fn build(args: Value) -> Value {
    gx_native_host::call("gx_build_ladder", &args)
        .unwrap()
        .unwrap()
}
fn payload(path: &Path) -> Vec<u8> {
    let mut p = Project::open(path.to_str().unwrap()).unwrap();
    let e = p
        .entries
        .iter()
        .find(|e| e.name == "MAIN.Program.pou")
        .unwrap()
        .clone();
    let raw = p.payload(&e).unwrap();
    raw[gxw_reader::tokens::simple_frame(&raw).unwrap()].to_vec()
}

#[test]
fn native_literal_tags_and_word_resets() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("words.gxw");
    let il="LD X00\nDDRVI K70000 K2000 Y0 Y4\nLD X1\nDMOV K40000 D010\nLD X2\nMOV H1A D0\nLD X3\nMOV K+100 D2\nLD X4\nDMOV H12345 D12\nLD X5\nRST T0\nLD X6\nRST C0\nLD X7\nRST C200\nEND";
    let v = build(json!({"cpu":"FX3U","il":il,"path":file,"confirm":true,"compile_native":false}));
    assert_eq!(v["ok"], true, "{v}");
    let bytes = payload(&file);
    for tag in [
        &[7, 0xe9, 0x70, 0x11, 1, 0, 7][..],
        &[7, 0xe9, 0x40, 0x9c, 0, 0, 7],
        &[7, 0xeb, 0x45, 0x23, 1, 0, 7],
        &[4, 0x24, 2, 4, 4, 0xc2, 0, 4],
        &[4, 0x24, 2, 4, 4, 0xc5, 0, 4],
        &[4, 0x24, 3, 4, 4, 0xc5, 200, 4],
    ] {
        assert!(bytes.windows(tag.len()).any(|b| b == tag), "{tag:?}");
    }
    let mut old = bytes.clone();
    let pos = old
        .windows(7)
        .position(|v| v == [7, 0xe9, 0x70, 0x11, 1, 0, 7])
        .unwrap();
    old[pos + 1] = 0xe8;
    let read = gxw_reader::tokens::decode_tokens(&old, "FX3U", "gb18030");
    assert_eq!(read["literalWarnings"][0]["wordValue"], "K4464");
    assert_eq!(read["editable"], false);
    assert!(read["il"].as_str().unwrap().contains("DDRVI K4464"));
    let index = gx_native_host::call("gx_gxw_patch_preview", &json!({"path":file}))
        .unwrap()
        .unwrap();
    assert_eq!(index["ok"], true, "{index}");

    // Recreate the old tag in the uncompiled POU without changing stream lengths.
    let mut data = std::fs::read(&file).unwrap();
    let mut changed = 0;
    for at in 0..=data.len() - 7 {
        if data[at..at + 7] == bytes[pos..pos + 7] {
            data[at + 1] = 0xe8;
            changed += 1;
        }
    }
    assert!(changed > 0);
    let legacy = temp.path().join("legacy.gxw");
    std::fs::write(&legacy, data).unwrap();
    let opened = gxw_reader::call(
        "gx_gxw_open",
        &json!({"path":legacy,"import_into":"legacy-review","program":"MAIN.Program.pou"}),
    )
    .unwrap()
    .unwrap();
    assert!(opened["decodedPrograms"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["editable"] == false && p["literalWarnings"][0]["wordValue"] == "K4464"));
    assert_eq!(opened["editable"], false, "{opened}");
    assert!(opened["importError"].as_str().unwrap().contains("截断"));
}
#[test]
fn extended_forms_accepted_by_source_preview() {
    for body in [
        "DPLSV K40000 Y0 Y4",
        "DZCP K-70000 K70000 D200 M10",
        "DZCPP K-70000 K70000 D200 M10",
        "DFMOV K50000 D100 K2",
        "DFMOVP K50000 D100 K2",
        "DHSCS K40000 C235 Y0",
        "DHSCR K70000 C235 Y1",
        "DHSZ K50000 K60000 C235 M20",
        "DABS X0 Y0 D10",
        "DLIMIT K-80000 K80000 D10 D20",
        "DLIMIT K-80000 K80000 D10 K8M0",
        "DBAND K-80000 K80000 D10 K8M0",
        "DZONE K-80000 K80000 D10 K8M0",
        "DSCL K40000 D10 D20",
        "MOV K4M0Z0 D10",
        "DMOV K8M0 D20",
    ] {
        let v = build(json!({"cpu":"FX3U","dry_run":true,"il":format!("LD X0\n{body}\nEND")}));
        assert_eq!(v["ok"], true, "{body} {v}");
    }
    for body in [
        "MOV K8M0 D0",
        "DCMP K100000 K200000 K8M0",
        "MOV D8000Z0 D10",
        "DIV K70000 K1 D0",
        "DEC K80000",
    ] {
        let v = build(json!({"cpu":"FX3U","dry_run":true,"il":format!("LD X0\n{body}\nEND")}));
        assert_ne!(v["ok"], true, "{v}");
    }
    for n in [16, 17, 23] {
        let v = build(
            json!({"cpu":"FX3U","dry_run":true,"il":"LD X0\nOUT Y0\nEND","device_comments":{"T0":"计时器","C0":"计数器","Z0":"测试索引","R0":"测".repeat(n)}}),
        );
        assert_eq!(v["ok"] == true, n == 16, "{v}");
    }
}
