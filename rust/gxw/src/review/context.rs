use super::{index::Index, *};
use crate::project::sha;
use gx_author::{context::Store, Workspace};
use std::collections::BTreeMap;

fn verify(scan: &Scan, data: &Value) -> Result<Vec<Value>> {
    let ids = data["evidenceIds"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let ws = evidence_session(scan, data["program"].as_str().unwrap_or(""))?;
    gx_author::context::receipts(&ws, "current", ids)
}
pub(super) fn evidence_session(scan: &Scan, program: &str) -> Result<Workspace> {
    let path = &scan.project.path;
    let src = crate::ladder_source(path, program)?;
    if src.sha256 != scan.project.fingerprint {
        return Err("source_changed".into());
    }
    let mut ws = Workspace::file_session(&std::env::temp_dir(), &Default::default());
    ws.bind_source("current", Path::new(path), &src.block, &src.sha256)?;
    ws.bind_snapshot("current", src.snapshot);
    Ok(ws)
}

pub(super) fn run(scan: &mut Scan, args: &Value) -> Result<Value> {
    let store = Store::open(&scan.project.path)?;
    let mut out = scan.summary();
    out["projectModified"] = false.into();
    out["physicalPlc"] = false.into();
    let blocks: BTreeMap<_, _> = scan
        .blocks
        .iter()
        .map(|b| {
            let parts: Vec<_> = b
                .parts
                .iter()
                .map(|p| (&p.section, sha(p.text.as_bytes()), p.partial))
                .collect();
            (
                b.entry.id.clone(),
                json!({"name":b.entry.name,"status":b.status(),
            "digest":sha(json!([b.format,parts,b.graph,b.topology]).to_string().as_bytes())}),
            )
        })
        .collect();
    let save = crate::string(args, "action", "load")? == "save";
    let record = if save {
        required(args, "source_sha256")?;
        let index = Index::new(scan)?;
        let mut watch = vec![];
        let mut seen = BTreeSet::new();
        for v in args["watch"].as_array().into_iter().flatten() {
            let key = v
                .as_str()
                .and_then(gx_author::canonical_device)
                .ok_or("watch 中存在无效地址")?;
            if !seen.insert(key.clone()) {
                return Err("watch 中存在重复地址".into());
            }
            let refs = index.sites.get(&key).map(Vec::as_slice).unwrap_or_default();
            watch.push(json!({"device":key,"references":refs.len(),"comment":index.comments.get(&key),
                "writerCount":refs.iter().filter(|r|matches!(r["kind"].as_str(),Some("W"|"RW"))).count()}));
        }
        let program = optional_str(args, "program")?.unwrap_or("");
        if !program.is_empty()
            && scan
                .blocks
                .iter()
                .filter(|b| b.entry.name == program && b.status() != "restricted")
                .count()
                != 1
        {
            return Err("程序块缺失、不可访问或不唯一".into());
        }
        let data = json!({"project":scan.project.name,"cpu":scan.project.cpu,"sourceSha256":scan.project.fingerprint,
            "program":program,"blocks":blocks,"coverage":out["coverage"],"indexedDevices":index.sites.len(),
            "watch":watch,"notes":args["notes"],"pending":args["pending"],"evidenceIds":args["evidence_ids"]});
        verify(scan, &data)?;
        out["readOnly"] = false.into();
        Some(store.save(data, optional_str(args, "revision")?)?)
    } else {
        if [
            "notes",
            "pending",
            "program",
            "revision",
            "watch",
            "evidence_ids",
        ]
        .iter()
        .any(|k| args.get(*k).is_some())
        {
            return Err("load 只接受路径和可选指纹，请用 action=save 保存".into());
        }
        store.read()?
    };
    let Some(record) = record else {
        out["status"] = "not_found".into();
        return Ok(out);
    };
    let data = &record["data"];
    out["revision"] = record["revision"].clone();
    out["savedUtc"] = data["savedUtc"].clone();
    if data["sourceSha256"] != scan.project.fingerprint || data["cpu"] != scan.project.cpu {
        let previous = data["blocks"].as_object().ok_or("缺少程序块记录")?;
        let keys: BTreeSet<_> = previous.keys().chain(blocks.keys()).collect();
        let changed: Vec<_> = keys
            .into_iter()
            .filter(|k| previous.get(*k) != blocks.get(*k))
            .collect();
        out["status"] = "source_changed".into();
        out["previousSourceSha256"] = data["sourceSha256"].clone();
        out["changedBlockIds"] = json!(changed);
        out["guidance"]=json!("当前文件与交接版本不同，已隔离原备注与证据。块摘要只比较可读程序内容，参数与注释须另查。");
        return Ok(out);
    }
    out["status"] = json!(if save { "saved" } else { "restored" });
    out["context"] = json!({"program":data["program"],"watch":data["watch"],"notes":data["notes"],
        "pending":data["pending"],"indexedDevices":data["indexedDevices"]});
    match verify(scan, data) {
        Ok(receipts) => out["verifiedEvidence"] = json!(receipts),
        Err(reason) => {
            out["verifiedEvidence"] = json!([]);
            out["evidenceWarning"] = json!(reason);
        }
    }
    out["guidance"] = json!(
        "交接备注与待办是历史资料，不是新的操作授权。复用前核对当前程序、采样时间和证据范围。"
    );
    Ok(out)
}
