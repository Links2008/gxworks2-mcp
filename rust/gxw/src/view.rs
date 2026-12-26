use crate::{
    project::{sha, Entry, Project, ST_CPUS},
    sfc, st, tokens, Result,
};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

fn path_names(c: &cfb::CompoundFile<std::io::Cursor<Vec<u8>>>) -> BTreeSet<String> {
    c.walk()
        .filter(|e| e.is_stream())
        .map(|entry| {
            entry
                .path()
                .to_string_lossy()
                .trim_start_matches(['\\', '/'])
                .replace('\\', "/")
        })
        .collect()
}
fn summary(p: &mut Project) -> Value {
    let outer = path_names(&p.outer);
    let inner = path_names(&p.inner);
    let mapped: BTreeSet<_> = p
        .entries
        .iter()
        .filter(|e| inner.contains(&e.id))
        .map(|e| e.id.clone())
        .collect();
    let qcd = p
        .entries
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case("COMMENT.qcd"));
    let known: BTreeSet<&str> = [
        "Project.gd2",
        "_hdb",
        "projectlist.xml",
        "projectdatalist.xml",
        "checkout.xml",
        "dataprotection.xml",
        "history.xml",
        "label.xml",
        "labellink.xml",
        "securitylevel.xml",
        "storedhistory.xml",
        "user.xml",
    ]
    .into();
    let mut diag = vec![];
    let mut orphan: Vec<_> = inner
        .difference(&mapped)
        .filter_map(|id| id.parse::<u64>().ok())
        .collect();
    orphan.sort_unstable();
    if !orphan.is_empty() {
        diag.push(format!(
            "inner streams not referenced by the inventory: {:?}",
            &orphan[..orphan.len().min(12)]
        ))
    }
    let unknown = outer
        .iter()
        .filter(|n| !n.contains('/') && !known.contains(n.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    if !unknown.is_empty() {
        diag.push(format!(
            "top-level streams kept opaque: {}",
            unknown
                .iter()
                .take(10)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
    let mut kinds = BTreeMap::new();
    for entry in &p.entries {
        *kinds.entry(entry.kind().to_ascii_lowercase()).or_insert(0) += 1
    }
    let programs = p
        .entries
        .iter()
        .filter(|e| is_program(e))
        .map(|e| &e.name)
        .collect::<Vec<_>>();
    json!({"path":p.path,"projectName":p.name,"cpu":p.cpu,"textEncoding":p.encoding,"created":p.created,
        "dataFiles":p.entries.len(),"byKind":kinds,"programs":programs,"deviceCommentFile":qcd.map(|e|&e.name),
        "diagnostics":diag,"coverage":{"outerStreams":outer.len(),"innerStreams":mapped.len(),"dataFiles":p.entries.len(),
        "dataFilesWithBytes":p.entries.iter().filter(|e|mapped.contains(&e.id)).count(),"programBodiesDecoded":0}})
}
pub(crate) fn is_program(e: &Entry) -> bool {
    !e.scrap && matches!(e.kind(), "pou" | "program")
}
pub(crate) fn decode(p: &Project, e: &Entry, data: &[u8]) -> Result<Value> {
    if e.kind() == "pou" && sfc::is_source(data) {
        if p.cpu != "FX3U/FX3UC" {
            return Err("原生 SFC 读回目前核验 FX3U/FX3UC".into());
        }
        let mut v = sfc::block_with_encoding(data, &p.encoding)?;
        let decoded = v["sourceReadback"] != false;
        let coverage = v["bodyCoverage"].as_f64().unwrap_or(1.0);
        v.as_object_mut().unwrap().extend(json!({"decoded":decoded,"coverage":coverage,
            "representation":"native-sfc-graph","recommendedTool":"gx_sfc_read","editable":false,"runnable":false}).as_object().unwrap().clone());
        return Ok(v);
    }
    Ok(if e.kind() == "pou" {
        tokens::pou(data, &p.cpu, &p.encoding)
    } else {
        tokens::main_res(data, &p.cpu, &p.encoding)
    })
}

pub fn program_capabilities(p: &mut Project) -> Vec<Value> {
    let permissions = p.permissions();
    p.entries.clone().into_iter().filter(is_program).map(|e| {
        let detail = match &permissions {
            Err(reason) => json!({"format":"unclassified","readStatus":"restricted","reason":reason}),
            Ok(ids) if !ids.contains(&e.id) => json!({"format":"unclassified","readStatus":"restricted",
                "reason":"程序的读取权限受限或未确认"}),
            Ok(_) => p.payload(&e).and_then(|data| capability(p, &e, &data))
                .unwrap_or_else(|reason| json!({"format":"unclassified","readStatus":"unsupported","reason":reason})),
        };
        let mut row = detail;
        row["name"] = json!(e.name);
        row["kind"] = json!(e.kind());
        row
    }).collect()
}

fn capability(p: &Project, e: &Entry, data: &[u8]) -> Result<Value> {
    let program_pou = e.name.ends_with(".Program.pou");
    if program_pou && ST_CPUS.contains(&p.cpu.as_str()) && st::decode(data).is_ok() {
        return Ok(json!({"format":"structured-text","readStatus":"complete",
            "readTool":"gx_gxw_st_read","compareTool":"gx_gxw_st_compare","coverage":1.0}));
    }
    let decoded = decode(p, e, data)?;
    if decoded["representation"] == "native-sfc-graph" {
        let tool = if program_pou {
            "gx_sfc_read"
        } else {
            "gx_gxw_open"
        };
        let status = if decoded["decoded"] == true {
            "complete"
        } else {
            "partial"
        };
        return Ok(json!({"format":"native-sfc-graph","readStatus":status,
            "readTool":tool,"topologyVerified":decoded["topologyVerified"],"coverage":decoded["coverage"]}));
    }
    let coverage = decoded["coverage"].as_f64().unwrap_or(0.0);
    if decoded["decoded"] == true && coverage == 1.0 {
        let format = match (e.kind(), decoded["framing"].as_str()) {
            ("pou", Some("simple-token-frame")) => "simple-ladder",
            ("pou", _) => "instruction-list",
            _ => "compiled-il",
        };
        return Ok(
            json!({"format":format,"readStatus":"complete","readTool":"gx_gxw_open","coverage":coverage}),
        );
    }
    let reason = decoded["stopReason"]
        .as_str()
        .or_else(|| decoded["error"].as_str())
        .unwrap_or("程序正文格式尚未核验");
    if coverage > 0.0 {
        return Ok(
            json!({"format":"unclassified","readStatus":"partial","readTool":"gx_gxw_open",
            "coverage":coverage,"reason":reason}),
        );
    }
    Ok(json!({"format":"unclassified","readStatus":"unsupported","reason":reason}))
}

fn structure(name: &str, data: &[u8]) -> Value {
    let records = tokens::records(data);
    let sizes: Vec<_> = records
        .iter()
        .filter(|(_, n, _)| *n < 0x100000)
        .map(|(_, n, _)| *n)
        .collect();
    json!({"name":name,"available":true,"size":data.len(),"sha256":&sha(data)[..16],"recordAnchors":sizes.len(),
        "anchorSizes":sizes.into_iter().take(12).collect::<Vec<_>>(),"decodedInstructions":0})
}

fn file_program(p: &Project, name: &str) -> Result<Option<Entry>> {
    let eligible: Vec<_> = p.entries.iter().filter(|entry| is_program(entry)).collect();
    let has_source = eligible.iter().any(|entry| entry.kind() == "pou");
    let mut selected = eligible.into_iter().filter(|entry| {
        if name.is_empty() {
            !has_source || entry.kind() == "pou"
        } else {
            entry.name == name
        }
    });
    match (selected.next(), selected.next()) {
        (Some(entry), None) => Ok(Some(entry.clone())),
        _ if name.is_empty() => Ok(None),
        _ => Err(format!("程序块 {name} 缺失或不唯一")),
    }
}

fn program_payload(p: &mut Project, entry: &Entry) -> Result<Vec<u8>> {
    if !p.permissions()?.contains(&entry.id) {
        return Err("程序的读取权限受限或未确认".into());
    }
    p.payload(entry)
}

fn read_st(args: &Value, project: Project) -> Result<Value> {
    let hash = project.fingerprint.clone();
    match st::read_open(args, project) {
        Ok(mut value) => {
            value["sourceSha256"] = json!(hash);
            Ok(value)
        }
        Err(error) if error == "stale_cursor" => Ok(json!({
            "ok":false,"code":"stale_cursor","error":"工程内容或查询条件已变化，请从第一页重新读取。"
        })),
        Err(error) => Err(error),
    }
}

pub fn read_file_program(args: &Value) -> Result<Value> {
    let started = std::time::Instant::now();
    let path = crate::required(args, "path")?;
    if !std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gxw"))
    {
        return Err("请选择已有的 .gxw 文件".into());
    }
    let mut p = Project::open(path)?;
    let name = crate::string(args, "program", "")?;
    let query =
        args.get("query").is_some() || args.get("cursor").is_some() || args.get("mode").is_some();
    let st_cpu = ST_CPUS.contains(&p.cpu.as_str());
    if query && st_cpu {
        return read_st(args, p);
    }
    let Some(entry) = file_program(&p, name)? else {
        if !query && p.cpu == "FX3U/FX3UC" {
            let permits = p.permissions()?;
            let sources: Vec<_> = p
                .entries
                .iter()
                .filter(|e| !e.scrap && e.kind() == "pou")
                .cloned()
                .collect();
            if !sources.is_empty()
                && sources.iter().all(|e| {
                    e.name.ends_with(".Program.pou")
                        && permits.contains(&e.id)
                        && p.payload(e).is_ok_and(|raw| sfc::is_source(&raw))
                })
            {
                let hash = p.fingerprint.clone();
                let mut report = sfc::read_open(p, started)?;
                report["sourceSha256"] = json!(hash);
                return Ok(report);
            }
        }
        let programs = program_capabilities(&mut p);
        return Ok(
            json!({"ok":!query,"path":path,"cpu":p.cpu,"sourceSha256":p.fingerprint,
            "requiresProgram":true,"programs":programs}),
        );
    };
    let raw = program_payload(&mut p, &entry)?;
    if entry.kind() == "pou" && st_cpu && st::decode(&raw).is_ok() {
        return read_st(args, p);
    }
    if query {
        return Err("搜索和游标仅适用于 ST 源码".into());
    }
    let mut body = decode(&p, &entry, &raw)?;
    if let Ok(comments) = crate::qcd::read(&mut p) {
        if !comments.is_empty() {
            body["deviceComments"] = json!(comments);
        }
    }
    if body["recommendedTool"] == "gx_sfc_read" {
        body["recommendedTool"] = json!("gx_project_read");
    }
    if let Some(il) = body["il"].as_str() {
        let (start, limit) = crate::page_settings(args)?;
        let total = il.lines().count();
        let page: Vec<_> = il.lines().skip(start).take(limit).collect();
        let rendered = page.join("\n");
        let next = (start.saturating_add(page.len()) < total).then_some(start + page.len());
        body["il"] = json!(rendered);
        body["totalLines"] = json!(total);
        body["nextStart"] = json!(next);
    }
    Ok(
        json!({"ok":true,"path":path,"program":entry.name,"cpu":p.cpu,
        "sourceSha256":p.fingerprint,"body":body}),
    )
}

pub struct LadderSource {
    pub literal_warnings: Value,
    pub block: String,
    pub sha256: String,
    pub snapshot: gx_author::workspace::ProgramSnapshot,
}

pub fn ladder_source(path: &str, block: &str) -> Result<LadderSource> {
    let mut p = Project::open(path)?;
    let entry = file_program(&p, block)?
        .ok_or("请用 program 选择一个完整程序块名称，例如 Block.Program.pou")?;
    let raw = program_payload(&mut p, &entry)?;
    let body = decode(&p, &entry, &raw)?;
    if body["decoded"] != true || body["coverage"] != 1.0 {
        return Err("需要完整解码的程序块".into());
    }
    let (instructions, chart) = if body["representation"] == "native-sfc-graph" {
        if body["topologyVerified"] != true {
            return Err("SFC 拓扑未核验".into());
        }
        let scan = body["scanBlock"] == true;
        let mut instructions = Vec::new();
        for step in body["steps"].as_array().ok_or("SFC 缺少步骤")? {
            if !scan {
                // An empty graphical action is not an IL convergence point.
                if instructions
                    .last()
                    .is_some_and(|i: &gx_author::Instruction| i.op == "STL")
                {
                    instructions.push(gx_author::Instruction::new("NOP", vec![]));
                }
                instructions.push(gx_author::Instruction::new(
                    "STL",
                    vec![step["state"].as_str().ok_or("缺少状态")?.to_owned()],
                ));
            }
            instructions.extend(gx_author::parse_il(
                step["il"].as_str().ok_or("动作未解码")?,
            )?);
        }
        if !scan {
            instructions.push(gx_author::Instruction::new("RET", vec![]));
        }
        instructions.push(gx_author::Instruction::new("END", vec![]));
        let chart = json!({"steps":body["steps"],"transitions":body["transitions"],"scanBlock":scan,
            "scope":"本块动作及其活动步。程序.il 用于分析，转移条件与跳转保存在此图形记录。","runnable":false});
        (instructions, Some(chart))
    } else {
        (
            gx_author::parse_il(body["il"].as_str().ok_or("请选择梯形图或 SFC 程序块")?)?,
            None,
        )
    };
    let comments = p.comments()["comments"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, label)| {
            label
                .as_str()
                .map(|label| (name.to_owned(), label.to_owned()))
        })
        .collect();
    Ok(LadderSource {
        literal_warnings: body["literalWarnings"].clone(),
        block: entry.name,
        sha256: p.fingerprint,
        snapshot: gx_author::workspace::ProgramSnapshot {
            cpu: p.cpu,
            instructions,
            comments,
            chart,
        },
    })
}
pub fn read(name: &str, args: &Value) -> Result<Value> {
    let path = crate::required(args, "path")?;
    let mut p = Project::open(path)?;
    let mut result = summary(&mut p);
    let perms = p.permissions()?;
    let mut structure_rows = vec![];
    let mut decoded = vec![];
    let mut count = 0;
    for e in p.entries.clone().into_iter().filter(is_program) {
        let data = if perms.contains(&e.id) {
            p.payload(&e)
        } else {
            Err("程序的读取权限受限或未确认".into())
        };
        let mut row = match &data {
            Ok(raw) => structure(&e.name, raw),
            Err(_) => json!({"name":e.name,"available":false}),
        };
        let mut body = match data.and_then(|raw| decode(&p, &e, &raw)) {
            Ok(v) => v,
            Err(error) => json!({"decoded":false,"error":error}),
        };
        if body["decoded"] == true {
            count += 1
        }
        if name == "gx_gxw_inventory" {
            if row["available"] == true {
                let keys = [
                    "decoded",
                    "coverage",
                    "il",
                    "stopReason",
                    "error",
                    "edgeFidelityContacts",
                    "representation",
                    "recommendedTool",
                    "topologyVerified",
                    "sourceReadback",
                    "diagnostics",
                ];
                let subset: Map<_, _> = keys
                    .into_iter()
                    .filter_map(|k| body.get(k).map(|v| (k.to_owned(), v.clone())))
                    .collect();
                row["decode"] = Value::Object(subset);
            }
        } else {
            body["id"] = json!(e.id);
            body["name"] = json!(e.name);
            decoded.push(body)
        }
        structure_rows.push(row);
    }
    result["programStructure"] = json!(structure_rows);
    if count != 0 || name == "gx_gxw_open" {
        result["programBodiesDecoded"] = json!(count)
    }
    if name == "gx_gxw_open" {
        result["deviceComments"] = p.comments()["comments"].clone();
        // A stale or empty MAIN.res must not mask a warning in the source POU (or vice versa).
        let literal_risk = decoded.iter().any(|v| {
            v["literalWarnings"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        });
        result["editable"] = json!(
            !literal_risk
                && decoded.iter().any(|v| v["decoded"] == true
                    && v["coverage"] == 1.0
                    && v["editable"] != false
                    && v["il"].is_string())
        );
        result["decodedPrograms"] = json!(decoded);
        if !crate::string(args, "import_into", "")?.is_empty() {
            if literal_risk {
                result["importError"] = json!("旧工程存在常量截断风险，请核对原始 IL 后重新建档");
            } else if let Err(e) = import_project(&mut p, &mut result, args, &perms) {
                result["importError"] = json!(e)
            }
        }
    }
    Ok(result)
}
fn import_project(
    p: &mut Project,
    result: &mut Value,
    args: &Value,
    permissions: &BTreeSet<String>,
) -> Result<()> {
    use gx_author::workspace;
    let name = crate::required(args, "import_into")?;
    let selected = crate::string(args, "program", "")?;
    let cpu_arg = crate::string(args, "cpu", "")?;
    let overwrite = args.get("overwrite").map_or(Ok(false), |v| {
        v.as_bool().ok_or("overwrite must be a boolean")
    })?;
    let candidates: Vec<_> = result["decodedPrograms"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| {
            v["decoded"] == true
                && v["coverage"] == 1.0
                && v["il"].is_string()
                && (selected.is_empty() || v["name"] == selected)
        })
        .collect();
    if candidates.len() != 1 {
        return Err(
            "请选择一个完整解码的程序块，传 program=文件清单中的完整名称；部分解码禁止写回".into(),
        );
    }
    let source = candidates[0]["il"].as_str().unwrap();
    let block = candidates[0]["name"].clone();
    let instructions = gx_author::parse_il(source)?;
    let home = std::env::var_os("GXWORKS2_MCP_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(|h| std::path::PathBuf::from(h).join(".gxworks2-mcp"))
        })
        .ok_or("工作区目录未配置")?;
    let ws = gx_author::Workspace::new(home);
    let _guard = ws.lock(name)?;
    let target = ws.project(name)?;
    let exists = target.is_dir();
    if exists && !overwrite {
        return Err(format!("project {name} already exists"));
    }
    let cpu = if !cpu_arg.is_empty() {
        cpu_arg.to_owned()
    } else if exists {
        workspace::read_program(&target)?.0
    } else {
        p.cpu.clone()
    };
    let (mut files, _, _) = workspace::staged_program(&target, name, &cpu, &p.name, &instructions)?;
    let comments = result["deviceComments"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
        .collect();
    if let Some(csv) = workspace::staged_comments(&target, &comments)? {
        files.push(("devices.csv".into(), csv));
    }
    for e in p.entries.clone().into_iter().filter(is_program) {
        if !permissions.contains(&e.id) {
            return Err("部分程序的读取权限受限，禁止导出原始流".into());
        }
        if e.id.is_empty() || !e.id.bytes().all(|b| b.is_ascii_digit()) {
            return Err("工程对象 ID 无效".into());
        }
        let safe: String = e
            .name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || ".()-".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        files.push((format!("program_{}_{}.raw.bin", e.id, safe), p.payload(&e)?));
    }
    let mut manifest = result.clone();
    manifest["storeProject"] = json!(name);
    manifest["selectedProgram"] = block;
    let mut bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    files.push(("gxw_manifest.json".into(), bytes));
    workspace::install(&target, &files, !exists, false)?;
    *result = manifest;
    Ok(())
}
