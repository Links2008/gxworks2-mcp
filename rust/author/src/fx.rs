//! FX operand widths and extended addresses shared by authoring and native output.
use crate::{il, Res};
use regex::Regex;
use std::sync::LazyLock;

pub fn base(op: &str) -> &str {
    op.strip_suffix('P')
        .filter(|plain| {
            il::action(plain).is_some()
                || matches!(
                    *plain,
                    "BMOV"
                        | "FMOV"
                        | "DFMOV"
                        | "ZRST"
                        | "FROM"
                        | "TO"
                        | "DFROM"
                        | "DTO"
                        | "ZCP"
                        | "DZCP"
                        | "DBAND"
                        | "DZONE"
                        | "DLIMIT"
                        | "DABS"
                        | "DSCL"
                        | "DRVI"
                        | "DRVA"
                        | "DDRVI"
                        | "DDRVA"
                        | "PLSY"
                        | "PLSR"
                        | "PLSV"
                        | "DPLSY"
                        | "DPLSR"
                        | "DPLSV"
                        | "ZRN"
                        | "DZRN"
                        | "DSZR"
                        | "DHSCS"
                        | "DHSCR"
                        | "DHSZ"
                )
        })
        .unwrap_or(op)
}

pub fn wide(op: &str, slot: usize) -> bool {
    if ["LDD", "ANDD", "ORD"].iter().any(|p| op.starts_with(p)) {
        return true;
    }
    match base(op) {
        "DFMOV" => slot < 2,
        "DPLSV" | "DHSCS" | "DHSCR" => slot == 0,
        "DABS" => slot == 2,
        "DPLSY" | "DPLSR" | "DZRN" | "DDRVI" | "DDRVA" | "DHSZ" => slot < 2,
        "DCMP" => slot < 2,
        "DZCP" => slot < 3,
        "DLIMIT" | "DBAND" | "DZONE" => slot < 4,
        "DFROM" | "DTO" => slot == 2,
        "DSZR" => false,
        _ => matches!(
            op.strip_suffix('P')
                .filter(|_| !matches!(op, "DSWAP"))
                .unwrap_or(op),
            "DINC"
                | "DDEC"
                | "DMOV"
                | "DADD"
                | "DSUB"
                | "DMUL"
                | "DDIV"
                | "DNEG"
                | "DBCD"
                | "DBIN"
                | "DINT"
                | "DGRY"
                | "DGBIN"
                | "DSWAP"
                | "DCML"
                | "DXCH"
                | "DAND"
                | "DOR"
                | "DXOR"
                | "DROR"
                | "DRCR"
                | "DROL"
                | "DRCL"
                | "DSUM"
                | "DFLT"
                | "DWSUM"
                | "DBON"
                | "DMEAN"
                | "DSER"
                | "DSORT2"
                | "DSQR"
                | "DSCL"
                | "DSCL2"
                | "DSPD"
                | "DABSD"
                | "DHCMOV"
                | "DHSCT"
                | "DABIN"
                | "DBINDA"
                | "DDABIN"
                | "DHTOS"
                | "DSTOH"
                | "DHOUR"
                | "DEXTR"
                | "DBKCMP="
                | "DBKCMP<>"
                | "DBKCMP>"
                | "DBKCMP>="
                | "DBKCMP<"
                | "DBKCMP<="
                | "DBK+"
                | "DBK-"
        ),
    }
}

pub fn sequential(op: &str) -> bool {
    il::action(base(op)).is_some()
        || matches!(
            base(op),
            "ZRST"
                | "BMOV"
                | "FMOV"
                | "DFMOV"
                | "FROM"
                | "TO"
                | "DFROM"
                | "DTO"
                | "ZCP"
                | "DZCP"
                | "DRVI"
                | "DRVA"
                | "DDRVI"
                | "DDRVA"
                | "PLSY"
                | "PLSR"
                | "PLSV"
                | "DPLSY"
                | "DPLSR"
                | "DPLSV"
                | "ZRN"
                | "DZRN"
                | "DSZR"
                | "DHSCS"
                | "DHSCR"
                | "DHSZ"
                | "DABS"
                | "DBAND"
                | "DZONE"
                | "DLIMIT"
                | "DSCL"
        )
}

#[derive(Clone, Debug)]
pub struct Extended {
    pub prefix: char,
    pub number: usize,
    pub digits: usize,
    pub index: Option<u8>,
}
impl Extended {
    pub fn at(&self, offset: usize) -> String {
        let n = self.number + offset;
        let p = self.prefix;
        if matches!(p, 'X' | 'Y') {
            format!("{p}{n:o}")
        } else {
            format!("{p}{n}")
        }
    }
    pub fn limit(&self) -> usize {
        match self.prefix {
            'X' | 'Y' => 256,
            'D' => 8000,
            'T' => 512,
            'C' => 256,
            'S' => 4096,
            'M' if self.number >= 8000 => 8512,
            'M' => 7680,
            _ => 0,
        }
    }
}

pub fn range(a: &str, b: &str) -> Option<(Extended, usize)> {
    let parse = |v: &str| {
        let prefix = v.chars().next()?;
        if !matches!(prefix, 'Y' | 'M' | 'S' | 'D' | 'T' | 'C') {
            return None;
        }
        let number = usize::from_str_radix(&v[1..], if prefix == 'Y' { 8 } else { 10 }).ok()?;
        let item = Extended {
            prefix,
            number,
            digits: 0,
            index: None,
        };
        (number < item.limit()).then_some(item)
    };
    let start = parse(a)?;
    let end = parse(b)?;
    (start.prefix == end.prefix && start.number <= end.number && start.limit() == end.limit())
        .then_some((start, end.number))
}
/// PLC-side direction and bounded span for plain FX3U communication buffers.
/// MODBUS JY997D26201 §8.3 and non-protocol mode JY997D16901.
/// RS byte packing depends on the runtime mode. Only index the buffer head.
pub(crate) fn local_buffer(i: &il::Ins, j: usize) -> Option<(&'static str, usize, bool)> {
    let a = &i.args;
    let literal = |s: &str| -> Option<usize> {
        if let Some(h) = s.strip_prefix('H') {
            usize::from_str_radix(h, 16).ok()
        } else {
            s.strip_prefix('K')?.parse().ok()
        }
    };
    let (kind, count, head_only) = match (i.op.as_str(), a.len(), j) {
        ("ADPRW", 5, 4) => {
            let (kind, max) = match literal(&a[1])? {
                3 | 4 => ("W", 125),
                16 => ("R", 123),
                _ => return None,
            };
            let count = literal(&a[3])?;
            if !(1..=max).contains(&count) {
                return None;
            }
            (kind, count, false)
        }
        ("RS", 4, 0 | 2) | ("RS2", 5, 0 | 2) if literal(&a[j + 1])? > 0 => {
            (if j == 0 { "R" } else { "W" }, 1, true)
        }
        _ => return None,
    };
    let (prefix, n, bit) = crate::device_address(&a[j])?;
    let limit = match prefix.as_str() {
        "D" => 8000,
        "R" => 32768,
        _ => return None,
    };
    (bit.is_none() && n.checked_add(count as u64)? <= limit).then_some((kind, count, head_only))
}

/// Width of a single operand in addressed units. MUL/DIV results are twice
/// the width of their inputs, and comparison results occupy three bits.
pub(crate) fn operand_width(i: &il::Ins, slot: usize, family: &str) -> usize {
    let op = base(&i.op);
    let dest = slot + 1 == i.args.len();
    if dest && matches!(op, "CMP" | "DCMP" | "ZCP" | "DZCP") {
        return 3;
    }
    if !matches!(family, "D" | "R" | "ZR" | "W") {
        return 1;
    }
    if let Some((_, bits, size)) = il::action(op) {
        return if dest { size } else { bits / 16 };
    }
    if op == "OUT"
        && slot == 1
        && crate::device_address(&i.args[0])
            .is_some_and(|(f, n, _)| f == "CN" && (200..=255).contains(&n))
    {
        return 2;
    }
    if wide(op, slot) {
        2
    } else {
        1
    }
}

pub(crate) fn transfer_count(i: &il::Ins, slot: usize) -> Option<usize> {
    match (base(&i.op), slot) {
        ("BMOV", 0 | 1) | ("FMOV" | "DFMOV", 1) | ("FROM" | "TO" | "DFROM" | "DTO", 2) => {
            block_count(i)
        }
        _ => None,
    }
}

pub fn block_count(i: &il::Ins) -> Option<usize> {
    let (slot, max) = match base(&i.op) {
        "BMOV" | "FMOV" | "DFMOV" => (2, 8192),
        "FROM" | "TO" => (3, 32767),
        "DFROM" | "DTO" => (3, 16383),
        _ => return None,
    };
    let arg = i.args.get(slot)?;
    let count = if let Some(h) = arg.strip_prefix('H') {
        usize::from_str_radix(h, 16).ok()?
    } else {
        arg.strip_prefix('K')?.parse().ok()?
    };
    (1..=max).contains(&count).then_some(count)
}
pub fn extended(arg: &str) -> Res<Option<Extended>> {
    static PAT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:K([1-8]))?([DTCXYMS])([0-9]+)(?:Z([0-7]))?$").unwrap());
    let group = arg.starts_with('K')
        && arg.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
        && arg[2..].bytes().any(|b| b.is_ascii_alphabetic());
    if !group && !(arg.starts_with(['D', 'C', 'T', 'M', 'X', 'Y', 'S']) && arg.contains('Z')) {
        return Ok(None);
    }
    let err = || format!("位组或变址操作数无效 {arg}");
    let m = PAT.captures(arg).ok_or_else(err)?;
    let digits = m
        .get(1)
        .map_or(0, |v| (v.as_str().as_bytes()[0] - b'0') as usize);
    let prefix = m[2].as_bytes()[0] as char;
    let index = m.get(4).map(|v| v.as_str().as_bytes()[0] - b'0');
    if (digits == 0) != matches!(prefix, 'D' | 'T' | 'C') || (prefix == 'S' && index.is_some()) {
        return Err(err());
    }
    let number = usize::from_str_radix(&m[3], if matches!(prefix, 'X' | 'Y') { 8 } else { 10 })
        .map_err(|_| err())?;
    let item = Extended {
        prefix,
        number,
        digits,
        index,
    };
    if number
        .checked_add((digits * 4).max(1))
        .is_none_or(|end| end > item.limit())
    {
        return Err(err());
    }
    Ok(Some(item))
}
pub fn check_operand(op: &str, slot: usize, arg: &str) -> Res<Option<Extended>> {
    let item = extended(arg)?;
    if item
        .as_ref()
        .is_some_and(|a| a.digits > 4 && !wide(op, slot))
    {
        return Err(format!(
            "{op} 的第 {} 个操作数不接受超过 K4 的位组 {arg}",
            slot + 1
        ));
    }
    Ok(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证 32 位脉冲后缀指令（P）正确保留宽操作数与顺序指令属性。
    #[test]
    fn pulse_suffix_preserves_32bit_operand_widths() {
        for (op, slot, expected) in [
            ("DDRVIP", 0, true),
            ("DDRVIP", 1, true),
            ("DDRVIP", 2, false),
            ("DDRVAP", 1, true),
            ("DPLSYP", 0, true),
            ("DPLSRP", 1, true),
            ("DPLSVP", 0, true),
            ("DPLSVP", 1, false),
            ("DZRNP", 1, true),
            ("DHSCSP", 0, true),
            ("DHSCRP", 0, true),
            ("DHSZP", 1, true),
            ("DABSP", 2, true),
        ] {
            assert_eq!(wide(op, slot), expected, "{op}[{slot}]");
            assert!(sequential(op), "{op} 应识别为顺序控制指令");
        }
    }
}
