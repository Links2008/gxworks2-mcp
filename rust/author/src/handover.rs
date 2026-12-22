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
const HTML_REPORT: &str = "验收交付报告.html";
const LEGACY_FILES: [&str; 10] = [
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
const FILES: [&str; 11] = [
    "程序.il",
    "程序信息.json",
    "I_O清单.csv",
    "软元件引用.json",
    "步骤与置复位.json",
    "静态检查.json",
    "归档证据.json",
    "现场信息.json",
    "交付说明.txt",
    HTML_REPORT,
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
pub(crate) fn digest(bytes: &[u8]) -> String {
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
/// HTML 转义，防止注释或工程名中的特殊字符破坏交付报告结构。
fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// 生成可直接用于浏览器打印或归档签核的独立 HTML 调试验收交付报告（零外部依赖）。
#[allow(clippy::too_many_arguments)]
fn render_html_report(
    name: &str,
    cpu: &str,
    version: &str,
    now: &str,
    sites: &Sites,
    labels: &BTreeMap<String, String>,
    reset: &[Value],
    safety: &Value,
    evidence_count: usize,
    source: Option<&Value>,
) -> Vec<u8> {
    let mut io_rows = String::new();
    for (d, s) in sites.iter().filter(|(d, _)| d.starts_with(['X', 'Y'])) {
        let lines = s
            .iter()
            .filter_map(|r| r["rung"].as_u64().map(|n| n + 1))
            .collect::<BTreeSet<_>>()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let kind = if d.starts_with('X') { "输入 (X)" } else { "输出 (Y)" };
        let label = labels
            .get(d)
            .filter(|v| !v.is_empty())
            .map(String::as_str)
            .unwrap_or("[待填写]");
        io_rows.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td>{}</td><td>{}</td><td></td></tr>",
            escape_html(d),
            kind,
            escape_html(label),
            escape_html(&lines)
        ));
    }
    if io_rows.is_empty() {
        io_rows.push_str("<tr><td colspan=\"5\">未检出物理 X/Y 引用</td></tr>");
    }

    let mut safety_rows = String::new();
    for (badge, list) in [
        ("阻断", safety["blockers"].as_array()),
        ("警告", safety["warnings"].as_array()),
    ] {
        if let Some(items) = list {
            for item in items {
                let code = item["code"].as_str().unwrap_or("-");
                let msg = item["message"].as_str().unwrap_or("-");
                safety_rows.push_str(&format!(
                    "<tr><td><span class=\"tag {}\">{}</span></td><td><code>{}</code></td><td>{}</td></tr>",
                    if badge == "阻断" { "err" } else { "warn" },
                    badge,
                    escape_html(code),
                    escape_html(msg)
                ));
            }
        }
    }
    if safety_rows.is_empty() {
        safety_rows.push_str(
            "<tr><td><span class=\"tag ok\">通过</span></td><td><code>clean</code></td><td>未检出默认红线隐患</td></tr>",
        );
    }

    let mut reset_rows = String::new();
    for item in reset {
        reset_rows.push_str(&format!(
            "<tr><td>{}</td><td><code>{}</code></td><td><code>{}</code></td><td>{}</td></tr>",
            item["line"].as_u64().unwrap_or(0),
            escape_html(item["instruction"].as_str().unwrap_or("")),
            escape_html(item["condition"].as_str().unwrap_or("")),
            escape_html(item["comment"].as_str().unwrap_or(""))
        ));
    }
    if reset_rows.is_empty() {
        reset_rows.push_str("<tr><td colspan=\"4\">无 SET/RST 指令</td></tr>");
    }

    let source_meta = source
        .map(|s| {
            format!(
                "<div><strong>源 GXW：</strong>{} / 块 <code>{}</code> / SHA-256 <code>{}</code></div>",
                escape_html(s["file"].as_str().unwrap_or("-")),
                escape_html(s["block"].as_str().unwrap_or("-")),
                escape_html(s["sha256"].as_str().unwrap_or("-"))
            )
        })
        .unwrap_or_default();

    let risk = safety["riskLevel"].as_str().unwrap_or("unknown");
    let blockers = safety["blockerCount"].as_u64().unwrap_or(0);
    let warnings = safety["warningCount"].as_u64().unwrap_or(0);

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>PLC 调试验收交付报告 - {title}</title>
<style>
  body {{ font-family: "Microsoft YaHei", "Segoe UI", system-ui, sans-serif; color: #1e293b; background: #f8fafc; margin: 0; padding: 24px; line-height: 1.55; }}
  .sheet {{ max-width: 980px; margin: 0 auto; background: #fff; border: 1px solid #cbd5e1; border-radius: 8px; padding: 28px 32px; }}
  h1 {{ margin: 0 0 8px; font-size: 22px; color: #0f172a; }}
  h2 {{ margin: 24px 0 10px; font-size: 16px; border-left: 4px solid #2563eb; padding-left: 10px; color: #0f172a; }}
  .meta {{ background: #f1f5f9; border-radius: 6px; padding: 12px 16px; font-size: 13px; display: grid; gap: 4px; }}
  .kpi {{ display: grid; grid-template-columns: repeat(4, 1fr); gap: 12px; margin-top: 14px; }}
  .card {{ border: 1px solid #e2e8f0; border-radius: 6px; padding: 10px 12px; background: #fff; }}
  .card .label {{ font-size: 12px; color: #64748b; }}
  .card .val {{ font-size: 18px; font-weight: 700; margin-top: 2px; }}
  table {{ width: 100%; border-collapse: collapse; font-size: 13px; margin-top: 8px; }}
  th, td {{ border: 1px solid #cbd5e1; padding: 7px 10px; text-align: left; vertical-align: top; }}
  th {{ background: #f1f5f9; font-weight: 600; }}
  code {{ font-family: Consolas, Menlo, monospace; font-size: 12px; background: #f1f5f9; padding: 1px 4px; border-radius: 3px; }}
  .tag {{ display: inline-block; padding: 2px 7px; border-radius: 4px; font-size: 12px; font-weight: 600; }}
  .tag.ok {{ background: #dcfce7; color: #166534; }}
  .tag.warn {{ background: #fef9c3; color: #854d0e; }}
  .tag.err {{ background: #fee2e2; color: #991b1b; }}
  .sign {{ display: grid; grid-template-columns: repeat(3, 1fr); gap: 16px; margin-top: 14px; }}
  .sign div {{ border-bottom: 1px solid #94a3b8; padding: 18px 4px 6px; font-size: 13px; color: #475569; }}
  .foot {{ margin-top: 18px; font-size: 12px; color: #64748b; }}
  @media print {{ body {{ background: #fff; padding: 0; }} .sheet {{ border: none; padding: 0; }} }}
</style>
</head>
<body>
<div class="sheet">
  <h1>三菱 PLC 工程调试与生产验收交付报告</h1>
  <div class="meta">
    <div><strong>工程名称：</strong>{title}　<strong>CPU：</strong><code>{cpu}</code>　<strong>生成时间 (UTC)：</strong>{now}</div>
    <div><strong>程序 IL SHA-256：</strong><code>{version}</code></div>
    {source_meta}
  </div>
  <div class="kpi">
    <div class="card"><div class="label">静态安全风险等级</div><div class="val">{risk}</div></div>
    <div class="card"><div class="label">红线阻断项</div><div class="val">{blockers}</div></div>
    <div class="card"><div class="label">交付警告项</div><div class="val">{warnings}</div></div>
    <div class="card"><div class="label">归档诊断/影响证据</div><div class="val">{evidence_count} 条</div></div>
  </div>

  <h2>一、生产级静态安全门禁审查</h2>
  <table>
    <thead><tr><th style="width:76px">级别</th><th style="width:180px">规则项</th><th>说明</th></tr></thead>
    <tbody>{safety_rows}</tbody>
  </table>

  <h2>二、物理 I/O 清单与端子核对表</h2>
  <table>
    <thead><tr><th style="width:90px">软元件</th><th style="width:90px">类型</th><th>注释</th><th style="width:140px">程序引用行</th><th style="width:120px">现场端子/核对</th></tr></thead>
    <tbody>{io_rows}</tbody>
  </table>

  <h2>三、置位与复位清单 (SET / RST)</h2>
  <table>
    <thead><tr><th style="width:70px">行号</th><th style="width:160px">指令</th><th>触发条件</th><th>注释</th></tr></thead>
    <tbody>{reset_rows}</tbody>
  </table>

  <h2>四、现场 SAT 验收与签字确认</h2>
  <table>
    <thead><tr><th style="width:52px">勾选</th><th>验收项</th><th style="width:200px">实测备注</th></tr></thead>
    <tbody>
      <tr><td>☐</td><td>已核对程序 SHA-256 与归档 ZIP 一致，且已在 GX Works2 独立打开并零错误编译</td><td></td></tr>
      <tr><td>☐</td><td>已完成硬接线急停、安全门及正反转/限位机械互锁点动验证</td><td></td></tr>
      <tr><td>☐</td><td>已完成虚拟仿真或空载单步测试，确认无非预期输出与卡步</td><td></td></tr>
    </tbody>
  </table>
  <div class="sign">
    <div>编写 / 调试：</div>
    <div>工艺 / 电气复核：</div>
    <div>现场批准与日期：</div>
  </div>
  <p class="foot">本报告由 GX Works2 MCP 自动生成并受 <code>归档清单.json</code> SHA-256 保护。静态分析不能替代硬接线急停与设备现场安全验收。</p>
</div>
</body>
</html>
"#,
        title = escape_html(name),
        cpu = escape_html(cpu),
        now = escape_html(now),
        version = escape_html(version),
        source_meta = source_meta,
        risk = escape_html(risk),
        blockers = blockers,
        warnings = warnings,
        evidence_count = evidence_count,
        safety_rows = safety_rows,
        io_rows = io_rows,
        reset_rows = reset_rows,
    );
    html.into_bytes()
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
    let safety_report = crate::safety::audit(name, cpu, p, rs, sites, &comments, &json!({}))?;
    let html_report = render_html_report(
        name,
        cpu,
        &version,
        &now,
        sites,
        &labels,
        &reset,
        &safety_report,
        evidence.len(),
        source,
    );
    let mut data:BTreeMap<&str,Vec<u8>>=BTreeMap::from([
        ("程序.il",il.into_bytes()),("程序信息.json",json_bytes(info)),
        ("I_O清单.csv",csv.into_inner().map_err(|e|e.to_string())?),("软元件引用.json",json_bytes(json!(sites))),
        ("步骤与置复位.json",json_bytes(json!({"sfc":crate::sfc_view(p,rs),"setReset":reset,"note":"未发现STL时不编造步骤；置复位用途与报警含义须按工艺确认。"}))),
        ("静态检查.json",json_bytes(json!({"validation":crate::validate::validate(p,cpu),"safetyAudit":safety_report}))),
        ("归档证据.json",json_bytes(json!(evidence))),
        ("现场信息.json",json_bytes(json!({"设备/工位":"[待填写]","接线版本":"[待填写]","调试人员":"[待填写]","复核人员":"[待填写]","现场验收":"[待评定]"}))),
        ("交付说明.txt",format!("调试交付资料\n程序：{name}\nCPU：{cpu}\n代码SHA256：{version}\n生成UTC：{now}\n当前版本归档证据：{}条\n本会话累计淘汰 {evicted} 条，重连后需重新采集。{scope}\n现场验收：[待评定]。",evidence.len()).into_bytes()),
        (HTML_REPORT, html_report)]);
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
    let expected_list: &[&str] = match usize::from(u16::from_le_bytes([bytes[end + 10], bytes[end + 11]])) {
        n if n == FILES.len() && z.len() == FILES.len() => &FILES,
        n if n == LEGACY_FILES.len() && z.len() == LEGACY_FILES.len() => &LEGACY_FILES,
        _ => return Err("资料文件缺失、重复或包含未知路径".into()),
    };
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    for i in 0..z.len() {
        // Check the complete archive's member headers before decompressing any entry.
        let member = z.by_index_raw(i).map_err(|e| e.to_string())?;
        let size = member.size();
        let filename = member.name().to_owned();
        if member.encrypted() || !expected_list.contains(&filename.as_str()) || !names.insert(filename) {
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
        .filter(|v| v.len() + 1 == files.len())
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
    let mut result = json!({"ok":matched!=Some(false),"status":if matched==Some(false){"workspace_mismatch"}else{"verified"},"path":path,"sha256":digest(&bytes),"checkedFiles":files.len(),"integrityVerified":true,"project":manifest["project"],"cpu":manifest["cpu"],"programSha256":hash,"evidenceCount":records.len(),"evictedRecords":manifest["evictedRecords"].as_u64().unwrap_or(0),"workspaceMatch":matched,"workspaceVersion":current,"signatureVerified":false,"programMatchVerified":false,"readOnly":true,"programModified":false,"simulatorAccessed":false,"physicalPlc":false,"acceptance":"待评定"});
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
