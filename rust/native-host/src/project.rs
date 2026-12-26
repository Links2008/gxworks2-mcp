use crate::{token, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use cfb::CompoundFile;
use gx_author::Instruction;
use gxw_reader::{
    project::{Entry, Project},
    tokens,
};
use md5::{Digest, Md5};
use regex::bytes::{Captures, Regex};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    sync::LazyLock,
};

type Compound = CompoundFile<Cursor<Vec<u8>>>;
pub fn stream(c: &mut Compound, name: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    c.open_stream(name)
        .map_err(|e| e.to_string())?
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}
pub(crate) fn streams(c: &mut Compound) -> Result<BTreeMap<String, Vec<u8>>> {
    let paths: Vec<_> = c
        .walk()
        .filter(|e| e.is_stream())
        .map(|e| e.path().to_owned())
        .collect();
    let mut out = BTreeMap::new();
    for path in paths {
        let key = path.to_string_lossy().replace('\\', "/");
        let name = key.trim_start_matches('/');
        out.insert(name.to_string(), stream(c, name)?);
    }
    Ok(out)
}

pub(crate) fn editable(p: &mut Project) -> Result<BTreeSet<String>> {
    let readable = p.permissions()?;
    let mut rights = BTreeMap::new();
    for row in gxw_reader::project::rows(
        &mut p.outer,
        "dataprotection.xml",
        "DSPROJECTDATAPROTECTION",
    )? {
        let Some(id) = row.get("iProjectdataID") else {
            continue;
        };
        if row.get("bScrapFlag").map(String::as_str) == Some("true") {
            continue;
        }
        let allowed = readable.contains(id)
            && ["bDataEdit", "bDataSave", "bWritePermission"]
                .iter()
                .all(|flag| row.get(*flag).map(String::as_str) == Some("true"));
        *rights.entry(id.clone()).or_insert(true) &= allowed;
    }
    Ok(rights
        .into_iter()
        .filter_map(|(id, yes)| yes.then_some(id))
        .collect())
}
pub(crate) fn replace(c: &mut Compound, name: &str, bytes: &[u8]) -> Result<()> {
    let mut s = c.open_stream(name).map_err(|e| e.to_string())?;
    s.set_len(0).map_err(|e| e.to_string())?;
    s.write_all(bytes)
        .and_then(|_| s.flush())
        .map_err(|e| e.to_string())
}
pub(crate) fn history(raw: &[u8], id: &str, old: &[u8], new: &[u8]) -> Result<Vec<u8>> {
    static ROW: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)<D_History\b[^>]*>.*?</D_History>").unwrap());
    static ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<iProjectdataID>(\d+)</iProjectdataID>").unwrap());
    static SIZE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<iFileSize>\d+</iFileSize>").unwrap());
    let mut matched = 0;
    let old_md5 = format!("<szMD5val>{}</szMD5val>", STANDARD.encode(Md5::digest(old)));
    let new_md5 = format!("<szMD5val>{}</szMD5val>", STANDARD.encode(Md5::digest(new)));
    let out = ROW.replace_all(raw, |r: &Captures| {
        let item = r.get(0).unwrap().as_bytes();
        if !ID.captures(item).is_some_and(|m| &m[1] == id.as_bytes()) {
            return item.to_vec();
        }
        matched += 1;
        if SIZE.find_iter(item).count() != 1 {
            matched += 2;
            return item.to_vec();
        }
        let record = SIZE.replace(
            item,
            format!("<iFileSize>{}</iFileSize>", new.len()).as_bytes(),
        );
        // Replace only the checksum of the exact previous stream.
        let mut out = Vec::new();
        let mut remaining = record.as_ref();
        while let Some(index) = remaining
            .windows(old_md5.len())
            .position(|w| w == old_md5.as_bytes())
        {
            out.extend_from_slice(&remaining[..index]);
            out.extend_from_slice(new_md5.as_bytes());
            remaining = &remaining[index + old_md5.len()..];
        }
        out.extend_from_slice(remaining);
        out
    });
    if matched != 1 {
        return Err("目标历史行或文件长度记录不唯一".into());
    }
    Ok(out.into_owned())
}
fn open(path: &Path) -> Result<Project> {
    Project::open(path.to_str().ok_or("工程路径编码无效")?)
}
pub fn normalized(il: &str) -> Result<Vec<String>> {
    Ok(gx_author::parse_il(il)?
        .into_iter()
        .map(|i| i.body())
        .collect())
}
fn verified(decoded: serde_json::Value) -> Result<Vec<String>> {
    if !decoded["literalWarnings"].is_null() {
        return Err("检测到字常量与有效位宽不符，拒绝原生读回".into());
    }
    if decoded["decoded"] != true || decoded["coverage"].as_f64() != Some(1.0) {
        return Err(format!("未能完整解码原生程序: {}", decoded["stopReason"]));
    }
    normalized(decoded["il"].as_str().ok_or("缺少指令读回")?)
}
struct LadderSource {
    entry: Entry,
    body: Vec<u8>,
    history: Vec<u8>,
}

fn prepare_ladder(
    p: &mut Project,
    program: &[Instruction],
    cpu: &str,
    block: &str,
) -> Result<LadderSource> {
    if gx_author::native_ladder_group(cpu) != Some(p.cpu.as_str()) {
        return Err(format!("模板型号 {} 与请求 {} 不匹配", p.cpu, cpu));
    }
    if p.cpu != "FX3U/FX3UC" {
        single_main(p)?;
    }
    if p.entries.iter().any(|v| v.kind() == "password" && !v.scrap) {
        return Err("需要未受保护的源码模板".into());
    }
    let options: Vec<_> = p
        .entries
        .iter()
        .filter(|e| {
            !e.scrap && e.name.ends_with(".Program.pou") && (block.is_empty() || e.name == block)
        })
        .cloned()
        .collect();
    if options.len() != 1 {
        return Err("请指定唯一的 .Program.pou 程序块".into());
    }
    let selected = options.into_iter().next().unwrap();
    if !editable(p)?.contains(&selected.id) {
        return Err("原生源码访问权限未确认".into());
    }
    let old = p.payload(&selected)?;
    let frame = tokens::simple_frame(&old)?;
    let offset = frame.start - 25;
    let mut new = old[..frame.start].to_vec();
    new.extend(token::encode_ladder(program, &p.encoding, &p.cpu)?);
    new.extend_from_slice(&old[old.len() - 24..]);
    let len = u32::try_from(new.len() - offset - 29)
        .map_err(|_| "源码过大")?
        .to_le_bytes();
    new[offset + 1..offset + 5].copy_from_slice(&len);
    new[offset + 5..offset + 9].copy_from_slice(&len);
    new[offset - 4..offset].fill(0);
    let decoded = tokens::pou(&new, cpu, &p.encoding);
    if decoded["decoded"] != true || decoded["coverage"] != 1.0 {
        return Err("无法完整读回准备写入的梯形图指令".into());
    }
    let readback = gx_author::parse_il(decoded["il"].as_str().ok_or("缺少指令读回")?)?;
    if readback
        .iter()
        .map(token::semantic_body)
        .ne(program.iter().map(token::semantic_body))
    {
        return Err("二进制源码与输入指令不一致".into());
    }
    if let Some(index) = readback
        .iter()
        .zip(program)
        .position(|(actual, expected)| actual.note != expected.note)
    {
        return Err(format!(
            "第 {} 条指令的注释未能读回，请将回路说明附在 OUT、SET 或 RST 等已支持的输出指令行",
            index + 1
        ));
    }
    let changed_history = history(
        &stream(&mut p.outer, "history.xml")?,
        &selected.id,
        &old,
        &new,
    )?;
    Ok(LadderSource {
        entry: selected,
        body: new,
        history: changed_history,
    })
}

pub(crate) fn with_comments(template: Vec<u8>, comments: &serde_json::Value) -> Result<Vec<u8>> {
    rewrite_comments(template, comments, false)
}
pub(crate) fn rewrite_comments(
    template: Vec<u8>,
    comments: &serde_json::Value,
    append: bool,
) -> Result<Vec<u8>> {
    if comments.is_null() {
        return Ok(template);
    }
    let mut p = Project::from_bytes("template.gxw", template)?;
    single_main(&p)?;
    if p.cpu != "FX3U/FX3UC" {
        return Err("软元件注释需要 FX3U/FX3UC".into());
    }
    let mut entries = p
        .entries
        .iter()
        .filter(|e| !e.scrap && e.name.eq_ignore_ascii_case("COMMENT.qcd"));
    let entry = entries.next().ok_or("缺少 COMMENT.qcd")?.clone();
    if entries.next().is_some() || !editable(&mut p)?.contains(&entry.id) {
        return Err("注释表不唯一或写入权限未确认".into());
    }
    let old = p.payload(&entry)?;
    let new = if append {
        gxw_reader::qcd::append_verified(&old, comments)?
    } else {
        gxw_reader::qcd::populate(&old, comments)?
    };
    let log = history(&stream(&mut p.outer, "history.xml")?, &entry.id, &old, &new)?;
    let mut inside = streams(&mut p.inner)?;
    let mut outside = streams(&mut p.outer)?;
    inside.insert(entry.id.clone(), new.clone());
    replace(&mut p.inner, &entry.id, &new)?;
    let inner = p.inner.into_inner().into_inner();
    replace(&mut p.outer, "_hdb", &inner)?;
    replace(&mut p.outer, "history.xml", &log)?;
    outside.insert("_hdb".into(), inner);
    outside.insert("history.xml".into(), log);
    let data = p.outer.into_inner().into_inner();
    let mut checked = Project::from_bytes("template.gxw", data.clone())?;
    if streams(&mut checked.inner)? != inside
        || streams(&mut checked.outer)? != outside
        || gxw_reader::qcd::read(&mut checked)? != gxw_reader::qcd::decode(&new)?
    {
        return Err("注释写入后其他数据流变化或读回不一致".into());
    }
    Ok(data)
}

pub(crate) fn ladder_preflight(
    path: &str,
    raw: Vec<u8>,
    program: &[Instruction],
    cpu: &str,
) -> Result<()> {
    let mut project = Project::from_bytes(path, raw)?;
    single_main(&project)?;
    prepare_ladder(&mut project, program, cpu, "MAIN.Program.pou")?;
    Ok(())
}

pub fn candidate(
    template: &Path,
    candidate: &Path,
    program: &[Instruction],
    cpu: &str,
    block: &str,
) -> Result<String> {
    let mut p = open(template)?;
    let LadderSource {
        entry: selected,
        body: new,
        history: changed_history,
    } = prepare_ladder(&mut p, program, cpu, block)?;
    let mut before_inner = streams(&mut p.inner)?;
    let mut before_outer = streams(&mut p.outer)?;
    replace(&mut p.inner, &selected.id, &new)?;
    let inner = p.inner.into_inner().into_inner();
    replace(&mut p.outer, "_hdb", &inner)?;
    replace(&mut p.outer, "history.xml", &changed_history)?;
    fs::write(candidate, p.outer.into_inner().into_inner()).map_err(|e| e.to_string())?;
    before_inner.insert(selected.id.clone(), new);
    before_outer.insert("_hdb".into(), inner);
    before_outer.insert("history.xml".into(), changed_history);
    verify_streams(candidate, &before_inner, &before_outer)?;
    Ok(selected.name.clone())
}

fn verify_streams(
    candidate: &Path,
    inner: &BTreeMap<String, Vec<u8>>,
    outer: &BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    let mut reread = open(candidate)?;
    if &streams(&mut reread.inner)? != inner || &streams(&mut reread.outer)? != outer {
        return Err("封装读回包含非目标内容变化".into());
    }
    Ok(())
}
fn single_main(p: &Project) -> Result<()> {
    let mut names: Vec<_> = p
        .entries
        .iter()
        .filter(|e| !e.scrap && matches!(e.kind(), "program" | "pou"))
        .map(|e| e.name.as_str())
        .collect();
    names.sort();
    if gx_author::native_ladder_group(&p.cpu) != Some(p.cpu.as_str())
        || names != ["MAIN.Program.pou", "MAIN.res"]
    {
        return Err("需要受支持的单 MAIN 梯形图工程".into());
    }
    Ok(())
}

pub(crate) fn reviewable_ladder(project: &mut Project) -> Result<String> {
    single_main(project)?;
    let rights = editable(project)?;
    let mut main = project
        .entries
        .iter()
        .filter(|e| !e.scrap && matches!(e.name.as_str(), "MAIN.Program.pou" | "MAIN.res"));
    if !main.all(|e| rights.contains(&e.id) && project.inner.is_stream(&e.id)) {
        return Err("MAIN 源码或编译结果的访问权限受限，或数据流缺失".into());
    }
    let entry = project
        .entries
        .iter()
        .find(|e| !e.scrap && e.name == "MAIN.Program.pou")
        .cloned()
        .ok_or("缺少 MAIN 源码")?;
    if project
        .entries
        .iter()
        .any(|e| !e.scrap && e.name == "MAIN.res" && e.id == entry.id)
    {
        return Err("MAIN 源码与编译结果指向同一数据流".into());
    }
    let raw = project.payload(&entry)?;
    let decoded = tokens::pou(&raw, &project.cpu, &project.encoding);
    if !decoded["literalWarnings"].is_null() {
        return Err("旧工程存在常量截断风险，请按原始 IL 重新生成并在 GX Works2 复核".into());
    }
    if decoded["framing"] != "simple-token-frame"
        || decoded["decoded"] != true
        || decoded["coverage"] != 1.0
    {
        return Err("MAIN 源码未完整识别为已验证的简单梯形图".into());
    }
    let il = decoded["il"].as_str().ok_or("缺少 MAIN 指令正文")?;
    let program = gx_author::parse_il(il)?;
    if token::encode_ladder(&program, &project.encoding, &project.cpu)?
        != raw[tokens::simple_frame(&raw)?]
    {
        return Err("MAIN 源码超出梯形图的无损编码范围".into());
    }
    history(
        &stream(&mut project.outer, "history.xml")?,
        &entry.id,
        &raw,
        &raw,
    )?;
    Ok(il.into())
}

pub fn verify_single(path: &Path) -> Result<String> {
    let project = open(path)?;
    single_main(&project)?;
    Ok(project.encoding)
}
pub(crate) fn verify_editor_access(path: &Path) -> Result<()> {
    let mut p = open(path)?;
    if !stream(&mut p.outer, "Project.gd2")?.is_empty() {
        return Err("隔离编辑器需要 Project.gd2 为空的可编辑副本".into());
    }
    let permits = editable(&mut p)?;
    if p.entries
        .iter()
        .any(|e| !e.scrap && matches!(e.kind(), "program" | "pou") && !permits.contains(&e.id))
    {
        return Err("工程源码或编译资源的编辑权限受限".into());
    }
    Ok(())
}
#[cfg(test)]
pub fn verify_saved(candidate: &Path, saved: &Path) -> Result<(Vec<u8>, Vec<String>)> {
    verify_saved_mode(candidate, saved, false)
}
#[test]
fn project_timestamp_follows_variable_fields() {
    for name in ["", "装配工位 A"] {
        let mut b = Vec::new();
        for field in [name, "FX3U/FX3UC", "说明"] {
            b.extend(((field.encode_utf16().count() + 1) as u32).to_le_bytes());
            for c in field.encode_utf16().chain(Some(0)) {
                b.extend(c.to_le_bytes());
            }
        }
        let pos = b.len() + 22;
        b.extend([0; 60]);
        let mut after = b.clone();
        after[pos + 15] = 1;
        assert!(editor_metadata("工程.prj", &b, &after));
        after[pos + 16] = 1;
        assert!(!editor_metadata("工程.prj", &b, &after));
    }
}
pub(crate) fn editor_metadata(name: &str, old: &[u8], new: &[u8]) -> bool {
    match name {
        "Gppw2.gpj" | "CallTree.dat" => true,
        "UserLibrary.col" | "UserLibraryCollection.col" => {
            old.len() == 62
                && new.len() == 62
                && old[..20] == new[..20]
                && old[21..] == new[21..]
                && matches!((old[20], new[20]), (1, 2) | (2, 1))
        }
        _ if name.ends_with(".prj") => {
            let mut pos = 0;
            for _ in 0..3 {
                if gxw_reader::project::text_field(old, &mut pos, Some(8192)).is_err() {
                    return false;
                }
            }
            // Three counted strings, 22 fixed bytes, then a 16-byte SYSTEMTIME.
            let start = pos + 22;
            old.len() >= start + 16
                && new.len() == old.len()
                && old[..start] == new[..start]
                && old[start + 16..] == new[start + 16..]
        }
        _ => false,
    }
}
pub fn verify_saved_mode(
    candidate: &Path,
    saved: &Path,
    editor: bool,
) -> Result<(Vec<u8>, Vec<String>)> {
    let mut a = open(candidate)?;
    let mut b = open(saved)?;
    single_main(&a)?;
    single_main(&b)?;
    if a.cpu != b.cpu {
        return Err("保存后 CPU 型号发生变化".into());
    }
    let ids = |p: &Project| -> BTreeMap<String, String> {
        p.entries
            .iter()
            .filter(|e| p.inner.is_stream(&e.id))
            .map(|e| (e.id.clone(), e.name.clone()))
            .collect()
    };
    let am = ids(&a);
    let bm = ids(&b);
    if am.keys().ne(bm.keys()) {
        return Err("原生保存更改了工程对象清单".into());
    }
    for (k, name) in &am {
        if &bm[k] != name
            && bm[k]
                != match name.as_str() {
                    "UserLibraryCollection.col" if editor => "UserLibrary.col",
                    "MELSEC.lif" if editor => "MELSECFunction.lif",
                    "IEC.lif" if editor => "IECFunction.lif",
                    "UserLibrary.col" => "UserLibraryCollection.col",
                    "MELSECFunction.lif" => "MELSEC.lif",
                    "IECFunction.lif" => "IEC.lif",
                    _ => name,
                }
        {
            return Err("原生保存改变了对象与数据流的对应关系".into());
        }
    }
    let old = streams(&mut a.inner)?;
    let new = streams(&mut b.inner)?;
    if old.keys().ne(new.keys()) {
        return Err("原生保存改变了数据流清单".into());
    }
    let mut changed = BTreeSet::new();
    for (k, bytes) in &old {
        if bytes != &new[k] {
            let name = am.get(k).unwrap_or(k);
            if editor && name == "MAIN.Program.pou" {
                let offset = tokens::payload_offset(bytes)?;
                let mut expected = bytes.clone();
                expected[offset - 4..offset].copy_from_slice(&1u32.to_le_bytes());
                if expected == new[k] {
                    changed.insert(name.clone());
                    continue;
                }
            }
            if !(editor && editor_metadata(name, bytes, &new[k]))
                && !matches!(
                    name.as_str(),
                    "MAIN.res"
                        | "Param.lup"
                        | "SystemLabel.sld"
                        | "DeviceAssignment.dat"
                        | "ProgramAnalysis.dat"
                        | "DebugInformation.dat"
                        | "ESCompiler.stg"
                )
            {
                return Err(format!("未知数据流改变：{name}"));
            }
            changed.insert(name.clone());
        }
    }
    let source = bm
        .iter()
        .find(|(_, v)| v.as_str() == "MAIN.Program.pou")
        .ok_or("缺少 MAIN 源")?
        .0;
    let binary = bm
        .iter()
        .find(|(_, v)| v.as_str() == "MAIN.res")
        .ok_or("缺少 MAIN.res")?
        .0;
    let src = tokens::pou(&new[source], &b.cpu, &b.encoding);
    if src["framing"] != "simple-token-frame"
        || verified(src)? != verified(tokens::main_res(&new[binary], &b.cpu, &b.encoding))?
    {
        return Err("保存后的 MAIN.res 与源码不一致".into());
    }
    Ok((stream(&mut b.outer, "_hdb")?, changed.into_iter().collect()))
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;
