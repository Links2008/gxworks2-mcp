use crate::{
    project::{text_field, word, Project},
    tokens::tokens,
    Result,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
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
    fn child(&mut self) -> Result<&'a [u8]> {
        self.expect(1)?;
        let n = self.u()?;
        let mut c = Reader::new(self.take(n)?);
        c.expect(n)?;
        c.expect(1)?;
        c.expect(12)?;
        c.expect(0)?;
        c.expect(0xffff_ffff)?;
        let body = &c.raw[c.pos..];
        body_il(body)?;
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
    let (inst, _, fail) = tokens(body, "FX3U", "utf-8");
    if fail.as_deref() != Some("stream ended without END/FEND") {
        return Err(fail.unwrap_or_else(|| "SFC 子程序片段包含程序结束指令".into()));
    }
    Ok(inst.iter().map(|i| i.il()).collect::<Vec<_>>().join("\n"))
}
pub struct SfcAction {
    pub name: String,
    pub zooms: Vec<String>,
    pub body: Vec<u8>,
}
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
        if zooms.insert(key, r.child()?).is_some() {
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
        for _ in 0..r.count()? {
            r.expect(0)?;
            let key = r.name()?;
            body.extend_from_slice(zooms.get(&key).ok_or("SFC 动作限定词或绑定未知")?);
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
                    body: r.child()?.to_vec(),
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
    let src = source(raw)?;
    let graph = src.graph.as_slice();
    let actions = src
        .actions
        .iter()
        .map(|(&n, a)| Ok((n, body_il(&a.body)?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let transitions = src
        .transitions
        .iter()
        .map(|(&n, t)| Ok((n, body_il(&t.body)?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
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
                steps.push(json!({"number":number,"action":action,"state":(!single).then(||format!("S{action}")),
                    "initial":tag[3]==28,"il":actions.get(&action).ok_or("SFC 图形动作绑定错误")?}));
            }
            [5, 108, 2, 4 | 29 | 30 | 5 | 6, 5] => {
                if current.is_none() || (trans.is_some() && !has_target) {
                    return Err("SFC 转移所属步骤不明确".into());
                }
                let t = g.operand(0x99)?;
                if !seen_edges.insert(t) {
                    return Err("SFC 转移引用重复".into());
                }
                trans = Some(t);
                has_target = false;
                if tag[3] == 6 {
                    diagnostics.push(json!({"code":"MULTI_TARGET_TRANSITION","transition":t,"record":"056c020605","offset":offset,"semanticsVerified":false}))
                }
            }
            [5, 98, 2, 0, 5] => {
                let src = current.ok_or("SFC 跳转缺少步骤")?;
                let t = trans.ok_or("SFC 跳转缺少条件")?;
                let target = g.operand(0x98)?;
                edges.push(json!({"source":src,"transition":t,"target":target,"whenIl":transitions.get(&t).ok_or("SFC 转移绑定错误")?}));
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
    Ok(
        json!({"scanBlock":scan,"topologyVerified":diagnostics.is_empty(),"diagnostics":diagnostics,"steps":steps,"transitions":edges}),
    )
}
pub fn read_project(path: &str) -> Result<Value> {
    let start = Instant::now();
    let mut p = Project::open(path)?;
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
            p.payload(&e).and_then(|raw| block(&raw))
        } else {
            Err("程序的读取权限受限或未确认".into())
        };
        blocks.push(match result {
            Ok(mut v) => {
                v["name"] = json!(e.name);
                v["decoded"] = json!(true);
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
