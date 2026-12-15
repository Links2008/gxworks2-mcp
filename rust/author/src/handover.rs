use crate::{
    analysis::Sites,
    il::{self, Ins},
    logic::Rung,
    workspace, Res, Workspace,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::{Cursor, Read, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, LazyLock, Mutex,
    },
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

const MANIFEST: &str = "归档清单.json";
const FILES: [&str; 10] = [
    "程序.il",
    "程序信息.json",
    "I_O清单.csv",
    "软元件引用.json",
    "步骤与置复位.json",
    "静态检查.json",
    "归档证据.json",
    "现场信息.json",
    "交付说明.txt",
    MANIFEST,
];
const MAX: u64 = 16 * 1024 * 1024;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct EvidenceKey {
    pub path: PathBuf,
    pub block: String,
    pub source_hash: String,
}

#[derive(Clone, Default)]
pub struct EvidenceStore(Arc<Mutex<RecentEvidence>>);
#[derive(Default)]
struct RecentEvidence {
    records: VecDeque<(EvidenceKey, Value)>,
    evicted: u64,
}

pub(crate) static LEGACY_EVIDENCE: LazyLock<EvidenceStore> = LazyLock::new(EvidenceStore::default);
fn unique() -> String {
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{time:x}{:x}{:x}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn remember(
    ws: &Workspace,
    name: &str,
    cpu: &str,
    version: &str,
    kind: &str,
    role: &str,
    data: &Value,
) -> Option<String> {
    if serde_json::to_vec(data).map_or(true, |x| x.len() > 131072) {
        return None;
    }
    let key = ws.evidence_key(name).ok()?;
    let id = unique();
    let mut r = json!({"id":id,"cpu":cpu,"programSha256":version,"kind":kind,"role":role,"createdUtc":chrono::Utc::now().to_rfc3339(),"result":data});
    if !key.source_hash.is_empty() {
        r["sourceSha256"] = json!(key.source_hash);
        r["block"] = json!(key.block);
    }
    let mut records = ws.evidence.0.lock().unwrap_or_else(|e| e.into_inner());
    if records.records.len() >= 32 {
        records.records.pop_front();
        records.evicted = records.evicted.saturating_add(1);
    }
    records.records.push_back((key, r));
    Some(id)
}
fn json_bytes(v: Value) -> Vec<u8> {
    serde_json::to_vec_pretty(&v).expect("JSON value is serializable")
}
fn io_cell(s: String) -> String {
    if s.starts_with(['\t', '\r', '\n'])
        || s.trim_start_matches([' ', '\t', '\r', '\n'])
            .starts_with(['=', '+', '-', '@'])
    {
        format!("'{s}")
    } else {
        s
    }
}
pub fn export(
    ws: &Workspace,
    name: &str,
    cpu: &str,
    p: &[Ins],
    rs: &[Rung],
    sites: &Sites,
    specified: &str,
    source: Option<&Value>,
) -> Res<Value> {
    if p.len() > 8192 {
        return Err("归档程序最多8192条指令".into());
    }
    let now = chrono::Utc::now().to_rfc3339();
    let il = il::render(p);
    let version = digest(il.as_bytes());
    let root = ws.project(name)?;
    let key = ws.evidence_key(name)?;
    let (evidence, excluded, evicted) = {
        let guard = ws.evidence.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut matching = vec![];
        let mut excluded = 0;
        for (k, v) in guard
            .records
            .iter()
            .filter(|(k, _)| k.path == key.path && k.block == key.block)
        {
            if k.source_hash == key.source_hash && v["cpu"] == cpu && v["programSha256"] == version
            {
                matching.push(v.clone())
            } else {
                excluded += 1
            }
        }
        (matching, excluded, guard.evicted)
    };
    let comments = ws.comments(name)?;
    let mut labels = BTreeMap::new();
    for (n, label) in &comments {
        if let Some(k) = crate::validate::canonical(n) {
            let e = labels.entry(k).or_insert(label.clone());
            if e != label {
                *e = "[待确认：注释冲突]".into()
            }
        }
    }
    let mut csv = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(vec![0xef, 0xbb, 0xbf]);
    csv.write_record(["软元件", "类型", "注释", "引用行", "端子号"])
        .map_err(|e| e.to_string())?;
    for (d, s) in sites.iter().filter(|(d, _)| d.starts_with(['X', 'Y'])) {
        let lines = s
            .iter()
            .filter_map(|r| r["rung"].as_u64().map(|n| n + 1))
            .collect::<BTreeSet<_>>()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        csv.write_record(
            [
                d.clone(),
                if d.starts_with('X') {
                    "输入"
                } else {
                    "输出"
                }
                .into(),
                labels
                    .get(d)
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or("[待填写]".into()),
                lines,
                "[待填写]".into(),
            ]
            .map(io_cell),
        )
        .map_err(|e| e.to_string())?
    }
    let reset:Vec<_>=rs.iter().filter(|r|matches!(r.ins.op.as_str(),"SET"|"RST")).map(|r|json!({"line":r.steps.1+1,"instruction":r.ins.body(),"condition":r.node.as_ref().map(|n|n.display(false)).unwrap_or("None".into()),"comment":r.ins.note.as_deref().unwrap_or("[待填写]")})).collect();
    // Preserve the session alias for evidence lookup, use the actual file for display.
    let name = source
        .and_then(|s| s["file"].as_str())
        .and_then(|file| std::path::Path::new(file).file_stem())
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && !s.contains(['/', '\\', '\r', '\n']))
        .unwrap_or(name);
    let mut info =
        json!({"project":name,"cpu":cpu,"programSha256":version,"deviceComments":comments});
    if let Some(source) = source {
        info["sourceGxw"] = source.clone();
    }
    let scope = if info["sourceGxw"]["sfc"].is_object() {
        "\n本包仅分析指定 SFC 块。程序.il 仅展示活动步及动作，禁止用作可执行程序。转移与跳转请查看程序信息.json 的 sourceGxw.sfc。"
    } else {
        ""
    };
    let mut data:BTreeMap<&str,Vec<u8>>=BTreeMap::from([
        ("程序.il",il.into_bytes()),("程序信息.json",json_bytes(info)),
        ("I_O清单.csv",csv.into_inner().map_err(|e|e.to_string())?),("软元件引用.json",json_bytes(json!(sites))),
        ("步骤与置复位.json",json_bytes(json!({"sfc":crate::sfc_view(p,rs),"setReset":reset,"note":"未发现STL时不编造步骤；置复位用途与报警含义须按工艺确认。"}))),
        ("静态检查.json",json_bytes(crate::validate::validate(p,cpu))),("归档证据.json",json_bytes(json!(evidence))),
        ("现场信息.json",json_bytes(json!({"设备/工位":"[待填写]","接线版本":"[待填写]","调试人员":"[待填写]","复核人员":"[待填写]","现场验收":"[待评定]"}))),
        ("交付说明.txt",format!("调试交付资料\n程序：{name}\nCPU：{cpu}\n代码SHA256：{version}\n生成UTC：{now}\n当前版本归档证据：{}条\n本会话累计淘汰 {evicted} 条，重连后需重新采集。{scope}\n现场验收：[待评定]。",evidence.len()).into_bytes())]);
    let hashes: BTreeMap<_, _> = data.iter().map(|(k, v)| (*k, digest(v))).collect();
    data.insert(MANIFEST,json_bytes(json!({"project":name,"cpu":cpu,"programSha256":version,"createdUtc":now,"evidenceCount":evidence.len(),"excludedVersionRecords":excluded,"evictedRecords":evicted,"evidenceScope":"仅当前会话的匹配版本近期记录，最多32条，重连后重新采集","programMatchVerified":false,"acceptance":"待评定","files":hashes})));
    if data.values().map(Vec::len).sum::<usize>() > MAX as usize {
        return Err("资料超过16MiB".into());
    }
    let path = if specified.is_empty() {
        let dir = root.parent().unwrap().parent().unwrap().join("handover");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        dir.join(format!("{name}_{}.zip", unique()))
    } else {
        std::path::absolute(specified).map_err(|e| e.to_string())?
    };
    workspace::regular(&path)?;
    if path.exists()
        || !path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("zip"))
    {
        return Err("输出必须是新ZIP文件".into());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or("invalid archive path")?)
        .map_err(|e| e.to_string())?;
    {
        let mut archive = ZipWriter::new(tmp.as_file_mut());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (k, bytes) in &data {
            archive.start_file(*k, options).map_err(|e| e.to_string())?;
            archive.write_all(bytes).map_err(|e| e.to_string())?;
        }
        archive.finish().map_err(|e| e.to_string())?;
    }
    let bytes = fs::read(tmp.path()).map_err(|e| e.to_string())?;
    let restored = unpack(&bytes)?;
    if data.iter().any(|(k, v)| restored.get(*k) != Some(v)) {
        return Err("ZIP读回不一致".into());
    }
    tmp.persist_noclobber(&path).map_err(|e| e.to_string())?;
    Ok(
        json!({"ok":true,"path":path,"sha256":digest(&bytes),"files":FILES,"programSha256":version,"evidenceCount":evidence.len(),"excludedVersionRecords":excluded,"evictedRecords":evicted,
        "programModified":false,"simulatorAccessed":false,"physicalPlc":false,"acceptance":"待评定"}),
    )
}
fn unpack(bytes: &[u8]) -> Res<BTreeMap<String, Vec<u8>>> {
    let mut z = ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    // Read the end record as well: the library indexes members by name and
    // may collapse duplicates. Count the original central-directory entries.
    let end = (0..bytes.len().saturating_sub(21))
        .rev()
        .take(65536)
        .find(|&i| {
            bytes[i..].starts_with(b"PK\x05\x06")
                && i + 22 + u16::from_le_bytes([bytes[i + 20], bytes[i + 21]]) as usize
                    == bytes.len()
        })
        .ok_or("invalid ZIP end record")?;
    if usize::from(u16::from_le_bytes([bytes[end + 10], bytes[end + 11]])) != FILES.len()
        || z.len() != FILES.len()
    {
        return Err("资料文件缺失、重复或包含未知路径".into());
    }
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    for i in 0..z.len() {
        // Check the complete archive's member headers before decompressing any entry.
        let member = z.by_index_raw(i).map_err(|e| e.to_string())?;
        let size = member.size();
        let filename = member.name().to_owned();
        if member.encrypted() || !FILES.contains(&filename.as_str()) || !names.insert(filename) {
            return Err("ZIP 成员无效".into());
        }
        if size > MAX - total {
            return Err("展开资料超过16MiB".into());
        }
        total += size;
    }
    let mut files = BTreeMap::new();
    for i in 0..z.len() {
        let member = z.by_index(i).map_err(|e| e.to_string())?;
        let size = member.size();
        let filename = member.name().to_owned();
        let mut v = Vec::new();
        member
            .take(size + 1)
            .read_to_end(&mut v)
            .map_err(|e| e.to_string())?;
        if v.len() as u64 != size {
            return Err("ZIP 记录长度不符".into());
        }
        files.insert(filename, v);
    }
    Ok(files)
}
pub fn verify(ws: &Workspace, path: &str, name: &str) -> Res<Value> {
    let path = std::path::absolute(path).map_err(|e| e.to_string())?;
    workspace::regular(&path)?;
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .map_err(|e| e.to_string())?
        .take(2 * MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > 2 * MAX {
        return Err("ZIP文件超过32MiB".into());
    }
    let files = unpack(&bytes)?;
    let parse = |key: &str| serde_json::from_slice::<Value>(&files[key]).map_err(|e| e.to_string());
    let manifest = parse(MANIFEST)?;
    let info = parse("程序信息.json")?;
    let evidence = parse("归档证据.json")?;
    let records = evidence.as_array().ok_or("invalid evidence")?;
    let hashes = manifest["files"]
        .as_object()
        .filter(|v| v.len() + 1 == FILES.len())
        .ok_or("invalid manifest file list")?;
    for (k, v) in files.iter().filter(|(k, _)| k.as_str() != MANIFEST) {
        if hashes.get(k).and_then(Value::as_str) != Some(&digest(v)) {
            return Err(format!("文件哈希不一致：{k}"));
        }
    }
    for k in ["project", "cpu", "programSha256"] {
        if !manifest[k].as_str().is_some_and(|s| !s.is_empty()) || manifest[k] != info[k] {
            return Err("程序信息与归档清单不一致".into());
        }
    }
    let hash = digest(&files["程序.il"]);
    if manifest["programSha256"] != hash {
        return Err("程序内容与归档版本不一致".into());
    }
    if records.len() > 32
        || manifest["evidenceCount"].as_u64() != Some(records.len() as u64)
        || records.iter().any(|e| {
            e["programSha256"] != hash || e["cpu"] != manifest["cpu"] || !e["result"].is_object()
        })
    {
        return Err("归档证据版本或数量不符".into());
    }
    let mut current = Value::Null;
    let mut matched = None;
    if !name.is_empty() {
        let _guard = ws.lock(name)?;
        let (cpu, p) = workspace::read_program(&ws.project(name)?)?;
        let sha = digest(il::render(&p).as_bytes());
        matched = Some(manifest["cpu"] == cpu && hash == sha);
        current = json!({"project":name,"cpu":cpu,"programSha256":sha})
    }
    let mut result = json!({"ok":matched!=Some(false),"status":if matched==Some(false){"workspace_mismatch"}else{"verified"},"path":path,"sha256":digest(&bytes),"checkedFiles":FILES.len(),"integrityVerified":true,"project":manifest["project"],"cpu":manifest["cpu"],"programSha256":hash,"evidenceCount":records.len(),"evictedRecords":manifest["evictedRecords"].as_u64().unwrap_or(0),"workspaceMatch":matched,"workspaceVersion":current,"signatureVerified":false,"programMatchVerified":false,"readOnly":true,"programModified":false,"simulatorAccessed":false,"physicalPlc":false,"acceptance":"待评定"});
    if let Some(source) = info.get("sourceGxw") {
        if !source["block"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
            || !source["sha256"]
                .as_str()
                .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Err("归档的 GXW 来源记录无效".into());
        }
        if records.iter().any(|record| {
            record["block"] != source["block"] || record["sourceSha256"] != source["sha256"]
        }) {
            return Err("归档证据与 GXW 程序块或文件版本不一致".into());
        }
        result["sourceGxw"] = source.clone();
    }
    Ok(result)
}
