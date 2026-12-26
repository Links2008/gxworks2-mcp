//! One process-local recorder. Only its opaque handle can poll or cancel it.
use super::*;
use std::sync::{Arc, Mutex};
struct Job {
    id: String,
    folder: Arc<tempfile::TempDir>,
    result: Arc<Mutex<Option<Result<Value>>>>,
}
static JOB: Mutex<Option<Job>> = Mutex::new(None);
fn finish(a: &Value, hash: &str, block: &str) -> Result<Value> {
    let mut rec = gx_simulator::start_capture(a)?;
    if rec["ok"] != true {
        return Err(format!("录波失败 {}", rec["error"]));
    }
    rec["cpu"] = a["expected_cpu"].clone();
    rec["sourceSha256"] = json!(hash);
    rec["program"] = json!(block);
    let mut result = json!({"ok":true,"physicalPlc":false,"status":rec["status"],"recording":rec,"persisted":false});
    let archive = || -> Result<String> {
        let src = selected(a, "path")?;
        if src.sha256 != hash || src.block != block {
            return Err("source_changed，录波期间工程改变，未关联证据".into());
        }
        let mut ws = scratch(&Default::default());
        stage(&mut ws, "current", text(a, "path")?, src)?;
        let mut payload = json!({"recording":rec});
        gx_author::context::archive_record(&ws, &mut payload)?;
        Ok(text(&payload, "archiveEvidenceId")?.to_owned())
    };
    if rec["status"] == "triggered" {
        match archive() {
            Ok(id) => {
                result["recordingId"] = json!(id);
                result["persisted"] = true.into();
            }
            Err(e) => result["archiveWarning"] = json!(e),
        }
    }
    Ok(result)
}
pub(in crate::core) fn run(a: &Value) -> Result<Value> {
    let mut slot = JOB.lock().map_err(|_| "录波锁不可用")?;
    if a["action"] != "arm" {
        let job = slot
            .as_ref()
            .filter(|j| a["job_id"] == j.id)
            .ok_or("请在同一个 MCP 进程使用有效 job_id")?;
        let result = job.result.lock().map_err(|_| "录波任务不可用")?;
        if let Some(value) = result.as_ref() {
            let mut out = value.clone()?;
            out["jobId"] = json!(job.id);
            return Ok(out);
        }
        let flag = job.folder.path().join("stop");
        if a["action"] == "stop" {
            std::fs::write(&flag, []).map_err(|e| e.to_string())?;
        }
        return Ok(
            json!({"ok":true,"physicalPlc":false,"jobId":job.id,"status":if flag.exists(){"stopping"}else{"armed"}}),
        );
    }
    if let Some(j) = slot.as_ref() {
        if j.result.lock().map_err(|_| "录波任务不可用")?.is_none() {
            return Err("已有录波任务在运行".into());
        }
    }
    let src = selected(a, "path")?;
    let q = src.snapshot.cpu.starts_with('Q');
    gx_simulator::check_capture_for(a, q)?;
    if gx_author::native_ladder_group(&src.snapshot.cpu).is_none()
        || a.get("source_sha256").is_some_and(|v| *v != src.sha256)
    {
        return Err("需核对 FX/Q 工程与指纹".into());
    }
    let live = tools::call("gx_simulator_status", &json!({}))?;
    if !a["pid"].is_u64()
        || live["pid"] != a["pid"]
        || live["physicalPlc"] != false
        || (if q {
            live["backend"] != "q-simulator2" || live["cpu"] != src.snapshot.cpu
        } else {
            live["backend"] != "builtin"
        })
        || live["runState"] != "run"
    {
        return Err("请核对已运行的内置虚拟 CPU 及 pid".into());
    }
    let folder = Arc::new(tempfile::tempdir().map_err(|e| e.to_string())?);
    let id = uuid::Uuid::new_v4().to_string();
    let result = Arc::new(Mutex::new(None));
    let mut req = a.clone();
    req.as_object_mut().ok_or("无效录波请求")?.remove("_probe");
    if a.get("build_id").is_some() {
        let mut ws = scratch(&Default::default());
        stage(&mut ws, "current", text(a, "path")?, selected(a, "path")?)?;
        let id = text(a, "build_id")?;
        let build = gx_author::context::restore_build(&ws, id)?;
        let probe = &build["pulseProbe"];
        let copy = ladder_source(text(&build, "artifactPath")?, "")?;
        if build["sourceSha256"] != src.sha256
            || build["compiledReadback"] != true
            || copy.sha256 != build["artifactSha256"]
            || copy.snapshot.cpu != src.snapshot.cpu
            || probe["device"] != a["trigger"]["device"]
            || !matches!(
                a["trigger"]["op"].as_str(),
                Some("rising" | "falling" | "change")
            )
        {
            return Err("边沿计数副本、源工程或触发点不匹配".into());
        }
        req["_probe"] = json!({"id":id,"area":probe,"signature":build["signature"],"artifactSha256":copy.sha256});
    }
    req["expected_cpu"] = json!(src.snapshot.cpu);
    req["_stop"] = json!(folder.path().join("stop"));
    let ready = folder.path().join("ready");
    req["_ready"] = json!(ready);
    let dest = result.clone();
    let hold = folder.clone();
    let hash = src.sha256.clone();
    std::thread::Builder::new()
        .name("gx-recorder".into())
        .spawn(move || {
            let _hold = hold;
            let value = std::panic::catch_unwind(|| finish(&req, &hash, &src.block))
                .unwrap_or_else(|_| Err("录波任务异常停止".into()));
            if let Ok(mut state) = dest.lock() {
                *state = Some(value);
            }
        })
        .map_err(|e| e.to_string())?;
    // An arm acknowledgement means there is already a baseline sample.
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !ready.exists() {
        if let Some(v) = result.lock().map_err(|_| "录波任务不可用")?.as_ref() {
            if let Err(e) = v {
                return Err(e.to_owned());
            }
            break;
        }
        if std::time::Instant::now() >= limit {
            std::fs::write(folder.path().join("stop"), []).map_err(|e| e.to_string())?;
            return Err("尚未采到首帧，已取消录波".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    *slot = Some(Job {
        id: id.clone(),
        folder,
        result,
    });
    Ok(
        json!({"ok":true,"jobId":id,"status":"armed","baselineReady":true,"scanCounter":a.get("build_id").is_some(),"physicalPlc":false,"pid":a["pid"],"sourceSha256":src.sha256,"programMatchVerified":false}),
    )
}
