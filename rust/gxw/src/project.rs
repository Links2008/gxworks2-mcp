use crate::Result;
use cfb::CompoundFile;
use roxmltree::Document;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Read},
    path::Path,
};

type Compound = CompoundFile<Cursor<Vec<u8>>>;
pub type Row = BTreeMap<String, String>;
pub const ST_CPUS: &[&str] = &["Q03UDV", "Q06UDV"];

pub fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn stream(compound: &mut Compound, name: &str) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    compound
        .open_stream(name)
        .map_err(|e| format!("{name}: {e}"))?
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    Ok(data)
}

pub fn rows(compound: &mut Compound, name: &str, container: &str) -> Result<Vec<Row>> {
    let bytes = stream(compound, name)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| e.to_string())?
        .trim_start_matches('\u{feff}');
    let doc = Document::parse(text).map_err(|e| format!("{name}: {e}"))?;
    let mut result = Vec::new();
    for section in doc
        .root_element()
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == container)
    {
        for row in section.children().filter(|n| n.is_element()) {
            result.push(
                row.children()
                    .filter(|n| n.is_element())
                    .map(|f| {
                        (
                            f.tag_name().name().to_owned(),
                            f.text().unwrap_or("").to_owned(),
                        )
                    })
                    .collect(),
            );
        }
    }
    Ok(result)
}
fn val<'a>(row: &'a Row, key: &str) -> &'a str {
    row.get(key).map(String::as_str).unwrap_or("")
}
#[derive(Clone)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub scrap: bool,
}
impl Entry {
    pub fn kind(&self) -> &str {
        match self.name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("") {
            "res" => "program",
            "pou" => "pou",
            "tsk" => "task",
            "qcd" => "device-comment",
            "qdv" => "device-memory",
            "col" => "collection",
            "prj" => "project",
            "lif" => "library",
            "dat" => "table",
            "gh" => "global",
            "lh" => "labels",
            "wpa" | "lup" => "parameter",
            "sld" => "system-label",
            "stg" => "compiler",
            "pji" => "project-index",
            "wbt" => "startup",
            "" => "other",
            other => other,
        }
    }
}
pub struct Project {
    pub outer: Compound,
    pub inner: Compound,
    pub entries: Vec<Entry>,
    pub cpu: String,
    pub encoding: String,
    pub name: String,
    pub created: String,
    pub path: String,
    pub fingerprint: String,
}
impl Project {
    pub fn open(path: &str) -> Result<Self> {
        let bytes = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        Self::from_bytes(path, bytes)
    }

    pub fn from_bytes(path: &str, bytes: Vec<u8>) -> Result<Self> {
        let fingerprint = sha(&bytes);
        let mut outer =
            CompoundFile::open(Cursor::new(bytes)).map_err(|e| format!("GXW container: {e}"))?;
        let meta = rows(&mut outer, "projectlist.xml", "DSPROJECT")?;
        let name = meta
            .iter()
            .rev()
            .find_map(|r| r.get("szName"))
            .cloned()
            .unwrap_or_default();
        let created = meta
            .iter()
            .rev()
            .find_map(|r| r.get("dtCreateDate"))
            .cloned()
            .unwrap_or_default();
        let mut inner = CompoundFile::open(Cursor::new(stream(&mut outer, "_hdb")?))
            .map_err(|e| format!("GXW _hdb: {e}"))?;
        let entries: Vec<_> = rows(&mut outer, "projectdatalist.xml", "DSPROJECTDATA")?
            .iter()
            .map(|r| Entry {
                id: val(r, "iID").into(),
                name: val(r, "szName").into(),
                folder: val(r, "ucFolderType").into(),
                scrap: val(r, "bScrapFlag").eq_ignore_ascii_case("true"),
            })
            .collect();
        let mut cpu = String::new();
        let mut encoding = String::new();
        if let Some(prj) = entries
            .iter()
            .find(|e| e.name.ends_with(".prj") && inner.is_stream(&e.id))
        {
            let raw = stream(&mut inner, &prj.id)?;
            let mut cur = 0;
            text_field(&raw, &mut cur, Some(8192))?;
            cpu = text_field(&raw, &mut cur, Some(8192))?;
            text_field(&raw, &mut cur, Some(8192))?;
            encoding = match word(&raw, cur + 42)? {
                932 => "cp932",
                936 => "gb18030",
                949 => "cp949",
                950 => "big5",
                1252 => "cp1252",
                _ => "",
            }
            .to_owned();
        }
        Ok(Self {
            outer,
            inner,
            entries,
            cpu,
            encoding,
            name,
            created,
            path: path.to_owned(),
            fingerprint,
        })
    }
    pub fn payload(&mut self, entry: &Entry) -> Result<Vec<u8>> {
        stream(&mut self.inner, &entry.id)
    }
    pub fn permissions(&mut self) -> Result<BTreeSet<String>> {
        if self
            .entries
            .iter()
            .any(|e| !e.scrap && e.kind().eq_ignore_ascii_case("password"))
        {
            return Err("工程包含程序保护记录，请在 GX Works2 中检查访问状态".into());
        }
        let projects = rows(&mut self.outer, "projectlist.xml", "DSPROJECT")?;
        let active: Vec<_> = projects
            .iter()
            .filter(|r| !val(r, "iID").is_empty())
            .collect();
        if active.len() != 1 || val(active[0], "bUserManage") != "false" {
            return Err("原工程启用了用户管理或保护状态未确认".into());
        }
        let mut permits = BTreeMap::new();
        for r in rows(
            &mut self.outer,
            "dataprotection.xml",
            "DSPROJECTDATAPROTECTION",
        )? {
            let id = val(&r, "iProjectdataID");
            if !id.is_empty() && val(&r, "bScrapFlag") != "true" {
                let allowed = val(&r, "bScrapFlag") == "false"
                    && ["bDataView", "bListViewPermission", "bReadPermission"]
                        .iter()
                        .all(|k| val(&r, k) == "true");
                *permits.entry(id.to_owned()).or_insert(true) &= allowed;
            }
        }
        Ok(permits
            .into_iter()
            .filter_map(|(id, yes)| yes.then_some(id))
            .collect())
    }
    pub fn st_open(path: &str) -> Result<Self> {
        if !Path::new(path)
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("gxw"))
        {
            return Err("请选择已有的 .gxw 文件".into());
        }
        let p = Self::open(path)?;
        if !ST_CPUS.contains(&p.cpu.as_str()) {
            return Err("ST 源码读取目前核验 Q03UDV 和 Q06UDV 的结构化工程".into());
        }
        Ok(p)
    }
    pub fn comments(&mut self) -> Value {
        let mut comments = BTreeMap::new();
        for row in rows(&mut self.outer, "label.xml", "DSLABEL").unwrap_or_default() {
            let device = ["szDevice", "szAddress"]
                .iter()
                .map(|k| val(&row, k))
                .find(|s| !s.is_empty());
            let label = ["szComment", "szLabel"]
                .iter()
                .map(|k| val(&row, k))
                .find(|s| !s.is_empty());
            if let (Some(d), Some(l)) = (device, label) {
                comments.insert(d.trim().to_uppercase(), l.trim().to_owned());
            }
        }
        let native = crate::qcd::read(self).unwrap_or_default();
        let native_count = native.len();
        comments.extend(native);
        let qcd = self
            .entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case("COMMENT.qcd"));
        let bytes = qcd
            .and_then(|e| self.inner.entry(&e.id).ok())
            .map(|e| e.len());
        json!({"project":self.name,"comments":comments,"count":comments.len(),"qcdAvailable":qcd.is_some(),
        "qcdBytes":bytes,"note":if native_count>0 {"FX3U COMMENT.qcd and label-table comments"} else {"label-table comments only; Jet-backed COMMENT.qcd pending the REA task"}})
    }
}
pub fn word(raw: &[u8], pos: usize) -> Result<usize> {
    Ok(u32::from_le_bytes(
        raw.get(pos..)
            .and_then(|s| s.get(..4))
            .ok_or("数据截断")?
            .try_into()
            .unwrap(),
    ) as usize)
}
pub fn utf16(raw: &[u8]) -> Result<String> {
    if raw.len() % 2 != 0 || raw.len() < 2 || !raw.ends_with(&[0, 0]) {
        return Err("UTF-16LE 文本边界无效".into());
    }
    let words: Vec<_> = raw[..raw.len() - 2]
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    if words.contains(&0) {
        return Err("文本包含无效终止符".into());
    }
    String::from_utf16(&words).map_err(|_| "UTF-16LE 编码无效".into())
}
pub fn text_field(raw: &[u8], pos: &mut usize, max: Option<usize>) -> Result<String> {
    let n = word(raw, *pos)?;
    if n == 0 || max.is_some_and(|m| n > m) {
        return Err("文本长度无效".into());
    }
    let start = pos.checked_add(4).ok_or("文本越界")?;
    let end = n
        .checked_mul(2)
        .and_then(|s| start.checked_add(s))
        .ok_or("文本越界")?;
    let text = utf16(raw.get(start..end).ok_or("文本截断")?)?;
    *pos = end;
    Ok(text)
}
