//! A bounded backward walk over snapshot evidence. Never connect to a device.
use super::{index::Index, *};
use gx_author::diagnose_snapshot;
use std::collections::{BTreeMap, VecDeque};

fn leaves<'a>(tree: &'a Value, out: &mut Vec<&'a Value>) {
    if let Some(children) = tree["children"].as_array() {
        for child in children {
            leaves(child, out)
        }
    } else if tree.is_object() {
        out.push(tree)
    }
}
fn extend_points(dst: &mut BTreeSet<String>, points: &Value) {
    dst.extend(
        points
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(String::from)),
    );
}

pub(super) fn run(scan: &mut Scan, args: &Value) -> Result<Value> {
    let depth = crate::index(args, "max_depth", 6)?;
    if !(1..=12).contains(&depth) {
        return Err("max_depth 须为 1–12".into());
    }
    let idx = Index::new(scan)?;
    let mut query = args.clone();
    if query.get("snapshot").is_none() {
        query["snapshot"] = json!({});
    }
    let cpu = &scan.project.cpu;
    // Validate all addresses, types, bounds and aliases even for an unwritten target.
    let baseline = diagnose_snapshot("", cpu, &[], &[], &BTreeMap::new(), &idx.comments, &query)?;
    if baseline["ok"] != true {
        return Err("请提供有效的快照对象".into());
    }
    let target = baseline["device"]
        .as_str()
        .ok_or("无效诊断目标")?
        .to_owned();
    let mut result = idx.summary(scan);
    let mut queue = VecDeque::from([vec![target.clone()]]);
    let mut seen = BTreeSet::new();
    let mut points = BTreeSet::new();
    let mut missing = BTreeSet::new();
    let mut trace = vec![];
    let mut stops = vec![];
    let mut candidates = vec![];
    let mut truncated = false;
    let mut root_status = String::new();
    while let Some(path) = queue.pop_front() {
        let device = path.last().unwrap();
        if !seen.insert(device.clone()) {
            continue;
        }
        if seen.len() > 64 {
            truncated = true;
            break;
        }
        query["device"] = json!(device);
        let sample = diagnose_snapshot("", cpu, &[], &[], &BTreeMap::new(), &idx.comments, &query)?;
        extend_points(&mut points, &sample["requiredDevices"]);
        extend_points(&mut missing, &sample["missingDevices"]);
        let mut writers = vec![];
        let mut writer_count = 0;
        let mut failures = vec![];
        let mut status = sample["status"].as_str().unwrap_or("unknown").to_owned();
        let mut in_sfc = false;
        for p in &idx.programs {
            let n = p
                .sites
                .get(device)
                .into_iter()
                .flatten()
                .filter(|s| matches!(s["kind"].as_str(), Some("W" | "RW")))
                .count();
            if n == 0 {
                continue;
            }
            writer_count += n;
            if writer_count > 32 {
                truncated = true;
                break;
            }
            let b = &scan.blocks[p.block];
            let part = &b.parts[p.part];
            in_sfc |= b.format == "SFC";
            let diag = match &p.logic {
                Ok(rungs) => diagnose_snapshot(
                    &b.entry.name,
                    cpu,
                    &p.instructions,
                    rungs,
                    &p.sites,
                    &idx.comments,
                    &query,
                ),
                Err(e) => Err(e.clone()),
            };
            let d = match diag {
                Ok(v) => v,
                Err(reason) => {
                    failures
                        .push(json!({"blockId":b.entry.id,"section":part.section,"reason":reason}));
                    continue;
                }
            };
            extend_points(&mut points, &d["requiredDevices"]);
            extend_points(&mut missing, &d["missingDevices"]);
            status = d["status"].as_str().unwrap_or("unknown").to_owned();
            for writer in d["writers"].as_array().into_iter().flatten() {
                let mut r = writer.clone();
                let i = r["line"].as_u64().unwrap_or_default() as usize;
                r["line"] = json!(i.checked_sub(1).and_then(|index| p.lines.get(index)));
                r["block"] = json!(b.entry.name);
                r["blockId"] = json!(b.entry.id);
                r["section"] = json!(part.section);
                r["topologyVerified"] = json!(b.topology);
                r["unsupportedInstructions"] = d["unsupportedInstructions"].clone();
                writers.push(r);
            }
        }
        if sample["status"] == "cpu_stopped" {
            status = "cpu_stopped".into();
        } else if sample["actual"] == 1 {
            status = "active".into();
        } else if writer_count > 1 {
            status = "multiple_writers".into();
        } else if !failures.is_empty() || writers.len() != writer_count {
            status = "unsupported_context".into();
        } else if in_sfc {
            status = "step_context_required".into();
        } else if writer_count == 1 && writers[0]["mnemonic"] != "OUT" {
            status = if matches!(
                writers[0]["mnemonic"].as_str(),
                Some("SET" | "RST" | "PLS" | "PLF")
            ) {
                "history_required"
            } else {
                "unsupported_context"
            }
            .into();
        } else if writer_count == 1
            && (writers[0]["unsupportedInstructions"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
                || writers[0]["evidence"]["kind"] == "constant")
        {
            status = "unsupported_context".into();
        }
        if path.len() == 1 {
            root_status = status.clone()
        }
        // Keep the original all/any tree. Flat paths are investigative leads,
        // never a list of independent changes to apply.
        if matches!(status.as_str(), "blocked" | "unknown") && writers.len() == 1 {
            let mut pending = vec![];
            leaves(&writers[0]["unmet"], &mut pending);
            for leaf in pending {
                let mut next = path.clone();
                let key = leaf["device"].as_str();
                if let Some(k) = key {
                    next.push(k.to_owned())
                }
                let follow = key.is_some_and(|k| {
                    k.starts_with(['Y', 'M'])
                        && idx.sites.get(k).is_some_and(|rows| {
                            rows.iter()
                                .any(|r| matches!(r["kind"].as_str(), Some("W" | "RW")))
                        })
                }) && leaf["required"] == 1
                    && leaf["edge"].is_null()
                    && leaf["actual"] != 1;
                if follow {
                    let key = key.unwrap();
                    if path.iter().any(|v| v == key) {
                        stops.push(json!({"path":next,"reason":"cycle"}));
                    } else if path.len() > depth || queue.len() >= 256 {
                        truncated = true;
                        stops.push(json!({"path":next,"reason":"trace_limit"}));
                    } else {
                        queue.push_back(next);
                    }
                } else {
                    let reason = if !leaf["edge"].is_null() {
                        "history_required"
                    } else if leaf["value"].is_null() {
                        "unknown"
                    } else if leaf["kind"] == "comparison" {
                        "comparison"
                    } else if leaf["required"] == 0 {
                        "inhibit_active"
                    } else {
                        "contact_unmet"
                    };
                    if candidates.len() < 256 {
                        candidates.push(json!({"path":next,"reason":reason,"evidence":leaf,"blockId":writers[0]["blockId"],"section":writers[0]["section"],"line":writers[0]["line"]}));
                    } else {
                        truncated = true;
                    }
                }
            }
        } else if status != "active" {
            stops.push(json!({"path":path,"reason":status}));
        }
        trace.push(
            json!({"device":device,"path":path,"status":status,"actual":sample["actual"],
            "writerCount":writer_count,"writers":writers,"failures":failures}),
        );
    }
    let gaps = result["coverage"]["hasIndexGaps"] == true;
    let status = if matches!(root_status.as_str(), "cpu_stopped" | "active") {
        root_status.as_str()
    } else if gaps {
        "partial_project"
    } else if !missing.is_empty()
        && matches!(
            root_status.as_str(),
            "unknown" | "blocked" | "condition_disagrees"
        )
    {
        "needs_snapshot"
    } else {
        root_status.as_str()
    };
    let mut checks = vec![];
    if gaps {
        checks.push("先核对未读块、变址或方向不明的引用，排除其他写入点。");
    }
    if !missing.is_empty() {
        checks.push("按 missingDevices 补齐同一时点采样，核对程序指纹后复查。");
    }
    if truncated {
        checks.push("追踪达到上限，可从截断的中间继电器继续单独查询。");
    }
    if stops.iter().any(|s| s["reason"] == "cycle") {
        checks.push("回路存在反馈，请对照复位条件和前一扫描状态。");
    }
    checks.push(match status {
        "active" => "采样时目标已为 1，另行核对反馈信号和采样时序。",
        "cpu_stopped" => "采样显示 M8000 为 0，核实 CPU 运行状态及快照来源。",
        "multiple_writers" => "检查所有写入点、执行顺序和当前步骤。",
        "history_required" | "step_context_required" => "核对活动步、前一扫描与置位复位时序。",
        "no_writer" => "核对外部映射、变址写入和程序版本。",
        "condition_disagrees" => "逻辑条件与采样不一致，核对程序版本及采样时序。",
        _ => "按 writers.unmet 的 all/any 关系逐项核对候选条件，勿将候选项视为操作指令。",
    });
    result["status"] = json!(status);
    result["device"] = json!(target);
    result["actual"] = baseline["actual"].clone();
    result["trace"] = json!(trace);
    result["candidates"] = json!(candidates);
    result["stops"] = json!(stops);
    result["requiredDevices"] = json!(points);
    result["missingDevices"] = json!(missing);
    result["nextChecks"] = json!(checks);
    result["truncated"] = json!(truncated);
    result["physicalPlc"] = false.into();
    result["programMatchVerified"] = false.into();
    result["sampling"] = baseline["sampling"].clone();
    result["limitations"] = baseline["limitations"].clone();
    Ok(result)
}
