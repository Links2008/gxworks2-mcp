use crate::{
    il::{self, Ins},
    Res,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
fn state(value: &Value) -> Res<String> {
    let s = value
        .as_str()
        .ok_or("步骤必须是 S 软元件")?
        .trim()
        .to_uppercase();
    let n = s
        .strip_prefix('S')
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| *n < 4096 && !(900..=999).contains(n))
        .ok_or("步骤范围为 S0..S4095，保留报警状态除外")?;
    Ok(format!("S{n}"))
}
pub fn compile(spec: &Value, cpu: &str) -> Res<Vec<Ins>> {
    if !cpu.to_uppercase().starts_with("FX3U") {
        return Err("结构化 SFC 目前支持 FX3U".into());
    }
    let steps = spec["steps"]
        .as_array()
        .filter(|s| !s.is_empty())
        .ok_or("SFC 需要非空 steps 数组")?;
    let names = steps
        .iter()
        .map(|s| state(&s["state"]))
        .collect::<Res<Vec<_>>>()?;
    let defined: HashSet<&String> = names.iter().collect();
    if defined.len() != names.len() {
        return Err("SFC 步骤不允许重复".into());
    }
    let initial = spec
        .get("initial")
        .map(state)
        .transpose()?
        .unwrap_or_else(|| names[0].clone());
    if !defined.contains(&initial) || initial.len() != 2 {
        return Err("初始步骤必须已定义且位于 S0..S9".into());
    }
    let mut out = vec![
        Ins::new("LD", vec!["M8002".into()]),
        Ins::new("SET", vec![initial]),
    ];
    let add_rungs = |o: &mut Vec<Ins>, r: &Value, key: &str| -> Res<()> {
        if let Some(v) = r.get(key) {
            let mut compiled = il::compile(v.as_array().ok_or("expected rung array")?)?;
            compiled.pop();
            o.extend(compiled)
        }
        Ok(())
    };
    add_rungs(&mut out, spec, "preamble")?;
    for (s, n) in steps.iter().zip(names.iter()) {
        out.push(Ins::new("STL", vec![n.clone()]));
        add_rungs(&mut out, s, "actions")?;
        if let Some(trans) = s.get("transitions") {
            for tr in trans.as_array().ok_or("expected transition array")? {
                let targets = if let Some(list) = tr["to"].as_array() {
                    list.iter().map(state).collect::<Res<Vec<_>>>()?
                } else {
                    vec![state(&tr["to"])?]
                };
                if targets.is_empty()
                    || targets.iter().collect::<HashSet<_>>().len() != targets.len()
                    || targets.iter().any(|t| !defined.contains(t))
                {
                    return Err("转移目标必须非空、不重复且已定义".into());
                }
                il::emit("LD", &tr["when"], &mut out, 0)?;
                if targets.len() > 1 {
                    out.push(Ins::new("MPS", vec![]))
                }
                for (i, t) in targets.iter().enumerate() {
                    if i > 0 {
                        out.push(Ins::new(
                            if i + 1 == targets.len() { "MPP" } else { "MRD" },
                            vec![],
                        ))
                    }
                    out.push(Ins::new("SET", vec![t.clone()]))
                }
            }
        }
    }
    out.extend([Ins::new("RET", vec![]), Ins::new("END", vec![])]);
    Ok(out)
}
fn bit(v: &Value, output: bool) -> Res<Value> {
    let s = v
        .as_str()
        .ok_or("expected bit device")?
        .trim()
        .to_ascii_uppercase();
    let (f, n) = s.split_at_checked(1).ok_or("invalid bit address")?;
    if n.len() > 5 || n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return Err("invalid bit address".into());
    }
    match f {
        "M" => {
            let n = n.parse::<usize>().unwrap();
            if n > 7679 {
                return Err("M address outside preview range".into());
            }
            Ok(json!(format!("M{n}")))
        }
        "X" | "Y" if !output || f == "Y" => {
            let n = usize::from_str_radix(n, 8).map_err(|_| "invalid octal address")?;
            if n > 0o377 {
                return Err("I/O address outside preview range".into());
            }
            Ok(json!(format!("{f}{n:03o}")))
        }
        _ => Err("invalid preview device".into()),
    }
}
fn condition(node: &Value, depth: usize, count: &mut usize) -> Res<Value> {
    *count += 1;
    if depth > 16 || *count > 512 {
        return Err("condition exceeds depth/node limit".into());
    }
    if node.is_string() {
        return bit(node, false);
    }
    let obj = node
        .as_object()
        .filter(|o| o.len() == 1)
        .ok_or("expected one-key condition")?;
    let (k, v) = obj.iter().next().unwrap();
    if k == "not" {
        return Ok(json!({"not":bit(v,false)?}));
    }
    if k != "and" && k != "or" {
        return Err("invalid preview condition".into());
    }
    let args = v
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("empty condition")?
        .iter()
        .map(|v| condition(v, depth + 1, count))
        .collect::<Res<Vec<_>>>()?;
    Ok(json!({(k):args}))
}
fn cond_il(v: &Value) -> Res<Vec<String>> {
    let mut p = vec![];
    il::emit("LD", &condition(v, 0, &mut 0)?, &mut p, 0)?;
    Ok(p.iter().map(Ins::body).collect())
}
fn object(v: &Value, required: &[&str], optional: &[&str]) -> Res<()> {
    let obj = v.as_object().ok_or("expected object")?;
    if required.iter().any(|s| !obj.contains_key(*s))
        || obj
            .keys()
            .any(|k| !required.contains(&k.as_str()) && !optional.contains(&k.as_str()))
    {
        return Err("invalid preview object fields".into());
    }
    Ok(())
}
fn identifier(v: &Value) -> Res<String> {
    let s = v
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .ok_or("invalid step id")?;
    if !(s.as_bytes()[0].is_ascii_alphabetic() || s.starts_with('_'))
        || !s
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    {
        return Err("invalid step id".into());
    }
    Ok(s.into())
}
pub fn preview(t: &Value) -> Res<Value> {
    object(t, &["cpu", "initial", "startup", "reset", "steps"], &[])?;
    if t["cpu"] != "FX3U" || t["startup"] != "restart_initial" {
        return Err("only FX3U restart_initial previews are supported".into());
    }
    object(&t["reset"], &["when", "mode"], &[])?;
    if t["reset"]["mode"] != "all_off_then_initial" {
        return Err("invalid reset mode".into());
    }
    let reset = cond_il(&t["reset"]["when"])?;
    let initial = identifier(&t["initial"])?;
    let values = t["steps"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 128)
        .ok_or("steps must contain 1..128 items")?;
    let mut graph = HashMap::new();
    let mut states = HashSet::new();
    let mut owners = HashSet::new();
    let mut steps = vec![];
    for raw in values {
        object(raw, &["id", "state", "actions"], &["transition"])?;
        let id = identifier(&raw["id"])?;
        let s = state(&raw["state"])?;
        if raw["state"]
            .as_str()
            .is_none_or(|v| !v.starts_with('S') || v.len() > 5)
        {
            return Err("invalid state".into());
        }
        let n = s[1..].parse::<usize>().unwrap();
        if !states.insert(n)
            || if id == initial {
                n > 9
            } else {
                !(20..=499).contains(&n)
            }
        {
            return Err("invalid or duplicate state".into());
        }
        let mut outputs = vec![];
        for act in raw["actions"]
            .as_array()
            .filter(|a| a.len() <= 128)
            .ok_or("invalid OUT actions")?
        {
            let b = bit(act, true)?;
            if !owners.insert(b.as_str().unwrap().to_string()) {
                return Err("duplicate output owner".into());
            }
            outputs.push(b)
        }
        let mut trans = Value::Null;
        let mut target = None;
        if let Some(tr) = raw.get("transition") {
            object(tr, &["when", "to"], &[])?;
            let to = identifier(&tr["to"])?;
            if to == id {
                return Err("self-transition is unsupported".into());
            }
            trans = json!({"to":to,"conditionPreview":cond_il(&tr["when"])?});
            target = Some(to)
        }
        if graph.insert(id.clone(), target).is_some() {
            return Err("duplicate step id".into());
        }
        steps.push(json!({"id":id,"state":s,"outActions":outputs,"transition":trans}));
    }
    let mut reached = HashSet::new();
    let mut current = initial.as_str();
    while reached.insert(current) {
        match graph
            .get(current)
            .ok_or("transition or initial target does not exist")?
        {
            Some(next) => current = next,
            None => break,
        }
    }
    if reached.len() != steps.len() {
        return Err("unreachable steps".into());
    }
    Ok(
        json!({"valid":true,"runnable":false,"mode":"structure_preview","cpu":"FX3U","initial":initial,"requestedStartup":t["startup"],"requestedReset":{"mode":t["reset"]["mode"],"conditionPreview":reset},"steps":steps,"blockingReasons":["STL scan ordering, same-scan cascades and old-state OFF cleanup are not verified by this preview.","Startup/reset intent is recorded, not compiled; output interlocks and reset timing require engineering review.","No runnable IL, CSV, native graphical SFC, simulator validation or PLC safety guarantee is provided."],"source":{"url":"https://dl.mitsubishielectric.com/dl/fa/document/manual/plc_fx/jy997d16601/jy997d16601r.pdf","manual":"JY997D16601R","sections":["35.1.4","35.2.2","35.2.4","35.2.5"],"printedPages":[762,786,789,791]}}),
    )
}
