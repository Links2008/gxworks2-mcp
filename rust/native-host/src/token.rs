use crate::Result;
use gx_author::Instruction;
use serde_json::Value;
use std::{collections::BTreeMap, sync::LazyLock};

static OPS: LazyLock<BTreeMap<(String, usize), Vec<u8>>> = LazyLock::new(|| {
    let catalog: Value = serde_json::from_str(include_str!(
        "../../../src/gxworks2_mcp/data/fx3u_step_widths.json"
    ))
    .expect("checked-in opcode catalog");
    let mut ops: BTreeMap<(String, usize), Vec<u8>> = BTreeMap::new();
    for group in ["opcodes", "supplemental_encodings"] {
        for (hex, fmt) in catalog[group].as_object().unwrap() {
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect::<Vec<_>>();
            let key = (
                fmt[0].as_str().unwrap().to_string(),
                fmt[1].as_u64().unwrap() as usize,
            );
            if ops
                .get(&key)
                .is_none_or(|old| (bytes.len(), &bytes) < (old.len(), old))
            {
                ops.insert(key, bytes);
            }
        }
    }
    ops.insert(("OUT".to_owned(), 2), vec![4, 0x21, 3, 4]);
    ops.insert(("DDRVA".into(), 4), vec![5, 0x63, 0x11, 0x1d, 5]);
    ops.insert(("WDT".into(), 0), vec![5, 0x61, 1, 0, 5]);
    ops
});
fn device(arg: &str) -> Result<(u8, u32)> {
    // Longest prefix first. X/Y use octal in this FX project.
    for (prefix, code, radix) in [
        ("STN", 200, 10),
        ("STS", 199, 10),
        ("STC", 198, 10),
        ("TN", 194, 10),
        ("CN", 197, 10),
        ("TS", 193, 10),
        ("TC", 192, 10),
        ("CS", 196, 10),
        ("CC", 195, 10),
        ("SM", 0x91, 10),
        ("SD", 0xa9, 10),
        ("DX", 0xa2, 16),
        ("DY", 0xa3, 16),
        ("SB", 161, 16),
        ("SW", 181, 16),
        ("ZR", 176, 16),
        ("X", 156, 8),
        ("Y", 157, 8),
        ("B", 160, 16),
        ("W", 180, 16),
        ("M", 144, 10),
        ("L", 146, 10),
        ("F", 0x93, 10),
        ("V", 0xcd, 10),
        ("Z", 0xcc, 10),
        ("S", 152, 10),
        ("D", 168, 10),
        ("R", 175, 10),
        ("T", 194, 10),
        ("C", 197, 10),
    ] {
        if let Some(num) = arg.strip_prefix(prefix) {
            return u16::from_str_radix(num, radix)
                .map(|v| (code, u32::from(v)))
                .map_err(|_| format!("无效 FX 地址 {arg}"));
        }
    }
    Err(format!("尚无原生编码依据的操作数 {arg}"))
}
fn operand(arg: &str, wide: bool) -> Result<(u8, Vec<u8>)> {
    if let Some(num) = arg.strip_prefix('K') {
        let value: i32 = num.parse().map_err(|_| "无效 K 常量")?;
        if !wide && i16::try_from(value).is_err() {
            return Err("K 常量超出指令位宽".into());
        }
        let bytes = if let Ok(v) = u8::try_from(value) {
            vec![v]
        } else if let Ok(v) = i16::try_from(value) {
            v.to_le_bytes().to_vec()
        } else {
            value.to_le_bytes().to_vec()
        };
        return Ok((if bytes.len() == 4 { 0xe9 } else { 0xe8 }, bytes));
    }
    if let Some(num) = arg.strip_prefix('H') {
        let value = u32::from_str_radix(num, 16).map_err(|_| "无效 H 常量")?;
        let bytes = if let Ok(v) = u16::try_from(value) {
            v.to_le_bytes().to_vec()
        } else if wide {
            value.to_le_bytes().to_vec()
        } else {
            return Err("H 常量超出指令位宽".into());
        };
        return Ok((if bytes.len() == 4 { 0xeb } else { 0xea }, bytes));
    }
    let (code, value) = device(arg)?;
    Ok((
        code,
        if value <= 255 {
            vec![value as u8]
        } else {
            (value as u16).to_le_bytes().to_vec()
        },
    ))
}
fn push_operand(
    raw: &mut Vec<u8>,
    op: &str,
    slot: usize,
    arg: &str,
    counter32: bool,
) -> Result<()> {
    let extended = gx_author::fx::check_operand(op, slot, arg)?;
    let name;
    let base = if let Some(x) = extended {
        if x.digits != 0 {
            raw.extend_from_slice(&[4, 0xf1, x.digits as u8, 4]);
        }
        if let Some(index) = x.index {
            raw.extend_from_slice(&[4, 0xf0, index, 4]);
        }
        name = x.at(0);
        name.as_str()
    } else {
        arg
    };
    let (code, bytes) = operand(base, counter32 || gx_author::fx::wide(op, slot))?;
    let n = (bytes.len() + 3) as u8;
    raw.extend_from_slice(&[n, code]);
    raw.extend_from_slice(&bytes);
    raw.push(n);
    Ok(())
}
// Compare values without changing the reviewed source or relaxing address radix.
pub(crate) fn semantic_body(ins: &Instruction) -> String {
    let mut clone = ins.clone();
    for a in &mut clone.args {
        if let Some(k) = a.strip_prefix('K').and_then(|s| s.parse::<i32>().ok()) {
            *a = format!("K{k}");
        } else if let Some(h) = a
            .strip_prefix('H')
            .and_then(|s| u32::from_str_radix(s, 16).ok())
        {
            *a = format!("H{h:X}");
        } else if let Ok(Some(e)) = gx_author::fx::extended(a) {
            *a = format!(
                "{}{}{}",
                if e.digits == 0 {
                    String::new()
                } else {
                    format!("K{}", e.digits)
                },
                e.at(0),
                e.index.map(|i| format!("Z{i}")).unwrap_or_default()
            );
        } else if let Ok((code, n)) = device(a) {
            *a = format!("#{code}.{n}");
        }
    }
    clone.body()
}
pub(crate) fn m_contact(ins: &Instruction) -> Option<(u8, u8)> {
    let [arg] = ins.args.as_slice() else {
        return None;
    };
    let n = arg.strip_prefix('M')?.parse::<u16>().ok()?;
    let steps = match n {
        0..=1535 | 8000..=8255 => 1,
        1536..=7679 | 8256..=8511 => 2,
        _ => return None,
    };
    let (_, code) = gxw_reader::tokens::FX_M_CONTACTS
        .into_iter()
        .find(|(name, _)| *name == ins.op)?;
    Some((code, steps))
}

pub fn encode_ladder(program: &[Instruction], encoding: &str, cpu: &str) -> Result<Vec<u8>> {
    gx_author::check_native_subset(program, cpu)?;
    if !cpu.starts_with('Q') {
        return encode(program, encoding);
    }
    // QnUDV uses hexadecimal X/Y, its own opcode table, and a two-step END.
    static Q_OPS: LazyLock<BTreeMap<(String, usize), Vec<u8>>> = LazyLock::new(|| {
        let catalog: BTreeMap<String, (String, usize)> =
            serde_json::from_str(include_str!("../../gxw/src/q_opcodes.json")).unwrap();
        catalog
            .into_iter()
            .filter(|(hex, _)| hex != "033403")
            .map(|(hex, key)| {
                let bytes = (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                    .collect();
                (key, bytes)
            })
            .collect()
    });
    let mut raw = Vec::new();
    for ins in program {
        if ins.label.is_some() {
            return Err("Q 系列暂不写入标签".into());
        }
        raw.extend_from_slice(
            Q_OPS
                .get(&(ins.op.clone(), ins.args.len()))
                .ok_or_else(|| format!("缺少 Q 指令编码 {}", ins.op))?,
        );
        for arg in &ins.args {
            let value = arg.to_ascii_uppercase();
            let (code, bytes) = if value.starts_with(['X', 'Y']) {
                let n = u16::from_str_radix(&value[1..], 16).map_err(|_| "无效 Q 地址")?;
                (
                    if value.starts_with('X') { 0x9c } else { 0x9d },
                    if n < 256 {
                        vec![n as u8]
                    } else {
                        n.to_le_bytes().to_vec()
                    },
                )
            } else {
                operand(&value, false)?
            };
            let n = (bytes.len() + 3) as u8;
            raw.extend_from_slice(&[n, code]);
            raw.extend_from_slice(&bytes);
            raw.push(n);
        }
    }
    Ok(raw)
}

pub fn encode(program: &[Instruction], encoding: &str) -> Result<Vec<u8>> {
    let mut raw = Vec::new();
    for ins in program {
        if ins.label.is_some() {
            return Err("原生梯形图写入尚未验证标签编码".into());
        }
        let first = ins
            .args
            .first()
            .map(String::as_str)
            .unwrap_or("")
            .to_ascii_uppercase();
        let counter = first
            .strip_prefix("CN")
            .or_else(|| first.strip_prefix('C'))
            .and_then(|n| n.parse::<u16>().ok());
        let counter32 = ins.op == "OUT" && counter.is_some_and(|n| (200..=255).contains(&n));
        let key = (ins.op.clone(), ins.args.len());
        let original = OPS
            .get(&key)
            .ok_or_else(|| format!("没有已验证的编码 {}", ins.body()))?;
        let extended = first
            .strip_prefix('M')
            .and_then(|n| n.parse::<u16>().ok())
            .is_some_and(|n| n >= 1536);
        let opcode: &[u8] = match (ins.op.as_str(), first.chars().next()) {
            ("OUT", Some('S')) if ins.args.len() == 1 => &[4, 0x20, 2, 4],
            ("OUT", Some('M')) if extended && ins.args.len() == 1 => &[4, 0x20, 2, 4],
            ("SET", Some('M')) if extended => &[4, 0x23, 2, 4],
            ("RST", Some('M')) if extended => &[4, 0x24, 2, 4],
            ("SET", Some('S')) => &[4, 0x23, 2, 4],
            ("RST", Some('S')) => &[4, 0x24, 2, 4],
            ("RST", Some('T')) => &[4, 0x24, 2, 4],
            ("RST", Some('C')) if counter.is_some_and(|n| n < 200) => &[4, 0x24, 2, 4],
            ("RST", Some('C' | 'D' | 'Z' | 'V')) => &[4, 0x24, 3, 4],
            _ => original,
        };
        if let Some((code, 2)) = m_contact(ins) {
            raw.extend_from_slice(&[4, code, 2, 4]);
        } else {
            raw.extend_from_slice(opcode);
        }
        for (slot, arg) in ins.args.iter().enumerate() {
            push_operand(
                &mut raw,
                &ins.op,
                slot,
                &arg.to_ascii_uppercase(),
                counter32,
            )?;
        }
        if let Some(note) = &ins.note {
            let enc = match encoding {
                "gb18030" => encoding_rs::GB18030,
                "cp932" => encoding_rs::SHIFT_JIS,
                "big5" => encoding_rs::BIG5,
                "cp949" => encoding_rs::EUC_KR,
                "cp1252" => encoding_rs::WINDOWS_1252,
                "utf-8" => encoding_rs::UTF_8,
                _ => return Err("模板代码页未知".into()),
            };
            let (b, _, err) = enc.encode(note);
            if err || b.len() > 60 {
                return Err("注释编码失败或超过 60 字节".into());
            }
            let n = (b.len() + 4) as u8;
            raw.extend_from_slice(&[n, 0x82, b.len() as u8]);
            raw.extend_from_slice(&b);
            raw.push(n);
        }
    }
    Ok(raw)
}

#[test]
fn counter_aliases_and_traditional_chinese_notes() {
    let source = "LD X0\nOUT CN200 K70000\nLD X1\nRST CN0\nLD X2\nOUT M20 // 測試\nEND";
    let encoded = encode(&gx_author::parse_il(source).unwrap(), "big5").unwrap();
    assert_eq!(
        encoded,
        encode(
            &gx_author::parse_il(&source.replace("CN", "C")).unwrap(),
            "big5"
        )
        .unwrap()
    );
    let read = gxw_reader::tokens::decode_tokens(&encoded, "FX3U", "big5");
    assert!(read["il"].as_str().unwrap().contains("測試"), "{read}");
}
