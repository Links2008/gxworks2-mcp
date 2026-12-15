use super::*;
#[test]
#[ignore = "requires GXWORKS2_SFC_TEST_TEMPLATE"]
fn edited_block_permits_only_the_compile_flag() {
    let mut p = Project::open(&std::env::var("GXWORKS2_SFC_TEST_TEMPLATE").unwrap()).unwrap();
    let entry = p
        .entries
        .iter()
        .find(|e| e.name == "Block.Program.pou")
        .unwrap()
        .clone();
    let mut before = p.payload(&entry).unwrap();
    let at = source_encoded(&before, &p.encoding).unwrap().header.len() - 4;
    before[at..at + 4].fill(0);
    let mut after = before.clone();
    after[at] = 1;
    assert!(only_conversion_flag(&before, &after, &p.encoding));
    assert!(!only_conversion_flag(&after, &before, &p.encoding));
    after[at] = 2;
    assert!(!only_conversion_flag(&before, &after, &p.encoding));
    after[at] = 1;
    after[at + 4] ^= 1;
    assert!(!only_conversion_flag(&before, &after, &p.encoding));
}
fn example() -> Value {
    serde_json::from_str(include_str!("../tests/fixtures/native-sequence.json")).unwrap()
}

#[test]
fn jump_symbol_uses_fx_state_even_when_step_ordinal_is_zero() {
    let g = graph(&json!({"steps":[
        {"state":"S4","transitions":[{"to":"S24","when":"M104"}]},
        {"state":"S24","transitions":[{"to":"S4","when":"M114"}]}
    ]}))
    .unwrap();
    let jump = g.blocks[0]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["type"] == 15)
        .unwrap();
    assert_eq!(jump["number"], 4);
    assert_eq!(g.edges[1], (1, 1, 0));
}
#[test]
fn layout_preserves_transition_priority_and_jump_targets() {
    let g = graph(&example()).unwrap();
    assert_eq!(g.states, [0, 20, 21, 22, 30, 31]);
    assert_eq!(g.edges.len(), 8);
    assert_eq!(g.edges[1], (1, 1, 0));
    let steps = g.blocks[0]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == "step")
        .count();
    assert_eq!(steps, 9);
}
#[test]
fn refuses_ambiguous_fields_invalid_rungs_and_excessively_nested_inputs() {
    for mode in 0..5 {
        let mut spec = example();
        match mode {
            0 => spec["parallel"] = true.into(),
            1 => spec["steps"][0]["actions"] = Value::Null,
            2 => spec["steps"][0]["transitions"][0]["priority"] = 1.into(),
            3 => spec["steps"][0]["actions"] = json!([{"out":"Y0\nOUT Y1"}]),
            _ => {
                let mut nested = json!("X0");
                for _ in 0..32 {
                    nested = json!({"and":[nested]});
                }
                spec["reset"] = nested;
            }
        }
        assert!(graph(&spec).is_err(), "accepted malformed input {mode}");
    }
}
#[test]
fn recovered_edges_require_continuity_and_the_requested_binding() {
    let g = Graph {
        states: vec![0],
        edges: vec![(0, 0, 0)],
        blocks: vec![],
        notes: BTreeMap::new(),
    };
    let mut cells = json!([{"x":0,"y":0,"type":26,"substep":0,"number":0,"result":1},
        {"x":0,"y":1,"number":0,"result":2},{"x":0,"y":2,"number":0,"branch":3,"result":3},
        {"x":0,"y":3,"type":15,"number":0,"result":1}]);
    verify_graph(&g, &cells).unwrap();
    cells.as_array_mut().unwrap().pop();
    assert!(verify_graph(&g, &cells).is_err());
}

// A clean GX Works2-created template is required. This fixture builder is
// intentionally test-only: it populates already registered, empty chart slots.
#[test]
#[ignore = "needs an isolated FX3U test template made by GX Works2 1.620"]
fn populate_native_charts() -> Result<()> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let input = std::env::var("GXW_EMPTY_CHARTS").expect("GXW_EMPTY_CHARTS");
    let target = new_target(&std::env::var("GXW_TEST_OUTPUT").unwrap())?;
    let mut p = Project::open(&input)?;
    let count = p
        .entries
        .iter()
        .filter(|e| !e.scrap && e.kind() == "pou")
        .count();
    assert!((3..=6).contains(&count));
    let order = gxw_reader::sfc::task_order(&mut p)?;
    assert_eq!(order.len(), count);
    assert_eq!(p.cpu, "FX3U/FX3UC");
    let mut blocks = vec![];
    let mut startup = vec![];
    let mut frame = String::new();
    for i in 0..count {
        let name = if i == 0 {
            "Block".to_owned()
        } else {
            format!("Block{i}")
        };
        let entry = p
            .entries
            .iter()
            .find(|e| !e.scrap && e.name == format!("{name}.Program.pou"))
            .unwrap()
            .clone();
        assert_eq!(order[i], entry.name);
        let data = p.payload(&entry)?;
        if i >= 2 {
            // Unconverted charts freshly created in the 1.620 editor.
            assert_eq!(data.get(70..74), Some(&[1u8, 0, 0, 0][..]));
        }
        if i < 2 {
            let src = source_encoded(&data, &p.encoding)?;
            let bytes = &data[src.header.len() + 8..][..16 + src.graph.len() + src.cache.len()];
            if i == 0 {
                frame = STANDARD.encode(bytes);
            } else {
                blocks.push(json!({"name":name,"tokens":SCAN,"graphTemplate":STANDARD.encode(bytes),"actionNumbers":[0],"bodies":[]}));
                continue;
            }
        }
        let k = if i == 0 { 0 } else { i - 1 };
        let start = format!("S{k}");
        let work = format!("S{}", 20 + k);
        let plan = graph(&json!({"steps":[
            {"state":start,"actions":[],"transitions":[{"to":work,"when":format!("M{}",100+k)}]},
            {"state":work,"actions":[{"out":format!("M{}",20+k),"logic":format!("M{}",200+k)}],"transitions":[{"to":start,"when":format!("M{}",110+k)}]}
        ]}))?;
        let mut b = plan.blocks[0].clone();
        b["name"] = json!(name);
        b["graphTemplate"] = json!(frame);
        blocks.push(b);
        startup.push(Instruction::new("LD", vec!["M8002".into()]));
        startup.push(Instruction::new("SET", vec![start]));
    }
    blocks[1]["bodies"] = json!([{"kind":"action","number":0,"body":encode(&startup)?},{"kind":"transition","number":0,"body":""}]);
    fs::copy(&input, dir.path().join("input.gxw")).unwrap();
    let root = runtime::installation("")?;
    let reply = runtime::call(
        &root,
        &json!({"projectDirectory":dir.path(),"blocks":blocks}),
    )?;
    assert_eq!(reply["ok"], true, "{reply}");
    println!("{}", reply["project"]);
    let out = dir.path().join("output.gxw");
    let mut saved = Project::open(out.to_str().unwrap())?;
    let entry = saved
        .entries
        .iter()
        .find(|e| !e.scrap && e.name == "MAIN.res")
        .unwrap()
        .clone();
    let res = saved.payload(&entry)?;
    let program = byte_field(&reply["program"])?;
    let size = u32::from_le_bytes(res[54..58].try_into().unwrap()) as usize;
    assert_eq!(size, program.len());
    assert_eq!(&res[58..58 + size], program);
    let bytes = fs::read(out).unwrap();
    let hdb = project::stream(&mut saved.outer, "_hdb")?;
    let reopen = runtime::reopen(&root, dir.path(), &bytes, &hdb)?;
    println!("reopen {}", reopen);
    publish(&target, &bytes)?;
    Ok(())
}

#[test]
fn preview_binds_resolved_installation_not_argument_presence() {
    let Ok(selected) = runtime::installation("") else {
        return;
    };
    let mut request = json!({"transition_edit":{"block":"Block.Program.pou","transition_number":1,"when":"M100"}});
    let hash = preview_id(&request, "source");
    request["installation_root"] = json!(selected);
    assert_eq!(preview_id(&request, "source"), hash);
    request["installation_root"] = json!(selected.join("missing-test-installation"));
    assert_ne!(preview_id(&request, "source"), hash);
}

#[test]
fn action_il_is_a_fragment_and_keeps_notes_out_of_native_bytes() {
    let (body, notes) = action_il("LD M8340\nDMOV H12345 D12 // 记录值").unwrap();
    assert_eq!(notes[0]["comment"], "记录值");
    assert_eq!(
        body_il(&token::encode(&body, "utf-8").unwrap()).unwrap(),
        "LD M8340\nDMOV H12345 D12"
    );
    for text in [
        "",
        "// blank",
        "LD X0",
        "LD X0\nOUT M1\nEND",
        "STL S1\nOUT M1\nRET",
        "LD X0\nCJ P1",
        "LD X8\nOUT M1",
        "LD X0\nMOV K8M0 D0",
    ] {
        assert!(action_il(text).is_err(), "{text}");
    }
}

#[test]
#[ignore = "requires a populated 3..6 block sample and the local x86 GX Works2 bridge"]
fn existing_multi_block_scan_in_third_slot() {
    let path = std::env::var("GXW_MULTIBLOCK_SAMPLE").unwrap();
    let mut p = Project::open(&path).unwrap();
    let order = gxw_reader::sfc::task_order(&mut p).unwrap();
    assert!((3..=6).contains(&order.len()));
    let entries: Vec<_> = order
        .iter()
        .map(|name| p.entries.iter().find(|e| e.name == *name).unwrap().clone())
        .collect();
    let mut history = project::stream(&mut p.outer, "history.xml").unwrap();
    // Synthetic fixture only. Swap bodies while retaining each registration and header.
    let a = p.payload(&entries[1]).unwrap();
    let b = p.payload(&entries[2]).unwrap();
    // Use a marker-only scan action. The original startup SETs depend on the template's state assignments.
    let marker =
        token::encode(&gx_author::parse_il("LD M8002\nOUT M501").unwrap(), "utf-8").unwrap();
    let scan =
        gxw_reader::sfc::editor_candidate(&a, true, 0, Some(&marker), None, &p.encoding).unwrap();
    let ha = source_encoded(&a, &p.encoding).unwrap().header.len();
    let hb = source_encoded(&b, &p.encoding).unwrap().header.len();
    for (id, old, new) in [
        (&entries[1].id, &a, [&a[..ha], &b[hb..]].concat()),
        (&entries[2].id, &b, [&b[..hb], &scan[ha..]].concat()),
    ] {
        history = project::history(&history, id, old, &new).unwrap();
        project::replace(&mut p.inner, id, &new).unwrap();
    }
    assert!(compiled_blocks(&mut p).is_err(), "stale MAIN.res");
    let mut code = vec![5, 108, 1, 0, 5];
    for (i, e) in entries.iter().enumerate() {
        gxw_reader::sfc::append_fx_block(&mut code, i, &p.payload(e).unwrap(), &p.encoding)
            .unwrap();
    }
    code.extend_from_slice(&[5, 108, 1, 1, 5, 3, 0x34, 3]);
    let main = p
        .entries
        .iter()
        .find(|e| e.name == "MAIN.res")
        .unwrap()
        .clone();
    let mut res = p.payload(&main).unwrap();
    let off = gxw_reader::tokens::payload_offset(&res).unwrap();
    let was = res.clone();
    let len = gxw_reader::project::word(&res, off).unwrap();
    res[off..off + 4].copy_from_slice(&(code.len() as u32).to_le_bytes());
    res.splice(off + 4..off + 4 + len, code);
    history = project::history(&history, &main.id, &was, &res).unwrap();
    project::replace(&mut p.inner, &main.id, &res).unwrap();
    project::replace(&mut p.outer, "_hdb", &p.inner.into_inner().into_inner()).unwrap();
    project::replace(&mut p.outer, "history.xml", &history).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("scan3.gxw");
    fs::write(&input, p.outer.into_inner().into_inner()).unwrap();
    let mut req = json!({"template_path":input,"path":tmp.path().join("saved.gxw"),"confirm":true,
        "action_edit":{"block":order[1],"action_number":21,"il":"LD M320\nDMOV H12345 D120\nLD M8340\nOUT M321"}});
    let plan = preview_write(&req).unwrap();
    req["source_sha256"] = plan["sourceSha256"].clone();
    req["preview_id"] = json!(preview_id(&req, plan["sourceSha256"].as_str().unwrap()));
    let result = crate::call("gx_sfc_write", &req).unwrap().unwrap();
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["blockSummary"][2]["scanBlock"], true);
    assert_eq!(result["nativeProjectCompile"]["reopenStatus"], "verified");
    assert_eq!(result["nativeProjectCompile"]["errors"], 0);
    assert_eq!(result["nativeProjectCompile"]["warnings"], 0);
    let diff = result["compiledBlockDiff"].as_array().unwrap();
    assert_eq!(diff.len(), order.len());
    for (i, row) in diff.iter().enumerate() {
        assert_eq!(row["changed"], i == 1);
    }
}
