//! Static FX3U communication review. Instruction roles: JY997D16601,
//! MODBUS serial format and ADPRW parameters: JY997D26201 §§6.2 and 8.3.
use super::{index::Index, *};
use gx_author::{canonical_device, fx, Instruction};
use std::collections::BTreeMap;

fn literal(raw: &str) -> Option<i64> {
    if let Some(h) = raw.strip_prefix('H') {
        i64::from_str_radix(h, 16).ok()
    } else {
        raw.strip_prefix('K')?.parse().ok()
    }
}
fn format_word(raw: i64) -> Value {
    let word = raw as u16;
    let baud = match (word >> 4) & 15 {
        3 => 300,
        4 => 600,
        5 => 1200,
        6 => 2400,
        7 => 4800,
        8 => 9600,
        9 => 19200,
        10 => 38400,
        11 => 57600,
        13 => 115200,
        _ => 0,
    };
    json!({"baud":(baud>0).then_some(baud),"parity":match (word>>1)&3{0=>"none",1=>"odd",3=>"even",_=>"reserved"},
        "dataBits":7+(word&1),"stopBits":1+((word>>3)&1),"interface":if word&0x1000!=0{"RS485"}else{"RS232C"},"reservedBits":word&0xef00})
}
fn role(register: &str) -> Option<&'static str> {
    match register {
        "D8400" | "D8420" => Some("serial_format"),
        "D8401" | "D8421" => Some("protocol_setting"),
        "D8409" | "D8429" => Some("slave_response_timeout"),
        "D8411" | "D8431" => Some("message_delay"),
        "D8414" | "D8434" => Some("slave_address"),
        _ => None,
    }
}
fn issue(list: &mut Vec<Value>, code: &str, detail: Value) {
    list.push(json!({"code":code,"detail":detail}));
}
fn check_station(a: &[String], args: &Value, w: &mut Vec<Value>, inverter: bool) -> Option<i64> {
    let station = literal(&a[0]);
    if let Some(v) = station {
        if inverter && !(0..=31).contains(&v) {
            issue(w, "inverter_station_range", json!(v))
        }
        if !inverter && v == 0 {
            issue(w, "broadcast_review", json!(v))
        }
        if args["stations"]
            .as_array()
            .is_some_and(|s| !s.contains(&json!(v)))
        {
            issue(w, "station_not_listed", json!(v));
        }
    } else {
        issue(w, "dynamic_station", json!(a[0]))
    }
    station
}
fn request(ins: &Instruction, args: &Value, w: &mut Vec<Value>) -> Option<Value> {
    let a = &ins.args;
    let op = fx::base(&ins.op);
    match op {
        "FROM" | "TO" | "DFROM" | "DTO" if a.len() == 4 => {
            let count = fx::block_count(ins);
            let width = if op.starts_with('D') { 2 } else { 1 };
            if count.is_none() {
                issue(w, "unresolved_transfer_size", json!(a[3]))
            }
            if literal(&a[0]).is_none() || literal(&a[1]).is_none() {
                issue(w, "dynamic_module_address", json!([a[0], a[1]]))
            }
            Some(
                json!({"kind":"module_buffer","direction":if op.ends_with("FROM"){"module_to_plc"}else{"plc_to_module"},
                "module":a[0],"bufferAddress":a[1],"plcOperand":a[2],"countOperand":a[3],"words":count.map(|n|n*width)}),
            )
        }
        "RS" | "RS2" if a.len() == 4 || a.len() == 5 => {
            let channel = if op == "RS" {
                Some(1)
            } else {
                a.get(4).and_then(|s| literal(s))
            };
            if !matches!(channel, Some(1 | 2)) {
                issue(w, "check_channel", json!(a.get(4)))
            }
            if literal(&a[1]).is_none() || literal(&a[3]).is_none() {
                issue(w, "dynamic_buffer_length", json!([a[1], a[3]]))
            }
            if a[0] == a[2] && literal(&a[1]) != Some(0) && literal(&a[3]) != Some(0) {
                issue(w, "shared_buffer_head", json!(a[0]))
            }
            Some(
                json!({"kind":"serial","channel":channel,"sendBuffer":a[0],"sendLength":a[1],"receiveBuffer":a[2],"receiveLength":a[3]}),
            )
        }
        "IVRD" | "IVWR" | "IVDR" | "IVCK" | "IVBWR" if a.len() == 4 => {
            let station = check_station(a, args, w, true);
            let channel = literal(&a[3]);
            if matches!(op, "IVRD" | "IVWR") && !matches!(channel, Some(1 | 2)) {
                issue(w, "check_channel", json!(a[3]))
            }
            if matches!(op, "IVWR" | "IVDR" | "IVBWR") {
                issue(w, "external_write_review", json!(op))
            }
            if matches!(op, "IVRD" | "IVWR") {
                Some(
                    json!({"kind":"inverter_parameter","station":station,"channel":channel,"parameter":a[1],"valueOrDestination":a[2],
                    "direction":if op=="IVRD"{"read"}else{"write"}}),
                )
            } else {
                Some(json!({"kind":"inverter","station":station,"operands":a}))
            }
        }
        "ADPRW" if a.len() == 5 => {
            let station = check_station(a, args, w, false);
            let function = literal(&a[1]);
            let start = literal(&a[2]);
            let n = literal(&a[3]);
            let (direction, max) = match function {
                Some(1 | 2) => ("read", 2000),
                Some(3 | 4) => ("read", 125),
                Some(5 | 6) => ("write", 0),
                Some(15) => ("write", 1968),
                Some(16) => ("write", 123),
                _ => ("unresolved", -1),
            };
            if direction == "write" {
                issue(w, "external_write_review", json!(function))
            }
            if direction == "read" && station == Some(0) {
                issue(w, "broadcast_read", json!(function))
            }
            if max < 0 {
                issue(w, "check_function_specific_operands", json!(a))
            } else {
                if n.is_none() || start.is_none() {
                    issue(w, "dynamic_request_range", json!([a[2], a[3]]))
                }
                if n.is_some_and(|count| {
                    if max == 0 {
                        count != 0
                    } else {
                        !(1..=max).contains(&count)
                    }
                }) {
                    issue(w, "invalid_count", json!({"operand":a[3],"maximum":max}));
                }
                if let Some(s) = start {
                    let span = if max == 0 { 1 } else { n.unwrap_or(1).max(1) };
                    if !(0..=65535).contains(&s) || s.saturating_add(span) > 65536 {
                        issue(w, "address_span", json!([s, span]))
                    }
                }
            }
            Some(
                json!({"kind":"modbus","station":station,"function":function,"direction":direction,
                "addressOperand":a[2],"countOrData":a[3],"plcOperand":a[4]}),
            )
        }
        _ => None,
    }
}
pub(super) fn run(scan: &mut Scan, args: &Value) -> Result<Value> {
    if !scan.project.cpu.starts_with("FX3U") {
        return Err("通信规则当前仅适用于 FX3U/FX3UC".into());
    }
    let (start, limit) = page_settings(args)?;
    let idx = Index::new(scan)?;
    let mut out = idx.summary(scan);
    let mut params = BTreeMap::new();
    for (k, v) in args["parameters"].as_object().into_iter().flatten() {
        let addr = canonical_device(k)
            .filter(|s| s.starts_with('D') && s[1..].bytes().all(|b| b.is_ascii_digit()))
            .ok_or("参数须使用 D 字地址")?;
        if params.insert(addr, v).is_some() {
            return Err("参数地址重复".into());
        }
    }
    let mut formats = BTreeMap::new();
    for (k, v) in args["serial"].as_object().into_iter().flatten() {
        let key = k.to_ascii_uppercase();
        if !matches!(key.as_str(), "D8400" | "D8420") || formats.insert(key, v).is_some() {
            return Err("串口格式须指定 D8400 或 D8420，不能重复".into());
        }
    }
    let modbus = idx
        .programs
        .iter()
        .flat_map(|p| &p.instructions)
        .any(|i| i.op == "ADPRW");
    let mut rows = vec![];
    let mut checked = BTreeSet::new();
    let mut counts = BTreeMap::new();
    let mut write_counts = BTreeMap::new();
    for p in &idx.programs {
        let b = &scan.blocks[p.block];
        let part = &b.parts[p.part];
        let conditions: BTreeMap<_, _> = p
            .logic
            .as_ref()
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|r| Some((r.steps.1, r.node.as_ref()?.display(false))))
            .collect();
        for (i, ins) in p.instructions.iter().enumerate() {
            let mut flags = vec![];
            let detail = if let Some(row) = request(ins, args, &mut flags) {
                row
            } else if matches!(fx::base(&ins.op), "MOV" | "DMOV") && ins.args.len() == 2 {
                let Some(d) = canonical_device(&ins.args[1]) else {
                    continue;
                };
                let r = if modbus { role(&d) } else { None };
                if r.is_none()
                    && !params.contains_key(&d)
                    && !formats.contains_key(&d)
                    && !matches!(d.as_str(), "D8120" | "D8400" | "D8420")
                {
                    continue;
                }
                let value = literal(&ins.args[0]);
                let double = fx::base(&ins.op) == "DMOV";
                *write_counts.entry(d.clone()).or_insert(0usize) += 1;
                let format = if !double && (formats.contains_key(&d) || r == Some("serial_format"))
                {
                    value.map(format_word)
                } else {
                    None
                };
                if double || value.is_none() {
                    issue(&mut flags, "runtime_or_multiword_value", json!(ins.args[0]));
                } else {
                    checked.insert(d.clone());
                    if let Some(expected) = params.get(&d) {
                        if expected.as_i64() != value {
                            issue(
                                &mut flags,
                                "parameter_mismatch",
                                json!({"expected":expected,"observed":value}),
                            )
                        }
                    }
                }
                if let Some(f) = &format {
                    if f["parity"] == "reserved" || f["baud"].is_null() || f["reservedBits"] != 0 {
                        issue(&mut flags, "reserved_format", f.clone())
                    }
                    if let Some(spec) = formats.get(&d) {
                        for (k, v) in spec.as_object().into_iter().flatten() {
                            if f[k] != *v {
                                issue(
                                    &mut flags,
                                    "serial_mismatch",
                                    json!({"field":k,"expected":v,"observed":f[k]}),
                                )
                            }
                        }
                    }
                }
                json!({"kind":"parameter","register":d,"modbusRoleCandidate":r,"operand":ins.args[0],"literal":value,"serialFormat":format})
            } else {
                continue;
            };
            if part.partial || b.status() != "complete" {
                issue(&mut flags, "partial_source", json!(b.entry.name))
            }
            let kind = detail["kind"].as_str().unwrap_or("unknown").to_owned();
            *counts.entry(kind).or_insert(0usize) += 1;
            rows.push(json!({"block":b.entry.name,"blockId":b.entry.id,"section":part.section,"line":p.lines[i],"instruction":ins.body(),
                "condition":conditions.get(&i),"detail":detail,"findings":flags}));
        }
    }
    let mut gaps = vec![];
    let requested: BTreeSet<_> = params.keys().chain(formats.keys()).cloned().collect();
    for k in requested.difference(&checked) {
        issue(&mut gaps, "no_direct_literal", json!(k));
    }
    for (k, n) in write_counts {
        if n > 1
            || idx.sites.get(&k).is_some_and(|s| {
                s.iter()
                    .filter(|r| matches!(r["kind"].as_str(), Some("W" | "RW")))
                    .count()
                    > n
            })
        {
            issue(&mut gaps, "multiple_register_writers", json!(k))
        }
    }
    let total = rows.len();
    let count = rows
        .iter()
        .map(|r| r["findings"].as_array().map_or(0, Vec::len))
        .sum::<usize>()
        + gaps.len();
    out["entries"] = json!(rows.into_iter().skip(start).take(limit).collect::<Vec<_>>());
    out["counts"] = json!(counts);
    out["reviewItems"] = json!(gaps);
    out["findingCount"] = json!(count);
    out["physicalPlc"] = false.into();
    out["runtimeVerified"] = false.into();
    out["limitations"]=json!(["只列静态指令与直接 MOV 常量。寄存器用途取决于实际协议、通道和初始化时序。","站号按提供的清单核对。设备型号、量纲、字节序、轮询先后、异常响应与超时须对照设备手册和实测记录。","多写入、变址或未读区段可能改变实际值。没有提示不能视为通信验收通过。"]);
    page(&mut out, total, start, limit);
    Ok(out)
}
