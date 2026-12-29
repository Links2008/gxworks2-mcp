//! Observations, not interpolation. Missing cells never inherit earlier values.
use super::*;
use gx_author::point_for;
fn layout(q: bool, name: &str, kind: Option<&str>) -> Result<(String, i64, i64, Option<String>)> {
    if q {
        gx_author::q_layout(name, kind)
    } else {
        gx_author::sample_layout(name, kind)
    }
}
use std::collections::BTreeMap;

type Values = BTreeMap<String, Option<i64>>;
struct Frame {
    at: f64,
    step: Option<u64>,
    values: Values,
    types: BTreeMap<String, String>,
}
fn add(q: bool, values: &mut Values, name: &str, value: Option<i64>) -> Result<()> {
    let (k, _, lo, hi) = point_for(name, q)?;
    if value.is_some_and(|v| v < lo || v > hi) {
        return Err(format!("{name} 采样值越界"));
    }
    if values.insert(k, value).is_some() {
        return Err(format!("重复采样地址 {name}"));
    }
    Ok(())
}
fn import(q: bool, args: &Value, hash: &str) -> Result<Vec<Frame>> {
    let mut rows = vec![];
    match (args.get("csv"), args.get("recording")) {
        (Some(csv), None) => {
            let data = gx_author::csvio::sample_rows(csv.as_str().ok_or("请传 CSV 文本")?)?;
            let header = data.first().ok_or("缺少表头")?;
            if !matches!(
                header.first().map(|s| s.to_lowercase()).as_deref(),
                Some("atms" | "time_ms")
            ) || header.len() < 2
            {
                return Err("首列须为 atMs 或 time_ms，其后为软元件列".into());
            }
            for (i, row) in data.iter().enumerate().skip(1) {
                let at = row[0]
                    .parse::<f64>()
                    .map_err(|_| format!("第 {i} 帧时间无效"))?;
                let mut values = Values::new();
                for (name, raw) in header.iter().zip(row).skip(1) {
                    let value = if raw.is_empty() {
                        None
                    } else {
                        Some(
                            raw.parse::<i64>()
                                .map_err(|_| format!("第 {i} 帧 {name} 不是整数"))?,
                        )
                    };
                    add(q, &mut values, name, value)?;
                }
                rows.push(Frame {
                    at,
                    step: None,
                    types: BTreeMap::new(),
                    values,
                });
            }
        }
        (None, Some(recording)) => {
            if let Some(v) = recording.get("sourceSha256") {
                if !v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(hash)) {
                    return Err("source_changed: 记录与工程不匹配".into());
                }
            }
            let timeline = recording["timeline"]
                .as_array()
                .ok_or("recording 缺少 timeline")?;
            if timeline.len() > 4096 {
                return Err("最多 4096 帧".into());
            }
            for r in timeline {
                let at = r["atMs"].as_f64().ok_or("atMs 必须是毫秒数")?;
                let raw = r["values"].as_object().ok_or("每帧需要 values")?;
                if raw.len() > 256 {
                    return Err("每帧最多 256 点".into());
                }
                let step = r
                    .get("step")
                    .map(|v| v.as_u64().ok_or("step 必须为非负整数"))
                    .transpose()?;
                // Older archives store types only in scenario.steps (zero-based).
                let scenario = step
                    .and_then(|n| usize::try_from(n).ok())
                    .and_then(|n| recording["scenario"]["steps"].get(n))
                    .and_then(|s| s.get("types"))
                    .filter(|v| !v.is_null());
                let local = r.get("types").filter(|v| !v.is_null());
                if local.zip(scenario).is_some_and(|(a, b)| a != b) {
                    return Err("记录帧与仿真步骤的数据类型冲突".into());
                }
                let specified = local
                    .or(scenario)
                    .map(|v| v.as_object().ok_or("types 需要地址类型表"))
                    .transpose()?;
                if specified.is_some_and(|t| t.keys().any(|name| !raw.contains_key(name))) {
                    return Err("types 只能指定本帧采样地址".into());
                }
                let mut types = BTreeMap::new();
                let mut values = Values::new();
                let mut occupied = BTreeSet::new();
                for (name, v) in raw {
                    let kind = specified
                        .and_then(|t| t.get(name))
                        .map(|t| t.as_str().ok_or("采样类型必须为字符串"))
                        .transpose()?;
                    let (k, lo, hi, high) = layout(q, name, kind)?;
                    if !occupied.insert(k.clone()) || high.is_some_and(|h| !occupied.insert(h)) {
                        return Err(format!("重复或重叠的采样地址 {name}"));
                    }
                    if let Some(kind) = kind {
                        types.insert(k.clone(), kind.to_owned());
                    }
                    let value = if v.is_null() {
                        None
                    } else {
                        Some(
                            v.as_i64()
                                .filter(|n| (lo..=hi).contains(n))
                                .ok_or_else(|| format!("{name} 采样值越界或不是整数"))?,
                        )
                    };
                    values.insert(k, value);
                }
                rows.push(Frame {
                    at,
                    step,
                    values,
                    types,
                });
            }
        }
        _ => return Err("请在 csv 和 recording 中选择一种记录来源".into()),
    }
    if rows.is_empty() {
        return Err("缺少采样帧".into());
    }
    if rows
        .iter()
        .any(|r| !r.at.is_finite() || r.at < 0.0 || r.at > 9_007_199_254_740_991.0)
        || rows.windows(2).any(|p| p[0].at > p[1].at)
    {
        return Err("时间须为非负且非递减的毫秒数，禁止重排缺失时序".into());
    }
    Ok(rows)
}
pub(super) fn run(scan: &mut Scan, args: &Value) -> Result<Value> {
    analyze(scan, args, false)
}
pub(super) fn analyze(scan: &mut Scan, args: &Value, chart: bool) -> Result<Value> {
    let (start, limit) = page_settings(args)?;
    let q = scan.project.cpu.starts_with('Q');
    let (device, bit, _, _) = point_for(required(args, "device")?, q)?;
    let expected = args
        .get("expected")
        .map(|v| v.as_i64().ok_or("期望值必须为整数"))
        .transpose()?;
    let archive = args["archive"] == true;
    let id = optional_str(args, "recording_id")?;
    let program = optional_str(args, "program")?
        .or(args["recording"]["program"].as_str())
        .unwrap_or("");
    if archive {
        required(args, "source_sha256")?;
        if let Some(name) = args["recording"]["program"].as_str() {
            if name != program {
                return Err("录制块与指定程序不同".into());
            }
        }
    }
    let mut payload = if let Some(id) = id {
        if archive || args.get("csv").is_some() || args.get("recording").is_some() {
            return Err("recording_id 不能与新记录或归档请求混用".into());
        }
        let ws = super::context::evidence_session(scan, program)?;
        gx_author::context::restore_record(&ws, id)?
    } else {
        let mut data = json!({});
        for k in ["csv", "recording"] {
            if let Some(v) = args.get(k) {
                data[k] = v.clone();
            }
        }
        data
    };
    let rows = import(q, &payload, &scan.project.fingerprint)?;
    let keys: BTreeSet<_> = rows.iter().flat_map(|r| r.values.keys().cloned()).collect();
    if !keys.contains(&device) || keys.len() > 256 {
        return Err("目标未记录或地址总数超过 256".into());
    }
    if let Some(expected) = expected {
        for row in rows.iter().filter(|r| r.values.contains_key(&device)) {
            let (_, lo, hi, _) = layout(q, &device, row.types.get(&device).map(String::as_str))?;
            if !(lo..=hi).contains(&expected) {
                return Err("期望值越界".into());
            }
        }
    }
    let rec = &payload["recording"];
    let source_truncated = rec["timelineTruncated"] == true;
    let compressed = rec.is_object() && rec["changeOnly"] != false;
    let explicit = args
        .get("max_gap_ms")
        .map(|v| {
            v.as_f64()
                .filter(|x| *x > 0.0)
                .ok_or("max_gap_ms 必须为正数")
        })
        .transpose()?;
    let declared = rec["sampleIntervalMs"]
        .as_f64()
        .filter(|x| *x > 0.0 && *x <= 9e15);
    // An event timeline has no per-frame sample clock. Exclude ties from cadence.
    let mut intervals = vec![];
    if !compressed {
        intervals.extend(
            rows.windows(2)
                .map(|w| w[1].at - w[0].at)
                .filter(|v| *v > 0.0),
        );
        intervals.sort_by(f64::total_cmp);
    }
    let n = intervals.len();
    let median = (n >= 3).then(|| (intervals[(n - 1) / 2] + intervals[n / 2]) / 2.);
    let nominal = declared.or(median);
    // Requested period and actual cadence answer different questions. Preserve
    // the requested-period overrun count even if scheduling is uniformly slow.
    let slow = declared.zip(median).is_some_and(|(d, m)| {
        n >= 7
            && m > d * 1.1
            && intervals
                .iter()
                .filter(|&&dt| (dt - m).abs() <= 0.25 * m)
                .count()
                * 3
                >= n * 2
    });
    let effective = if slow { median } else { nominal };
    let overruns = declared
        .filter(|_| n > 0)
        .map(|d| intervals.iter().filter(|&&x| x > 1.5 * d).count());
    let threshold = explicit.or_else(|| effective.map(|p| p * 1.5));
    let method = if explicit.is_some() {
        "explicit"
    } else if slow {
        "observed_cadence"
    } else if declared.is_some() {
        "recorded_interval"
    } else if median.is_some() {
        "median"
    } else {
        "unavailable"
    };
    let measured = intervals.last().copied();
    let recorded = rec["maxSampleGapMs"].as_f64().filter(|x| *x >= 0.);
    let max_sample_gap = measured.into_iter().chain(recorded).reduce(f64::max);
    let sample_gap_warning = threshold.zip(max_sample_gap).is_some_and(|(t, g)| g > t);
    let unknown = compressed || threshold.is_none() || n == 0;
    let val = |i: usize, k: &str| rows[i].values.get(k).copied().flatten();
    let tied = |i: usize| {
        i > 0 && rows[i - 1].at == rows[i].at || i + 1 < rows.len() && rows[i + 1].at == rows[i].at
    };
    let gap = |i: usize| {
        i > 0 && !compressed && threshold.is_some_and(|t| rows[i].at - rows[i - 1].at > t)
    };
    let mut missing_frames = 0;
    let mut ties = 0;
    let mut gaps = 0;
    let mut pulses = 0;
    let mut first = None;
    let mut type_changes = 0;
    let mut target_samples = 0;
    let mut mismatches = 0;
    let mut frames = vec![];
    for (i, r) in rows.iter().enumerate() {
        let target = val(i, &device);
        target_samples += usize::from(target.is_some());
        let mismatch = target.zip(expected).map(|(v, e)| v != e);
        if mismatch == Some(true) {
            mismatches += 1;
            first.get_or_insert(i);
        }
        let missing: Vec<_> = keys.iter().filter(|k| val(i, k).is_none()).collect();
        missing_frames += usize::from(!missing.is_empty());
        gaps += usize::from(gap(i));
        ties += usize::from(tied(i));
        let mut brief = vec![];
        let show = i >= start && frames.len() < limit;
        let mut changes = vec![];
        if i > 0 {
            for key in &keys {
                let Some((before, now)) = val(i - 1, key).zip(val(i, key)) else {
                    continue;
                };
                if rows[i - 1].types.get(key) != r.types.get(key) {
                    type_changes += 1;
                    continue;
                }
                if before == now {
                    continue;
                }
                if show {
                    changes.push(json!({"device":key,"from":before,"to":now}));
                }
                if i + 1 < rows.len()
                    && val(i + 1, key) == Some(before)
                    && rows[i + 1].types.get(key) == r.types.get(key)
                    && point_for(key, q)?.1
                {
                    pulses += 1;
                    let mut reasons = vec![];
                    if compressed {
                        reasons.push("change_only");
                    } else if unknown {
                        reasons.push("insufficient_data");
                    }
                    if slow {
                        reasons.push("slow_sampling");
                    }
                    if source_truncated {
                        reasons.push("source_truncated");
                    }
                    if gap(i) || gap(i + 1) || sample_gap_warning {
                        reasons.push("sample_gap");
                    }
                    if tied(i - 1) || tied(i) || tied(i + 1) {
                        reasons.push("timestamp_tie");
                    }
                    brief.push(json!({"device":key,"observedValue":now,"windowMs":[rows[i-1].at,rows[i+1].at],
                        "uncertain":!reasons.is_empty(),"uncertaintyReasons":reasons,"durationVerified":false}));
                }
            }
        }
        if show {
            frames.push(json!({"frame":i,"atMs":r.at,"step":r.step,"actual":target,"mismatch":mismatch,
                "missing":missing,"changes":changes,"singleFrameExcursions":brief,"gapBefore":gap(i),"sameTimestamp":tied(i)}));
        }
    }
    let focus = crate::index(args, "frame", first.unwrap_or(0))?;
    let row = rows.get(focus).ok_or("frame 超出记录范围")?;
    let values: BTreeMap<_, _> = row.values.iter().filter(|(_, v)| v.is_some()).collect();
    let mut out = scan.summary();
    out["physicalPlc"] = false.into();
    out["programMatchVerified"] = false.into();
    out["device"] = json!(device);
    out["expected"] = json!(expected);
    out["source"] = json!(if compressed {
        "recorded_changes"
    } else if rec.is_object() {
        "sampled_window"
    } else {
        "csv"
    });
    out["frames"] = json!(frames);
    out["firstObservedMismatch"]=first.map(|i|json!({"frame":i,"atMs":rows[i].at,"actual":val(i,&device),"sameTimestamp":tied(i)})).unwrap_or_default();
    let gap_windows: Vec<_> = (1..rows.len())
        .filter(|&i| gap(i))
        .take(64)
        .map(|i| {
            json!({
                "beforeFrame":i-1,"afterFrame":i,"startMs":rows[i-1].at,"endMs":rows[i].at,
                "durationMs":rows[i].at-rows[i-1].at
            })
        })
        .collect();
    let status = if compressed {
        "change_only"
    } else if gaps > 0 {
        "gaps_detected"
    } else if sample_gap_warning {
        "reported_gap"
    } else if unknown {
        "insufficient_data"
    } else {
        "no_gap_observed"
    };
    // Preserve separately reported PLC observations, never fabricate intermediate levels.
    for key in ["edgeCounts", "triggerEvidence", "timing"] {
        if let Some(value) = rec.get(key) {
            out[key] = value.clone();
        }
    }
    out["quality"] = json!({"gapAssessment":status,"thresholdSource":method,
        "nominalIntervalMs":nominal,"requestedIntervalMs":declared,"effectiveIntervalMs":effective,
        "cadenceSlowerThanRequested":slow,"requestedPeriodOverruns":overruns,"medianIntervalMs":median,"measuredMaxGapMs":measured,
        "gapWindows":gap_windows,"gapWindowsTruncated":gaps>64,
        "targetSamples":target_samples,"framesWithMissingValues":missing_frames,
        "framesWithEqualTimes":ties,"gaps":gaps,"maxGapThresholdMs":threshold,"sourceTruncated":source_truncated,
        "maxSampleGapMs":max_sample_gap,"sampleGapWarning":sample_gap_warning,"changeOnly":compressed,
        "typeChanges":type_changes,"orderUncertain":slow||unknown||type_changes>0||ties>0||gaps>0||missing_frames>0||source_truncated||sample_gap_warning,
        "continuousCoverageVerified":false});
    out["observedMismatchCount"] = json!(mismatches);
    out["singleFrameExcursionCount"] = json!(pulses);
    out["focus"] = json!({"frame":focus,"atMs":row.at,"values":values,"sameTimestamp":tied(focus)});
    let types: BTreeMap<_, _> = row
        .types
        .iter()
        .filter(|(k, _)| values.contains_key(*k))
        .collect();
    out["focus"]["types"] = json!(types);
    if bit
        && device.starts_with(['Y', 'M'])
        && val(focus, &device) == Some(0)
        && expected != Some(0)
        && gx_author::native_fx_group(&scan.project.cpu).is_some()
    {
        let diag = fault::run(
            scan,
            &json!({"device":device,"snapshot":values,"snapshot_types":types}),
        )?;
        out["focus"]["diagnosis"] = json!({"status":diag["status"],"trace":diag["trace"],"missingDevices":diag["missingDevices"],
            "candidates":diag["candidates"],"nextChecks":diag["nextChecks"],"stops":diag["stops"],"truncated":diag["truncated"]});
    }
    out["limitations"] = json!([
        "默认门限为参考周期的 1.5 倍。稳定偏慢时用实测中位数定位局部缺口，另报原周期超限次数。稀疏、变化帧和未知周期无法排除漏采。",
        "首次观测偏差不等于故障起点。空值不补零，同一时间戳不推断先后。",
        "单帧变化只给出观察窗口，不能推算实际脉宽。仅记录变化的时间线不能用帧间隔推断采样间隔。"
    ]);
    out["recordingSha256"] = json!(crate::project::sha(payload.to_string().as_bytes()));
    if chart {
        let mut channels = vec![device.clone()];
        if let Some(list) = args["devices"].as_array() {
            for raw in list {
                let key = point_for(raw.as_str().ok_or("需要地址名称")?, q)?.0;
                if !keys.contains(&key) {
                    return Err(format!("{key} 未记录"));
                }
                if !channels.contains(&key) {
                    channels.push(key);
                }
            }
        } else {
            channels.extend(keys.iter().filter(|s| **s != device).cloned());
        }
        if channels.len() > 64 {
            return Err("请用 devices 选择最多 64 条信号（含目标）".into());
        }
        let times: Vec<_> = rows.iter().map(|r| r.at).collect();
        let comments = scan.project.comments();
        let mut series = vec![];
        for key in channels {
            let values: Vec<_> = (0..rows.len()).map(|i| val(i, &key)).collect();
            let breaks: Vec<_> = (1..rows.len())
                .filter(|&i| rows[i].types.get(&key) != rows[i - 1].types.get(&key))
                .collect();
            series.push(
                json!({"key":key,"bit":point_for(&key,q)?.1,"comment":comments["comments"][&key],
                "values":values,"typeChanges":breaks}),
            );
        }
        let trigger = rec["triggerIndex"]
            .as_u64()
            .filter(|&i| i < rows.len() as u64);
        let gaps: Vec<_> = (1..rows.len()).filter(|&i| gap(i)).collect();
        let scan_edges: Vec<_> = rec["timeline"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| {
                let e = &row["scanEdges"];
                json!([
                    e["rising"].as_u64().unwrap_or(0),
                    e["falling"].as_u64().unwrap_or(0)
                ])
            })
            .collect();
        return Ok(
            json!({"sourceSha256":out["sourceSha256"],"recordingSha256":out["recordingSha256"],
            "source":out["source"],"quality":out["quality"],"firstObservedMismatch":out["firstObservedMismatch"],
            "edgeCounts":rec["edgeCounts"],"triggerEvidence":rec["triggerEvidence"],"timing":rec["timing"],"scanEdges":scan_edges,
            "expected":expected,"device":device,"trigger":trigger,"series":series,"time":times,"gaps":gaps,
            "steps":rows.iter().map(|r|r.step).collect::<Vec<_>>() }),
        );
    }
    if archive {
        let ws = super::context::evidence_session(scan, program)?;
        gx_author::context::archive_record(&ws, &mut payload)?;
        out["recordingId"] = payload["archiveEvidenceId"].clone();
        out["persisted"] = json!(true);
        out["readOnly"] = json!(false);
    } else if let Some(id) = id {
        out["recordingId"] = json!(id);
    }
    out["projectModified"] = json!(false);
    page(&mut out, rows.len(), start, limit);
    Ok(out)
}
