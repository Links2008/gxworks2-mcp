use crate::project::{text_field, word};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

// FX contact headers carry the step count for extended M addresses.
pub const FX_M_CONTACTS: [(&str, u8); 6] = [
    ("LD", 0),
    ("LDI", 1),
    ("OR", 6),
    ("ORI", 7),
    ("AND", 12),
    ("ANI", 13),
];

type Table = HashMap<Vec<u8>, (String, usize)>;
fn tables() -> &'static (Table, Table) {
    static TABLES: OnceLock<(Table, Table)> = OnceLock::new();
    TABLES.get_or_init(|| {
        fn add(t: &mut Table, v: &Value) {
            for (s, pair) in v.as_object().unwrap() {
                let bytes = (0..s.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
                    .collect::<Vec<_>>();
                t.insert(
                    bytes,
                    (
                        pair[0].as_str().unwrap().to_owned(),
                        pair[1].as_u64().unwrap() as usize,
                    ),
                );
            }
        }
        let mut q = Table::new();
        let mut fx = Table::new();
        add(
            &mut q,
            &serde_json::from_str(include_str!("q_opcodes.json")).unwrap(),
        );
        let data: Value = serde_json::from_str(include_str!(
            "../../../src/gxworks2_mcp/data/fx3u_step_widths.json"
        ))
        .unwrap();
        add(&mut fx, &data["opcodes"]);
        add(&mut fx, &data["supplemental_encodings"]);
        for (name, code) in FX_M_CONTACTS {
            fx.insert(vec![4, code, 2, 4], (name.into(), 1));
        }
        fx.insert(vec![4, 0x21, 3, 4], ("OUT".to_owned(), 2));
        fx.insert(vec![4, 0x20, 2, 4], ("OUT".to_owned(), 1));
        fx.insert(vec![5, 0x63, 0x11, 0x1d, 5], ("DDRVA".to_owned(), 4));
        fx.insert(vec![5, 0x61, 1, 0, 5], ("WDT".to_owned(), 0));
        (q, fx)
    })
}
fn device(code: u8) -> Option<(&'static str, bool)> {
    Some(match code {
        0x9c => ("X", true),
        0x9d => ("Y", true),
        0xa0 => ("B", true),
        0xb4 => ("W", true),
        0xa1 => ("SB", true),
        0xb5 => ("SW", true),
        0xb0 => ("ZR", true),
        0x90 => ("M", false),
        0x92 => ("L", false),
        0x91 => ("SM", false),
        0x93 => ("F", false),
        0x94 => ("V", false),
        0xa9 => ("SD", false),
        0xa2 => ("DX", true),
        0xa3 => ("DY", true),
        0x98 => ("S", false),
        0xa8 => ("D", false),
        0xaf => ("R", false),
        0xc2 => ("TN", false),
        0xc5 => ("CN", false),
        0xc1 => ("TS", false),
        0xc0 => ("TC", false),
        0xc4 => ("CS", false),
        0xc3 => ("CC", false),
        0xc7 => ("STS", false),
        0xc6 => ("STC", false),
        0xc8 => ("STN", false),
        _ => return None,
    })
}

fn fx_digit_group(stream: &[u8], cpu: &str, digits: u32) -> Option<(String, usize)> {
    let (base, index) = match stream {
        [4, 0xf0, z @ 0..=7, 4, remainder @ ..] => (remainder, Some(*z)),
        _ => (stream, None),
    };
    match (base.get(1).copied()?, index) {
        (0x90 | 0x9c | 0x9d, _) | (0x98, None) => {}
        _ => return None,
    }
    let (device, size) = operand(base, cpu)?;
    let label = match index {
        Some(z) => format!("K{digits}{device}Z{z}"),
        None => format!("K{digits}{device}"),
    };
    Some((label, stream.len() - base.len() + size))
}

// Only the classic families with shared FX operand encodings. FX5 and
// unknown models must not silently inherit the FX3U opcode table.
fn legacy_fx(cpu: &str) -> bool {
    matches!(
        cpu.split(['/', '-']).next(),
        Some("FX2N" | "FX2NC" | "FX3G" | "FX3GA" | "FX3GE" | "FX3GC")
    )
}
fn fx_table(cpu: &str) -> bool {
    cpu.starts_with("FX3U") || legacy_fx(cpu)
}
fn mark_read_only(mut v: Value, cpu: &str) -> Value {
    if legacy_fx(&cpu.to_ascii_uppercase()) {
        v["editable"] = json!(false);
        v["readbackProfile"] = json!("classic-fx-compat");
        v["modelVerified"] = json!(false);
    }
    v
}
fn operand(stream: &[u8], cpu: &str) -> Option<(String, usize)> {
    let n = *stream.first()? as usize;
    let raw = stream.get(..n)?;
    if n < 4 || raw[n - 1] as usize != n {
        return None;
    }
    let fx = fx_table(cpu);
    let code = raw[1];
    let data = &raw[2..n - 1];
    let num = data
        .iter()
        .take(4)
        .enumerate()
        .fold(0u32, |v, (i, b)| v | ((*b as u32) << (8 * i)));
    if fx && code == 0xe9 && n <= 7 {
        return Some((
            format!(
                "K{}",
                if n == 7 {
                    num as i32 as i64
                } else if n == 5 {
                    num as i16 as i64
                } else {
                    num as i64
                }
            ),
            n,
        ));
    }
    if fx && code == 0xeb && n <= 7 {
        let digits = format!("{num:X}");
        let prefix = if digits.as_bytes()[0].is_ascii_digit() {
            "H"
        } else {
            "H0"
        };
        return Some((format!("{prefix}{digits}"), n));
    }
    if fx && n == 4 && code == 0xf1 && (1..=8).contains(&num) {
        let (group, len) = fx_digit_group(&stream[n..], cpu, num)?;
        return Some((group, n + len));
    }
    if fx && n == 4 && num <= 7 {
        if matches!(code, 0xcc | 0xcd) {
            let family = if code == 0xcc { "Z" } else { "V" };
            return Some((format!("{family}{num}"), n));
        }
        if code == 0xf0 && matches!(stream.get(n + 1).copied(), Some(0xa8 | 0xc2 | 0xc5)) {
            let (base, len) = operand(&stream[n..], cpu)?;
            return Some((format!("{base}Z{num}"), n + len));
        }
    }
    let text = if (4..=5).contains(&n) {
        if let Some((mut name, hex)) = device(code) {
            if cpu.starts_with("FX") && matches!(name, "X" | "Y") {
                return Some((format!("{name}{num:o}"), n));
            }
            if cpu.starts_with("FX") {
                name = match name {
                    "TN" => "T",
                    "CN" => "C",
                    _ => name,
                }
            }
            if hex {
                format!("{name}{num:X}")
            } else {
                format!("{name}{num}")
            }
        } else if code == 0xe8 {
            format!(
                "K{}",
                if n == 5 {
                    num as i16 as i64
                } else {
                    num as i64
                }
            )
        } else if code == 0xea && n == 5 {
            format!("H{num:04X}")
        } else {
            return None;
        }
    } else if fx && n == 7 && code == 0xe8 && i16::try_from(num as i32).is_ok() {
        format!("K{}", num as i32)
    } else if fx && n == 7 && code == 0xea && num <= 0xffff {
        format!("H{num:04X}")
    } else {
        return None;
    };
    Some((text, n))
}
fn decode_comment(raw: &[u8], encoding: &str) -> Option<String> {
    let encoding = if encoding.is_empty() {
        "utf-8"
    } else {
        encoding
    };
    let e = match encoding {
        "cp932" => encoding_rs::SHIFT_JIS,
        "cp949" => encoding_rs::EUC_KR,
        "cp1252" => encoding_rs::WINDOWS_1252,
        other => encoding_rs::Encoding::for_label(other.as_bytes())?,
    };
    e.decode_without_bom_handling_and_without_replacement(raw)
        .map(|s| s.into_owned())
}
#[derive(Clone, Default)]
pub struct Inst {
    pub name: String,
    pub operands: Vec<String>,
    pub comment: String,
}
impl Inst {
    pub fn il(&self) -> String {
        let mut s = self.name.clone();
        for op in &self.operands {
            s.push(' ');
            s.push_str(op)
        }
        if !self.comment.is_empty() {
            s.push_str("  // ");
            s.push_str(&self.comment)
        }
        s
    }
}
fn il(insts: &[Inst]) -> String {
    insts.iter().map(Inst::il).collect::<Vec<_>>().join("\n")
}
fn devices(insts: &[Inst]) -> Vec<String> {
    static PAT: OnceLock<regex::Regex> = OnceLock::new();
    let re = PAT.get_or_init(|| regex::Regex::new(r"^(?:K[1-8])?(?:[XYBWMLFVSDRZTC]|SB|SW|DX|DY|ZR|SM|SD|ST[NSC]|[TC][NSC])[0-9A-F]+(?:\.[0-9A-F])?(?:[ZV][0-7])?$").unwrap());
    let mut found = std::collections::HashSet::new();
    insts
        .iter()
        .flat_map(|i| &i.operands)
        .filter(|s| re.is_match(s) && found.insert(s.as_str()))
        .cloned()
        .collect()
}
#[test]
fn constants_and_leading_comments() {
    let ins = Inst {
        name: "MOV".into(),
        operands: ["K100", "H00FF", "H1A", "K4M10", "D9Z0", "Y17", "W1C"]
            .map(String::from)
            .to_vec(),
        comment: String::new(),
    };
    assert_eq!(devices(&[ins]), ["K4M10", "D9Z0", "Y17", "W1C"]);
    let stream = [
        6, 0x82, 2, 0xd6, 0xd0, 6, 3, 0, 3, 4, 0x90, 4, 4, 3, 0x34, 3,
    ];
    let report = decode_tokens(&stream, "FX3U", "gb18030");
    assert_eq!(report["decoded"], true);
    assert!(report["il"].as_str().unwrap().contains("中"));
}
pub fn tokens(stream: &[u8], cpu: &str, encoding: &str) -> (Vec<Inst>, usize, Option<String>) {
    let cpu = cpu.to_ascii_uppercase();
    let cpu = cpu.as_str();
    if cpu.starts_with("FX") && !fx_table(cpu) {
        return (vec![], 0, Some(format!("尚未核验 {cpu} 的原生 FX 指令表")));
    }
    let table = if fx_table(cpu) {
        &tables().1
    } else {
        &tables().0
    };
    let mut out: Vec<Inst> = vec![];
    let mut leading = String::new();
    let mut pos = 0;
    while pos < stream.len() {
        let n = stream[pos] as usize;
        let record = stream.get(pos..).and_then(|s| s.get(..n));
        if let Some((name, arity)) = record.and_then(|r| table.get(r)) {
            pos += n;
            let mut operands = Vec::with_capacity(*arity);
            for _ in 0..*arity {
                if let Some((op, count)) = operand(&stream[pos..], cpu) {
                    operands.push(op);
                    pos += count
                } else {
                    return (
                        out,
                        pos,
                        Some(format!("{name} operand unreadable at {pos:#x}")),
                    );
                }
            }
            out.push(Inst {
                name: name.clone(),
                operands,
                comment: std::mem::take(&mut leading),
            });
            continue;
        }
        if let Some(r) = record.filter(|r| {
            r.len() >= 5 && r[1] == 0x82 && r[2] as usize + 4 == n && r[n - 1] as usize == n
        }) {
            let Some(text) = decode_comment(&r[3..n - 1], encoding) else {
                return (
                    out,
                    pos,
                    Some("comment cannot be decoded with the project code page".into()),
                );
            };
            let comment = out
                .last_mut()
                .map(|i| &mut i.comment)
                .unwrap_or(&mut leading);
            if !comment.is_empty() {
                comment.push(' ');
            }
            comment.push_str(&text);
            pos += n;
            continue;
        }
        let bytes = stream[pos..]
            .iter()
            .take(6)
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ");
        return (
            out,
            pos,
            Some(format!("unknown record at {pos:#x} (bytes {bytes})")),
        );
    }
    if !leading.is_empty() {
        return (out, pos, Some("comment without an instruction".into()));
    }
    let stop = (!out
        .iter()
        .any(|i| matches!(i.name.as_str(), "END" | "FEND")))
    .then(|| "stream ended without END/FEND".to_owned());
    (out, pos, stop)
}
pub fn decode_tokens(stream: &[u8], cpu: &str, encoding: &str) -> Value {
    mark_read_only(decode_stream(stream, cpu, encoding), cpu)
}
fn decode_stream(stream: &[u8], cpu: &str, encoding: &str) -> Value {
    // Some earlier writers put four-byte values behind a word tag.
    // GX Works2 shows the low word. Keep the original payload in the warning
    // and never silently upgrade the ambiguous program during patching.
    let mut data = std::borrow::Cow::Borrowed(stream);
    let mut warnings = vec![];
    if fx_table(&cpu.to_ascii_uppercase()) {
        let mut at = 0;
        while at < stream.len() {
            let len = stream[at] as usize;
            if len < 3 || len > stream.len() - at || stream[at + len - 1] as usize != len {
                break;
            }
            if len == 7 && matches!(stream[at + 1], 0xe8 | 0xea) {
                let raw = u32::from_le_bytes(stream[at + 2..at + 6].try_into().unwrap());
                let decimal = stream[at + 1] == 0xe8;
                let actual = if decimal {
                    raw as i16 as i32 as u32
                } else {
                    raw & 65535
                };
                if actual != raw {
                    data.to_mut()[at + 2..at + 6].copy_from_slice(&actual.to_le_bytes());
                    let show = |n: u32| {
                        if decimal {
                            format!("K{}", n as i32)
                        } else {
                            format!("H{n:X}")
                        }
                    };
                    warnings.push(json!({"offset":at,"stored":show(raw),"wordValue":show(actual)}));
                }
            }
            at += len;
        }
    }
    let (instructions, consumed, stop) = tokens(&data, cpu, encoding);
    if let Some(s) = stop {
        json!({"decoded":false,"consumedBytes":consumed,"coverage":(consumed as f64*1000./stream.len().max(1) as f64).round()/1000.,"stopReason":s,"partialIl":il(&instructions)})
    } else {
        let mut v = json!({"decoded":true,"coverage":1.0,"consumedBytes":consumed,"il":il(&instructions),"devices":devices(&instructions)});
        if !warnings.is_empty() {
            v["literalWarnings"] = json!(warnings);
            v["warning"]=json!("检测到旧版常量截断风险，IL 按低 16 位显示。请对照原始需求在 GX Works2 复核，禁止直接下载。");
            v["editable"] = json!(false);
        }
        v
    }
}
/// Match a validated FX SFC graph with its interleaved instruction bodies.
/// Only a different length of the same decoded operand is interchangeable.
/// Opcodes, step widths, graph markers, comments, and K/H tags stay exact.
/// Return the consumed length in the *actual* stream for byte-level sibling checks.
pub fn fx_compiled_prefix(expected: &[u8], actual: &[u8]) -> Option<usize> {
    fn record(bytes: &[u8]) -> Option<&[u8]> {
        let n = usize::from(*bytes.first()?);
        let frame = bytes.get(..n)?;
        (n >= 3 && frame.last() == frame.first()).then_some(frame)
    }
    let mut src = expected;
    let mut pos = 0;
    while !src.is_empty() {
        let a = record(src)?;
        let b = record(actual.get(pos..)?)?;
        if a != b {
            if a[1] != b[1]
                || a.len() == b.len()
                || !(device(a[1]).is_some() || matches!(a[1], 0xe8 | 0xe9 | 0xea | 0xeb))
            {
                return None;
            }
            let (left, la) = operand(a, "FX3U")?;
            let (right, lb) = operand(b, "FX3U")?;
            if la != a.len() || lb != b.len() || left != right {
                return None;
            }
        }
        src = &src[a.len()..];
        pos += b.len();
    }
    Some(pos)
}

#[test]
fn fx_semantic_equivalence_is_bounded() {
    let a = [3, 0, 3, 4, 0x90, 7, 4];
    let b = [3, 0, 3, 5, 0x90, 7, 0, 5, 3, 0x34, 3];
    assert_eq!(fx_compiled_prefix(&a, &b), Some(8));
    for at in [1, 4, 5, 6, 7] {
        let mut changed = b;
        changed[at] ^= 1;
        assert_eq!(fx_compiled_prefix(&a, &changed), None, "offset {at}");
    }
    assert_eq!(
        fx_compiled_prefix(&[4, 0xe8, 1, 4], &[7, 0xe9, 1, 0, 0, 0, 7]),
        None
    );
    assert_eq!(
        fx_compiled_prefix(&[4, 0xe8, 1, 4], &[7, 0xe8, 1, 0, 1, 0, 7]),
        None
    );
    assert_eq!(fx_compiled_prefix(&a, &b[..7]), None);
}

pub fn payload_offset(raw: &[u8]) -> crate::Result<usize> {
    let mut pos = 0;
    for _ in 0..2 {
        text_field(raw, &mut pos, Some(8192))?;
    }
    pos.checked_add(42)
        .filter(|&n| n <= raw.len())
        .ok_or("程序头部截断".into())
}

pub fn main_res(raw: &[u8], cpu: &str, enc: &str) -> Value {
    let Ok(offset) = payload_offset(raw) else {
        return json!({"decoded":false,"coverage":0.0,"error":"invalid MAIN.res header"});
    };
    let Ok(n) = word(raw, offset) else {
        return json!({"decoded":false,"coverage":0.0,"error":"body too short for a MAIN.res program"});
    };
    match raw
        .get(offset + 4..)
        .and_then(|s| s.get(..n))
        .filter(|s| !s.is_empty())
    {
        Some(stream) => decode_tokens(stream, cpu, enc),
        None => {
            json!({"decoded":false,"coverage":0.0,"error":format!("program length {n} out of bounds")})
        }
    }
}
pub fn records(raw: &[u8]) -> Vec<(usize, usize, &[u8])> {
    let mut out = vec![];
    let mut pos = 0;
    while let Some(header) = raw.get(pos..).and_then(|b| b.get(..28)) {
        if header[..4] == [1, 0, 0, 0]
            && header[4..8] == header[8..12]
            && header[12..28] == [1, 0, 0, 0, 12, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255]
        {
            let n = word(header, 4).unwrap();
            if n > 0 {
                let data = &raw[pos + 28..];
                let length = n.min(data.len());
                out.push((pos, n, &data[..length]));
                pos += 28 + length;
                continue;
            }
        }
        pos += 1;
    }
    out
}
fn strip_trailer(body: &[u8]) -> &[u8] {
    for pos in 0..body.len().saturating_sub(8) {
        if body[pos..].starts_with(&[1, 0, 0, 0]) {
            for skip in [4, 8] {
                if let Some(t) = body
                    .get(pos + skip..)
                    .and_then(|x| x.strip_prefix(&[33, 0, 0, 0]))
                {
                    if !t.is_empty()
                        && t.len() % 2 == 0
                        && String::from_utf16(
                            &t.chunks_exact(2)
                                .map(|w| u16::from_le_bytes([w[0], w[1]]))
                                .collect::<Vec<_>>(),
                        )
                        .is_ok_and(|s| {
                            !s.trim_end_matches('\0').is_empty()
                                && !s.trim_end_matches('\0').chars().any(char::is_control)
                        })
                    {
                        return &body[..pos];
                    }
                }
            }
        }
    }
    body
}
pub fn simple_frame(raw: &[u8]) -> crate::Result<std::ops::Range<usize>> {
    let offset = payload_offset(raw)?;
    let frame = &raw[offset..];
    if frame.len() < 49
        || frame[0] != 1
        || word(frame, 1)? != frame.len() - 29
        || word(frame, 5)? != frame.len() - 29
        || !matches!(frame[9], 0 | 1)
        || frame[10..25] != [0, 0, 0, 12, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255]
    {
        return Err("模板不符合简单梯形图源码格式".into());
    }
    Ok(offset + 25..raw.len() - 24)
}

pub fn pou(raw: &[u8], cpu: &str, enc: &str) -> Value {
    mark_read_only(decode_pou(raw, cpu, enc), cpu)
}
fn decode_pou(raw: &[u8], cpu: &str, enc: &str) -> Value {
    if let Ok(frame) = simple_frame(raw) {
        let mut v = decode_tokens(&raw[frame], cpu, enc);
        v["framing"] = json!("simple-token-frame");
        return v;
    }
    let recs = records(raw);
    let mut all = vec![];
    let mut partial = vec![];
    let mut recovered = vec![];
    let mut failures = vec![];
    let mut networks = 0;
    let mut skipped = 0;
    for (ix, (offset, size, body)) in recs.iter().enumerate() {
        if body.len() != *size {
            failures.push(json!({"networkIndex":ix,"recordOffset":offset,"stopReason":"network record payload truncated","declaredBytes":size,"availableBytes":body.len()}));
            continue;
        }
        let s = strip_trailer(body);
        if s.is_empty() {
            skipped += 1;
            continue;
        }
        let (mut inst, count, error) = tokens(s, cpu, enc);
        if let Some(err) = error.filter(|s| s != "stream ended without END/FEND") {
            if failures.is_empty() && !inst.is_empty() {
                partial.push(il(&inst))
            }
            failures.push(json!({"networkIndex":ix,"recordOffset":offset,"stopReason":err,"consumedBytes":count,"tokenBytes":s.len(),"partialIl":il(&inst)}));
            continue;
        }
        networks += 1;
        inst.retain(|i| i.name != "END");
        if failures.is_empty() && !inst.is_empty() {
            partial.push(il(&inst))
        }
        if !inst.is_empty() {
            recovered.push(json!({"networkIndex":ix,"recordOffset":offset,"il":il(&inst)}));
        }
        all.extend(inst);
    }
    if let Some(f) = failures.first() {
        return json!({"decoded":false,"coverage":((1000.*networks as f64/(networks+failures.len()) as f64).round()/1000.).min(0.999),
        "framing":"network-records","networks":networks,"skippedNetworks":skipped,"failedNetworks":failures,"recoveredNetworks":recovered,"partialIl":partial.join("\n"),
        "stopReason":format!("network {} at {:#x}: {}",f["networkIndex"],f["recordOffset"].as_u64().unwrap(),f["stopReason"].as_str().unwrap())});
    }
    if all.is_empty() {
        if recs.is_empty() {
            let mut v = decode_tokens(raw, cpu, enc);
            if v["decoded"] == true {
                v["framing"] = json!("continuous-token-stream");
                return v;
            }
        }
        return json!({"decoded":false,"coverage":0.0,"stopReason":"no network record and no continuous token stream decoded"});
    }
    all.push(Inst {
        name: "END".into(),
        ..Default::default()
    });
    if crate::sfc::is_source(raw) {
        return json!({"decoded":false,"coverage":0.0,"framing":"network-records","partialIl":il(&all),"stopReason":"请用 gx_sfc_read 完整读取原生 SFC 图形及步骤绑定；此处仅预览子网络","incompleteNetworks":[]});
    }
    json!({"decoded":true,"coverage":1.0,"framing":"network-records","networks":networks,"skippedNetworks":skipped,"il":il(&all),"devices":devices(&all)})
}

#[test]
fn partial_networks_keep_later_frames_separate() {
    let mut data = vec![];
    for op in [0, 255, 0] {
        for n in [1u32, 7, 7, 1, 12, 0, u32::MAX] {
            data.extend(n.to_le_bytes());
        }
        data.extend([3, op, 3, 4, 0x90, 100, 4]);
    }
    let v = pou(&data, "FX3U/FX3UC", "gb18030");
    assert_eq!(v["decoded"], false, "{v}");
    assert_eq!(v["partialIl"], "LD M100");
    assert_eq!(v["failedNetworks"][0]["networkIndex"], 1);
    assert_eq!(v["recoveredNetworks"][1]["networkIndex"], 2);
    assert_eq!(v["recoveredNetworks"][1]["il"], "LD M100");
    assert!(v["il"].is_null());
}

#[test]
fn classic_fx_extended_operands_are_read_only() {
    for cpu in [
        "FX2N",
        "FX2NC",
        "FX3G",
        "FX3GA",
        "FX3GE",
        "FX3GC",
        "FX3G/FX3GC",
    ] {
        for (raw, expected) in [
            (&[7, 0xe9, 0x70, 0x11, 1, 0, 7][..], "K70000"),
            (&[5, 0xe9, 0xfe, 0xff, 5][..], "K-2"),
            (&[7, 0xeb, 0x45, 0x23, 1, 0, 7], "H12345"),
            (&[4, 0xf1, 4, 4, 4, 0x90, 0, 4], "K4M0"),
            (&[4, 0xf0, 0, 4, 4, 0xa8, 10, 4], "D10Z0"),
            (&[4, 0xcc, 3, 4], "Z3"),
            (&[4, 0xcd, 5, 4], "V5"),
            (&[4, 0x9c, 8, 4], "X10"),
        ] {
            assert_eq!(operand(raw, cpu), Some((expected.into(), raw.len())));
        }
        let mut stream = vec![3, 0, 3, 4, 0x9c, 8, 4, 3, 0x34, 3];
        let v = decode_tokens(&stream, cpu, "gb18030");
        assert_eq!(v["il"], "LD X10\nEND");
        assert_eq!(v["editable"], false);
        stream[1] = 0xff;
        assert_eq!(decode_tokens(&stream, cpu, "gb18030")["decoded"], false);
    }
}
