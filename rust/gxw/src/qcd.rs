//! FX3U device comments. New projects use populate. Existing ordinary tables
//! may be extended only after a byte-identical round trip of all existing rows.
use crate::{
    project::{text_field, word, Project},
    Result,
};
use serde_json::Value;
use std::collections::BTreeMap;

const TYPES: &[(char, u16, u32)] = &[
    ('M', 0x90, 8512),
    ('S', 0x98, 4096),
    ('X', 0x9c, 256),
    ('Y', 0x9d, 256),
    ('D', 0xa8, 8512),
    ('T', 0xc2, 512),
    ('C', 0xc5, 256),
    ('Z', 0xcc, 8),
    ('V', 0xcd, 8),
    ('R', 0xaf, 32768),
];

fn key(name: &str) -> Result<(u16, u32)> {
    let name = name.trim().to_ascii_uppercase();
    let (prefix, digits) = name.split_at_checked(1).ok_or("软元件地址为空")?;
    let &(family, code, limit) = TYPES
        .iter()
        .find(|(c, _, _)| prefix.starts_with(*c))
        .ok_or_else(|| format!("不支持该注释地址 {name}"))?;
    let radix = if matches!(family, 'X' | 'Y') { 8 } else { 10 };
    let index = u32::from_str_radix(digits, radix)
        .ok()
        .filter(|&n| {
            digits.bytes().all(|b| b.is_ascii_digit())
                && n < limit
                && !(family == 'M' && (7680..8000).contains(&n))
        })
        .ok_or_else(|| format!("软元件注释地址无效 {name}"))?;
    Ok((code, index))
}
fn address(code: u16, n: u32) -> Option<String> {
    let &(prefix, _, _) = TYPES.iter().find(|(_, tag, _)| *tag == code)?;
    Some(if matches!(prefix, 'X' | 'Y') {
        format!("{prefix}{n:o}")
    } else {
        format!("{prefix}{n}")
    })
}

fn header(data: &[u8]) -> Result<usize> {
    if data.len() < 60
        || data[0..4] != [26, 0, 8, 1]
        || data[54..58] != [0, 0, 32, 10]
        || word(data, 50)? != data.len() - 50
    {
        return Err("只支持已核验的普通 FX 软元件注释表".into());
    }
    Ok(u16::from_le_bytes([data[58], data[59]]) as usize)
}
pub fn decode(data: &[u8]) -> Result<BTreeMap<String, String>> {
    let count = header(data)?;
    let mut pos = 60 + count * 10;
    let directory = data.get(60..pos).ok_or("注释目录截断")?;
    let mut rows = BTreeMap::new();
    for record in directory.chunks_exact(10) {
        let code = u16::from_le_bytes([record[0], record[1]]);
        let start = word(record, 2)?;
        let length = word(record, 6)?;
        if length == 0 || length > (data.len() - pos) / 10 {
            return Err("注释地址范围无效".into());
        }
        for delta in 0..length {
            let n = start
                .checked_add(delta)
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("软元件编号越界")?;
            pos += 4;
            let text = text_field(data, &mut pos, Some(1024))?;
            if let Some(name) = address(code, n) {
                if rows.insert(name, text).is_some() {
                    return Err("注释地址重叠".into());
                }
            }
        }
    }
    if pos != data.len() {
        return Err("未识别的注释扩展区".into());
    }
    rows.retain(|_, v| !v.is_empty());
    Ok(rows)
}
pub fn populate(empty: &[u8], values: &Value) -> Result<Vec<u8>> {
    if header(empty)? != 0 || empty.len() != 60 {
        return Err("模板已有注释或扩展区，拒绝覆盖".into());
    }
    let input = values
        .as_object()
        .filter(|v| (1..=4096).contains(&v.len()))
        .ok_or("device_comments 需要 1 至 4096 条地址注释")?;
    let mut rows = BTreeMap::new();
    for (name, text) in input {
        let text = text
            .as_str()
            .filter(|s| {
                !s.trim().is_empty()
                    && !s.chars().any(char::is_control)
                    && s.chars().map(|ch|if ch.is_ascii(){1}else{2}).sum::<usize>()<=32 && s.chars().all(|ch|ch.len_utf16()==1)
            })
            .ok_or_else(|| format!("{name} 的注释须为单行非空文本，GX Works2 最多显示 32 个半角或 16 个全角字符，混排按宽度相加"))?;
        if rows.insert(key(name)?, text).is_some() {
            return Err(format!("注释地址重复 {name}"));
        }
    }
    let mut groups: Vec<(u16, u32, u32)> = vec![];
    for &(code, n) in rows.keys() {
        match groups.last_mut() {
            Some((ty, start, len)) if *ty == code && *start + *len == n => *len += 1,
            _ => groups.push((code, n, 1)),
        }
    }
    let mut out = empty[..58].to_vec();
    out.extend((groups.len() as u16).to_le_bytes());
    for (code, first, amount) in groups {
        out.extend(code.to_le_bytes());
        out.extend(first.to_le_bytes());
        out.extend(amount.to_le_bytes());
    }
    for text in rows.values() {
        out.extend([0; 4]);
        out.extend(((text.encode_utf16().count() + 1) as u32).to_le_bytes());
        for unit in text.encode_utf16().chain(Some(0)) {
            out.extend(unit.to_le_bytes());
        }
    }
    let size = (out.len() - 50) as u32;
    out[50..54].copy_from_slice(&size.to_le_bytes());
    let verify = decode(&out)?;
    if verify.len() != rows.len()
        || rows.iter().any(|(&(code, n), v)| {
            verify.get(&address(code, n).unwrap()).map(String::as_str) != Some(*v)
        })
    {
        return Err("软元件注释往返不一致".into());
    }
    Ok(out)
}
pub fn append_verified(original: &[u8], additions: &Value) -> Result<Vec<u8>> {
    let mut rows = decode(original)?;
    let mut empty = original[..60].to_vec();
    empty[50..54].copy_from_slice(&10u32.to_le_bytes());
    empty[58..60].fill(0);
    let prior = if rows.is_empty() {
        empty.clone()
    } else {
        populate(&empty, &serde_json::json!(rows))?
    };
    if prior != original {
        return Err("原表含扩展、特殊分组或非标准数据，无法无损重建，已拒绝写回".into());
    }
    for (raw, label) in additions.as_object().ok_or("缺少注释表")? {
        let (code, n) = key(raw)?;
        let addr = address(code, n).ok_or("无效地址")?;
        if addr.starts_with(['Z', 'V']) || rows.contains_key(&addr) {
            return Err(format!("{addr} 不可写或已有注释"));
        }
        rows.insert(addr, label.as_str().ok_or("注释必须是文本")?.to_string());
    }
    populate(&empty, &serde_json::json!(rows))
}
pub fn read(p: &mut Project) -> Result<BTreeMap<String, String>> {
    if p.cpu != "FX3U/FX3UC" {
        return Err("仅支持 FX3U/FX3UC".into());
    }
    let mut entries = p
        .entries
        .iter()
        .filter(|e| !e.scrap && e.name.eq_ignore_ascii_case("COMMENT.qcd"));
    let entry = entries.next().ok_or("缺少 COMMENT.qcd")?.clone();
    if entries.next().is_some() || !p.permissions()?.contains(&entry.id) {
        return Err("注释读取权限或唯一性未确认".into());
    }
    decode(&p.payload(&entry)?)
}
