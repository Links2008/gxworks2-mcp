//! A stationary step is an observation, not a hardware fault verdict.
use super::*;
use gx_author::evaluate_transition;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
fn state(block: &Value, n: &Value) -> Result<String> {
    block["steps"]
        .as_array()
        .and_then(|v| v.iter().find(|s| s["number"] == *n))
        .and_then(|s| s["state"].as_str())
        .map(String::from)
        .ok_or_else(|| "转移目标或状态未核验".into())
}
fn fingerprint(a: &Value) -> Result<String> {
    let meta = tools::call("gx_project_scan", &json!({"path":a["path"],"limit":1}))?;
    Ok(text(&meta, "sourceSha256")?.to_string())
}
fn inspect(b: &Value, s: &Value) -> Result<Value> {
    let mut active = vec![];
    let mut unknown = vec![];
    let mut rows = vec![];
    for step in b["steps"].as_array().ok_or("无步骤")? {
        let k = text(step, "state")?;
        match s.get(k).and_then(Value::as_i64) {
            Some(1) => active.push(k),
            Some(0) => continue,
            None => {
                unknown.push(k);
                continue;
            }
            _ => return Err(format!("{k} 需要位值")),
        }
        for edge in b["transitions"]
            .as_array()
            .ok_or("缺少转移")?
            .iter()
            .filter(|e| e["source"] == step["number"])
        {
            let mut row = json!({"from":k,"to":state(b,&edge["target"])?,"transition":edge["transition"],"whenIl":edge["whenIl"]});
            match evaluate_transition(edge["whenIl"].as_str().unwrap_or(""), s) {
                Ok(v) => row["condition"] = v,
                Err(e) => row["unsupported"] = json!(e),
            }
            rows.push(row);
        }
    }
    let status = if s["M8000"] == 0 {
        "cpu_stopped"
    } else if !unknown.is_empty() || s["M8000"].is_null() {
        "needs_snapshot"
    } else if active.is_empty() {
        "no_active_step"
    } else if active.len() > 1 {
        "multiple_active_steps"
    } else if rows.is_empty() {
        "no_outgoing_transition"
    } else if rows.iter().any(|r| r["condition"]["value"] == true) {
        "condition_met"
    } else if rows.iter().all(|r| r["condition"]["value"] == false) {
        "blocked"
    } else {
        "needs_context"
    };
    Ok(
        json!({"block":b["name"],"status":status,"activeSteps":active,"missingSteps":unknown,"transitions":rows}),
    )
}
pub(in crate::core) fn run(a: &Value) -> Result<Value> {
    let path = text(a, "path")?;
    let sha = fingerprint(a)?;
    if a.get("source_sha256").is_some_and(|h| *h != sha) {
        return Err("source_changed".into());
    }
    let graph = tools::call("gx_sfc_read", &json!({"path":path}))?;
    if graph["topologyVerified"] != true
        || !graph["cpu"].as_str().is_some_and(|s| s.starts_with("FX3U"))
    {
        return Err("仅支持拓扑已核验的 FX3U/FX3UC SFC".into());
    }
    let blocks: Vec<_> = graph["blocks"]
        .as_array()
        .ok_or("缺少 SFC 块")?
        .iter()
        .filter(|b| b["scanBlock"] == false && (a["block"].is_null() || b["name"] == a["block"]))
        .collect();
    if blocks.is_empty() {
        return Err("指定块不存在或是扫描块".into());
    }
    let mut points = BTreeSet::from(["M8000".to_owned()]);
    for b in &blocks {
        if b["topologyVerified"] != true || b["decoded"] != true {
            return Err("该块未完整解码或拓扑未核验".into());
        }
        for s in b["steps"].as_array().ok_or("无步骤")? {
            points.insert(text(s, "state")?.to_string());
        }
        for e in b["transitions"].as_array().ok_or("缺少转移")? {
            if let Ok(r) = evaluate_transition(e["whenIl"].as_str().unwrap_or(""), &json!({})) {
                for dev in r["requiredDevices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    points.insert(dev.to_owned());
                }
            }
        }
    }
    if points.len() > 256 {
        return Err("超过 256 个关联点，请用 block 指定单块".into());
    }
    let ms = a["observe_ms"].as_u64().unwrap_or(0);
    let live = a["pid"].is_u64();
    if live == a["snapshot"].is_object() || (!live && ms != 0) {
        return Err("在 snapshot 和虚拟 CPU pid 中选择一种，observe_ms 仅用于模拟器".into());
    }
    let start = Instant::now();
    let mut observations = Vec::new();
    let mut worst = 0u128;
    let mut last = None;
    let mut stable = vec![true; blocks.len()];
    let mut previous: Vec<Value> = vec![];
    let (snapshot, mut rows, elapsed) = loop {
        let s = if live {
            let r = tools::call(
                "gx_simulator_read",
                &json!({"devices":points,"expected_pid":a["pid"]}),
            )?;
            if r["pid"] != a["pid"] || r["physicalPlc"] != false {
                return Err("虚拟 CPU 已切换或无法读取".into());
            }
            r["values"].clone()
        } else {
            a["snapshot"].clone()
        };
        evaluate_transition("LD M8000", &s)?;
        let now = start.elapsed().as_millis();
        let first = *last.get_or_insert(now);
        let t = now - first;
        if let Some(at) = observations.last().and_then(|r: &Value| r["atMs"].as_u64()) {
            worst = worst.max(t - at as u128);
        }
        let current = blocks
            .iter()
            .map(|b| inspect(b, &s))
            .collect::<Result<Vec<_>>>()?;
        let states: Vec<_> = current
            .iter()
            .map(|r| json!({"active":r["activeSteps"],"status":r["status"]}))
            .collect();
        for (i, item) in states.iter().enumerate() {
            stable[i] &= item["status"] == "blocked" && previous.get(i).is_none_or(|p| p == item);
        }
        previous = states.clone();
        observations.push(json!({"atMs":t,"blocks":states}));
        if t >= ms as u128 {
            break (s, current, t);
        }
        std::thread::sleep(Duration::from_millis(80.min(ms - t as u64)));
    };
    for (i, row) in rows.iter_mut().enumerate() {
        row["suspectedStall"] = json!(stable[i] && ms > 0 && observations.len() >= 2);
        row["nextCheck"] = json!(match row["status"].as_str() {
            Some("blocked") =>
                "逐项核对 unmet 中的输入、禁止条件和上游信号，确认该步允许等待多久。",
            Some("condition_met") => "条件已满足，核对下一扫描、复位和其他写入。",
            Some("no_active_step") => "检查初始置位与复位条件。",
            _ => "核对活动步、CPU 状态、缺采点及边沿历史。",
        });
    }
    if fingerprint(a)? != sha {
        return Err("source_changed".into());
    }
    Ok(
        json!({"ok":true,"readOnly":true,"physicalPlc":false,"programMatchVerified":false,"sourceSha256":sha,
        "pid":a["pid"],"topologyVerified":true,"observedMs":elapsed,"maxGapMs":worst,"samples":observations.len(),
        "observations":observations,"requiredDevices":points,"snapshot":snapshot,"blocks":rows,
        "limitations":["仅按采样帧判断。等待不等于设备故障，采样间可能发生切换。扫描块不作为顺控步诊断。"]}),
    )
}
