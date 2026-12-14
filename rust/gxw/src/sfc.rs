use crate::{
    project::{sha, text_field, word, Project},
    tokens::tokens,
    Result,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    time::Instant,
};

struct Reader<'a> {
    raw: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn new(raw: &'a [u8]) -> Self {
        Self { raw, pos: 0 }
    }
    fn u(&mut self) -> Result<usize> {
        let n = word(self.raw, self.pos)?;
        self.pos += 4;
        Ok(n)
    }
    fn count(&mut self) -> Result<usize> {
        let n = self.u()?;
        if n > 8192 {
            Err("SFC 记录数超界".into())
        } else {
            Ok(n)
        }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let s = self
            .raw
            .get(self.pos..)
            .and_then(|s| s.get(..n))
            .ok_or("SFC 数据截断")?;
        self.pos += n;
        Ok(s)
    }
    fn name(&mut self) -> Result<String> {
        text_field(self.raw, &mut self.pos, Some(8192))
    }
    fn expect(&mut self, n: usize) -> Result<()> {
        if self.u()? != n {
            Err("未知 SFC 子程序注册或帧头".into())
        } else {
            Ok(())
        }
    }
    fn child(&mut self, encoding: Option<&str>) -> Result<&'a [u8]> {
        self.expect(1)?;
        let n = self.u()?;
        let mut c = Reader::new(self.take(n)?);
        c.expect(n)?;
        c.expect(1)?;
        c.expect(12)?;
        c.expect(0)?;
        c.expect(0xffff_ffff)?;
        let body = &c.raw[c.pos..];
        if let Some(enc) = encoding {
            body_il_encoded(body, enc)?;
        }
        self.expect(1)?;
        Ok(body)
    }
    fn operand(&mut self, kind: u8) -> Result<usize> {
        let n = *self.raw.get(self.pos).ok_or("SFC 图形操作数截断")? as usize;
        let s = self.take(n)?;
        if !matches!(n, 4 | 5) || s[1] != kind || s[n - 1] as usize != n {
            return Err("SFC 图形引用格式未知".into());
        }
        Ok(if n == 4 {
            s[2] as usize
        } else {
            u16::from_le_bytes([s[2], s[3]]) as usize
        })
    }
}
pub fn is_source(raw: &[u8]) -> bool {
    let mut r = Reader::new(raw);
    r.name().is_ok() && r.name().is_ok() && r.take(42).is_ok() && r.u() == Ok(240)
}
pub fn body_il(body: &[u8]) -> Result<String> {
    body_il_encoded(body, "utf-8")
}
pub fn body_il_encoded(body: &[u8], encoding: &str) -> Result<String> {
    decode_body(body, encoding).map_err(|failure| failure.reason)
}

struct BodyFailure {
    reason: String,
    partial_il: String,
    offset: usize,
}

fn decode_body(body: &[u8], encoding: &str) -> std::result::Result<String, BodyFailure> {
    let (instructions, offset, stop) = tokens(body, "FX3U", encoding);
    let listing = instructions
        .iter()
        .map(|i| i.il())
        .collect::<Vec<_>>()
        .join("\n");
    if stop.as_deref() == Some("stream ended without END/FEND") {
        return Ok(listing);
    }
    Err(BodyFailure {
        reason: stop.unwrap_or_else(|| "SFC 子程序片段包含程序结束指令".into()),
        partial_il: listing,
        offset,
    })
}

type BodyReport = std::result::Result<String, Value>;

fn body_report(body: &[u8], encoding: &str) -> BodyReport {
    decode_body(body, encoding).map_err(|failure| unreadable_body(body, failure))
}

fn unreadable_body(body: &[u8], failure: BodyFailure) -> Value {
    let status = if failure.partial_il.is_empty() {
        "opaque"
    } else {
        "partial"
    };
    json!({"status":status,"partialIl":failure.partial_il,"stopOffset":failure.offset,
        "stopReason":failure.reason,"size":body.len(),"sha256":sha(body)})
}

struct ActionFragment<'a> {
    child: &'a str,
    offset: usize,
    bytes: &'a [u8],
    decoded: std::result::Result<String, BodyFailure>,
}

fn action_report(action: &SfcAction, encoding: &str) -> BodyReport {
    let mut offset = 0;
    let fragments: Vec<_> = action
        .zooms
        .iter()
        .zip(&action.fragment_lengths)
        .map(|(child, &size)| {
            let start = offset;
            offset += size;
            let bytes = &action.body[start..offset];
            ActionFragment {
                child,
                offset: start,
                bytes,
                decoded: decode_body(bytes, encoding),
            }
        })
        .collect();
    let limit = fragments
        .iter()
        .position(|part| part.decoded.is_err())
        .unwrap_or(fragments.len());
    let mut prefix: Vec<_> = fragments[..limit]
        .iter()
        .filter_map(|part| part.decoded.as_ref().ok().map(String::as_str))
        .filter(|il| !il.is_empty())
        .collect();
    let Some(first) = fragments.get(limit) else {
        return Ok(prefix.join("\n"));
    };
    let failure = first.decoded.as_ref().unwrap_err();
    if !failure.partial_il.is_empty() {
        prefix.push(&failure.partial_il);
    }
    // Only the contiguous prefix belongs in partialIl. Later children have their own receipts.
    let mut report = unreadable_body(
        &action.body,
        BodyFailure {
            reason: failure.reason.clone(),
            partial_il: prefix.join("\n"),
            offset: first.offset + failure.offset,
        },
    );
    report["child"] = json!(first.child);
    if fragments.len() > 1 {
        if fragments[limit + 1..]
            .iter()
            .any(|fragment| match &fragment.decoded {
                Ok(il) => !il.is_empty(),
                Err(failure) => !failure.partial_il.is_empty(),
            })
        {
            report["status"] = "partial".into();
        }
        report["fragments"] = Value::Array(
            fragments
                .into_iter()
                .map(|fragment| {
                    let mut detail = match fragment.decoded {
                        Ok(il) => json!({"status":"complete","il":il,"size":fragment.bytes.len()}),
                        Err(failure) => unreadable_body(fragment.bytes, failure),
                    };
                    detail["child"] = json!(fragment.child);
                    detail["offset"] = json!(fragment.offset);
                    detail
                })
                .collect(),
        );
    }
    Err(report)
}

fn attach_body(row: &mut Value, key: &str, body: &BodyReport) {
    match body {
        Ok(il) => row[key] = json!(il),
        Err(report) => {
            row[key] = Value::Null;
            row["bodyRead"] = report.clone();
        }
    }
}
#[derive(PartialEq, Eq)]
pub struct SfcAction {
    pub name: String,
    pub zooms: Vec<String>,
    pub body: Vec<u8>,
    fragment_lengths: Vec<usize>,
}
#[derive(PartialEq, Eq)]
pub struct SfcTransition {
    pub name: String,
    pub body: Vec<u8>,
}
pub struct SfcSource {
    pub header: Vec<u8>,
    pub graph: Vec<u8>,
    pub cache: Vec<u8>,
    pub tail: Vec<u8>,
    pub actions: BTreeMap<usize, SfcAction>,
    pub transitions: BTreeMap<usize, SfcTransition>,
}
pub fn source(raw: &[u8]) -> Result<SfcSource> {
    source_encoded(raw, "utf-8")
}
pub fn source_encoded(raw: &[u8], encoding: &str) -> Result<SfcSource> {
    read_source(raw, Some(encoding))
}

/// Prepare an existing, fully decoded FX block for conversion by the editor.
/// Only the chosen child frame, its graph references and the dirty flag can change.
pub fn editor_candidate(
    raw: &[u8],
    action: bool,
    number: usize,
    body: Option<&[u8]>,
    graph: Option<&[u8]>,
    encoding: &str,
) -> Result<Vec<u8>> {
    let src = source_encoded(raw, encoding)?;
    let flag = src.header.len() - 4;
    if word(raw, flag)? > 1 {
        return Err("原生块转换标记未知".into());
    }
    let mut out = raw.to_vec();
    out[flag..flag + 4].fill(0);
    let mut reader = Reader::new(raw);
    reader.take(src.header.len())?;
    reader.expect(240)?;
    let size = reader.u()?;
    let start = reader.pos + 16;
    reader.take(size)?;
    if let Some(bytes) = body {
        let zoom = if action {
            let target = src.actions.get(&number).ok_or("动作编号缺失")?;
            let [key] = target.zooms.as_slice() else {
                return Err("动作子段非唯一".into());
            };
            if src
                .actions
                .values()
                .filter(|a| a.zooms.contains(key))
                .count()
                != 1
            {
                return Err("多个动作复用同一子段".into());
            }
            Some(key)
        } else {
            None
        };
        let mut position = None;
        for _ in 0..reader.count()? {
            let name = reader.name()?;
            if zoom == Some(&name) {
                position = Some(reader.pos);
            }
            reader.child(None)?;
        }
        if !action {
            for _ in 0..reader.count()? {
                reader.name()?;
                reader.u()?;
                for _ in 0..reader.count()? {
                    reader.expect(0)?;
                    reader.name()?;
                }
                reader.expect(1)?;
            }
            for _ in 0..reader.count()? {
                reader.name()?;
                if reader.u()? == number {
                    position = Some(reader.pos);
                }
                reader.child(None)?;
            }
        }
        let at = position.ok_or("缺少程序体登记")?;
        let old = word(raw, at + 4)?;
        let size = u32::try_from(bytes.len() + 20)
            .map_err(|_| "程序体过长")?
            .to_le_bytes();
        out[at + 4..at + 8].copy_from_slice(&size);
        out[at + 8..at + 12].copy_from_slice(&size);
        out.splice(at + 28..at + 8 + old, bytes.iter().copied());
    }
    // Child offsets use the old frame. Resize the graph only after the child edit.
    if let Some(tokens) = graph {
        if tokens.len() > 65530 {
            return Err("图形编码超界".into());
        }
        let len = u32::try_from(16 + tokens.len() + src.cache.len()).map_err(|_| "图形区域超界")?;
        for pos in [start - 20, start - 16] {
            out[pos..pos + 4].copy_from_slice(&len.to_le_bytes());
        }
        out[start - 4..start].copy_from_slice(&((tokens.len() + 4) as u32).to_le_bytes());
        out.splice(start..start + src.graph.len(), tokens.iter().copied());
    }
    if block_with_encoding(&out, encoding)?["topologyVerified"] != true {
        return Err("修改后拓扑无效".into());
    }
    Ok(out)
}

/// Append the graph in native task order, interleaving the registered bodies.
/// Used only as an independent comparison against the editor's MAIN.res.
pub fn append_fx_block(out: &mut Vec<u8>, index: usize, raw: &[u8], encoding: &str) -> Result<()> {
    let src = source_encoded(raw, encoding)?;
    let mut reader = Reader::new(&src.graph);
    let index = u8::try_from(index).map_err(|_| "任务编号过大")?;
    out.extend_from_slice(&[5, 108, 1, 2, 5, 4, 0xdc, index, 4]);
    while reader.pos < src.graph.len() {
        let at = reader.pos;
        let tag = reader.take(5)?;
        let child = match tag {
            [5, 108, 4, 28 | 20, 5] => {
                reader.operand(0x98)?;
                let id = reader.operand(0x98)?;
                Some(&src.actions.get(&id).ok_or("缺少动作")?.body)
            }
            [5, 108, 2, 23, 5] => {
                let id = reader.operand(0x98)?;
                Some(&src.actions.get(&id).ok_or("缺少扫描块")?.body)
            }
            [5, 108, 2, 4 | 29 | 30 | 5, 5] => {
                let id = reader.operand(0x99)?;
                Some(&src.transitions.get(&id).ok_or("缺少转移")?.body)
            }
            [5, 98, 2, 0, 5] => {
                reader.operand(0x98)?;
                None
            }
            [5, 108, 1, 10, 5] => None,
            _ => return Err("不支持验证此 SFC 图形".into()),
        };
        out.extend_from_slice(&src.graph[at..reader.pos]);
        if let Some(body) = child {
            out.extend_from_slice(body);
        }
    }
    out.extend_from_slice(&[5, 108, 1, 3, 5]);
    Ok(())
}

fn read_source(raw: &[u8], encoding: Option<&str>) -> Result<SfcSource> {
    let mut r = Reader::new(raw);
    r.name()?;
    r.name()?;
    r.take(42)?;
    let header = raw[..r.pos].to_vec();
    if r.u()? != 240 {
        return Err("不是原生 SFC 图形源码".into());
    }
    let size = r.u()?;
    let mut inner = Reader::new(r.take(size)?);
    inner.expect(size)?;
    inner.expect(0)?;
    inner.expect(0)?;
    let n = inner.u()?.checked_sub(4).ok_or("SFC 图形长度无效")?;
    let graph = inner.take(n)?;
    let cache = &inner.raw[inner.pos..];
    if word(cache, 0)? != cache.len() {
        return Err("SFC 图形缓存长度无效".into());
    }
    let mut zooms = BTreeMap::new();
    for _ in 0..r.count()? {
        let key = r.name()?;
        if zooms.insert(key, r.child(encoding)?).is_some() {
            return Err("SFC 动作体名称重复".into());
        }
    }
    let mut registered = BTreeSet::new();
    let mut actions = BTreeMap::new();
    for _ in 0..r.count()? {
        let name = r.name()?;
        let number = r.u()?;
        let mut body = vec![];
        let mut bindings = vec![];
        let mut fragment_lengths = Vec::new();
        for _ in 0..r.count()? {
            r.expect(0)?;
            let key = r.name()?;
            let fragment = zooms.get(&key).ok_or("SFC 动作限定词或绑定未知")?;
            body.extend_from_slice(fragment);
            fragment_lengths.push(fragment.len());
            registered.insert(key.clone());
            bindings.push(key);
        }
        r.expect(1)?;
        if actions
            .insert(
                number,
                SfcAction {
                    name,
                    zooms: bindings,
                    body,
                    fragment_lengths,
                },
            )
            .is_some()
        {
            return Err("SFC 动作编号重复".into());
        }
    }
    if registered.len() != zooms.len() {
        return Err("SFC 含未注册的动作体".into());
    }
    let mut transitions = BTreeMap::new();
    for _ in 0..r.count()? {
        let name = r.name()?;
        let number = r.u()?;
        if transitions
            .insert(
                number,
                SfcTransition {
                    name,
                    body: r.child(encoding)?.to_vec(),
                },
            )
            .is_some()
        {
            return Err("SFC 转移编号重复".into());
        }
    }
    if !matches!(&r.raw[r.pos..], [] | [0, 0, 0, 0]) {
        return Err("未知 SFC 尾部数据".into());
    }
    Ok(SfcSource {
        header,
        graph: graph.to_vec(),
        cache: cache.to_vec(),
        tail: r.raw[r.pos..].to_vec(),
        actions,
        transitions,
    })
}
pub fn block(raw: &[u8]) -> Result<Value> {
    block_with_encoding(raw, "utf-8")
}

pub fn block_with_encoding(raw: &[u8], encoding: &str) -> Result<Value> {
    let src = read_source(raw, None)?;
    let (report, _) = describe_block(&src, encoding, None)?;
    Ok(report)
}

fn describe_block(
    src: &SfcSource,
    encoding: &str,
    jump: Option<usize>,
) -> Result<(Value, Option<Range<usize>>)> {
    let graph = src.graph.as_slice();
    let actions = src
        .actions
        .iter()
        .map(|(&n, a)| (n, action_report(a, encoding)))
        .collect::<BTreeMap<_, _>>();
    let transitions = src
        .transitions
        .iter()
        .map(|(&n, t)| (n, body_report(&t.body, encoding)))
        .collect::<BTreeMap<_, _>>();
    let total_bodies = actions.len() + transitions.len();
    let complete_bodies = actions
        .values()
        .chain(transitions.values())
        .filter(|body| body.is_ok())
        .count();
    let mut g = Reader::new(graph);
    let mut steps = vec![];
    let mut edges = vec![];
    let mut diagnostics = vec![];
    let mut scan = false;
    let mut seen_steps = BTreeSet::new();
    let mut seen_actions = BTreeSet::new();
    let mut seen_edges = BTreeSet::new();
    let mut current = None;
    let mut trans = None;
    let mut has_target = false;
    let mut target_operand = None;
    let mut jump_edges = Vec::new();
    while g.pos < graph.len() {
        let offset = g.pos;
        let tag = g.take(5)?;
        match tag {
            [5, 108, 4, 28 | 20, 5] | [5, 108, 2, 23, 5] => {
                if current.is_some() {
                    return Err("SFC 步骤分组缺少结束标记".into());
                }
                let number = g.operand(0x98)?;
                let single = tag[3] == 23;
                let action = if single { number } else { g.operand(0x98)? };
                if !seen_steps.insert(number) {
                    return Err("SFC 步骤引用重复".into());
                }
                seen_actions.insert(action);
                current = Some(number);
                scan |= single;
                let mut step = json!({"number":number,"action":action,"state":(!single).then(||format!("S{action}")),"initial":tag[3]==28});
                attach_body(
                    &mut step,
                    "il",
                    actions.get(&action).ok_or("SFC 图形动作绑定错误")?,
                );
                steps.push(step);
            }
            [5, 108, 2, 4 | 29 | 30 | 5 | 6, 5] => {
                if current.is_none() || (trans.is_some() && !has_target) {
                    return Err("SFC 转移所属步骤不明确".into());
                }
                let t = g.operand(0x99)?;
                if !seen_edges.insert(t) {
                    return Err("SFC 转移引用重复".into());
                }
                trans = Some((t, tag[3]));
                has_target = false;
                if tag[3] == 6 {
                    diagnostics.push(json!({"code":"MULTI_TARGET_TRANSITION","transition":t,"record":"056c020605","offset":offset,"semanticsVerified":false}))
                }
            }
            [5, 98, 2, 0, 5] => {
                let src = current.ok_or("SFC 跳转缺少步骤")?;
                let (t, symbol) = trans.ok_or("SFC 跳转缺少条件")?;
                let start = g.pos;
                let target = g.operand(0x98)?;
                if jump == Some(t) {
                    if scan || !matches!(symbol, 29 | 30) {
                        return Err("定向换目标仅支持已有的单目标跳转".into());
                    }
                    if target_operand.replace(start..g.pos).is_some() {
                        return Err("转移包含多个目标".into());
                    }
                }
                let mut edge = json!({"source":src,"transition":t,"target":target});
                attach_body(
                    &mut edge,
                    "whenIl",
                    transitions.get(&t).ok_or("SFC 转移绑定错误")?,
                );
                if !scan && matches!(symbol, 29 | 30) {
                    jump_edges.push((edges.len(), target));
                }
                edges.push(edge);
                has_target = true;
            }
            [5, 108, 1, 10, 5] => {
                if current.is_none() || (trans.is_some() && !has_target) {
                    return Err("SFC 步骤分组不完整".into());
                }
                current = None;
                trans = None;
            }
            _ => {
                return Err(format!(
                    "未知 SFC 图形指令：{}",
                    tag.iter().map(|b| format!("{b:02x}")).collect::<String>()
                ))
            }
        }
    }
    if current.is_some() || trans.is_some() || steps.is_empty() {
        return Err("SFC 图形引用不完整".into());
    }
    if seen_actions.len() != actions.len() || seen_edges.len() != transitions.len() {
        return Err("图形引用与注册不一致".into());
    }
    // Unlike a fall-through reference, a native FX jump addresses S directly.
    // Resolve after parsing so forward jumps also have a complete target table.
    for (idx, state) in jump_edges {
        let mut matches = steps.iter().filter(|step| step["action"] == state);
        if let (Some(step), None) = (matches.next(), matches.next()) {
            edges[idx]["target"] = step["number"].clone();
        } else {
            diagnostics.push(json!({"code":"UNRESOLVED_JUMP_STATE","transition":edges[idx]["transition"],"state":state}));
            edges[idx]["target"] = Value::Null;
        }
    }
    let mut edge_sources = BTreeSet::new();
    for e in &edges {
        edge_sources.insert(e["source"].as_u64().unwrap() as usize);
        let Some(target) = e["target"].as_u64().map(|v| v as usize) else {
            continue;
        };
        if !seen_steps.contains(&target) {
            diagnostics.push(json!({"code":"UNRESOLVED_TARGET","source":e["source"],"transition":e["transition"],"target":target}))
        }
    }
    if edge_sources != seen_steps {
        return Err("SFC 步骤缺少转移".into());
    }
    if scan && (steps.len() != 1 || edges.len() != 1) {
        return Err("未知连续扫描块布局".into());
    }
    let mut report = json!({"scanBlock":scan,"topologyVerified":diagnostics.is_empty(),"diagnostics":diagnostics,"steps":steps,"transitions":edges});
    if complete_bodies < total_bodies {
        report["sourceReadback"] = false.into();
        report["bodyCoverage"] = json!(complete_bodies as f64 / total_bodies as f64);
    }
    Ok((report, target_operand))
}

pub struct RetargetedJump {
    pub previous_state: usize,
    pub new_state: usize,
    pub graph: Vec<u8>,
}

pub fn retarget_jump(
    src: &SfcSource,
    transition: usize,
    new_state: usize,
) -> Result<RetargetedJump> {
    retarget_jump_encoded(src, transition, new_state, "utf-8")
}
pub fn retarget_jump_encoded(
    src: &SfcSource,
    transition: usize,
    new_state: usize,
    encoding: &str,
) -> Result<RetargetedJump> {
    let (chart, operand) = describe_block(src, encoding, Some(transition))?;
    if chart["scanBlock"] == true
        || chart["topologyVerified"] != true
        || chart["sourceReadback"] == false
    {
        return Err("定向跳转编辑需要完整核验的 SFC 图形与源码".into());
    }
    let operand = operand.ok_or("缺少目标步引用")?;
    let steps = chart["steps"].as_array().unwrap();
    let edge = chart["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|edge| edge["transition"] == transition)
        .ok_or("缺少指定转移")?;
    let previous_step = edge["target"].as_u64().unwrap();
    let previous_state = steps
        .iter()
        .find(|step| step["number"] == previous_step)
        .and_then(|step| step["action"].as_u64())
        .ok_or("原跳转目标步未登记")? as usize;
    let mut candidates = steps.iter().filter(|step| step["action"] == new_state);
    let (Some(target), None) = (candidates.next(), candidates.next()) else {
        return Err(format!("目标 S{new_state} 须在同一块中唯一存在"));
    };
    let number = target["number"].as_u64().unwrap();
    if number == previous_step {
        return Err(format!("跳转目标已是 S{new_state}"));
    }
    let number = u16::try_from(new_state).map_err(|_| "目标状态号超界")?;
    let width = operand.len() - 3;
    if !matches!(width, 1 | 2) {
        return Err("跳转编码宽度无效".into());
    }
    let mut graph = src.graph.clone();
    let [low, high] = number.to_le_bytes();
    let code = graph[operand.start + 1];
    if high != 0 {
        graph.splice(operand, [5, code, low, high, 5]);
    } else {
        graph.splice(operand, [4, code, low, 4]);
    }
    Ok(RetargetedJump {
        previous_state,
        new_state,
        graph,
    })
}

// MAIN.tsk is the task's ordered program list. XML row order and names are not execution order.
fn task_names(raw: &[u8]) -> Result<Vec<String>> {
    let mut r = Reader::new(raw);
    r.name()?;
    r.name()?;
    r.take(42)?;
    if r.name()? != "TRUE" || r.name()? != "0" {
        return Err("未核验的 MAIN 任务模式".into());
    }
    r.expect(31)?;
    r.expect(0)?;
    let mut names = Vec::new();
    let mut unique = BTreeSet::new();
    for _ in 0..r.count()? {
        let stem = r.name()?;
        if stem.is_empty() || !unique.insert(stem.to_lowercase()) {
            return Err("任务块名缺失或重复".into());
        }
        r.expect(1)?;
        if !r.name()?.is_empty() {
            return Err("未知任务块附加信息".into());
        }
        names.push(format!("{stem}.Program.pou"));
    }
    if r.pos != raw.len() || names.is_empty() {
        return Err("MAIN 任务清单不完整".into());
    }
    Ok(names)
}
pub fn task_order(p: &mut Project) -> Result<Vec<String>> {
    let tasks: Vec<_> = p
        .entries
        .iter()
        .filter(|e| !e.scrap && e.kind() == "task")
        .cloned()
        .collect();
    let [task] = tasks.as_slice() else {
        return Err("需要唯一 MAIN 任务".into());
    };
    if task.name != "MAIN.tsk" || !p.permissions()?.contains(&task.id) {
        return Err("MAIN 任务不可读".into());
    }
    let names = task_names(&p.payload(task)?)?;
    let active: Vec<_> = p
        .entries
        .iter()
        .filter(|e| !e.scrap && e.kind() == "pou")
        .collect();
    if active.len() != names.len()
        || active.iter().map(|e| &e.name).collect::<BTreeSet<_>>() != names.iter().collect()
    {
        return Err("MAIN 任务与程序登记不一致".into());
    }
    Ok(names)
}

pub fn read_project(path: &str) -> Result<Value> {
    let start = Instant::now();
    read_details(Project::open(path)?, start, false)
}

pub(crate) fn read_open(p: Project, start: Instant) -> Result<Value> {
    read_details(p, start, true)
}

// Legacy callers rely on the original JSON and entry order. Only the core view adds task metadata.
fn read_details(mut p: Project, start: Instant, detailed: bool) -> Result<Value> {
    if p.cpu != "FX3U/FX3UC" {
        return Err("原生 SFC 读回目前核验 FX3U/FX3UC".into());
    }
    let permits = p.permissions()?;
    let order = detailed.then(|| task_order(&mut p));
    let mut blocks = vec![];
    for e in p
        .entries
        .clone()
        .into_iter()
        .filter(|e| !e.scrap && e.name.ends_with(".Program.pou"))
    {
        let result = if permits.contains(&e.id) {
            p.payload(&e)
                .and_then(|raw| block_with_encoding(&raw, &p.encoding))
        } else {
            Err("程序的读取权限受限或未确认".into())
        };
        blocks.push(match result {
            Ok(mut v) => {
                v["name"] = json!(e.name);
                if detailed {
                    v["registrationId"] = json!(e.id);
                    v["blockType"] = json!(if v["scanBlock"] == true {
                        "scan"
                    } else {
                        "chart"
                    });
                }
                v["decoded"] = json!(v["sourceReadback"] != false);
                v
            }
            Err(err) => json!({"name":e.name,"decoded":false,"error":err}),
        });
    }
    if blocks.is_empty() {
        return Err("未发现可完整读取的原生 SFC 程序块".into());
    }
    if let Some(Ok(names)) = &order {
        for b in &mut blocks {
            b["taskIndex"] = json!(names.iter().position(|n| b["name"] == *n));
        }
        blocks.sort_by_key(|b| b["taskIndex"].as_u64());
    }
    let complete = blocks.iter().all(|b| b["decoded"] == true);
    let mut result = json!({"ok":complete,"path":p.path,"cpu":p.cpu,"representation":"native-sfc-graph",
        "sourceReadback":complete,"computerUseCalls":0,"nativeProcessCount":0,"topologyVerified":blocks.iter().all(|b|b["topologyVerified"]==true),
        "runnable":false,"physicalPlcVerified":false,"readMs":start.elapsed().as_secs_f64()*1000.});
    if let Some(order) = order {
        result["blockCount"] = json!(blocks.len());
        result["orderVerified"] = json!(order.is_ok());
        result["taskOrder"] = json!(order.as_ref().ok());
        result["orderError"] = json!(order.as_ref().err());
        result["readStatus"] = json!(if complete {
            "complete"
        } else if blocks.iter().any(|b| b["decoded"] == true) {
            "partial"
        } else {
            "unreadable"
        });
    }
    result["blocks"] = Value::Array(blocks);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jump_state_is_not_a_local_step_index() {
        // Captured structure: initial S1 -> S21 (successor ordinal 1);
        // transition 1 jumps to S1 (state operand 1) rather than itself.
        let mut src = SfcSource {
            header: vec![],
            cache: vec![],
            tail: vec![],
            graph: vec![
                5, 108, 4, 28, 5, 4, 152, 0, 4, 4, 152, 1, 4, 5, 108, 2, 4, 5, 4, 153, 0, 4, 5, 98,
                2, 0, 5, 4, 152, 1, 4, 5, 108, 1, 10, 5, 5, 108, 4, 20, 5, 4, 152, 1, 4, 4, 152,
                21, 4, 5, 108, 2, 29, 5, 4, 153, 1, 4, 5, 98, 2, 0, 5, 4, 152, 1, 4, 5, 108, 1, 10,
                5,
            ],
            actions: [1, 21]
                .into_iter()
                .map(|v| {
                    (
                        v,
                        SfcAction {
                            name: v.to_string(),
                            zooms: vec![v.to_string()],
                            body: vec![],
                            fragment_lengths: vec![0],
                        },
                    )
                })
                .collect(),
            transitions: [0, 1]
                .into_iter()
                .map(|v| {
                    (
                        v,
                        SfcTransition {
                            name: v.to_string(),
                            body: vec![],
                        },
                    )
                })
                .collect(),
        };
        let (chart, range) = describe_block(&src, "utf-8", Some(1)).unwrap();
        assert_eq!(chart["topologyVerified"], true);
        assert_eq!(chart["transitions"][0]["target"], 1);
        assert_eq!(chart["transitions"][1]["target"], 0);
        let pos = range.unwrap().start + 2;
        let updated = retarget_jump(&src, 1, 21).unwrap();
        assert_eq!(updated.graph[pos], 21);
        assert_eq!(updated.previous_state, 1);
        // The graph is valid even when its action comments are not UTF-8.
        let action = src.actions.get_mut(&1).unwrap();
        action.body = vec![3, 0, 3, 4, 0x90, 0, 4, 6, 0x82, 2, 0xd6, 0xd0, 6];
        action.fragment_lengths = vec![action.body.len()];
        assert!(retarget_jump_encoded(&src, 1, 21, "utf-8").is_err());
        let localized = retarget_jump_encoded(&src, 1, 21, "gb18030").unwrap();
        assert_eq!(localized.graph, updated.graph);
        src.graph[pos] = 0;
        let (bad, _) = describe_block(&src, "gb18030", None).unwrap();
        assert_eq!(bad["topologyVerified"], false);
        assert!(bad["transitions"][1]["target"].is_null());
        assert!(retarget_jump_encoded(&src, 1, 21, "gb18030").is_err());
    }
    #[test]
    fn task_order_uses_registration_not_lexical_sort() {
        fn text(s: &str) -> Vec<u8> {
            let words: Vec<_> = s.encode_utf16().chain(Some(0)).collect();
            let mut out = (words.len() as u32).to_le_bytes().to_vec();
            for word in words {
                out.extend(word.to_le_bytes());
            }
            out
        }
        let mut task = [text(""), text(""), vec![0; 42], text("TRUE"), text("0")].concat();
        for word in [31u32, 0, 2] {
            task.extend(word.to_le_bytes());
        }
        for name in ["Z", "A"] {
            task.extend(text(name));
            task.extend(1u32.to_le_bytes());
            task.extend(text(""));
        }
        assert_eq!(
            task_names(&task).unwrap(),
            ["Z.Program.pou", "A.Program.pou"]
        );
        assert!(task_names(&task[..task.len() - 1]).is_err());
        let mut duplicate = task.clone();
        let pos = duplicate.len() - 14;
        duplicate[pos] = b'z';
        assert!(task_names(&duplicate).is_err());
        task.push(0);
        assert!(task_names(&task).is_err());
    }
    #[test]
    fn action_decode_keeps_registered_child_boundaries() {
        let action = SfcAction {
            name: "A".into(),
            zooms: vec!["first".into(), "second".into()],
            body: vec![3, 0, 3, 4, 0x90, 0, 4],
            fragment_lengths: vec![3, 4],
        };
        assert_eq!(
            decode_body(&action.body, "gb18030").ok().as_deref(),
            Some("LD M0")
        );
        let problem = action_report(&action, "gb18030").unwrap_err();
        assert_eq!(problem["child"], "first");
        assert_eq!(problem["status"], "opaque");
        assert_eq!(problem["stopOffset"], 3);
    }

    #[test]
    fn unreadable_child_does_not_hide_later_framed_actions() {
        let action = SfcAction {
            name: "A".into(),
            zooms: vec!["first".into(), "unknown".into(), "later".into()],
            body: vec![3, 0, 3, 4, 0x90, 0, 4, 3, 0xfe, 3, 3, 0, 3, 4, 0x90, 1, 4],
            fragment_lengths: vec![7, 3, 7],
        };
        let report = action_report(&action, "gb18030").unwrap_err();
        assert_eq!(report["partialIl"], "LD M0");
        assert_eq!(report["child"], "unknown");
        assert_eq!(report["stopOffset"], 7);
        let fragments = report["fragments"].as_array().unwrap();
        assert_eq!(fragments.len(), 3);
        assert_eq!(fragments[1]["status"], "opaque");
        assert_eq!(fragments[2]["il"], "LD M1");
        assert_eq!(fragments[2]["offset"], 10);
    }
}
