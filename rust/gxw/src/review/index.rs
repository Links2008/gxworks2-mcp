use super::*;
use gx_author::{self as author, canonical_device, Instruction, Rung};
use std::collections::BTreeMap;

type Sites = BTreeMap<String, Vec<Value>>;
pub(super) struct Program {
    pub block: usize,
    pub part: usize,
    pub instructions: Vec<Instruction>,
    pub lines: Vec<usize>,
    pub sites: Sites,
    pub logic: std::result::Result<Vec<Rung>, String>,
}
impl Program {
    // Every consumer uses the decoded operand widths and index sites. A display
    // expression such as "D0 > K1" cannot distinguish LD> from LDD>.
    pub fn sites_by_instruction(&self) -> Vec<Vec<(&String, &Value)>> {
        let mut rows = vec![vec![]; self.instructions.len()];
        for (key, sites) in &self.sites {
            for site in sites {
                rows[site["rung"].as_u64().unwrap() as usize].push((key, site));
            }
        }
        rows
    }
}
#[derive(Default)]
pub(super) struct Index {
    pub programs: Vec<Program>,
    pub sites: Sites,
    pub comments: BTreeMap<String, String>,
    pub warnings: Vec<Value>,
    count: usize,
}
impl Index {
    fn insert(&mut self, key: String, row: Value) -> Result<()> {
        self.count += 1;
        if self.count > 200_000 {
            return Err("工程交叉引用超过 200000 条，请拆分工程分析".into());
        }
        self.sites.entry(key).or_default().push(row);
        Ok(())
    }
    pub fn new(scan: &mut Scan) -> Result<Self> {
        let mut out = Self::default();
        let cpu = &scan.project.cpu;
        for (bi, b) in scan.blocks.iter().enumerate() {
            for node in &b.graph {
                if let Some(state) = node["state"].as_str() {
                    out.insert(state.into(),json!({"blockId":b.entry.id,"block":b.entry.name,"section":format!("action:{}",node["action"]),"step":node["number"],"kind":"binding","topologyVerified":b.topology}))?;
                }
            }
            for (pi, part) in b.parts.iter().enumerate() {
                if b.format == "ST" {
                    let lines = st::line_list(&part.text);
                    let mut error = None;
                    st::visit_identifiers(&lines, |token, line, column| {
                        if error.is_none() {
                            if let Some(key) = canonical_device(token) {
                                error=out.insert(key,json!({"kind":"lexical","token":token,"blockId":b.entry.id,"block":b.entry.name,"section":part.section,"line":line,"column":column})).err();
                            }
                        }
                    });
                    if let Some(e) = error {
                        return Err(e);
                    }
                    out.warnings
                        .push(json!({"blockId":b.entry.id,"code":"st_lexical_only"}));
                    continue;
                }
                let mut instructions = vec![];
                let mut lines = vec![];
                let mut parse_error = false;
                for (i, text) in part.text.lines().enumerate() {
                    match author::parse_instruction(text) {
                        Ok(Some(ins)) => {
                            if matches!(
                                author::fx::base(&ins.op),
                                "BMOV" | "FMOV" | "DFMOV" | "FROM" | "TO" | "DFROM" | "DTO"
                            ) && author::fx::block_count(&ins).is_none()
                            {
                                out.warnings.push(json!({"blockId":b.entry.id,"section":part.section,"line":i+1,"code":"dynamic_range"}));
                            }
                            lines.push(i + 1);
                            instructions.push(ins)
                        }
                        Ok(None) => {}
                        Err(reason) => {
                            parse_error = true;
                            out.warnings.push(json!({"blockId":b.entry.id,"section":part.section,"line":i+1,"reason":reason,"code":"invalid_instruction"}));
                        }
                    }
                }
                if instructions.is_empty() {
                    continue;
                }
                if author::has_unreachable_code(&instructions) {
                    let count = author::scan_program(&instructions).len();
                    out.warnings.push(json!({"blockId":b.entry.id,"section":part.section,
                        "line":lines[count-1],"code":"code_after_end","ignoredInstructions":instructions.len()-count}));
                    instructions.truncate(count);
                    lines.truncate(count);
                }
                let sites = match author::usage(&instructions, false, cpu) {
                    Ok(s) => s,
                    Err(reason) => {
                        out.warnings.push(json!({"blockId":b.entry.id,"section":part.section,"reason":reason,"code":"range_limit"}));
                        continue;
                    }
                };
                for (key, rows) in &sites {
                    for src in rows {
                        let i = src["rung"].as_u64().ok_or("invalid reference")? as usize;
                        let mut row = src.clone();
                        let obj = row.as_object_mut().ok_or("invalid reference")?;
                        obj.remove("rung");
                        obj.insert("block".into(), json!(b.entry.name));
                        obj.insert("blockId".into(), json!(b.entry.id));
                        obj.insert("section".into(), json!(part.section));
                        obj.insert("line".into(), json!(lines[i]));
                        obj.insert("prefixOnly".into(), json!(part.partial));
                        if !author::reference_direction_known(&instructions[i].op)
                            && row.get("bufferScope").is_none()
                        {
                            row["kind"] = "unknown".into();
                        }
                        out.insert(key.clone(), row)?;
                    }
                }
                let logic = if parse_error || part.partial {
                    Err("残缺片段不可作为完整回路求值".into())
                } else if instructions.len() > 8192 {
                    Err("回路求值超过 8192 条指令".into())
                } else {
                    author::build_logic(&instructions, cpu.starts_with("FX"))
                };
                out.programs.push(Program {
                    block: bi,
                    part: pi,
                    instructions,
                    lines,
                    sites,
                    logic,
                });
            }
        }
        if out.sites.values().flatten().any(|s| s["indexed"] == true) {
            out.warnings.push(json!({"code":"variable_index","reason":"变址引用只列基址和索引，运行时地址未确定"}));
        }
        if out.sites.values().flatten().any(|s| s["kind"] == "unknown") {
            out.warnings.push(json!({"code":"unknown_direction"}));
        }
        if out
            .sites
            .values()
            .flatten()
            .any(|s| s["bufferScope"] == "head_only")
        {
            out.warnings.push(json!({"code":"serial_buffer_head_only","reason":"RS/RS2 只标注收发首地址，字节打包方式须结合运行时模式核对"}));
        }
        let comments = scan.project.comments();
        for (k, v) in comments["comments"].as_object().into_iter().flatten() {
            if let (Some(key), Some(value)) = (canonical_device(k), v.as_str()) {
                if !value.trim().is_empty() {
                    out.comments.insert(key, value.into());
                }
            }
        }
        Ok(out)
    }
    pub fn summary(&self, scan: &Scan) -> Value {
        let mut out = scan.summary();
        out["indexedDevices"] = json!(self.sites.len());
        out["indexWarnings"] = json!(self.warnings);
        out["coverage"]["hasIndexGaps"] =
            json!(!self.warnings.is_empty() || out["coverage"]["complete"] != true);
        out["referenceScope"]="static operands and SFC bindings; ST lexical only; no runtime address or label resolution".into();
        out
    }
    pub fn xref(&self, scan: &Scan, args: &Value) -> Result<Value> {
        let filter = optional_str(args, "device")?
            .map(|s| canonical_device(s.trim()).ok_or("无法识别软元件地址"))
            .transpose()?;
        let mut result = self.summary(scan);
        let (start, limit) = page_settings(args)?;
        let mut total = 0;
        let mut kinds = BTreeMap::new();
        let mut rows = vec![];
        for (key, sites) in &self.sites {
            if filter.as_ref().is_some_and(|s| s != key) {
                continue;
            }
            for site in sites {
                *kinds
                    .entry(site["kind"].as_str().unwrap_or("unknown"))
                    .or_insert(0) += 1;
                if total >= start && rows.len() < limit {
                    let mut row = site.clone();
                    row["device"] = json!(key);
                    row["deviceComment"] = json!(self.comments.get(key));
                    rows.push(row);
                }
                total += 1;
            }
        }
        result["device"] = json!(filter);
        result["counts"] = json!(kinds);
        result["references"] = json!(rows);
        page(&mut result, total, start, limit);
        Ok(result)
    }
}
