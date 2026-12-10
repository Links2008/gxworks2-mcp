//! Two-block native SFC creation using only verified FX patterns.
use crate::{arg, new_target, project, publish, runtime, token, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use gx_author::{logic_instructions, rung_instructions, Instruction};
use gxw_reader::{
    project::Project,
    sfc::{body_il, source},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::Path,
    time::Instant,
};

const SCAN: &str = "BWwCFwUEmAAEBWwCHQUEmQAEBWICAAUEmAAEBWwBCgU=";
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
    if v.pop().is_none_or(|i| i.op != "END") {
        return Err("回路编译未返回结束符".into());
    }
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
                symbols.push(json!({"kind":"step","x":col,"y":y+if two{6}else{3},"type":15,"action":0,"number":target}));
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
        json!({"ok":true,"valid":true,"mode":"native_sfc_preview","cpu":"FX3U/FX3UC",
        "initial":format!("S{}",layout.states[0]),"summary":{"steps":n,"transitions":layout.edges.len()},
        "diagram":diagram,"steps":steps,"preambleNotes":layout.notes.get("preamble").map(Vec::as_slice).unwrap_or_default(),
        "requiresCompile":true,"runnable":false}),
    )
}

pub fn write(a: &Value) -> Result<Value> {
    let start = Instant::now();
    let target = new_target(arg(a, "path")?)?;
    let template = Path::new(arg(a, "template_path")?);
    let original = fs::read(template).map_err(|e| e.to_string())?;
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let dir = tmp.path();
    let candidate = dir.join("input.gxw");
    fs::write(&candidate, &original).map_err(|e| e.to_string())?;
    let mut project = Project::open(candidate.to_str().ok_or("路径无效")?)?;
    let permits = project::editable(&mut project)?;
    let active: Vec<_> = project
        .entries
        .clone()
        .into_iter()
        .filter(|e| !e.scrap && matches!(e.kind(), "pou" | "program"))
        .collect();
    let expected_names = BTreeSet::from(["Block.Program.pou", "Block1.Program.pou", "MAIN.res"]);
    if project.cpu != "FX3U/FX3UC"
        || active
            .iter()
            .map(|e| e.name.as_str())
            .collect::<BTreeSet<_>>()
            != expected_names
        || active.len() != 3
        || project
            .entries
            .iter()
            .any(|e| e.kind() == "password" && !e.scrap)
    {
        return Err("原生 SFC 需要未保护的双块 FX3U/FX3UC 模板".into());
    }
    let mut layout = graph(&a["spec"])?;
    for block in &mut layout.blocks {
        let full = format!("{}.Program.pou", block["name"].as_str().unwrap());
        let e = active.iter().find(|e| e.name == full).unwrap();
        if !permits.contains(&e.id) {
            return Err("模板程序读取权限受限".into());
        }
        let src = source(&project.payload(e)?)?;
        if block["name"] == "Block1" && STANDARD.encode(&src.graph) != SCAN {
            return Err("模板连续扫描块不匹配".into());
        }
        let mut graph_template = Vec::new();
        for w in [
            16 + src.graph.len() + src.cache.len(),
            0,
            0,
            4 + src.graph.len(),
        ] {
            graph_template.extend_from_slice(&(w as u32).to_le_bytes());
        }
        graph_template.extend(src.graph);
        graph_template.extend(src.cache);
        block["graphTemplate"] = STANDARD.encode(graph_template).into();
    }
    let before = project::streams(&mut project.inner)?;
    let installed = runtime::installation(arg(a, "installation_root")?)?;
    let native = runtime::call(
        &installed,
        &json!({"projectDirectory":dir,"blocks":layout.blocks}),
    )?;
    if native["ok"] != true
        || native["blocks"].as_array().map(Vec::len) != Some(2)
        || native["project"]["checkStatus"] != "accepted"
        || native["project"]["compileStatus"] != "accepted"
    {
        return Err(native["error"]
            .as_str()
            .unwrap_or("原生图形编译回执无效")
            .into());
    }
    verify_graph(&layout, &native["blocks"][0]["cells"])?;
    let output = dir.join("output.gxw");
    let mut saved = Project::open(output.to_str().ok_or("路径无效")?)?;
    if saved.cpu != project.cpu {
        return Err("保存后的 CPU 不符".into());
    }
    let after = project::streams(&mut saved.inner)?;
    if before.keys().ne(after.keys()) {
        return Err("SFC 工程流清单变化".into());
    }
    let names: BTreeMap<_, _> = project
        .entries
        .iter()
        .map(|e| (e.id.clone(), e.name.clone()))
        .collect();
    let mut changed = BTreeSet::new();
    for (k, bytes) in before {
        if bytes != after[&k] {
            let name = names.get(&k).unwrap_or(&k);
            if !matches!(
                name.as_str(),
                "Block.Program.pou"
                    | "Block1.Program.pou"
                    | "MAIN.res"
                    | "Param.lup"
                    | "DeviceAssignment.dat"
                    | "ESCompiler.stg"
                    | "CallTree.dat"
                    | "SystemLabel.sld"
            ) {
                return Err(format!("未知数据流改变 {name}"));
            }
            changed.insert(name.clone());
        }
    }
    for (i, b) in layout.blocks.iter().enumerate() {
        let full = format!("{}.Program.pou", b["name"].as_str().unwrap());
        let entry = saved
            .entries
            .iter()
            .find(|e| !e.scrap && e.name == full)
            .cloned()
            .ok_or("保存结果缺少程序块")?;
        let actual = source(&saved.payload(&entry)?)?;
        if actual.graph != byte_field(&native["blocks"][i]["graph"])?
            || b["bodies"] != native["blocks"][i]["bodies"]
        {
            return Err("图形或原生条件读回不一致".into());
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
    let compiled = byte_field(&native["program"])?;
    if res.len() < 58
        || u32::from_le_bytes(res[54..58].try_into().unwrap()) as usize != compiled.len()
        || res.get(58..58 + compiled.len()) != Some(compiled.as_slice())
    {
        return Err("MAIN.res 与独立 SFC 转换不一致".into());
    }
    let bytes = fs::read(output).map_err(|e| e.to_string())?;
    if gxw_reader::project::sha(&bytes) != saved.fingerprint {
        return Err("SFC 文件在核验后发生改变".into());
    }
    if fs::read(template).map_err(|e| e.to_string())? != original {
        return Err("验收期间模板已改变".into());
    }
    publish(&target, &bytes)?;
    let mut report = json!({"ok":true,"path":target,"sha256":gxw_reader::project::sha(&bytes),"representation":"native-sfc-graph","steps":layout.states.len(),
        "transitions":layout.edges.len(),"sourceReadback":true,"compiledReadback":true,"nativeBindingsReadback":true,"nativeProjectCompile":native["project"],
        "changedStreams":changed,"unrecognizedStreamsPreserved":true,"requiresProjectCompile":false,"nativeMs":native["nativeMs"],"totalMs":start.elapsed().as_secs_f64()*1000.0,
        "computerUseCalls":0,"maxConcurrentNativeProcesses":1,"nativeProcessCount":1,"physicalPlcVerified":false});
    if !layout.notes.is_empty() {
        report["reviewNotes"] = json!(layout.notes);
    }
    if let Some(warning) = native.get("cleanupError") {
        report["cleanupError"] = warning.clone();
    }
    Ok(report)
}

#[cfg(test)]
#[path = "sfc_tests.rs"]
mod tests;
