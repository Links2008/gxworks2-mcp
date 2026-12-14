use gx_author::{parse_il, rung_instructions, validate_instructions, Instruction};
use serde_json::json;

#[test]
fn simultaneous_states_gate_the_output_and_ret_terminates_the_scope() {
    let temp = tempfile::tempdir().unwrap();
    let ws = gx_author::Workspace::new(temp.path());
    let il = "STL S29\nSTL S49\nLD X3\nOUT M10\nSTL S60\nLD X4\nOUT M11\nRET\nLD X0\nOUT M12\nEND";
    let created = ws
        .call(
            "gx_program_create",
            &json!({"name":"sequence","cpu":"FX3U","il":il}),
        )
        .unwrap()
        .unwrap();
    assert!(created["error"].is_null(), "{created}");
    for (first, second, input, expect) in [
        (0, 0, 1, false),
        (0, 1, 1, false),
        (1, 0, 1, false),
        (1, 1, 0, false),
        (1, 1, 1, true),
    ] {
        let v=ws.call("gx_diagnose_output",&json!({"name":"sequence","device":"M10","snapshot":{"S29":first,"S49":second,"X3":input,"M10":0}})).unwrap().unwrap();
        assert_eq!(v["writers"][0]["condition"], expect, "{v}");
    }
    let v = gx_author::ladder_preview(&parse_il(il).unwrap(), 0, 20).unwrap();
    let rows = v["rungs"].as_array().unwrap();
    assert_eq!(
        rows.iter().find(|r| r["output"] == "OUT M11").unwrap()["logic"],
        "(S60 & X4)"
    );
    assert_eq!(
        rows.iter().find(|r| r["output"] == "OUT M12").unwrap()["logic"],
        "X0"
    );
}
#[test]
fn zero_operands_label_and_case_round_trip() {
    let program = parse_il("P0:\nNOP\nWDT\nld x0\nout y0\nEND").unwrap();
    assert_eq!(program[0].label.as_deref(), Some("P0"));
    assert_eq!(program[3].body(), "LD X0");
    assert_eq!(program[4].body(), "OUT Y0");
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    let (files, _, _) =
        gx_author::workspace::staged_program(&root, "sample", "FX3U", "sample", &program).unwrap();
    let text = &files.iter().find(|f| f.0 == "program.il").unwrap().1;
    assert_eq!(
        parse_il(std::str::from_utf8(text).unwrap()).unwrap(),
        program
    );
}

#[test]
fn csv_headers_and_index_limits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("codes.csv");
    let il = parse_il("LD X0\nOUT Y0\nEND").unwrap();
    for (locale, encoding) in [("zh", encoding_rs::GB18030), ("ja", encoding_rs::SHIFT_JIS)] {
        let b = gx_author::csvio::encode(&il, "MAIN", "FX3U", locale).unwrap();
        let (s, _, bad) = encoding_rs::UTF_16LE.decode(&b);
        assert!(!bad);
        let (raw, _, bad) = encoding.encode(&s);
        assert!(!bad);
        std::fs::write(&path, &raw).unwrap();
        let decoded = gx_author::csvio::read(&path).unwrap().0;
        assert_eq!(decoded[1].body(), "OUT Y0");
    }
    for reg in ["Z99", "V20"] {
        let p = parse_il(&format!("LD X0\nMOV K0 {reg}\nEND")).unwrap();
        assert_eq!(validate_instructions(&p, "FX3U")["ok"], false);
    }
}

#[test]
fn missing_targets_return_an_error() {
    for op in [
        "CJ", "CJP", "SCJ", "JMP", "CALL", "CALLP", "STL", "LD", "LDD=",
    ] {
        let p = [
            Instruction::new(op, vec![]),
            Instruction::new("END", vec![]),
        ];
        assert_eq!(validate_instructions(&p, "fx3u")["ok"], false, "{op}");
    }
}

#[test]
fn structured_fx_lowercase_and_counter_width() {
    let p = rung_instructions(&[
        json!({"logic":{"and":["x0",{"not":"x1"}]},"out":"c200","preset":"k80000"}),
        json!({"logic":"x2","instruction":"mov","operands":["k100","d10"]}),
    ])
    .unwrap();
    assert_eq!(p[1].body(), "ANI X1");
    assert_eq!(p[2].body(), "OUT C200 K80000");
    assert_eq!(p[4].body(), "MOV K100 D10");
    assert!(rung_instructions(&[json!({"logic":"x0","out":"c199","preset":"K80000"})]).is_err());
    let p = parse_il("ld x377\nout y377\nEND").unwrap();
    assert_eq!(validate_instructions(&p, "fx3u")["warnings"], 0);
}

#[test]
fn impact_groups_hexadecimal_registers_without_staging_a_project() {
    use gx_author::workspace::ProgramSnapshot;
    let scratch = tempfile::tempdir().unwrap();
    let mut ws = gx_author::Workspace::new(scratch.path());
    // Check the classifier independently of native CPU/instruction support.
    for (name, val) in [("old", 1), ("new", 2)] {
        ws.bind_snapshot(
            name,
            ProgramSnapshot {
                cpu: "FX3U".into(),
                instructions: parse_il(&format!(
                    "LD X0\nMOV K{val} W1C\nLD X1\nMOV K{val} ZR1A\nEND"
                ))
                .unwrap(),
                comments: Default::default(),
                chart: None,
            },
        );
    }
    let report = ws
        .call(
            "gx_change_impact",
            &json!({"before_name":"old","after_name":"new"}),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        report["affectedRegisters"],
        json!(["W1C", "ZR1A"]),
        "{report}"
    );
    assert_eq!(report["registersToReview"], json!(["W1C", "ZR1A"]));
    assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 0);
}

#[test]
fn transition_only_changes_report_steps_and_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = gx_author::Workspace::new(dir.path());
    for (name, condition) in [("before", "LD X0"), ("after", "LD X1")] {
        ws.bind_snapshot(name,gx_author::workspace::ProgramSnapshot{
            cpu:"FX3U".into(),instructions:parse_il("STL S0\nSTL S300\nLD X5\nOUT Y0\nRET\nEND").unwrap(),
            comments:Default::default(),chart:Some(json!({"steps":[{"number":0,"state":"S0","il":""},{"number":1,"state":"S300","il":"LD X5\nOUT Y0"}],
            "transitions":[{"source":0,"transition":0,"target":1,"whenIl":condition}]}))
        });
    }
    let v = ws
        .call(
            "gx_change_impact",
            &json!({"before_name":"before","after_name":"after"}),
        )
        .unwrap()
        .unwrap();
    assert_eq!(v["affectedSteps"], json!(["S0", "S300"]), "{v}");
    assert_eq!(v["affectedOutputs"], json!(["Y0"]));
    assert_eq!(v["codeChanged"], true);
    assert_eq!(v["analysisComplete"], false);
    assert!(v["retestRecommendations"].as_array().unwrap().len() >= 2);
}
#[test]
fn snapshot_word_pair_and_grouped_writes() {
    let dir = tempfile::tempdir().unwrap();
    let ws = gx_author::Workspace::new(dir.path());
    let call = |name, args| ws.call(name, &args).unwrap().unwrap();
    for (il, snapshot, types, expected) in [
        (
            "LD= D0 K-5\nOUT M20\nEND",
            json!({"D0":-5,"M20":0}),
            json!({}),
            "condition_disagrees",
        ),
        (
            "LDD= D0 K65531\nOUT M20\nEND",
            json!({"D0":-5,"D1":0,"M20":0}),
            json!({}),
            "condition_disagrees",
        ),
        (
            "LDD= D0 K-70000\nOUT M20\nEND",
            json!({"D0":-70000,"M20":0}),
            json!({"D0":"int32"}),
            "condition_disagrees",
        ),
        (
            "LD X0\nMOV K1 K4M10\nEND",
            json!({"M20":0}),
            json!({}),
            "unsupported_context",
        ),
    ] {
        let created = call(
            "gx_program_create",
            json!({"name":"example","cpu":"FX3U","il":il,"overwrite":true}),
        );
        assert!(created["error"].is_null(), "{created}");
        let result = call(
            "gx_diagnose_output",
            json!({"name":"example","device":"M20","snapshot":snapshot,"snapshot_types":types}),
        );
        assert_eq!(result["status"], expected, "{result}");
    }
}
