use gx_author::{
    build_logic, checked_ladder, ladder_preview, parse_il, usage, validate_instructions,
};
use serde_json::json;

#[test]
fn padding_is_transparent_to_branches_and_keeps_source_offsets() {
    for source in [
        "LD X0\nMPS\nAND X1\nOUT Y0\nMRD\nANI X2\nOUT Y1\nMPP\nOUT Y2\nEND",
        "LD X0\nLD X1\nOR X2\nANB\nOUT M0\nOUT M1\nLD X3\nOUT Y0\nEND",
        "STL S29\nSTL S49\nLD X0\nSET S60\nSTL S60\nOUT Y0\nRET\nEND",
        "LDI X0\nINV\nOUT M1\nEND",
    ] {
        let clean = parse_il(source).unwrap();
        let padded = parse_il(&source.replace('\n', "\nNOP // pad\n")).unwrap();
        let rows = build_logic(&clean, true).unwrap();
        let actual = build_logic(&padded, true).unwrap();
        assert_eq!(actual.len(), rows.len());
        for (a, b) in actual.iter().zip(rows) {
            assert_eq!(a.ins, b.ins);
            assert_eq!(a.steps.1, 2 * b.steps.1);
            assert_eq!(
                a.node.as_ref().map(|n| n.display(false)),
                b.node.as_ref().map(|n| n.display(false))
            );
        }
        if source.starts_with("STL") {
            let preview = ladder_preview(&padded, 0, 100).unwrap();
            assert_eq!(
                preview["sequence"]["joins"],
                json!([{"line":1,"allOf":["S29","S49"]}])
            );
        }
    }
    assert!(checked_ladder("STL S0\nNOP\nAND X1\nSET S1\nRET\nEND", None, "FX3U").is_err());
}

#[test]
fn end_stops_the_scan_but_not_raw_source_review() {
    let p = parse_il("LD X0\nOUT M0\nEND\nLD X1\nOUT Y0\nEND").unwrap();
    assert_eq!(p.len(), 6);
    assert_eq!(validate_instructions(&p, "FX3U")["ok"], false);
    let rows = build_logic(&p, true).unwrap();
    assert_eq!(rows.len(), 2);
    let sites = usage(&p, false, "FX3U").unwrap();
    assert!(sites.contains_key("M0") && !sites.contains_key("X1") && !sites.contains_key("Y0"));
    for source in [
        "LD X0\nEND",
        "LD X0\nNOP\nEND",
        "END\nEND",
        "NOP X0\nEND",
        "END Y0",
    ] {
        assert!(checked_ladder(source, None, "FX3U").is_err(), "{source}");
    }
    assert!(checked_ladder("LD X0\nOUT Y0\nEND\nNOP", None, "FX3U").is_ok());
}

#[test]
fn result_widths_and_block_lengths_cannot_cross_fx_data_banks() {
    for (op, ok) in [
        ("MUL D0 D10 D7998", true),
        ("MULP D0 D10 D7999", false),
        ("DMUL D0 D10 D7996", true),
        ("DDIVP D0 D10 D7997", false),
        ("BMOV D0 D7998 K3", false),
        ("DFMOV K1 D7996 K2", true),
        ("DFMOV K1 D7997 K2", false),
        ("DMOV D8511 D0", false),
        ("DMOV D8510 D0", true),
        ("MOV K1 D7999", true),
    ] {
        let p = parse_il(&format!("LD M8000\n{op}\nEND")).unwrap();
        let v = validate_instructions(&p, "FX3U");
        assert_eq!(v["ok"], ok, "{op}: {v}");
    }
    for op in ["MULP", "DIVP", "DMULP", "DDIVP"] {
        let p = parse_il(&format!("LD X0\n{op} D10 D12 D20Z0\nEND")).unwrap();
        let sites = usage(&p, false, "FX3U").unwrap();
        let width = if op.starts_with('D') && op != "DIVP" {
            4
        } else {
            2
        };
        for i in 0..width {
            let entry = &sites[&format!("D{}", 20 + i)][0];
            assert_eq!(entry["kind"], "W", "{op}");
            assert_eq!(entry["indexed"], true);
            assert_eq!(entry["baseDevice"], "D20Z0");
        }
        assert!(!sites.contains_key(&format!("D{}", 20 + width)));
    }
}

#[test]
fn fx_coils_have_consistent_operand_shapes() {
    for cpu in ["FX3U", "FX3UC", "FX3U/FX3UC"] {
        for out in [
            "X1",
            "D0",
            "T0",
            "C0",
            "Y0 K5",
            "M0 D1",
            "Y400",
            "T512 K1",
            "T0 X0",
            "C199 K40000",
            "T0 K0",
            "C10 K-1",
            "T1 H10",
            "T2 C0",
            "C200 R32767",
            "C200Z0 K2",
        ] {
            assert!(
                checked_ladder(&format!("LD X0\nOUT {out}\nEND"), None, cpu).is_err(),
                "{out}"
            );
        }
        for out in [
            "Y377",
            "M7679",
            "S20",
            "T0 K10",
            "C0 D10",
            "CN200 K80000",
            "T0 R12",
            "C200 R32766",
            "C200 K-1",
        ] {
            assert!(
                checked_ladder(&format!("LD X0\nOUT {out}\nEND"), None, cpu).is_ok(),
                "{out}"
            );
        }
        assert!(checked_ladder("LD X0\nRST D0\nEND", None, cpu).is_ok());
    }
    assert!(checked_ladder("LD X8\nOUT YF\nEND", None, "Q03UDV").is_ok());
}

#[test]
fn q_spares_remain_hexadecimal_and_fx_addresses_use_model_limits() {
    for (cpu, dev, ok) in [
        ("FX3U", "X377", true),
        ("FX3U", "Y400", false),
        ("FX3G", "X200", false),
        ("FX2N", "X270", false),
        ("FX3U", "X8", false),
        ("Q03UDV", "YF", true),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let ws = gx_author::Workspace::new(temp.path().join("ws"));
        let r = ws
            .call(
                "gx_program_prepare",
                &json!({"name":"io","cpu":cpu,"il":"LD X0\nOUT Y0\nEND"}),
            )
            .unwrap()
            .unwrap();
        assert_eq!(r["prepared"], true, "{r}");
        let direction = if dev.starts_with('X') {
            "input"
        } else {
            "output"
        };
        let sheet = ws
            .call(
                "gx_io_table_check",
                &json!({"name":"io","spare_devices":[dev],
            "io_csv":format!("device,direction\nX0,input\nY0,output\n{dev},{direction}")}),
            )
            .unwrap();
        assert_eq!(
            sheet.as_ref().is_ok_and(|r| r["consistent"] == true),
            ok,
            "{cpu} {dev} {sheet:?}"
        );
    }
}
