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
fn variable_description_offsets_comments_and_cpu_routing() {
    use gxw_reader::{project::Project, tokens};
    let mut p = Project::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../src/gxworks2_mcp/data/fx3u-ladder.gxw"
    ))
    .unwrap();
    for name in ["MAIN.Program.pou", "MAIN.res"] {
        let entry = p.entries.iter().find(|e| e.name == name).unwrap().clone();
        let raw = p.payload(&entry).unwrap();
        let mut modified = Vec::new();
        for label in ["变长工程名称", "Note"] {
            modified.extend_from_slice(&((label.encode_utf16().count() + 1) as u32).to_le_bytes());
            for word in label.encode_utf16().chain(Some(0)) {
                modified.extend_from_slice(&word.to_le_bytes());
            }
        }
        modified.extend_from_slice(&raw[tokens::payload_offset(&raw).unwrap() - 42..]);
        let decoded = if name == "MAIN.res" {
            tokens::main_res(&modified, &p.cpu, &p.encoding)
        } else {
            tokens::pou(&modified, &p.cpu, &p.encoding)
        };
        assert_eq!(decoded["il"], "END", "{decoded}");
    }
    let mut stream = vec![3, 0, 3, 4, 0x90, 1, 4, 66, 0x82, 62];
    stream.extend([0xd6, 0xd0].repeat(31));
    stream.extend([66, 3, 0x34, 3]);
    let fx = tokens::decode_tokens(&stream, "fx3u", "gb18030");
    assert!(fx["il"].as_str().unwrap().contains(&"中".repeat(31)));
    assert_eq!(
        tokens::decode_tokens(&stream, "FX3G", "gb18030")["decoded"],
        true
    );
    assert_eq!(
        tokens::decode_tokens(&stream, "FX3G", "gb18030")["editable"],
        false
    );
    assert_eq!(
        tokens::decode_tokens(&stream, "FX5U", "gb18030")["decoded"],
        false
    );
}

#[test]
fn chinese_network_trailer_is_decoded_only_when_complete() {
    let mut payload = vec![3, 0, 3, 4, 0x90, 1, 4, 1, 0, 0, 0, 33, 0, 0, 0];
    for code in "工位检测".encode_utf16().chain(Some(0)) {
        payload.extend_from_slice(&code.to_le_bytes());
    }
    let mut record = 1u32.to_le_bytes().to_vec();
    for _ in 0..2 {
        record.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    }
    record.extend([1, 0, 0, 0, 12, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255]);
    record.extend(payload);
    let result = gxw_reader::tokens::pou(&record, "FX3U", "gb18030");
    assert_eq!(result["il"], "LD M1\nEND", "{result}");
    record.pop();
    assert_eq!(
        gxw_reader::tokens::pou(&record, "FX3U", "gb18030")["decoded"],
        false
    );
}

#[test]
fn q_devices_keep_hexadecimal_addresses_and_separate_f_from_v() {
    for (code, label) in [
        (0x91, "SM26"),
        (0x93, "F26"),
        (0x94, "V26"),
        (0xa9, "SD26"),
        (0xa2, "DX1A"),
        (0xa3, "DY1A"),
        (0x9c, "X1A"),
        (0xa0, "B1A"),
        (0xb4, "W1A"),
        (0xb0, "ZR1A"),
    ] {
        // Exercise the operand framing only, not instruction legality for a CPU.
        let stream = [3, 0, 3, 4, code, 26, 4, 3, 0x34, 3];
        let result = gxw_reader::tokens::decode_tokens(&stream, "Q03UDV", "utf-8");
        assert_eq!(result["devices"], json!([label]), "{result}");
    }
}

#[test]
#[ignore = "requires GXW_SFC_SAMPLE with two programs"]
fn mixed_file_requires_explicit_program_selection() {
    use gxw_reader::{project::Project, read_file_program};
    use std::io::Write;
    let original = env::var("GXW_SFC_SAMPLE").unwrap();
    let mut p = Project::open(&original).unwrap();
    let mut simple = Project::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../src/gxworks2_mcp/data/fx3u-ladder.gxw"
    ))
    .unwrap();
    let name = "Block1.Program.pou";
    let entry = simple
        .entries
        .iter()
        .find(|e| e.name == "MAIN.Program.pou")
        .unwrap()
        .clone();
    let ladder = simple.payload(&entry).unwrap();
    {
        let entry = p.entries.iter().find(|e| e.name == name).unwrap();
        let mut dest = p.inner.open_stream(&entry.id).unwrap();
        dest.set_len(ladder.len() as u64).unwrap();
        dest.write_all(&ladder).unwrap();
    }
    let inner = p.inner.into_inner().into_inner();
    {
        let mut dest = p.outer.open_stream("_hdb").unwrap();
        dest.set_len(inner.len() as u64).unwrap();
        dest.write_all(&inner).unwrap();
    }
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("mixed.gxw");
    fs::write(&file, p.outer.into_inner().into_inner()).unwrap();
    let index = read_file_program(&json!({"path":file})).unwrap();
    assert_eq!(index["requiresProgram"], true, "{index}");
    let chosen = read_file_program(&json!({"path":file,"program":name})).unwrap();
    assert_eq!(chosen["body"]["il"], "END");
    let chart = read_file_program(&json!({"path":file,"program":"Block.Program.pou"})).unwrap();
    assert_eq!(chart["body"]["topologyVerified"], true);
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

#[test]
fn reads_verified_fx_positioning_header_and_compact_operands() {
    use gxw_reader::tokens::tokens;
    let operands = [
        7, 0xe8, 0x9c, 0xff, 0xff, 0xff, 7, // K-100
        4, 0xf0, 3, 4, 4, 0xa8, 100, 4, // D100Z3
        4, 0x9d, 0, 4, 4, 0x9d, 8, 4, // Y0, Y10
    ];
    for (opcode, mnemonic) in [(0x1b, "DDRVI"), (0x1d, "DDRVA")] {
        let bytes = [&[5, 0x63, 0x11, opcode, 5][..], &operands].concat();
        let (instructions, consumed, stop) = tokens(&bytes, "FX3U/FX3UC", "gb18030");
        assert_eq!(consumed, bytes.len(), "{mnemonic}: {stop:?}");
        assert_eq!(
            instructions[0].il(),
            format!("{mnemonic} K-100 D100Z3 Y0 Y10")
        );
    }
    let bytes = [&[5, 0x4c, 9, 1, 5][..], &operands[..15]].concat();
    let (instructions, consumed, stop) = tokens(&bytes, "FX3U/FX3UC", "gb18030");
    assert_eq!(consumed, bytes.len(), "{stop:?}");
    assert_eq!(instructions[0].il(), "DMOV K-100 D100Z3");
}

#[test]
fn reads_observed_fx3u_dmov_operand_forms() {
    use gxw_reader::tokens::tokens;
    let header = [5, 0x4c, 9, 1, 5];
    let destination = [4, 0xa8, 10, 4];
    for (operand, spelling) in [
        (&[7, 0xeb, 0xef, 0xbe, 0xad, 0xde, 7][..], "H0DEADBEEF"),
        (&[5, 0xeb, 0xab, 0x12, 5][..], "H12AB"),
        (&[4, 0xf1, 8, 4, 4, 0x90, 0, 4][..], "K8M0"),
        (
            &[4, 0xf1, 8, 4, 4, 0xf0, 2, 4, 4, 0x9c, 8, 4][..],
            "K8X10Z2",
        ),
        (&[4, 0xf0, 5, 4, 4, 0xc5, 200, 4][..], "C200Z5"),
        (&[4, 0xf0, 2, 4, 4, 0xc2, 0, 4][..], "T0Z2"),
    ] {
        let raw = [&header[..], operand, &destination].concat();
        let (instructions, consumed, stop) = tokens(&raw, "FX3U/FX3UC", "gb18030");
        assert_eq!(consumed, raw.len(), "{spelling}: {stop:?}");
        assert_eq!(instructions[0].il(), format!("DMOV {spelling} D10"));
    }
    for illegal in [
        [4, 0xf1, 9, 4, 4, 0x90, 0, 4], // Unobserved digit count.
        [4, 0xf1, 8, 4, 4, 0xa8, 0, 4], // A digit group cannot modify D.
        [4, 0xf0, 8, 4, 4, 0xc2, 0, 4], // Invalid Z index.
    ] {
        let raw = [&header[..], &illegal, &destination].concat();
        let (instructions, _, stop) = tokens(&raw, "FX3U/FX3UC", "gb18030");
        assert!(instructions.is_empty());
        assert!(stop.unwrap().contains("operand unreadable"));
    }
}

#[test]
#[ignore = "requires GXW_SFC_SAMPLE pointing to the verified FX3U fixture"]
fn unknown_action_keeps_the_real_chart_and_strict_writing_boundary() {
    use gxw_reader::{
        project::{sha, Project},
        sfc,
    };
    use std::io::Write;
    let path = env::var("GXW_SFC_SAMPLE").unwrap();
    let before = fs::read(&path).unwrap();
    let mut p = Project::open(&path).unwrap();
    let entry = p
        .entries
        .iter()
        .find(|entry| entry.name == "Block.Program.pou")
        .cloned()
        .unwrap();
    let raw = p.payload(&entry).unwrap();
    let known = sfc::block(&raw).unwrap();
    let source = sfc::source(&raw).unwrap();
    let (number, offset, body) = source
        .actions
        .iter()
        .find_map(|(number, action)| {
            if action.zooms.len() != 1 || action.body.len() < 4 {
                return None;
            }
            let matches: Vec<_> = raw
                .windows(action.body.len())
                .enumerate()
                .filter_map(|(offset, data)| (data == action.body).then_some(offset))
                .collect();
            (matches.len() == 1).then(|| (*number, matches[0], action.body.as_slice()))
        })
        .unwrap();
    let mut annotated = body.to_vec();
    annotated.extend([6, 0x82, 2, 0xd6, 0xd0, 6]);
    let candidate =
        sfc::editor_candidate(&raw, true, number, Some(&annotated), None, "gb18030").unwrap();
    let chart = sfc::block_with_encoding(&candidate, "gb18030").unwrap();
    assert_eq!(chart["transitions"], known["transitions"]);
    assert!(chart["steps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["il"].as_str().is_some_and(|il| il.contains('中'))));
    assert!(sfc::source_encoded(&candidate, "utf-8").is_err());
    let mut altered = raw.clone();
    altered[offset + 1] = 0xfe;
    let report = sfc::block(&altered).expect("retains the unchanged SFC chart");
    assert_eq!(report["topologyVerified"], true, "{report}");
    assert_eq!(report["sourceReadback"], false, "{report}");
    assert_eq!(report["transitions"], known["transitions"]);
    let steps = report["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 10);
    let step = steps.iter().find(|step| step["action"] == number).unwrap();
    assert!(step["il"].is_null(), "{step}");
    assert_eq!(step["bodyRead"]["status"], "opaque");
    assert_eq!(step["bodyRead"]["stopOffset"], 0);
    assert_eq!(
        step["bodyRead"]["sha256"],
        sha(&altered[offset..offset + body.len()])
    );
    assert!(
        sfc::source(&altered).is_err(),
        "the writer still requires decoded child bodies"
    );
    p.inner
        .open_stream(&entry.id)
        .unwrap()
        .write_all(&altered)
        .unwrap();
    let inner = p.inner.into_inner().into_inner();
    {
        let mut stream = p.outer.open_stream("_hdb").unwrap();
        stream.set_len(inner.len() as u64).unwrap();
        stream.write_all(&inner).unwrap();
    }
    let tmp = tempfile::tempdir().unwrap();
    let copy = tmp.path().join("unknown-action.gxw");
    fs::write(&copy, p.outer.into_inner().into_inner()).unwrap();
    let read = run("gx_sfc_read", json!({"path":copy}));
    assert_eq!(read["sourceReadback"], false, "{read}");
    assert_eq!(read["topologyVerified"], true, "{read}");
    assert_eq!(read["blocks"][0]["steps"].as_array().unwrap().len(), 10);
    assert_eq!(read["blocks"][1]["decoded"], true);
    let inventory = run("gx_gxw_inventory", json!({"path":copy}));
    let entry = inventory["programStructure"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Block.Program.pou")
        .unwrap();
    assert_eq!(entry["decode"]["decoded"], false, "{entry}");
    assert_eq!(entry["decode"]["topologyVerified"], true, "{entry}");
    altered[offset + body.len()] = 2;
    assert!(
        sfc::block(&altered).is_err(),
        "malformed child trailer remains a structural error"
    );
    assert_eq!(fs::read(path).unwrap(), before);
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
