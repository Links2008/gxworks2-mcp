use super::*;
use std::{io::Write, path::Path};
pub(in crate::core) fn run(a: &Value) -> Result<Value> {
    let data = gxw_reader::timing_data(a)?;
    let mut report = json!({"ok":true,"physicalPlc":false,"status":"preview","sourceSha256":data["sourceSha256"],
        "recordingSha256":data["recordingSha256"],"device":data["device"],"quality":data["quality"],
        "edgeCounts":data["edgeCounts"],"triggerEvidence":data["triggerEvidence"],"timing":data["timing"],"firstObservedMismatch":data["firstObservedMismatch"],"triggerIndex":data["trigger"],
        "frames":data["time"].as_array().unwrap().len(),"channels":data["series"].as_array().unwrap().len(),
        "programMatchVerified":false,"projectModified":false});
    if a["confirm"] == true {
        let path = Path::new(text(a, "output_path")?);
        if !path.is_absolute()
            || !path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("html"))
        {
            return Err("需要新建的 .html 绝对路径".into());
        }
        let safe = data
            .to_string()
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('&', "\\u0026");
        let html = include_str!("timing.html").replacen("__WAVE_DATA__", &safe, 1);
        let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or("缺少父目录")?)
            .map_err(|e| e.to_string())?;
        file.write_all(html.as_bytes()).map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
        file.persist_noclobber(path).map_err(|e| e.to_string())?;
        report["status"] = "saved".into();
        report["outputPath"] = json!(path);
        report["htmlSha256"] = json!(gxw_reader::project::sha(html.as_bytes()));
    }
    Ok(report)
}
