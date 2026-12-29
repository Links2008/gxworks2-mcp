//! 生产环境扩展能力：电气 I/O 点表一致性核验与现场程序防篡改基线比对。
use crate::{
    analysis::Sites,
    handover,
    il::{self, Ins},
    logic::{self, Node, Rung},
    validate, Res, Workspace,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// 计算字符串在 GX Works2 注释表中的显示宽度（ASCII 半角计 1，非 ASCII 全角计 2）。
fn display_width(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

/// 归类表头列用途，支持中英文常见电气图纸点表列名。
fn header_role(raw: &str) -> Option<&'static str> {
    let key = raw
        .trim()
        .trim_start_matches('\u{feff}')
        .to_ascii_lowercase();
    match key.as_str() {
        "软元件" | "地址" | "点位" | "plc地址" | "device" | "address" | "io" | "tag" => {
            Some("device")
        }
        "注释" | "描述" | "名称" | "功能" | "说明" | "comment" | "description" | "name"
        | "label" => Some("comment"),
        "类型" | "方向" | "属性" | "direction" | "type" | "kind" => Some("direction"),
        "端子" | "端子号" | "接线端子" | "terminal" | "pin" => Some("terminal"),
        _ => None,
    }
}

/// 标准化点表方向字段，返回 "input" / "output" / None。
fn normalize_direction(raw: &str) -> Option<&'static str> {
    let v = raw.trim().to_ascii_lowercase();
    if v.is_empty() {
        return None;
    }
    if matches!(
        v.as_str(),
        "输入"
            | "数字输入"
            | "数字量输入"
            | "模拟量输入"
            | "开关量输入"
            | "输入点"
            | "输入信号"
            | "in"
            | "input"
            | "di"
            | "ai"
            | "x"
    ) {
        Some("input")
    } else if matches!(
        v.as_str(),
        "输出"
            | "数字输出"
            | "数字量输出"
            | "模拟量输出"
            | "开关量输出"
            | "输出点"
            | "输出信号"
            | "out"
            | "output"
            | "do"
            | "ao"
            | "y"
    ) {
        Some("output")
    } else {
        None
    }
}

/// 电气 I/O 点表 CSV 与 PLC 程序/注释表双向一致性核验。
pub fn io_table_check(
    name: &str,
    cpu: &str,
    sites: &Sites,
    comments: &BTreeMap<String, String>,
    args: &Value,
) -> Res<Value> {
    let spares: BTreeSet<_> = match args.get("spare_devices").filter(|v| !v.is_null()) {
        Some(value) => value
            .as_array()
            .ok_or("spare_devices 必须是地址列表")?
            .iter()
            .map(|v| {
                v.as_str()
                    .and_then(|s| validate::table_address(s.trim(), cpu))
                    .ok_or_else(|| format!("{cpu} 备用地址格式或范围错误：{v}"))
            })
            .collect::<Result<_, _>>()?,
        None => BTreeSet::new(),
    };
    let raw_csv = args["io_csv"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("io_csv 必须提供非空 CSV 点表文本")?;
    if raw_csv.len() > 2 * 1024 * 1024 {
        return Err("io_csv 超过 2 MiB 上限".into());
    }
    let clean_csv = raw_csv.trim_start_matches('\u{feff}');
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(clean_csv.as_bytes());
    let headers = reader
        .headers()
        .map_err(|e| format!("CSV 表头解析失败: {e}"))?
        .clone();

    let mut dev_col = None;
    let mut cmt_col = None;
    let mut dir_col = None;
    let mut term_col = None;
    for (idx, h) in headers.iter().enumerate() {
        match header_role(h) {
            Some("device") if dev_col.is_none() => dev_col = Some(idx),
            Some("comment") if cmt_col.is_none() => cmt_col = Some(idx),
            Some("direction") if dir_col.is_none() => dir_col = Some(idx),
            Some("terminal") if term_col.is_none() => term_col = Some(idx),
            _ => {}
        }
    }
    let dev_idx = dev_col.ok_or("CSV 缺少软元件/地址列（支持表头：软元件/地址/device/address）")?;

    let mut sheet_entries: BTreeMap<String, (String, Option<&'static str>, String)> =
        BTreeMap::new();
    let mut invalid_rows = Vec::new();
    let mut direction_conflicts = Vec::new();
    let mut width_warnings = Vec::new();
    let mut row_count = 0usize;

    for (i, rec) in reader.records().enumerate() {
        let row_no = i + 2;
        if row_count >= 4096 {
            return Err("CSV 点表超过 4096 行上限".into());
        }
        let record = rec.map_err(|e| format!("CSV 第 {row_no} 行解析失败: {e}"))?;
        let raw_dev = record.get(dev_idx).unwrap_or("").trim();
        if raw_dev.is_empty() {
            continue;
        }
        row_count += 1;
        let Some(dev) = validate::table_address(raw_dev, cpu) else {
            invalid_rows
                .push(json!({"row": row_no, "device": raw_dev, "reason": format!("{cpu} 软元件地址格式或范围错误")}));
            continue;
        };
        let comment = cmt_col
            .and_then(|c| record.get(c))
            .unwrap_or("")
            .trim()
            .to_string();
        let raw_direction = dir_col.and_then(|c| record.get(c)).unwrap_or("").trim();
        let dir = normalize_direction(raw_direction);
        if dir_col.is_some() && dir.is_none() {
            invalid_rows.push(json!({"row":row_no,"device":dev,"value":raw_direction,"reason":"方向缺失或无法识别"}));
        }
        let terminal = term_col
            .and_then(|c| record.get(c))
            .unwrap_or("")
            .trim()
            .to_string();

        if sheet_entries.contains_key(&dev) {
            invalid_rows
                .push(json!({"row": row_no, "device": dev, "reason": "点表内重复登记同一软元件"}));
            continue;
        }
        // 核对点表方向与物理 X/Y 地址是否矛盾
        if let Some(d) = dir {
            if (d == "output" && dev.starts_with('X')) || (d == "input" && dev.starts_with('Y')) {
                direction_conflicts.push(json!({
                    "row": row_no,
                    "device": dev,
                    "sheetDirection": d,
                    "message": format!("第 {row_no} 行 {dev} 方向标注为 {d}，与物理输入/输出类型冲突")
                }));
            }
        }
        if display_width(&comment) > 32 {
            width_warnings.push(json!({
                "row": row_no,
                "device": dev,
                "comment": comment,
                "displayWidth": display_width(&comment),
                "message": format!("{dev} 注释显示宽度超过 32 半角/16 全角字符，导入 GX Works2 注释表前须精简")
            }));
        }
        sheet_entries.insert(dev, (comment, dir, terminal));
    }

    let mut project_comments = BTreeMap::new();
    for (k, v) in comments {
        if let Some(c) = validate::canonical(k) {
            project_comments.insert(c, v.trim().to_string());
        }
    }

    let program_devices: BTreeSet<String> = sites.keys().cloned().collect();
    let mut missing_in_program = Vec::new();
    let mut exempt = Vec::new();
    let mut comment_mismatches = Vec::new();
    let mut suggested_comments = BTreeMap::new();

    for (dev, (sheet_cmt, _, terminal)) in &sheet_entries {
        if !program_devices.contains(dev) {
            if spares.contains(dev) {
                exempt.push(dev);
                continue;
            }
            missing_in_program.push(json!({
                "device": dev,
                "comment": sheet_cmt,
                "terminal": terminal
            }));
        }
        if !sheet_cmt.is_empty() {
            if display_width(sheet_cmt) <= 32 {
                suggested_comments.insert(dev.clone(), sheet_cmt.clone());
            }
            let proj_cmt = project_comments.get(dev).map(String::as_str).unwrap_or("");
            if proj_cmt != sheet_cmt {
                comment_mismatches.push(json!({
                    "device": dev,
                    "sheetComment": sheet_cmt,
                    "projectComment": proj_cmt
                }));
            }
        }
    }

    // 找出程序中使用了但点表漏登的物理 X / Y 软元件
    let undeclared_in_sheet: Vec<Value> = sites
        .iter()
        .filter(|(d, _)| d.starts_with(['X', 'Y']) && !sheet_entries.contains_key(*d))
        .map(|(d, entries)| {
            let lines: Vec<u64> = entries
                .iter()
                .filter_map(|e| e["rung"].as_u64().map(|n| n + 1))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            json!({
                "device": d,
                "projectComment": project_comments.get(d).cloned().unwrap_or_default(),
                "lines": lines
            })
        })
        .collect();

    for d in &spares {
        if !sheet_entries.contains_key(d) || program_devices.contains(d) {
            invalid_rows.push(json!({"device":d,"reason":"备用点必须在表内登记且未被程序使用"}));
        }
    }
    let basic = invalid_rows.is_empty()
        && direction_conflicts.is_empty()
        && undeclared_in_sheet.is_empty()
        && comment_mismatches.is_empty();

    let consistent = basic && missing_in_program.is_empty() && width_warnings.is_empty();
    Ok(json!({
        "ok": true,
        "declaredSpares":exempt,"basicConsistent":basic,
        "project": name,
        "cpu": cpu,
        "consistent": consistent,
        "sheetRows": row_count,
        "counts": {
            "invalidRows": invalid_rows.len(),
            "directionConflicts": direction_conflicts.len(),
            "missingInProgram": missing_in_program.len(),
            "undeclaredInSheet": undeclared_in_sheet.len(),
            "commentMismatches": comment_mismatches.len(),
            "commentWidthWarnings": width_warnings.len()
        },
        "invalidRows": invalid_rows,
        "directionConflicts": direction_conflicts,
        "missingInProgram": missing_in_program,
        "undeclaredInSheet": undeclared_in_sheet,
        "commentMismatches": comment_mismatches,
        "commentWidthWarnings": width_warnings,
        "suggestedDeviceComments": suggested_comments,
        "readOnly": true,
        "physicalPlc": false
    }))
}

/// 提取某条指令的定时器/计数器设定值（OUT T0 K10 -> ("T0", "K10")）。
fn timer_counter_presets(program: &[Ins]) -> BTreeMap<String, Vec<(usize, String)>> {
    let mut map: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    for (idx, ins) in program.iter().enumerate() {
        if ins.op == "OUT" && ins.args.len() == 2 {
            if let Some(dev) = validate::canonical(&ins.args[0]) {
                if dev.starts_with(['T', 'C']) {
                    map.entry(dev)
                        .or_default()
                        .push((idx + 1, ins.args[1].to_ascii_uppercase()));
                }
            }
        }
    }
    map
}

// Keep the tree. Flattening leaves loses the difference between a series contact
// and a new parallel branch. An INV or edge is not treated as a steady contact.
fn output_conditions<'a>(
    rungs: &'a [Rung],
    physical: &BTreeMap<String, Vec<usize>>,
) -> BTreeMap<String, Vec<&'a Rung>> {
    let mut outputs = BTreeMap::<String, Vec<&Rung>>::new();
    let by_line: BTreeMap<_, _> = rungs.iter().map(|r| (r.steps.1, r)).collect();
    for (dev, lines) in physical {
        for line in lines {
            if let Some(&r) = by_line.get(line) {
                if !matches!(crate::fx::base(&r.ins.op), "RST" | "ZRST") {
                    outputs.entry(dev.clone()).or_default().push(r);
                }
            }
        }
    }
    for r in rungs
        .iter()
        .filter(|r| matches!(r.ins.op.as_str(), "OUT" | "SET"))
    {
        if let Some(dev) = r.ins.args.first().and_then(|d| validate::canonical(d)) {
            if dev.starts_with(['M', 'S']) {
                outputs.entry(dev).or_default().push(r);
            }
        }
    }
    outputs
}
type Conditions = BTreeSet<(String, bool)>;
fn required(node: &Node) -> Conditions {
    match node {
        Node::Leaf(c) if c.edge.is_none() => validate::canonical(&c.device)
            .map(|d| (d, c.negated))
            .into_iter()
            .collect(),
        Node::Join(and, parts) => {
            let mut sets = parts.iter().map(required);
            let mut out = sets.next().unwrap_or_default();
            for next in sets {
                if *and {
                    out.extend(next)
                } else {
                    out.retain(|d| next.contains(d));
                }
            }
            out
        }
        _ => Conditions::new(),
    }
}
fn mandatory(drivers: &[&Rung]) -> Conditions {
    let mut sets = drivers
        .iter()
        .map(|r| r.node.as_ref().map(required).unwrap_or_default());
    let mut result = sets.next().unwrap_or_default();
    for next in sets {
        result.retain(|d| next.contains(d));
    }
    result
}
// A series permissive inside an existing OR is not by itself a new bypass.
fn m8000_only(node: &Node) -> bool {
    match node {
        Node::Leaf(c) => {
            !c.negated
                && c.edge.is_none()
                && validate::canonical(&c.device).as_deref() == Some("M8000")
        }
        Node::Join(true, p) => !p.is_empty() && p.iter().all(m8000_only),
        Node::Join(false, p) => p.iter().any(m8000_only),
        _ => false,
    }
}
fn m8000_branch(node: &Node, under_or: bool) -> bool {
    if under_or && m8000_only(node) {
        return true;
    }
    match node {
        Node::Leaf(_) => false,
        Node::Join(and, parts) => parts.iter().any(|n| m8000_branch(n, !and)),
        _ => false,
    }
}
fn uncertain(node: &Node) -> bool {
    match node {
        Node::Leaf(c) => c.edge.is_some() || validate::canonical(&c.device).is_none(),
        Node::Join(_, p) => p.iter().any(uncertain),
        Node::Inv(_) => true,
    }
}
fn paths(drivers: &[&Rung]) -> Vec<Value> {
    drivers
        .iter()
        .map(|r| {
            json!({"line":r.steps.1+1,"op":r.ins.op,
        "condition":r.node.as_ref().map(|n|n.display(false))})
        })
        .collect()
}

/// 提取比较/数据传送指令中的常量字面量用于漂移比对。
fn constant_sites(program: &[Ins]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for ins in program {
        let is_cmp = ins.op.contains(['=', '<', '>']);
        let is_data = matches!(
            crate::fx::base(&ins.op),
            "MOV" | "DMOV" | "ADD" | "DADD" | "SUB" | "DSUB" | "CMP" | "DCMP" | "ZCP" | "DZCP"
        );
        if (is_cmp || is_data)
            && ins.args.iter().any(|a| {
                a.strip_prefix('K')
                    .is_some_and(|s| s.parse::<i64>().is_ok())
                    || a.strip_prefix('H')
                        .is_some_and(|s| u64::from_str_radix(s, 16).is_ok())
            })
        {
            out.insert(ins.body());
        }
    }
    out
}

/// Expand output groups (K1Y4) and implicit result bits (CMP) exactly as xref
/// does. Keep reset/data writes separate from direct energizing conditions.
fn physical_writes(program: &[Ins], cpu: &str) -> Res<BTreeMap<String, Vec<usize>>> {
    let mut result = BTreeMap::new();
    for (dev, sites) in crate::usage(program, false, cpu)? {
        if !dev.starts_with('Y') {
            continue;
        }
        for site in sites {
            if site["kind"].as_str().is_some_and(|kind| kind.contains('W')) {
                let line = site["rung"].as_u64().ok_or("输出写入缺少行号")? as usize;
                result
                    .entry(dev.clone())
                    .or_insert_with(Vec::new)
                    .push(line);
            }
        }
    }
    Ok(result)
}

/// 对比受控基线与现场程序，输出面向生产安全的防篡改风险报告。
pub fn baseline_drift_programs(
    before_name: &str,
    before_cpu: &str,
    before_il: &[Ins],
    before_rungs: &[Rung],
    after_name: &str,
    after_cpu: &str,
    after_il: &[Ins],
    after_rungs: &[Rung],
) -> Res<Value> {
    let before_text = il::render(before_il);
    let after_text = il::render(after_il);
    let before_sha = handover::digest(before_text.as_bytes());
    let after_sha = handover::digest(after_text.as_bytes());
    let drifted = before_sha != after_sha || before_cpu != after_cpu;

    let mut findings: Vec<Value> = Vec::new();
    let mut high = 0usize;
    let mut medium = 0usize;
    let mut low = 0usize;

    if il::has_unreachable_code(before_il) || il::has_unreachable_code(after_il) {
        high += 1;
        findings.push(json!({"severity":"high","code":"code_after_end",
            "message":"存在 END 后代码，已从驱动、定时和常量分析中排除"}));
    }
    let before_il = il::scan_program(before_il);
    let after_il = il::scan_program(after_il);
    let old_writes = physical_writes(before_il, before_cpu)?;
    let new_writes = physical_writes(after_il, after_cpu)?;
    let before_outs = output_conditions(before_rungs, &old_writes);
    let after_outs = output_conditions(after_rungs, &new_writes);
    for dev in old_writes
        .keys()
        .chain(new_writes.keys())
        .collect::<BTreeSet<_>>()
    {
        let prev = old_writes.get(dev).map(Vec::as_slice).unwrap_or_default();
        let next = new_writes.get(dev).map(Vec::as_slice).unwrap_or_default();
        let old: Vec<_> = prev.iter().map(|&i| before_il[i].body()).collect();
        let new: Vec<_> = next.iter().map(|&i| after_il[i].body()).collect();
        if old == new {
            continue;
        }
        let (code, message) = if prev.is_empty() {
            ("new_physical_output_write", "新增物理输出写入")
        } else if next.is_empty() {
            ("output_driver_removed", "移除了物理输出写入")
        } else {
            (
                "physical_output_write_changed",
                "物理输出的写指令或写入次数改变",
            )
        };
        high += 1;
        findings.push(json!({"severity":"high","code":code,"device":dev,
            "lines":next.iter().map(|i|i+1).collect::<Vec<_>>(),
            "beforeLines":prev.iter().map(|i|i+1).collect::<Vec<_>>(),
            "beforeInstructions":old, "afterInstructions":new,
            "message":format!("{dev} {message}，请核对工艺、地址和互锁条件")}));
    }

    // 检出新增 M8000 常通旁路以及被删减的互锁/条件触点。
    for (dev, after_list) in &after_outs {
        let before_list = before_outs.get(dev);
        let Some(prev) = before_list else { continue };
        let has_branch = |rs: &[&Rung]| {
            rs.iter().any(|r| {
                r.node
                    .as_ref()
                    .is_some_and(|n| m8000_branch(n, rs.len() > 1))
            })
        };
        if after_cpu.to_ascii_uppercase().starts_with("FX")
            && !has_branch(prev)
            && has_branch(after_list)
        {
            high += 1;
            findings.push(json!({"severity":"high","code":"bypass_m8000_added","device":dev,
                "before":paths(prev),"after":paths(after_list),"message":format!("{dev} 新增包含 M8000 的并联路径，请复核被绕开的条件")}));
        }
        let old = mandatory(prev);
        let current = mandatory(after_list);
        let lost: Vec<_> = old
            .difference(&current)
            .map(|(d, n)| if *n { format!("!{d}") } else { d.clone() })
            .collect();
        if !lost.is_empty() {
            high += 1;
            findings.push(
                json!({"severity":"high","code":"interlock_contact_removed","device":dev,
                "removedContacts":lost,"before":paths(prev),"after":paths(after_list),
                "message":format!("{dev} 原有必需条件不再覆盖所有驱动路径，请核查互锁和并联支路")}),
            );
        } else if prev
            .iter()
            .chain(after_list)
            .any(|r| r.node.as_ref().is_none_or(uncertain))
            && paths(prev) != paths(after_list)
        {
            medium += 1;
            findings.push(
                json!({"severity":"medium","code":"condition_review_required","device":dev,
                "message":"条件含无法静态证明的节点，需人工复核"}),
            );
        }
    }

    // 2. 检出定时器/计数器预设值被私自篡改
    let before_tc = timer_counter_presets(before_il);
    let after_tc = timer_counter_presets(after_il);
    let all_tc: BTreeSet<&String> = before_tc.keys().chain(after_tc.keys()).collect();
    for dev in all_tc {
        let b_vals: Vec<String> = before_tc
            .get(dev)
            .into_iter()
            .flatten()
            .map(|(_, v)| v.clone())
            .collect();
        let a_vals: Vec<String> = after_tc
            .get(dev)
            .into_iter()
            .flatten()
            .map(|(_, v)| v.clone())
            .collect();
        if b_vals != a_vals {
            medium += 1;
            findings.push(json!({
                "severity": "medium",
                "code": "timer_counter_preset_changed",
                "device": dev,
                "before": b_vals,
                "after": a_vals,
                "message": format!("定时/计数器 {dev} 设定值由 {:?} 变更为 {:?}，请核对节拍与超时保护", b_vals, a_vals)
            }));
        }
    }

    // 3. 检出比较阈值或常量传送变更
    let before_const = constant_sites(before_il);
    let after_const = constant_sites(after_il);
    let added_const: Vec<String> = after_const.difference(&before_const).cloned().collect();
    let removed_const: Vec<String> = before_const.difference(&after_const).cloned().collect();
    if !added_const.is_empty() || !removed_const.is_empty() {
        medium += 1;
        findings.push(json!({
            "severity": "medium",
            "code": "constant_or_compare_changed",
            "removed": removed_const,
            "added": added_const,
            "message": "程序中的数值比较阈值或常量传送指令发生变化，建议复核工艺参数"
        }));
    }

    if drifted && findings.is_empty() {
        low += 1;
        findings.push(json!({
            "severity": "low",
            "code": "non_critical_drift",
            "message": "所选程序存在差异，未命中已知高/中风险规则。未证明逻辑等价"
        }));
    }

    let risk_level = if high > 0 {
        "high"
    } else if medium > 0 {
        "medium"
    } else if low > 0 {
        "low"
    } else {
        "none"
    };

    Ok(json!({
        "ok": true,
        "beforeProject": before_name,
        "afterProject": after_name,
        "beforeCpu": before_cpu,
        "afterCpu": after_cpu,
        "beforeProgramSha256": before_sha,
        "afterProgramSha256": after_sha,
        "drifted": drifted,
        "riskLevel": risk_level,
        "riskCounts": {"high": high, "medium": medium, "low": low},
        "findings": findings,
        "readOnly": true,
        "physicalPlc": false
    }))
}

/// 工作区版基线漂移比对入口（支持只读快照与工作区程序，按名称字典序加锁防死锁）。
pub fn baseline_drift(ws: &Workspace, args: &Value) -> Res<Value> {
    let before_name = crate::text(args, "before_name", "")?;
    let after_name = crate::text(args, "after_name", "")?;
    if before_name.is_empty() || after_name.is_empty() {
        return Err("必须指定 before_name 与 after_name".into());
    }
    let (first, last) = if before_name.to_ascii_lowercase() <= after_name.to_ascii_lowercase() {
        (before_name, after_name)
    } else {
        (after_name, before_name)
    };
    let _a = ws.read_lock(first)?;
    let _b = if first.eq_ignore_ascii_case(last) {
        None
    } else {
        ws.read_lock(last)?
    };
    let (b_cpu, b_il) = ws.program(before_name)?;
    let (a_cpu, a_il) = ws.program(after_name)?;
    if b_il.len().max(a_il.len()) > 8192 {
        return Err("每版程序最多8192条指令".into());
    }
    let b_rungs = logic::build(&b_il, b_cpu.to_ascii_uppercase().starts_with("FX"))?;
    let a_rungs = logic::build(&a_il, a_cpu.to_ascii_uppercase().starts_with("FX"))?;
    let mut report = baseline_drift_programs(
        before_name,
        &b_cpu,
        &b_il,
        &b_rungs,
        after_name,
        &a_cpu,
        &a_il,
        &a_rungs,
    )?;
    if let Some(hash) = report["afterProgramSha256"].as_str().map(str::to_owned) {
        handover::attach_receipt(ws, after_name, &a_cpu, &hash, "baseline_drift", &mut report);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage;

    #[test]
    fn io_table_check_finds_undeclared_direction_mismatch_and_width_overflow() {
        let p = il::parse("LD X0\nAND X1\nOUT Y0\nEND").unwrap();
        let sites = usage(&p, false, "FX3U").unwrap();
        let comments = BTreeMap::from([("X0".into(), "旧注释".into())]);
        let csv_text = "\u{feff}软元件,类型,注释,端子号\nX0,输出,启动按钮,TB1-1\nY0,输出,这是一个明显超过三十二个半角字符宽度的超长电机输出说明,TB2-1\nY5,输出,备用阀,TB2-5\n";
        let report = io_table_check(
            "line1",
            "FX3U",
            &sites,
            &comments,
            &json!({"io_csv": csv_text}),
        )
        .unwrap();
        assert_eq!(report["consistent"], false, "{report}");
        assert_eq!(report["counts"]["directionConflicts"], 1);
        assert_eq!(report["counts"]["undeclaredInSheet"], 1); // X1 漏登
        assert_eq!(report["counts"]["missingInProgram"], 1); // Y5 未用
        assert_eq!(report["counts"]["commentMismatches"], 3); // X0 变更 + Y0/Y5 工程缺注释
        assert_eq!(report["counts"]["commentWidthWarnings"], 1);
        assert_eq!(report["suggestedDeviceComments"]["X0"], "启动按钮");
    }

    #[test]
    fn indirect_physical_writes_keep_their_enable_conditions() {
        for (op, count) in [("PLS Y1", 1), ("CMP D0 D2 Y1", 3), ("MOV D0 K1Y4", 4)] {
            let old = il::parse(&format!("LD X0\nAND X7\n{op}\nEND")).unwrap();
            let new = il::parse(&format!("LD X0\n{op}\nEND")).unwrap();
            let br = logic::build(&old, true).unwrap();
            let ar = logic::build(&new, true).unwrap();
            let report =
                baseline_drift_programs("old", "FX3U", &old, &br, "new", "FX3U", &new, &ar)
                    .unwrap();
            let issues = report["findings"].as_array().unwrap();
            assert_eq!(issues.len(), count, "{op} {report}");
            assert!(issues
                .iter()
                .all(|f| f["code"] == "interlock_contact_removed"));
        }
    }

    #[test]
    fn baseline_drift_flags_removed_interlock_m8000_bypass_and_timer_change() {
        let base =
            il::parse("LD X0\nANI Y1\nOUT Y0\nLD X2\nOUT T0 K10\nLD X3\nMOV K100 D0\nEND").unwrap();
        let curr = il::parse(
            "LD X0\nOR M8000\nOUT Y0\nLD X2\nOUT T0 K100\nLD X3\nMOV K500 D0\nLD X4\nOUT Y2\nEND",
        )
        .unwrap();
        let br = logic::build(&base, true).unwrap();
        let cr = logic::build(&curr, true).unwrap();
        let report =
            baseline_drift_programs("base", "FX3U", &base, &br, "site", "FX3U", &curr, &cr)
                .unwrap();
        assert_eq!(report["drifted"], true);
        assert_eq!(report["riskLevel"], "high", "{report}");
        assert!(report["riskCounts"]["high"].as_u64().unwrap() >= 3);
        assert!(report["riskCounts"]["medium"].as_u64().unwrap() >= 2);
    }
}
