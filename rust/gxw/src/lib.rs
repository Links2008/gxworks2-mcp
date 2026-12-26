mod diff;
pub mod project;
pub mod qcd;
mod review;
pub mod sfc;
mod st;
pub mod tokens;
mod view;
pub use review::{comm_diagnose, dataflow, timing_data};
use serde_json::{json, Value};
pub use view::program_capabilities;

pub const TOOLS: &[&str] = &[
    "gx_gxw_st_read",
    "gx_project_scan",
    "gx_project_xref",
    "gx_project_explain",
    "gx_fault_trace",
    "gx_fault_replay",
    "gx_project_context",
    "gx_comm_review",
    "gx_gxw_st_compare",
    "gx_gxw_comments",
    "gx_sfc_read",
    "gx_gxw_inventory",
    "gx_gxw_open",
];
pub type Result<T> = std::result::Result<T, String>;
pub use view::{ladder_source, read_file_program, LadderSource};
pub(crate) fn optional_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_str()
            .map(Some)
            .ok_or_else(|| format!("{key} must be a string")),
    }
}
pub(crate) fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    optional_str(args, key)?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{key} is required"))
}
pub(crate) fn string<'a>(args: &'a Value, key: &str, default: &'a str) -> Result<&'a str> {
    Ok(optional_str(args, key)?.unwrap_or(default))
}
pub(crate) fn index(args: &Value, key: &str, default: usize) -> Result<usize> {
    match args.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| format!("{key} must be a nonnegative integer")),
    }
}
pub fn page_settings(args: &Value) -> Result<(usize, usize)> {
    let invalid = || "start 必须是非负整数，limit 必须是 1..200".to_string();
    let start = index(args, "start", 0).map_err(|_| invalid())?;
    let limit = index(args, "limit", 100).map_err(|_| invalid())?;
    if !(1..=200).contains(&limit) {
        return Err(invalid());
    }
    Ok((start, limit))
}
pub fn call(name: &str, args: &Value) -> Option<Result<Value>> {
    let output = match name {
        "gx_comm_review" | "gx_project_context" | "gx_fault_replay" | "gx_fault_trace"
        | "gx_project_explain" | "gx_project_xref" | "gx_project_scan" => {
            review::run(name, args).unwrap_or_else(|e| json!({"ok":false,"error":e}))
        }
        "gx_gxw_st_read" | "gx_gxw_st_compare" => {
            let result = page_settings(args).and_then(|_| {
                if name == "gx_gxw_st_read" {
                    st::read(args)
                } else {
                    st::compare(args)
                }
            });
            match result {
                Ok(v) => v,
                Err(e) if e == "stale_cursor" => {
                    json!({"ok":false,"code":"stale_cursor","error":"工程内容或查询条件已变化，请从第一页重新读取。"})
                }
                Err(e) => json!({"ok":false,"error":e}),
            }
        }
        "gx_gxw_comments" => match required(args, "path").and_then(project::Project::open) {
            Ok(mut p) => p.comments(),
            Err(e) => json!({"error":e}),
        },
        "gx_sfc_read" => match required(args, "path").and_then(sfc::read_project) {
            Ok(v) => v,
            Err(e) => json!({"ok":false,"error":e}),
        },
        "gx_gxw_inventory" | "gx_gxw_open" => match view::read(name, args) {
            Ok(v) => v,
            Err(e) => json!({"error":e}),
        },
        _ => return None,
    };
    Some(Ok(output))
}
