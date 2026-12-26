//! Build a reviewable plan from the same in-memory pair used by the existing
//! impact, drift and point-list checks. Do not re-open files between analyses.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

fn checks(code: &str, dev: &str) -> (&'static str, &'static str) {
    match code {
        "new_physical_output_write" => (
            "核对新增输出映射，分别复现允许、禁止、停止和复位条件。",
            "输出只在批准的条件下动作，停止和复位后状态符合点表与工艺。",
        ),
        "output_driver_removed" => (
            "检查删除前的触发路径，排查剩余写入、保持值和外部映射。",
            "已删除的路径不再驱动输出，其他驱动符合变更单。",
        ),
        "interlock_contact_removed" | "bypass_m8000_added" => (
            "在离线模型中逐一令被绕开的必要条件不满足，分别覆盖原路径和新增并联路径。",
            "禁止条件生效时目标保持禁止，恢复后按批准的复位逻辑动作。",
        ),
        "timer_counter_preset_changed" => (
            "按变更前后设定值分别核对到值前、到值时、到值后及中途复位。",
            "阈值、时基或计数沿符合变更单，关联输出无提前动作或漏复位。",
        ),
        "constant_or_compare_changed" => (
            "按变更前后常量检查边界下方、相等和上方，核对单位、位宽及符号。",
            "比较或传送结果与已批准的参数表一致。",
        ),
        "io_mismatch" => (
            "逐项核对点表中的缺项、方向、注释、备用点及工程写入位置。",
            "差异已解释或更正，重新检查点表并保留结果。",
        ),
        "coverage_gap" => (
            "对照源工程复核未解析的控制流、变址、步骤和异常常量。",
            "未知范围已补齐证据，未核对前不能判定测试覆盖完整。",
        ),
        "sfc_transition" => (
            "按前后步骤图核对每条变化的转移、分支、停止及返回路径。",
            "各目标步只在规定的活动步和转移条件下到达。",
        ),
        "comments_only" => (
            "核对原注释、软元件名称和交接资料。",
            "名称与现场点表一致，注释差异不作为逻辑变化的证据。",
        ),
        _ if dev.starts_with('Y') => (
            "沿上游变更分别复现允许、禁止和恢复条件，记录该输出与反馈。",
            "输出时序与工艺一致，未批准的路径不触发。",
        ),
        _ if dev.starts_with(['T', 'C']) => (
            "核对到值前后和复位过程，记录下游状态。",
            "到值与复位只在规定条件下发生。",
        ),
        _ => (
            "复现变更前后输入，比较目标地址、依赖条件及下游响应。",
            "所有差异均有变更单依据，恢复过程符合工艺。",
        ),
    }
}
pub(in crate::core) fn plan(args: &Value, store: &EvidenceStore) -> Result<Value> {
    let before = selected(args, "baseline_path")?;
    let after = selected(args, "path")?;
    for (key, sha) in [
        ("baseline_sha256", &before.sha256),
        ("source_sha256", &after.sha256),
    ] {
        if args
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.eq_ignore_ascii_case(sha))
        {
            return Err(format!("source_changed: {key} 与文件不一致，请重新比较"));
        }
    }
    if !before.block.eq_ignore_ascii_case(&after.block) || before.snapshot.cpu != after.snapshot.cpu
    {
        return Err("前后程序块或 CPU 不一致，请先确认版本对应关系".into());
    }
    let (start, limit) = gxw_reader::page_settings(args)?;
    let (base, current, block) = (
        before.sha256.clone(),
        after.sha256.clone(),
        after.block.clone(),
    );
    let warnings = json!({"before":before.literal_warnings,"after":after.literal_warnings});
    let mut ws = scratch(store);
    stage(&mut ws, "baseline", text(args, "baseline_path")?, before)?;
    stage(&mut ws, "current", text(args, "path")?, after)?;
    let io = if args.get("io_csv").is_some() {
        author(
            &ws,
            "gx_io_table_check",
            &json!({"name":"current","io_csv":args["io_csv"]}),
        )?
    } else {
        Value::Null
    };
    let req = json!({"before_name":"baseline","after_name":"current","limit":200});
    let impact = author(&ws, "gx_change_impact", &req)?;
    let drift = author(&ws, "gx_baseline_drift", &req)?;
    let id = format!(
        "{:x}",
        Sha256::digest(
            json!([
                env!("CARGO_PKG_VERSION"),
                base,
                current,
                block,
                args["io_csv"]
            ])
            .to_string()
        )
    );
    let sites: BTreeMap<_, _> = impact["details"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| Some((v["device"].as_str()?, v)))
        .collect();
    let mut tasks = Vec::new();
    let mut covered = BTreeSet::new();
    let mut add = |code: &str, severity: &str, device: &str, reason: &Value| {
        let (scenario, expected) = checks(code, device);
        let evidence = sites.get(device);
        let key = format!(
            "{:x}",
            Sha256::digest(json!([id, code, device, reason]).to_string())
        );
        tasks.push(json!({"caseId":key,"status":"not_run","code":code,"severity":severity,"device":if device.is_empty(){None}else{Some(device)},
            "reason":reason,"writers":evidence,"steps":scenario,"expected":expected}));
    };
    let gaps = impact["analysisComplete"] != true
        || impact["detailsTruncated"] == true
        || impact["changesTruncated"] == true
        || sites.values().any(|v| v["writersTruncated"] == true)
        || !warnings["before"].is_null()
        || !warnings["after"].is_null();
    if gaps {
        add(
            "coverage_gap",
            "high",
            "",
            &json!({"unsupported":impact["unsupportedInstructions"],"unresolved":impact["unresolvedReferences"],
        "indexed":impact["indexedReferences"],"literalWarnings":warnings,"scope":impact["analysisScope"],"detailsTruncated":impact["detailsTruncated"]}),
        );
    }
    for f in drift["findings"].as_array().into_iter().flatten() {
        let code = f["code"].as_str().unwrap_or("review");
        if code == "non_critical_drift" {
            continue;
        }
        let d = f["device"].as_str().unwrap_or("");
        covered.insert(d);
        add(code, f["severity"].as_str().unwrap_or("medium"), d, f)
    }
    if impact["transitionChanges"]["changed"] == true {
        add("sfc_transition", "high", "", &impact["transitionChanges"])
    }
    if !io.is_null() && io["consistent"] != true {
        add("io_mismatch", "high", "", &io["counts"])
    }
    for d in impact["affectedDevices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !covered.contains(d) {
            add(
                "affected_device",
                if d.starts_with('Y') { "high" } else { "medium" },
                d,
                &impact["reasons"][d],
            );
        }
    }
    if impact["commentsOnly"] == true {
        add("comments_only", "low", "", &Value::Null)
    } else if impact["codeChanged"] == true
        && drift["findings"]
            .as_array()
            .is_none_or(|a| a.iter().all(|r| r["code"] == "non_critical_drift"))
        && impact["affectedDevices"]
            .as_array()
            .is_none_or(Vec::is_empty)
    {
        add("source_change", "medium", "", &impact["changedReferences"])
    }
    tasks.sort_by_key(|t| match t["severity"].as_str() {
        Some("high") => 0,
        Some("medium") => 1,
        _ => 2,
    });
    let total = tasks.len();
    let next = start.saturating_add(limit);
    let mut ids = vec![
        drift["archiveEvidenceId"].clone(),
        impact["archiveEvidenceIds"]["after"].clone(),
        io["archiveEvidenceId"].clone(),
    ];
    ids.retain(Value::is_string);
    Ok(
        json!({"ok":true,"readOnly":true,"physicalPlc":false,"program":block,"scope":"selected block","planId":id,
        "baselineSha256":base,"sourceSha256":current,"analysisComplete":!gaps,"riskLevel":tasks.first().map(|x|&x["severity"]).unwrap_or(&json!("none")),
        "status":"not_run","runtimeVerified":false,"cases":tasks.into_iter().skip(start).take(limit).collect::<Vec<_>>(),
        "total":total,"nextStart":(next<total).then_some(next),"affectedOutputs":impact["affectedOutputs"],
        "affectedDevices":impact["affectedDevices"],"changes":impact["changes"],"changesTruncated":impact["changesTruncated"],
        "ioCheck":io,"currentEvidenceIds":ids,"baselineImpactEvidenceId":impact["archiveEvidenceIds"]["before"],
        "limitations":impact["limitations"]}),
    )
}
