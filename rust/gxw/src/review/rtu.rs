//! Passive Modbus RTU analysis. One time-ordered, half-duplex channel per call.
//! Modbus application protocol V1.1b3 §§6–7 and Serial Line V1.02 §§2.3–2.5.
use super::*;
use std::collections::BTreeMap;
fn decode(raw: &str) -> Result<Vec<u8>> {
    if raw.len() > 1536 {
        return Err("单帧文本过长".into());
    }
    let digits: Vec<_> = raw.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    if digits.is_empty()
        || digits.len() % 2 != 0
        || digits.len() > 512
        || !digits.iter().all(u8::is_ascii_hexdigit)
    {
        return Err("hex 需要 1..256 个十六进制字节".into());
    }
    Ok(digits
        .chunks_exact(2)
        .map(|s| u8::from_str_radix(std::str::from_utf8(s).unwrap(), 16).unwrap())
        .collect())
}
fn checksum(bytes: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for &byte in bytes {
        crc ^= byte as u16;
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 1 { 0xa001 } else { 0 };
        }
    }
    crc
}
fn word(b: &[u8]) -> u32 {
    u16::from_be_bytes([b[0], b[1]]) as u32
}
fn number(v: &Value) -> Option<u32> {
    let s = v.as_str()?;
    if let Some(h) = s.strip_prefix('H') {
        u32::from_str_radix(h, 16).ok()
    } else {
        s.strip_prefix('K')?.parse().ok()
    }
}
fn exception(code: u8) -> &'static str {
    match code {
        1 => "功能码不支持，核对设备支持表和工作模式",
        2 => "数据地址无效，核对零基起点、长度和从站地址范围",
        3 => "数据值无效，核对数量和字段格式",
        4 => "从站处理故障，检查从站诊断记录",
        5 => "从站已确认，处理尚未完成",
        6 => "从站忙，核对轮询间隔和处理时间",
        8 => "存储器奇偶校验错误",
        10 => "网关路径不可用",
        11 => "网关目标设备未响应",
        _ => "未识别的异常码，核对从站手册",
    }
}
fn check_request(p: &[u8]) -> Option<&'static str> {
    if !matches!(p[1], 1..=6 | 15 | 16) {
        return Some("unsupported_function");
    }
    if p.len() < 6 {
        return Some("request_length");
    }
    let n = word(&p[4..]);
    let max = match p[1] {
        1 | 2 => 2000,
        3 | 4 => 125,
        15 => 1968,
        16 => 123,
        _ => 0,
    };
    if p[0] == 0 && p[1] <= 4 {
        return Some("broadcast_read");
    }
    if max > 0 && (!(1..=max).contains(&n) || word(&p[2..]) + n > 65536) {
        return Some("request_range");
    }
    if p[1] == 5 && !matches!(n, 0 | 0xff00) {
        return Some("coil_value");
    }
    if matches!(p[1], 15 | 16) {
        let bytes = if p[1] == 15 { n.div_ceil(8) } else { n * 2 } as usize;
        if p.len() != 7 + bytes || p[6] as usize != bytes {
            return Some("request_byte_count");
        }
    } else if p.len() != 6 {
        return Some("request_length");
    }
    None
}
struct Pending {
    index: usize,
    at: f64,
    request: Vec<u8>,
    row: usize,
    disputed: bool,
}
fn check_reply(p: &[u8], tx: &[u8]) -> Option<&'static str> {
    if p[1] & 128 != 0 {
        return (p.len() != 3).then_some("exception_length");
    }
    if p[1] <= 4 {
        let n = word(&tx[4..]);
        let size = if p[1] <= 2 { n.div_ceil(8) } else { n * 2 } as usize;
        if p.len() != size + 3 || p[2] as usize != size {
            return Some("response_byte_count");
        }
        // FC01/02 pack the first point in the least significant bit.
        if p[1] <= 2 && !n.is_multiple_of(8) && p[size + 2] >> (n % 8) != 0 {
            return Some("response_padding");
        }
    } else if p != &tx[..6] {
        return Some("echo_mismatch");
    }
    None
}
fn timestamp(v: &Value) -> Result<f64> {
    v.as_f64()
        .filter(|x| (0.0..=9e15).contains(x))
        .ok_or_else(|| "时间戳必须为非负毫秒数".into())
}
pub(super) fn run(scan: &mut Scan, args: &Value) -> Result<Value> {
    let frames = args["frames"]
        .as_array()
        .filter(|f| (1..=4096).contains(&f.len()))
        .ok_or("需要 1..4096 条 RTU 帧")?;
    let timeout = args["timeout_ms"]
        .as_u64()
        .filter(|x| *x > 0)
        .ok_or("缺少正整数 timeout_ms")? as f64;
    let max_poll = args.get("max_poll_ms").map(timestamp).transpose()?;
    let mut stations = BTreeSet::new();
    for s in args["stations"].as_array().into_iter().flatten() {
        stations.insert(
            s.as_u64()
                .filter(|v| (1..=247).contains(v))
                .ok_or("站号应为 1..247")? as u8,
        );
    }
    let mut review = comm::run(scan, &json!({"limit":200}))?;
    let entries = review["entries"].take();
    let rules: Vec<_> = entries
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["detail"]["kind"] == "modbus")
        .collect();
    let timeouts: Vec<_> = entries
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["detail"]["modbusRoleCandidate"] == "slave_response_timeout")
        .collect();
    // A timeout does not eliminate a late reply. Keep unanswered requests
    // in this bounded capture until there is a unique, compatible response.
    let mut pending: Vec<Pending> = vec![];
    let mut retries = 0;
    let mut ambiguous = 0;
    let mut associations_cut = false;
    let mut latest_tx = None;
    let mut findings = vec![];
    let mut results: Vec<Value> = vec![];
    let mut polls: BTreeMap<u8, Vec<f64>> = BTreeMap::new();
    let mut last = 0.;
    let mut normal = 0;
    let mut broadcasts = 0;
    for (i, f) in frames.iter().enumerate() {
        let at = timestamp(&f["at_ms"])?;
        if at < last {
            return Err(format!("第 {i} 帧时间倒序"));
        }
        let tx = match f["direction"].as_str() {
            Some("tx") => true,
            Some("rx") => false,
            _ => return Err(format!("第 {i} 帧 direction 需要 tx 或 rx")),
        };
        let b = decode(required(f, "hex")?).map_err(|e| format!("第 {i} 帧 {e}"))?;
        let mut flag = |code: &str, detail: Value| {
            findings.push(json!({"frame":i,"atMs":at,"code":code,"detail":detail}))
        };
        if i > 0 && at == last {
            flag("timestamp_tie", json!(i - 1));
        }
        last = at;
        if b.len() < 4 {
            flag("truncated_frame", json!(b.len()));
            continue;
        }
        let p = &b[..b.len() - 2];
        let station = p[0];
        let func = p[1];
        let crc = checksum(p).to_le_bytes();
        if b[p.len()..] != crc {
            flag(
                "bad_crc",
                json!({"expectedBytes":crc,"actualBytes":&b[p.len()..]}),
            );
            continue;
        }
        if station > 247 || (!tx && station == 0) {
            flag("invalid_station", json!(station));
            continue;
        }
        if tx {
            if let Some(code) = check_request(p) {
                flag(code, json!(p));
                continue;
            }
            if let Some(old) = pending
                .last()
                .filter(|q| !q.disputed && at - q.at < timeout)
            {
                flag(
                    "overlapping_request",
                    json!({"request":old.index,"elapsedMs":at-old.at}),
                );
            }
            let retry = pending.iter().rev().find(|q| q.request == p);
            if retry.is_some() {
                retries += 1;
            }
            let start = word(&p[2..]);
            let arg = word(&p[4..]);
            let hits:Vec<_>=rules.iter().filter(|r|{
                let d=&r["detail"];d["station"]==station && d["function"]==func && number(&d["addressOperand"])==Some(start)
                    && (matches!(func,5|6)||number(&d["countOrData"])==Some(arg))
            }).map(|r|json!({"block":r["block"],"line":r["line"],"instruction":r["instruction"],"condition":r["condition"]})).take(8).collect();
            if hits.is_empty() {
                flag(
                    "no_static_match",
                    json!({"station":station,"function":func,"address":start,"operand":arg}),
                );
            }
            if station == 0 {
                broadcasts += 1;
                results.push(json!({"tx":i,"status":"broadcast","matches":hits}));
                continue;
            }
            if !stations.is_empty() && !stations.contains(&station) {
                flag("unexpected_station", json!(station));
            }
            let times = polls.entry(station).or_default();
            if let Some(&prev) = times.last() {
                if max_poll.is_some_and(|max| at - prev > max) {
                    flag("poll_gap", json!({"station":station,"intervalMs":at-prev}));
                }
            }
            times.push(at);
            results.push(json!({"tx":i,"station":station,"function":func,"address":start,"operand":arg,"matches":hits,"status":"unanswered"}));
            let row = results.len() - 1;
            if let Some(q) = retry {
                results[row]["possibleRetryOf"] = json!(q.index);
                results[row]["retryAfterMs"] = json!(at - q.at);
            }
            latest_tx = Some(i);
            pending.push(Pending {
                index: i,
                at,
                request: p.to_vec(),
                row,
                disputed: false,
            });
        } else {
            let Some(last_request) = pending.last() else {
                flag("orphan_response", json!(station));
                continue;
            };
            let mut candidates = vec![];
            let mut diagnostic = ("station_mismatch", last_request.index);
            for (slot, q) in pending.iter().enumerate() {
                if station != q.request[0] {
                    continue;
                }
                if func & 0x7f != q.request[1] {
                    if diagnostic.0 == "station_mismatch" {
                        diagnostic = ("function_mismatch", q.index)
                    }
                    continue;
                }
                if let Some(code) = check_reply(p, &q.request) {
                    diagnostic = (code, q.index);
                    continue;
                }
                candidates.push(slot);
            }
            if candidates.is_empty() {
                flag(
                    diagnostic.0,
                    json!({"tx":diagnostic.1,"station":station,"function":func}),
                );
                continue;
            }
            if candidates.len() > 1 || pending[candidates[0]].disputed {
                ambiguous += 1;
                let mut possible = vec![];
                for &slot in &candidates {
                    let q = &mut pending[slot];
                    if !q.disputed {
                        results[q.row]["status"] = "ambiguous".into();
                        results[q.row]["firstPossibleRx"] = json!(i);
                        results[q.row]["firstPossibleAfterDeadline"] = json!(at - q.at > timeout);
                    }
                    q.disputed = true;
                    if possible.len() < 16 {
                        possible
                            .push(json!({"tx":q.index,"elapsedMs":at-q.at,"late":at-q.at>timeout}));
                    }
                }
                associations_cut |= possible.len() < candidates.len();
                flag(
                    "ambiguous_response",
                    json!({"station":station,"function":func,"candidateCount":candidates.len(),
                    "candidates":possible,"candidatesTruncated":possible.len()<candidates.len()}),
                );
                if func & 128 != 0 {
                    flag(
                        "exception",
                        json!({"station":station,"exceptionCode":p[2],"check":exception(p[2]),"assignment":"ambiguous"}),
                    );
                }
                continue;
            }
            let old = pending.remove(candidates[0]);
            let dt = at - old.at;
            let result = &mut results[old.row];
            result["rx"] = json!(i);
            result["elapsedMs"] = json!(dt);
            let reordered = latest_tx != Some(old.index);
            if reordered {
                flag(
                    "out_of_order_response",
                    json!({"tx":old.index,"latestTx":latest_tx,"elapsedMs":dt}),
                );
            }
            if dt > timeout {
                flag("late_response", json!({"tx":old.index,"elapsedMs":dt}));
            }
            if func & 128 != 0 {
                result["status"] = "exception".into();
                result["exceptionCode"] = json!(p[2]);
                flag(
                    "exception",
                    json!({"tx":old.index,"station":station,"exceptionCode":p[2],"check":exception(p[2])}),
                );
            } else {
                result["status"] = json!(if dt > timeout {
                    "late"
                } else if reordered {
                    "out_of_order"
                } else if dt == 0. {
                    "timestamp_uncertain"
                } else {
                    "normal"
                });
                if dt > 0. && dt <= timeout && !reordered {
                    normal += 1;
                }
                if matches!(func, 3 | 4) {
                    result["words"] = json!(p[3..].chunks_exact(2).map(word).collect::<Vec<_>>());
                }
            }
        }
    }
    let end = args
        .get("end_ms")
        .map(timestamp)
        .transpose()?
        .unwrap_or(last);
    if end < last {
        return Err("end_ms 不能早于末帧".into());
    }
    for old in pending {
        if old.disputed {
            continue;
        }
        let code = if end - old.at >= timeout {
            "timeout"
        } else {
            "incomplete_window"
        };
        findings.push(json!({"frame":old.index,"code":code,"observedMs":end-old.at}));
        results[old.row]["status"] = json!(code);
    }
    for station in &stations {
        if !polls.contains_key(station) {
            findings.push(json!({"code":"station_not_polled","station":station}));
        }
    }
    let stats:Vec<_>=polls.into_iter().map(|(s,times)|{
        let gaps:Vec<_>=times.windows(2).map(|p|p[1]-p[0]).collect();
        json!({"station":s,"requests":times.len(),"maxIntervalMs":gaps.iter().copied().reduce(f64::max),
        "minIntervalMs":gaps.iter().copied().reduce(f64::min)})
    }).collect();
    let mut counts = BTreeMap::new();
    for v in &findings {
        *counts.entry(v["code"].as_str().unwrap()).or_insert(0usize) += 1;
    }
    let mut out = scan.summary();
    out["frameCount"] = json!(frames.len());
    out["timeoutMs"] = json!(timeout);
    out["normalResponses"] = json!(normal);
    out["possibleRetries"] = json!(retries);
    out["ambiguousResponses"] = json!(ambiguous);
    out["correlationUncertain"] = json!(
        ambiguous > 0
            || counts.contains_key("timestamp_tie")
            || counts.contains_key("out_of_order_response")
    );
    out["broadcasts"] = json!(broadcasts);
    out["polling"] = json!(stats);
    out["findingCounts"] = json!(counts);
    out["transactions"] = json!(&results[..results.len().min(200)]);
    out["findings"] = json!(&findings[..findings.len().min(200)]);
    out["timeoutCandidates"] = json!(timeouts);
    out["truncated"] = json!(
        associations_cut
            || results.len() > 200
            || findings.len() > 200
            || review["nextStart"].is_number()
    );
    out["physicalPlc"] = false.into();
    out["runtimeVerified"] = false.into();
    out["captureSha256"] = json!(crate::project::sha(args["frames"].to_string().as_bytes()));
    out["limitations"]=json!(["单通道 RTU，超时后仍保留未决请求。重复请求可能是重试或周期轮询，歧义保留到本段结尾。只统计能唯一匹配的正常应答。轮询间隔按相邻有效请求统计。",
        "项目匹配只比较 ADPRW 常量，D8409/D8429 为静态候选，不代表实际门限。未打开串口，未核验现场设备。"]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bit_reads_require_zero_padding_only_in_the_final_byte() {
        for fc in [1, 2] {
            for count in [1u8, 7, 8, 9, 15, 16] {
                let tx = [2, fc, 0, 0, 0, count];
                let size = count.div_ceil(8);
                let mut rx = vec![2, fc, size];
                rx.resize(3 + size as usize, 0xff);
                if !count.is_multiple_of(8) {
                    assert_eq!(check_reply(&rx, &tx), Some("response_padding"));
                    *rx.last_mut().unwrap() = (1 << (count % 8)) - 1;
                }
                assert_eq!(check_reply(&rx, &tx), None);
            }
        }
    }
    #[test]
    fn known_rtu() {
        assert_eq!(checksum(&[1, 3, 0, 0, 0, 10]).to_le_bytes(), [0xc5, 0xcd]);
        assert_eq!(check_request(&[0, 3, 0, 0, 0, 1]), Some("broadcast_read"));
        assert_eq!(check_request(&[2, 16, 0, 0, 0, 2, 4, 0, 1, 0, 2]), None);
        assert_eq!(
            check_reply(&[2, 3, 4], &[2, 3, 0, 1, 0, 2]),
            Some("response_byte_count")
        );
        assert_eq!(
            check_reply(&[2, 6, 0, 0, 0, 4], &[2, 6, 0, 0, 0, 2]),
            Some("echo_mismatch")
        );
        assert_eq!(check_request(&[2, 5, 0, 0, 1, 1]), Some("coil_value"));
    }
}
