//! Explicit local checkpoints, separate from project files and audit outcomes.
use crate::{
    current_workspace, handover,
    workspace::{self, Workspace},
    Res,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub struct Store {
    ws: Workspace,
    key: String,
    file: PathBuf,
}
impl Store {
    pub fn open(source: &str) -> Res<Self> {
        let ws = current_workspace()?;
        let canonical = Path::new(source)
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let key = handover::digest(canonical.to_string_lossy().as_bytes());
        let dir = ws.root.join("project-context-v1");
        workspace::regular(&dir)?;
        let file = dir.join(format!("{key}.json"));
        Ok(Self { ws, key, file })
    }
    pub fn read(&self) -> Res<Option<Value>> {
        workspace::regular(&self.file)?;
        let f = match fs::File::open(&self.file) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let mut bytes = vec![];
        f.take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > 1024 * 1024 {
            return Err("工程上下文过大".into());
        }
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| "本地上下文无法解析")?;
        if v["data"]["schema"] != 1
            || v["data"]["projectKey"] != self.key
            || v["revision"] != handover::digest(v["data"].to_string().as_bytes())
        {
            return Err("上下文版本、路径或摘要不一致，未加载".into());
        }
        Ok(Some(v))
    }
    pub fn save(&self, mut data: Value, previous: Option<&str>) -> Res<Value> {
        let _lock = self.ws.lock(&self.key)?;
        let current = self.read()?;
        if current.as_ref().and_then(|v| v["revision"].as_str()) != previous {
            return Err("revision_conflict: 请先 load 并核对已有交接内容".into());
        }
        data["schema"] = json!(1);
        data["projectKey"] = json!(self.key);
        data["savedUtc"] = json!(chrono::Utc::now().to_rfc3339());
        let revision = handover::digest(data.to_string().as_bytes());
        let envelope = json!({"revision":revision,"data":data});
        let bytes = envelope.to_string();
        if bytes.len() > 1024 * 1024 {
            return Err("上下文超过 1 MiB，未保存".into());
        }
        workspace::atomic_write(&self.file, bytes.as_bytes())?;
        Ok(envelope)
    }
}

pub fn receipts(ws: &Workspace, name: &str, ids: &[Value]) -> Res<Vec<Value>> {
    let key = ws.evidence_key(name)?;
    let (cpu, version) = ws.program_version(name)?;
    let mut rows = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for v in ids {
        let id = v.as_str().ok_or("证据 ID 无效")?;
        if !seen.insert(id) {
            return Err("重复的证据 ID".into());
        }
        let r = handover::restore(id, &key, &cpu, &version)?;
        rows.push(json!({"id":id,"kind":r["kind"],"role":r["role"],"createdUtc":r["createdUtc"]}));
    }
    Ok(rows)
}

pub fn archive_build(ws: &Workspace, data: &mut Value) -> Res<()> {
    let (cpu, hash) = ws.program_version("current")?;
    handover::attach_receipt(ws, "current", &cpu, &hash, "simulator_build", data);
    if data["persisted"] != true {
        return Err(format!("构建证据未保存 {}", data["archiveWarning"]));
    }
    Ok(())
}
pub fn restore_build(ws: &Workspace, id: &str) -> Res<Value> {
    let (cpu, hash) = ws.program_version("current")?;
    let receipt = handover::restore(id, &ws.evidence_key("current")?, &cpu, &hash)?;
    if receipt["kind"] != "simulator_build" {
        return Err("请提供该工程的仿真构建证据 ID".into());
    }
    Ok(receipt["result"].clone())
}
pub fn archive_record(ws: &Workspace, data: &mut Value) -> Res<()> {
    let (cpu, hash) = ws.program_version("current")?;
    if !std::env::var_os("GXWORKS2_EVIDENCE_DIR").is_some_and(|d| Path::new(&d).is_absolute()) {
        return Err("归档需设置绝对路径 GXWORKS2_EVIDENCE_DIR".into());
    }
    handover::attach_receipt(ws, "current", &cpu, &hash, "imported_timeline", data);
    if data["persisted"] != true {
        return Err(format!(
            "时序未归档，检查目录和 2 MiB 记录限制。{}",
            data["archiveWarning"]
        ));
    }
    Ok(())
}

pub fn restore_record(ws: &Workspace, id: &str) -> Res<Value> {
    let (cpu, hash) = ws.program_version("current")?;
    let r = handover::restore(id, &ws.evidence_key("current")?, &cpu, &hash)?;
    match r["kind"].as_str() {
        Some("imported_timeline") => Ok(r["result"].clone()),
        Some("simulator_verify") if r["result"]["workspaceStable"] == true => {
            Ok(json!({"recording":r["result"]["result"]}))
        }
        _ => Err("请选择已归档的时序或与程序匹配的仿真记录".into()),
    }
}
