//! Offline portable diagnostic. No native bridge, project bytes, filenames or paths in the report.
use serde_json::{json, Value};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn project(path: &Path) -> Value {
    let Ok(mut p) = gxw_reader::project::Project::open(&path.to_string_lossy()) else {
        return json!({"status":"unreadable"});
    };
    let cpu = match p.cpu.as_str() {
        "FX3U/FX3UC" => "FX3U/FX3UC",
        _ => "other",
    };
    let order = gxw_reader::sfc::task_order(&mut p);
    let Ok(access) = p.permissions() else {
        return json!({"cpu":cpu,"status":"restricted"});
    };
    let mut blocks = vec![];
    for e in p
        .entries
        .clone()
        .into_iter()
        .filter(|e| !e.scrap && e.kind() == "pou")
    {
        let mut row =
            json!({"taskIndex":order.as_ref().ok().and_then(|v|v.iter().position(|n|n==&e.name))});
        if !access.contains(&e.id) {
            row["status"] = json!("restricted");
        } else if cpu != "FX3U/FX3UC" {
            row["status"] = json!("unsupported_cpu");
        } else if let Ok(data) = p.payload(&e) {
            if !gxw_reader::sfc::is_source(&data) {
                row["status"] = json!("other_program");
            } else if let Ok(b) = gxw_reader::sfc::block_with_encoding(&data, &p.encoding) {
                row["status"] = json!("sfc");
                row["sourceReadback"] = json!(b["sourceReadback"] != false);
                for key in ["scanBlock", "topologyVerified"] {
                    row[key] = b[key].clone();
                }
                if b["scanBlock"] != true {
                    row["steps"] = json!(b["steps"].as_array().map(Vec::len));
                    row["transitions"] = json!(b["transitions"].as_array().map(Vec::len));
                }
            } else {
                row["status"] = json!("sfc_unreadable");
            }
        } else {
            row["status"] = json!("unreadable");
        }
        blocks.push(row);
    }
    blocks.sort_by_key(|b| b["taskIndex"].as_u64());
    json!({"cpu":cpu,"orderVerified":order.is_ok(),"programCount":blocks.len(),"programs":blocks,
        "nativeWriteTested":false,"status":"inspected"})
}
fn main() -> Result<()> {
    let (mut root, mut file, mut output) = (String::new(), None, None);
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("gxworks2-diagnose [--root GX目录] [工程.gxw] [--output 新文件.json] [--stdout]");
                return Ok(());
            }
            "--root" => root = args.next().ok_or("缺少 GX Works2 目录")?,
            "--output" => output = Some(PathBuf::from(args.next().ok_or("缺少输出路径")?)),
            "--stdout" => output = Some(PathBuf::from("-")),
            _ if arg.to_lowercase().ends_with(".gxw") && file.is_none() => {
                file = Some(PathBuf::from(arg))
            }
            _ => return Err("参数无效，请用 --help 查看说明".into()),
        }
    }
    let mut report = gx_native_host::portable_diagnostic(&root);
    if let Some(file) = file {
        report["project"] = project(&file);
    }
    let bytes = serde_json::to_vec_pretty(&report)?;
    if output.as_deref() == Some(Path::new("-")) {
        std::io::stdout().write_all(&bytes)?;
        return Ok(());
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let target = output.unwrap_or_else(|| {
        env::current_exe()
            .unwrap_or_default()
            .with_file_name(format!("GXWorks2-report-{stamp}.json"))
    });
    if !target
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("json"))
    {
        return Err("请使用 .json 输出路径".into());
    }
    fs::File::create_new(&target)?.write_all(&bytes)?;
    println!("已保存脱敏诊断报告  {}", target.display());
    Ok(())
}
