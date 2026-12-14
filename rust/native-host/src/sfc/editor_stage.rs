//! Source preparation for the registered editor. MAIN.res is never written here.
use super::{byte_field, BodyEdit, BodyKind, Graph, Result, SCAN, SFC_POUS};
use crate::project;
use gxw_reader::{
    project::{sha, Project},
    sfc,
};
use serde_json::Value;
use std::{fs, path::Path};

fn operand(bytes: &mut Vec<u8>, kind: u8, n: u16) {
    if let Ok(small) = u8::try_from(n) {
        bytes.extend_from_slice(&[4, kind, small, 4]);
    } else {
        let [lo, hi] = n.to_le_bytes();
        bytes.extend_from_slice(&[5, kind, lo, hi, 5]);
    }
}

fn diagram(layout: &Graph) -> Vec<u8> {
    let mut data = Vec::new();
    for (step, state) in layout.states.iter().enumerate() {
        data.extend_from_slice(&[5, 108, 4, if step == 0 { 28 } else { 20 }, 5]);
        operand(&mut data, 0x98, step as u16);
        operand(&mut data, 0x98, *state);
        let links: Vec<_> = layout
            .edges
            .iter()
            .filter(|(from, _, _)| *from == step)
            .collect();
        for &(_, transition, to) in &links {
            let jump = *to != step + 1;
            let kind = match (links.len(), jump) {
                (1, false) => 4,
                (1, true) => 29,
                (_, false) => 5,
                (_, true) => 30,
            };
            data.extend_from_slice(&[5, 108, 2, kind, 5]);
            operand(&mut data, 0x99, *transition as u16);
            data.extend_from_slice(&[5, 98, 2, 0, 5]);
            operand(
                &mut data,
                0x98,
                if jump { layout.states[*to] } else { *to as u16 },
            );
        }
        data.extend_from_slice(&[5, 108, 1, 10, 5]);
    }
    data
}

fn word(out: &mut Vec<u8>, n: usize) {
    out.extend_from_slice(&(n as u32).to_le_bytes());
}

fn child(out: &mut Vec<u8>, body: &[u8]) {
    for value in [
        1,
        body.len() + 20,
        body.len() + 20,
        1,
        12,
        0,
        u32::MAX as usize,
    ] {
        word(out, value);
    }
    out.extend_from_slice(body);
    word(out, 1);
}

fn identifier(out: &mut Vec<u8>, seed: &str, kind: &str, index: usize) {
    let id = sha(format!("{seed}/{kind}/{index}").as_bytes());
    word(out, 33);
    for c in id[..32].encode_utf16().chain(Some(0)) {
        out.extend_from_slice(&c.to_le_bytes());
    }
}

fn rebuild(raw: &[u8], plan: &Value, graph: &[u8], encoding: &str) -> Result<Vec<u8>> {
    let src = sfc::source_encoded(raw, encoding)?;
    let mut out = src.header;
    let end = out.len();
    out[end - 4..].fill(0);
    let size = 16 + graph.len() + src.cache.len();
    for value in [240, size, size, 0, 0, 4 + graph.len()] {
        word(&mut out, value);
    }
    out.extend_from_slice(graph);
    out.extend_from_slice(&src.cache);
    let seed = sha(raw);
    let numbers = plan["actionNumbers"].as_array().ok_or("缺少动作清单")?;
    let bodies = plan["bodies"].as_array().ok_or("缺少程序体")?;
    let (actions, transitions) = bodies
        .split_at_checked(numbers.len())
        .ok_or("动作清单与程序体数量不一致")?;
    word(&mut out, actions.len());
    for (i, row) in actions.iter().enumerate() {
        identifier(&mut out, &seed, "zoom", i);
        child(&mut out, &byte_field(&row["body"])?);
    }
    word(&mut out, actions.len());
    for (i, number) in numbers.iter().enumerate() {
        identifier(&mut out, &seed, "action", i);
        word(&mut out, number.as_u64().ok_or("动作编号无效")? as usize);
        word(&mut out, 1);
        word(&mut out, 0);
        identifier(&mut out, &seed, "zoom", i);
        word(&mut out, 1);
    }
    word(&mut out, transitions.len());
    for (i, row) in transitions.iter().enumerate() {
        identifier(&mut out, &seed, "transition", i);
        let id = row["number"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .ok_or("转移编号无效")?;
        if row["kind"] != "transition" || usize::from(id) != i {
            return Err("转移登记与图形顺序不一致".into());
        }
        word(&mut out, usize::from(id));
        child(&mut out, &byte_field(&row["body"])?);
    }
    out.extend_from_slice(&src.tail);
    Ok(out)
}

pub(super) fn stage(
    original: &[u8],
    staged: &Path,
    edit: Option<&BodyEdit>,
    layout: Option<&Graph>,
    blocks: &[Value],
) -> Result<Vec<u8>> {
    let mut source = Project::from_bytes("input.gxw", original.to_vec())?;
    let order = sfc::task_order(&mut source)?;
    if layout.is_some() && order != SFC_POUS {
        return Err("新图形需要标准双块任务顺序".into());
    }
    let mut expected = vec![5, 108, 1, 0, 5];
    let mut history = project::stream(&mut source.outer, "history.xml")?;
    for (index, name) in order.iter().enumerate() {
        let entry = source
            .entries
            .iter()
            .find(|e| !e.scrap && &e.name == name)
            .cloned()
            .ok_or("缺少 SFC 源码登记")?;
        let mut raw = source.payload(&entry)?;
        let next = if let Some(edit) = edit.filter(|e| e.block == *name) {
            let body = edit
                .replacement
                .as_ref()
                .map(|s| byte_field(&Value::String(s.clone())))
                .transpose()?;
            let graph = edit.jump.as_ref().map(|jump| jump.graph.as_slice());
            Some(sfc::editor_candidate(
                &raw,
                edit.kind == BodyKind::Action,
                edit.number,
                body.as_deref(),
                graph,
                &source.encoding,
            )?)
        } else if let Some(layout) = layout {
            let tokens = if index == 0 {
                diagram(layout)
            } else {
                byte_field(&Value::from(SCAN))?
            };
            Some(rebuild(
                &raw,
                blocks.get(index).ok_or("SFC 重建块缺失")?,
                &tokens,
                &source.encoding,
            )?)
        } else {
            None
        };
        if let Some(new) = next {
            let view = sfc::block_with_encoding(&new, &source.encoding)?;
            if view["topologyVerified"] != true {
                return Err("候选 SFC 图形未通过核对".into());
            }
            if let Some(plan) = layout.filter(|_| index == 0) {
                let steps = view["steps"].as_array().ok_or("缺少步骤")?;
                let edges = view["transitions"].as_array().ok_or("缺少转移")?;
                if steps.len() != plan.states.len()
                    || edges.len() != plan.edges.len()
                    || steps
                        .iter()
                        .zip(&plan.states)
                        .enumerate()
                        .any(|(i, (s, state))| {
                            s["number"] != i || s["action"] != *state || s["initial"] != (i == 0)
                        })
                    || edges.iter().zip(&plan.edges).any(|(e, &(from, n, to))| {
                        e["source"] != from || e["transition"] != n || e["target"] != to
                    })
                {
                    return Err("图形连接或状态与预览不一致".into());
                }
            }
            history = project::history(&history, &entry.id, &raw, &new)?;
            project::replace(&mut source.inner, &entry.id, &new)?;
            raw = new;
        }
        sfc::append_fx_block(&mut expected, index, &raw, &source.encoding)?;
    }
    expected.extend_from_slice(&[5, 108, 1, 1, 5, 3, 0x34, 3]);
    let inner = source.inner.into_inner().into_inner();
    project::replace(&mut source.outer, "_hdb", &inner)?;
    project::replace(&mut source.outer, "history.xml", &history)?;
    fs::write(staged, source.outer.into_inner().into_inner()).map_err(|e| e.to_string())?;
    Ok(expected)
}
