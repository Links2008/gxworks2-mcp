use crate::{
    il::{action, counts, Ins},
    logic::build,
};
use regex::Regex;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    sync::LazyLock,
};

pub fn family(cpu: &str) -> Option<&'static str> {
    let key = cpu.to_uppercase().replace(' ', "");
    match key.as_str() {
        "FX2N" | "FX2NC" | "FX2N/FX2NC" | "FX2N-48MT-ESS/UL" => Some("FX2N"),
        "FX3G" | "FX3GC" | "FX3GA" | "FX3GE" | "FX3G/FX3GC" | "FX3G-40MT/ES" => Some("FX3G"),
        _ => ["FX3U", "FX5U", "Q", "L"]
            .into_iter()
            .find(|f| key.starts_with(f)),
    }
}
fn limit(cpu: &str, f: &str) -> Option<u64> {
    Some(match (cpu, f) {
        ("FX2N", "X" | "Y") => 184,
        ("FX3G", "X" | "Y") => 128,
        ("FX3U", "X" | "Y") => 256,
        ("FX2N", "M") => 3072,
        ("FX3G" | "FX3U", "M") => 7680,
        ("FX2N", "S") => 1000,
        ("FX3G" | "FX3U", "S") => 4096,
        ("FX2N" | "FX3G" | "FX3U", "D") => 8000,
        ("FX2N", "T") => 256,
        ("FX3G", "T") => 320,
        ("FX3U", "T") => 512,
        ("FX2N" | "FX3G" | "FX3U", "C") => 256,
        ("FX2N" | "FX3G" | "FX3U", "V" | "Z") => 8,
        ("FX3G", "R") => 24000,
        ("FX3U", "R") => 32768,
        ("Q" | "L" | "FX5U", "X" | "Y" | "M" | "L" | "R" | "S" | "B" | "W") => {
            if f == "R" {
                32768
            } else {
                8192
            }
        }
        ("Q" | "L" | "FX5U", "D") => 12288,
        ("Q" | "L" | "FX5U", "T") => 2048,
        ("Q" | "L" | "FX5U", "C") => 1024,
        ("Q" | "L", "ZR") => 65536,
        _ => return None,
    })
}
static ADDR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(STN|STS|STC|TN|TS|TC|CS|CN|CC|SM|SD|SB|SW|DX|DY|ZR|X|Y|M|L|F|V|B|S|D|W|R|Z|T|C)([0-9A-F]+)(?:\.([0-9A-F]))?$").unwrap()
});
pub fn address(s: &str) -> Option<(String, u64, Option<String>)> {
    let a = ADDR.captures(s)?;
    let f = a[1].to_ascii_uppercase();
    let radix = if matches!(
        f.as_str(),
        "X" | "Y" | "B" | "W" | "SB" | "SW" | "DX" | "DY" | "ZR"
    ) {
        16
    } else {
        10
    };
    let n = u64::from_str_radix(&a[2], radix).ok()?;
    Some((
        match f.as_str() {
            "T" => "TN".into(),
            "C" => "CN".into(),
            _ => f,
        },
        n,
        a.get(3).map(|m| m.as_str().to_uppercase()),
    ))
}
pub(crate) fn table_address(s: &str, cpu: &str) -> Option<String> {
    let key = canonical(s)?;
    if key.starts_with(['X', 'Y']) {
        let profile = family(cpu)?;
        let radix = if matches!(profile, "FX2N" | "FX3G" | "FX3U") {
            8
        } else {
            16
        };
        let number = u64::from_str_radix(&key[1..], radix).ok()?;
        if number >= limit(profile, &key[..1])? {
            return None;
        }
    }
    Some(key)
}
pub fn canonical(s: &str) -> Option<String> {
    let (f, n, bit) = address(s)?;
    let idx = if matches!(
        f.as_str(),
        "X" | "Y" | "B" | "W" | "SB" | "SW" | "DX" | "DY" | "ZR"
    ) {
        format!("{n:X}")
    } else {
        n.to_string()
    };
    Some(format!(
        "{f}{idx}{}",
        bit.map(|v| format!(".{v}")).unwrap_or_default()
    ))
}
fn issue(
    issues: &mut Vec<Value>,
    sev: &str,
    code: &str,
    msg: impl Into<String>,
    line: Option<usize>,
    dev: Option<&str>,
) {
    issues.push(json!({"severity":sev,"code":code,"message":msg.into(),"line":line,"step":null,"device":dev}))
}
/// Source IL and structured rungs use the same FX3U output contract.
pub(crate) fn check_fx_out(ins: &Ins) -> crate::Res<()> {
    let target = ins.args.first().ok_or("OUT 缺少目标")?.to_ascii_uppercase();
    let invalid = || format!("OUT 的目标或操作数数量无效：{}", ins.body());
    let (family, n, bit) = if let Some(x) = crate::fx::extended(&target)? {
        match (x.prefix, x.digits) {
            ('T', 0) => ("TN".into(), x.number as u64, None),
            ('C', 0) if x.number < 200 => ("CN".into(), x.number as u64, None),
            _ => return Err(invalid()),
        }
    } else {
        address(&target).ok_or_else(invalid)?
    };
    if bit.is_some() {
        if family == "D" {
            return Err(format!(
                "当前原生写入尚未验证 D 寄存器位线圈的编码：{target}"
            ));
        }
        return Err(invalid());
    }
    match family.as_str() {
        "Y" if u64::from_str_radix(&target[1..], 8).is_ok_and(|v| v < 256) => {}
        "M" if n < 7680 || (8000..=8511).contains(&n) => {}
        "S" if n < 4096 => {}
        "TN" | "CN" if n < if family == "TN" { 512 } else { 256 } => {
            if ins.args.len() != 2 {
                return Err(format!("OUT {target} 需要一个定时器或计数器设定值"));
            }
            crate::il::out_preset(&ins.args[1], family == "CN" && n >= 200)?;
            return Ok(());
        }
        _ => return Err(invalid()),
    }
    if ins.args.len() != 1 {
        return Err(invalid());
    }
    Ok(())
}

pub fn validate(p: &[Ins], cpu: &str) -> Value {
    let mut v = Vec::new();
    let ends: Vec<_> = p
        .iter()
        .enumerate()
        .filter(|(_, x)| x.op == "END")
        .map(|(i, _)| i + 1)
        .collect();
    if p.is_empty() {
        issue(
            &mut v,
            "error",
            "EMPTY",
            "program contains no instructions",
            None,
            None,
        )
    } else if ends.is_empty() {
        issue(
            &mut v,
            "error",
            "MISSING_END",
            "program has no END instruction; GX Works2 needs END (or FEND for a sub-program)",
            None,
            None,
        )
    } else if ends.len() > 1 {
        issue(
            &mut v,
            "error",
            "MULTIPLE_END",
            format!(
                "program contains {} END instructions; the first one ends the scan",
                ends.len()
            ),
            None,
            None,
        )
    } else if crate::has_unreachable_code(p) {
        issue(
            &mut v,
            "error",
            "CODE_AFTER_END",
            format!(
                "{} instruction(s) follow END and never execute; move them before END",
                p.len() - ends[0]
            ),
            Some(ends[0]),
            None,
        )
    }
    let labels: HashSet<_> = p
        .iter()
        .filter_map(|x| x.label.as_ref().map(|l| l.to_uppercase()))
        .collect();
    let mut loops = 0;
    let mut mcs = 0;
    let mut writers: BTreeMap<String, Vec<(&str, Option<&str>, usize)>> = BTreeMap::new();
    let mut state = None;
    let mut active = Vec::<&str>::new();
    let mut joined = BTreeMap::<usize, Vec<&str>>::new();
    let profile = family(cpu);
    let fx = cpu.to_ascii_uppercase().starts_with("FX");
    let mut steps = HashSet::new();
    let mut timers: BTreeMap<&str, HashSet<String>> = BTreeMap::new();
    for (i, ins, follows_stl) in crate::il::scan_steps(p) {
        let line = Some(i + 1);
        if matches!(ins.op.as_str(), "NOP" | "NOPLF" | "END") && !ins.args.is_empty() {
            issue(
                &mut v,
                "error",
                "UNEXPECTED_OPERAND",
                format!("{} 不接受操作数", ins.op),
                line,
                None,
            );
        }
        if fx
            && follows_stl
            && crate::il::contact(&ins.op).is_some_and(|(op, _)| !op.starts_with("LD"))
        {
            issue(
                &mut v,
                "error",
                "STL_FIRST_CONTACT",
                "STL 后的首个触点必须从 LD 类指令开始",
                line,
                None,
            );
        }
        match ins.op.as_str() {
            "CJ" | "CJP" | "JMP" | "SCJ" | "CALL" | "CALLP" => {
                let Some(t) = ins.args.first() else {
                    issue(
                        &mut v,
                        "error",
                        "MISSING_OPERAND",
                        "跳转或调用缺少目标",
                        line,
                        None,
                    );
                    continue;
                };
                if !t.bytes().all(|c| c.is_ascii_digit()) && !labels.contains(&t.to_uppercase()) {
                    issue(
                        &mut v,
                        "warning",
                        "LABEL_NOT_FOUND",
                        format!("{} jumps to '{t}' but no line defines that label", ins.op),
                        line,
                        None,
                    )
                }
            }
            "FOR" => loops += 1,
            "NEXT" if loops == 0 => issue(
                &mut v,
                "error",
                "UNBALANCED_NEXT",
                "NEXT without a matching FOR",
                line,
                None,
            ),
            "NEXT" => loops -= 1,
            "MC" | "MCB" => mcs += 1,
            "MCR" | "MCRB" if mcs == 0 => issue(
                &mut v,
                "error",
                "UNBALANCED_MCR",
                "MCR without a matching MC",
                line,
                None,
            ),
            "MCR" | "MCRB" => mcs -= 1,
            "STL" => {
                let Some(step) = ins.args.first() else {
                    issue(
                        &mut v,
                        "error",
                        "MISSING_OPERAND",
                        "STL 缺少状态号",
                        line,
                        None,
                    );
                    state = None;
                    continue;
                };
                if fx
                    && (ins.args.len() != 1
                        || !step.strip_prefix('S').is_some_and(|s| {
                            s.bytes().all(|c| c.is_ascii_digit())
                                && s.parse::<u16>().is_ok_and(|n| n < 4096)
                        }))
                {
                    issue(
                        &mut v,
                        "error",
                        "INVALID_STL_STATE",
                        "STL 需要一个有效的 S 状态地址",
                        line,
                        Some(step),
                    );
                }
                if !follows_stl {
                    active.clear();
                }
                if active.len() >= 8 {
                    issue(
                        &mut v,
                        "error",
                        "STL_JOIN_LIMIT",
                        "连续 STL 汇合最多 8 个状态",
                        line,
                        Some(step),
                    );
                } else {
                    active.push(step);
                }
                state = Some(step.as_str());
                if !steps.insert(step.as_str()) {
                    issue(
                        &mut v,
                        "warning",
                        "STL_STATE_DUPLICATE",
                        "同一状态在本程序中出现多个 STL 定义",
                        None,
                        Some(step),
                    )
                }
            }
            "RET" | "FEND" | "END" => {
                if fx && ins.op == "RET" && (state.is_none() || !ins.args.is_empty()) {
                    issue(
                        &mut v,
                        "error",
                        "UNMATCHED_RET",
                        "RET 应无参数，并结束已打开的 STL 段",
                        line,
                        None,
                    );
                } else if fx && ins.op != "RET" && state.is_some() {
                    issue(
                        &mut v,
                        "error",
                        "MISSING_RET",
                        "步进梯形图在 END 或 FEND 前需要 RET",
                        line,
                        None,
                    );
                }
                state = None;
                active.clear();
            }
            _ => {}
        }
        if profile == Some("FX3U") && ins.op == "OUT" {
            if let Err(reason) = check_fx_out(ins) {
                issue(
                    &mut v,
                    "error",
                    "INVALID_OUT",
                    reason,
                    line,
                    ins.args.first().map(String::as_str),
                );
            }
        }
        if ins.coil() && !ins.args.is_empty() {
            let d = canonical(&ins.args[0]).unwrap_or_else(|| ins.args[0].to_uppercase());
            if d.starts_with("TN") && ins.op == "OUT" {
                for &s in &active {
                    timers.entry(s).or_default().insert(d.clone());
                }
            }
            if active.len() > 1 {
                joined.insert(i + 1, active.clone());
            }
            writers.entry(d).or_default().push((&ins.op, state, i + 1))
        }
        if let Some((arity, _, _)) = action(&ins.op) {
            if ins.args.len() != arity {
                issue(
                    &mut v,
                    "error",
                    "MISSING_OPERAND",
                    "数据指令操作数数量错误",
                    line,
                    None,
                )
            }
        }
        if matches!(ins.op.as_str(), "DMOV" | "DADD" | "DSUB" | "DMUL" | "DDIV") {
            if let Some(dest) = ins.args.last() {
                if address(dest).is_some_and(|(f, _, bit)| {
                    bit.is_some()
                        || matches!(
                            f.as_str(),
                            "X" | "Y"
                                | "M"
                                | "L"
                                | "SM"
                                | "B"
                                | "S"
                                | "V"
                                | "F"
                                | "TS"
                                | "TC"
                                | "CS"
                                | "CC"
                        )
                }) {
                    issue(
                        &mut v,
                        "error",
                        "BAD_DESTINATION",
                        format!(
                            "32-bit instruction {} cannot target bit device {dest}",
                            ins.op
                        ),
                        line,
                        None,
                    )
                }
            }
        }
        let Some(profile) = profile else { continue };
        for (slot, a) in ins.args.iter().enumerate() {
            if profile == "FX3U" {
                if let Err(e) = crate::fx::check_operand(&ins.op, slot, &a.to_ascii_uppercase()) {
                    issue(&mut v, "error", "FX_OPERAND_RANGE", e, line, Some(a));
                    continue;
                }
            }
            let Some((f, mut n, _)) = address(a) else {
                continue;
            };
            let f = match f.as_str() {
                "TN" | "TS" | "TC" => "T",
                "CN" | "CS" | "CC" => "C",
                f => f,
            };
            if matches!(profile, "FX2N" | "FX3G" | "FX3U") {
                if f == "D" {
                    let width = crate::fx::operand_width(ins, slot, f)
                        * crate::fx::transfer_count(ins, slot).unwrap_or(1);
                    let end = if n < 8000 {
                        8000
                    } else if profile == "FX2N" {
                        8256
                    } else {
                        8512
                    };
                    if width > 1 && n.checked_add(width as u64).is_none_or(|v| v > end) {
                        issue(
                            &mut v,
                            "error",
                            "D_REGISTER_BANK_CROSSING",
                            format!("{a} 起连续 {width} 个字超出同一 D 寄存器区"),
                            line,
                            Some(a),
                        );
                        continue;
                    }
                }
                if matches!(f, "X" | "Y") {
                    let Ok(ix) = u64::from_str_radix(&a[1..], 8) else {
                        issue(
                            &mut v,
                            "error",
                            "FX_OCTAL_ADDRESS",
                            format!("{cpu} 的 X/Y 地址必须为八进制：{a}"),
                            line,
                            None,
                        );
                        continue;
                    };
                    n = ix
                }
                if matches!(f, "M" | "D")
                    && (8000..=if profile == "FX2N" { 8255 } else { 8511 }).contains(&n)
                {
                    continue;
                }
            }
            let strict = matches!(profile, "FX2N" | "FX3G") || matches!(f, "V" | "Z");
            match limit(profile, f) {
                Some(max) if n >= max => issue(
                    &mut v,
                    if strict { "error" } else { "warning" },
                    "DEVICE_OUT_OF_RANGE",
                    format!("{a} exceeds the {f} range of {cpu}"),
                    line,
                    Some(a),
                ),
                None if strict => issue(
                    &mut v,
                    "error",
                    "UNSUPPORTED_DEVICE",
                    format!("{cpu} 的基础编程配置不支持 {a}"),
                    line,
                    Some(a),
                ),
                _ => {}
            }
        }
    }
    if loops > 0 {
        issue(
            &mut v,
            "error",
            "UNBALANCED_FOR",
            format!("{loops} FOR loop(s) without NEXT"),
            None,
            None,
        )
    }
    if mcs > 0 {
        issue(
            &mut v,
            "error",
            "UNBALANCED_MC",
            format!("{mcs} MC block(s) without MCR"),
            None,
            None,
        )
    }
    match build(p, fx) {
        Err(e) => issue(&mut v, "error", "LOGIC_STRUCTURE", e, None, None),
        Ok(rs) => {
            for r in rs {
                if r.ins.op == "UNUSED" {
                    issue(
                        &mut v,
                        "error",
                        "DANGLING_LOGIC",
                        "logic is never consumed by an output; add OUT/ANB/ORB or remove it",
                        None,
                        None,
                    )
                }
            }
        }
    }
    let mut ordered_writers: Vec<_> = writers.into_iter().collect();
    ordered_writers.sort_by_key(|(_, sites)| sites[0].2);
    for (device, sites) in ordered_writers {
        let ops: HashSet<_> = sites.iter().map(|s| s.0).collect();
        if sites.len() > 1 {
            let gated = sites.iter().all(|s| s.0 == "OUT" && s.1.is_some())
                && sites.iter().map(|s| s.1).collect::<HashSet<_>>().len() == sites.len();
            let (sev, code, msg) = if fx
                && device.starts_with('S')
                && ops.iter().all(|o| matches!(*o, "SET" | "RST" | "OUT"))
            {
                (
                    "info",
                    "WRITE_STATE_CONTROL",
                    "步骤初始化、转移或复位；需结合状态流分析",
                )
            } else if ops.iter().all(|o| matches!(*o, "SET" | "RST")) {
                (
                    "info",
                    "WRITE_LATCH",
                    "置位/复位写入：同时满足时按执行顺序决定最终状态",
                )
            } else if (device.starts_with("TN") || device.starts_with("CN"))
                && ops.iter().all(|o| matches!(*o, "RST" | "OUT"))
                && ops.contains("RST")
                && (sites.iter().filter(|s| s.0 == "OUT").count() <= 1 || gated)
            {
                (
                    "info",
                    "WRITE_TIMER_COUNTER_RESET",
                    "定时器/计数器驱动与复位；需核对复位条件",
                )
            } else if gated {
                (
                    "info",
                    "WRITE_STL_STATE_OUTPUT",
                    "不同 STL 状态复用输出；未证明并发路径或输出互锁",
                )
            } else {
                (
                    "warning",
                    "DOUBLE_COIL",
                    "同一输出存在多处驱动，需核对扫描顺序及覆盖关系",
                )
            };
            issue(&mut v, sev, code, msg, Some(sites[0].2), Some(&device))
        }
        if device.starts_with(['M', 'Y']) && ops.contains("SET") && !ops.contains("RST") {
            issue(
                &mut v,
                "info",
                "LATCH_RESET_NOT_FOUND",
                "本程序内未找到显式 RST；请核对保持及外部复位约定",
                None,
                Some(&device),
            )
        }
        if fx && device.starts_with('S') {
            for (op, st, l) in &sites {
                for &src in joined.get(l).map(|v| v.as_slice()).unwrap_or(st.as_slice()) {
                    if matches!(*op, "OUT" | "SET") {
                        if !steps.contains(device.as_str()) {
                            issue(
                                &mut v,
                                "warning",
                                "STL_TARGET_UNDEFINED",
                                "本程序未定义该转移目标；如为跨程序状态需另行核对",
                                Some(*l),
                                Some(&device),
                            )
                        }
                        if let (Some(a), Some(b)) = (timers.get(src), timers.get(device.as_str())) {
                            for t in a.intersection(b) {
                                issue(
                                    &mut v,
                                    "warning",
                                    "STL_TIMER_REUSE",
                                    format!(
                                        "{src} → {device} 相邻步骤复用定时器，转移时可能不清零"
                                    ),
                                    Some(*l),
                                    Some(t),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
    if p.len() > 4000 {
        issue(
            &mut v,
            "info",
            "LARGE_PROGRAM",
            format!(
                "program has {} instructions; consider splitting into sub-programs",
                p.len()
            ),
            None,
            None,
        )
    }
    if v.is_empty() {
        issue(
            &mut v,
            "info",
            "OK",
            format!(
                "program passed all checks ({} instructions, {} distinct mnemonics)",
                p.len(),
                counts(p).as_object().unwrap().len()
            ),
            None,
            None,
        )
    }
    let errors = v.iter().filter(|e| e["severity"] == "error").count();
    let warnings = v.iter().filter(|e| e["severity"] == "warning").count();
    json!({"ok":errors==0,"errors":errors,"warnings":warnings,"issues":v})
}
