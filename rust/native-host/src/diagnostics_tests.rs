use super::*;

fn location(il: &str, encoding: &str, step: u64, args: &str, name: &str, code: u64) -> Value {
    let mut receipt =
        json!({"checkReports":[{"kind":2,"name":name,"step":step,"arguments":[args],"code":code}]});
    annotate(&mut receipt, &gx_author::parse_il(il).unwrap(), encoding);
    assert_eq!(
        receipt["diagnosticSourceIlSha256"].as_str().unwrap().len(),
        64
    );
    receipt["checkReports"][0]["sourceLocation"].clone()
}
#[test]
fn fx_contact_width_boundaries_and_following_coil() {
    for op in ["LD", "LDI", "AND", "ANI", "OR", "ORI"] {
        for (n, steps) in [
            (1535, 1),
            (1536, 2),
            (7679, 2),
            (8000, 1),
            (8255, 1),
            (8256, 2),
            (8511, 2),
        ] {
            let ins = gx_author::parse_il(&format!("{op} M{n}")).unwrap();
            assert_eq!(width(&ins[0]), Some(steps), "{op} M{n}");
        }
    }
    let il = "LD M2000\nOUT M40\nLD M8340\nAND M8340\nOUT M40\nEND";
    for (step, line) in [(2, 2), (7, 5)] {
        assert_eq!(
            location(il, "gb18030", step, "M40", "MAIN", 84710144)["instructionNumber"],
            line
        );
    }
}
#[test]
fn startup_contact_does_not_stop_source_mapping() {
    let il = "LD M8002\nSET S0\nSTL S0\nLD X0\nSET S20\nSTL S20\nOUT Y0\nLD X1\nOUT S0\nRET\nEND";
    for (step, line) in [(1, 2), (10, 9)] {
        assert_eq!(
            location(il, "gb18030", step, "S0", "MAIN", 84710144)["instructionNumber"],
            line
        );
    }
}
#[test]
fn exact_mapping_requires_verified_step_width_operand_program_and_native_code() {
    let il = "LD X0\nMOV K300 D10\nLD X1\nOUT M40\nLD X2\nOUT M40\nEND";
    assert_eq!(
        location(il, "gb18030", 7, "M40", "MAIN", 84710144)["instructionNumber"],
        4
    );
    assert_eq!(
        location(il, "gb18030", 9, "M40", "MAIN", 84710144)["instructionNumber"],
        6
    );
    for (name, args, code) in [
        ("Other", "M40", 84710144),
        ("MAIN", "M41", 84710144),
        ("MAIN", "M40", 7),
    ] {
        assert_eq!(
            location(il, "gb18030", 7, args, name, code)["status"],
            "unresolved"
        );
    }
    let unknown = "LD X0\nOUT M40\nADD K1 K2 D0\nLD X2\nOUT M40\nEND";
    assert_eq!(
        location(unknown, "gb18030", 9, "M40", "MAIN", 84710144)["status"],
        "unresolved"
    );
}
#[test]
fn chinese_coil_note_byte_offsets_are_limited_to_verified_encoding() {
    let il = "LD X0\nOUT M40  // 启动许可\nLD X1\nOUT M40\nEND";
    assert_eq!(
        location(il, "gb18030", 11, "M40", "MAIN", 84710144)["instructionNumber"],
        4
    );
    assert_eq!(
        location(il, "cp932", 11, "M40", "MAIN", 84710144)["status"],
        "unresolved"
    );
}
