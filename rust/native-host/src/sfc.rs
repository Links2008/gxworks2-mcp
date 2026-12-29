//! Two-block native SFC creation using only verified FX patterns.
use crate::{arg, new_target, project, publish, runtime, token, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use gx_author::{logic_instructions, rung_instructions, Instruction};
use gxw_reader::{
    project::Project,
    sfc::{
        block_with_encoding as read_graph, body_il, body_il_encoded, retarget_jump_encoded,
        source_encoded, RetargetedJump, SfcSource,
    },
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::Path,
    time::Instant,
};

const SCAN: &str = "BWwCFwUEmAAEBWwCHQUEmQAEBWICAAUEmAAEBWwBCgU=";
const SFC_POUS: [&str; 2] = ["Block.Program.pou", "Block1.Program.pou"];
const TEMPLATE_BLOCKS: [&str; 3] = [SFC_POUS[0], SFC_POUS[1], "MAIN.res"];

pub(crate) fn inspect_template(p: &mut Project) -> (Value, Result<BTreeMap<String, SfcSource>>) {
    let active: Vec<_> = p
        .entries
        .iter()
        .filter(|entry| !entry.scrap && matches!(entry.kind(), "pou" | "program"))
        .cloned()
        .collect();
    let names: BTreeSet<_> = active.iter().map(|entry| entry.name.as_str()).collect();
    let required = BTreeSet::from(TEMPLATE_BLOCKS);
    let missing: Vec<_> = required.difference(&names).copied().collect();
    let extra: Vec<_> = names.difference(&required).copied().collect();
    let distinct_ids = active
        .iter()
        .map(|entry| &entry.id)
        .collect::<BTreeSet<_>>()
        .len();
    let sources = (|| {
        if p.cpu != "FX3U/FX3UC" {
            return Err("原生 SFC 模板需要 FX3U/FX3UC CPU".into());
        }
        if !missing.is_empty() || !extra.is_empty() {
            return Err("模板程序块和已验证的双块 FX3U/FX3UC 形状不匹配".into());
        }
        if active.len() != names.len() || active.len() != distinct_ids {
            return Err("原生 SFC 模板含重复的程序名或数据流".into());
        }
        let permits = project::editable(p)?;
        let mut sources = BTreeMap::new();
        for entry in active.iter().filter(|entry| entry.kind() == "pou") {
            if !permits.contains(&entry.id) {
                return Err(format!("{} 的原生访问权限受限", entry.name));
            }
            let parsed = source_encoded(&p.payload(entry)?, &p.encoding)
                .map_err(|error| format!("{} 读取失败：{error}", entry.name))?;
            if entry.name == "Block1.Program.pou" && STANDARD.encode(&parsed.graph) != SCAN {
                return Err("Block1.Program.pou 的连续扫描块图形不匹配".into());
            }
            sources.insert(entry.name.clone(), parsed);
        }
        Ok(sources)
    })();
    let mut report = json!({"cpu":p.cpu,"ready":sources.is_ok(),"requiredBlocks":TEMPLATE_BLOCKS,
        "presentBlocks":names,"missingBlocks":missing,"extraBlocks":extra});
    if let Err(error) = &sources {
        report["error"] = json!(error);
    }
    (report, sources)
}

// Native registration and task order must both agree. Never use this path for spec rebuilds.
fn inspect_existing(p: &mut Project) -> Result<BTreeMap<String, SfcSource>> {
    let order = gxw_reader::sfc::task_order(p)?;
    if !(2..=6).contains(&order.len()) || p.cpu != "FX3U/FX3UC" {
        return Err("仅验证 FX3U/FX3UC 的 2 至 6 块 SFC".into());
    }
    let programs: Vec<_> = p
        .entries
        .iter()
        .filter(|e| !e.scrap && e.kind() == "program")
        .collect();
    if programs.len() != 1 || programs[0].name != "MAIN.res" {
        return Err("需要唯一 MAIN.res".into());
    }
    let mut ids = BTreeSet::new();
    if p.entries
        .iter()
        .filter(|e| !e.scrap)
        .any(|e| !ids.insert(e.id.as_str()))
    {
        return Err("原生登记 ID 重复".into());
    }
    let permits = project::editable(p)?;
    let mut sources = BTreeMap::new();
    let mut states = BTreeSet::new();
    let mut has_scan = false;
    for name in &order {
        let entry = p
            .entries
            .iter()
            .find(|e| !e.scrap && e.name == *name)
            .cloned()
            .ok_or("缺少任务登记")?;
        if !permits.contains(&entry.id) {
            return Err(format!("{name} 无编辑权限"));
        }
        let bytes = p.payload(&entry)?;
        let src = source_encoded(&bytes, &p.encoding).map_err(|e| format!("{name}: {e}"))?;
        if src.actions.values().any(|action| action.zooms.len() > 1) {
            return Err(format!("{name} 含多子段动作，原生编译暂未验证该结构"));
        }
        let chart = read_graph(&bytes, &p.encoding)?;
        if chart["topologyVerified"] != true || chart["sourceReadback"] == false {
            return Err(format!("{name} 源码或拓扑未核验"));
        }
        if chart["scanBlock"] == true {
            if has_scan || STANDARD.encode(&src.graph) != SCAN {
                return Err("需要唯一且已核验的连续扫描块".into());
            }
            has_scan = true;
        } else {
            for step in chart["steps"].as_array().ok_or("缺少步骤")? {
                let state = step["action"].as_u64().ok_or("步骤缺少状态号")?;
                if !states.insert(state) {
                    return Err(format!("跨块状态 S{state} 重复"));
                }
            }
        }
        sources.insert(name.clone(), src);
    }
    if !has_scan {
        return Err("缺少已核验的连续扫描块".into());
    }
    Ok(sources)
}

// Derive boundaries from each registered POU, never by searching for a byte sentinel
// within an operand. Offsets can move when an earlier action changes length.
pub(crate) fn compiled_blocks(p: &mut Project) -> Result<BTreeMap<String, Vec<u8>>> {
    compiled_blocks_traced(p, &mut None)
}
pub(crate) fn compiled_blocks_traced(
    p: &mut Project,
    location: &mut Option<String>,
) -> Result<BTreeMap<String, Vec<u8>>> {
    *location = Some("header".into());
    let order = gxw_reader::sfc::task_order(p)?;
    let entry = p
        .entries
        .iter()
        .find(|e| !e.scrap && e.name == "MAIN.res")
        .cloned()
        .ok_or("缺少 MAIN.res")?;
    let res = p.payload(&entry)?;
    let header = gxw_reader::tokens::payload_offset(&res)?;
    let len = gxw_reader::project::word(&res, header)?;
    let code = res
        .get(header + 4..)
        .and_then(|s| s.get(..len))
        .ok_or("MAIN.res 程序长度越界")?;
    let mut rest = code
        .strip_prefix(&[5, 108, 1, 0, 5])
        .ok_or("MAIN.res 的 SFC 程序头不匹配")?;
    let mut blocks = BTreeMap::new();
    for (index, name) in order.into_iter().enumerate() {
        *location = Some(format!("block:{}", index + 1));
        let src = p
            .entries
            .iter()
            .find(|e| !e.scrap && e.name == name)
            .cloned()
            .ok_or("缺少登记的 SFC 块")?;
        let mut expected = Vec::new();
        gxw_reader::sfc::append_fx_block(&mut expected, index, &p.payload(&src)?, &p.encoding)?;
        let length = gxw_reader::tokens::fx_compiled_prefix(&expected, rest)
            .ok_or_else(|| format!("MAIN.res 的第 {} 块与 {name} 源码不一致", index + 1))?;
        let (actual, next) = rest.split_at(length);
        blocks.insert(name, actual.to_vec());
        rest = next;
    }
    *location = Some("trailer".into());
    if rest != [5, 108, 1, 1, 5, 3, 0x34, 3] {
        return Err("MAIN.res 存在额外块或 SFC 结束标记不匹配".into());
    }
    *location = None;
    Ok(blocks)
}

pub(crate) fn edit_preflight(p: &mut Project) -> Value {
    let order = gxw_reader::sfc::task_order(p);
    let check = inspect_existing(p)
        .and_then(|sources| edit_blocks(p, &sources, None))
        .and_then(|_| compiled_blocks(p).map(|_| ()));
    json!({"ready":check.is_ok(),"error":check.err(),"taskOrder":order.as_ref().ok(),
           "orderVerified":order.is_ok(),"blockCount":order.as_ref().ok().map(Vec::len),
           "operations":["action_edit","transition_edit.when"],"rebuild":false})
}

fn fields(v: &Value, allowed: &[&str]) -> Result<()> {
    if v.as_object()
        .is_none_or(|o| o.keys().any(|k| !allowed.contains(&k.as_str())))
    {
        Err("SFC 对象包含未知字段".into())
    } else {
        Ok(())
    }
}
fn array<'a>(v: &'a Value, key: &str) -> Result<&'a [Value]> {
    match v.get(key) {
        Some(x) => x
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| format!("{key} 需要列表")),
        None => Ok(&[]),
    }
}
fn bound(value: &Value) -> Result<()> {
    let mut todo = vec![(value, 0usize)];
    let mut visited = 0;
    while let Some((v, d)) = todo.pop() {
        visited += 1;
        if visited > 32768 || d > 24 {
            return Err("SFC 规模超界".into());
        }
        if let Some(o) = v.as_object() {
            todo.extend(o.values().map(|v| (v, d + 1)));
        }
        if let Some(a) = v.as_array() {
            todo.extend(a.iter().map(|v| (v, d + 1)));
        }
    }
    Ok(())
}
fn state(v: &Value) -> Result<u16> {
    v.as_str()
        .and_then(|s| s.trim().strip_prefix(['s', 'S']))
        .and_then(|s| s.parse().ok())
        .filter(|&n| n < 4096 && !(900..=999).contains(&n))
        .ok_or_else(|| "S 状态编号无效".into())
}
fn rung_body(rungs: &[Value]) -> Result<(Vec<Instruction>, Vec<Value>)> {
    for r in rungs {
        fields(
            r,
            &[
                "out",
                "operands",
                "logic",
                "preset",
                "comment",
                "instruction",
            ],
        )?;
    }
    if rungs.is_empty() {
        return Ok((vec![], vec![]));
    }
    let mut v = rung_instructions(rungs)?;
    let validation = gx_author::validate_instructions(&v, "FX3U");
    if validation["ok"] != true {
        return Err(format!("动作回路校验失败 {validation}"));
    }
    if v.pop().is_none_or(|i| i.op != "END") {
        return Err("回路编译未返回结束符".into());
    }
    with_notes(v)
}

fn action_il(il: &str) -> Result<(Vec<Instruction>, Vec<Value>)> {
    if il.len() > 65536 {
        return Err("动作 IL 超过 64 KiB".into());
    }
    let mut body = gx_author::parse_il(il)?;
    if !body
        .last()
        .is_some_and(|i| i.coil() || gx_author::fx::sequential(&i.op))
        || body.iter().any(|i| {
            i.label.is_some()
                || !(i.coil()
                    || gx_author::fx::sequential(&i.op)
                    || gx_author::is_contact(&i.op)
                    || matches!(i.op.as_str(), "ANB" | "ORB" | "MPS" | "MRD" | "MPP" | "INV"))
        })
    {
        return Err("动作仅接受非空回路 IL，不含标签、END、STL 或程序控制指令".into());
    }
    body.push(Instruction::new("END", vec![]));
    let validation = gx_author::validate_instructions(&body, "FX3U");
    if validation["ok"] != true {
        return Err(format!("动作 IL 校验失败 {validation}"));
    }
    body.pop();
    with_notes(body)
}

fn with_notes(mut v: Vec<Instruction>) -> Result<(Vec<Instruction>, Vec<Value>)> {
    // GX Works2 rejects ladder comment tokens inside native SFC action bodies.
    let notes = v
        .iter_mut()
        .filter_map(|ins| {
            let comment = ins.note.take()?;
            Some(json!({"instruction":ins.body(),"comment":comment}))
        })
        .collect();
    Ok((v, notes))
}
struct Graph {
    states: Vec<u16>,
    edges: Vec<(usize, usize, usize)>,
    blocks: Vec<Value>,
    notes: BTreeMap<String, Vec<Value>>,
}
fn encode(p: &[Instruction]) -> Result<String> {
    Ok(STANDARD.encode(token::encode(p, "utf-8")?))
}
fn graph(spec: &Value) -> Result<Graph> {
    bound(spec)?;
    fields(spec, &["steps", "initial", "preamble", "reset"])?;
    let steps = array(spec, "steps")?;
    if !(1..=64).contains(&steps.len()) {
        return Err("原生 SFC 需要 1..64 步".into());
    }
    gx_author::compile_stl(spec, "FX3U")?;
    let states = steps
        .iter()
        .map(|s| state(&s["state"]))
        .collect::<Result<Vec<_>>>()?;
    if states.iter().copied().collect::<HashSet<_>>().len() != states.len()
        || states[0] > 9
        || spec
            .get("initial")
            .map(state)
            .transpose()?
            .is_some_and(|n| n != states[0])
    {
        return Err("步骤重复或初始步骤无效".into());
    }
    let mut points = vec![];
    let (mut x, mut y) = (0usize, 0usize);
    let (mut symbols, mut bodies) = (vec![], vec![]);
    let mut targets = vec![];
    let mut notes = BTreeMap::new();
    for (i, s) in steps.iter().enumerate() {
        fields(s, &["state", "actions", "transitions"])?;
        points.push((x, y));
        symbols.push(json!({"kind":"step","x":x,"y":y,"type":if i==0{26}else{4},"action":states[i],"number":i}));
        let (action, comments) = rung_body(array(s, "actions")?)?;
        if !comments.is_empty() {
            notes.insert(format!("S{}", states[i]), comments);
        }
        bodies.push(json!({"kind":"action","number":i,"body":encode(&action)?}));
        let edges = array(s, "transitions")?;
        if !(1..=2).contains(&edges.len()) {
            return Err("步骤需要一至两路转移".into());
        }
        let mut indices = vec![];
        for e in edges {
            fields(e, &["to", "when"])?;
            let dest = state(&e["to"])?;
            indices.push(
                states
                    .iter()
                    .position(|v| *v == dest)
                    .ok_or("目标步骤未定义")?,
            );
        }
        if i + 1 < steps.len() {
            let pos = indices
                .iter()
                .position(|n| *n == i + 1)
                .ok_or("步骤排列必须包含下一步")?;
            x += 2 * pos;
            y += if edges.len() == 2 { 6 } else { 3 };
        }
        targets.push(indices);
    }
    if x + 2 >= 10 || y + 6 >= 306 {
        return Err("图形超出验证画布".into());
    }
    let mut links = vec![];
    for (i, (x, y)) in points.into_iter().enumerate() {
        let two = targets[i].len() == 2;
        if two {
            symbols.push(json!({"kind":"branch","start":x,"end":x+2,"y":y+1}));
        }
        for (branch, &target) in targets[i].iter().enumerate() {
            let col = x + branch * 2;
            let number = links.len();
            symbols
                .push(json!({"kind":"transition","x":col,"y":y+if two{2}else{1},"number":number}));
            symbols.push(
                json!({"kind":"line","x":col,"start":y+if two{3}else{2},"end":y+if two{5}else{2}}),
            );
            if target != i + 1 {
                symbols.push(json!({"kind":"step","x":col,"y":y+if two{6}else{3},"type":15,"action":0,"number":states[target]}));
            }
            links.push((i, number, target));
            bodies.push(json!({"kind":"transition","number":number,"body":encode(&logic_instructions(&steps[i]["transitions"][branch]["when"])?)?}));
        }
    }
    let reset = spec
        .get("reset")
        .map(|v| json!({"or":["M8002",v]}))
        .unwrap_or_else(|| json!("M8002"));
    let reset = logic_instructions(&reset)?;
    let mut startup = vec![];
    for state in &states {
        startup.extend_from_slice(&reset);
        startup.push(Instruction::new("RST", vec![format!("S{state}")]));
    }
    startup.extend(reset);
    startup.push(Instruction::new("SET", vec![format!("S{}", states[0])]));
    let (preamble, comments) = rung_body(array(spec, "preamble")?)?;
    startup.extend(preamble);
    if !comments.is_empty() {
        notes.insert("preamble".into(), comments);
    }
    Ok(Graph {
        states: states.clone(),
        edges: links,
        notes,
        blocks: vec![
            json!({"name":"Block","symbols":symbols,"actionNumbers":states,"bodies":bodies}),
            json!({"name":"Block1","tokens":SCAN,"actionNumbers":[0],"bodies":[{"kind":"action","number":0,"body":encode(&startup)?},{"kind":"transition","number":0,"body":""}]}),
        ],
    })
}
fn integer(v: &Value, k: &str) -> Result<i32> {
    v[k].as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| format!("无效原生字段 {k}"))
}
fn verify_graph(expected: &Graph, cells: &Value) -> Result<()> {
    let mut grid = HashMap::new();
    let mut nodes = BTreeMap::new();
    for c in cells.as_array().ok_or("原生格点缺失")? {
        let xy = (integer(c, "x")?, integer(c, "y")?);
        if grid.insert(xy, c).is_some() {
            return Err("原生格点重叠".into());
        }
        if c["result"] == 1 && matches!(integer(c, "type")?, 4 | 10 | 20 | 26) {
            let n = usize::try_from(integer(c, "number")?).map_err(|_| "步骤号无效")?;
            if nodes.insert(n, xy).is_some()
                || expected.states.get(n).map(|s| *s as i32) != Some(integer(c, "substep")?)
            {
                return Err("状态软元件读回不一致".into());
            }
        }
    }
    if nodes.len() != expected.states.len() {
        return Err("步骤数量不一致".into());
    }
    let mut found = vec![];
    for (&n, &(x, y)) in &nodes {
        let mut seen = HashSet::new();
        let mut pending = vec![(x, y + 1, 2, None)];
        while let Some((x, y, entry, tr)) = pending.pop() {
            if !seen.insert((x, y, entry, tr)) {
                continue;
            }
            let c = grid.get(&(x, y)).ok_or("原生图形连接中断")?;
            let id = usize::try_from(integer(c, "number")?).map_err(|_| "步骤引用无效")?;
            match integer(c, "result")? {
                1 if entry == 2 && integer(c, "type")? == 15 => {
                    // A jump cell contains a global FX state number, not the local step index.
                    let to = expected
                        .states
                        .iter()
                        .position(|&state| usize::from(state) == id)
                        .ok_or("跳转状态不属于本块")?;
                    found.push((n, tr.ok_or("跳转缺少转移")?, to))
                }
                1 if entry == 2 && nodes.contains_key(&id) => {
                    found.push((n, tr.ok_or("连接缺少转移")?, id))
                }
                2 if entry == 2 && tr.is_none() => pending.push((x, y + 1, 2, Some(id))),
                3 => {
                    let ports = integer(c, "branch")?;
                    if !matches!(ports & 0xf0, 0 | 0x50) || ports & entry == 0 {
                        return Err("未知连接端口".into());
                    }
                    for (bit, dx, dy, opposite) in [(1, 0, 1, 2), (4, 1, 0, 8), (8, -1, 0, 4)] {
                        if ports & bit != 0 && bit != entry {
                            pending.push((x + dx, y + dy, opposite, tr));
                        }
                    }
                }
                _ => return Err("未知原生图形连接".into()),
            }
        }
    }
    found.sort();
    if found != expected.edges {
        return Err("读回的转移拓扑不一致".into());
    }
    Ok(())
}
fn byte_field(v: &Value) -> Result<Vec<u8>> {
    STANDARD
        .decode(v.as_str().ok_or("缺少 base64")?)
        .map_err(|e| e.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyKind {
    Action,
    Transition,
}
impl BodyKind {
    fn name(self) -> &'static str {
        match self {
            Self::Action => "action",
            Self::Transition => "transition",
        }
    }
}

struct BodyEdit {
    block: String,
    kind: BodyKind,
    number: usize,
    replacement: Option<String>,
    jump: Option<RetargetedJump>,
    notes: Vec<Value>,
}

fn body_source_preserved(original: &SfcSource, saved: &SfcSource, edit: &BodyEdit) -> bool {
    if original.header != saved.header
        || original.cache != saved.cache
        || original.tail != saved.tail
    {
        return false;
    }
    match edit.kind {
        BodyKind::Action => {
            original.transitions == saved.transitions
                && original.actions.len() == saved.actions.len()
                && original.actions.iter().all(|(id, before)| {
                    saved.actions.get(id).is_some_and(|after| {
                        if *id == edit.number {
                            before.name == after.name && before.zooms == after.zooms
                        } else {
                            before == after
                        }
                    })
                })
        }
        BodyKind::Transition => {
            original.actions == saved.actions
                && original.transitions.len() == saved.transitions.len()
                && original.transitions.iter().all(|(id, before)| {
                    saved.transitions.get(id).is_some_and(|after| {
                        if *id == edit.number {
                            before.name == after.name
                        } else {
                            before == after
                        }
                    })
                })
        }
    }
}

fn only_conversion_flag(before: &[u8], after: &[u8], encoding: &str) -> bool {
    let Ok(source) = source_encoded(before, encoding) else {
        return false;
    };
    let end = source.header.len();
    end >= 4
        && end <= before.len()
        && before.len() == after.len()
        && before[..end - 4] == after[..end - 4]
        && before[end - 4..end] == [0; 4]
        && after[end - 4..end] == [1, 0, 0, 0]
        && before[end..] == after[end..]
}
fn select_body(
    sources: &BTreeMap<String, SfcSource>,
    a: &Value,
    kind: BodyKind,
    encoding: &str,
) -> Result<BodyEdit> {
    if sources.len() > 2 && a.get("to").is_some() {
        return Err("多块跳转改接尚未核验".into());
    }
    let number_field = match kind {
        BodyKind::Action => "action_number",
        BodyKind::Transition => "transition_number",
    };
    bound(a)?;
    let block = arg(a, "block")?;
    let selected = sources
        .get(block)
        .ok_or("block 须为模板中的完整 SFC .Program.pou 名称")?;
    let number = a[number_field]
        .as_u64()
        .filter(|n| *n <= u16::MAX as u64)
        .ok_or_else(|| format!("{number_field} 须为有效编号"))? as usize;
    let (replacement, notes, jump) = match kind {
        BodyKind::Action => {
            fields(a, &["block", number_field, "rungs", "il"])?;
            let (instructions, notes) = action_replacement(selected, block, number, a)?;
            (Some(encode(&instructions)?), notes, None)
        }
        BodyKind::Transition => {
            fields(a, &["block", number_field, "when", "to"])?;
            if !selected.transitions.contains_key(&number) {
                return Err(format!("{block} 中不存在转移 {number}"));
            }
            let replacement = a
                .get("when")
                .map(|when| encode(&logic_instructions(when)?))
                .transpose()?;
            let jump = a
                .get("to")
                .map(|to| {
                    retarget_jump_encoded(selected, number, usize::from(state(to)?), encoding)
                })
                .transpose()?;
            if replacement.is_none() && jump.is_none() {
                return Err("transition_edit 需要 when 或 to".into());
            }
            (replacement, vec![], jump)
        }
    };
    Ok(BodyEdit {
        block: block.into(),
        kind,
        number,
        replacement,
        jump,
        notes,
    })
}

fn action_replacement(
    selected: &SfcSource,
    block: &str,
    number: usize,
    edit: &Value,
) -> Result<(Vec<Instruction>, Vec<Value>)> {
    let target = selected
        .actions
        .get(&number)
        .ok_or_else(|| format!("{block} 中不存在动作 {number}"))?;
    let [zoom] = target.zooms.as_slice() else {
        return Err(format!("{block} 中的动作 {number} 须有一个已登记的子对象"));
    };
    if selected
        .actions
        .iter()
        .any(|(id, action)| *id != number && action.zooms.contains(zoom))
    {
        return Err(format!("{block} 中的动作 {number} 与其他动作共用子对象"));
    }
    match (edit.get("rungs"), edit.get("il")) {
        (Some(rungs), None) => rung_body(rungs.as_array().ok_or("action_edit.rungs 须为列表")?),
        (None, Some(Value::String(il))) => action_il(il),
        _ => Err("action_edit 须且只能提供 rungs 或 il 之一".into()),
    }
}

fn edit_blocks(
    p: &mut Project,
    sources: &BTreeMap<String, SfcSource>,
    edit: Option<&BodyEdit>,
) -> Result<Vec<Value>> {
    let order = gxw_reader::sfc::task_order(p)?;
    let mut plans = Vec::with_capacity(order.len());
    for name in order.iter().map(String::as_str) {
        let src = sources.get(name).ok_or("缺少原生模板块")?;
        let entry = p
            .entries
            .iter()
            .find(|e| !e.scrap && e.name == name)
            .cloned()
            .ok_or("缺少原生模板注册")?;
        let chart = read_graph(&p.payload(&entry)?, &p.encoding)?;
        if chart["topologyVerified"] != true || chart["sourceReadback"] == false {
            return Err(format!("{name} 的拓扑或动作尚未完整核验"));
        }
        if edit.is_some_and(|e| name == e.block && e.kind == BodyKind::Transition)
            && chart["scanBlock"] == true
        {
            return Err(format!("{name} 是连续扫描块，没有可编辑的 SFC 转移条件"));
        }
        let selected = edit.filter(|e| name == e.block);
        let replacing = selected.and_then(|e| e.replacement.as_ref());
        let graph = selected
            .and_then(|e| e.jump.as_ref())
            .map_or(src.graph.as_slice(), |jump| &jump.graph);
        let mut numbers = Vec::new();
        let mut bodies = Vec::new();
        for (index, step) in chart["steps"]
            .as_array()
            .ok_or("缺少 SFC 步骤")?
            .iter()
            .enumerate()
        {
            if step["number"] != index {
                return Err(format!("{name} 的步骤编号不连续"));
            }
            let id = step["action"].as_u64().ok_or("缺少动作编号")? as usize;
            let action = src.actions.get(&id).ok_or("原生动作绑定缺失")?;
            numbers.push(id);
            let body = replacing
                .filter(|_| selected.is_some_and(|e| e.kind == BodyKind::Action && id == e.number))
                .cloned()
                .unwrap_or_else(|| STANDARD.encode(&action.body));
            bodies.push(json!({"kind":"action","number":index,"body":body}));
        }
        if numbers.len() != src.actions.len() {
            return Err(format!("{name} 的动作绑定并非一一对应"));
        }
        for (id, transition) in &src.transitions {
            let body = replacing
                .filter(|_| {
                    selected.is_some_and(|e| e.kind == BodyKind::Transition && *id == e.number)
                })
                .cloned()
                .unwrap_or_else(|| STANDARD.encode(&transition.body));
            bodies.push(json!({"kind":"transition","number":id,"body":body}));
        }
        plans.push(
            json!({"name":name.trim_end_matches(".Program.pou"),"tokens":STANDARD.encode(graph),
            "actionNumbers":numbers,"bodies":bodies}),
        );
    }
    Ok(plans)
}

fn diagram_label(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut label: String = text.chars().take(96).collect();
    if text.chars().count() > 96 {
        label.push('…');
    }
    label
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('|', "&#124;")
}

pub(crate) fn preview(args: &Value) -> Result<Value> {
    if !args["table"].is_null() {
        return Err("请在原生 spec 和旧版 table 中选择一种输入".into());
    }
    let layout = graph(&args["spec"])?;
    let block = &layout.blocks[0];
    let mut diagram = String::from("flowchart TD\n");
    let mut steps = Vec::with_capacity(layout.states.len());
    for (index, state) in layout.states.iter().enumerate() {
        let point = &block["symbols"][index];
        let il = body_il(&byte_field(&block["bodies"][index]["body"])?)?;
        let state_id = format!("S{state}");
        let notes = layout
            .notes
            .get(&state_id)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut label = state_id.clone();
        if index == 0 {
            label.push_str(" · 初始");
        }
        if let Some(note) = notes.first().and_then(|n| n["comment"].as_str()) {
            label.push_str(" · ");
            label.push_str(note);
        }
        diagram.push_str(&format!("  {state_id}[\"{}\"]\n", diagram_label(&label)));
        steps.push(json!({"state":state_id,"initial":index==0,
            "column":point["x"],"row":point["y"],"actionIl":il,"actionNotes":notes,"transitions":[]}));
    }
    let n = layout.states.len();
    for &(from, number, to) in &layout.edges {
        let condition = body_il(&byte_field(&block["bodies"][n + number]["body"])?)?;
        let transitions = steps[from]["transitions"].as_array_mut().unwrap();
        let priority = transitions.len() + 1;
        let source = layout.states[from];
        let target = layout.states[to];
        let label = diagram_label(&condition);
        diagram.push_str(&format!(
            "  S{source} -->|\"{priority} · {label}\"| S{target}\n"
        ));
        transitions.push(json!({"to":format!("S{target}"),"priority":priority,
            "conditionIl":condition,"jump":to!=from+1}));
    }
    Ok(
        json!({"ok":true,"valid":true,"specValid":true,"mode":"native_sfc_preview","cpu":"FX3U/FX3UC",
        "templateChecked":false,"templateReady":null,"missingBlocks":null,"nativeProcessCount":0,
        "initial":format!("S{}",layout.states[0]),"summary":{"steps":n,"transitions":layout.edges.len()},
        "diagram":diagram,"steps":steps,"preambleNotes":layout.notes.get("preamble").map(Vec::as_slice).unwrap_or_default(),
        "requiresCompile":true,"runnable":false}),
    )
}

fn allowed_stream(name: &str, old: &[u8], new: &[u8], editor: bool) -> bool {
    (editor && project::editor_metadata(name, old, new))
        || matches!(
            name,
            "MAIN.res"
                | "Param.lup"
                | "DeviceAssignment.dat"
                | "ESCompiler.stg"
                | "CallTree.dat"
                | "ProgramAnalysis.dat"
                | "DebugInformation.dat"
                | "SystemLabel.sld"
        )
}

// A fixed self-test has no permission to change any action, transition or registration.
pub(crate) fn verify_editor_fixture(input: &Path, saved: &Path) -> Result<Vec<String>> {
    let open = |path: &Path| Project::open(path.to_str().ok_or("工程路径无效")?);
    let mut a = open(input)?;
    let mut b = open(saved)?;
    if a.cpu != b.cpu
        || program_registrations(&a) != program_registrations(&b)
        || gxw_reader::sfc::task_order(&mut a)? != gxw_reader::sfc::task_order(&mut b)?
    {
        return Err("原生保存改变了 CPU、程序登记或任务顺序".into());
    }
    let old = project::streams(&mut a.inner)?;
    let new = project::streams(&mut b.inner)?;
    if old.keys().ne(new.keys()) {
        return Err("SFC 工程流清单变化".into());
    }
    let mut changed = Vec::new();
    for (id, bytes) in &old {
        if bytes == &new[id] {
            continue;
        }
        let name = a
            .entries
            .iter()
            .find(|e| &e.id == id)
            .map(|e| e.name.as_str())
            .unwrap_or(id);
        if !(allowed_stream(name, bytes, &new[id], true)
            || name.ends_with(".Program.pou") && only_conversion_flag(bytes, &new[id], &b.encoding))
        {
            return Err(format!("未知数据流改变 {name}"));
        }
        changed.push(name.to_owned());
    }
    compiled_blocks(&mut b)?;
    Ok(changed)
}
fn program_registrations(project: &Project) -> Vec<(&str, &str, &str)> {
    let mut rows: Vec<_> = project
        .entries
        .iter()
        .filter(|e| !e.scrap && matches!(e.kind(), "pou" | "program"))
        .map(|e| (e.name.as_str(), e.id.as_str(), e.folder.as_str()))
        .collect();
    rows.sort_unstable();
    rows
}

fn edit_request(a: &Value) -> Result<Option<(BodyKind, &Value)>> {
    match (
        a["spec"].is_null(),
        a["action_edit"].is_null(),
        a["transition_edit"].is_null(),
    ) {
        (false, true, true) => Ok(None),
        (true, false, true) => Ok(Some((BodyKind::Action, &a["action_edit"]))),
        (true, true, false) => Ok(Some((BodyKind::Transition, &a["transition_edit"]))),
        _ => Err("请只提供 spec、action_edit 或 transition_edit 中的一项".into()),
    }
}

pub(crate) fn preview_id(a: &Value, source: &str) -> String {
    let runtime = crate::installation_report(a["installation_root"].as_str().unwrap_or(""));
    let root = runtime["root"].as_str().map(|name| {
        let path = Path::new(name);
        path.canonicalize()
            .unwrap_or_else(|_| path.to_owned())
            .to_string_lossy()
            .to_lowercase()
    });
    // editorFingerprint includes the four component hashes and language resources.
    // Use the normalized installation identity rather than display paths from the report.
    let mut input = json!({"protocol":"sfc-edit-5","source":source,"action":a["action_edit"],"transition":a["transition_edit"],
        "root":root,"profile":runtime["matchedProfile"],
        "backend":runtime["compileBackend"],"editorFingerprint":runtime["editorFingerprint"]});
    input.sort_all_objects();
    gxw_reader::project::sha(input.to_string().as_bytes())
}

pub(crate) fn preview_write(a: &Value) -> Result<Value> {
    let Some((kind, edit)) = edit_request(a)? else {
        let mut result = preview(a)?;
        let path = arg(a, "template_path")?;
        if path.is_empty() && a.get("template_path").is_none() && a.get("source_sha256").is_none() {
            result["nextStep"] = json!("仅核对了 spec。请提供 template_path 预检原生双块模板。");
            return Ok(result);
        }
        let mut project = match Project::open(path) {
            Ok(p) => p,
            Err(error) => {
                result["ok"] = false.into();
                result["valid"] = false.into();
                result["templateReady"] = false.into();
                result["code"] = json!("template_unavailable");
                result["error"] = json!(error);
                result["nextStep"] = json!("请提供可读的 FX3U/FX3UC 双块 SFC 工程并重新预览。");
                return Ok(result);
            }
        };
        let stale = a
            .get("source_sha256")
            .is_some_and(|s| *s != project.fingerprint);
        let (report, checked) = inspect_template(&mut project);
        let ready = checked.is_ok() && !stale;
        result["templateSha256"] = json!(project.fingerprint);
        result["templateChecked"] = true.into();
        result["templateReady"] = ready.into();
        result["missingBlocks"] = report["missingBlocks"].clone();
        result["template"] = report;
        result["ok"] = ready.into();
        result["valid"] = ready.into();
        if !ready {
            result["code"] = json!(if stale {
                "stale_source"
            } else {
                "template_mismatch"
            });
            result["error"] = if stale {
                json!("模板已变化，请重新读取和预览")
            } else {
                result["template"]["error"].clone()
            };
            result["nextStep"] = json!("请核对模板版本、CPU 和双块结构，然后重新预览。");
        } else {
            result["nextStep"] =
                json!("另存时可将 templateSha256 传入 source_sha256。仍需原生编译和重新打开验证。");
        }
        return Ok(result);
    };
    let mut project = Project::open(arg(a, "template_path")?)?;
    if a.get("source_sha256")
        .is_some_and(|s| *s != project.fingerprint)
    {
        return Ok(json!({"ok":false,"valid":false,"code":"stale_source",
            "error":"原工程已变化，请重新读取和预览","nativeProcessCount":0}));
    }
    let sources = inspect_existing(&mut project)?;
    compiled_blocks(&mut project)?;
    let target = select_body(&sources, edit, kind, &project.encoding)?;
    let plans = edit_blocks(&mut project, &sources, Some(&target))?;
    let original = &sources[&target.block];
    let before = match target.kind {
        BodyKind::Action => &original.actions[&target.number].body,
        BodyKind::Transition => &original.transitions[&target.number].body,
    };
    let before = body_il_encoded(before, &project.encoding)?;
    let after = match target.replacement.as_ref() {
        Some(replacement) => body_il_encoded(&byte_field(&json!(replacement))?, &project.encoding)?,
        None => before.clone(),
    };
    let mut result = json!({"ok":true,"valid":true,"dryRun":true,"nativeProcessCount":0,
        "sourceSha256":project.fingerprint,"blockCount":plans.len(),"taskOrder":gxw_reader::sfc::task_order(&mut project)?,"editedBlock":target.block,"kind":kind.name(),
        "number":target.number,"beforeIl":before,"afterIl":after,"reviewNotes":target.notes});
    if let Some(jump) = target.jump {
        result["transitionTargetBefore"] = json!(format!("S{}", jump.previous_state));
        result["transitionTargetAfter"] = json!(format!("S{}", jump.new_state));
    }
    Ok(result)
}

mod editor_stage;

pub fn write(a: &Value, failure_report: &mut Value) -> Result<Value> {
    let edit = edit_request(a)?;
    let start = Instant::now();
    let target = new_target(arg(a, "path")?)?;
    let template = Path::new(arg(a, "template_path")?);
    let original = fs::read(template).map_err(|e| e.to_string())?;
    if let Some(expected) = a.get("source_sha256") {
        if expected.as_str() != Some(gxw_reader::project::sha(&original).as_str()) {
            return Err("原工程在预览后已变化，请重新预览".into());
        }
    }
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let dir = tmp.path();
    let candidate = dir.join("input.gxw");
    fs::write(&candidate, &original).map_err(|e| e.to_string())?;
    let mut project = Project::open(candidate.to_str().ok_or("路径无效")?)?;
    let (template_report, sources) = if edit.is_some() {
        let report = edit_preflight(&mut project);
        (report, inspect_existing(&mut project))
    } else {
        inspect_template(&mut project)
    };
    *failure_report = json!({"stage":"template-preflight","template":template_report});
    let sources = sources?;
    failure_report["stage"] = "layout".into();
    let (mut blocks, layout, edited_body) = if let Some((kind, edit)) = edit {
        let selection = select_body(&sources, edit, kind, &project.encoding)?;
        if sources.len() > 2 {
            let expected = preview_id(a, &project.fingerprint);
            if a["source_sha256"] != project.fingerprint || a["preview_id"] != expected {
                return Err("多块另存需要与本机环境、源文件及计划一致的预览凭证".into());
            }
        }
        let plans = edit_blocks(&mut project, &sources, Some(&selection))?;
        (plans, None, Some(selection))
    } else {
        let mut layout = graph(&a["spec"])?;
        (std::mem::take(&mut layout.blocks), Some(layout), None)
    };
    for block in &mut blocks {
        let full = format!("{}.Program.pou", block["name"].as_str().unwrap());
        if edited_body
            .as_ref()
            .is_some_and(|edit| edit.block != full || edit.jump.is_none())
        {
            continue;
        }
        let src = sources.get(&full).ok_or("模板缺少目标 SFC 源码")?;
        let mut graph_template = Vec::new();
        for w in [
            16 + src.graph.len() + src.cache.len(),
            0,
            0,
            4 + src.graph.len(),
        ] {
            graph_template.extend_from_slice(&(w as u32).to_le_bytes());
        }
        graph_template.extend_from_slice(&src.graph);
        graph_template.extend_from_slice(&src.cache);
        block["graphTemplate"] = STANDARD.encode(graph_template).into();
    }
    let original_blocks = edited_body
        .as_ref()
        .map(|_| compiled_blocks(&mut project))
        .transpose()?;
    let before = project::streams(&mut project.inner)?;
    failure_report["stage"] = "runtime-selection".into();
    let installed = runtime::installation(arg(a, "installation_root")?)?;
    failure_report["stage"] = "native-compile".into();
    let mut request = json!({"blocks":blocks});
    if let Some(edit) = &edited_body {
        request["bodyEdit"] = json!({"block":edit.block.trim_end_matches(".Program.pou"),
            "kind":edit.kind.name(),"number":edit.number,"writeBody":edit.replacement.is_some()});
    }
    let editor = crate::backend::use_editor(&installed)?;
    let output = dir.join("output.gxw");
    let editor_program;
    let native = if editor {
        project::verify_editor_access(&candidate)?;
        editor_program = editor_stage::stage(
            &original,
            &candidate,
            edited_body.as_ref(),
            layout.as_ref(),
            &blocks,
        )?;
        crate::backend::compile(
            &installed,
            &candidate,
            &output,
            true,
            edited_body.is_none(),
            failure_report,
        )?;
        None
    } else {
        editor_program = Vec::new();
        let native = runtime::sfc_call(&installed, dir, request)?;
        if native["ok"] != true && native["project"].is_object() {
            let template = failure_report["template"].clone();
            *failure_report = native["project"].clone();
            failure_report["template"] = template;
        }
        if native["ok"] != true
            || native["blocks"].as_array().map(Vec::len) != Some(blocks.len())
            || blocks
                .iter()
                .enumerate()
                .any(|(i, b)| native["blocks"][i]["name"] != b["name"])
            || native["project"]["checkStatus"] != "accepted"
            || native["project"]["compileStatus"] != "accepted"
            || native["project"]["saveStatus"] != "saved"
        {
            return Err(native["error"]
                .as_str()
                .unwrap_or("原生图形编译回执无效")
                .into());
        }
        if let Some(layout) = &layout {
            verify_graph(layout, &native["blocks"][0]["cells"])?;
        }
        Some(native)
    };
    failure_report["stage"] = "readback".into();
    let mut saved = Project::open(output.to_str().ok_or("路径无效")?)?;
    if saved.cpu != project.cpu {
        return Err("保存后的 CPU 不符".into());
    }
    if (edited_body.is_some() || editor)
        && (program_registrations(&saved) != program_registrations(&project)
            || gxw_reader::sfc::task_order(&mut saved)?
                != gxw_reader::sfc::task_order(&mut project)?)
    {
        return Err("原生保存改变了程序块的注册、数据流编号或所属目录".into());
    }
    let after = project::streams(&mut saved.inner)?;
    let staged = if editor {
        let mut source = Project::open(candidate.to_str().ok_or("临时文件路径无效")?)?;
        Some(project::streams(&mut source.inner)?)
    } else {
        None
    };
    if before.keys().ne(after.keys()) {
        return Err("SFC 工程流清单变化".into());
    }
    let names: BTreeMap<_, _> = project
        .entries
        .iter()
        .map(|e| (e.id.clone(), e.name.clone()))
        .collect();
    let mut changed = BTreeSet::new();
    for (k, bytes) in &before {
        if bytes != &after[k] {
            let name = names.get(k).unwrap_or(k);
            let may_edit = edited_body.as_ref().map_or_else(
                || SFC_POUS.contains(&name.as_str()),
                |edit| name == &edit.block,
            );
            if !may_edit && !allowed_stream(name, bytes, &after[k], editor) {
                return Err(format!("未知数据流改变 {name}"));
            }
            changed.insert(name.clone());
        }
    }
    for (i, b) in blocks.iter().enumerate() {
        let full = format!("{}.Program.pou", b["name"].as_str().unwrap());
        let entry = saved
            .entries
            .iter()
            .find(|e| !e.scrap && e.name == full)
            .cloned()
            .ok_or("保存结果缺少程序块")?;
        let raw = saved.payload(&entry)?;
        if let Some(staged) = &staged {
            let staged_raw = staged.get(&entry.id).ok_or("候选程序块缺失")?;
            let modified =
                layout.is_some() || edited_body.as_ref().is_some_and(|e| e.block == full);
            if &raw != staged_raw
                && !(modified && only_conversion_flag(staged_raw, &raw, &saved.encoding))
            {
                return Err(format!("编辑器保存的 {full} 与候选源码不符"));
            }
        }
        let mut actual = source_encoded(&raw, &saved.encoding)?;
        let selection = edited_body.as_ref().filter(|edit| edit.block == full);
        if editor && selection.is_some() {
            let end = actual.header.len();
            if end == sources[&full].header.len()
                && matches!(actual.header[end - 4..], [0, 0, 0, 0] | [1, 0, 0, 0])
            {
                actual.header[end - 4..].copy_from_slice(&sources[&full].header[end - 4..]);
            }
        }
        let graph_matches = if editor {
            if let Some(jump) = selection.and_then(|edit| edit.jump.as_ref()) {
                actual.graph == jump.graph
            } else {
                layout.is_some() || actual.graph == sources[&full].graph
            }
        } else if let Some(jump) = selection.and_then(|edit| edit.jump.as_ref()) {
            actual.graph == jump.graph
                && byte_field(&native.as_ref().ok_or("缺少原生图形")?["blocks"][i]["graph"])?
                    == jump.graph
        } else if edited_body.is_some() {
            actual.graph == sources[&full].graph
        } else {
            actual.graph
                == byte_field(&native.as_ref().ok_or("缺少图形转换结果")?["blocks"][i]["graph"])?
        };
        if !graph_matches
            || native
                .as_ref()
                .is_some_and(|v| b["bodies"] != v["blocks"][i]["bodies"])
        {
            return Err("图形或原生条件读回不一致".into());
        }
        if let Some(edit) = selection {
            if !body_source_preserved(&sources[&full], &actual, edit) {
                return Err(format!("{full} 的原生保存改变了子对象登记或其他源码"));
            }
        }
        let mut n_actions = 0;
        let mut n_conditions = 0;
        for body in b["bodies"].as_array().unwrap() {
            let n = body["number"].as_u64().unwrap() as usize;
            let bytes = byte_field(&body["body"])?;
            if body["kind"] == "action" {
                n_actions += 1;
                let index = b["actionNumbers"][n].as_u64().ok_or("输出绑定无效")? as usize;
                if actual.actions.get(&index).is_none_or(|a| a.body != bytes) {
                    return Err("动作绑定读回不一致".into());
                }
            } else {
                n_conditions += 1;
                if actual.transitions.get(&n).is_none_or(|a| a.body != bytes) {
                    return Err("转移条件读回不一致".into());
                }
            }
        }
        if (n_actions, n_conditions) != (actual.actions.len(), actual.transitions.len()) {
            return Err("实际注册体数量不一致".into());
        }
    }
    let main = saved
        .entries
        .iter()
        .find(|e| e.name == "MAIN.res" && !e.scrap)
        .cloned()
        .ok_or("缺少 MAIN.res")?;
    let res = saved.payload(&main)?;
    let compiled = match &native {
        Some(result) => byte_field(&result["program"])?,
        None => editor_program,
    };
    let header = gxw_reader::tokens::payload_offset(&res)?;
    let start_code = header + 4;
    let length = gxw_reader::project::word(&res, header)?;
    let actual = res
        .get(start_code..)
        .and_then(|v| v.get(..length))
        .ok_or("MAIN.res 程序长度越界")?;
    let matches = if editor {
        gxw_reader::tokens::fx_compiled_prefix(&compiled, actual) == Some(actual.len())
    } else {
        actual == compiled
    };
    if !matches {
        return Err("MAIN.res 与独立 SFC 转换不一致".into());
    }
    let bytes = fs::read(&output).map_err(|e| e.to_string())?;
    if gxw_reader::project::sha(&bytes) != saved.fingerprint {
        return Err("SFC 文件在核验后发生改变".into());
    }
    let mut native_report = match &native {
        Some(v) => v["project"].clone(),
        None => failure_report.clone(),
    };
    if let Some(v) = &native {
        for field in [
            "externalGxWaitMs",
            "editorStartupWaitMs",
            "editorStartupRecovery",
            "workspaceRecovery",
        ] {
            if let Some(info) = v.get(field) {
                native_report[field] = info.clone();
            }
        }
    }
    native_report["compileStatus"] = json!("accepted");
    let backend = if editor {
        "isolated-editor"
    } else {
        "direct-dll"
    };
    native_report["backend"] = json!(backend);
    let mut unchanged_blocks = Vec::new();
    let mut compiled_diff = Vec::new();
    if let (Some(edit), Some(previous)) = (&edited_body, original_blocks) {
        let next = compiled_blocks(&mut saved)?;
        for name in gxw_reader::sfc::task_order(&mut saved)? {
            let old = previous.get(&name).ok_or("缺少原始编译块")?;
            let new = next.get(&name).ok_or("缺少另存编译块")?;
            if name != edit.block && old != new {
                return Err(format!("MAIN.res 非目标块发生改变 {name}"));
            }
            compiled_diff.push(json!({"name":name,"changed":old != new,"beforeBytes":old.len(),"afterBytes":new.len(),
                "beforeSha256":gxw_reader::project::sha(old),"afterSha256":gxw_reader::project::sha(new)}));
        }
        for (name, id, _) in program_registrations(&project) {
            if sources.contains_key(name) && name != edit.block {
                unchanged_blocks
                    .push(json!({"name":name,"sha256":gxw_reader::project::sha(&before[id])}));
            }
        }
        if !editor {
            failure_report["stage"] = "reopen".into();
            let hdb = project::stream(&mut saved.outer, "_hdb")?;
            let reopened = runtime::reopen(&installed, dir, &bytes, &hdb)?;
            runtime::reopen_evidence(&mut native_report, &reopened);
            native_report["reopenStatus"] = "verified".into();
            native_report["reopenTimingsMs"] = reopened["timingsMs"].clone();
            if let Some(warning) = reopened.get("cleanupError") {
                native_report["reopenCleanupError"] = warning.clone();
            }
            if fs::read(&output).map_err(|e| e.to_string())? != bytes {
                return Err("SFC 文件在重开验收期间发生改变".into());
            }
        }
    }
    if fs::read(template).map_err(|e| e.to_string())? != original {
        return Err("验收期间模板已改变".into());
    }
    publish(&target, &bytes)?;
    let summaries: Vec<_> = blocks
        .iter()
        .map(|b| {
            let scan = b["tokens"] == SCAN;
            let steps = if scan {
                0
            } else {
                b["actionNumbers"].as_array().unwrap().len()
            };
            let transitions = if scan {
                0
            } else {
                b["bodies"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|body| body["kind"] == "transition")
                    .count()
            };
            json!({"name":b["name"],"scanBlock":scan,"steps":steps,"transitions":transitions})
        })
        .collect();
    let steps: u64 = summaries.iter().filter_map(|v| v["steps"].as_u64()).sum();
    let transitions: u64 = summaries
        .iter()
        .filter_map(|v| v["transitions"].as_u64())
        .sum();
    native_report["stage"] = json!("complete");
    let native = native.unwrap_or_default();
    let native_ms = if editor {
        &native_report["elapsedMs"]
    } else {
        &native["nativeMs"]
    };
    let mut report = json!({"ok":true,"compileBackend":backend,"isolatedDesktop":editor,"nativeProfile":native["nativeProfile"],"path":target,"sha256":gxw_reader::project::sha(&bytes),"representation":"native-sfc-graph","steps":steps,"blockCount":blocks.len(),"blockSummary":summaries,
        "transitions":transitions,"sourceReadback":true,"compiledReadback":true,"nativeBindingsReadback":true,"nativeProjectCompile":native_report,
        "changedStreams":changed,"unrecognizedStreamsPreserved":true,"requiresProjectCompile":false,"nativeMs":native_ms,"totalMs":start.elapsed().as_secs_f64()*1000.0,
        "computerUseCalls":0,"maxConcurrentNativeProcesses":1,"nativeProcessCount":(if editor || edited_body.is_some(){2}else{1})+runtime::retries(&native_report),"physicalPlcVerified":false});
    if let Some(layout) = layout.filter(|layout| !layout.notes.is_empty()) {
        report["reviewNotes"] = json!(layout.notes);
    }
    if let Some(edit) = edited_body {
        report["editedBlock"] = json!(edit.block);
        let field = match edit.kind {
            BodyKind::Action => "editedActionNumber",
            BodyKind::Transition => "editedTransitionNumber",
        };
        report[field] = json!(edit.number);
        if let Some(jump) = edit.jump {
            report["transitionTargetBefore"] = json!(format!("S{}", jump.previous_state));
            report["transitionTargetAfter"] = json!(format!("S{}", jump.new_state));
        }
        report["unchangedBlocks"] = json!(unchanged_blocks);
        report["compiledBlockDiff"] = json!(compiled_diff);
        if !edit.notes.is_empty() {
            report["reviewNotes"] = json!({"action":edit.notes});
        }
    }
    if let Some(warning) = native.get("cleanupError") {
        report["cleanupError"] = warning.clone();
    }
    Ok(report)
}

#[cfg(test)]
#[path = "sfc_tests.rs"]
mod tests;
