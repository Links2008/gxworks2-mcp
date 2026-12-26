//! Evidence for instrumented, simulator-only FX/Q copies. No PLC transport.
use super::*;
use gx_author::{context, usage};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};

fn status(pid: &Value, cpu: &str) -> Result<()> {
    let s = tools::call("gx_simulator_status", &json!({}))?;
    if !pid.is_u64()
        || s["pid"] != *pid
        || s["runState"] != "run"
        || if cpu.starts_with('Q') {
            s["backend"] != "q-simulator2" || s["cpu"] != cpu
        } else {
            s["backend"] != "builtin"
        }
        || s["physicalPlc"] != false
    {
        return Err("仅允许指定正在 RUN 的内置 FX/Q 虚拟 CPU pid".into());
    }
    Ok(())
}
fn check(a: &Value, ws: &Workspace, sha: &str, cpu: &str) -> Result<Value> {
    let id = text(a, "build_id")?;
    let receipt = context::restore_build(ws, id)?;
    let file = a["artifact_path"]
        .as_str()
        .unwrap_or(text(&receipt, "artifactPath")?);
    let signature = receipt["signature"]
        .as_object()
        .filter(|v| v.len() == 8)
        .ok_or("无效版本标记")?;
    let beat = text(&receipt, "heartbeat")?;
    let mut devices: Vec<_> = signature.keys().cloned().collect();
    let run = if cpu.starts_with('Q') {
        "SM400"
    } else {
        "M8000"
    };
    devices.extend([beat.to_string(), run.into()]);
    let mut out = json!({"ok":true,"readOnly":true,"physicalPlc":false,"sourceSha256":sha,"buildId":id,
        "artifactSha256":receipt["artifactSha256"],"pid":a["pid"],"programMatchVerified":false,"binaryReadbackVerified":false,
        "verificationScope":"instrumented simulator copy, native compile receipt, file digests, 128-bit build marker and live counter",
        "limitations":["仅证明带标记仿真副本的版本证据一致。未从虚拟 CPU 逐字读回二进制。复制标记、在线改动或外部改写可能使证据失效。"]});
    let intact = || ladder_source(file, "").is_ok_and(|s| receipt["artifactSha256"] == s.sha256);
    if receipt["sourceSha256"] != sha || receipt["compiledReadback"] != true || !intact() {
        out["status"] = "artifact_mismatch".into();
        return Ok(out);
    }
    status(&a["pid"], cpu)?;
    let mut samples = vec![];
    let mut mismatch = std::collections::BTreeSet::new();
    let mut changed = false;
    let mut last = None;
    for i in 0..5 {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(97));
        }
        let r = tools::call(
            "gx_simulator_read",
            &json!({"devices":devices,"expected_pid":a["pid"],"expected_cpu":cpu}),
        )?;
        if r["pid"] != a["pid"] || r["physicalPlc"] != false || r["values"][run] != 1 {
            return Err("读取中断、CPU 停止或实例改变".into());
        }
        let sample = &r["values"];
        for (key, v) in signature {
            if sample[key] != *v {
                mismatch.insert(key.clone());
            }
        }
        let count = sample[beat].as_i64().ok_or("缺少运行计数器")?;
        changed |= last.is_some_and(|n| n != count);
        last = Some(count);
        samples.push(sample.clone());
        if i >= 1 && (changed || !mismatch.is_empty()) {
            break;
        }
    }
    status(&a["pid"], cpu)?;
    let verdict = if !selected(a, "path").is_ok_and(|p| p.sha256 == sha) {
        "source_changed"
    } else if !intact() {
        "artifact_mismatch"
    } else if !mismatch.is_empty() {
        "marker_mismatch"
    } else if !changed {
        "heartbeat_unconfirmed"
    } else {
        "matched"
    };
    out["status"] = json!(verdict);
    out["programMatchVerified"] = json!(verdict == "matched");
    out["markerMismatch"] = json!(mismatch);
    out["samples"] = json!(samples);
    out["heartbeatChanged"] = json!(changed);
    Ok(out)
}
pub(in crate::core) fn run(a: &Value, store: &EvidenceStore) -> Result<Value> {
    let src = selected(a, "path")?;
    if gx_author::native_ladder_group(&src.snapshot.cpu).is_none()
        || src.snapshot.chart.is_some()
        || !src.block.eq_ignore_ascii_case("MAIN.Program.pou")
        || !src.literal_warnings.is_null()
    {
        return Err("运行标记仅支持完整 FX/Q 单 MAIN 梯形图".into());
    }
    let cpu = src.snapshot.cpu.clone();
    let run = if cpu.starts_with('Q') {
        "SM400"
    } else {
        "M8000"
    };
    let sha = src.sha256.clone();
    if a.get("source_sha256").is_some_and(|h| *h != sha) {
        return Err("source_changed".into());
    }
    let mut ws = scratch(store);
    if a["action"] == "check" {
        stage(&mut ws, "current", text(a, "path")?, src)?;
        return check(a, &ws, &sha, &cpu);
    }
    let marker = text(a, "marker_start")?;
    let base = marker
        .strip_prefix('D')
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|v| *v <= 7991 && marker == format!("D{v}"))
        .ok_or("指定 9 个连续空闲普通 D 字的规范起始地址")?;
    let code = &src.snapshot.instructions;
    if code.last().is_none_or(|i| i.op != "END")
        || code[..code.len() - 1].iter().any(|i| {
            i.label.is_some()
                || !matches!(
                    i.op.as_str(),
                    "LD" | "AND"
                        | "OR"
                        | "LDI"
                        | "ANI"
                        | "ORI"
                        | "MPS"
                        | "MPP"
                        | "MRD"
                        | "ANB"
                        | "ORB"
                        | "INV"
                        | "OUT"
                        | "NOP"
                        | "SET"
                        | "RST"
                        | "MOV"
                        | "DMOV"
                        | "INC"
                        | "DEC"
                        | "PLS"
                        | "PLF"
                        | "LDP"
                        | "LDF"
                        | "ANDP"
                        | "ANDF"
                        | "ORP"
                        | "ORF"
                ) && !gx_author::is_contact(&i.op)
                || i.args.iter().any(|s| {
                    s.contains(['Z', 'V', '.'])
                        || (s.starts_with('M')
                            && s[1..]
                                .parse::<usize>()
                                .is_ok_and(|n| n >= 8000 && n != 8000 && n != 8002))
                })
        })
    {
        return Err("检测到变址、特殊标志、控制流或未覆盖的操作数，无法证明标记区独立".into());
    }
    gx_author::check_native_subset(code, &src.snapshot.cpu)?;
    let sites = usage(code, false, &src.snapshot.cpu)?;
    let mut area: Vec<_> = (base..base + 9).map(|n| format!("D{n}")).collect();
    let mut probe = Value::Null;
    if a.get("edge_device").is_some() || a.get("edge_memory").is_some() {
        let device = text(a, "edge_device")?;
        let memory = text(a, "edge_memory")?;
        let point = gx_author::point_for(device, cpu.starts_with('Q'))?;
        if !point.1 || point.0 != device || !device.starts_with(['X', 'Y', 'M']) || base > 7989 {
            return Err(
                "边沿计数需规范 X/Y/M 触点和 11 个连续空闲 D 字，末地址不超过 D7999".into(),
            );
        }
        if memory == device
            || !memory
                .strip_prefix('M')
                .and_then(|s| s.parse::<u16>().ok())
                .is_some_and(|i| i < 500 && format!("M{i}") == memory)
        {
            return Err("edge_memory 需独立的空闲 M0..M499".into());
        }
        area.extend([
            format!("D{}", base + 9),
            format!("D{}", base + 10),
            memory.to_owned(),
        ]);
        probe = json!({"device":device,"memory":memory,"rising":area[9],"falling":area[10],"heartbeat":area[8]});
    }
    for k in &area {
        if sites.contains_key(k)
            || src
                .snapshot
                .comments
                .keys()
                .any(|s| gx_author::canonical_device(s).as_ref() == Some(k))
        {
            return Err(format!("标记区 {k} 已被使用或登记"));
        }
    }
    let dest = text(a, "artifact_path")?;
    if Path::new(dest).exists() || !Path::new(dest).is_absolute() {
        return Err("artifact_path 必须是不存在的绝对新路径".into());
    }
    let preview = format!(
        "{:x}",
        Sha256::digest(
            json!([
                env!("CARGO_PKG_VERSION"),
                sha,
                area,
                probe,
                dest,
                a["installation_root"]
            ])
            .to_string()
        )
    );
    let mut out = json!({"ok":true,"status":"preview","previewId":preview,"sourceSha256":sha,"artifactPath":dest,"reserved":area,
       "physicalPlc":false,"programMatchVerified":false,"simulationOnly":true,"runContact":run,"changes":"Append eight MOV words and one INC under the run contact before END. Confirm all nine addresses are reserved, including external use. Do not download this copy to equipment."});
    if !probe.is_null() {
        out["pulseProbe"] = probe.clone();
        out["changes"] = json!(
            "仿真专用副本在 MAIN 末尾逐扫描记录双沿。确认 11 个 D 及 1 个 M 均未用于程序、通信或外部设备。禁止下载到设备。"
        );
    }
    if a["action"] == "preview" {
        return Ok(out);
    }
    if a["action"] != "build"
        || a["confirm"] != true
        || a["source_sha256"] != sha
        || a["preview_id"] != preview
    {
        return Err("先预览并传回 source_sha256、preview_id、confirm=true".into());
    }
    if !std::env::var_os("GXWORKS2_EVIDENCE_DIR").is_some_and(|p| Path::new(&p).is_absolute()) {
        return Err("构建前需设置绝对路径 GXWORKS2_EVIDENCE_DIR".into());
    }
    let mut lines: Vec<_> = code[..code.len() - 1].iter().map(|i| i.body()).collect();
    let nonce = uuid::Uuid::new_v4();
    let token = Sha256::digest(format!("{sha}/{nonce}/{marker}"));
    let mut sig = json!({});
    for i in 0..8 {
        let n = u16::from_le_bytes([token[2 * i], token[2 * i + 1]]);
        sig[&area[i]] = json!(n);
        lines.push(format!("LD {run}\nMOV K{} {}", n as i16, area[i]));
    }
    lines.push(format!("LD {run}\nINC {}", area[8]));
    if !probe.is_null() {
        let d = text(&probe, "device")?;
        let m = text(&probe, "memory")?;
        lines.push(format!(
            "LD {d}\nANI {m}\nINC {}\nLDI {d}\nAND {m}\nINC {}\nLD {d}\nOUT {m}",
            area[9], area[10]
        ));
    }
    lines.push("END".into());
    let mut req = json!({"path":dest,"template_path":a["path"],"cpu":src.snapshot.cpu,"il":lines.join("\n"),"compile_native":true,"dry_run":false,"confirm":true});
    if let Some(root) = a.get("installation_root") {
        req["installation_root"] = root.clone();
    }
    let build = tools::call("gx_build_ladder", &req)?;
    if build["ok"] != true
        || build["compiledReadback"] != true
        || build["sourceReadback"] != true
        || build["nativeProjectCompile"]["reopenStatus"] != "verified"
    {
        return Err(format!(
            "原生编译或读回未通过 {} {} {}",
            build["error"], build["validation"], build["nativeProjectCompile"]["reopenStatus"]
        ));
    }
    let copy = ladder_source(dest, "")?;
    if copy.snapshot.cpu != src.snapshot.cpu
        || copy.snapshot.instructions.len() != code.len() + if probe.is_null() { 18 } else { 26 }
        || build["sha256"] != copy.sha256
        || !selected(a, "path").is_ok_and(|p| p.sha256 == sha)
    {
        return Err("source_changed 或编译文件核验失败".into());
    }
    stage(&mut ws, "current", text(a, "path")?, src)?;
    let mut receipt = json!({"sourceSha256":sha,"artifactPath":dest,"artifactSha256":copy.sha256,"signature":sig,"heartbeat":area[8],"compiledReadback":true,"compileBackend":build["compileBackend"]});
    if !probe.is_null() {
        receipt["pulseProbe"] = probe;
    }
    context::archive_build(&ws, &mut receipt)?;
    out["status"] = "built".into();
    out["buildId"] = receipt["archiveEvidenceId"].clone();
    out["artifactSha256"] = json!(copy.sha256);
    out["compiledReadback"] = true.into();
    out["nativeProjectCompile"] = build["nativeProjectCompile"].clone();
    Ok(out)
}
