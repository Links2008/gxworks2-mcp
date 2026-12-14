use super::*;
use crate::TEMPLATE;

fn fixture(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("template.gxw");
    fs::write(&path, TEMPLATE).unwrap();
    path
}
fn write(input: &Path, output: &Path, il: &str) -> Result<String> {
    candidate(input, output, &gx_author::parse_il(il)?, "FX3U", "")
}

#[test]
fn device_comments_guard_addresses_and_reject_existing_tables() {
    let comments =
        serde_json::json!({"X7":"启动","X10":"选择","M20":"完成","D100":"配方","S29":"一号就绪"});
    let written = with_comments(TEMPLATE.to_vec(), &comments).unwrap();
    let mut p = Project::from_bytes("sample.gxw", written.clone()).unwrap();
    assert_eq!(p.comments()["comments"], comments);
    assert!(with_comments(written, &comments).is_err());
    for bad in [
        serde_json::json!({"X8":"x"}),
        serde_json::json!({"D100Z0":"x"}),
        serde_json::json!({"M7700":"保留"}),
        serde_json::json!({"S0":"a","s00":"b"}),
        serde_json::json!({"D0":"多行\n文本"}),
        serde_json::json!({"Y0":"长".repeat(33)}),
    ] {
        assert!(with_comments(TEMPLATE.to_vec(), &bad).is_err(), "{bad}");
    }
}
#[test]
fn roundtrip_contacts_states_timers_signed_constants_and_source_comments() {
    let dir = tempfile::tempdir().unwrap();
    let template = fixture(dir.path());
    for (i, il) in [
        "LD X10\nOUT Y20\nEND",
        "LD M8002\nSET S0\nSTL S0\nOUT Y0\nLD X1\nSET S20\nSTL S20\nOUT Y1\nRET\nEND",
        "LD X0\nOUT T0 K10\nLD T0\nOUT Y0\nEND",
        "LD X0\nMOV K-10 D1000\nEND",
        "LD X0\nOUT M40  // 启动许可\nEND",
    ]
    .into_iter()
    .enumerate()
    {
        let target = dir.path().join(format!("out{i}.gxw"));
        write(&template, &target, il).unwrap();
        let mut p = open(&target).unwrap();
        let e = p
            .entries
            .iter()
            .find(|e| e.name == "MAIN.Program.pou")
            .cloned()
            .unwrap();
        let bytes = p.payload(&e).unwrap();
        let actual = tokens::pou(&bytes, "FX3U", &p.encoding);
        assert_eq!(actual["il"].as_str().unwrap().trim(), il);
        if i == 1 {
            assert!(bytes
                .windows(8)
                .any(|w| w == [4, 0x23, 2, 4, 4, 0x98, 0, 4]));
            assert!(!bytes.windows(7).any(|w| w == [3, 0x23, 3, 4, 0x98, 0, 4]));
        }
    }
    assert_eq!(fs::read(&template).unwrap(), TEMPLATE);
}

#[test]
fn cache_must_match_fresh_source_and_unrelated_stream_bytes_must_match() {
    let tmp = tempfile::tempdir().unwrap();
    let template = fixture(tmp.path());
    let path = tmp.path().join("new.gxw");
    write(&template, &path, "LD X0\nMOV K300 D55\nEND").unwrap();
    let bad = verify_saved(&path, &path).unwrap_err();
    assert!(bad.contains("MAIN.res"), "{bad}");
    let mut p = open(&path).unwrap();
    let inner = streams(&mut p.inner).unwrap();
    let outer = streams(&mut p.outer).unwrap();
    replace(&mut p.outer, "Project.gd2", b"changed").unwrap();
    fs::write(&path, p.outer.into_inner().into_inner()).unwrap();
    assert!(verify_streams(&path, &inner, &outer).is_err());
    fs::write(&path, b"invalid container").unwrap();
    assert!(verify_streams(&path, &inner, &outer).is_err());
    assert_eq!(fs::read(template).unwrap(), TEMPLATE);
}

#[test]
fn grow_then_shrink_crossing_compound_sector_boundaries() {
    let tmp = tempfile::tempdir().unwrap();
    let template = fixture(tmp.path());
    let large = tmp.path().join("large.gxw");
    let small = tmp.path().join("small.gxw");
    let mut il = (0..700)
        .map(|i| format!("LD X0\nOUT M{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    il.push_str("\nEND");
    write(&template, &large, &il).unwrap();
    write(&large, &small, "END").unwrap();
    let mut a = open(&large).unwrap();
    let mut b = open(&small).unwrap();
    let ab = streams(&mut a.inner).unwrap();
    let bb = streams(&mut b.inner).unwrap();
    let key = a
        .entries
        .iter()
        .find(|e| e.name == "MAIN.Program.pou")
        .unwrap()
        .id
        .clone();
    assert!(ab[&key].len() > 4096 && bb[&key].len() < 4096);
    assert_eq!(ab.keys().collect::<Vec<_>>(), bb.keys().collect::<Vec<_>>());
    for (k, v) in ab {
        if k != key {
            assert_eq!(v, bb[&k]);
        }
    }
    assert_eq!(fs::read(template).unwrap(), TEMPLATE);
}

#[test]
fn unknown_opcode_and_invalid_history_do_not_produce_output() {
    let tmp = tempfile::tempdir().unwrap();
    let template = fixture(tmp.path());
    let out = tmp.path().join("bad.gxw");
    assert!(write(&template, &out, "LD X0\nUNKNOWN M1\nEND").is_err());
    assert!(!out.exists());
    let row = b"<D_History><iProjectdataID>16</iProjectdataID><iFileSize>2</iFileSize></D_History>";
    assert!(history(&[row.as_slice(), row].concat(), "16", b"ab", b"c").is_err());
    assert!(history(row, "17", b"ab", b"c").is_err());
}

#[test]
fn capabilities_respect_read_and_edit_permissions() {
    use serde_json::json;
    let tmp = tempfile::tempdir().unwrap();
    let path = fixture(tmp.path());
    for flag in ["bDataEdit", "bReadPermission"] {
        let mut project = Project::from_bytes(path.to_str().unwrap(), TEMPLATE.to_vec()).unwrap();
        let permissions =
            String::from_utf8(stream(&mut project.outer, "dataprotection.xml").unwrap()).unwrap();
        let changed = permissions.replace(
            &format!("<{flag}>true</{flag}>"),
            &format!("<{flag}>false</{flag}>"),
        );
        assert_ne!(changed, permissions);
        replace(&mut project.outer, "dataprotection.xml", changed.as_bytes()).unwrap();
        let bytes = project.outer.into_inner().into_inner();
        fs::write(&path, &bytes).unwrap();
        let args = json!({"path":path});
        let caps = crate::call("gx_gxw_capabilities", &args).unwrap().unwrap();
        assert_eq!(caps["ok"], true, "{caps}");
        let main = caps["programs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "MAIN.Program.pou")
            .unwrap();
        if flag == "bDataEdit" {
            assert_eq!(main["readStatus"], "complete", "{main}");
            assert!(main["previewReason"].is_string());
        } else {
            assert_eq!(main["readStatus"], "restricted", "{main}");
            assert!(main["readTool"].is_null());
        }
        assert!(main["previewTool"].is_null() && main["save"].is_null());
        let review = crate::call("gx_gxw_patch_preview", &args).unwrap().unwrap();
        assert_eq!(review["ok"], false, "{review}");
        assert!(review["instructions"].is_null());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}
