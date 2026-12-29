use super::{index::Index, *};
use gx_author::{canonical_device, device_address};
use std::collections::BTreeMap;
fn category(key: &str) -> &'static str {
    match device_address(key) {
        Some((f, n, _)) => match f.as_str() {
            "X" => "输入",
            "Y" => "输出",
            "S" => "步进状态",
            "M" if (8000..8512).contains(&n) => "M 位（请核对特殊继电器表）",
            "M" => "内部继电器",
            "TN" | "TC" | "TS" => "定时器",
            "CN" | "CC" | "CS" => "计数器",
            "D" | "R" | "W" | "ZR" => "数据寄存器",
            _ => "软元件",
        },
        None => "软元件",
    }
}
fn labels(args: &Value) -> Result<BTreeMap<String, String>> {
    let mut names = BTreeMap::new();
    if let Some(v) = args.get("io_labels") {
        for (key, label) in v.as_object().ok_or("io_labels 须为地址到名称的映射")? {
            let k = canonical_device(key.trim()).ok_or_else(|| format!("无效地址 {key}"))?;
            let text = label
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.chars().count() <= 200)
                .ok_or("名称须为 1–200 个字符")?;
            if names.insert(k, text.into()).is_some() {
                return Err("io_labels 中存在重复地址".into());
            }
        }
    }
    Ok(names)
}
pub(super) fn run(scan: &mut Scan, args: &Value) -> Result<Value> {
    let filter = optional_str(args, "device")?
        .map(|s| canonical_device(s.trim()).ok_or("无法识别软元件地址"))
        .transpose()?;
    let names = labels(args)?;
    let (start, limit) = page_settings(args)?;
    let index = Index::new(scan)?;
    let mut result = index.summary(scan);
    let mut controls: BTreeMap<_, Vec<Value>> = BTreeMap::new();
    let mut downstream: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    let mut issues = vec![];
    let mut transitions = vec![];
    let mut steps = 0;
    let mut drivers = 0;
    for b in &scan.blocks {
        for node in &b.graph {
            if node.get("action").is_some() {
                steps += 1;
                continue;
            }
            let section = format!("transition:{}", node["transition"]);
            let condition = b
                .parts
                .iter()
                .find(|p| p.section == section && !p.partial)
                .map(|p| &p.text);
            transitions.push(json!({"blockId":b.entry.id,"section":section,"sourceStep":node["source"],"targetStep":node["target"],
                "whenIl":condition,"topologyVerified":b.topology}));
        }
    }
    for p in &index.programs {
        let b = &scan.blocks[p.block];
        let part = &b.parts[p.part];
        let logic = match &p.logic {
            Ok(rs) => rs,
            Err(reason) => {
                issues.push(json!({"blockId":b.entry.id,"section":part.section,"reason":reason}));
                continue;
            }
        };
        let sites = p.sites_by_instruction();
        for rung in logic {
            let i = rung.steps.1;
            if i >= p.instructions.len() || !rung.ins.coil() {
                continue;
            }
            let Some(target) = rung.ins.args.first().and_then(|s| canonical_device(s)) else {
                continue;
            };
            let mut operands = vec![];
            if let Some(node) = &rung.node {
                gx_author::logic_contacts(node, &mut operands)
            }
            let deps: BTreeSet<_> = operands
                .iter()
                .flat_map(|c| &sites[c.instruction])
                .map(|(key, site)| {
                    if site["indexed"] == true && !key.starts_with('Z') {
                        if let Some((_, z)) =
                            site["baseDevice"].as_str().and_then(|s| s.rsplit_once('Z'))
                        {
                            return format!("{key}Z{z}");
                        }
                    }
                    (*key).clone()
                })
                .collect();
            for dep in &deps {
                downstream
                    .entry(dep.clone())
                    .or_default()
                    .insert(target.clone());
            }
            let state = b.graph.iter().find(|n| {
                n.get("action").is_some() && format!("action:{}", n["action"]) == part.section
            });
            let condition = rung.node.as_ref().map(|n| n.display(false));
            controls.entry(target).or_default().push(json!({"block":b.entry.name,"blockId":b.entry.id,
                "section":part.section,"line":p.lines[i],"instruction":rung.ins.body(),"condition":condition,
                "dependsOn":deps,"step":state,"topologyVerified":b.topology}));
            drivers += 1;
        }
    }
    let mut rows = vec![];
    let mut roles = BTreeMap::new();
    let mut total = 0;
    let mut existing = 0;
    for (key, sites) in &index.sites {
        let role = category(key);
        *roles.entry(role).or_insert(0) += 1;
        let original = index.comments.get(key);
        if original.is_some() {
            existing += 1
        }
        if filter.as_ref().is_some_and(|f| f != key) {
            continue;
        }
        total += 1;
        if total <= start || rows.len() >= limit {
            continue;
        }
        let inputs = controls.get(key).map(Vec::as_slice).unwrap_or_default();
        let uses: Vec<_> = downstream.get(key).into_iter().flatten().collect();
        let suggested = names.get(key);
        let conflict = matches!((original,suggested),(Some(a),Some(b)) if a!=b);
        let write_count = sites
            .iter()
            .filter(|s| matches!(s["kind"].as_str(), Some("W" | "RW")))
            .count();
        let read_count = sites
            .iter()
            .filter(|s| matches!(s["kind"].as_str(), Some("R" | "RW")))
            .count();
        let inferred = if let Some(label) = suggested {
            Some(label.clone())
        } else if inputs.len() == 1 && write_count == 1 && inputs[0]["condition"].is_string() {
            let cond = inputs[0]["condition"].as_str().unwrap();
            let inst = inputs[0]["instruction"].as_str().unwrap_or("");
            Some(format!(
                "{}条件 {cond}",
                inst.split_whitespace().next().unwrap_or(role)
            ))
        } else if !uses.is_empty() {
            Some(format!(
                "{role}，参与 {} 的条件",
                uses.iter()
                    .take(4)
                    .map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join("、")
            ))
        } else if write_count > 0 {
            Some(format!("{role}，有 {write_count} 处写入"))
        } else {
            None
        };
        let draft = if original.is_some() { None } else { inferred };
        rows.push(json!({"device":key,"role":role,"existingComment":original,"providedLabel":suggested,"nameConflict":conflict,
            "draft":draft,"draftSource":if draft.is_none(){None}else if suggested.is_some(){Some("io_labels")}else{Some("logic_only")},
            "needsReview":draft.is_some() || conflict,"readSites":read_count,"writeSites":write_count,
            "multipleWrites":write_count>1,"drives":uses.iter().take(32).collect::<Vec<_>>(),"driveCount":uses.len(),
            "conditions":inputs.iter().take(16).collect::<Vec<_>>(),"conditionCount":inputs.len(),
            "evidence":sites.iter().take(3).collect::<Vec<_>>(),"referenceCount":sites.len()}));
    }
    result["overview"] = json!({"deviceRoles":roles,"commentedDevices":existing,"coilSites":drivers,"sfcSteps":steps,"sfcTransitions":transitions.len()});
    result["transitions"] = json!(transitions.iter().take(100).collect::<Vec<_>>());
    result["logicWarnings"] = json!(issues);
    result["devices"] = json!(rows);
    result["guidance"]=json!(["条件按单个回路或动作体列出，需另核对活动步骤、扫描顺序和历史状态。","草稿只描述程序证据，设备用途须用图纸和 I/O 表复核。仅列前 100 条 SFC 转移，完整引用请用 gx_project_xref。"]);
    page(&mut result, total, start, limit);
    Ok(result)
}
