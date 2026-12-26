//! Read-only project analysis. Every result comes from a single immutable GXW image.
mod comm;
mod context;
mod explain;
mod fault;
mod flow;
mod index;
mod replay;
mod rtu;
use crate::{
    optional_str, page_settings,
    project::{Entry, Project, ST_CPUS},
    required, st, view, Result,
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

struct Part {
    section: String,
    text: String,
    partial: bool,
}
struct Block {
    entry: Entry,
    format: &'static str,
    parts: Vec<Part>,
    issues: Vec<Value>,
    topology: Option<bool>,
    graph: Vec<Value>,
}
impl Block {
    fn push(&mut self, section: String, text: &Value, partial: bool) {
        if let Some(s) = text.as_str() {
            self.parts.push(Part {
                section,
                text: s.to_owned(),
                partial,
            });
        }
    }
    fn read(&mut self, p: &mut Project) -> Result<()> {
        let e = &self.entry;
        let data = p.payload(e)?;
        if e.kind() == "pou" && ST_CPUS.contains(&p.cpu.as_str()) {
            if let Ok(text) = st::decode(&data) {
                self.format = "ST";
                self.parts.push(Part {
                    section: "source".into(),
                    text,
                    partial: false,
                });
                return Ok(());
            }
        }
        let d = view::decode(p, e, &data)?;
        if d["representation"] == "native-sfc-graph" {
            self.format = "SFC";
            self.topology = d["topologyVerified"].as_bool();
            if self.topology != Some(true) {
                self.issues
                    .push(json!({"code":"unverified_topology","details":d["diagnostics"]}));
            }
            // Multiple outgoing edges may refer to the same transition body.
            let mut seen = BTreeSet::new();
            for (list, id, field) in [
                ("steps", "action", "il"),
                ("transitions", "transition", "whenIl"),
            ] {
                for row in d[list].as_array().into_iter().flatten() {
                    let section = format!("{}:{}", id, row[id]);
                    let mut node = row.clone();
                    if let Some(o) = node.as_object_mut() {
                        o.remove(field);
                        o.remove("bodyRead");
                    }
                    self.graph.push(node);
                    if !seen.insert(section.clone()) {
                        continue;
                    }
                    if row[field].is_string() {
                        self.push(section, &row[field], false);
                        continue;
                    }
                    let body = &row["bodyRead"];
                    if let Some(fragments) = body["fragments"].as_array() {
                        for f in fragments {
                            let key = format!("{section}/child:{}", f["child"]);
                            let bad = f["status"] != "complete";
                            self.push(key.clone(), &f[if bad { "partialIl" } else { "il" }], bad);
                            if bad {
                                self.issue(&key, f)
                            }
                        }
                    } else {
                        self.push(section.clone(), &body["partialIl"], true);
                        self.issue(&section, body);
                    }
                }
            }
        } else {
            self.format = if e.kind() == "pou" {
                "IL"
            } else {
                "compiled-IL"
            };
            if d["decoded"] == true {
                self.push("program".into(), &d["il"], false);
                if d["literalWarnings"].is_array() {
                    self.issues.push(json!({"code":"literal_truncation","literalWarnings":d["literalWarnings"],"warning":d["warning"]}));
                }
            } else if let Some(failures) = d["failedNetworks"].as_array() {
                for (rows, bad) in [
                    (d["recoveredNetworks"].as_array(), false),
                    (Some(failures), true),
                ] {
                    for row in rows.into_iter().flatten() {
                        let key = format!("network:{}", row["networkIndex"]);
                        self.push(key.clone(), &row[if bad { "partialIl" } else { "il" }], bad);
                        if bad {
                            self.issue(&key, row)
                        }
                    }
                }
                self.parts.sort_by_key(|x| {
                    x.section
                        .split(':')
                        .nth(1)
                        .and_then(|s| s.parse::<usize>().ok())
                });
            } else {
                self.push("prefix".into(), &d["partialIl"], true);
                self.issue("program", &d);
            }
        }
        Ok(())
    }
    fn issue(&mut self, section: &str, row: &Value) {
        self.issues.push(json!({"code":"decode_stopped","section":section,
            "reason":row["stopReason"].as_str().or(row["error"].as_str()).unwrap_or("unknown body"),
            "recordOffset":row["recordOffset"],"offset":row["stopOffset"].as_u64().or(row["consumedBytes"].as_u64())}));
    }
    fn status(&self) -> &'static str {
        if self.issues.is_empty() {
            "complete"
        } else if self.issues[0]["code"] == "restricted" {
            "restricted"
        } else if self.parts.iter().any(|s| !s.text.is_empty()) {
            "partial"
        } else {
            "unreadable"
        }
    }
    fn meta(&self) -> Value {
        json!({"block":self.entry.name,"blockId":self.entry.id,"format":self.format,"status":self.status(),
            "topologyVerified":self.topology,"issues":self.issues,"sections":self.parts.len(),
            "lines":self.parts.iter().map(|p|p.text.lines().count()).sum::<usize>()})
    }
}

struct Scan {
    project: Project,
    blocks: Vec<Block>,
}
impl Scan {
    fn open(args: &Value) -> Result<Self> {
        let path = required(args, "path")?;
        if !Path::new(path)
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("gxw"))
        {
            return Err("请选择本地 .gxw 文件".into());
        }
        let metadata = std::fs::metadata(path).map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.len() > 256 * 1024 * 1024 {
            return Err("请选择不超过 256 MiB 的本地 GXW 文件".into());
        }
        let mut project = Project::open(path)?;
        if optional_str(args, "source_sha256")?
            .is_some_and(|s| !s.eq_ignore_ascii_case(&project.fingerprint))
        {
            return Err("source_changed: 工程指纹已变化，请重新扫描".into());
        }
        let permits = project.permissions()?;
        let mut entries: Vec<_> = project
            .entries
            .iter()
            .filter(|e| view::is_program(e))
            .cloned()
            .collect();
        // The compiler also emits MAIN.res. Never count the same logic twice or
        // use stale compiled bytes to fill a hole in protected/broken source.
        if entries.iter().any(|e| e.kind() == "pou") {
            entries.retain(|e| e.kind() == "pou");
        }
        if entries.is_empty() {
            return Err("未找到活动程序块".into());
        }
        let mut blocks = Vec::new();
        for entry in entries {
            let mut b = Block {
                entry,
                format: "unknown",
                parts: vec![],
                issues: vec![],
                topology: None,
                graph: vec![],
            };
            if !permits.contains(&b.entry.id) {
                b.issues
                    .push(json!({"code":"restricted","reason":"未确认程序读取权限"}));
            } else if let Err(reason) = b.read(&mut project) {
                b.issues.push(json!({"code":"unreadable","reason":reason}));
            }
            blocks.push(b);
        }
        Ok(Self { project, blocks })
    }
    fn summary(&self) -> Value {
        let n = self
            .blocks
            .iter()
            .filter(|b| b.status() == "complete")
            .count();
        json!({"ok":true,"readOnly":true,"project":self.project.name,"cpu":self.project.cpu,
            "sourceSha256":self.project.fingerprint,"scope":if self.blocks[0].entry.kind()=="pou"{"active-pou"}else{"compiled-only"},
            "coverage":{"totalBlocks":self.blocks.len(),"completeBlocks":n,"incompleteBlocks":self.blocks.len()-n,
                "complete":n==self.blocks.len()},"blocks":self.blocks.iter().map(Block::meta).collect::<Vec<_>>()})
    }
    fn lines(&self, args: &Value) -> Result<Value> {
        let filter = optional_str(args, "block")?;
        let mut result = self.summary();
        let (start, limit) = page_settings(args)?;
        let mut rows = vec![];
        let mut total = 0usize;
        let mut matched = false;
        for b in &self.blocks {
            if filter.is_some_and(|s| s != b.entry.id && !s.eq_ignore_ascii_case(&b.entry.name)) {
                continue;
            }
            matched = true;
            for part in &b.parts {
                for (index, text) in part.text.lines().enumerate() {
                    if total >= start && rows.len() < limit {
                        rows.push(
                            json!({"blockId":b.entry.id,"block":b.entry.name,"section":part.section,
                            "line":index+1,"prefixOnly":part.partial,"text":text}),
                        );
                    }
                    total += 1;
                }
            }
        }
        if !matched {
            return Err("找不到指定的活动程序块".into());
        }
        result["lines"] = json!(rows);
        page(&mut result, total, start, limit);
        Ok(result)
    }
}
fn page(result: &mut Value, total: usize, start: usize, limit: usize) {
    let end = start.saturating_add(limit);
    result["total"] = json!(total);
    result["nextStart"] = json!((end < total).then_some(end));
}
pub fn comm_diagnose(args: &Value) -> Result<Value> {
    rtu::run(&mut Scan::open(args)?, args)
}
pub fn dataflow(args: &Value) -> Result<Value> {
    flow::run(&mut Scan::open(args)?, args)
}
pub fn timing_data(args: &Value) -> Result<Value> {
    let mut scan = Scan::open(args)?;
    replay::analyze(&mut scan, args, true)
}
pub(super) fn run(name: &str, args: &Value) -> Result<Value> {
    let mut scan = Scan::open(args)?;
    match name {
        "gx_project_scan" => scan.lines(args),
        "gx_project_xref" => index::Index::new(&mut scan)?.xref(&scan, args),
        "gx_project_explain" => explain::run(&mut scan, args),
        "gx_fault_replay" => replay::run(&mut scan, args),
        "gx_project_context" => context::run(&mut scan, args),
        "gx_comm_review" => comm::run(&mut scan, args),
        "gx_fault_trace" => fault::run(&mut scan, args),
        _ => Err("unknown review tool".into()),
    }
}
