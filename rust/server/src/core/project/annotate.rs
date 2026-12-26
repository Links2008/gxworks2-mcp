use super::*;
use gx_author::{canonical_device, csvio};
use std::collections::{BTreeMap, BTreeSet};
fn device(raw: &str) -> Result<String> {
    let n = canonical_device(raw.trim()).ok_or_else(|| format!("无效地址 {raw}"))?;
    for prefix in ["TN", "CN"] {
        if let Some(suffix) = n.strip_prefix(prefix) {
            return Ok(format!("{}{suffix}", &prefix[..1]));
        }
    }
    Ok(n)
}
fn valid(s: &str) -> bool {
    !s.trim().is_empty()
        && !s.chars().any(|c| c.is_control() || c.len_utf16() > 1)
        && s.chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum::<usize>()
            <= 32
}
pub(in crate::core) fn run(a: &Value) -> Result<Value> {
    let src = selected(a, "path")?;
    let path = text(a, "path")?;
    let dest = text(a, "output_path")?;
    if !std::path::Path::new(dest).is_absolute() {
        return Err("output_path 需要新的绝对路径".into());
    }
    if !src.snapshot.cpu.starts_with("FX3U")
        || src.snapshot.chart.is_some()
        || !src.literal_warnings.is_null()
    {
        return Err("仅支持可完整读回的 FX3U/FX3UC 单 MAIN 梯形图".into());
    }
    let hash = src.sha256;
    if a.get("source_sha256").is_some_and(|v| *v != hash) {
        return Err("source_changed".into());
    }
    let mut labels = BTreeMap::new();
    let mut put = |key: &str, label: &str| -> Result<()> {
        let k = device(key)?;
        if !valid(label) {
            return Err(format!("{key} 需要单行文本，最大 32 半角或 16 全角"));
        }
        if labels.insert(k, label.trim().to_string()).is_some() {
            return Err(format!("{key} 重复地址或别名冲突"));
        }
        Ok(())
    };
    if let Some(csv) = a["io_csv"].as_str() {
        let table = csvio::sample_rows(csv)?;
        let header = table.first().ok_or("缺少点表表头")?;
        let col = |names: &[&str]| -> Result<usize> {
            let all = header
                .iter()
                .enumerate()
                .filter(|(_, s)| names.contains(&s.to_lowercase().as_str()))
                .map(|(i, _)| i)
                .collect::<Vec<_>>();
            if all.len() != 1 {
                return Err("点表应包含唯一 device 和 comment 列（支持地址、注释）".into());
            }
            Ok(all[0])
        };
        let addr = col(&["device", "address", "地址", "软元件"])?;
        let name = col(&["comment", "label", "name", "名称", "注释"])?;
        for r in &table[1..] {
            put(&r[addr], &r[name])?;
        }
    }
    for (k, v) in a["io_labels"].as_object().into_iter().flatten() {
        put(k, v.as_str().ok_or("名称须为文本")?)?;
    }
    let wanted = a["devices"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|v| device(v.as_str().unwrap_or("")))
                .collect::<Result<BTreeSet<_>>>()
        })
        .transpose()?;
    let mut seen = BTreeSet::new();
    let mut diff = vec![];
    let mut additions = json!({});
    let mut start = 0;
    loop {
        let data = tools::call(
            "gx_project_explain",
            &json!({"path":path,"source_sha256":hash,"start":start,"limit":200}),
        )?;
        if data["sourceSha256"] != hash || data["coverage"]["complete"] != true {
            return Err("扫描有缺口或文件变化，不能写入".into());
        }
        for row in data["devices"].as_array().ok_or("无注释候选")? {
            let k = device(text(row, "device")?)?;
            if wanted.as_ref().is_some_and(|set| !set.contains(&k)) {
                continue;
            }
            seen.insert(k.clone());
            let from_sheet = labels.get(&k).map(String::as_str);
            let draft = from_sheet.or_else(|| row["draft"].as_str());
            let prior = row["existingComment"].as_str().filter(|s| !s.is_empty());
            let action = if prior.is_some() {
                if from_sheet.is_some() && from_sheet != prior {
                    "conflict_preserved"
                } else {
                    "preserved"
                }
            } else if !k.starts_with(['X', 'Y', 'M', 'D', 'T', 'C', 'S', 'R'])
                || !k[1..].bytes().all(|c| c.is_ascii_digit())
            {
                "unsupported"
            } else if draft.is_none() {
                "no_draft"
            } else if !valid(draft.unwrap_or("")) {
                "too_long"
            } else if from_sheet.is_none() && a["include_inferred"] != true {
                "review_only"
            } else {
                additions[&k] = json!(draft);
                "add"
            };
            diff.push(json!({"device":k,"original":prior,"proposal":draft,"source":if from_sheet.is_some(){"point_table"}else{"logic"},"action":action,"evidence":row["evidence"].get(0)}));
            if diff.len() > 200 {
                return Err("请用 devices 分批，每次最多 200 个地址".into());
            }
        }
        if let Some(next) = data["nextStart"].as_u64() {
            start = next
        } else {
            break;
        }
    }
    let unused: BTreeSet<_> = labels
        .keys()
        .chain(wanted.iter().flatten())
        .filter(|k| !seen.contains(*k))
        .collect();
    let preview = gxw_reader::project::sha(
        json!([
            env!("CARGO_PKG_VERSION"),
            path,
            dest,
            hash,
            diff,
            labels,
            unused,
            a["include_inferred"]
        ])
        .to_string()
        .as_bytes(),
    );
    let apply = a["confirm"] == true;
    if apply && (a["preview_id"] != preview || a["source_sha256"] != hash) {
        return Err("stale_preview，先预览并核对源文件和差异".into());
    }
    let count = additions.as_object().unwrap().len();
    if count > 0 {
        gx_native_host::comment_copy(path, dest, &hash, &additions, apply)?;
    } else if apply {
        return Err("没有可写入的新注释".into());
    }
    Ok(
        json!({"ok":true,"sourceSha256":hash,"previewId":preview,"changes":diff,"unusedDevices":unused,"additions":additions,"count":count,"status":if apply{"saved"}else{"preview"},"outputPath":dest,"sourceModified":false,"physicalPlc":false,"readbackVerified":apply,"logicChanged":false}),
    )
}
