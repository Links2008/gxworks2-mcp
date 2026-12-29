//! 生产级 PLC 静态安全门禁引擎：基于逻辑条件树与软元件读写位点，检测出厂前红线风险。
use crate::{
    analysis::Sites,
    fx,
    il::{self, Ins},
    logic::{Node, Rung},
    validate, Res,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const RULES_VERSION: &str = "1.1.0";

/// 判断给定逻辑条件树是否在所有导通路径上都必须满足目标触点（防并联旁路绕过）。
/// `required_negated = true` 表示必须串联常闭触点（如互锁 LDI Y1），`false` 表示常开触点（如常闭急停按钮接法 LD X0）。
fn must_hold(node: Option<&Node>, target: &str, required_negated: bool) -> bool {
    let Some(node) = node else {
        return false;
    };
    match node {
        Node::Leaf(c) => {
            c.edge.is_none()
                && c.negated == required_negated
                && validate::canonical(&c.device).as_deref() == Some(target)
        }
        // 串联（AND）：任一支路满足即可保证整条链路受控
        Node::Join(true, children) => children
            .iter()
            .any(|child| must_hold(Some(child), target, required_negated)),
        // 并联（OR）：所有并联分支都必须受控，防止某一条支路旁路急停或互锁
        Node::Join(false, children) => {
            !children.is_empty()
                && children
                    .iter()
                    .all(|child| must_hold(Some(child), target, required_negated))
        }
        Node::Inv(_) => false,
    }
}

// Requiring an input to SET a latch does not release it. For RST, the
// asserted stop alone must be sufficient, even when all other inputs vary.
fn stop_suffices(node: &Node, stop: &str, active_low: bool) -> bool {
    match node {
        Node::Leaf(c) => {
            c.edge.is_none()
                && c.negated == active_low
                && validate::canonical(&c.device).as_deref() == Some(stop)
        }
        Node::Join(true, children) => {
            !children.is_empty() && children.iter().all(|c| stop_suffices(c, stop, active_low))
        }
        Node::Join(false, children) => children.iter().any(|c| stop_suffices(c, stop, active_low)),
        Node::Inv(_) => false,
    }
}

/// 估算某条写指令对其目标 D 寄存器的字宽（16 位=1 字，32 位=2 字，DMUL/DDIV=4 字）。
fn write_word_width(ins: &Ins) -> usize {
    let base = fx::base(&ins.op);
    if let Some((_, bits, words)) = il::action(base) {
        return if bits == 32 {
            words.max(2)
        } else {
            words.max(1)
        };
    }
    match base {
        "DFMOV" | "DFROM" | "DTO" | "DLIMIT" | "DBAND" | "DZONE" | "DSCL" | "DABS" => 2,
        op if fx::wide(op, 0) => 2,
        _ => 1,
    }
}

/// 规范化配置项中的软元件地址数组，拒绝非法格式。
fn parse_device_list(args: &Value, key: &str, max_items: usize) -> Res<Vec<String>> {
    let Some(raw) = args.get(key).filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let arr = raw
        .as_array()
        .ok_or_else(|| format!("{key} 必须是软元件字符串数组"))?;
    if arr.len() > max_items {
        return Err(format!("{key} 最多允许 {max_items} 项"));
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| format!("{key} 元素必须是字符串"))?;
        let canon = validate::canonical(s).ok_or_else(|| format!("{key} 包含无效软元件: {s}"))?;
        out.push(canon);
    }
    Ok(out)
}

/// 规范化互斥输出对，例如 `[["Y0","Y1"], ["Y2","Y3"]]`。
fn parse_mutex_pairs(args: &Value) -> Res<Vec<(String, String)>> {
    let Some(raw) = args.get("mutex_pairs").filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let arr = raw
        .as_array()
        .ok_or("mutex_pairs 必须是二元软元件数组列表")?;
    if arr.len() > 64 {
        return Err("mutex_pairs 最多允许 64 组".into());
    }
    let mut pairs = Vec::with_capacity(arr.len());
    for item in arr {
        let pair = item
            .as_array()
            .filter(|p| p.len() == 2)
            .ok_or("mutex_pairs 每组必须恰好包含 2 个软元件")?;
        let a = pair[0]
            .as_str()
            .and_then(validate::canonical)
            .ok_or("mutex_pairs 包含无效软元件")?;
        let b = pair[1]
            .as_str()
            .and_then(validate::canonical)
            .ok_or("mutex_pairs 包含无效软元件")?;
        if a == b {
            return Err(format!("mutex_pairs 不能将同一软元件 {a} 与自身配对"));
        }
        pairs.push((a, b));
    }
    Ok(pairs)
}

/// 判断某条指令是否属于对指定软元件的激活驱动（OUT / SET）。
fn rung_drives_device(rung: &Rung, target: &str) -> bool {
    matches!(rung.ins.op.as_str(), "OUT" | "SET")
        && rung
            .ins
            .args
            .first()
            .and_then(|a| validate::canonical(a))
            .as_deref()
            == Some(target)
}

/// 执行生产级静态安全审查，输出可直接用于门禁阻断和交付报告的结构化证据。
pub fn audit(
    name: &str,
    cpu: &str,
    program: &[Ins],
    rungs: &[Rung],
    sites: &Sites,
    comments: &BTreeMap<String, String>,
    args: &Value,
) -> Res<Value> {
    let mutex_pairs = parse_mutex_pairs(args)?;
    let estop_devices = parse_device_list(args, "estop_devices", 16)?;
    let explicit_critical = parse_device_list(args, "critical_outputs", 128)?;
    let estop_active_low = args
        .get("estop_active_low")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let mut blockers: Vec<Value> = Vec::new();
    let mut warnings: Vec<Value> = Vec::new();
    if il::has_unreachable_code(program) {
        blockers.push(json!({"code":"code_after_end","severity":"blocker",
            "line":il::scan_program(program).len(),"message":"首个 END 后仍有指令，该部分不参与驱动和复位判断"}));
    }
    let program = il::scan_program(program);

    // Only direct OUT/SET writers have a condition tree that these rules can prove.
    let policy = json!({"mutex_pairs":mutex_pairs,"estop_devices":estop_devices,
        "critical_outputs":explicit_critical,"estop_active_low":estop_active_low});
    let mut requested: BTreeSet<String> = explicit_critical.iter().cloned().collect();
    for (a, b) in &mutex_pairs {
        requested.extend([a.clone(), b.clone()]);
    }
    let mut protected: BTreeSet<String> = explicit_critical.iter().cloned().collect();
    if !estop_devices.is_empty() && protected.is_empty() {
        protected.extend(
            sites
                .iter()
                .filter(|(d, list)| {
                    d.starts_with('Y')
                        && list
                            .iter()
                            .any(|e| e["kind"].as_str().unwrap_or("").contains('W'))
                })
                .map(|(d, _)| d.clone()),
        );
    }
    requested.extend(protected.iter().cloned());
    let mut matched = BTreeMap::new();
    let mut unresolved = Vec::new();
    if !estop_devices.is_empty() && protected.is_empty() {
        blockers.push(json!({"code":"no_protected_outputs","severity":"blocker",
            "message":"已指定急停条件，但本程序未找到受控输出，无法评估"}));
    }
    if !explicit_critical.is_empty() && estop_devices.is_empty() {
        blockers.push(json!({"code":"missing_estop_policy","severity":"blocker",
            "message":"指定了关键输出但没有提供急停条件，覆盖未评估"}));
    }
    for dev in &requested {
        let drivers: BTreeSet<_> = rungs
            .iter()
            .filter(|r| rung_drives_device(r, dev))
            .map(|r| r.steps.1 + 1)
            .collect();
        let unsupported: Vec<_> = sites
            .get(dev)
            .into_iter()
            .flatten()
            .filter(|s| s["kind"].as_str().unwrap_or("").contains('W'))
            .filter_map(|s| s["rung"].as_u64().map(|n| n as usize))
            .filter(|i| {
                !drivers.contains(&(i + 1)) && !matches!(program[*i].op.as_str(), "RST" | "ZRST")
            })
            .map(|i| i + 1)
            .collect();
        if drivers.is_empty() || !unsupported.is_empty() {
            unresolved.push(dev);
            blockers.push(json!({"code":"target_not_fully_evaluated","severity":"blocker",
                "device":dev,"unsupportedLines":unsupported,
                "message":format!("{dev} 在所选程序中找不到直接驱动，或存在未覆盖的写入，请核对地址和程序块")}));
        }
        if !drivers.is_empty() {
            matched.insert(dev, drivers);
        }
    }
    // 1. 双字寄存器宽度混写/踩踏与物理输出位组重叠写入检查
    let mut word_overlap_issues = Vec::new();
    let mut indexed_writes = BTreeSet::new();
    for (dev, entries) in sites {
        let writers: Vec<&Value> = entries
            .iter()
            .filter(|e| e["kind"].as_str().unwrap_or("").contains('W'))
            .collect();
        let indexed = writers.iter().any(|e| e["indexed"] == true);
        for writer in writers.iter().filter(|e| e["indexed"] == true) {
            if let (Some(i), Some(base)) = (writer["rung"].as_u64(), writer["baseDevice"].as_str())
            {
                indexed_writes.insert((i + 1, base));
            }
        }
        if writers.len() <= 1 {
            continue;
        }
        if dev.starts_with('D') {
            let mut widths = BTreeSet::new();
            let mut starts = BTreeSet::new();
            let mut lines = Vec::new();
            for w in &writers {
                if let Some(idx) = w["rung"].as_u64().map(|n| n as usize) {
                    if let Some(ins) = program.get(idx) {
                        widths.insert(write_word_width(ins));
                        starts.insert(w["baseDevice"].as_str().unwrap_or(dev));
                        lines.push(json!({"line": idx + 1, "instruction": ins.body()}));
                    }
                }
            }
            if widths.len() > 1 || starts.len() > 1 {
                let issue = json!({
                    "code": if indexed {"possible_indexed_overlap"} else {"word_width_overlap"},
                    "severity": "blocker",
                    "device": dev,
                    "indexDependent":indexed,
                    "message": if indexed {format!("按零偏移计算，{dev} 可能发生写入交叠，请核对运行时变址值及写入范围")}
                        else {format!("寄存器 {dev} 存在写入范围交叠，请核对写入地址、条件和执行顺序")},
                    "writers": lines
                });
                word_overlap_issues.push(issue.clone());
                blockers.push(issue);
            }
        } else if dev.starts_with('Y') {
            let has_group_or_data_write = writers.iter().any(|w| {
                w["rung"]
                    .as_u64()
                    .and_then(|idx| program.get(idx as usize))
                    .is_some_and(|ins| !ins.coil())
            });
            if has_group_or_data_write {
                let lines: Vec<Value> = writers
                    .iter()
                    .filter_map(|w| {
                        let idx = w["rung"].as_u64()? as usize;
                        let ins = program.get(idx)?;
                        Some(json!({"line": idx + 1, "instruction": ins.body()}))
                    })
                    .collect();
                let issue = json!({
                    "code": if indexed {"possible_indexed_overlap"} else {"physical_output_overlap"},
                    "severity": "blocker",
                    "device": dev,
                    "indexDependent":indexed,
                    "message": if indexed {format!("按零偏移计算，物理输出 {dev} 可能发生交叠，请核对运行时变址值")}
                        else {format!("物理输出 {dev} 存在多处写入，包含位组或数据指令")},
                    "writers": lines
                });
                word_overlap_issues.push(issue.clone());
                blockers.push(issue);
            }
        }
    }

    if !indexed_writes.is_empty() {
        warnings.push(json!({"code":"indexed_write_range_unverified","severity":"warning",
            "writes":indexed_writes.iter().map(|(line,operand)|json!({"line":line,"operand":operand})).collect::<Vec<_>>(),
            "message":"变址写入只展开零偏移候选范围，实际覆盖地址取决于运行时索引，不能据此排除交叠。"}));
    }

    // 2. 互斥输出对（正反转/升降/夹紧松开）互锁审计
    let mut mutex_issues = Vec::new();
    for (a, b) in &mutex_pairs {
        for (driver, other) in [(a.as_str(), b.as_str()), (b.as_str(), a.as_str())] {
            for r in rungs.iter().filter(|r| rung_drives_device(r, driver)) {
                if !must_hold(r.node.as_ref(), other, true) {
                    let issue = json!({
                        "code": "missing_mutex_interlock",
                        "severity": "blocker",
                        "device": driver,
                        "counterpart": other,
                        "line": r.steps.1 + 1,
                        "instruction": r.ins.body(),
                        "condition": r.node.as_ref().map(|n| n.display(false)).unwrap_or_else(|| "None".into()),
                        "message": format!("互斥输出 {driver} 驱动回路未在全部导通路径串联对方常闭互锁触点 !{other}")
                    });
                    mutex_issues.push(issue.clone());
                    blockers.push(issue);
                }
            }
        }
    }

    // 3. 急停/安全回路串联覆盖审计
    let mut estop_issues = Vec::new();
    let mut latch_evidence = Vec::new();
    if !estop_devices.is_empty() {
        let targets = protected;
        // 常闭急停按钮（active_low=true）正常运行时为 1，回路须串联常开触点 LD X0（negated=false）；
        // 常开急停按钮（active_low=false）正常运行时为 0，回路须串联常闭触点 LDI X0（negated=true）。
        let required_negated = !estop_active_low;
        for target in &targets {
            let sets: Vec<_> = rungs
                .iter()
                .filter(|r| r.ins.op == "SET" && rung_drives_device(r, target))
                .collect();
            if !sets.is_empty() {
                let reset_lines: BTreeSet<_> = sites
                    .get(target)
                    .into_iter()
                    .flatten()
                    .filter(|s| s["kind"] == "W" && s["indexed"] != true)
                    .filter_map(|s| s["rung"].as_u64().map(|n| n as usize))
                    .filter(|&i| matches!(program[i].op.as_str(), "RST" | "ZRST"))
                    .collect();
                let resets: Vec<_> = rungs
                    .iter()
                    .filter(|r| reset_lines.contains(&r.steps.1))
                    .collect();
                let missing: Vec<_> = estop_devices
                    .iter()
                    .filter(|stop| {
                        !resets.iter().any(|r| {
                            r.node
                                .as_ref()
                                .is_some_and(|node| stop_suffices(node, stop, estop_active_low))
                        })
                    })
                    .collect();
                let paths = |rows: &[&Rung]| {
                    rows.iter()
                        .map(|r| {
                            json!({
                    "line":r.steps.1 + 1,"instruction":r.ins.body(),
                    "condition":r.node.as_ref().map(|n|n.display(false))})
                        })
                        .collect::<Vec<_>>()
                };
                latch_evidence.push(json!({"device":target,"sets":paths(&sets),"resets":paths(&resets),
                    "unprovenStops":missing,"historyVerified":false,"scope":"static_conditions_only"}));
                if !missing.is_empty() {
                    let issue = json!({"code":"latched_estop_reset_unproven","severity":"blocker",
                        "device":target,"unprovenStops":missing,
                        "message":format!("未证实急停能独立触发 {target} 的复位。请核对已置位状态下的停机路径和扫描顺序。")});
                    estop_issues.push(issue.clone());
                    blockers.push(issue);
                }
            }
            for r in rungs.iter().filter(|r| rung_drives_device(r, target)) {
                let covered = estop_devices
                    .iter()
                    .all(|es| must_hold(r.node.as_ref(), es, required_negated));
                if !covered {
                    let issue = json!({
                        "code": "missing_estop_interlock",
                        "severity": "blocker",
                        "device": target,
                        "estopDevices": estop_devices,
                        "line": r.steps.1 + 1,
                        "instruction": r.ins.body(),
                        "condition": r.node.as_ref().map(|n| n.display(false)).unwrap_or_else(|| "None".into()),
                        "message": format!("受控输出 {target} 的驱动回路未在全部导通路径串联急停条件 {:?}", estop_devices)
                    });
                    estop_issues.push(issue.clone());
                    blockers.push(issue);
                }
            }
        }
    }

    // 4. 孤儿 SET（无对应 RST / ZRST）及 STL 死步检查
    let mut set_targets: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut reset_targets: BTreeSet<String> = BTreeSet::new();
    for (idx, ins) in program.iter().enumerate() {
        match ins.op.as_str() {
            "SET" => {
                if let Some(dev) = ins.args.first().and_then(|s| validate::canonical(s)) {
                    set_targets.entry(dev).or_default().push(idx + 1);
                }
            }
            "RST" => {
                if let Some(dev) = ins.args.first().and_then(|s| validate::canonical(s)) {
                    reset_targets.insert(dev);
                }
            }
            op if fx::base(op) == "ZRST" && ins.args.len() == 2 => {
                if let Some((start, end)) = fx::range(&ins.args[0], &ins.args[1]) {
                    for offset in 0..=(end - start.number) {
                        if let Some(dev) = validate::canonical(&start.at(offset)) {
                            reset_targets.insert(dev);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    // STL 状态步可通过向后继步 SET 自动复位当前活动步，因此记录有出边的 STL 步为可自动退出
    let mut stl_states_with_outgoing = BTreeSet::new();
    let mut stl_states_all = BTreeSet::new();
    let mut current_stl: Vec<String> = Vec::new();
    for (_, ins, follows_stl) in il::scan_steps(program) {
        match ins.op.as_str() {
            "STL" => {
                if !follows_stl {
                    current_stl.clear();
                }
                if let Some(s) = ins.args.first().and_then(|v| validate::canonical(v)) {
                    stl_states_all.insert(s.clone());
                    current_stl.push(s);
                }
            }
            "RET" | "END" | "FEND" => current_stl.clear(),
            "SET" => {
                if let Some(dst) = ins.args.first().and_then(|v| validate::canonical(v)) {
                    if dst.starts_with('S') && !current_stl.is_empty() {
                        for src in &current_stl {
                            if src != &dst {
                                stl_states_with_outgoing.insert(src.clone());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let mut latch_issues = Vec::new();
    for (dev, lines) in &set_targets {
        let auto_cleared_stl = dev.starts_with('S') && stl_states_with_outgoing.contains(dev);
        if !reset_targets.contains(dev) && !auto_cleared_stl {
            let severity = if dev.starts_with('Y') {
                "blocker"
            } else {
                "warning"
            };
            let issue = json!({
                "code": "unreset_latch",
                "severity": severity,
                "device": dev,
                "lines": lines,
                "message": format!("软元件 {dev} 仅存在 SET 置位而无对应 RST/ZRST 复位路径")
            });
            latch_issues.push(issue.clone());
            if severity == "blocker" {
                blockers.push(issue);
            } else {
                warnings.push(issue);
            }
        }
    }

    let mut dead_steps = Vec::new();
    for state in &stl_states_all {
        if !stl_states_with_outgoing.contains(state) && !reset_targets.contains(state) {
            let issue = json!({
                "code": "stl_dead_step",
                "severity": "warning",
                "device": state,
                "message": format!("步进状态 {state} 缺少向其他步转移的 SET 或 RST 退出路径，存在卡步风险")
            });
            dead_steps.push(issue.clone());
            warnings.push(issue);
        }
    }

    // 5. 未注释物理 I/O（X/Y）检查
    let mut normalized_comments = BTreeMap::new();
    for (k, v) in comments {
        if let Some(c) = validate::canonical(k) {
            if !v.trim().is_empty() {
                normalized_comments.insert(c, v.trim().to_string());
            }
        }
    }
    let uncommented_io: Vec<String> = sites
        .keys()
        .filter(|d| d.starts_with(['X', 'Y']) && !normalized_comments.contains_key(*d))
        .cloned()
        .collect();
    if !uncommented_io.is_empty() {
        warnings.push(json!({
            "code": "uncommented_io",
            "severity": "warning",
            "devices": uncommented_io,
            "message": format!("{} 个物理 I/O 软元件缺少注释，建议交付前补齐", uncommented_io.len())
        }));
    }

    let passed = blockers.is_empty();
    let risk_level = if !blockers.is_empty() {
        "high"
    } else if !warnings.is_empty() {
        "medium"
    } else {
        "low"
    };

    Ok(json!({
        "ok": true,
        "project": name,
        "cpu": cpu,
        "passed": passed,
        "analysisScope":"selected_program",
        "policy":policy, "rulesVersion":RULES_VERSION,
        "policySha256":crate::handover::digest(policy.to_string().as_bytes()),
        "commentsSha256":crate::handover::digest(serde_json::to_string(comments).unwrap().as_bytes()),
        "coverage":{"requested":requested,"matchedLines":matched,"unresolved":unresolved,
          "latchedOutputs":latch_evidence,"indexedWriteRangesVerified":indexed_writes.is_empty(),
          "mutexConfigured":!mutex_pairs.is_empty(),"estopConfigured":!estop_devices.is_empty()},
        "riskLevel": risk_level,
        "blockerCount": blockers.len(),
        "warningCount": warnings.len(),
        "blockers": blockers,
        "warnings": warnings,
        "checks": {
            "wordOverlap": word_overlap_issues.len(),
            "mutexInterlock": mutex_issues.len(),
            "estopCoverage": estop_issues.len(),
            "unresetLatches": latch_issues.len(),
            "stlDeadSteps": dead_steps.len(),
            "uncommentedIo": uncommented_io.len()
        },
        "readOnly": true,
        "physicalPlc": false,
        "note": "静态安全门禁仅核对程序结构、互锁与注释完备性，不能替代虚拟仿真与现场急停硬接线验收。"
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{il, logic, usage};

    fn run_audit(src: &str, comments: &[(&str, &str)], args: Value) -> Value {
        let p = il::parse(src).unwrap();
        let rs = logic::build(&p, true).unwrap();
        let sites = usage(&p, false, "FX3U").unwrap();
        let map = comments
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        audit("demo", "FX3U", &p, &rs, &sites, &map, &args).unwrap()
    }

    #[test]
    fn unreachable_reset_cannot_clear_a_latch_in_an_imported_project() {
        let report = run_audit("LD X0\nSET Y0\nEND\nLD X1\nRST Y0\nEND", &[], json!({}));
        assert_eq!(report["passed"], false);
        assert_eq!(report["checks"]["unresetLatches"], 1);
        assert!(report["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["code"] == "code_after_end"));
    }

    #[test]
    fn each_stop_must_independently_release_a_latched_output() {
        for (input, want) in [("LD X7\nAND X6", false), ("LD X7\nOR X6", true)] {
            let report = run_audit(
                &format!("LD X0\nANI X7\nANI X6\nSET Y0\n{input}\nRST Y0\nEND"),
                &[],
                json!({"critical_outputs":["Y0"],"estop_devices":["X7","X6"],"estop_active_low":false}),
            );
            assert_eq!(report["passed"], want, "{report}");
            assert_eq!(
                report["coverage"]["latchedOutputs"][0]["historyVerified"],
                false
            );
        }
    }

    #[test]
    fn detects_word_overlap_mutex_estop_and_unreset_output() {
        let src = "\
LD X0
DMOV K70000 D10
LD X1
MOV K1 D11
LD X2
OR X3
OUT Y0
LD X4
SET Y1
END";
        let report = run_audit(
            src,
            &[("X0", "使能"), ("Y0", "正转")],
            json!({
                "mutex_pairs": [["Y0", "Y1"]],
                "estop_devices": ["X7"]
            }),
        );
        assert_eq!(report["passed"], false, "{report}");
        assert_eq!(report["riskLevel"], "high");
        assert!(report["checks"]["wordOverlap"].as_u64().unwrap() >= 1);
        assert!(report["checks"]["mutexInterlock"].as_u64().unwrap() >= 2);
        assert!(report["checks"]["estopCoverage"].as_u64().unwrap() >= 2);
        assert!(report["checks"]["unresetLatches"].as_u64().unwrap() >= 1);
        assert!(report["checks"]["uncommentedIo"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn passes_when_interlock_estop_reset_and_comments_are_complete() {
        let src = "\
LD X0
AND X7
ANI Y1
OUT Y0
LD X1
AND X7
ANI Y0
OUT Y1
LD X2
SET M10
LD X3
RST M10
END";
        let report = run_audit(
            src,
            &[
                ("X0", "正转按钮"),
                ("X1", "反转按钮"),
                ("X2", "启动锁存"),
                ("X3", "复位按钮"),
                ("X7", "急停常闭"),
                ("Y0", "电机正转"),
                ("Y1", "电机反转"),
            ],
            json!({
                "mutex_pairs": [["Y0", "Y1"]],
                "estop_devices": ["X7"]
            }),
        );
        assert_eq!(report["passed"], true, "{report}");
        assert_eq!(report["riskLevel"], "low");
        assert_eq!(report["blockerCount"], 0);
        assert_eq!(report["warningCount"], 0);
    }

    #[test]
    fn rejects_or_branch_bypassing_estop() {
        // 并联支路 X1 未串联急停 X7，静态分析必须拒绝
        let src = "\
LD X0
AND X7
OR X1
OUT Y0
END";
        let report = run_audit(
            src,
            &[
                ("X0", "启动"),
                ("X1", "旁路"),
                ("X7", "急停"),
                ("Y0", "主轴"),
            ],
            json!({"estop_devices": ["X7"]}),
        );
        assert_eq!(report["passed"], false, "{report}");
        assert_eq!(report["checks"]["estopCoverage"], 1);
    }
}
