use crate::{
    il::{self, Ins},
    logic::{self, Rung},
    usage, validate, Res, Workspace,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
pub type Sites = BTreeMap<String, Vec<Value>>;
fn role(p: &[Ins], device: &str) -> (&'static str, usize) {
    let p = il::scan_program(p);
    let fx = p.iter().any(|x| x.op == "STL");
    let mut state: Vec<&str> = vec![];
    let mut writers = vec![];
    for (_, x, follows_stl) in il::scan_steps(p) {
        match x.op.as_str() {
            "STL" => {
                if !follows_stl {
                    state.clear();
                }
                if state.len() < 8 {
                    state.extend(x.args.first().map(String::as_str));
                }
            }
            "END" | "FEND" | "RET" => state.clear(),
            _ => {}
        }
        if x.coil()
            && x.args
                .first()
                .and_then(|s| validate::canonical(s))
                .as_deref()
                == Some(device)
        {
            writers.push((x.op.as_str(), state.clone()));
        }
    }
    let ops: HashSet<_> = writers.iter().map(|x| x.0).collect();
    let n = writers.len();
    let gated = |drivers: &Vec<(&str, Vec<&str>)>| {
        let mut seen = HashSet::new();
        fx && drivers
            .iter()
            .all(|x| !x.1.is_empty() && x.1.iter().all(|s| seen.insert(*s)))
    };
    let ordering = if fx
        && device
            .strip_prefix('S')
            .is_some_and(|s| s.bytes().all(|c| c.is_ascii_digit()))
        && ops.iter().all(|x| matches!(*x, "OUT" | "SET" | "RST"))
    {
        "state_control"
    } else if ops.iter().all(|x| matches!(*x, "SET" | "RST")) {
        "latch"
    } else if (device.starts_with("TN") || device.starts_with("CN"))
        && ops.iter().all(|x| matches!(*x, "OUT" | "RST"))
    {
        let outs: Vec<_> = writers.iter().filter(|x| x.0 == "OUT").cloned().collect();
        if ops.contains("RST") && (outs.len() <= 1 || gated(&outs)) {
            "timer_counter_reset"
        } else {
            "multiple_writes"
        }
    } else if ops.len() == 1 && ops.contains("OUT") && gated(&writers) {
        "stl_state_output"
    } else if n > 1 {
        "multiple_writes"
    } else {
        "single_write"
    };
    (ordering, n)
}
pub fn lint(name: &str, p: &[Ins], sites: &Sites) -> Value {
    let mut multi = BTreeMap::new();
    let mut write_only = vec![];
    let mut semantics = BTreeMap::new();
    for (d, all) in sites {
        let writers = all
            .iter()
            .filter(|s| s["kind"].as_str().unwrap().contains('W'))
            .count();
        let reads = all
            .iter()
            .any(|s| s["kind"].as_str().unwrap().contains('R'));
        if writers > 0 && !reads {
            write_only.push(d)
        }
        if writers > 1 {
            let (k, n) = role(p, d);
            if n > 1 {
                semantics.insert(d, k);
            }
            if !d.starts_with(['D', 'W', 'R', 'Z']) && (k == "multiple_writes" || writers != n) {
                multi.insert(d, writers);
            }
        }
    }
    json!({"project":name,"multiWriterCoils":multi,"writeOnlyDevices":write_only,"writeSemantics":semantics})
}
pub fn trace(name: &str, p: &[Ins], rs: &[Rung], sites: &Sites, args: &Value) -> Res<Value> {
    let target = validate::canonical(crate::text(args, "device", "")?).ok_or("invalid device")?;
    let max = args
        .get("max_depth")
        .map(|v| v.as_i64().ok_or("invalid depth"))
        .transpose()?
        .unwrap_or(4);
    let indexed: BTreeMap<_, _> = rs.iter().map(|r| (r.steps.1, r)).collect();
    struct Search<'a> {
        p: &'a [Ins],
        rs: BTreeMap<usize, &'a Rung>,
        sites: &'a Sites,
        max: i64,
        n: usize,
    }
    impl Search<'_> {
        fn expand(&mut self, dev: &str, depth: i64, stack: &mut BTreeSet<String>) -> Res<Value> {
            self.n += 1;
            if self.n > 8192 || depth > 128 {
                return Err("trace exceeds bounded result size".into());
            }
            let writers: Vec<_> = self
                .sites
                .get(dev)
                .into_iter()
                .flatten()
                .filter(|s| s["kind"].as_str().unwrap().contains('W'))
                .filter_map(|s| self.rs.get(&(s["rung"].as_u64()? as usize)).copied())
                .collect();
            let mut node = json!({"device":dev,"writes":[]});
            if writers.is_empty() {
                node["boundary"] = if validate::address(dev).is_some_and(|(f, _, _)| {
                    matches!(f.as_str(), "X" | "TS" | "TC" | "SM" | "TN" | "CN")
                }) {
                    "external input / no program writer (X/T/C/SM family or HMI/PLC-wired)"
                } else {
                    "never written by this program"
                }
                .into();
                return Ok(node);
            }
            if writers.len() > 1 {
                let (k, _) = role(self.p, dev);
                node["multiWriter"] =
                    if k == "multiple_writes" && writers.iter().all(|r| r.ins.op == "OUT") {
                        format!("{} coils (last OUT wins each scan)", writers.len())
                    } else {
                        "多处写入，需结合置复位及 STL 状态核对执行关系".into()
                    }
                    .into()
            }
            let cycle = !stack.insert(dev.to_owned());
            for r in writers {
                let mut item = json!({"rung":r.ins.step.unwrap_or(r.steps.0),"mnemonic":r.ins.op,"operands":r.ins.args,"logic":r.node.as_ref().map(|n|n.display(false)).unwrap_or("(always)".into())});
                if let Some(n) = &r.ins.note {
                    item["comment"] = n.clone().into()
                }
                if cycle || depth >= self.max {
                    item["stopped"] = format!("cycle or max depth {}", self.max).into()
                } else {
                    let mut children = BTreeMap::new();
                    if let Some(n) = &r.node {
                        let mut leaves = vec![];
                        logic::leaves(n, &mut leaves);
                        for c in leaves {
                            if let Some(key) = validate::canonical(&c.device) {
                                let family = validate::address(&c.device).unwrap().0;
                                if matches!(family.as_str(), "X" | "SM" | "TS" | "TC" | "CS" | "CC")
                                {
                                    children.insert(key, Value::from("boundary"));
                                } else if !children.contains_key(&key) {
                                    let sub = self.expand(&key, depth + 1, stack)?;
                                    children.insert(key, sub);
                                }
                            }
                        }
                    }
                    if !children.is_empty() {
                        item["expands"] = json!(children)
                    }
                }
                node["writes"].as_array_mut().unwrap().push(item)
            }
            if !cycle {
                stack.remove(dev);
            }
            Ok(node)
        }
    }
    let mut search = Search {
        p,
        rs: indexed,
        sites,
        max,
        n: 0,
    };
    let mut tree = search.expand(&target, 0, &mut BTreeSet::new())?;
    tree["program"] = name.into();
    tree["target"] = target.into();
    Ok(tree)
}
#[derive(Default)]
struct Model {
    read: BTreeMap<usize, BTreeSet<String>>,
    write: BTreeMap<usize, BTreeSet<String>>,
    sig: BTreeMap<String, Vec<String>>,
    details: BTreeMap<String, Vec<Value>>,
    graph: BTreeMap<String, BTreeSet<String>>,
    unsupported: BTreeSet<String>,
    unresolved: BTreeSet<String>,
    indexed: BTreeSet<String>,
}
fn model(p: &[Ins], cpu: &str) -> Res<Model> {
    let mut m = Model::default();
    if crate::has_unreachable_code(p) {
        m.unsupported.insert("CODE_AFTER_END".into());
    }
    let p = crate::scan_program(p);
    for (d, entries) in usage(p, false, cpu)? {
        for s in entries {
            let i = s["rung"].as_u64().unwrap() as usize;
            let k = s["kind"].as_str().unwrap();
            if k.contains('R') {
                m.read.entry(i).or_default().insert(d.clone());
            }
            if k.contains('W') {
                m.write.entry(i).or_default().insert(d.clone());
            }
        }
    }
    for x in p {
        let base = crate::fx::base(&x.op);
        if il::contact(&x.op).is_none()
            && !x.coil()
            && !crate::fx::sequential(&x.op)
            && il::action(base).is_none()
            && ![
                "ANB", "ORB", "MPS", "MRD", "MPP", "INV", "STL", "RET", "END", "FEND", "NOP",
                "NOPLF",
            ]
            .contains(&x.op.as_str())
        {
            m.unsupported.insert(x.op.clone());
        }
        if (base == "ZRST"
            && (x.args.len() != 2 || crate::fx::range(&x.args[0], &x.args[1]).is_none()))
            || (matches!(
                base,
                "BMOV" | "FMOV" | "DFMOV" | "FROM" | "TO" | "DFROM" | "DTO"
            ) && crate::fx::block_count(x).is_none())
        {
            m.unresolved.insert(x.body());
        }
        for a in &x.args {
            if (a.starts_with('K') && a[1..].parse::<i64>().is_ok())
                || (a.starts_with('H') && u64::from_str_radix(&a[1..], 16).is_ok())
            {
                continue;
            }
            if let Ok(Some(operand)) = crate::fx::extended(a) {
                if operand.index.is_some() {
                    m.indexed.insert(a.clone());
                }
                continue;
            }
            if validate::address(a).is_none() {
                m.unresolved.insert(a.clone());
            }
        }
    }
    for r in logic::build(p, true)? {
        let i = r.steps.1;
        if let Some(dest) = m.write.get(&i) {
            let mut dep = m.read.get(&i).cloned().unwrap_or_default();
            let mut leaves = vec![];
            if let Some(n) = &r.node {
                logic::leaves(n, &mut leaves);
            }
            let expr = r
                .node
                .as_ref()
                .map(|n| n.display(false))
                .unwrap_or("None".into());
            for c in &leaves {
                if let Some(reads) = m.read.get(&c.instruction) {
                    dep.extend(reads.iter().cloned())
                } else if let Some(k) = validate::canonical(&c.device) {
                    dep.insert(k);
                }
            }
            let sig = json!([
                r.ins.body(),
                expr,
                dep,
                leaves.iter().map(|c| c.bits).collect::<Vec<_>>()
            ])
            .to_string();
            for dev in dest {
                m.sig.entry(dev.clone()).or_default().push(sig.clone());
                m.details
                    .entry(dev.clone())
                    .or_default()
                    .push(json!({"line":i+1,"instruction":r.ins.body(),"logic":expr}));
            }
            for src in dep {
                m.graph.entry(src).or_default().extend(dest.iter().cloned());
            }
        }
    }
    Ok(m)
}
pub fn impact(ws: &Workspace, a: &Value) -> Res<Value> {
    let before = crate::text(a, "before_name", "")?;
    let after = crate::text(a, "after_name", "")?;
    let limit = a
        .get("limit")
        .map(|x| x.as_u64().ok_or("invalid limit"))
        .transpose()?
        .unwrap_or(50) as usize;
    if !(1..=200).contains(&limit) {
        return Err("limit must be 1..200".into());
    }
    let (first, last) = if before.to_ascii_lowercase() <= after.to_ascii_lowercase() {
        (before, after)
    } else {
        (after, before)
    };
    let _a = ws.read_lock(first)?;
    let _b = if first.eq_ignore_ascii_case(last) {
        None
    } else {
        ws.read_lock(last)?
    };
    let (a_cpu, p) = ws.program(before)?;
    let (b_cpu, q) = ws.program(after)?;
    if crate::native_ladder_group(&a_cpu).is_none()
        || crate::native_ladder_group(&a_cpu) != crate::native_ladder_group(&b_cpu)
    {
        return Err("改动影响报告需要同一工程类型的受支持的 FX/Q 梯形图".into());
    }
    if p.len().max(q.len()) > 8192 {
        return Err("每版程序最多8192条指令".into());
    }
    let (old, new) = (model(&p, &a_cpu)?, model(&q, &b_cpu)?);
    let (old_notes, new_notes) = (ws.comments(before)?, ws.comments(after)?);
    let mut comment_count = 0;
    let mut comment_changes = vec![];
    for device in old_notes
        .keys()
        .chain(new_notes.keys())
        .collect::<BTreeSet<_>>()
    {
        let (from, to) = (old_notes.get(device), new_notes.get(device));
        if from != to {
            comment_count += 1;
            if comment_changes.len() < limit {
                comment_changes.push(json!({"device":device, "before":from, "after":to}));
            }
        }
    }
    let d = crate::diff(&p, &q);
    let all: BTreeSet<_> = old.sig.keys().chain(new.sig.keys()).cloned().collect();
    let mut seeds: BTreeSet<_> = all
        .iter()
        .filter(|k| old.sig.get(*k) != new.sig.get(*k))
        .cloned()
        .collect();
    let mut references = BTreeSet::new();
    let mut changes = vec![];
    for row in d["changes"].as_array().unwrap() {
        for (key, m) in [("beforeRange", &old), ("afterRange", &new)] {
            for i in row[key][0].as_u64().unwrap() as usize..row[key][1].as_u64().unwrap() as usize
            {
                seeds.extend(m.write.get(&i).into_iter().flatten().cloned());
                references.extend(
                    m.read
                        .get(&i)
                        .into_iter()
                        .flatten()
                        .chain(m.write.get(&i).into_iter().flatten())
                        .cloned(),
                );
            }
        }
        if changes.len() < limit {
            let mut c = row.clone();
            let removed = c["removed"].as_array_mut().unwrap();
            let n = removed.len();
            removed.truncate(limit);
            let added = c["added"].as_array_mut().unwrap();
            let max = n.max(added.len());
            added.truncate(limit);
            c["linesTruncated"] = (max > limit).into();
            changes.push(c)
        }
    }
    let mut graph = old.graph;
    for (k, v) in new.graph {
        graph.entry(k).or_default().extend(v)
    }
    if all.iter().chain(graph.keys()).collect::<HashSet<_>>().len() > 4096 {
        return Err("已知依赖超过4096个地址".into());
    }
    let unsupported: BTreeSet<_> = old.unsupported.union(&new.unsupported).collect();
    let unresolved: BTreeSet<_> = old.unresolved.union(&new.unresolved).collect();
    let complete = unsupported.is_empty() && unresolved.is_empty();
    let mut reasons: BTreeMap<_, _> = seeds
        .iter()
        .map(|k| (k.clone(), json!({"kind":"changed_writer"})))
        .collect();
    if !complete && !changes.is_empty() {
        for k in &all {
            reasons
                .entry(k.clone())
                .or_insert(json!({"kind":"conservative_context"}));
        }
    }
    // Step numbers are local to a chart. Follow both versions so removed
    // branches and newly reachable actions both contribute retest candidates.
    let chart = |name: &str| ws.snapshots.get(name).and_then(|s| s.chart.as_ref());
    for (current, other) in [(chart(before), chart(after)), (chart(after), chart(before))] {
        let Some(chart) = current else { continue };
        let Some(edges) = chart["transitions"].as_array() else {
            continue;
        };
        let mut reachable = BTreeSet::new();
        let mut links: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        for edge in edges {
            let Some(from) = edge["source"].as_u64() else {
                continue;
            };
            let to = edge["target"].as_u64();
            if let Some(id) = to {
                links.entry(from).or_default().push(id);
            }
            if !other
                .and_then(|v| v["transitions"].as_array())
                .is_some_and(|v| v.contains(edge))
            {
                reachable.insert(from);
                reachable.extend(to);
            }
        }
        let mut next: VecDeque<_> = reachable.iter().copied().collect();
        while let Some(id) = next.pop_front() {
            for &to in links.get(&id).into_iter().flatten() {
                if reachable.insert(to) {
                    next.push_back(to);
                }
            }
        }
        for step in chart["steps"].as_array().into_iter().flatten() {
            if !step["number"]
                .as_u64()
                .is_some_and(|n| reachable.contains(&n))
            {
                continue;
            }
            let Some(state) = step["state"].as_str() else {
                continue;
            };
            reasons
                .entry(state.to_owned())
                .or_insert(json!({"kind":"transition_reachability"}));
            let action = il::parse(step["il"].as_str().unwrap_or(""))?;
            for (device, sites) in usage(&action, false, "FX3U")? {
                if sites
                    .iter()
                    .any(|s| s["kind"].as_str().is_some_and(|s| s.contains('W')))
                {
                    graph.entry(state.to_owned()).or_default().insert(device);
                }
            }
        }
    }
    let mut queue: VecDeque<_> = reasons.keys().cloned().collect();
    while let Some(k) = queue.pop_front() {
        for dest in graph.get(&k).into_iter().flatten() {
            if !reasons.contains_key(dest) {
                reasons.insert(dest.clone(), json!({"kind":"depends_on","from":k}));
                queue.push_back(dest.clone())
            }
        }
    }
    let affected: Vec<_> = reasons.keys().cloned().collect();
    let mut categories = BTreeMap::new();
    for (field, families) in [
        ("affectedOutputs", vec!["Y"]),
        ("affectedSteps", vec!["S"]),
        ("affectedTimers", vec!["TN", "T"]),
        ("affectedCounters", vec!["CN", "C"]),
        ("affectedRegisters", vec!["D", "R", "W", "ZR"]),
    ] {
        categories.insert(
            field,
            affected
                .iter()
                .filter(|d| {
                    validate::address(d).is_some_and(|(f, _, _)| families.contains(&f.as_str()))
                })
                .cloned()
                .collect::<Vec<_>>(),
        );
    }
    let regs: BTreeSet<_> = categories["affectedRegisters"]
        .iter()
        .chain(references.iter().filter(|d| {
            validate::address(d)
                .is_some_and(|(f, _, _)| matches!(f.as_str(), "D" | "R" | "W" | "ZR"))
        }))
        .cloned()
        .collect();
    let mut rec = vec![];
    for (field, kind, checks) in [
        (
            "affectedOutputs",
            "outputs",
            ["动作触发与禁止条件", "停止、故障、复位后的状态按工艺核对"],
        ),
        (
            "affectedSteps",
            "sequence",
            ["正常转移与分支", "异常中断、返回与恢复"],
        ),
        (
            "affectedTimers",
            "timing",
            ["到时前后的输出", "暂停、保持与复位行为按工艺核对"],
        ),
        (
            "affectedCounters",
            "counting",
            ["逐次按下与松开确认", "计数到值及复位"],
        ),
        (
            "affectedRegisters",
            "data",
            ["位宽、符号及连续字占用", "数据结果与外部映射核对"],
        ),
    ] {
        let devices = if kind == "data" {
            regs.iter().cloned().collect()
        } else {
            categories[field].clone()
        };
        if !devices.is_empty() {
            rec.push(json!({"kind":kind,"devices":devices,"checks":checks,"status":"recommended"}))
        }
    }
    let oh = format!("{:x}", Sha256::digest(il::render(&p)));
    let nh = format!("{:x}", Sha256::digest(il::render(&q)));
    let details:Vec<_>=affected.iter().take(limit).map(|k|{let a=old.details.get(k).map(Vec::as_slice).unwrap_or(&[]);let b=new.details.get(k).map(Vec::as_slice).unwrap_or(&[]);json!({"device":k,"before":a[..a.len().min(limit)],"after":b[..b.len().min(limit)],"writersTruncated":a.len().max(b.len())>limit})}).collect();
    let mut v = json!(categories);
    let src = json!({"ok":true,"readOnly":true,"physicalPlc":false,"before":before,"after":after,"codeChanged":!changes.is_empty(),"commentsOnly":changes.is_empty()&&oh!=nh,"beforeSha256":oh,"afterSha256":nh,"changedWrites":seeds,"changedReferences":references,"registersToReview":regs,"affectedDevices":affected,"reasons":reasons.into_iter().take(limit).collect::<BTreeMap<_,_>>(),"details":details,"detailsTruncated":affected.len()>limit,"changes":changes,"changesTruncated":d["changes"].as_array().unwrap().len()>limit,"analysisComplete":complete,"unsupportedInstructions":unsupported,"unresolvedReferences":unresolved,"retestRecommendations":rec,"runtimeVerified":false,"externalMappingsVerified":false,"limitations":["仅分析所选程序内已知静态依赖，结果为影响候选而非语义等价证明。","未加载的HMI、通讯映射、其他程序及硬件配置须另行核对。","复测建议尚未执行，不代表可下载或运行安全。"]});
    v.as_object_mut()
        .unwrap()
        .extend(src.as_object().unwrap().clone());
    v["deviceCommentChangeCount"] = json!(comment_count);
    v["deviceCommentChangesTruncated"] = json!(comment_count > comment_changes.len());
    v["deviceCommentChanges"] = json!(comment_changes);
    v["beforeCommentsSha256"] = json!(crate::handover::digest(
        &serde_json::to_vec(&old_notes).unwrap()
    ));
    v["afterCommentsSha256"] = json!(crate::handover::digest(
        &serde_json::to_vec(&new_notes).unwrap()
    ));
    if comment_count > 0 && v["codeChanged"] == false {
        v["commentsOnly"] = true.into();
    }
    let indexed = old.indexed.union(&new.indexed).collect::<Vec<_>>();
    if !indexed.is_empty() {
        v["indexedReferences"] = json!(indexed);
        v["indexScope"] = json!("列出变址基址和索引寄存器。实际数据地址依赖运行时索引值。");
        if affected.iter().chain(references.iter()).any(|key| {
            indexed.iter().any(|a| {
                crate::fx::extended(a)
                    .ok()
                    .flatten()
                    .is_some_and(|x| key.starts_with(x.prefix) || key.starts_with('Z'))
            })
        }) {
            v["analysisComplete"] = json!(false);
        }
    }
    v["beforeProject"] = before.into();
    v["afterProject"] = after.into();
    v["cpuTypes"] = json!({"before":a_cpu,"after":b_cpu});
    if chart(before).is_some() || chart(after).is_some() {
        let links = |name: &str| chart(name).map(|v| &v["transitions"]);
        let changed = links(before) != links(after);
        v["transitionChanges"] =
            json!({"changed":changed,"before":links(before),"after":links(after)});
        v["codeChanged"] = json!(changed || v["codeChanged"] == true);
        if changed {
            v["commentsOnly"] = json!(false);
        }
        v["analysisComplete"] = json!(false);
        v["analysisScope"] = json!("已选 SFC 块的动作与转移差异，跨步时序需仿真核对");
    }
    let before_id = crate::handover::remember(ws, before, &a_cpu, &oh, "impact", "before", &v);
    let after_id = crate::handover::remember(ws, after, &b_cpu, &nh, "impact", "after", &v);
    v["archiveEvidenceIds"] = json!({"before":before_id,"after":after_id});
    if before_id.is_none() || after_id.is_none() {
        v["archiveWarning"] = json!("部分影响分析记录未归档");
    }
    Ok(v)
}
