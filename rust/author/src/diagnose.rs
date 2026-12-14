use crate::{
    analysis::Sites,
    il::{self, Ins},
    logic::{Node, Rung},
    Res,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

fn point(s: &str) -> Res<(String, bool, i64, i64)> {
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
        "D" => 8000,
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
                let high = format!("D{}", idx + 1);
                point(&high)?;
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
    if !matches!(
        cpu.to_ascii_uppercase().as_str(),
        "FX3U" | "FX3UC" | "FX3U/FX3UC"
    ) {
        return Err("不动作诊断当前仅验证FX3U/FX3UC".into());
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
        let (k, _, lo, hi) = point(s)?;
        let direct = a["snapshot_types"].get(s).and_then(Value::as_str);
        let i = v.as_i64().ok_or("采样值无效")?;
        let i = match direct {
            Some("int32" | "uint32") if k.starts_with('D') => {
                let valid = if direct == Some("int32") {
                    i32::try_from(i).is_ok()
                } else {
                    u32::try_from(i).is_ok()
                };
                if !valid {
                    return Err("双字采样值超界".into());
                }
                let next = format!("D{}", k[1..].parse::<u32>().map_err(|_| "无效 D 地址")? + 1);
                point(&next)?;
                if eval.v.insert(next, (i >> 16) & 65535).is_some() {
                    return Err("双字快照地址重叠".into());
                }
                i & 65535
            }
            None if (lo..=hi).contains(&i) => i,
            Some("int16") if k.starts_with('D') && i16::try_from(i).is_ok() => i,
            Some("uint16") if k.starts_with('D') && u16::try_from(i).is_ok() => i,
            _ => return Err("采样类型或数值无效".into()),
        };
        if eval.v.insert(k, i).is_some() {
            return Err("重复采样地址".into());
        }
    }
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
                && il::action(&i.op).is_none()
                && !il::STRUCT.contains(&i.op.as_str())
                && !["MPS", "MRD", "MPP", "ANB", "ORB", "INV", "STL"].contains(&i.op.as_str())
        })
        .map(|i| &i.op)
        .collect();
    let grouped: Vec<_> = p
        .iter()
        .enumerate()
        .filter_map(|(index, ins)| {
            if il::contact(&ins.op).is_some() {
                return None;
            }
            let dst = ins.args.last()?.to_ascii_uppercase();
            let rest = dst.strip_prefix('K')?;
            let digits = rest.as_bytes().first()?.checked_sub(b'0')?;
            if !(1..=8).contains(&digits) || !rest[1..].starts_with(&target[..1]) {
                return None;
            }
            let radix = if target.starts_with('Y') { 8 } else { 10 };
            let target_no = u32::from_str_radix(&target[1..], radix).ok()?;
            let pos = u32::from_str_radix(&rest[2..], radix);
            if pos
                .is_ok_and(|start| target_no < start || target_no - start >= u32::from(digits) * 4)
            {
                return None;
            }
            Some(json!({"line":index+1,"instruction":ins.body()}))
        })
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
