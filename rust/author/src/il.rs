use crate::Res;
use regex::Regex;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    sync::LazyLock,
};

pub static DEVICE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[A-Z]{1,3}\d+(?:\.\d)?$").unwrap());
static EXTENDED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:K[1-8][XYMS][0-9]+(?:Z[0-7])?|[DTC][0-9]+Z[0-7])$").unwrap()
});
static CONTACT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[A-Z]{1,3}[0-9A-F]+(?:\.[0-9A-F]+)?$").unwrap());
static LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z_0-9]{0,31}\s*:$").unwrap());
static NOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|\s)(?://|;|\(\*)\s?").unwrap());
pub const STRUCT: &[&str] = &[
    "END", "FEND", "RET", "IRET", "EI", "DI", "NEXT", "NOP", "NOPLF", "WDT", "RRET", "STOP",
    "RESET",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Ins {
    pub op: String,
    pub args: Vec<String>,
    pub note: Option<String>,
    pub label: Option<String>,
    pub step: Option<usize>,
}
impl Ins {
    pub fn new(op: &str, args: Vec<String>) -> Self {
        Self {
            op: op.to_string(),
            args,
            note: None,
            label: None,
            step: None,
        }
    }
    pub fn body(&self) -> String {
        std::iter::once(self.op.as_str())
            .chain(self.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
    pub fn coil(&self) -> bool {
        self.op.starts_with("OUT") || matches!(self.op.as_str(), "SET" | "RST" | "PLS" | "PLF")
    }

    pub fn is_nop(&self) -> bool {
        matches!(self.op.as_str(), "NOP" | "NOPLF") && self.args.is_empty()
    }
}

/// The source is retained verbatim for review, but no instruction after END
/// participates in a scan. FEND is a distinct subprogram boundary.
pub fn scan_program(p: &[Ins]) -> &[Ins] {
    p.iter().position(|i| i.op == "END").map_or(p, |i| &p[..=i])
}

pub fn has_unreachable_code(p: &[Ins]) -> bool {
    p[scan_program(p).len()..].iter().any(|i| !i.is_nop())
}

/// (Source offset, instruction, immediately follows a logical STL.)
/// Never renumber a source site when ignoring padding.
pub(crate) fn scan_steps(p: &[Ins]) -> impl Iterator<Item = (usize, &Ins, bool)> {
    let mut previous_stl = false;
    scan_program(p)
        .iter()
        .enumerate()
        .filter(|(_, ins)| !ins.is_nop())
        .map(move |(i, ins)| {
            (
                i,
                ins,
                std::mem::replace(&mut previous_stl, ins.op == "STL"),
            )
        })
}
pub fn contact(op: &str) -> Option<(&str, &str)> {
    for base in ["ANDD", "LDD", "ORD", "AND", "LD", "OR"] {
        if let Some(s) = op.strip_prefix(base) {
            if ["=", "<>", ">", "<", ">=", "<="].contains(&s) {
                return Some((base, s));
            }
            if ["AND", "LD", "OR"].contains(&base)
                && ["", "I", "F", "P"].contains(&s)
                && op != "ANDI"
            {
                return Some((base, s));
            }
        }
    }
    if op == "ANI" {
        Some(("AND", "I"))
    } else {
        None
    }
}
pub fn parse_line(input: &str) -> Res<Option<Ins>> {
    let line = input.trim();
    if line.is_empty() || ["#", "//", "(*", ";"].iter().any(|s| line.starts_with(s)) {
        return Ok(None);
    }
    if LABEL.is_match(line) {
        let mut x = Ins::new("NOP", vec![]);
        x.label = Some(line.trim_end_matches(':').trim().into());
        return Ok(Some(x));
    }
    let (body, note) = match NOTE.find(line) {
        Some(m) if !line[..m.start()].trim().is_empty() => (&line[..m.start()], {
            let text = line[m.end()..].trim();
            let text = if m.as_str().trim() == "(*" {
                text.strip_suffix("*)").unwrap_or(text).trim_end()
            } else {
                text
            };
            (!text.is_empty()).then(|| text.to_owned())
        }),
        _ => (line, None),
    };
    let mut parts = body.split_whitespace();
    let mut op = parts.next().ok_or("empty instruction")?;
    let mut step = None;
    if op.len() <= 6
        && op.bytes().all(|c| c.is_ascii_digit())
        && parts
            .clone()
            .next()
            .is_some_and(|s| s.as_bytes()[0].is_ascii_alphabetic())
    {
        step = op.parse().ok();
        op = parts.next().unwrap()
    }
    let mut x = Ins::new(
        &op.to_ascii_uppercase(),
        parts
            .map(|arg| {
                if DEVICE.is_match(arg)
                    || CONTACT.is_match(arg)
                    || arg.starts_with(['k', 'h'])
                    || EXTENDED.is_match(arg)
                {
                    arg.to_ascii_uppercase()
                } else {
                    arg.to_owned()
                }
            })
            .collect(),
    );
    x.note = note;
    x.step = step;
    let min = if let Some((_, suffix)) = contact(&x.op) {
        if suffix.contains(['<', '>', '=']) {
            2
        } else {
            1
        }
    } else if x.coil()
        || matches!(
            x.op.as_str(),
            "MCR" | "MCRB" | "CJ" | "CJP" | "SCJ" | "JMP" | "CALL" | "CALLP" | "STL" | "FOR"
        )
    {
        1
    } else if matches!(x.op.as_str(), "MC" | "MCB") {
        2
    } else {
        0
    };
    if x.args.len() < min {
        return Err(format!(
            "instruction {} needs at least {min} operand(s)",
            x.op
        ));
    }
    Ok(Some(x))
}
pub fn parse(text: &str) -> Res<Vec<Ins>> {
    text.lines()
        .enumerate()
        .filter_map(|(i, l)| {
            parse_line(l)
                .map_err(|e| format!("line {}: {e}", i + 1))
                .transpose()
        })
        .collect()
}
pub fn render(p: &[Ins]) -> String {
    let mut rows = Vec::new();
    for x in p {
        if let Some(l) = &x.label {
            rows.push(format!("{l}:"));
            if x.op == "NOP" && x.args.is_empty() && x.note.is_none() {
                continue;
            }
        }
        let mut body = x.body();
        if let Some(n) = &x.note {
            body.push_str("  // ");
            body.push_str(n)
        }
        rows.push(body)
    }
    rows.join("\n")
}
pub fn devices(p: &[Ins]) -> Vec<String> {
    let mut seen = HashSet::new();
    p.iter()
        .flat_map(|x| &x.args)
        // Legacy workspace receipts also count K/H operands. Core previews
        // filter these out when computing the actual device count.
        .filter(|s| {
            DEVICE.is_match(s) || EXTENDED.is_match(s) || crate::validate::address(s).is_some()
        })
        .map(|s| s.to_uppercase())
        .filter(|s| seen.insert(s.clone()))
        .collect()
}
pub fn counts(p: &[Ins]) -> Value {
    let mut all = BTreeMap::new();
    for x in p {
        *all.entry(&x.op).or_insert(0) += 1;
    }
    json!(all)
}
pub fn action(op: &str) -> Option<(usize, usize, usize)> {
    Some(match op {
        "MOV" => (2, 16, 1),
        "DMOV" => (2, 32, 2),
        "ADD" | "SUB" => (3, 16, 1),
        "MUL" | "DIV" => (3, 16, 2),
        "DADD" | "DSUB" => (3, 32, 2),
        "DMUL" | "DDIV" => (3, 32, 4),
        "CMP" => (3, 16, 3),
        "DCMP" => (3, 32, 3),
        "INC" | "DEC" => (1, 16, 1),
        "DINC" | "DDEC" => (1, 32, 2),
        _ => return None,
    })
}
// FX programming manual JY997D16601, section 7.2. A preset has a
// narrower device set than an arithmetic operand (decimal K, D or R).
pub(crate) fn out_preset(value: &str, wide: bool) -> Res<String> {
    let preset = value.trim().to_ascii_uppercase();
    let valid = if let Some(k) = preset.strip_prefix('K') {
        k.parse::<i32>()
            .is_ok_and(|n| wide || (1..=32767).contains(&n))
    } else if let Some(indexed) = crate::fx::extended(&preset)? {
        indexed.prefix == 'D'
    } else if let Some((f, n, None)) = crate::validate::address(&preset) {
        let end = match f.as_str() {
            "D" if n < 8000 => 8000,
            "D" => 8512,
            "R" => 32768,
            _ => 0,
        };
        n.checked_add(if wide { 2 } else { 1 })
            .is_some_and(|last| last <= end)
    } else {
        false
    };
    if !valid {
        return Err(format!(
            "无效的定时器或计数器设定值 {preset}，请检查 K 常数或 D/R 寄存器范围"
        ));
    }
    Ok(preset)
}

fn operand(v: &Value, bits: usize) -> Res<String> {
    let s = v
        .as_str()
        .ok_or("invalid data operand")?
        .trim()
        .to_ascii_uppercase();
    let (kind, num) = s.split_at_checked(1).ok_or("empty operand")?;
    let ok = match kind {
        "K" => num
            .parse::<i64>()
            .is_ok_and(|n| n >= -(1i64 << (bits - 1)) && n < (1i64 << (bits - 1))),
        "H" => {
            !num.is_empty()
                && num.bytes().all(|b| b.is_ascii_hexdigit())
                && u64::from_str_radix(num, 16).is_ok_and(|n| n < (1u64 << bits))
        }
        "D" | "T" | "C" => {
            !num.is_empty()
                && num.bytes().all(|b| b.is_ascii_digit())
                && num.parse::<usize>().is_ok_and(|n| match kind {
                    "D" => n < 8000 - usize::from(bits == 32),
                    "T" => bits != 32 && n < 512,
                    _ => n < 256 && (bits != 32 || n >= 200),
                })
        }
        _ => false,
    };
    if !ok {
        return Err(format!("数据操作数无效或超出位宽: {s}"));
    }
    Ok(s)
}
pub(crate) fn emit(base: &str, node: &Value, acc: &mut Vec<Ins>, depth: usize) -> Res<()> {
    if depth > 64 {
        return Err("logic tree too deep".into());
    }
    if let Some(obj) = node.as_object() {
        if obj.len() != 1 {
            return Err("operand must have one key".into());
        }
        let (key, val) = obj.iter().next().unwrap();
        let key = key.to_ascii_lowercase();
        if matches!(key.as_str(), "and" | "or") {
            let one = [val.clone()];
            let children = val.as_array().map(Vec::as_slice).unwrap_or(&one);
            if children.is_empty() {
                return Err("empty logic branch".into());
            }
            for (i, child) in children.iter().enumerate() {
                let nested = child.as_object().is_some_and(|o| {
                    o.keys()
                        .any(|k| k.eq_ignore_ascii_case("and") || k.eq_ignore_ascii_case("or"))
                });
                let join = if key == "and" { "AND" } else { "OR" };
                if i == 0 || nested {
                    emit("LD", child, acc, depth + 1)?
                } else {
                    emit(join, child, acc, depth + 1)?
                }
                if i > 0 && nested {
                    acc.push(Ins::new(if key == "and" { "ANB" } else { "ORB" }, vec![]))
                }
            }
            return Ok(());
        }
        if key == "compare" {
            let op = val["op"].as_str().ok_or("missing comparison operator")?;
            if !["=", "<>", ">", ">=", "<", "<="].contains(&op)
                || val.as_object().is_none_or(|v| {
                    v.keys()
                        .any(|k| !["op", "bits", "left", "right"].contains(&k.as_str()))
                })
            {
                return Err("invalid comparison".into());
            }
            let bits = val
                .get("bits")
                .map(|v| v.as_u64().unwrap_or(0))
                .unwrap_or(16) as usize;
            if bits != 16 && bits != 32 {
                return Err("invalid comparison width".into());
            }
            acc.push(Ins::new(
                &format!("{base}{}{op}", if bits == 32 { "D" } else { "" }),
                vec![operand(&val["left"], bits)?, operand(&val["right"], bits)?],
            ));
            return Ok(());
        }
        let device = val
            .as_str()
            .ok_or("contact requires a single device")?
            .trim();
        if !CONTACT.is_match(device) {
            return Err("invalid contact address".into());
        }
        let code = match key.as_str() {
            "not" | "inv" | "neg" => match base {
                "LD" => "LDI",
                "AND" => "ANI",
                _ => "ORI",
            }
            .to_string(),
            "rise" | "rising" | "pulse" => format!("{base}P"),
            "fall" | "falling" => format!("{base}F"),
            _ => return Err("unknown contact operator".into()),
        };
        acc.push(Ins::new(&code, vec![device.to_ascii_uppercase()]));
        return Ok(());
    }
    let device = node.as_str().ok_or("expected contact")?.trim();
    if !CONTACT.is_match(device) {
        return Err("invalid contact address".into());
    }
    acc.push(Ins::new(base, vec![device.to_ascii_uppercase()]));
    Ok(())
}
pub fn compile(rungs: &[Value]) -> Res<Vec<Ins>> {
    let mut acc = Vec::new();
    for r in rungs {
        if !r.is_object() {
            return Err("rung must be an object".into());
        }
        if !r["logic"].is_null() {
            emit("LD", &r["logic"], &mut acc, 0)?
        }
        let op = r
            .get("instruction")
            .filter(|v| !v.is_null())
            .map(|v| v.as_str().ok_or("invalid instruction"))
            .transpose()?
            .unwrap_or("OUT")
            .to_uppercase();
        let args = if let Some((arity, bits, width)) = action(&op) {
            if ["out", "coil", "device", "preset"]
                .iter()
                .any(|k| !r[*k].is_null())
            {
                return Err("mixed operand syntax".into());
            }
            let v = r["operands"]
                .as_array()
                .filter(|a| a.len() == arity)
                .ok_or("invalid data arity")?;
            let mut a: Vec<String> = v[..arity - 1]
                .iter()
                .map(|x| operand(x, bits))
                .collect::<Res<_>>()?;
            let dest = v[arity - 1]
                .as_str()
                .ok_or("invalid destination")?
                .to_uppercase();
            let kind = if op.ends_with("CMP") { "M" } else { "D" };
            let n = dest
                .strip_prefix(kind)
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or("invalid destination")?;
            if n.checked_add(width)
                .is_none_or(|n| n > if kind == "M" { 7680 } else { 8000 })
            {
                return Err("destination out of range".into());
            }
            a.push(dest);
            a
        } else {
            if !["OUT", "SET", "RST"].contains(&op.as_str()) || !r["operands"].is_null() {
                return Err("unknown rung instruction".into());
            }
            let s = ["out", "coil", "device"]
                .iter()
                .find_map(|k| r[*k].as_str().filter(|s| !s.is_empty()))
                .ok_or("missing output device")?;
            if crate::validate::address(s).is_none() {
                return Err("invalid output device".into());
            }
            let mut a = vec![s.to_ascii_uppercase()];
            if let Some(pre) = r.get("preset").filter(|v| !v.is_null()) {
                let (family, n, bit) = crate::validate::address(&a[0]).ok_or("invalid device")?;
                if op != "OUT" || bit.is_some() || !matches!(family.as_str(), "TN" | "CN") {
                    return Err("invalid timer/counter preset".into());
                }
                let wide = family == "CN" && (200..=255).contains(&n);
                a.push(out_preset(
                    pre.as_str().ok_or("invalid timer/counter preset")?,
                    wide,
                )?)
            }
            a
        };
        let mut x = Ins::new(&op, args);
        if !r["comment"].is_null() {
            let n = r["comment"].as_str().ok_or("invalid comment")?;
            if n.contains(['\r', '\n', '\0']) {
                return Err("invalid comment".into());
            }
            if !n.is_empty() {
                x.note = Some(n.into())
            }
        }
        acc.push(x)
    }
    acc.push(Ins::new("END", vec![]));
    Ok(acc)
}

#[test]
fn nullable_rungs_and_hex_outputs() {
    for dest in ["Y0A", "B1F", "D0.A"] {
        let ins = compile(&[
            json!({"logic":"X1","out":dest,"instruction":null,"operands":null,"preset":null}),
        ])
        .unwrap();
        assert_eq!(ins[1].args, [dest]);
    }
    assert!(compile(&[
        json!({"logic":"X0","out":null,"instruction":"MOV","operands":["K1","D10"],"preset":null})
    ])
    .is_ok());
}
