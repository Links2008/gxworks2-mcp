use crate::il::{contact, Ins, STRUCT};
use crate::Res;
use serde_json::{json, Value};

#[derive(Clone)]
pub struct Contact {
    /// Zero-based position in the original instruction stream, before any padding is skipped.
    pub instruction: usize,
    pub device: String,
    pub negated: bool,
    pub edge: Option<&'static str>,
    pub bits: u8,
}
#[derive(Clone)]
pub enum Node {
    Leaf(Contact),
    Join(bool, Vec<Node>),
    Inv(Box<Node>),
}
impl Node {
    pub fn series_contacts(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Inv(child) => child.series_contacts(),
            Self::Join(true, children) => children.iter().map(Self::series_contacts).sum(),
            Self::Join(false, children) => children
                .iter()
                .map(Self::series_contacts)
                .max()
                .unwrap_or(0),
        }
    }

    pub fn display(&self, ascii: bool) -> String {
        match self {
            Node::Leaf(c) => {
                let prefix = if !c.negated {
                    ""
                } else if ascii {
                    "/"
                } else {
                    "!"
                };
                let suffix = match c.edge {
                    Some("rising") => "^",
                    Some("falling") => "v",
                    _ => "",
                };
                let text = format!("{prefix}{}{suffix}", c.device);
                if ascii {
                    format!("[{text}]")
                } else {
                    text
                }
            }
            Node::Join(and, parts) => {
                let sep = match (*and, ascii) {
                    (true, true) => "----",
                    (true, false) => " & ",
                    _ => " | ",
                };
                let body = parts
                    .iter()
                    .map(|e| e.display(ascii))
                    .collect::<Vec<_>>()
                    .join(sep);
                if ascii && *and {
                    body
                } else {
                    format!("({body})")
                }
            }
            Node::Inv(n) => {
                if ascii {
                    format!("(INV ~{})", n.display(false))
                } else {
                    format!("~{}", n.display(false))
                }
            }
        }
    }
}
pub fn leaves(node: &Node, out: &mut Vec<Contact>) {
    match node {
        Node::Leaf(c) => out.push(c.clone()),
        Node::Inv(c) => leaves(c, out),
        Node::Join(_, children) => {
            for c in children {
                leaves(c, out)
            }
        }
    }
}
fn merge(left: Option<Node>, right: Node, and: bool) -> Node {
    match left {
        None => right,
        Some(Node::Join(k, mut children)) if and == k => {
            children.push(right);
            Node::Join(k, children)
        }
        Some(node) => Node::Join(and, vec![node, right]),
    }
}
#[derive(Clone)]
pub struct Rung {
    pub node: Option<Node>,
    pub ins: Ins,
    pub steps: (usize, usize),
}
pub fn build(p: &[Ins], fx: bool) -> Res<Vec<Rung>> {
    let p = crate::scan_program(p);
    let mut results = Vec::new();
    let mut block = None;
    let mut active = None;
    let mut saved = Vec::new();
    let mut mem = Vec::new();
    let mut invert = false;
    let mut emitted = false;
    let mut start = 0;
    for (i, ins, follows_stl) in crate::il::scan_steps(p) {
        let step = i + 1;
        let after = emitted;
        emitted = false;
        if let Some((group, suffix)) = contact(&ins.op) {
            if fx && follows_stl && !group.starts_with("LD") {
                return Err(format!("STL 后不能直接使用 {}，步号 {step}", ins.op));
            }
            let comparison = suffix.contains(['<', '>', '=']);
            if ins.args.len() < if comparison { 2 } else { 1 } {
                return Err(format!("{} 缺少操作数，步号 {step}", ins.op));
            }
            let name = if comparison {
                format!("{} {suffix} {}", ins.args[0], ins.args[1])
            } else {
                ins.args[0].clone()
            };
            let edge = match suffix {
                "P" => Some("rising"),
                "F" => Some("falling"),
                _ => None,
            };
            let mut node = Node::Leaf(Contact {
                instruction: i,
                device: name,
                negated: suffix == "I",
                edge,
                bits: if comparison && group.ends_with('D') && group != "LD" && group != "AND" {
                    32
                } else {
                    16
                },
            });
            if invert {
                node = Node::Inv(Box::new(node));
                invert = false;
            }
            if group.starts_with("LD") {
                if !after {
                    if let Some(old) = block.take() {
                        if fx && saved.len() + 2 > 8 {
                            return Err(format!("LD block depth exceeds 8 at step {step}"));
                        }
                        saved.push(old)
                    }
                }
                block = Some(node);
            } else {
                block = Some(merge(block.take(), node, group.starts_with("AND")))
            }
            continue;
        }
        match ins.op.as_str() {
            "STL" => {
                if !saved.is_empty() || !mem.is_empty() || (fx && block.is_some() && !after) {
                    return Err(format!("STL at step {step} with unjoined blocks"));
                }
                let state = Node::Leaf(Contact {
                    instruction: i,
                    device: ins.args.first().ok_or("STL 缺少状态号")?.clone(),
                    negated: false,
                    edge: None,
                    bits: 16,
                });
                active = Some(if fx && follows_stl {
                    merge(active.take(), state, true)
                } else {
                    state
                });
                block = None;
                continue;
            }
            "ANB" | "ORB" => {
                let (Some(left), Some(right)) = (saved.pop(), block.take()) else {
                    return Err(format!("{} at step {step} without two blocks", ins.op));
                };
                block = Some(Node::Join(ins.op == "ANB", vec![left, right]));
                continue;
            }
            "MPS" => {
                mem.push(block.clone());
                continue;
            }
            "MRD" => {
                block = mem
                    .last()
                    .ok_or_else(|| format!("MRD at step {step} without MPS"))?
                    .clone();
                continue;
            }
            "MPP" => {
                block = mem
                    .pop()
                    .ok_or_else(|| format!("MPP at step {step} without MPS"))?;
                continue;
            }
            "INV" => {
                if let Some(n) = block.take() {
                    block = Some(Node::Inv(Box::new(n)))
                } else {
                    invert = true
                }
                continue;
            }
            "RET" => {
                if fx && (!mem.is_empty() || (block.is_some() && !after)) {
                    return Err(format!("RET 前存在未完成的回路，步号 {step}"));
                }
                active = None
            }
            _ => {}
        }
        if !saved.is_empty() {
            return Err(format!("{} at step {step} with unjoined blocks", ins.op));
        }
        if ins.op == "END" && !after && block.is_some() {
            results.push(Rung {
                node: block.take(),
                ins: Ins::new("UNUSED", vec![]),
                steps: (start, i),
            });
        }
        emitted = !STRUCT.contains(&ins.op.as_str());
        let node = if emitted {
            match block.clone() {
                Some(b) => Some(merge(active.clone(), b, true)),
                None => active.clone(),
            }
        } else {
            block = None;
            None
        };
        results.push(Rung {
            node,
            ins: ins.clone(),
            steps: (start, i),
        });
        start = step;
        invert = false;
    }
    if !mem.is_empty() || (!emitted && (block.is_some() || !saved.is_empty())) {
        results.push(Rung {
            node: mem.pop().unwrap_or(block),
            ins: Ins::new("UNUSED", vec![]),
            steps: (start, p.len()),
        })
    }
    Ok(results)
}
pub fn views(rungs: &[Rung]) -> (String, String, Vec<Value>) {
    let mut ascii = Vec::new();
    let mut logic = Vec::new();
    let mut rows = Vec::new();
    for r in rungs {
        let ins = &r.ins;
        let expression = r.node.as_ref().map(|n| n.display(false));
        if ins.op == "UNUSED" {
            let msg = format!(
                "?? dangling logic: {}",
                expression.as_deref().unwrap_or("None")
            );
            ascii.push(msg.clone());
            logic.push(msg);
            rows.push(json!({"kind":"dangling","logic":expression}));
            continue;
        }
        let diagram = r
            .node
            .as_ref()
            .map(|n| n.display(true))
            .unwrap_or_else(|| "~~~~".into());
        let mut row = if ins.coil() {
            format!(
                "|{diagram}----({})---|",
                ins.args.first().map(String::as_str).unwrap_or("?")
            )
        } else {
            format!("|{diagram}----[{}]", ins.body())
        };
        if let Some(note) = &ins.note {
            row = format!("{row:<52}  // {note}")
        }
        ascii.push(row);
        logic.push(format!(
            "{}  ->  {}",
            expression.as_deref().unwrap_or("(always)"),
            ins.body()
        ));
        rows.push(json!({"kind":if ins.coil(){"output"}else{"instruction"},"mnemonic":ins.op,"device":ins.args.first(),"operands":ins.args,"logic":expression,"steps":r.steps,"comment":ins.note}))
    }
    (
        if ascii.is_empty() {
            "(empty program)".into()
        } else {
            ascii.join("\n")
        },
        logic.join("\n"),
        rows,
    )
}
