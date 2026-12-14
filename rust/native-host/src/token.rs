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
fn operand(op: &str, arg: &str, counter32: bool) -> Result<(u8, Vec<u8>)> {
    let wide = counter32
        || [
            "DINC", "DDEC", "DDRVI", "DDRVA", "DZRN", "DSZR", "DPLSY", "DPLSR", "DFROM", "DTO",
            "DMOV", "DADD", "DSUB", "DMUL", "DDIV", "DCMP", "LDD", "ANDD", "ORD",
        ]
        .iter()
        .any(|p| op.starts_with(p));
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
        return Ok((0xe8, bytes));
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
        return Ok((0xea, bytes));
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
fn push_operand(raw: &mut Vec<u8>, op: &str, arg: &str, counter32: bool) -> Result<()> {
    static GROUP: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^K([1-8])([XYMS][0-9]+)(?:Z([0-7]))?$").unwrap());
    static INDEX: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^([DTC][0-9]+)Z([0-7])$").unwrap());
    let mut base = arg;
    if let Some(parts) = GROUP.captures(arg) {
        base = parts.get(2).unwrap().as_str();
        let digits = parts[1].as_bytes()[0] - b'0';
        let (_, start) = device(base)?;
        let limit = match base.as_bytes()[0] {
            b'X' | b'Y' => 256,
            b'S' => 4096,
            b'M' if start >= 8000 => 8512,
            _ => 7680,
        };
        if start + u32::from(digits) * 4 > limit {
            return Err(format!("位组地址越界 {arg}"));
        }
        raw.extend_from_slice(&[4, 0xf1, digits, 4]);
        if let Some(index) = parts.get(3) {
            if base.starts_with('S') {
                return Err("未核验 S 位组变址".into());
            }
            raw.extend_from_slice(&[4, 0xf0, index.as_str().as_bytes()[0] - b'0', 4]);
        }
    } else if let Some(parts) = INDEX.captures(arg) {
        base = parts.get(1).unwrap().as_str();
        let (_, n) = device(base)?;
        if n >= match base.as_bytes()[0] {
            b'D' => 8512,
            b'C' => 256,
            _ => 512,
        } {
            return Err(format!("变址基址越界 {arg}"));
        }
        raw.extend_from_slice(&[4, 0xf0, parts[2].as_bytes()[0] - b'0', 4]);
    }
    let (code, bytes) = operand(op, base, counter32)?;
    let n = (bytes.len() + 3) as u8;
    raw.extend_from_slice(&[n, code]);
    raw.extend_from_slice(&bytes);
    raw.push(n);
    Ok(())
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
        let counter32 = ins.op == "OUT"
            && first
                .strip_prefix('C')
                .and_then(|n| n.parse::<u16>().ok())
                .is_some_and(|n| (200..=255).contains(&n));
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
            ("RST", Some('T' | 'C' | 'D' | 'Z' | 'V')) => &[4, 0x24, 3, 4],
            _ => original,
        };
        raw.extend_from_slice(opcode);
        for arg in &ins.args {
            push_operand(&mut raw, &ins.op, &arg.to_ascii_uppercase(), counter32)?;
        }
        if let Some(note) = &ins.note {
            let enc = match encoding {
                "gb18030" => encoding_rs::GB18030,
                "cp932" => encoding_rs::SHIFT_JIS,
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
