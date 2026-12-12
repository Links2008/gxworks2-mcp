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
    fn child(&mut self, require_decoded_body: bool) -> Result<&'a [u8]> {
        self.expect(1)?;
        let n = self.u()?;
        let mut c = Reader::new(self.take(n)?);
        c.expect(n)?;
        c.expect(1)?;
        c.expect(12)?;
        c.expect(0)?;
        c.expect(0xffff_ffff)?;
        let body = &c.raw[c.pos..];
        if require_decoded_body {
            body_il(body)?;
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
    decode_body(body, "utf-8").map_err(|failure| failure.reason)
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
    read_source(raw, true)
}

fn read_source(raw: &[u8], require_decoded_bodies: bool) -> Result<SfcSource> {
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
        if zooms
            .insert(key, r.child(require_decoded_bodies)?)
            .is_some()
        {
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
                    body: r.child(require_decoded_bodies)?.to_vec(),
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

pub(crate) fn block_with_encoding(raw: &[u8], encoding: &str) -> Result<Value> {
    let src = read_source(raw, false)?;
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
    let mut edge_sources = BTreeSet::new();
    for e in &edges {
        let target = e["target"].as_u64().unwrap() as usize;
        edge_sources.insert(e["source"].as_u64().unwrap() as usize);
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
    let (chart, operand) = describe_block(src, "utf-8", Some(transition))?;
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
    let number = u16::try_from(number).map_err(|_| "目标步引用超界")?;
    let width = operand.len() - 3;
    if width == 1 && number > u16::from(u8::MAX) {
        return Err("目标步引用超出当前跳转的编码宽度".into());
    }
    let mut graph = src.graph.clone();
    graph[operand.start + 2..operand.end - 1].copy_from_slice(&number.to_le_bytes()[..width]);
    Ok(RetargetedJump {
        previous_state,
        new_state,
        graph,
    })
}
pub fn read_project(path: &str) -> Result<Value> {
    let start = Instant::now();
    read_open(Project::open(path)?, start)
}

pub(crate) fn read_open(mut p: Project, start: Instant) -> Result<Value> {
    if p.cpu != "FX3U/FX3UC" {
        return Err("原生 SFC 读回目前核验 FX3U/FX3UC".into());
    }
    let permits = p.permissions()?;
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
                v["decoded"] = json!(v["sourceReadback"] != false);
                v
            }
            Err(err) => json!({"name":e.name,"decoded":false,"error":err}),
        });
    }
    if blocks.is_empty() {
        return Err("未发现可完整读取的原生 SFC 程序块".into());
    }
    let complete = blocks.iter().all(|b| b["decoded"] == true);
    Ok(
        json!({"ok":complete,"path":p.path,"cpu":p.cpu,"representation":"native-sfc-graph","blocks":blocks,
        "sourceReadback":complete,"computerUseCalls":0,"nativeProcessCount":0,"topologyVerified":blocks.iter().all(|b|b["topologyVerified"]==true),
        "runnable":false,"physicalPlcVerified":false,"readMs":start.elapsed().as_secs_f64()*1000.}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
