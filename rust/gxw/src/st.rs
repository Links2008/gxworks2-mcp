use crate::{
    project::{sha, text_field, utf16, word, Project},
    Result,
};
use regex::{Regex, RegexBuilder};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::OnceLock};
use unicode_casefold::UnicodeCaseFold;

#[derive(Clone)]
pub(crate) enum Body {
    Readable(String),
    Unavailable(&'static str, String),
}
impl Body {
    pub fn status(&self) -> &str {
        match self {
            Self::Readable(_) => "readable",
            Self::Unavailable(s, _) => s,
        }
    }
}
pub(crate) struct Snapshot {
    pub cpu: String,
    pub path: String,
    pub hash: String,
    pub bodies: Vec<(String, Body)>,
}
pub fn decode(raw: &[u8]) -> Result<String> {
    let mut p = 0;
    text_field(raw, &mut p, None)?;
    text_field(raw, &mut p, None)?;
    let header = raw.get(p..p + 42).ok_or("ST 源码头截断")?;
    let prefix = [
        1, 0, 10, 0, 0, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0,
    ];
    if !header.starts_with(&prefix) || !matches!(word(header, 38)?, 0 | 1) {
        return Err("未识别为已验证的 Q 系列 ST 源码头".into());
    }
    p += 42;
    if raw.get(p) != Some(&0xc1) || word(raw, p + 9)? != 1 {
        return Err("未识别为已验证的 Q 系列 ST 正文记录".into());
    }
    let n = word(raw, p + 13)?.checked_mul(2).ok_or("ST 长度溢出")?;
    let start = p + 17;
    let end = start.checked_add(n).ok_or("ST 长度溢出")?;
    if word(raw, p + 1)? != word(raw, p + 5)?
        || n.checked_add(16) != Some(word(raw, p + 1)?)
        || raw.get(end..) != Some(&[0u8; 28])
    {
        return Err("ST 正文长度或尾部无效".into());
    }
    utf16(&raw[start..end])
}
fn snapshot(path: &str, selected: &str) -> Result<Snapshot> {
    snapshot_from_project(Project::st_open(path)?, selected)
}
fn snapshot_from_project(mut project: Project, selected: &str) -> Result<Snapshot> {
    let permits = project.permissions()?;
    let entries: Vec<_> = project
        .entries
        .iter()
        .filter(|e| {
            !e.scrap
                && e.name.ends_with(".Program.pou")
                && (selected.is_empty() || e.name == selected)
        })
        .cloned()
        .collect();
    let bodies = entries
        .into_iter()
        .map(|e| {
            let body = if !permits.contains(&e.id) {
                Body::Unavailable("protected", "程序的读取权限受限或未确认".into())
            } else {
                match project.payload(&e).and_then(|b| decode(&b)) {
                    Ok(s) => Body::Readable(s),
                    Err(err) => Body::Unavailable("unsupported", err),
                }
            };
            (e.name, body)
        })
        .collect();
    Ok(Snapshot {
        cpu: project.cpu,
        path: project.path,
        hash: project.fingerprint,
        bodies,
    })
}
pub(crate) fn line_list(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut begin = 0;
    let mut iter = text.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        if matches!(
            c,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            let mut end = i + c.len_utf8();
            if c == '\r' && iter.peek().is_some_and(|(_, c)| *c == '\n') {
                iter.next();
                end += 1
            }
            out.push(&text[begin..end]);
            begin = end;
        }
    }
    if begin < text.len() {
        out.push(&text[begin..])
    }
    out
}
fn patterns() -> &'static [Regex; 5] {
    static RES: OnceLock<[Regex; 5]> = OnceLock::new();
    RES.get_or_init(|| {
        [
            Regex::new(r#"(?i)//|\(\*|/\*|['"]|(?:t|time|ltime|d|date|tod|time_of_day|dt|date_and_time)#[+-]?[0-9][0-9a-z_.:-]*|(?:u?[sld]?int|bool|byte|[dl]?word|l?real)#(?:true|false|[+-]?(?:(?:16|8|2)#[0-9a-f_]+|[\d_]+(?:\.[\d_]+)?(?:e[+-]?\d+)?))|(?:16|8|2)#[0-9a-f_]+|[\pL\pN_]+"#).unwrap(),
            Regex::new(r"\(\*|\*\)").unwrap(),
            Regex::new(r"\*/").unwrap(),
            Regex::new(r"\$[^\r\n]|''|'").unwrap(),
            Regex::new(r#"\$[^\r\n]|""|""#).unwrap(),
        ]
    })
}
pub fn identifier_hits(lines: &[&str], name: &str, mut hit: impl FnMut(usize, usize)) {
    let wanted: String = name.case_fold().collect();
    visit_identifiers(lines, |token, line, col| {
        if token.case_fold().eq(wanted.chars()) {
            hit(line, col)
        }
    });
}
pub(crate) fn visit_identifiers(lines: &[&str], mut hit: impl FnMut(&str, usize, usize)) {
    let mut state = 0;
    let mut depth = 0;
    for (number, &line) in lines.iter().enumerate() {
        let mut offset = 0;
        let mut column = 0;
        while let Some(m) = patterns()[state].find_at(line, offset) {
            column += line[offset..m.start()].chars().count();
            let token = m.as_str();
            match state {
                2 => {
                    state = 0;
                    depth = 0;
                }
                1 => {
                    if token == "(*" {
                        depth += 1
                    } else {
                        depth -= 1;
                        if depth == 0 {
                            state = 0
                        }
                    }
                }
                3 | 4 => {
                    if token.len() == 1 {
                        state = 0
                    }
                }
                _ => match token {
                    "//" => break,
                    "(*" => {
                        state = 1;
                        depth = 1
                    }
                    "/*" => {
                        state = 2;
                        depth = 1
                    }
                    "'" => state = 3,
                    "\"" => state = 4,
                    _ => hit(token, number + 1, column + 1),
                },
            }
            offset = m.end();
            column += token.chars().count();
        }
        if matches!(state, 3 | 4) {
            state = 0;
        }
    }
}
#[test]
fn typed_literals_and_comment_boundaries() {
    let lines = [
        "/* 见 (* 说明 */ item := T#100ms;",
        "(* (* item *) *) item := INT#10;",
        "'unfinished",
        "item := 16#FF;",
        "/* /* */ item",
    ];
    for (name, count) in [("item", 4), ("T", 0), ("INT", 0), ("FF", 0)] {
        let mut hits = vec![];
        identifier_hits(&lines, name, |n, c| hits.push((n, c)));
        assert_eq!(hits.len(), count, "{name} {hits:?}");
    }
}
pub(crate) struct Page {
    pub start: usize,
    pub limit: usize,
    scope: String,
}
impl Page {
    pub fn new(args: &Value, scope: Value) -> Result<Self> {
        let (start, limit) = crate::page_settings(args)?;
        // Match Python json.dumps(ensure_ascii=True,separators=(',',':')) for pre-migration cursors.
        let mut ascii = String::new();
        for ch in scope.to_string().chars() {
            if ch >= '\u{7f}' {
                for w in ch.encode_utf16(&mut [0; 2]) {
                    ascii.push_str(&format!("\\u{w:04x}"))
                }
            } else {
                ascii.push(ch)
            }
        }
        let mut p = Self {
            start,
            limit,
            scope: ascii,
        };
        if let Some(s) = crate::optional_str(args, "cursor")? {
            let mut fields = s.split('.');
            let tag = fields.next();
            let num = fields.next().unwrap_or("");
            let hash = fields.next().unwrap_or("");
            if tag != Some("st1")
                || num.len() > 19
                || num.starts_with('0')
                || !num.bytes().all(|b| b.is_ascii_digit())
                || hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || fields.next().is_some()
            {
                return Err("ST 分页游标格式无效".into());
            }
            let offset = num.parse::<usize>().map_err(|_| "ST 分页游标格式无效")?;
            if p.cursor(offset) != s {
                return Err("stale_cursor".into());
            }
            if start != 0 && start != offset {
                return Err("start 与 ST 分页游标的位置不一致".into());
            }
            p.start = offset;
        }
        Ok(p)
    }
    fn cursor(&self, offset: usize) -> String {
        format!(
            "st1.{offset}.{}",
            sha(format!("{}:{offset}", self.scope).as_bytes())
        )
    }
    pub fn finish(&self, obj: &mut Value, total: usize) {
        let end = self.start.saturating_add(self.limit);
        obj["nextStart"] = json!((end < total).then_some(end));
        obj["nextCursor"] = json!((end < total).then(|| self.cursor(end)));
    }
    fn includes(&self, i: usize) -> bool {
        i >= self.start && i - self.start < self.limit
    }
}
pub fn read(args: &Value) -> Result<Value> {
    let project = Project::st_open(crate::required(args, "path")?)?;
    read_open(args, project)
}

pub(crate) fn read_open(args: &Value, project: Project) -> Result<Value> {
    let program = crate::string(args, "program", "")?;
    let query = crate::optional_str(args, "query")?;
    let mode = crate::string(args, "mode", "literal")?;
    if !matches!(mode, "literal" | "identifier") {
        return Err("搜索模式应为 literal 或 identifier".into());
    }
    if mode == "identifier"
        && !query.is_some_and(|s| {
            let mut c = s.chars();
            c.next().is_some_and(|x| x == '_' || x.is_alphabetic())
                && c.all(|x| x == '_' || x.is_alphanumeric())
        })
    {
        return Err("请输入一个完整的 ST 标识符".into());
    }
    let search = if let Some(q) = query {
        if q.trim().is_empty()
            || q.chars().count() > 256
            || q.chars().any(|c| {
                matches!(
                    c,
                    '\n' | '\r'
                        | '\u{b}'
                        | '\u{c}'
                        | '\u{1c}'
                        | '\u{1d}'
                        | '\u{1e}'
                        | '\u{85}'
                        | '\u{2028}'
                        | '\u{2029}'
                )
            })
        {
            return Err("搜索词必须为单行非空文本，最多 256 字符".into());
        }
        Some(
            RegexBuilder::new(&regex::escape(q))
                .case_insensitive(true)
                .build()
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let snap = snapshot_from_project(project, program)?;
    let page = Page::new(args, json!(["read", snap.hash, program, mode, query]))?;
    if !program.is_empty() && snap.bodies.len() != 1 {
        return Err("请选择目录中唯一的完整程序名".into());
    }
    let mut out =
        json!({"ok":true,"path":snap.path,"cpu":snap.cpu,"language":"ST","readOnly":true});
    let count = snap.bodies.len();
    let mut listed = Vec::new();
    let mut matches = Vec::new();
    let mut total = 0;
    for (idx, (name, body)) in snap.bodies.into_iter().enumerate() {
        if program.is_empty() && query.is_none() && !page.includes(idx) {
            continue;
        }
        let text = match body {
            Body::Readable(text) => text,
            Body::Unavailable(status, reason) => {
                if !program.is_empty() {
                    return Err(reason);
                }
                listed.push(json!({"name":name,"status":status,"reason":reason}));
                continue;
            }
        };
        let lines = line_list(&text);
        if let Some(q) = query {
            let mut add = |line: usize, column: usize, length: usize| {
                if page.includes(total) {
                    let start = (column - 1).saturating_sub(60);
                    let end = column - 1 + length + 100;
                    let excerpt: String = lines[line - 1]
                        .chars()
                        .skip(start)
                        .take(end - start)
                        .collect();
                    matches.push(json!({"program":name,"line":line,"column":column,"excerpt":excerpt.trim_end_matches(['\r','\n'])}));
                }
                total += 1;
            };
            if mode == "identifier" {
                identifier_hits(&lines, q, |n, c| add(n, c, q.chars().count()))
            } else if let Some(re) = &search {
                for (i, line) in lines.iter().enumerate() {
                    if let Some(m) = re.find(line) {
                        add(
                            i + 1,
                            line[..m.start()].chars().count() + 1,
                            m.as_str().chars().count(),
                        )
                    }
                }
            }
        } else if !program.is_empty() {
            let end = page.start.saturating_add(page.limit).min(lines.len());
            out["program"] = json!(name);
            out["text"] = json!(lines.get(page.start..end).unwrap_or(&[]).concat());
            out["textSha256"] = json!(sha(text.as_bytes()));
            out["totalLines"] = json!(lines.len());
            out["range"] = json!([page.start, page.start.max(end)]);
            page.finish(&mut out, lines.len());
            return Ok(out);
        } else {
            listed.push(json!({"name":name,"status":"readable","totalLines":lines.len()}))
        }
    }
    if query.is_some() {
        out["matches"] = json!(matches);
        out["skippedPrograms"] = json!(listed);
        if mode == "identifier" {
            out["mode"] = json!(mode);
            out["totalOccurrences"] = json!(total)
        } else {
            out["totalMatchingLines"] = json!(total)
        }
        page.finish(&mut out, total);
    } else {
        out["programs"] = json!(listed);
        out["totalPrograms"] = json!(count);
        page.finish(&mut out, count)
    }
    Ok(out)
}

pub fn compare(args: &Value) -> Result<Value> {
    let selected = crate::string(args, "program", "")?;
    let before = snapshot(crate::required(args, "before_path")?, selected)?;
    let after = snapshot(crate::required(args, "after_path")?, selected)?;
    let page = Page::new(args, json!(["compare", before.hash, after.hash, selected]))?;
    let mut blocks: BTreeMap<String, [Option<Body>; 2]> = BTreeMap::new();
    for (side, snapshot) in [before.bodies, after.bodies].into_iter().enumerate() {
        for (name, block) in snapshot {
            let slots = blocks.entry(name).or_default();
            slots[side] = Some(if slots[side].is_some() {
                Body::Unavailable("ambiguous", "重复的程序名".into())
            } else {
                block
            });
        }
    }
    if !selected.is_empty() && blocks.is_empty() {
        return Err("两份工程均未找到指定程序块".into());
    }
    let mut out = json!({"ok":true,"readOnly":true,"beforeCpu":before.cpu,"afterCpu":after.cpu,"complete":true});
    let total = blocks.len();
    let mut entries = Vec::new();
    for (i, (name, [a, b])) in blocks.into_iter().enumerate() {
        let astate = a.as_ref().map_or("absent", Body::status);
        let bstate = b.as_ref().map_or("absent", Body::status);
        let (status, old, new) = match (&a, &b) {
            (Some(Body::Readable(x)), Some(Body::Readable(y))) => (
                if x == y { "unchanged" } else { "modified" },
                x.as_str(),
                y.as_str(),
            ),
            (None, Some(Body::Readable(y))) => ("added", "", y.as_str()),
            (Some(Body::Readable(x)), None) => ("removed", x.as_str(), ""),
            _ => ("unavailable", "", ""),
        };
        if status == "unavailable" {
            out["complete"] = json!(false)
        }
        let record = json!({"name":name,"status":status,"beforeState":astate,"afterState":bstate});
        if selected.is_empty() {
            if page.includes(i) {
                entries.push(record)
            }
        } else {
            out.as_object_mut()
                .unwrap()
                .extend(record.as_object().unwrap().clone());
            let (changes, rows) = if matches!(status, "unchanged" | "unavailable") {
                (vec![], 0)
            } else {
                crate::diff::page(&line_list(old), &line_list(new), page.start, page.limit)
            };
            out["changes"] = json!(changes);
            out["totalChangedRows"] = json!((status != "unavailable").then_some(rows));
            page.finish(&mut out, rows);
            return Ok(out);
        }
    }
    out["blocks"] = json!(entries);
    out["totalBlocks"] = json!(total);
    page.finish(&mut out, total);
    Ok(out)
}

#[test]
fn source_header_accepts_variable_time_and_conversion_status() {
    let mut raw = vec![1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0];
    raw.extend_from_slice(&[
        1, 0, 10, 0, 0, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0,
    ]);
    for field in [2026u16, 12, 2, 15, 13, 10, 27, 931] {
        raw.extend(field.to_le_bytes());
    }
    let flag = raw.len();
    raw.extend(1u32.to_le_bytes());
    raw.push(0xc1);
    let body = "A:=1;";
    for n in [28u32, 28, 1, 6] {
        raw.extend(n.to_le_bytes());
    }
    raw.extend(body.encode_utf16().flat_map(u16::to_le_bytes));
    raw.extend([0; 30]);
    assert_eq!(decode(&raw).unwrap(), body);
    raw[flag] = 0;
    assert_eq!(decode(&raw).unwrap(), body);
    raw[flag] = 2;
    assert!(decode(&raw).is_err());
    raw[flag] = 0;
    raw[12] = 0;
    assert!(decode(&raw).is_err());
}
