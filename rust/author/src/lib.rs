mod analysis;
pub mod context;
pub mod csvio;
mod diagnose;
mod edits;
pub mod fx;
mod handover;
mod il;
mod logic;
mod production;
mod safety;
mod sfc;
mod validate;
pub mod workspace;
pub use diagnose::evaluate_transition;
pub use diagnose::{
    diagnose as diagnose_snapshot, point as snapshot_point, point_for, q_layout, sample_layout,
};
pub use edits::InstructionIndex;
pub use handover::EvidenceStore;
pub use il::compile as rung_instructions;
pub use il::parse as parse_il;
pub use il::parse_line as parse_instruction;
pub use logic::{build as build_logic, leaves as logic_contacts, Node as LogicNode, Rung};
pub use validate::canonical as canonical_device;
pub fn reference_direction_known(op: &str) -> bool {
    let op = fx::base(op);
    is_contact(op)
        || il::action(op).is_some()
        || fx::sequential(op)
        || matches!(
            op,
            "STL"
                | "OUT"
                | "SET"
                | "RST"
                | "PLS"
                | "PLF"
                | "INC"
                | "DEC"
                | "DINC"
                | "DDEC"
                | "FMOV"
                | "BMOV"
                | "DFMOV"
                | "ZRST"
                | "FROM"
                | "DFROM"
                | "TO"
                | "DTO"
                | "CMP"
                | "DCMP"
                | "ZCP"
                | "DZCP"
        )
}
pub use il::Ins as Instruction;
pub fn is_contact(op: &str) -> bool {
    il::contact(op).is_some()
}
use serde_json::{json, Value};
pub use sfc::compile as compile_stl;
use std::{collections::BTreeMap, path::PathBuf};
pub use validate::address as device_address;
pub use validate::validate as validate_instructions;
pub use workspace::Workspace;
pub fn logic_instructions(condition: &Value) -> Result<Vec<Instruction>, String> {
    let mut output = Vec::new();
    il::emit("LD", condition, &mut output, 0)?;
    Ok(output)
}
type Res<T> = Result<T, String>;

/// Parse exactly one authoring form, then reject any model/logic validation errors.
pub fn checked_ladder(
    il: &str,
    rungs: Option<&[Value]>,
    cpu: &str,
) -> Result<Vec<Instruction>, String> {
    let (program, validation) = validate_ladder_input(il, rungs, cpu)?;
    if validation["ok"] != true {
        return Err(format!("程序校验失败：{validation}"));
    }
    Ok(program)
}

/// Exact project identities returned by GX Works2. No prefix matching for writes.
pub fn native_ladder_group(cpu: &str) -> Option<&'static str> {
    match cpu.trim().to_ascii_uppercase().as_str() {
        "FX3U" | "FX3UC" | "FX3U/FX3UC" => Some("FX3U/FX3UC"),
        "FX2N" | "FX2NC" | "FX2N/FX2NC" => Some("FX2N/FX2NC"),
        "FX3G" | "FX3GC" | "FX3GA" | "FX3GE" | "FX3G/FX3GC" => Some("FX3G"),
        "Q03UDV" => Some("Q03UDV"),
        "Q04UDV" => Some("Q04UDV"),
        "Q06UDV" => Some("Q06UDV"),
        "Q13UDV" => Some("Q13UDV"),
        "Q26UDV" => Some("Q26UDV"),
        _ => None,
    }
}

pub fn native_fx_group(cpu: &str) -> Option<&'static str> {
    native_ladder_group(cpu).filter(|g| g.starts_with("FX"))
}

/// A conservative common subset for the additional model groups.
/// Applied to creation, existing-source review, and patch operations.
pub fn check_native_subset(program: &[Instruction], cpu: &str) -> Res<()> {
    let group = native_ladder_group(cpu).ok_or("未支持的原生梯形图型号")?;
    if group == "FX3U/FX3UC" {
        return Ok(());
    }
    let q = group.starts_with('Q');
    for ins in program {
        if q && ins.note.is_some() {
            return Err("Q 系列暂不写入行注释".into());
        }
        if (q && ins.op == "INV")
            || !matches!(
                ins.op.as_str(),
                "LD" | "LDI"
                    | "AND"
                    | "ANI"
                    | "OR"
                    | "ORI"
                    | "OUT"
                    | "SET"
                    | "RST"
                    | "ANB"
                    | "ORB"
                    | "MPS"
                    | "MRD"
                    | "MPP"
                    | "INV"
                    | "MOV"
                    | "INC"
                    | "END"
            )
        {
            return Err(format!("{cpu} 尚未验证指令 {}", ins.op));
        }
        for (slot, arg) in ins.args.iter().enumerate() {
            let upper = arg.to_ascii_uppercase();
            let invalid = || format!("{cpu} 基础梯形图不支持 {} 的操作数 {}", ins.op, arg);
            if q && upper == "SM400"
                && slot == 0
                && matches!(ins.op.as_str(), "LD" | "LDI" | "AND" | "ANI" | "OR" | "ORI")
            {
                continue;
            }
            let (first, digits) = upper.split_at_checked(1).ok_or_else(invalid)?;
            let allowed = match (ins.op.as_str(), slot) {
                ("MOV", 0) => matches!(first, "K" | "D"),
                ("MOV", 1) | ("INC", 0) => first == "D",
                ("OUT", 1) => first == "K",
                ("OUT", 0) if ins.args.len() == 2 => matches!(first, "T" | "C"),
                ("RST", 0) => matches!(first, "M" | "Y" | "T" | "C"),
                ("OUT" | "SET", 0) => matches!(first, "M" | "Y"),
                ("LD" | "LDI" | "AND" | "ANI" | "OR" | "ORI", 0) => {
                    matches!(first, "X" | "Y" | "M" | "T" | "C")
                }
                _ => false,
            };
            if !allowed || (q && matches!(first, "T" | "C")) {
                return Err(invalid());
            }
            if q && matches!(first, "X" | "Y") {
                if u16::from_str_radix(digits, 16).map_err(|_| invalid())? > 0xfff {
                    return Err(invalid());
                }
                continue;
            }
            if first == "K" {
                let n = digits.parse::<i16>().map_err(|_| invalid())?;
                if ins.op == "OUT" && n <= 0 {
                    return Err(invalid());
                }
            } else {
                let n = digits.parse::<u16>().map_err(|_| invalid())?;
                if matches!(first, "X" | "Y") {
                    let index = u16::from_str_radix(digits, 8).map_err(|_| invalid())?;
                    if index >= if group == "FX2N/FX2NC" { 184 } else { 128 } {
                        return Err(invalid());
                    }
                }
                if (first == "M"
                    && n >= 1536
                    && !(!q
                        && n == 8000
                        && matches!(ins.op.as_str(), "LD" | "LDI" | "AND" | "ANI" | "OR" | "ORI")))
                    || (first == "D" && n >= 8000)
                    || (first == "C" && n >= 200)
                    || (first == "T" && n >= 200)
                {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}

pub fn validate_ladder_input(
    il: &str,
    rungs: Option<&[Value]>,
    cpu: &str,
) -> Res<(Vec<Instruction>, Value)> {
    native_ladder_group(cpu).ok_or("未支持的原生梯形图型号")?;
    let has_il = !il.trim().is_empty();
    let has_rungs = rungs.is_some_and(|items| !items.is_empty());
    if has_il == has_rungs {
        return Err("pass exactly one non-empty il or rungs input".into());
    }
    let p = if has_il {
        il::parse(il)?
    } else {
        il::compile(rungs.unwrap())?
    };
    let validation = validate::validate(&p, cpu);
    if validation["ok"] == true {
        check_native_subset(&p, cpu)?;
    }
    Ok((p, validation))
}

pub fn ladder_preview(program: &[Instruction], start: usize, limit: usize) -> Res<Value> {
    let rungs = logic::build(program, true)?;
    let contacts: Vec<_> = rungs
        .iter()
        .map(|rung| rung.node.as_ref().map_or(0, logic::Node::series_contacts))
        .collect();
    let total = rungs.len();
    let start = start.min(total);
    let end = start.saturating_add(limit).min(total);
    let (diagram, _, mut page) = logic::views(&rungs[start..end]);
    for (offset, row) in page.iter_mut().enumerate() {
        let index = start + offset;
        row["number"] = json!(index + 1);
        row["output"] = json!(rungs[index].ins.body());
        row["seriesContacts"] = json!(contacts[index]);
    }
    let device_count = il::devices(program)
        .iter()
        .filter(|s| {
            !s.starts_with('H')
                && !s
                    .strip_prefix('K')
                    .is_some_and(|v| v.parse::<i32>().is_ok())
        })
        .count();
    let mut preview = json!({"summary":{"instructions":program.len(),"rungs":total,"devices":device_count,
        "annotatedRungs":rungs.iter().filter(|rung| rung.ins.note.is_some()).count(),
        "maxSeriesContacts":contacts.iter().copied().max().unwrap_or(0),
        "longRungs":contacts.iter().filter(|&&count| count > 4).count()},
        "range":[start, end],"nextStart":(end < total).then_some(end),"rungs":page,"diagram":diagram});
    if program.iter().any(|i| i.op == "STL") {
        let mut joins = Vec::new();
        for (line, ins) in program.iter().enumerate() {
            if ins.op == "STL" && (line == 0 || program[line - 1].op != "STL") {
                let states: Vec<_> = program[line..]
                    .iter()
                    .take_while(|x| x.op == "STL")
                    .filter_map(|x| x.args.first())
                    .collect();
                if states.len() > 1 {
                    joins.push(json!({"line":line+1,"allOf":states}));
                }
            }
        }
        preview["sequence"] = json!({"language":"STL/RET","joins":joins,"stepCount":program.iter().filter(|i|i.op=="STL").count()});
    }
    Ok(preview)
}

pub const TOOLS: &[&str] = &[
    "gx_sfc_preview",
    "gx_program_prepare",
    "gx_program_create",
    "gx_program_add_rungs",
    "gx_program_replace",
    "gx_program_read",
    "gx_program_validate",
    "gx_program_export",
    "gx_program_import_csv",
    "gx_program_export_csv",
    "gx_project_list",
    "gx_device_usage",
    "gx_where_used",
    "gx_trace_device",
    "gx_lint_program",
    "gx_safety_audit",
    "gx_io_table_check",
    "gx_baseline_drift",
    "gx_diagnose_output",
    "gx_change_impact",
    "gx_handover_export",
    "gx_handover_verify",
    "gx_program_slice",
    "gx_program_patch",
];
fn text<'a>(v: &'a Value, k: &str, default: &'a str) -> Res<&'a str> {
    v.get(k)
        .map(|x| x.as_str().ok_or_else(|| format!("{k} must be a string")))
        .unwrap_or(Ok(default))
}
fn boolean(v: &Value, k: &str, default: bool) -> Res<bool> {
    v.get(k)
        .map(|x| x.as_bool().ok_or_else(|| format!("{k} must be a boolean")))
        .unwrap_or(Ok(default))
}
pub fn call(name: &str, args: &Value) -> Option<Res<Value>> {
    if !TOOLS.contains(&name) {
        return None;
    }
    match current_workspace() {
        Ok(ws) => ws.call(name, args),
        Err(e) => Some(Err(e)),
    }
}
pub fn current_workspace() -> Result<Workspace, String> {
    let root = std::env::var_os("GXWORKS2_MCP_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(|h| PathBuf::from(h).join(".gxworks2-mcp"))
        });
    root.map(Workspace::new)
        .ok_or_else(|| "workspace not configured".into())
}
impl Workspace {
    pub fn export_file_handover(
        &self,
        name: &str,
        output: &str,
        source: &Value,
        selection: &Value,
    ) -> Res<Value> {
        let _lock = self.read_lock(name)?;
        let (cpu, program) = self.program(name)?;
        let rungs = logic::build(&program, cpu.to_ascii_uppercase().starts_with("FX"))?;
        let sites = usage(&program, false, &cpu)?;
        handover::export(
            self,
            name,
            &cpu,
            &program,
            &rungs,
            &sites,
            output,
            Some(source),
            selection,
        )
    }

    pub fn program_version(&self, name: &str) -> Res<(String, String)> {
        use sha2::{Digest, Sha256};
        let _lock = self.read_lock(name)?;
        let (cpu, p) = self.program(name)?;
        if p.is_empty() {
            return Err("程序源文件为空，不能绑定仿真验证版本".into());
        }
        Ok((cpu, format!("{:x}", Sha256::digest(il::render(&p)))))
    }
    pub fn record_simulation(
        &self,
        name: &str,
        cpu: &str,
        version: &str,
        result: &mut Value,
    ) -> Res<()> {
        let stable = match self.program_version(name) {
            Ok((current, hash)) => current == cpu && version == hash,
            Err(e) => {
                result["archiveEvidenceId"] = Value::Null;
                result["archiveWarning"] = format!("验证后无法核对版本：{e}").into();
                return Ok(());
            }
        };
        let mut entry =
            json!({"result":result,"workspaceStable":stable,"programMatchVerified":false});
        handover::attach_receipt(self, name, cpu, version, "simulator_verify", &mut entry);
        for key in ["persisted", "archiveEvidenceId", "archiveWarning"] {
            if let Some(v) = entry.get(key) {
                result[key] = v.clone();
            }
        }
        Ok(())
    }
    pub fn diagnose_live(
        &self,
        args: &Value,
        sample: impl FnOnce(&[String]) -> Res<Value>,
    ) -> Res<Value> {
        let name = text(args, "name", "")?;
        let _lock = self.read_lock(name)?;
        let (cpu, p) = self.program(name)?;
        let rs = logic::build(&p, true)?;
        let sites = usage(&p, false, &cpu)?;
        let comments = self.comments(name)?;
        let mut req = args.clone();
        req["snapshot"] = json!({});
        let first = diagnose::diagnose(name, &cpu, &p, &rs, &sites, &comments, &req)?;
        let devices: Vec<String> =
            serde_json::from_value(first["requiredDevices"].clone()).map_err(|e| e.to_string())?;
        let mut sampled = sample(&devices)?;
        if sampled["ok"] != true {
            return Err(sampled["error"]
                .as_str()
                .unwrap_or("模拟器采样失败")
                .to_owned());
        }
        req["snapshot"] = sampled
            .as_object_mut()
            .and_then(|o| o.remove("values"))
            .ok_or("模拟器缺少采样值")?;
        let mut result = diagnose::diagnose(name, &cpu, &p, &rs, &sites, &comments, &req)?;
        sampled["sampledAt"] = chrono::Utc::now().to_rfc3339().into();
        sampled["atomic"] = false.into();
        result["sampling"] = sampled;
        if let Some(hash) = result["programSha256"].as_str().map(str::to_owned) {
            handover::attach_receipt(self, name, &cpu, &hash, "diagnostic", &mut result);
        }
        Ok(result)
    }
    pub fn call(&self, name: &str, args: &Value) -> Option<Res<Value>> {
        TOOLS.contains(&name).then(||Ok(self.dispatch(name,args).unwrap_or_else(|e|{
            match name{
                "gx_program_patch"=>json!({"applied":false,"error":e}),
                "gx_handover_verify"=>json!({"ok":false,"error":e,"readOnly":true,"programModified":false,"simulatorAccessed":false,"physicalPlc":false}),
                "gx_handover_export"=>json!({"ok":false,"error":e,"programModified":false,"physicalPlc":false}),
                "gx_diagnose_output"
                | "gx_change_impact"
                | "gx_safety_audit"
                | "gx_io_table_check"
                | "gx_baseline_drift" => {
                    json!({"ok":false,"error":e,"readOnly":true,"physicalPlc":false})
                }
                _=>json!({"error":e}),
            }
        })))
    }
    fn dispatch(&self, tool: &str, a: &Value) -> Res<Value> {
        if tool == "gx_project_list" {
            return self.projects();
        }
        if tool == "gx_handover_verify" {
            return handover::verify(self, text(a, "path", "")?, text(a, "name", "")?);
        }
        if tool == "gx_change_impact" {
            return analysis::impact(self, a);
        }
        if tool == "gx_baseline_drift" {
            return production::baseline_drift(self, a);
        }
        if tool == "gx_sfc_preview" {
            return Ok(sfc::preview(&a["table"])
                .unwrap_or_else(|e| json!({"valid":false,"runnable":false,"error":e})));
        }
        let name = text(a, "name", "")?;
        if self.snapshots.contains_key(name)
            && !matches!(
                tool,
                "gx_diagnose_output" | "gx_safety_audit" | "gx_io_table_check"
            )
        {
            return Err("只读工程快照仅用于分析".into());
        }
        let root = self.project(name)?;
        let _lock = self.read_lock(name)?;
        if matches!(tool, "gx_program_prepare" | "gx_program_create") {
            let prepare = tool == "gx_program_prepare";
            let cpu = text(a, "cpu", if prepare { "" } else { "Q" })?;
            if cpu.trim().is_empty() {
                return Err("cpu cannot be blank".into());
            }
            let title = text(a, "title", name)?;
            let overwrite = boolean(a, "overwrite", false)?;
            let il = text(a, "il", "")?;
            let rungs = a
                .get("rungs")
                .filter(|r| !r.is_null())
                .map(|r| r.as_array().ok_or("rungs must be a list"))
                .transpose()?;
            let has_sfc = !a["sfc"].is_null();
            let has_il = !il.trim().is_empty();
            let has_rungs = rungs.is_some_and(|v| !v.is_empty());
            if usize::from(has_il) + usize::from(has_rungs) + usize::from(has_sfc) > 1
                || prepare && !has_il && !has_rungs
            {
                return Err("pass exactly one non-empty il or rungs input".into());
            }
            if prepare && validate::family(cpu).is_none() {
                return Err(
                    "unsupported CPU family; specify Q, L, FX2N, FX3G, FX3U or FX5U".into(),
                );
            }
            let p = if has_sfc {
                sfc::compile(&a["sfc"], cpu)?
            } else if has_rungs {
                il::compile(rungs.unwrap())?
            } else {
                il::parse(il)?
            };
            let valid = validate::validate(&p, cpu);
            if has_sfc && valid["ok"] != true {
                return Ok(json!({"error":"SFC 校验失败","validation":valid}));
            }
            if prepare && valid["ok"] != true {
                return Ok(json!({"prepared":false,"validation":valid}));
            }
            let exists = root.exists();
            if exists && !overwrite {
                return Err(
                    "project already exists; pass overwrite=true to replace its program".into(),
                );
            }
            if exists && prepare {
                workspace::read_program(&root)?;
            }
            let (mut files, mut report, meta) = workspace::staged_program(
                &root,
                name,
                cpu,
                if title.is_empty() { name } else { title },
                &p,
            )?;
            if prepare {
                let label = text(a, "cpu_label", "")?;
                let data = csvio::encode(
                    &p,
                    name,
                    if label.is_empty() { cpu } else { label },
                    text(a, "locale", "zh")?,
                )?;
                let csv = format!("{name}.csv");
                files.push((csv.clone(), data));
                workspace::install(&root, &files, !exists, false)?;
                let mut out = json!({"prepared":true,"project":name,"cpu":cpu,"instructions":p.len(),"devices":il::devices(&p).len(),"validation":valid,"csv":root.join(csv),"encoding":"utf-16-le","imported":false});
                if boolean(a, "preview", false)? {
                    out["il"] = il::render(&p).into();
                    out["ascii"] = meta["ascii"].clone()
                }
                return Ok(out);
            }
            workspace::install(&root, &files, !exists, exists)?;
            report["files"] = json!(files.iter().map(|(name, _)| name).collect::<Vec<_>>());
            return Ok(json!({"project":report,"il":il::render(&p),"ascii":meta["ascii"]}));
        }
        let (cpu, p) = self.program(name)?;
        if matches!(tool, "gx_program_slice" | "gx_program_patch") {
            return edits::edit(tool, &root, name, &cpu, a);
        }
        if tool == "gx_program_validate" {
            let c = text(a, "cpu", "")?;
            let c = if c.is_empty() { &cpu } else { c };
            let mut v = validate::validate(&p, c);
            v["cpu"] = json!(c);
            v["project"] = json!(name);
            v["instructions"] = json!(p.len());
            return Ok(v);
        }
        if tool == "gx_program_export_csv" {
            let path = text(a, "path", "")?;
            let target = if path.is_empty() {
                root.join(format!("{name}.csv"))
            } else {
                PathBuf::from(path)
            };
            let locale = text(a, "locale", "zh")?;
            let label = text(a, "cpu_label", "")?;
            let data = csvio::encode(
                &p,
                name,
                if label.is_empty() { &cpu } else { label },
                locale,
            )?;
            workspace::atomic_write(&target, &data)?;
            return Ok(
                json!({"written":target,"rows":3+p.iter().map(|x|x.args.len().max(1)).sum::<usize>(),"instructions":p.len(),"encoding":"utf-16-le","locale":locale,"note":"this file matches the template GX Works2 imports via Edit > Read from CSV file; pass its path to gx_import_csv for the automated hand-off"}),
            );
        }
        if matches!(
            tool,
            "gx_program_import_csv" | "gx_program_add_rungs" | "gx_program_replace"
        ) {
            let (mut data, newp) = match tool {
                "gx_program_import_csv" => {
                    let (pp, n, b) = csvio::read(std::path::Path::new(text(a, "path", "")?))?;
                    (json!({"rows":n,"banner":b}), pp)
                }
                "gx_program_add_rungs" => {
                    let rs = a["rungs"].as_array().ok_or("rungs must be a list")?;
                    let mut original = if boolean(a, "replace", false)? {
                        vec![]
                    } else {
                        p.clone()
                    };
                    if original.last().is_some_and(|v| v.op == "END") {
                        original.pop();
                    }
                    original.extend(il::compile(rs)?);
                    (json!({"added":rs.len()}), original)
                }
                _ => {
                    let pp = il::parse(text(a, "il", "")?)?;
                    let diff = diff(&p, &pp);
                    (json!({"diff":diff}), pp)
                }
            };
            let (files, report, meta) = workspace::staged_program(&root, name, &cpu, name, &newp)?;
            workspace::install(&root, &files, false, false)?;
            data["project"] = report;
            data["ascii"] = meta["ascii"].clone();
            data["validation"] = meta["validation"].clone();
            if tool != "gx_program_replace" {
                data["il"] = il::render(&newp).into()
            }
            return Ok(data);
        }
        let rungs = logic::build(&p, cpu.to_ascii_uppercase().starts_with("FX"))?;
        let (ascii, logic, blocks) = logic::views(&rungs);
        if tool == "gx_program_read" {
            let include = text(a, "include", "il,ascii,logic")?
                .split(',')
                .map(str::trim)
                .collect::<Vec<_>>();
            let mut v = json!({"project":name,"cpu":cpu,"instructions":p.len(),"instructionCount":il::counts(&p),"devices":il::devices(&p),"validation":validate::validate(&p,&cpu)});
            for (k, x) in [
                ("il", json!(il::render(&p))),
                ("ascii", json!(ascii)),
                ("logic", json!(logic)),
                ("rungs", json!(blocks)),
            ] {
                if include.contains(&k) {
                    v[k] = x
                }
            }
            if include.contains(&"sfc") || p.iter().any(|i| i.op == "STL") {
                v["sfc"] = sfc_view(&p, &rungs)
            }
            return Ok(v);
        }
        if tool == "gx_program_export" {
            return Ok(
                match text(a, "format", "il")?
                    .trim()
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "il" | "txt" | "list" => il::render(&p).into(),
                    "ascii" | "ladder" => ascii.into(),
                    "logic" => logic.into(),
                    "json" => {
                        json!({"project":name,"cpu":cpu,"il":il::render(&p),"rungs":blocks,"devices":il::devices(&p),"validation":validate::validate(&p,&cpu)})
                    }
                    f => format!("unknown format '{f}'; use il, ascii, logic or json").into(),
                },
            );
        }
        let sites = usage(&p, tool == "gx_device_usage", &cpu)?;
        if tool == "gx_lint_program" {
            return Ok(analysis::lint(name, &p, &sites));
        }
        if tool == "gx_safety_audit" {
            let mut result =
                safety::audit(name, &cpu, &p, &rungs, &sites, &self.comments(name)?, a)?;
            let version = handover::digest(il::render(&p).as_bytes());
            if a["_unverified_literals"] == true {
                result["archiveWarning"] = json!("旧版常量风险，不能用于交付");
            } else {
                handover::attach_receipt(self, name, &cpu, &version, "safety_audit", &mut result);
            }
            return Ok(result);
        }
        if tool == "gx_io_table_check" {
            let mut result =
                production::io_table_check(name, &cpu, &sites, &self.comments(name)?, a)?;
            let version = handover::digest(il::render(&p).as_bytes());
            handover::attach_receipt(self, name, &cpu, &version, "io_table_check", &mut result);
            return Ok(result);
        }
        if tool == "gx_trace_device" {
            return analysis::trace(name, &p, &rungs, &sites, a);
        }
        if tool == "gx_handover_export" {
            return handover::export(
                self,
                name,
                &cpu,
                &p,
                &rungs,
                &sites,
                text(a, "path", "")?,
                None,
                a,
            );
        }
        if tool == "gx_diagnose_output" {
            let mut result =
                diagnose::diagnose(name, &cpu, &p, &rungs, &sites, &self.comments(name)?, a)?;
            if let Some(version) = result["programSha256"].as_str().map(str::to_owned) {
                handover::attach_receipt(self, name, &cpu, &version, "diagnostic", &mut result);
            }
            return Ok(result);
        }
        if tool == "gx_device_usage" {
            return Ok(json!(sites));
        }
        let device = text(a, "device", "")?;
        if device.is_empty() {
            Ok(json!({"project":name,"usage":sites}))
        } else {
            let key = validate::canonical(device).ok_or("invalid device")?;
            Ok(json!({"device":key,"sites":sites.get(&key).cloned().unwrap_or_default()}))
        }
    }
}
fn action_info(op: &str) -> (&str, Option<(usize, usize, usize)>) {
    let base = fx::base(op);
    (base, il::action(base))
}
pub fn usage(p: &[il::Ins], basic: bool, cpu: &str) -> Res<BTreeMap<String, Vec<Value>>> {
    let family = validate::family(cpu);
    let octal_io = matches!(family, Some("FX2N" | "FX3G" | "FX3U"));
    let mut budget = 32768usize;
    let mut sites: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for (i, item) in p.iter().enumerate() {
        let base = fx::base(&item.op);
        let expanded = |budget: &mut usize,
                        sites: &mut BTreeMap<String, Vec<Value>>,
                        key: String,
                        kind: &str,
                        source: &str,
                        group: bool,
                        indexed: bool|
         -> Res<()> {
            *budget = budget
                .checked_sub(1)
                .ok_or("区间交叉引用超过 32768 条，请分段分析")?;
            let mut site = if basic {
                json!({"index":i,"mnemonic":item.op,"instruction":item.body()})
            } else {
                json!({"rung":i,"kind":kind,"instruction":item.body(),"comment":item.note})
            };
            site["baseDevice"] = json!(source);
            site["implicit"] = json!(true);
            if group {
                site["grouped"] = json!(true);
            }
            if indexed {
                site["indexed"] = json!(true);
            }
            sites.entry(key).or_default().push(site);
            Ok(())
        };
        if base == "ZRST" && item.args.len() == 2 {
            if let Some((first, last)) = fx::range(&item.args[0], &item.args[1]) {
                for offset in 0..=last - first.number {
                    let name = first.at(offset);
                    expanded(
                        &mut budget,
                        &mut sites,
                        validate::canonical(&name).unwrap_or(name),
                        "W",
                        &item.args[0],
                        false,
                        false,
                    )?;
                }
                continue;
            }
        }
        let block_count = fx::block_count(item);
        for (j, op) in item.args.iter().enumerate() {
            let kind = direction(base, j, item.args.len());
            let transfer = matches!(
                (base, j),
                ("BMOV", 0 | 1) | ("FMOV" | "DFMOV", 1) | ("FROM" | "TO" | "DFROM" | "DTO", 2)
            );
            let count = block_count.filter(|_| transfer);
            let repeat = count.unwrap_or(1);
            if let Ok(Some(x)) = fx::extended(op) {
                if let Some(index) = x.index {
                    expanded(
                        &mut budget,
                        &mut sites,
                        format!("Z{index}"),
                        "R",
                        op,
                        false,
                        true,
                    )?;
                }
                let size = if x.digits == 0 {
                    if fx::wide(base, j) {
                        2
                    } else {
                        1
                    }
                } else {
                    x.digits * 4
                };
                // A negative runtime index may move the entire range below the limit.
                let available = x.limit() - x.number;
                let width = size * repeat;
                if width > available && x.index.is_none() {
                    return Err("位组范围越界".into());
                }
                let width = width.min(available);
                for offset in 0..width {
                    let name = x.at(offset);
                    expanded(
                        &mut budget,
                        &mut sites,
                        validate::canonical(&name).unwrap_or(name),
                        kind,
                        op,
                        x.digits > 0,
                        x.index.is_some(),
                    )?;
                }
                continue;
            }
            if let Some(key) = validate::canonical(op) {
                if family == Some("FX3U") {
                    if let Some((access, words, head_only)) = fx::local_buffer(item, j) {
                        budget = budget
                            .checked_sub(words)
                            .ok_or("区间交叉引用超过 32768 条，请分段分析")?;
                        for off in 0..words {
                            let actual = offset_name(op, off, octal_io).ok_or("无效通信缓冲区")?;
                            let mut row = if basic {
                                json!({"index":i,"mnemonic":item.op,"instruction":item.body()})
                            } else {
                                json!({"rung":i,"kind":access,"instruction":item.body(),"comment":item.note,
                                       "bufferScope":if head_only {"head_only"}else{"registers"}})
                            };
                            if off != 0 {
                                row["implicit"] = true.into();
                                row["baseDevice"] = json!(key);
                            }
                            sites.entry(actual).or_default().push(row);
                        }
                        continue;
                    }
                }
                if let Some(n) = count {
                    let amount = n * if fx::wide(base, j) { 2 } else { 1 };
                    for off in 0..amount {
                        expanded(
                            &mut budget,
                            &mut sites,
                            offset_name(op, off, octal_io).ok_or("无效块传送范围")?,
                            kind,
                            op,
                            false,
                            false,
                        )?;
                    }
                    continue;
                }
                if basic {
                    sites
                        .entry(key)
                        .or_default()
                        .push(json!({"index":i,"mnemonic":item.op,"instruction":item.body()}))
                } else {
                    let (base, meta) = action_info(&item.op);
                    let kind = direction(base, j, item.args.len());
                    let mut width = 1;
                    if let Some((f, _, _)) = validate::address(op) {
                        if matches!(f.as_str(), "D" | "R" | "ZR" | "W") {
                            if let Some((_, bits, size)) = meta {
                                width = if j + 1 == item.args.len() {
                                    size
                                } else {
                                    bits / 16
                                }
                            } else if fx::wide(base, j) {
                                width = 2
                            }
                        } else if matches!(base, "CMP" | "DCMP" | "ZCP" | "DZCP")
                            && j + 1 == item.args.len()
                        {
                            width = 3
                        }
                    }
                    for offset in 0..width {
                        let mut site = json!({"rung":i,"kind":kind,"instruction":item.body(),"comment":item.note});
                        let actual = if offset == 0 {
                            key.clone()
                        } else {
                            site["implicit"] = true.into();
                            site["baseDevice"] = key.clone().into();
                            offset_name(op, offset, octal_io).unwrap_or_else(|| key.clone())
                        };
                        sites.entry(actual).or_default().push(site)
                    }
                }
            }
        }
    }
    Ok(sites)
}
fn direction(op: &str, j: usize, n: usize) -> &'static str {
    match op {
        "OUT" | "SET" | "RST" | "PLS" | "PLF" if j == 0 => "W",
        "INC" | "DEC" | "DINC" | "DDEC" => "RW",
        "FMOV" | "BMOV" | "DFMOV" if j == 1 => "W",
        "ZRST" => "W",
        "DFROM" | "FROM" if j == 2 => "W",
        "DDRVI" | "DDRVA" | "DRVI" | "DRVA" | "DSZR" if j >= 2 => "W",
        "DPLSV" | "PLSV" if j >= 1 => "W",
        "DABS" if j >= 1 => "W",
        "DPLSY" | "DPLSR" | "DZRN" | "PLSY" | "PLSR" | "ZRN" | "DZCP" | "DHSCS" | "DHSCR"
        | "DHSZ" | "DABS" | "DLIMIT" | "DZONE" | "DBAND" | "DSCL"
            if j + 1 == n =>
        {
            "W"
        }
        op if (il::action(op).is_some() || op == "ZCP") && j + 1 == n => "W",
        _ => "R",
    }
}
fn offset_name(op: &str, offset: usize, octal_io: bool) -> Option<String> {
    let (f, n, b) = validate::address(op)?;
    if octal_io && matches!(f.as_str(), "X" | "Y") {
        let n = u64::from_str_radix(&op[1..], 8)
            .ok()?
            .checked_add(offset as u64)?;
        return Some(format!("{f}{n:o}"));
    }
    let n = n.checked_add(offset as u64)?;
    let s = if matches!(f.as_str(), "X" | "Y" | "B" | "W" | "ZR") {
        format!("{n:X}")
    } else {
        n.to_string()
    };
    Some(format!(
        "{f}{s}{}",
        b.map(|b| format!(".{b}")).unwrap_or_default()
    ))
}
fn sfc_view(p: &[il::Ins], rs: &[logic::Rung]) -> Value {
    let mut steps: Vec<Value> = Vec::new();
    let mut active = Vec::new();
    for (i, ins) in p.iter().enumerate() {
        match ins.op.as_str() {
            "STL" => {
                if i == 0 || p[i - 1].op != "STL" {
                    active.clear();
                }
                if active.len() >= 8 {
                    continue;
                }
                active.push(steps.len());
                steps.push(json!({"state":ins.args.first(),"actions":[],"transitions":[]}));
            }
            "RET" | "END" | "FEND" => active.clear(),
            _ if !active.is_empty() && (ins.coil() || fx::sequential(&ins.op)) => {
                let when = rs
                    .iter()
                    .find(|r| r.steps.1 == i)
                    .and_then(|r| r.node.as_ref())
                    .map(|n| n.display(false));
                let states = active
                    .iter()
                    .map(|&idx| steps[idx]["state"].clone())
                    .collect::<Vec<_>>();
                let (field, mut item) = if matches!(ins.op.as_str(), "SET" | "OUT")
                    && ins.args.first().is_some_and(|s| s.starts_with('S'))
                {
                    ("transitions", json!({"to":ins.args[0],"when":when}))
                } else {
                    ("actions", json!({"instruction":ins.body(),"when":when}))
                };
                if states.len() > 1 {
                    item["requiresStates"] = json!(states);
                }
                for &idx in &active {
                    steps[idx][field].as_array_mut().unwrap().push(item.clone());
                }
            }
            _ => {}
        }
    }
    json!({"representation":"FX3U STL/RET","steps":steps})
}
fn diff(p: &[il::Ins], q: &[il::Ins]) -> Value {
    let lines = |p: &[il::Ins]| {
        p.iter()
            .map(|x| {
                format!(
                    "{}{}",
                    x.label
                        .as_ref()
                        .map(|l| format!("{l}: "))
                        .unwrap_or_default(),
                    x.body()
                )
            })
            .collect::<Vec<_>>()
    };
    let (left, right) = (lines(p), lines(q));
    let common = left.len().min(right.len());
    let mut s = 0;
    while s < common && left[s] == right[s] {
        s += 1
    }
    let (mut e, mut f) = (left.len(), right.len());
    while e > s && f > s && left[e - 1] == right[f - 1] {
        e -= 1;
        f -= 1
    }
    let mut ranges = Vec::new();
    let mut occurrences: std::collections::HashMap<&str, Vec<usize>> =
        std::collections::HashMap::new();
    for j in s..f {
        occurrences.entry(right[j].as_str()).or_default().push(j);
    }
    let mut queue = vec![(s, e, s, f)];
    while let Some((ai, ae, bi, be)) = queue.pop() {
        let mut best = (ai, bi, 0usize);
        let mut previous = std::collections::HashMap::<usize, usize>::new();
        for i in ai..ae {
            let mut next = std::collections::HashMap::new();
            if let Some(indices) = occurrences.get(left[i].as_str()) {
                for &j in &indices[indices.partition_point(|v| *v < bi)..] {
                    if j >= be {
                        break;
                    }
                    let n = 1 + j
                        .checked_sub(1)
                        .and_then(|k| previous.get(&k).copied())
                        .unwrap_or(0);
                    next.insert(j, n);
                    if n > best.2 {
                        best = (i + 1 - n, j + 1 - n, n)
                    }
                }
            }
            previous = next;
        }
        let (i, j, n) = best;
        if n == 0 {
            continue;
        }
        ranges.push(best);
        if ai < i && bi < j {
            queue.push((ai, i, bi, j))
        }
        if i + n < ae && j + n < be {
            queue.push((i + n, ae, j + n, be))
        }
    }
    ranges.sort_unstable();
    ranges.push((e, f, 0));
    let (mut i, mut j) = (s, s);
    let mut removed = vec![];
    let mut added = vec![];
    let mut changes = vec![];
    for (a, b, n) in ranges {
        if i < a || j < b {
            let op = if i == a {
                "insert"
            } else if j == b {
                "delete"
            } else {
                "replace"
            };
            changes.push(json!({"operation":op,"beforeRange":[i,a],"afterRange":[j,b],"removed":left[i..a],"added":right[j..b]}));
            removed.extend_from_slice(&left[i..a]);
            added.extend_from_slice(&right[j..b]);
        }
        i = a + n;
        j = b + n;
    }
    json!({"before":p.len(),"after":q.len(),"removed":removed,"added":added,"changes":changes})
}
