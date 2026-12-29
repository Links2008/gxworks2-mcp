//! Static, bounded data and control dependencies across active blocks.
use super::*;
use gx_author::{canonical_device as canonical, fx};
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
struct Graph {
    sites: Vec<Value>,
    writers: BTreeMap<String, BTreeSet<usize>>,
    edges: Vec<(usize, String, String, &'static str)>,
    unresolved: Vec<Value>,
    resolutions: Vec<Value>,
}
impl Graph {
    fn link(&mut self, id: usize, src: &str, dst: &str, kind: &'static str) -> Result<()> {
        if self.edges.len() >= 200_000 {
            return Err("依赖边超过 200000 条，请缩小工程范围".into());
        }
        self.edges.push((id, src.into(), dst.into(), kind));
        Ok(())
    }
    fn resolve(&mut self, id: usize, key: &str, site: &Value, args: &Value) -> String {
        if site["indexed"] != true || key.starts_with('Z') {
            return key.into();
        }
        let raw = site["baseDevice"].as_str().unwrap_or_default();
        let Some((_, z)) = raw.rsplit_once('Z') else {
            return raw.into();
        };
        let reg = format!("Z{z}");
        let resolved = (|| {
            let delta = args["indices"][&reg].as_i64()?;
            // Keep bit groups, timers and counters symbolic; indexing units vary.
            let n = key
                .strip_prefix('D')?
                .parse::<i64>()
                .ok()?
                .checked_add(delta)?;
            (0..8000).contains(&n).then(|| format!("D{n}"))
        })();
        let note = json!({"location":self.sites[id],"operand":raw,"base":key,"register":reg,
            "assumed":args["indices"][&reg],"resolved":resolved,"access":site["kind"]});
        if let Some(name) = resolved {
            self.resolutions.push(note);
            name
        } else {
            self.unresolved.push(note);
            format!("{key}{reg}")
        }
    }

    fn resolved_words(&mut self, id: usize, key: &str, site: &Value, args: &Value) -> Vec<String> {
        let head = self.resolve(id, key, site, args);
        let mut names = vec![head];
        // An operand near D7999 is clipped in the static index. A negative
        // Z value can bring the entire span back into the ordinary bank.
        if let (Some(width), Some(omitted), Some(start)) = (
            site["indexedWordCount"].as_u64(),
            site["omittedWordsAtZero"].as_u64(),
            dword(&names[0]),
        ) {
            if start as u64 + width > 8000 {
                self.unresolved.push(
                    json!({"location":self.sites[id],"code":"indexed_span_out_of_range",
                    "operand":site["baseDevice"],"start":names[0],"words":width}),
                );
            } else {
                for offset in width - omitted..width {
                    let name = format!("D{}", start as u64 + offset);
                    self.resolutions.push(
                        json!({"location":self.sites[id],"operand":site["baseDevice"],
                        "base":key,"wordOffset":offset,"resolved":name,"access":site["kind"]}),
                    );
                    names.push(name);
                }
            }
        }
        names
    }
}
fn dword(s: &str) -> Option<i32> {
    s.strip_prefix('D')?.parse().ok()
}
fn literal(s: &str) -> Option<u32> {
    if let Some(h) = s.strip_prefix('H') {
        u32::from_str_radix(h, 16).ok()
    } else {
        s.strip_prefix('K')?.parse().ok()
    }
}
// Preserve the full expression for OR, grouped inversion and edge contacts.
// Negation describes the individual test, not the value required for the whole rung.
fn polarity(n: &gx_author::LogicNode, inverted: bool, out: &mut Vec<Value>) {
    use gx_author::LogicNode::*;
    match n {
        Leaf(c) => out.push(
            json!({"test":c.device,"negated":c.negated^inverted,"edge":c.edge,"bits":c.bits}),
        ),
        Inv(child) => polarity(child, !inverted, out),
        Join(_, sub) => {
            for child in sub {
                polarity(child, inverted, out)
            }
        }
    }
}
fn assemble(scan: &Scan, index: &index::Index, args: &Value) -> Result<Graph> {
    let mut g = Graph::default();
    for p in &index.programs {
        let b = &scan.blocks[p.block];
        let part = &b.parts[p.part];
        if part.partial {
            g.unresolved
                .push(json!({"block":b.entry.name,"section":part.section,"code":"partial"}));
            continue;
        }
        let rows = p.sites_by_instruction();
        let mut logic = BTreeMap::new();
        if let Ok(rungs) = &p.logic {
            for r in rungs {
                if let Some(node) = &r.node {
                    logic.insert(r.steps.1, node);
                }
            }
        } else if !part.section.starts_with("transition:") {
            g.unresolved.push(
                json!({"block":b.entry.name,"section":part.section,"code":"condition_unavailable"}),
            );
        }
        let binding = |num: &Value| {
            b.graph
                .iter()
                .find(|x| x["number"] == *num && x["number"].is_number())
                .and_then(|x| x["state"].as_str())
        };
        let mut active = BTreeSet::new();
        let mut prior = BTreeSet::new();
        let mut transitions = vec![];
        if b.topology == Some(true) {
            let section = part.section.split('/').next().unwrap_or_default();
            for node in &b.graph {
                if section == format!("action:{}", node["action"]) {
                    if let Some(state) = node["state"].as_str() {
                        active.insert(state);
                    }
                }
                if section == format!("transition:{}", node["transition"]) {
                    if let (Some(from), Some(to)) =
                        (binding(&node["source"]), binding(&node["target"]))
                    {
                        transitions.push((from, to));
                    }
                }
            }
        }
        for (i, ins) in p.instructions.iter().enumerate() {
            let op = fx::base(&ins.op);
            let a = &ins.args;
            let fx3 = scan.project.cpu.starts_with("FX3U");
            let serial = fx3 && matches!(op, "RS" | "RS2") && a.len() >= 4;
            let module = matches!(op, "TO" | "DTO" | "FROM" | "DFROM") && a.len() == 4;
            let adp = fx3 && op == "ADPRW" && a.len() == 5;
            let inverter = fx3 && matches!(op, "IVWR" | "IVRD") && a.len() == 4;
            if rows[i].is_empty() && !(serial || module || adp || inverter) {
                continue;
            }
            let id = g.sites.len();
            g.sites.push(json!({"block":b.entry.name,"blockId":b.entry.id,"section":part.section,"line":p.lines[i],"instruction":ins.body()}));
            let mut tx = None;
            let mut rx = None;
            if module {
                let endpoint = format!("@{op}:module={}:buffer={}", a[0], a[1]);
                if op.ends_with("TO") {
                    tx = Some(endpoint)
                } else {
                    rx = Some(endpoint)
                }
            } else if serial {
                let ch = a.get(4).map_or("K1", String::as_str);
                if literal(&a[1]) != Some(0) {
                    tx = Some(format!("@{op}:channel={ch}:tx"));
                }
                if literal(&a[3]) != Some(0) {
                    rx = Some(format!("@{op}:channel={ch}:rx"));
                }
            } else if adp || inverter {
                let endpoint = if adp {
                    format!("@ADPRW:station={}:function={}:address={}", a[0], a[1], a[2])
                } else {
                    format!("@{op}:station={}:parameter={}:channel={}", a[0], a[1], a[3])
                };
                match if adp {
                    literal(&a[1])
                } else if op == "IVRD" {
                    Some(3)
                } else {
                    Some(6)
                } {
                    Some(1..=4) => rx = Some(endpoint),
                    Some(5 | 6 | 15 | 16) => tx = Some(endpoint),
                    _ => g.unresolved.push(
                        json!({"location":g.sites[id],"code":"unsupported_or_dynamic_function"}),
                    ),
                }
            }
            let mut reads = BTreeSet::new();
            let mut writes = BTreeSet::new();
            for &(key, site) in &rows[i] {
                if (adp || serial || inverter) && !site["bufferScope"].is_string() {
                    continue;
                }
                if !gx_author::reference_direction_known(&ins.op)
                    && !site["bufferScope"].is_string()
                {
                    continue;
                }
                let access = site["kind"].as_str().unwrap_or("");
                for dev in g.resolved_words(id, key, site, args) {
                    if access.contains('R') {
                        let kind = if key.starts_with('Z') && site["indexed"] == true {
                            "index"
                        } else {
                            "data"
                        };
                        reads.insert((dev.clone(), kind));
                    }
                    if access.contains('W') {
                        writes.insert(dev);
                    }
                }
            }
            if module || serial || adp || inverter {
                g.sites[id]["external"] = json!({"send":tx,"receive":rx,"headOnly":serial});
                if tx.is_some() && reads.is_empty() {
                    let source = if serial {
                        &a[0]
                    } else if adp {
                        &a[4]
                    } else {
                        &a[2]
                    };
                    if let Some(key) = canonical(source) {
                        reads.insert((key, "data"));
                    } else if literal(source).is_some() {
                        reads.insert((source.clone(), "literal"));
                    }
                    if !inverter && !module {
                        g.unresolved
                            .push(json!({"location":g.sites[id],"code":"send_range_unverified"}));
                    }
                }
                if rx.is_some() && writes.is_empty() {
                    let target = if adp { &a[4] } else { &a[2] };
                    if let Some(key) = canonical(target) {
                        writes.insert(key);
                    }
                    if !inverter {
                        g.unresolved.push(
                            json!({"location":g.sites[id],"code":"receive_range_unverified"}),
                        );
                    }
                }
            }
            if !transitions.is_empty() {
                g.sites[id]["transitionIL"] = json!(part.text);
                g.sites[id]["negated"] = json!(matches!(op, "LDI" | "ANI" | "ORI"));
            }
            for &(from, to) in &transitions {
                for (key, _) in &reads {
                    g.link(id, key, to, "transition_condition")?;
                }
                if prior.insert((from, to)) {
                    g.link(id, from, to, "previous_step")?;
                }
            }
            if writes.is_empty() && tx.is_none() {
                continue;
            }
            for state in &active {
                reads.insert((state.to_string(), "active_step"));
            }
            if let Some(node) = logic.get(&i) {
                let mut tests = vec![];
                polarity(node, false, &mut tests);
                g.sites[id]["condition"] = json!(node.display(false));
                g.sites[id]["contacts"] = json!(tests);
                let mut contacts = vec![];
                gx_author::logic_contacts(node, &mut contacts);
                for &(key, site) in contacts.iter().flat_map(|c| &rows[c.instruction]) {
                    let kind = if site["indexed"] == true && key.starts_with('Z') {
                        "index"
                    } else {
                        "condition"
                    };
                    for name in g.resolved_words(id, key, site, args) {
                        reads.insert((name, kind));
                    }
                }
            }
            if let Some(endpoint) = tx {
                for (src, kind) in &reads {
                    g.link(
                        id,
                        src,
                        &endpoint,
                        if *kind == "data" || *kind == "literal" {
                            "external_send"
                        } else {
                            kind
                        },
                    )?;
                }
                // RS/RS2 TX data do not define the RX data.
                if serial {
                    reads.retain(|(_, k)| matches!(*k, "condition" | "active_step"));
                }
            }
            let mut paired = false;
            if matches!(op, "BMOV" | "DMOV") && ins.args.len() >= 2 {
                if let Some((a, b)) = dword(&ins.args[0])
                    .zip(dword(&ins.args[1]))
                    .filter(|&(a, b)| a < 100000 && b < 100000)
                {
                    paired = true;
                    let count = writes.len() as i32;
                    for j in 0..count {
                        let dst = format!("D{}", b + j);
                        let src = format!("D{}", a + j);
                        if writes.contains(&dst) && reads.contains(&(src.clone(), "data")) {
                            g.link(id, &src, &dst, "data")?;
                        }
                    }
                }
            }
            if paired {
                reads.retain(|(_, k)| *k != "data");
            }
            for dst in &writes {
                g.writers.entry(dst.clone()).or_default().insert(id);
                if let Some(endpoint) = &rx {
                    g.link(id, endpoint, dst, "external_receive")?;
                } else if matches!(op, "MOV" | "DMOV" | "FMOV" | "DFMOV")
                    && ins.args.first().is_some_and(|s| {
                        s.starts_with(['K', 'H']) && fx::extended(s).ok().flatten().is_none()
                    })
                {
                    g.link(id, &ins.args[0], dst, "literal")?;
                } else if reads.is_empty() && !paired {
                    g.link(id, "@instruction", dst, "write")?;
                }
                for (src, kind) in &reads {
                    g.link(id, src, dst, kind)?;
                }
            }
        }
    }
    Ok(g)
}
pub(super) fn run(scan: &mut Scan, args: &Value) -> Result<Value> {
    let device = canonical(required(args, "device")?.trim()).ok_or("无效起点地址")?;
    let upstream = match optional_str(args, "direction")?.unwrap_or("upstream") {
        "upstream" => true,
        "downstream" => false,
        _ => return Err("direction 无效".into()),
    };
    if let Some(indices) = args.get("indices") {
        for (k, v) in indices.as_object().ok_or("indices 需要对象")? {
            if !matches!(k.as_bytes(), [b'Z', b'0'..=b'7'])
                || !v.as_i64().is_some_and(|x| (-32768..=32767).contains(&x))
            {
                return Err("indices 需要 Z0..Z7 有符号 16 位整数".into());
            }
        }
    }
    let depth = crate::index(args, "depth", 6)?;
    let limit = crate::index(args, "limit", 120)?;
    if !(1..=20).contains(&depth) || !(1..=500).contains(&limit) {
        return Err("depth 1..20, limit 1..500".into());
    }
    let index = index::Index::new(scan)?;
    let g = assemble(scan, &index, args)?;
    let mut adjacency: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for (id, src, dst, kind) in &g.edges {
        let (here, next) = if upstream { (src, dst) } else { (dst, src) };
        adjacency.entry(next).or_default().push((*id, here, *kind));
    }
    let mut out = index.summary(scan);
    let mut queue = VecDeque::from([(vec![device.clone()], BTreeSet::new())]);
    let mut seen = BTreeSet::from([device.clone()]);
    let mut edges = vec![];
    let mut cut = false;
    'walk: while let Some((path, blocks)) = queue.pop_front() {
        let key = path.last().unwrap();
        let Some(next) = adjacency.get(key.as_str()) else {
            continue;
        };
        if path.len() > depth {
            cut = true;
            continue;
        }
        for &(id, other, kind) in next {
            if edges.len() >= limit {
                cut = true;
                break 'walk;
            }
            let (from, to) = if upstream { (other, key) } else { (key, other) };
            let mut branch = path.clone();
            branch.push(other.clone());
            let mut spans = blocks.clone();
            spans.insert(g.sites[id]["blockId"].to_string());
            edges.push(json!({"from":from,"to":to,"kind":kind,"location":g.sites[id],"path":branch,
                "crossBlock":spans.len()>1,"cycle":path.contains(other),"comment":index.comments.get(other)}));
            if seen.insert(other.clone()) {
                queue.push_back((branch, spans));
            }
        }
    }
    let mut multiple = vec![];
    let mut writer_cut = false;
    let mut budget = limit;
    for key in &seen {
        let Some(ids) = g.writers.get(key) else {
            continue;
        };
        if ids.len() < 2 {
            continue;
        }
        if budget == 0 {
            writer_cut = true;
            break;
        }
        let sites: Vec<_> = ids.iter().take(budget).map(|&i| &g.sites[i]).collect();
        budget -= sites.len();
        writer_cut |= sites.len() < ids.len();
        multiple.push(
            json!({"device":key,"writerCount":ids.len(),"sites":sites,"orderVerified":false}),
        );
    }
    cut |= writer_cut;
    out["multipleWriters"] = json!(multiple);
    out["writersTruncated"] = json!(writer_cut);
    out["coverage"]["hasFlowGaps"] =
        json!(cut || !g.unresolved.is_empty() || out["coverage"]["hasIndexGaps"] == true);
    out["device"] = json!(device);
    out["direction"] = json!(if upstream { "upstream" } else { "downstream" });
    out["edges"] = json!(edges);
    out["truncated"] = json!(cut);
    out["unresolvedCount"] = json!(g.unresolved.len());
    out["unresolved"] = json!(&g.unresolved[..g.unresolved.len().min(limit)]);
    out["resolutionCount"] = json!(g.resolutions.len());
    out["indexAssumptions"] = json!(&g.resolutions[..g.resolutions.len().min(limit)]);
    out["physicalPlc"] = false.into();
    out["runtimeVerified"] = false.into();
    out["limitations"]=json!(["多处写入仅列候选，条件可能互斥。通信端点表示程序意图，不证明实际收发。","静态候选关系，不判断扫描顺序、写入是否发生或地址空闲。路径按查询方向展开，同一节点只继续展开首次路径。",
        "仅在已验证拓扑中关联步状态。Z 变址按用户给定值假设解析普通 D 区。未知方向、动态长度、串口缓冲区及 ST 可能遗漏依赖。"]);
    Ok(out)
}
