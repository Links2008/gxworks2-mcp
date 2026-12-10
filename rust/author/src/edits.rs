use crate::{
    csvio, il, validate,
    workspace::{install, read_optional, staged_program},
    Res,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
fn version(raw: &[u8], meta: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update((raw.len() as u64).to_be_bytes());
    h.update(raw);
    h.update(meta);
    format!("{:x}", h.finalize())
}
fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))[..24].into()
}
pub struct InstructionIndex<'a> {
    raw: &'a [u8],
    version: &'a str,
    lines: Vec<&'a str>,
    positions: Vec<usize>,
    ids: Vec<String>,
}

pub struct InstructionChanges {
    pub il: String,
    pub changes: Vec<Value>,
    ids: Vec<String>,
}

impl<'a> InstructionIndex<'a> {
    pub fn new(raw: &'a [u8], version: &'a str) -> Res<Self> {
        Self::with_ids(raw, version, None)
    }

    fn with_ids(raw: &'a [u8], version: &'a str, stored: Option<Vec<String>>) -> Res<Self> {
        let lines: Vec<_> = std::str::from_utf8(raw)
            .map_err(|e| e.to_string())?
            .split_inclusive('\n')
            .collect();
        let mut positions = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            if il::parse_line(l)?.is_some() {
                positions.push(i)
            }
        }
        let ids = stored
            .filter(|s| {
                s.len() == positions.len() && s.iter().collect::<HashSet<_>>().len() == s.len()
            })
            .unwrap_or_else(|| {
                positions
                    .iter()
                    .map(|i| hash(&format!("{version}:{i}")))
                    .collect()
            });
        Ok(Self {
            raw,
            version,
            lines,
            positions,
            ids,
        })
    }

    pub fn page(&self, args: &Value) -> Res<Value> {
        let start = args
            .get("start")
            .map(|v| v.as_u64().ok_or("invalid start"))
            .transpose()?
            .unwrap_or(0) as usize;
        let limit = args
            .get("limit")
            .map(|v| v.as_u64().ok_or("invalid limit"))
            .transpose()?
            .unwrap_or(50) as usize;
        if !(1..=200).contains(&limit) {
            return Err("limit must be 1..200".into());
        }
        let end = start.saturating_add(limit).min(self.ids.len());
        let instructions: Vec<_> = (start..end).map(|i| {
            let line = self.positions[i];
            json!({"id":self.ids[i],"index":i,"line":line+1,"il":self.lines[line].trim_end_matches(['\r','\n'])})
        }).collect();
        Ok(
            json!({"granularity":"instruction","range":[start,start.max(end)],"total":self.ids.len(),
            "nextStart":(end<self.ids.len()).then_some(end),"instructions":instructions}),
        )
    }

    pub fn apply(&self, operations: &Value) -> Res<InstructionChanges> {
        let Self {
            raw,
            version,
            lines,
            positions,
            ids,
        } = self;
        let ops = operations
            .as_array()
            .filter(|x| !x.is_empty() && x.len() <= 200)
            .ok_or("operations must contain 1..200 items")?;
        let mut edits = HashMap::new();
        let mut changes = Vec::new();
        let mut new_ids = Vec::new();
        let mut output = String::new();
        let nl = if raw.windows(2).any(|x| x == b"\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        for (o, op) in ops.iter().enumerate() {
            let id = op["target_id"].as_str().ok_or("missing target_id")?;
            let i = ids
                .iter()
                .position(|s| s == id)
                .map(|n| positions[n])
                .ok_or("unknown target_id")?;
            let action = op["op"].as_str().ok_or("missing op")?;
            let fragment = op
                .get("il")
                .map(|v| v.as_str().ok_or("il must be a string"))
                .transpose()?
                .unwrap_or("");
            if !["delete", "replace", "insert_before", "insert_after"].contains(&action) {
                return Err("unsupported patch operation".into());
            }
            if action == "delete" && !fragment.is_empty()
                || action != "delete" && il::parse(fragment)?.is_empty()
            {
                return Err("invalid patch fragment".into());
            }
            if edits.insert(i, (action, fragment, id, o)).is_some() {
                return Err("duplicate patch target".into());
            }
            changes.push(json!({"op":action,"target_id":id,"added":fragment,"removed":if matches!(action,"replace"|"delete"){lines[i].trim_end_matches(['\r','\n'])}else{""},"addedIds":[]}));
        }
        let index: HashMap<_, _> = positions.iter().copied().zip(ids.iter()).collect();
        for (i, line) in lines.iter().enumerate() {
            let push_old = |out: &mut String, ids: &mut Vec<String>| {
                out.push_str(line);
                if let Some(id) = index.get(&i) {
                    ids.push((*id).clone())
                }
            };
            let Some(&(action, fragment, id, o)) = edits.get(&i) else {
                push_old(&mut output, &mut new_ids);
                continue;
            };
            if action == "insert_after" {
                push_old(&mut output, &mut new_ids);
                if !output.ends_with('\n') {
                    output.push_str(nl)
                }
            }
            if action != "delete" {
                let mut added = Vec::new();
                for (j, l) in fragment.split_inclusive('\n').enumerate() {
                    output.push_str(l);
                    if il::parse_line(l)?.is_some() {
                        let key = if action == "replace" && added.is_empty() {
                            id.into()
                        } else {
                            hash(&format!("{version}:{o}:{j}:{fragment}"))
                        };
                        added.push(key.clone());
                        new_ids.push(key)
                    }
                }
                if !fragment.ends_with('\n') {
                    output.push_str(nl)
                }
                changes[o]["addedIds"] = json!(added)
            }
            if action == "insert_before" {
                push_old(&mut output, &mut new_ids)
            }
        }
        Ok(InstructionChanges {
            il: output,
            changes,
            ids: new_ids,
        })
    }
}

pub fn edit(tool: &str, root: &Path, name: &str, cpu: &str, args: &Value) -> Res<Value> {
    let raw = read_optional(&root.join("program.il"))?.ok_or("missing program.il")?;
    let meta = read_optional(&root.join("program.json"))?.unwrap_or_default();
    let ver = version(&raw, &meta);
    let old = read_optional(&root.join(".patch-ids.json"))?
        .and_then(|r| serde_json::from_slice::<Value>(&r).ok())
        .unwrap_or(Value::Null);
    let stored = old["ids"]
        .as_array()
        .filter(|_| old["version"] == ver)
        .and_then(|a| {
            a.iter()
                .map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        });
    let index = InstructionIndex::with_ids(&raw, &ver, stored)?;
    if tool == "gx_program_slice" {
        let mut page = index.page(args)?;
        page["project"] = json!(name);
        page["version"] = json!(ver);
        page["cpu"] = json!(cpu);
        page["concurrency"] = json!("advisory; non-cooperating writers are not protected");
        return Ok(page);
    }
    let expected = args["expected_version"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("expected_version is required")?;
    if ver != expected {
        return Ok(
            json!({"applied":false,"conflict":true,"error":"Version changed; read a fresh instruction slice before retrying","hint":"read a fresh slice and reconsider the patch; do not blindly retry"}),
        );
    }
    let InstructionChanges {
        il: output,
        changes,
        ids: new_ids,
    } = index.apply(&args["operations"])?;
    let program = il::parse(&output)?;
    let validation = validate::validate(&program, cpu);
    if validation["ok"] != true {
        return Ok(
            json!({"applied":false,"error":"patched program failed validation","validation":validation}),
        );
    }
    let title = serde_json::from_slice::<Value>(&meta)
        .ok()
        .and_then(|v| v["title"].as_str().map(str::to_owned))
        .unwrap_or_else(|| name.into());
    let (mut files, _, _) = staged_program(root, name, cpu, &title, &program)?;
    files[0].1 = output.into_bytes();
    // Preserve application-specific metadata added by an existing workspace.
    if !meta.is_empty() {
        let mut original: serde_json::Map<String, Value> =
            serde_json::from_slice(&meta).map_err(|e| e.to_string())?;
        let fresh: serde_json::Map<String, Value> =
            serde_json::from_slice(&files[1].1).map_err(|e| e.to_string())?;
        original.extend(fresh);
        files[1].1 = (serde_json::to_string_pretty(&original).map_err(|e| e.to_string())? + "\n")
            .into_bytes();
    }
    let new_version = version(&files[0].1, &files[1].1);
    files.push((
        ".patch-ids.json".into(),
        serde_json::to_vec(&json!({"version":new_version,"ids":new_ids})).unwrap(),
    ));
    let export = args
        .get("export_csv")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let locale = args.get("locale").and_then(Value::as_str).unwrap_or("zh");
    let csv = if export {
        Some(csvio::encode(&program, name, cpu, locale))
    } else {
        None
    };
    let unchanged = read_optional(&root.join("program.il"))?.is_some_and(|v| v == raw)
        && read_optional(&root.join("program.json"))?.unwrap_or_default() == meta;
    if !unchanged {
        return Ok(
            json!({"applied":false,"conflict":true,"error":"Program changed during patch preparation"}),
        );
    }
    install(root, &files, false, false)?;
    let mut result = json!({"applied":true,"imported":false,"csvUpdated":false,"project":name,"beforeVersion":ver,"version":new_version,"granularity":"instruction","changes":changes,"validation":validation,"instructionCount":program.len(),"cpu":cpu});
    match csv {
        Some(Ok(bytes)) => {
            let dest = root.join(format!("{name}.csv"));
            match crate::workspace::atomic_write(&dest, &bytes) {
                Ok(()) => {
                    result["csvUpdated"] = true.into();
                    result["csv"] = json!(dest)
                }
                Err(e) => {
                    result["csvError"] = e.into();
                    result["doNotImport"] = true.into()
                }
            }
        }
        Some(Err(e)) => {
            result["csvError"] = e.into();
            result["doNotImport"] = true.into()
        }
        None => result["doNotImport"] = true.into(),
    }
    Ok(result)
}
