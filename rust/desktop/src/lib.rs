use gx_author::Instruction;
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;

type Result<T> = std::result::Result<T, String>;
#[cfg(windows)]
mod gui;
#[cfg(windows)]
mod menu;
#[cfg(windows)]
mod serial;
pub const TOOLS: &[&str] = &[
    "gx_workspace_status",
    "gx_open_project",
    "gx_import_csv",
    "gx_compile_csv",
    "gx_verify_import",
    "gx_paste_ladder",
    "gx_save_project",
];

fn text<'a>(args: &'a Value, key: &str, default: &'a str) -> Result<&'a str> {
    match args.get(key) {
        None => Ok(default),
        Some(s) => s.as_str().ok_or_else(|| format!("{key} must be a string")),
    }
}
fn flag(args: &Value, key: &str, default: bool) -> Result<bool> {
    match args.get(key) {
        None => Ok(default),
        Some(s) => s
            .as_bool()
            .ok_or_else(|| format!("{key} must be a boolean")),
    }
}
fn workspace() -> Result<gx_author::Workspace> {
    let p = std::env::var_os("GXWORKS2_MCP_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(|h| PathBuf::from(h).join(".gxworks2-mcp"))
        })
        .ok_or("workspace path unavailable")?;
    Ok(gx_author::Workspace::new(p))
}
fn compare(left: &[Instruction], right: &[Instruction], comments: bool) -> Value {
    static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[A-Za-z]{1,3}\d+(?:\.\d+)?|[Kk]-?\d+|[Hh][0-9A-Fa-f]+)$").unwrap()
    });
    fn same(a: &Instruction, b: &Instruction, comments: bool) -> bool {
        a.op.eq_ignore_ascii_case(&b.op)
            && a.args.len() == b.args.len()
            && a.args.iter().zip(&b.args).all(|(x, y)| {
                if ADDRESS.is_match(x) && ADDRESS.is_match(y) {
                    x.eq_ignore_ascii_case(y)
                } else {
                    x == y
                }
            })
            && a.label
                .as_deref()
                .unwrap_or("")
                .eq_ignore_ascii_case(b.label.as_deref().unwrap_or(""))
            && (!comments
                || a.note.as_deref().unwrap_or("").trim() == b.note.as_deref().unwrap_or("").trim())
    }
    fn describe(s: Option<&Instruction>) -> Value {
        s.map_or(
            Value::Null,
            |s| json!({"instruction":s.body(),"label":s.label,"comment":s.note}),
        )
    }
    let mut rows = vec![];
    let mut n = 0;
    for i in 0..left.len().max(right.len()) {
        let a = left.get(i);
        let b = right.get(i);
        if a.zip(b).is_some_and(|(a, b)| same(a, b, comments)) {
            continue;
        }
        n += 1;
        if rows.len() < 50 {
            rows.push(json!({"instructionIndex":i+1,"expected":describe(a),"actual":describe(b)}))
        }
    }
    json!({"matches":n==0,"expectedInstructions":left.len(),"actualInstructions":right.len(),"differenceCount":n,
        "differences":rows,"truncated":n>rows.len(),"commentsCompared":comments,"displayStepsCompared":false})
}
fn verify(args: &Value) -> Result<Value> {
    let ws = workspace()?;
    let name = text(args, "name", "")?;
    let path = ws.project(name)?.join("program.il");
    let before = fs::read(&path).map_err(|e| e.to_string())?;
    let version = format!("{:x}", Sha256::digest(&before));
    let expected = gx_author::parse_il(std::str::from_utf8(&before).map_err(|e| e.to_string())?)?;
    let source = text(args, "readback_path", "")?;
    let temp;
    let file;
    if source.is_empty() {
        temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        file = temp.path().join("readback.csv");
        #[cfg(windows)]
        gui::export_csv(&file, text(args, "title_hint", "")?)?;
        #[cfg(not(windows))]
        return Err("GX Works2 desktop requires Windows".into());
    } else {
        file = PathBuf::from(source)
    }
    let (actual, _, _) = gx_author::csvio::read(&file)?;
    let live = source.is_empty();
    if fs::read(&path).map_err(|e| e.to_string())? != before {
        return Ok(
            json!({"verified":false,"error":"expected project changed during readback; retry","expectedVersion":version,"liveReadback":live}),
        );
    }
    let mut result = compare(&expected, &actual, flag(args, "compare_comments", true)?);
    let verified = live && result["matches"] == true;
    result.as_object_mut().unwrap().extend(json!({"verified":verified,"liveReadback":live,
        "source":if live{"gxworks2_export"}else{"provided_csv"},"expectedVersion":version,"compiled":false,"hardwareValidated":false,
        "note":if live{"fresh UI export compared; compilation and runtime validation remain separate"}else{"content comparison only; provided CSV provenance/freshness is not established"}}).as_object().unwrap().clone());
    Ok(result)
}
pub fn call(name: &str, args: &Value) -> Option<Result<Value>> {
    if !TOOLS.contains(&name) {
        return None;
    }
    let res = match name {
        "gx_import_csv" if args["confirm"] != true => Ok(
            json!({"error":"refusing to import without confirm=true","reason":"GX Works2 replaces the whole current ladder program"}),
        ),
        "gx_paste_ladder" if args["confirm"] != true => Ok(
            json!({"error":"refusing to paste without confirm=true","reason":"pasting changes the active GX Works2 ladder editor"}),
        ),
        _ => std::thread::scope(|s| {
            s.spawn(|| {
                if name == "gx_verify_import" {
                    return verify(args);
                }
                #[cfg(windows)]
                {
                    gui::call(name, args)
                }
                #[cfg(not(windows))]
                {
                    Err("GX Works2 desktop requires Windows".into())
                }
            })
            .join()
            .unwrap_or_else(|_| Err("desktop worker failed".into()))
        }),
    };
    Some(Ok(match res {
        Ok(v) => v,
        Err(e) if name == "gx_verify_import" => json!({"verified":false,"error":e}),
        Err(e) => json!({"error":e}),
    }))
}
pub fn serial_probe(args: &Value) -> Value {
    #[cfg(windows)]
    {
        std::thread::scope(|s| {
            s.spawn(|| serial::probe(args))
                .join()
                .unwrap_or_else(|_| json!({"ok":false,"error":"desktop worker failed","writes":0}))
        })
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        json!({"ok":false,"status":"gx_unavailable","backend":"gxworks2","writes":0})
    }
}
