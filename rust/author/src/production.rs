//! 生产环境扩展能力：电气 I/O 点表一致性核验与现场程序防篡改基线比对。
use crate::{
    analysis::Sites,
    handover,
    il::{self, Ins},
    logic::{self, Contact, Rung},
    validate, Res, Workspace,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// 计算字符串在 GX Works2 注释表中的显示宽度（ASCII 半角计 1，非 ASCII 全角计 2）。
fn display_width(text: &str) -> usize {
    text.chars().map(|ch| if ch.is_ascii() { 1 } else { 2 }).sum()
}

/// 归类表头列用途，支持中英文常见电气图纸点表列名。
fn header_role(raw: &str) -> Option<&'static str> {
    let key = raw.trim().trim_start_matches('\u{feff}').to_ascii_lowercase();
    match key.as_str() {
        "软元件" | "地址" | "点位" | "plc地址" | "device" | "address" | "io" | "tag" => {
            Some("device")
        }
        "注释" | "描述" | "名称" | "功能" | "说明" | "comment" | "description" | "name" | "label" => {
            Some("comment")
        }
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
    if v.contains("输入") || matches!(v.as_str(), "in" | "input" | "di" | "ai" | "x") {
        Some("input")
    } else if v.contains("输出") || matches!(v.as_str(), "out" | "output" | "do" | "ao" | "y") {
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

    let mut sheet_entries: BTreeMap<String, (String, Option<&'static str>, String)> = BTreeMap::new();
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
        let Some(dev) = validate::canonical(raw_dev) else {
            invalid_rows.push(json!({"row": row_no, "device": raw_dev, "reason": "无效软元件格式"}));
            continue;
        };
        let comment = cmt_col
            .and_then(|c| record.get(c))
            .unwrap_or("")
            .trim()
            .to_string();
        let dir = dir_col
            .and_then(|c| record.get(c))
            .and_then(normalize_direction);
        let terminal = term_col
            .and_then(|c| record.get(c))
            .unwrap_or("")
            .trim()
            .to_string();

        if sheet_entries.contains_key(&dev) {
            invalid_rows.push(json!({"row": row_no, "device": dev, "reason": "点表内重复登记同一软元件"}));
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
    let mut comment_mismatches = Vec::new();
    let mut suggested_comments = BTreeMap::new();

    for (dev, (sheet_cmt, _, terminal)) in &sheet_entries {
        if !program_devices.contains(dev) {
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

    let consistent = invalid_rows.is_empty()
        && direction_conflicts.is_empty()
        && undeclared_in_sheet.is_empty()
        && comment_mismatches.is_empty();

    Ok(json!({
        "ok": true,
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

/// 汇总某输出软元件所有驱动梯级的逻辑触点指纹集合。
fn output_conditions(rungs: &[Rung]) -> BTreeMap<String, Vec<(usize, String, Vec<Contact>)>> {
    let mut map: BTreeMap<String, Vec<(usize, String, Vec<Contact>)>> = BTreeMap::new();
    for r in rungs {
        if !matches!(r.ins.op.as_str(), "OUT" | "SET") {
            continue;
        }
        let Some(dev) = r.ins.args.first().and_then(|s| validate::canonical(s)) else {
            continue;
        };
        if !dev.starts_with(['Y', 'M', 'S']) {
            continue;
        }
        let mut cs = Vec::new();
        if let Some(node) = &r.node {
            logic::leaves(node, &mut cs);
        }
        map.entry(dev).or_default().push((
            r.steps.1 + 1,
            r.ins.op.clone(),
            cs,
        ));
    }
    map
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
            && ins
                .args
                .iter()
                .any(|a| a.starts_with(['K', 'H']) && a.len() >= 2)
        {
            out.insert(ins.body());
        }
    }
    out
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
) -> Value {
    let before_text = il::render(before_il);
    let after_text = il::render(after_il);
    let before_sha = handover::digest(before_text.as_bytes());
    let after_sha = handover::digest(after_text.as_bytes());
    let drifted = before_sha != after_sha || before_cpu != after_cpu;

    let mut findings: Vec<Value> = Vec::new();
    let mut high = 0usize;
    let mut medium = 0usize;
    let mut low = 0usize;

    let before_outs = output_conditions(before_rungs);
    let after_outs = output_conditions(after_rungs);

    // 1. 检出新增物理输出驱动、新增 M8000 常通旁路、以及被删减的常闭互锁/条件触点
    for (dev, after_list) in &after_outs {
        let before_list = before_outs.get(dev);
        if before_list.is_none() && dev.starts_with('Y') {
            high += 1;
            findings.push(json!({
                "severity": "high",
                "code": "new_physical_output_write",
                "device": dev,
                "lines": after_list.iter().map(|(l, _, _)| *l).collect::<Vec<_>>(),
                "message": format!("现场程序新增了基线中不存在的物理输出 {dev} 驱动，须立即核对工艺与安全联锁")
            }));
            continue;
        }
        let had_m8000 = before_list.is_some_and(|list| {
            list.iter()
                .any(|(_, _, cs)| cs.iter().any(|c| c.device == "M8000" && !c.negated))
        });
        let now_m8000 = after_list
            .iter()
            .any(|(_, _, cs)| cs.iter().any(|c| c.device == "M8000" && !c.negated));
        if !had_m8000 && now_m8000 {
            high += 1;
            findings.push(json!({
                "severity": "high",
                "code": "bypass_m8000_added",
                "device": dev,
                "message": format!("输出 {dev} 回路新增了常通触点 M8000，疑似存在现场短接旁路行为")
            }));
        }

        if let Some(prev) = before_list {
            let prev_nc: BTreeSet<String> = prev
                .iter()
                .flat_map(|(_, _, cs)| cs.iter().filter(|c| c.negated).map(|c| c.device.clone()))
                .collect();
            let curr_nc: BTreeSet<String> = after_list
                .iter()
                .flat_map(|(_, _, cs)| cs.iter().filter(|c| c.negated).map(|c| c.device.clone()))
                .collect();
            let removed_nc: Vec<String> = prev_nc.difference(&curr_nc).cloned().collect();
            if !removed_nc.is_empty() {
                high += 1;
                findings.push(json!({
                    "severity": "high",
                    "code": "interlock_contact_removed",
                    "device": dev,
                    "removedContacts": removed_nc,
                    "message": format!("输出 {dev} 回路删减了原有常闭/互锁触点 {:?}，存在安全条件被屏蔽风险", removed_nc)
                }));
            }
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
            "message": "程序存在细微逻辑或注释差异，未触发高/中风险篡改规则"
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

    json!({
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
    })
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
    let report = baseline_drift_programs(
        before_name,
        &b_cpu,
        &b_il,
        &b_rungs,
        after_name,
        &a_cpu,
        &a_il,
        &a_rungs,
    );
    if let Some(hash) = report["afterProgramSha256"].as_str() {
        handover::remember(ws, after_name, &a_cpu, hash, "baseline_drift", before_name, &report);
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
        let report = io_table_check("line1", "FX3U", &sites, &comments, &json!({"io_csv": csv_text})).unwrap();
        assert_eq!(report["consistent"], false, "{report}");
        assert_eq!(report["counts"]["directionConflicts"], 1);
        assert_eq!(report["counts"]["undeclaredInSheet"], 1); // X1 漏登
        assert_eq!(report["counts"]["missingInProgram"], 1); // Y5 未用
        assert_eq!(report["counts"]["commentMismatches"], 3); // X0 变更 + Y0/Y5 工程缺注释
        assert_eq!(report["counts"]["commentWidthWarnings"], 1);
        assert_eq!(report["suggestedDeviceComments"]["X0"], "启动按钮");
    }

    #[test]
    fn baseline_drift_flags_removed_interlock_m8000_bypass_and_timer_change() {
        let base = il::parse("LD X0\nANI Y1\nOUT Y0\nLD X2\nOUT T0 K10\nLD X3\nMOV K100 D0\nEND").unwrap();
        let curr = il::parse("LD X0\nOR M8000\nOUT Y0\nLD X2\nOUT T0 K100\nLD X3\nMOV K500 D0\nLD X4\nOUT Y2\nEND").unwrap();
        let br = logic::build(&base, true).unwrap();
        let cr = logic::build(&curr, true).unwrap();
        let report = baseline_drift_programs("base", "FX3U", &base, &br, "site", "FX3U", &curr, &cr);
        assert_eq!(report["drifted"], true);
        assert_eq!(report["riskLevel"], "high", "{report}");
        assert!(report["riskCounts"]["high"].as_u64().unwrap() >= 3);
        assert!(report["riskCounts"]["medium"].as_u64().unwrap() >= 2);
    }
}
