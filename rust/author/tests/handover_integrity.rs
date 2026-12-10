use gx_author::Workspace;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read, Write},
    path::Path,
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

const IL: &[u8] = b"LD X0\nOUT Y0\nEND";
const MANIFEST: &str = "归档清单.json";
type Members = BTreeMap<String, Vec<u8>>;

fn call(workspace: &Workspace, tool: &str, args: Value) -> Value {
    workspace.call(tool, &args).unwrap().unwrap()
}

fn fixture() -> (tempfile::TempDir, Workspace, Members) {
    let temp = tempfile::tempdir().unwrap();
    let ws = Workspace::new(temp.path().join("workspace"));
    let result = call(
        &ws,
        "gx_program_prepare",
        json!({"name":"demo","cpu":"FX3U","il":std::str::from_utf8(IL).unwrap()}),
    );
    assert_eq!(result["prepared"], true, "{result}");
    let bundle = temp.path().join("有效.zip");
    let result = call(
        &ws,
        "gx_handover_export",
        json!({"name":"demo","path":bundle}),
    );
    assert_eq!(result["ok"], true, "{result}");
    let verify = call(&ws, "gx_handover_verify", json!({"path":bundle}));
    assert_eq!(verify["checkedFiles"], 10, "{verify}");
    assert_eq!(verify["workspaceMatch"], Value::Null);
    let mut zip = ZipArchive::new(fs::File::open(&bundle).unwrap()).unwrap();
    let mut members = BTreeMap::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        members.insert(entry.name().to_owned(), bytes);
    }
    (temp, ws, members)
}

fn zip_bytes(members: &Members) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    // Put the program first so the limit test can detect eager decompression.
    let mut entries: Vec<_> = members.iter().collect();
    entries.sort_by_key(|(name, _)| *name != "程序.il");
    for (name, contents) in entries {
        let method = if contents.len() > 1024 {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        };
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(method),
        )
        .unwrap();
        zip.write_all(contents).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn reject(ws: &Workspace, temp: &Path, bytes: &[u8]) -> Value {
    let path = temp.join("待核验.zip");
    fs::write(&path, bytes).unwrap();
    let response = call(ws, "gx_handover_verify", json!({"path":path}));
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(response["readOnly"], true);
    assert_eq!(fs::read(path).unwrap(), bytes);
    response
}

fn replace_all(data: &mut [u8], from: &[u8], to: &[u8]) -> usize {
    assert_eq!(from.len(), to.len());
    let starts: Vec<_> = data
        .windows(from.len())
        .enumerate()
        .filter_map(|(i, w)| (w == from).then_some(i))
        .collect();
    for &i in &starts {
        data[i..i + from.len()].copy_from_slice(to);
    }
    starts.len()
}

#[test]
fn missing_members_duplicate_paths_crc_and_truncation_are_rejected() {
    let (temp, ws, original) = fixture();
    for name in ["I_O清单.csv", MANIFEST] {
        let mut invalid = original.clone();
        assert!(invalid.remove(name).is_some());
        reject(&ws, temp.path(), &zip_bytes(&invalid));
    }
    let mut extra = original.clone();
    extra.insert("../escape".into(), vec![1]);
    reject(&ws, temp.path(), &zip_bytes(&extra));
    let mut duplicate = original.clone();
    duplicate.insert("程序.sl".into(), b"END".to_vec());
    let mut encoded = zip_bytes(&duplicate);
    assert_eq!(
        replace_all(&mut encoded, "程序.sl".as_bytes(), "程序.il".as_bytes()),
        2
    );
    reject(&ws, temp.path(), &encoded);

    let mut encoded = zip_bytes(&original);
    assert_eq!(replace_all(&mut encoded, IL, b"LD X9\nOUT Y0\nEND"), 1);
    reject(&ws, temp.path(), &encoded);
    reject(&ws, temp.path(), &encoded[..encoded.len() - 20]);
}

#[test]
fn rehashing_members_does_not_hide_wrong_program_or_evidence_versions() {
    let (temp, ws, original) = fixture();
    for (name, contents) in [
        (
            "程序信息.json",
            serde_json::to_vec(&json!({"project":"demo","cpu":"Q","programSha256":"0".repeat(64)}))
                .unwrap(),
        ),
        (
            "归档证据.json",
            serde_json::to_vec(
                &json!([{"cpu":"FX3U","programSha256":"0".repeat(64),"result":{"ok":true}}]),
            )
            .unwrap(),
        ),
        ("程序.il", b"LD X2\nOUT Y0\nEND".to_vec()),
    ] {
        let mut changed = original.clone();
        changed.insert(name.into(), contents);
        let mut manifest: Value = serde_json::from_slice(&changed[MANIFEST]).unwrap();
        if name == "归档证据.json" {
            manifest["evidenceCount"] = json!(1);
        }
        manifest["files"] = Value::Object(
            changed
                .iter()
                .filter(|(key, _)| *key != MANIFEST)
                .map(|(key, bytes)| (key.clone(), json!(format!("{:x}", Sha256::digest(bytes)))))
                .collect(),
        );
        changed.insert(MANIFEST.into(), serde_json::to_vec(&manifest).unwrap());
        reject(&ws, temp.path(), &zip_bytes(&changed));
    }
}

#[test]
fn size_limit_preflights_all_members_before_crc_validation() {
    let (temp, ws, mut original) = fixture();
    original.insert("交付说明.txt".into(), vec![b'x'; 16 * 1024 * 1024]);
    let mut encoded = zip_bytes(&original);
    assert_eq!(replace_all(&mut encoded, IL, b"LD X9\nOUT Y0\nEND"), 1);
    let response = reject(&ws, temp.path(), &encoded);
    assert!(
        response["error"]
            .as_str()
            .unwrap()
            .contains("展开资料超过16MiB"),
        "{response}"
    );
}
