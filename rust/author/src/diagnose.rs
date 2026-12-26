use crate::{
    analysis::Sites,
    il::{self, Ins},
    logic::{Node, Rung},
    Res,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Canonical QnUDV addresses and register widths used by the simulator and replay.
pub fn q_layout(device: &str, kind: Option<&str>) -> Res<(String, i64, i64, Option<String>)> {
    let s = device.to_ascii_uppercase();
    let f = [
        "SM", "SD", "TS", "TN", "CS", "CN", "X", "Y", "M", "D", "B", "W", "L", "T", "C",
    ]
    .into_iter()
    .find(|p| s.starts_with(p))
    .ok_or("未知 Q 软元件")?;
    let hex = matches!(f, "X" | "Y" | "B" | "W");
    let digits = &s[f.len()..];
    if digits.is_empty() || !digits.bytes().all(|v| v.is_ascii_hexdigit()) {
        return Err("无效 Q 软元件地址".into());
    }
    let n = u32::from_str_radix(digits, if hex { 16 } else { 10 }).map_err(|_| "无效 Q 地址")?;
    let limit = match f {
        "X" | "Y" => 4096,
        "D" => 12288,
        "SM" | "SD" => 2048,
        "TS" | "TN" | "CS" | "CN" | "T" | "C" => 1024,
        _ => 8192,
    };
    if n >= limit {
        return Err("超出 Q 仿真访问范围".into());
    }
    let word = matches!(f, "D" | "W" | "SD" | "CN" | "TN");
    let fmt = kind.unwrap_or(if word { "uint16" } else { "bit" });
    let bits = match fmt {
        "bit" if !word => 1,
        "int16" | "uint16" if word => 16,
        "int32" | "uint32" if matches!(f, "D" | "W") && n + 1 < limit => 32,
        _ => return Err("Q 数据类型与地址不符或双字越界".into()),
    };
    let family = match f {
        "TS" => "T",
        "CS" => "C",
        _ => f,
    };
    let label = |i: u32| {
        if hex {
            format!("{family}{i:X}")
        } else {
            format!("{family}{i}")
        }
    };

    let (lo, hi) = if fmt.starts_with("int") {
        (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1)
    } else {
        (0, (1i64 << bits) - 1)
    };
    Ok((label(n), lo, hi, (bits == 32).then(|| label(n + 1))))
}
pub fn point_for(name: &str, q: bool) -> Res<(String, bool, i64, i64)> {
    if !q {
        return point(name);
    }
    let (k, lo, hi, _) = q_layout(name, None)?;
    Ok((k, hi == 1, lo, hi))
}
pub fn point(s: &str) -> Res<(String, bool, i64, i64)> {
    let s = s.to_ascii_uppercase();
    let split = s
        .find(|c: char| c.is_ascii_digit())
        .ok_or("invalid snapshot device")?;
    let (f, idx) = s.split_at(split);
    let oct = matches!(f, "X" | "Y");
    let n =
        u32::from_str_radix(idx, if oct { 8 } else { 10 }).map_err(|_| "invalid device number")?;
    let limit = match f {
        "X" | "Y" | "C" | "CN" => 256,
        "T" | "TN" => 512,
        "S" => 4096,
        "D" => 8512,
        "M" => 7680,
        _ => return Err("仅支持 X/Y/M/S/T/TN/C/CN/D".into()),
    };
    if n >= limit && !(f == "M" && (8000..8512).contains(&n)) {
        return Err("超出已验证的软元件范围".into());
    }
    let (bit, lo, hi) = match f {
        "CN" if n >= 200 => (false, i32::MIN as i64, i32::MAX as i64),
        "D" => (false, -32768, 65535),
        "CN" | "TN" => (false, 0, 65535),
        _ => (true, 0, 1),
    };
    let key = if oct {
        format!("{f}{n:o}")
    } else {
        format!("{f}{n}")
    };
    Ok((key, bit, lo, hi))
}
fn high_word(index: u32) -> Res<String> {
    if !matches!(index, 0..=7998 | 8000..=8510) {
        return Err("D 双字不可跨普通区和特殊区，也不能超过 D8511".into());
    }
    Ok(format!("D{}", index + 1))
}
/// Interpret one simulator value without inferring a type from its magnitude.
/// D double words occupy a second register. CN200..CN255 are a single counter.
pub fn sample_layout(name: &str, kind: Option<&str>) -> Res<(String, i64, i64, Option<String>)> {
    let (key, bit, lo, hi) = point(name)?;
    let wide_counter = key.starts_with("CN") && hi == i32::MAX as i64;
    let mut high = None;
    let (min, max) = match kind {
        None => (lo, hi),
        Some("bit") if bit => (0, 1),
        Some("int16") if !bit && !wide_counter => (i16::MIN as i64, i16::MAX as i64),
        Some("uint16") if !bit && !wide_counter => (0, u16::MAX as i64),
        Some("int32" | "uint32") if key.starts_with('D') || wide_counter => {
            if let Some(d) = key.strip_prefix('D') {
                high = Some(high_word(d.parse().map_err(|_| "无效 D 地址")?)?);
            }
            if kind == Some("int32") {
                (i32::MIN as i64, i32::MAX as i64)
            } else {
                (0, u32::MAX as i64)
            }
        }
        _ => return Err(format!("{name} 采样类型无效")),
    };
    Ok((key, min, max, high))
}
struct Eval<'a> {
    v: BTreeMap<String, i64>,
    points: BTreeSet<String>,
    comments: &'a BTreeMap<String, String>,
    visited: usize,
}
impl Eval<'_> {
    fn number(&mut self, s: &str, bits: u8) -> Res<Option<i64>> {
        let s = s.to_ascii_uppercase();
        let (f, n) = s.split_at_checked(1).ok_or("empty operand")?;
        if f == "K" {
            let n = n.parse::<i64>().map_err(|_| "invalid constant")?;
            if !(-(1i64 << (bits - 1))..(1i64 << (bits - 1))).contains(&n) {
                return Err("K 常量超出运算位宽".into());
            }
            return Ok(Some(n));
        }
        let mut raw = if f == "H" {
            let v = i64::from_str_radix(n, 16).map_err(|_| "invalid hex constant")?;
            if v < 0 || v >= (1i64 << bits) {
                return Err("H 常量超出运算位宽".into());
            }
            v
        } else {
            let idx = n.parse::<u32>().map_err(|_| "invalid data operand")?;
            if !matches!(f, "D" | "T" | "C") {
                return Err("数据操作数须为 D/T/C 地址或 K/H 常量".into());
            }
            if bits == 32 && (f == "T" || f == "C" && idx < 200)
                || bits == 16 && f == "C" && idx >= 200
            {
                return Err("比较位宽与操作数不匹配".into());
            }
            let name = if f == "D" {
                format!("D{idx}")
            } else {
                format!("{f}N{idx}")
            };
            point(&name)?;
            self.points.insert(name.clone());
            let mut val = self.v.get(&name).copied();
            if f == "D" && bits == 32 {
                let high = high_word(idx)?;
                self.points.insert(high.clone());
                val = val
                    .zip(self.v.get(&high))
                    .map(|(lo, hi)| (lo & 0xffff) | ((hi & 0xffff) << 16))
            }
            let Some(v) = val else { return Ok(None) };
            v
        };
        raw &= (1i64 << bits) - 1;
        if raw & (1i64 << (bits - 1)) != 0 {
            raw -= 1i64 << bits
        }
        Ok(Some(raw))
    }
    fn eval(&mut self, n: Option<&Node>, depth: usize) -> Res<Value> {
        self.visited += 1;
        if self.visited > 4096 {
            return Err("诊断条件节点超过4096个".into());
        }
        if depth > 32 {
            return Ok(json!({"kind":"unknown","value":null,"reason":"条件深度超过32层"}));
        }
        let Some(n) = n else {
            return Ok(json!({"kind":"constant","value":true}));
        };
        match n {
            Node::Inv(child) => {
                let c = self.eval(Some(child), depth + 1)?;
                Ok(json!({"kind":"not","value":c["value"].as_bool().map(|v|!v),"children":[c]}))
            }
            Node::Join(and, parts) => {
                let c: Vec<_> = parts
                    .iter()
                    .map(|x| self.eval(Some(x), depth + 1))
                    .collect::<Res<_>>()?;
                let decisive = !*and;
                let v = if c.iter().any(|x| x["value"].as_bool() == Some(decisive)) {
                    Some(decisive)
                } else if c.iter().any(|x| x["value"].is_null()) {
                    None
                } else {
                    Some(*and)
                };
                Ok(json!({"kind":if *and{"all"}else{"any"},"value":v,"children":c}))
            }
            Node::Leaf(c) => {
                let t: Vec<_> = c.device.split_whitespace().collect();
                if let [left, op, right] = t.as_slice() {
                    let ab = self
                        .number(left, c.bits)
                        .and_then(|a| self.number(right, c.bits).map(|b| (a, b)));
                    let (a, b) = match ab {
                        Ok(ab) => ab,
                        Err(e) => {
                            return Ok(
                                json!({"kind":"unknown","value":null,"expression":c.device,"reason":e}),
                            )
                        }
                    };
                    let v = a.zip(b).map(|(a, b)| match *op {
                        "=" => a == b,
                        "<>" => a != b,
                        ">" => a > b,
                        ">=" => a >= b,
                        "<" => a < b,
                        _ => a <= b,
                    });
                    return Ok(
                        json!({"kind":"comparison","expression":c.device,"bits":c.bits,"operator":op,"leftOperand":left,"rightOperand":right,"leftActual":a,"rightActual":b,"value":v,"reason":if v.is_some(){"快照数值比较"}else{"缺少比较操作数采样值"}}),
                    );
                }
                let Ok((key, true, _, _)) = point(&c.device) else {
                    return Ok(
                        json!({"kind":"unknown","value":null,"expression":c.device,"reason":"该触点类型暂不求值"}),
                    );
                };
                self.points.insert(key.clone());
                let actual = self.v.get(&key).copied();
                let value = if c.edge.is_some() {
                    None
                } else {
                    actual.map(|v| (v != 0) != c.negated)
                };
                Ok(
                    json!({"kind":"contact","device":key,"label":self.comments.get(&key).map(|s|s.chars().take(200).collect::<String>()).unwrap_or_default(),"actual":actual,"negated":c.negated,"edge":c.edge,"value":value,"reason":if c.edge.is_some(){"需要前一扫描的边沿信息"}else if actual.is_none(){"缺少采样值"}else{"快照触点"}}),
                )
            }
        }
    }
}
fn unmet(tree: &Value, wanted: bool) -> Option<Value> {
    if tree["value"].as_bool() == Some(wanted) {
        return None;
    }
    let kind = tree["kind"].as_str().unwrap_or("");
    if kind == "not" {
        return unmet(&tree["children"][0], !wanted);
    }
    if kind == "all" || kind == "any" {
        let children: Vec<_> = tree["children"]
            .as_array()?
            .iter()
            .filter_map(|x| unmet(x, wanted))
            .collect();
        return Some(
            json!({"join":if wanted{kind}else if kind=="all"{"any"}else{"all"},"children":children}),
        );
    }
    let mut v = tree.clone();
    if kind == "contact" {
        v["required"] = ((wanted != tree["negated"].as_bool().unwrap_or(false)) as u8).into()
    }
    if kind == "comparison" {
        let op = tree["operator"].as_str().unwrap_or("=");
        v["requiredResult"] = wanted.into();
        v["requiredComparison"] = if wanted {
            op
        } else {
            match op {
                "=" => "<>",
                "<>" => "=",
                "<" => ">=",
                "<=" => ">",
                ">" => "<=",
                _ => "<",
            }
        }
        .into()
    }
    Some(v)
}
pub fn diagnose(
    name: &str,
    cpu: &str,
    p: &[Ins],
    rs: &[Rung],
    sites: &Sites,
    comments: &BTreeMap<String, String>,
    a: &Value,
) -> Res<Value> {
    if crate::native_fx_group(cpu).is_none() {
        return Err("不动作诊断需要受支持的 FX 梯形图".into());
    }
    let (target, bit, _, _) = point(crate::text(a, "device", "")?)?;
    if !bit || !(target.starts_with('Y') || target.starts_with('M')) {
        return Err("诊断目标目前限Y/M位输出".into());
    }
    let Some(snap) = a["snapshot"].as_object() else {
        return Ok(
            json!({"ok":false,"readOnly":true,"physicalPlc":false,"error":"当前 Rust 后端没有模拟器快照，请传 snapshot"}),
        );
    };
    if snap.len() > 256 || p.len() > 8192 {
        return Err("快照或程序超过诊断范围".into());
    }
    let mut eval = Eval {
        v: BTreeMap::new(),
        points: BTreeSet::from([target.clone(), "M8000".into()]),
        comments,
        visited: 0,
    };
    load_samples(&mut eval, a, snap)?;
    let writers: BTreeSet<_> = sites
        .get(&target)
        .into_iter()
        .flatten()
        .filter(|s| s["kind"].as_str().unwrap().contains('W'))
        .filter_map(|s| s["rung"].as_u64().map(|v| v as usize))
        .collect();
    if writers.len() > 32 {
        return Err("同一目标写入点超过32处".into());
    }
    let mut rows = vec![];
    for idx in writers {
        if let Some(r) = rs.iter().find(|r| r.steps.1 == idx) {
            let tree = eval.eval(r.node.as_ref(), 0)?;
            rows.push(json!({"line":idx+1,"instruction":r.ins.body(),"mnemonic":r.ins.op,"comment":r.ins.note.as_deref().unwrap_or("").chars().take(200).collect::<String>(),"condition":tree["value"],"evidence":tree,"unmet":unmet(&tree,true)}))
        }
    }
    if eval.points.len() > 256 {
        return Err("所需采样地址超过256个".into());
    }
    let unsupported: BTreeSet<_> = p
        .iter()
        .filter(|i| {
            il::contact(&i.op).is_none()
                && !i.coil()
                && !crate::fx::sequential(&i.op)
                && !il::STRUCT.contains(&i.op.as_str())
                && !["MPS", "MRD", "MPP", "ANB", "ORB", "INV", "STL"].contains(&i.op.as_str())
        })
        .map(|i| &i.op)
        .collect();
    let grouped: Vec<_> = sites
        .get(&target)
        .into_iter()
        .flatten()
        .filter(|s| s["grouped"] == true && s["kind"].as_str().is_some_and(|k| k.contains('W')))
        .map(|s| json!({"line":s["rung"].as_u64().unwrap_or(0)+1,"instruction":s["instruction"]}))
        .collect();
    let actual = eval.v.get(&target);
    let (status, msg) = if eval.v.get("M8000") == Some(&0) {
        ("cpu_stopped", "快照显示CPU停止，需先核对运行状态。")
    } else if actual == Some(&1) {
        ("active", "采样逻辑输出为1；机械是否到位仍需现场反馈。")
    } else if !grouped.is_empty() {
        (
            "unsupported_context",
            "检测到包含目标的位组操作，需核对写入范围和扫描顺序。",
        )
    } else if rows.is_empty() {
        (
            "no_writer",
            "当前支持的交叉引用中未找到该目标的写入，请核对程序范围与外部映射。",
        )
    } else if actual.is_none() {
        (
            "unknown",
            "采样缺失或条件需要历史/当前未支持的语义，不能确定阻断原因。",
        )
    } else if !unsupported.is_empty() {
        (
            "unsupported_context",
            "程序含当前未解释的控制流，不能认定该回路已执行。",
        )
    } else if rows.len() == 1
        && rows[0]["condition"] == false
        && matches!(
            rows[0]["mnemonic"].as_str(),
            Some(
                "DDRVI" | "DDRVA" | "DRVI" | "DRVA" | "DPLSY" | "DPLSR" | "DZRN" | "DSZR" | "DPLSV"
            )
        )
    {
        ("blocked","当前快照下定位或脉冲指令的启动条件未满足。已有动作是否仍在执行须结合历史与驱动状态核对。")
    } else if rows.iter().any(|r| r["mnemonic"] != "OUT") {
        (
            "history_required",
            "存在锁存、脉冲或数据指令写入，需结合执行历史判定。",
        )
    } else if rows.len() > 1 {
        (
            "multiple_writers",
            "目标有多处驱动，需结合扫描顺序与活动步骤判定。",
        )
    } else {
        match rows[0]["condition"].as_bool() {
            Some(true) => (
                "condition_disagrees",
                "快照中条件满足而输出为0，需核对程序版本、扫描时序及输出控制。",
            ),
            Some(false) => (
                "blocked",
                "所选程序与快照对应时，驱动条件未满足；all表示全部，any表示任选一路。",
            ),
            None => (
                "unknown",
                "采样缺失或条件需要历史/当前未支持的语义，不能确定阻断原因。",
            ),
        }
    };
    let missing: Vec<_> = eval
        .points
        .iter()
        .filter(|d| !eval.v.contains_key(*d))
        .collect();
    Ok(
        json!({"ok":true,"readOnly":true,"physicalPlc":false,"project":name,"programSha256":format!("{:x}",Sha256::digest(il::render(p))),"device":target,"actual":actual,"status":status,"summary":msg,"writers":rows,"requiredDevices":eval.points,"missingDevices":missing,"groupedOperands":grouped,"unsupportedInstructions":unsupported,"programMatchVerified":false,"sampling":{"source":"provided snapshot","sampledAt":null,"atomic":false},"limitations":["单次非原子采样，不能排除采样间瞬变。","未自动核对所选程序与模拟器实际程序版本。","不从逻辑快照认定硬件或机械故障。"]}),
    )
}

fn load_samples(eval: &mut Eval<'_>, a: &Value, snap: &serde_json::Map<String, Value>) -> Res<()> {
    if !a["snapshot_types"].is_null()
        && a["snapshot_types"].as_object().is_none_or(|types| {
            types
                .iter()
                .any(|(key, typ)| !snap.contains_key(key) || !typ.is_string())
        })
    {
        return Err("snapshot_types 只能为已提供的地址指定类型".into());
    }
    for (s, v) in snap {
        let direct = a["snapshot_types"].get(s).and_then(Value::as_str);
        let (k, lo, hi, high) = sample_layout(s, direct)?;
        let mut i = v
            .as_i64()
            .filter(|v| (lo..=hi).contains(v))
            .ok_or("采样类型或数值无效")?;
        if let Some(next) = high {
            if eval.v.insert(next, (i >> 16) & 65535).is_some() {
                return Err("双字快照地址重叠".into());
            }
            i &= 65535;
        }
        if eval.v.insert(k, i).is_some() {
            return Err("重复采样地址".into());
        }
    }

    Ok(())
}
/// Evaluate only the contact tree of one GX transition. Never execute an action.
pub fn evaluate_transition(il_text: &str, snapshot: &Value) -> Res<Value> {
    let snap = snapshot
        .as_object()
        .filter(|o| o.len() <= 256)
        .ok_or("最多 256 个采样值")?;
    let mut p = crate::parse_il(il_text)?;
    if p.is_empty()
        || p.len() > 512
        || p.iter().any(|i| {
            il::contact(&i.op).is_none() && !matches!(i.op.as_str(), "ANB" | "ORB" | "INV")
        })
    {
        return Err("转移包含空条件或未支持的逻辑".into());
    }
    // A temporary terminator lets the ladder parser finish this Boolean expression.
    p.push(Ins::new("OUT", vec!["M0".into()]));
    let rs = crate::build_logic(&p, true)?;
    let [rung] = rs.as_slice() else {
        return Err("转移条件未能还原为单个表达式".into());
    };
    let comments = BTreeMap::new();
    let mut eval = Eval {
        v: BTreeMap::new(),
        points: BTreeSet::new(),
        comments: &comments,
        visited: 0,
    };
    load_samples(&mut eval, &Value::Null, snap)?;
    let tree = eval.eval(Some(rung.node.as_ref().ok_or("缺少转移条件")?), 0)?;
    let missing: Vec<_> = eval
        .points
        .iter()
        .filter(|d| !eval.v.contains_key(*d))
        .collect();
    Ok(
        json!({"value":tree["value"],"evidence":tree,"unmet":unmet(&tree,true),"requiredDevices":eval.points,"missingDevices":missing}),
    )
}
