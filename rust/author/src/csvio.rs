use crate::{
    il::{self, Ins},
    Res,
};
use csv::{QuoteStyle, ReaderBuilder, Terminator, WriterBuilder};
use std::{fs, io::Cursor, path::Path};

/// A rectangular sample table. Preserve duplicate column names for validation.
pub fn sample_rows(text: &str) -> Res<Vec<Vec<String>>> {
    if text.len() > 2 * 1024 * 1024 {
        return Err("CSV 超过 2 MiB".into());
    }
    let mut rows = vec![];
    for record in ReaderBuilder::new()
        .has_headers(false)
        .trim(csv::Trim::All)
        .from_reader(text.as_bytes())
        .records()
    {
        let record = record.map_err(|e| e.to_string())?;
        if record.len() > 257 || rows.len() >= 4097 {
            return Err("最多 256 个地址、4096 帧".into());
        }
        rows.push(record.iter().map(String::from).collect());
    }
    Ok(rows)
}

const ZH: [&str; 7] = [
    "步号",
    "行间声明",
    "指令",
    "I/O(软元件)",
    "空白栏",
    "PI声明",
    "注解",
];
const JA: [&str; 7] = [
    "ステップ番号",
    "行間ステートメント",
    "命令",
    "I/O(デバイス)",
    "空白欄",
    "PIステートメント",
    "ノート",
];
const EN: [&str; 7] = [
    "Step",
    "Interline statement",
    "Instruction",
    "I/O(Device)",
    "",
    "PI statement",
    "Note",
];
pub fn encode(p: &[Ins], name: &str, cpu: &str, locale: &str) -> Res<Vec<u8>> {
    let (header, plc) = match locale {
        "zh" => (ZH, "PLC信息:"),
        "ja" => (JA, "PC情報:"),
        "en" => (EN, "PLC information:"),
        _ => return Err("locale must be zh, ja or en".into()),
    };
    let mut w = WriterBuilder::new()
        .delimiter(b'\t')
        .flexible(true)
        .quote_style(QuoteStyle::Always)
        .terminator(Terminator::CRLF)
        .from_writer(Vec::new());
    let err = |e: csv::Error| e.to_string();
    w.write_record([name]).map_err(err)?;
    w.write_record([plc, cpu]).map_err(err)?;
    w.write_record(header).map_err(err)?;
    for (i, x) in p.iter().enumerate() {
        if x.label.is_some() {
            return Err("IL labels have no verified GX Works2 CSV representation".into());
        }
        if x.note
            .as_deref()
            .is_some_and(|v| v.contains(['\r', '\n', '\0']))
        {
            return Err("multiline or NUL CSV comment".into());
        }
        if x.op.contains(':')
            || x.args.iter().any(|s| {
                s.is_empty()
                    || s.contains(char::is_whitespace)
                    || s.contains("//")
                    || s.contains('#')
            })
        {
            return Err("CSV fields cannot be represented losslessly in IL".into());
        }
        let step = i.to_string();
        w.write_record([
            &step,
            "",
            &x.op,
            x.args.first().map(String::as_str).unwrap_or(""),
            "",
            "",
            x.note.as_deref().unwrap_or(""),
        ])
        .map_err(err)?;
        for a in x.args.iter().skip(1) {
            w.write_record(["", "", "", a, "", "", ""]).map_err(err)?;
        }
    }
    let text =
        String::from_utf8(w.into_inner().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok([
        vec![0xff, 0xfe],
        text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
    ]
    .concat())
}
fn norm(s: &str) -> String {
    s.trim().trim_matches('"').to_lowercase().replace(' ', "")
}
pub fn read(path: &Path) -> Res<(Vec<Ins>, usize, Vec<Vec<String>>)> {
    let raw = fs::read(path).map_err(|e| e.to_string())?;
    let utf16 = |bytes: &[u8], le: bool| {
        if bytes.len() % 2 != 0 {
            return Err("odd-length UTF-16 CSV".into());
        }
        String::from_utf16(
            &bytes
                .chunks_exact(2)
                .map(|p| {
                    if le {
                        u16::from_le_bytes([p[0], p[1]])
                    } else {
                        u16::from_be_bytes([p[0], p[1]])
                    }
                })
                .collect::<Vec<_>>(),
        )
        .map_err(|e| e.to_string())
    };
    let text = if raw.starts_with(&[255, 254]) {
        utf16(&raw[2..], true)?
    } else if raw.starts_with(&[254, 255]) {
        utf16(&raw[2..], false)?
    } else if raw.starts_with(&[34, 0]) {
        utf16(&raw, true)?
    } else if let Ok(s) = std::str::from_utf8(&raw) {
        s.trim_start_matches('\u{feff}').into()
    } else {
        let chinese =
            encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(&raw);
        let japanese =
            encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(&raw);
        let header = |s: &str, labels: &[&str]| {
            s.lines()
                .take(4)
                .any(|line| labels.iter().take(3).all(|word| line.contains(word)))
        };
        match (chinese, japanese) {
            (Some(zh), _) if header(&zh, &ZH) => zh.into_owned(),
            (_, Some(ja)) if header(&ja, &JA) => ja.into_owned(),
            (Some(s), None) | (None, Some(s)) => s.into_owned(),
            (Some(a), Some(b)) if a == b => a.into_owned(),
            _ => return Err("CSV 编码不明确，请另存为 UTF-8 或带 BOM 的 UTF-16".into()),
        }
    };
    let records = ReaderBuilder::new()
        .delimiter(b'\t')
        .has_headers(false)
        .flexible(true)
        .from_reader(Cursor::new(text))
        .records()
        .map(|r| {
            r.map(|r| r.iter().map(str::to_owned).collect::<Vec<_>>())
                .map_err(|e| e.to_string())
        })
        .collect::<Res<Vec<_>>>()?;
    let aliases: [&[&str]; 6] = [
        &[
            "ステップ番号",
            "步号",
            "步番",
            "ステップ",
            "step",
            "stepno",
            "stepno.",
        ],
        &[
            "行間ステートメント",
            "行间声明",
            "行间语句",
            "一括语句",
            "interline",
            "interlinestatement",
            "statement",
        ],
        &["命令", "指令", "instruction", "command", "mnemonic"],
        &[
            "i/o(デバイス)",
            "i/o(软元件)",
            "i/o(デバイス名)",
            "i/o(device)",
            "device",
            "i/o",
            "operand",
        ],
        &["piステートメント", "pi声明", "pi语句", "pistatement", "pi"],
        &["ノート", "注解", "注释", "备注", "note", "remark"],
    ];
    let mut header = None;
    for (i, row) in records.iter().take(10).enumerate() {
        let mut indices = [None; 6];
        for (j, s) in row.iter().enumerate() {
            if let Some(k) = aliases
                .iter()
                .position(|items| items.contains(&norm(s).as_str()))
            {
                if indices[k].replace(j).is_some() {
                    return Err("duplicate CSV column".into());
                }
            }
        }
        if indices[2].is_some() && row.len() > 1 {
            header = Some((i, indices));
            break;
        }
    }
    let (head, cols) = header.ok_or("cannot identify instruction column")?;
    let mut p: Vec<Ins> = Vec::new();
    let mut count = 0;
    for row in records.iter().skip(head + 1) {
        if row.iter().all(|s| s.trim().is_empty()) {
            continue;
        }
        let get = |k: usize| {
            cols[k]
                .and_then(|j| row.get(j))
                .map(String::as_str)
                .unwrap_or("")
                .trim()
        };
        let op = get(2);
        let arg = get(3);
        let inter = get(1);
        let note = get(5);
        if !get(4).is_empty() || (!inter.is_empty() && !note.is_empty() && inter != note) {
            return Err("CSV contains unrepresentable statements or comments".into());
        }
        if row
            .iter()
            .enumerate()
            .any(|(i, x)| !x.trim().is_empty() && !cols.contains(&Some(i)))
        {
            return Err("CSV has unknown nonempty column".into());
        }
        if op.contains(char::is_whitespace)
            || op.contains(':')
            || arg.contains(char::is_whitespace)
            || arg.contains("//")
            || arg.contains('#')
        {
            return Err("invalid CSV instruction/operand".into());
        }
        let comment = if note.is_empty() { inter } else { note };
        if op.is_empty() {
            if arg.is_empty() || !get(0).is_empty() || !comment.is_empty() {
                return Err("ambiguous CSV continuation".into());
            }
            p.last_mut()
                .ok_or("orphan operand continuation")?
                .args
                .push(arg.to_ascii_uppercase());
        } else {
            let mut x = Ins::new(
                &op.to_uppercase(),
                if arg.is_empty() {
                    vec![]
                } else {
                    vec![arg.to_ascii_uppercase()]
                },
            );
            if comment.contains(['\r', '\n']) {
                return Err("multiline CSV comment".into());
            }
            if !comment.is_empty() {
                x.note = Some(comment.into())
            }
            p.push(x)
        }
        count += 1;
    }
    if il::parse(&il::render(&p))? != p {
        return Err("CSV fields cannot be represented losslessly".into());
    }
    Ok((p, count, records[..head].to_vec()))
}

#[test]
fn header_like_names_and_literal_notes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("roundtrip.csv");
    let mut p = il::parse("; 注释\nLD X0\nMOV K100 D0 // 注释 (*原文*)\t甲\nEND").unwrap();
    assert_eq!(p.len(), 3);
    for name in ["command", "instruction", "mnemonic"] {
        fs::write(&path, encode(&p, name, "Q", "en").unwrap()).unwrap();
        assert_eq!(read(&path).unwrap().0, p);
    }
    fs::write(
        &path,
        "Instruction\tOperand\nld\tx0\nmov\tk100\n\td0\nend\t\n",
    )
    .unwrap();
    p[1].note = None;
    assert_eq!(read(&path).unwrap().0, p);
    p[1].note = Some("multi\nline".into());
    assert!(encode(&p, "test", "Q", "en").is_err());
}
