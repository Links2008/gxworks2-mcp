use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::time::Duration;

enum Connection {
    Tcp(TcpStream),
    Udp(UdpSocket),
}

impl Connection {
    fn open(host: &str, port: u16, timeout: Duration, transport: &str) -> Result<Self, String> {
        let address = (host, port)
            .to_socket_addrs()
            .map_err(|e| e.to_string())?
            .find(|a| a.is_ipv4())
            .ok_or("no IPv4 address")?;
        let connect = || -> std::io::Result<Self> {
            if transport == "tcp" {
                let s = TcpStream::connect_timeout(&address, timeout)?;
                s.set_read_timeout(Some(timeout))?;
                s.set_write_timeout(Some(timeout))?;
                Ok(Self::Tcp(s))
            } else {
                let s = UdpSocket::bind("0.0.0.0:0")?;
                s.connect(address)?;
                s.set_read_timeout(Some(timeout))?;
                s.set_write_timeout(Some(timeout))?;
                Ok(Self::Udp(s))
            }
        };
        connect().map_err(|e| format!("cannot reach {host}:{port} ({e})"))
    }

    fn request(&mut self, command: u16, sub: u16, data: &[u8]) -> Result<Vec<u8>, String> {
        let mut request = vec![0x50, 0, 0, 0xff, 0xff, 3, 0];
        request.extend_from_slice(&((6 + data.len()) as u16).to_le_bytes());
        request.extend_from_slice(&4u16.to_le_bytes());
        request.extend_from_slice(&command.to_le_bytes());
        request.extend_from_slice(&sub.to_le_bytes());
        request.extend_from_slice(data);
        let exchange = || -> std::io::Result<Vec<u8>> {
            match self {
                Self::Tcp(s) => {
                    s.write_all(&request)?;
                    let mut header = [0u8; 9];
                    s.read_exact(&mut header)?;
                    let mut reply = header.to_vec();
                    reply.resize(9 + u16::from_le_bytes([header[7], header[8]]) as usize, 0);
                    s.read_exact(&mut reply[9..])?;
                    Ok(reply)
                }
                Self::Udp(s) => {
                    s.send(&request)?;
                    let mut reply = vec![0; 65535];
                    let size = s.recv(&mut reply)?;
                    reply.truncate(size);
                    Ok(reply)
                }
            }
        };
        let mut exchange = exchange;
        let reply = exchange().map_err(|e| e.to_string())?;
        if reply.len() < 11
            || reply[..2] != [0xd0, 0]
            || u16::from_le_bytes([reply[7], reply[8]]) as usize + 9 != reply.len()
        {
            return Err("invalid MC 3E response header or length".into());
        }
        let code = u16::from_le_bytes([reply[9], reply[10]]);
        if code != 0 {
            return Err(format!("PLC returned end code 0x{code:04X}"));
        }
        Ok(reply[11..].to_vec())
    }
}

struct Endpoint<'a> {
    host: &'a str,
    port: u16,
    transport: String,
    timeout: Duration,
}

impl Endpoint<'_> {
    fn connect(&self) -> Result<Connection, String> {
        Connection::open(self.host, self.port, self.timeout, &self.transport)
    }
}

fn allowlist() -> String {
    std::env::var("GXWORKS2_PLC_ALLOWLIST").unwrap_or_default()
}

fn endpoint<'a>(
    args: &'a Value,
    default_timeout: f64,
    allowed: &str,
) -> Result<Endpoint<'a>, String> {
    let host = args["host"].as_str().unwrap_or("127.0.0.1").trim();
    let port = args.get("port").cloned().unwrap_or(json!(5000));
    let transport = args["transport"]
        .as_str()
        .unwrap_or("tcp")
        .trim()
        .to_ascii_lowercase();
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err("host 必须是非空主机名或地址".into());
    }
    if !matches!(transport.as_str(), "tcp" | "udp") {
        return Err("transport 只支持 tcp 或 udp".into());
    }
    let port = port
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .filter(|n| *n > 0)
        .ok_or("port 必须是 1..65535 的整数")?;
    let sec = args
        .get("timeout")
        .map_or(Some(default_timeout), Value::as_f64)
        .ok_or("timeout 必须是正数秒")?;
    let wait = Duration::try_from_secs_f64(sec)
        .ok()
        .filter(|t| !t.is_zero())
        .ok_or("timeout 必须是正数秒")?;
    super::approval::allowed(host, port, &transport, allowed)?;
    Ok(Endpoint {
        host,
        port,
        timeout: wait,
        transport,
    })
}

pub fn probe(args: &Value) -> Value {
    probe_with(args, &allowlist())
}
fn probe_with(args: &Value, allowed: &str) -> Value {
    let host = args["host"].as_str().unwrap_or("127.0.0.1").trim();
    let port = args.get("port").cloned().unwrap_or(json!(5000));
    let transport = args["transport"]
        .as_str()
        .unwrap_or("tcp")
        .trim()
        .to_ascii_lowercase();
    let mut report = json!({"reachable":false,"host":host,"port":port,"transport":transport,"writes":0,"command":"0101"});
    let read = || -> Result<String, String> {
        let mut connection = endpoint(args, 2.0, allowed)?.connect()?;
        let payload = connection.request(0x0101, 0, &[])?;
        let model = String::from_utf8_lossy(&payload)
            .trim_matches(['\0', ' '])
            .to_string();
        if model.is_empty() {
            return Err("CPU 型号读取为空".into());
        }
        Ok(model)
    };
    match read() {
        Ok(cpu) => {
            report["reachable"] = json!(true);
            report["cpu_type"] = json!(cpu);
        }
        Err(e) => report["error"] = json!(e),
    }
    report
}

fn parse_profiles(config: &str) -> Result<Vec<String>, String> {
    config.split(',').map(|entry|{
        let invalid="GXWORKS2_MC_FX3U_ENDPOINTS 格式无效，请使用逗号分隔的 tcp://IPv4:端口 或 udp://IPv4:端口";
        let (protocol,endpoint)=entry.trim().split_once("://").ok_or(invalid)?;
        let endpoint=endpoint.parse::<std::net::SocketAddrV4>().map_err(|_|invalid)?;
        let protocol=protocol.to_ascii_lowercase();
        let uri=format!("{protocol}://{endpoint}");
        super::approval::allowed(&endpoint.ip().to_string(),endpoint.port(),&protocol,&uri).map_err(|_|invalid)?;
        Ok(uri)
    }).collect()
}
fn profiles() -> Result<Vec<String>, String> {
    match std::env::var("GXWORKS2_MC_FX3U_ENDPOINTS") {
        Ok(value) => parse_profiles(&value),
        Err(std::env::VarError::NotPresent) => Ok(Vec::new()),
        Err(_) => Err("GXWORKS2_MC_FX3U_ENDPOINTS 编码无效".into()),
    }
}
pub(crate) fn profile_status() -> Value {
    match profiles() {
        Ok(entries) => {
            json!({"valid":true,"fx3uEndpoints":entries.len(),"setting":"GXWORKS2_MC_FX3U_ENDPOINTS","fxXYRadix":8,"defaultXYRadix":16})
        }
        Err(error) => json!({"valid":false,"error":error}),
    }
}
fn fx3u_endpoint(args: &Value) -> Result<bool, String> {
    let host = args["host"].as_str().unwrap_or("127.0.0.1").trim();
    let transport = args["transport"].as_str().unwrap_or("tcp").trim();
    let port = args["port"].as_u64().unwrap_or(5000);
    let key = format!("{transport}://{host}:{port}");
    Ok(profiles()?.iter().any(|s| s.eq_ignore_ascii_case(&key)))
}
fn address(text: &str, fx: bool) -> Result<Value, String> {
    let v = super::device::describe_profile(&json!({"device":text}), fx)?;
    if let Some(e) = v["error"].as_str() {
        return Err(e.into());
    }
    Ok(v)
}

pub fn find_ports(args: &Value) -> Result<Value, String> {
    let host = args["host"].as_str().unwrap_or("127.0.0.1").trim();
    let timeout = args.get("timeout").map_or(Some(1.0), Value::as_f64);
    if host.is_empty()
        || host.chars().any(char::is_whitespace)
        || !timeout.is_some_and(|n| (0.05..=2.0).contains(&n))
    {
        return Ok(
            json!({"ok":false,"error":"请指定单一主机，timeout 为 0.05..2 秒","writes":0,"openedSerialPorts":0}),
        );
    }
    let inventory = super::ports::inventory()?;
    if inventory["ok"] != true {
        return Ok(inventory);
    }
    let mut attempts = Vec::new();
    let mut matches = Vec::new();
    for (port, reason) in [
        (
            5000,
            "库常用 MC TCP，不是协议规定；Q 系列自局端口示例排除 5000–5009",
        ),
        (5555, "FX3U-ENET 常见端口"),
        (5556, "FX3U-ENET-ADP 官方 FAQ 要求改为 5556"),
    ] {
        let reply = probe(&json!({"host":host,"port":port,"timeout":timeout}));
        let id = json!({"host":host,"port":port,"transport":"tcp","cpu_type":reply["cpu_type"]});
        if reply["reachable"] == true {
            matches.push(id);
        }
        attempts.push(json!({"host":host,"port":port,"transport":"tcp","reason":reason,"reachable":reply["reachable"],
            "identified":reply["reachable"],"cpu_type":reply["cpu_type"],"error":reply["error"],"writes":0,"command":"0101"}));
    }
    Ok(
        json!({"ok":true,"selected":if matches.len()==1{matches.first()}else{None},
        "ambiguous":matches.len()>1,"matches":matches,"attempts":attempts,"serialPorts":inventory["ports"],
        "openedSerialPorts":0,"writes":0,"physicalPlcWrite":false,
        "note":"串口只读登记，没有打开。以太网只对 TCP 5000、5555、5556 读取 CPU 型号。恰好一个返回型号才写入 selected。"}),
    )
}

fn range(text: &str, fx: bool) -> Result<(Value, u64), String> {
    for sep in ["..", "~", ":", "-"] {
        if let Some((left, right)) = text.split_once(sep) {
            let first = address(left, fx)?;
            let end = address(right, fx)?;
            if first["family"] != end["family"] || first["bit"] != end["bit"] {
                return Err("range endpoints differ".into());
            }
            let count = end["index"]
                .as_u64()
                .unwrap()
                .checked_sub(first["index"].as_u64().unwrap())
                .and_then(|n| n.checked_add(1))
                .ok_or("invalid device range")?;
            return Ok((first, count));
        }
    }
    let words: Vec<_> = text.split_whitespace().collect();
    if let [first, count] = words.as_slice() {
        let n = count.parse::<u64>().map_err(|_| "invalid range count")?;
        if n == 0 {
            return Err("count must be positive".into());
        }
        return Ok((address(first, fx)?, n));
    }
    Ok((address(text, fx)?, 1))
}

fn read_range(connection: &mut Connection, device: &Value, count: u64) -> Result<Vec<u16>, String> {
    let bit = device["bit"].as_u64();
    let bit_unit = device["kind"] == "bit" && bit.is_none();
    let points = count;
    if points == 0 || points > if bit_unit { 7168 } else { 960 } {
        return Err("range exceeds MC batch read limit".into());
    }
    let index = device["index"].as_u64().ok_or("missing device index")?;
    if index > 0xffffff || index + points - 1 > 0xffffff {
        return Err("address exceeds 24-bit MC range".into());
    }
    let mut data = Vec::from(&(index as u32).to_le_bytes()[..3]);
    data.push(
        u8::from_str_radix(
            device["mc_device_code"]
                .as_str()
                .unwrap()
                .trim_start_matches("0x"),
            16,
        )
        .unwrap(),
    );
    data.extend_from_slice(&(points as u16).to_le_bytes());
    let payload = connection.request(0x0401, u16::from(bit_unit), &data)?;
    let len = points as usize;
    if bit_unit {
        if payload.len() < len.div_ceil(2) {
            return Err("short bit payload".into());
        }
        return Ok((0..len)
            .map(|i| u16::from(payload[i / 2] & if i % 2 == 0 { 16 } else { 1 } != 0))
            .collect());
    }
    if payload.len() < 2 * len {
        return Err("short word payload".into());
    }
    let words: Vec<_> = payload[..len * 2]
        .chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
        .collect();
    Ok(match bit {
        Some(b) => words.into_iter().map(|word| (word >> b) & 1).collect(),
        None => words,
    })
}

pub fn read(args: &Value) -> Value {
    read_with(args, &allowlist())
}
fn read_with(args: &Value, allowed: &str) -> Value {
    let mut reads = json!({});
    let mut run = || -> Result<(), String> {
        let devices = args["devices"].as_str().ok_or("devices must be a string")?;
        let fx = fx3u_endpoint(args)?;
        let mut connection = endpoint(args, 3.0, allowed)?.connect()?;
        for spec in devices.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (device, count) = range(spec, fx)?;
            let values = read_range(&mut connection, &device, count)?;
            let hex = if device["kind"] == "word" {
                json!(
                    values
                        .iter()
                        .map(|v| format!("0x{v:04X}"))
                        .collect::<Vec<_>>()
                )
            } else {
                json!(values)
            };
            reads[spec] =
                json!({"start":device["canonical"],"count":count,"values":values,"hex":hex});
        }
        Ok(())
    };
    match run() {
        Err(e) => json!({"error":e,"partial":reads}),
        Ok(()) => json!({"host":args["host"].as_str().unwrap_or("127.0.0.1"),
        "port":args.get("port").cloned().unwrap_or(json!(5000)),"transport":args["transport"].as_str().unwrap_or("tcp"),"reads":reads}),
    }
}

enum ApprovedCommand {
    Devices {
        code: u8,
        index: u32,
        bits: bool,
        values: Vec<i64>,
    },
    Cpu {
        action: String,
        clear_mode: u8,
    },
}

impl ApprovedCommand {
    fn parse(tool: &str, args: &Value, operation: &mut Value) -> Result<Self, String> {
        if tool == "plc_remote_control" {
            let action = args["action"]
                .as_str()
                .unwrap_or("run")
                .trim()
                .to_lowercase();
            if !matches!(action.as_str(), "run" | "stop" | "pause" | "latch_clear") {
                return Err("action must be run, stop, pause or latch_clear".into());
            }
            // 默认 Clear Mode = 0（不清除软元件），防止远程 RUN 误清零现场普通寄存器。
            let clear_mode = match args.get("clear_mode").and_then(Value::as_str) {
                None => 0u8,
                Some(raw) => {
                    if action != "run" {
                        return Err("clear_mode 仅适用于 action=run".into());
                    }
                    let norm = raw.trim().to_ascii_lowercase();
                    let code = match norm.as_str() {
                        "none" => 0u8,
                        "non_latch" => 1u8,
                        "all" => 2u8,
                        _ => return Err("clear_mode 须为 none、non_latch 或 all".into()),
                    };
                    if code != 0 {
                        operation["clear_mode"] = json!(norm);
                    }
                    code
                }
            };
            operation["action"] = json!(action);
            return Ok(Self::Cpu { action, clear_mode });
        }
        let device = address(
            args["device"].as_str().ok_or("device must be a string")?,
            operation["cpu"] == "FX3U",
        )?;
        if device["read_only"] == true || !device["bit"].is_null() {
            return Err("需要可写的独立位软元件或整字地址".into());
        }
        let bits = device["kind"] == "bit";
        let raw = args["values"].as_array().ok_or("values must be an array")?;
        let limit = if bits { 7168 } else { 960 };
        let index = device["index"].as_u64().ok_or("invalid device index")?;
        if raw.is_empty()
            || raw.len() > limit
            || index > 0xffffff
            || index + raw.len() as u64 - 1 > 0xffffff
        {
            return Err("写入数量或设备地址超出范围".into());
        }
        let values: Vec<_> = raw
            .iter()
            .map(|v| {
                v.as_i64()
                    .filter(|v| {
                        if bits {
                            (0..=1).contains(v)
                        } else {
                            (-32768..=65535).contains(v)
                        }
                    })
                    .ok_or("设备写入值超出范围")
            })
            .collect::<Result<_, _>>()?;
        operation["device"] = device["canonical"].clone();
        operation["values"] = json!(values);
        let code = u8::from_str_radix(
            device["mc_device_code"]
                .as_str()
                .unwrap()
                .trim_start_matches("0x"),
            16,
        )
        .unwrap();
        Ok(Self::Devices {
            code,
            index: index as u32,
            bits,
            values,
        })
    }

    fn execute(&self, ep: &Endpoint, op: &Value) -> Result<Value, String> {
        let mut conn = ep.connect()?;
        match self {
            Self::Devices {
                code,
                index,
                bits,
                values,
            } => {
                let mut payload = index.to_le_bytes()[..3].to_vec();
                payload.push(*code);
                payload.extend_from_slice(&(values.len() as u16).to_le_bytes());
                if *bits {
                    for pair in values.chunks(2) {
                        payload
                            .push(((pair[0] as u8) << 4) | pair.get(1).copied().unwrap_or(0) as u8);
                    }
                } else {
                    for &v in values {
                        payload.extend_from_slice(&(v as u16).to_le_bytes());
                    }
                }
                conn.request(0x1401, u16::from(*bits), &payload)?;
                Ok(
                    json!({"ok":true,"host":ep.host,"port":ep.port,"device":op["device"],
                    "kind":if *bits{"bit"}else{"word"},"written":values.len()}),
                )
            }
            Self::Cpu { action, clear_mode } => {
                // MC 3E Remote RUN (0x1001): Mode=0x0001(强制模式), ClearMode(0=不清除/1=清非锁存/2=全清), Fixed=0x00
                let run_data = [1u8, 0, *clear_mode, 0];
                let (cmd, data): (u16, &[u8]) = match action.as_str() {
                    "run" => (0x1001, &run_data),
                    "stop" => (0x1002, &[1, 0]),
                    "pause" => (0x1003, &[1, 0]),
                    "latch_clear" => (0x1005, &[1, 0]),
                    _ => return Err("unsupported action".into()),
                };
                let reply = conn.request(cmd, 0, data)?;
                let mut report = json!({"action":action,"end_code":0,"payload":reply.iter().map(|b|format!("{b:02x}")).collect::<String>()});
                if matches!(action.as_str(), "run" | "stop") {
                    let fx = op["cpu"] == "FX3U";
                    let monitor = if fx { "M8000" } else { "SM0" };
                    report["verified"] = match read_range(&mut conn, &address(monitor, fx)?, 1) {
                        Ok(v) if fx => {
                            json!({"device":monitor,"value":v[0],"state":if v[0]!=0 {"RUN"} else {"STOP"}})
                        }
                        Ok(v) => {
                            json!({"device":monitor,"value":v[0],"sm0":v[0],"state":"unknown","note":"仅返回 SM0 采样。当前端点没有已确认的运行状态映射。"})
                        }
                        Err(e) => json!({"error":e,"state":"unknown"}),
                    };
                }
                Ok(report)
            }
        }
    }
}

pub fn operator_command(tool: &str, args: &Value) -> Value {
    let cpu = tool == "plc_remote_control";
    if cpu && std::env::var("GXWORKS2_PLC_REMOTE_CONTROL").as_deref() != Ok("1") {
        return json!({"ok":false,"error":"实体 PLC 远程控制默认关闭，须由服务端管理员启用"});
    }
    let mut op = json!({"tool":tool,"host":args["host"].as_str().unwrap_or("127.0.0.1").trim(),
        "port":args.get("port").cloned().unwrap_or(json!(5000)),
        "transport":args["transport"].as_str().unwrap_or("tcp").trim().to_lowercase()});
    let fx = match fx3u_endpoint(args) {
        Ok(v) => v,
        Err(e) => return json!({"ok":false,"error":e,"written":0}),
    };
    if fx {
        op["cpu"] = json!("FX3U");
    }
    let cmd = match ApprovedCommand::parse(tool, args, &mut op) {
        Ok(c) => c,
        Err(e) => return json!({"ok":false,"error":e}),
    };
    if args["confirm"] != true || args["allow_write"] != true {
        let mut response = op;
        response["ok"] = json!(false);
        if !cpu {
            response["written"] = json!(0);
        }
        response["error"] = json!("实体 PLC 操作需要用户确认及 allow_write=true");
        if args["confirm"] != true {
            response["needsUserConfirmation"] = json!(true);
            response["question"] = json!(if cpu {
                "现在执行这项 PLC 远程操作吗？"
            } else {
                "现在写入吗？"
            });
        }
        return response;
    }
    let authorize = || -> Result<Endpoint<'_>, String> {
        let ep = endpoint(args, 3.0, &allowlist())?;
        let file = std::env::var_os("GXWORKS2_PLC_APPROVAL_FILE")
            .ok_or("服务端尚未配置一次性人工授权文件")?;
        super::approval::consume(std::path::Path::new(&file), &op)?;
        Ok(ep)
    };
    match authorize() {
        Ok(ep) => cmd
            .execute(&ep, &op)
            .unwrap_or_else(|e| json!({"ok":false,"error":e})),
        Err(e) => json!({"ok":false,"written":0,"error":e,"approvalRequest":op}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_read_handles_fragmented_reply() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 15];
            stream.read_exact(&mut request).unwrap();
            assert_eq!(&request[11..], &[1, 1, 0, 0]);
            for part in [
                &[0xd0, 0, 0, 0xff, 0xff, 3, 0, 6, 0][..],
                &[0, 0, b'F', b'X', b'3', b'U'],
            ] {
                stream.write_all(part).unwrap();
            }
        });
        assert_eq!(
            probe_with(&json!({"port":port}), &format!("tcp://127.0.0.1:{port}"))["cpu_type"],
            "FX3U"
        );
        peer.join().unwrap();
    }

    #[test]
    fn fx_io_is_octal_and_stn_is_word() {
        for invalid in [
            "",
            "tcp://127.0.0.1:0",
            "127.0.0.1:5000",
            "udp://127.0.0.1:5000,broken",
            "http://127.0.0.1:1",
        ] {
            assert!(parse_profiles(invalid).is_err());
        }
        assert_eq!(address("X10", true).unwrap()["index"], 8);
        assert_eq!(address("X10", false).unwrap()["index"], 16);
        assert!(address("Y08", true).is_err());
        assert_eq!(range("Y7..Y10", true).unwrap().1, 2);
        assert_eq!(address("STN20", false).unwrap()["kind"], "word");
    }
    #[test]
    fn typed_batch_uses_one_connection_and_hashes_no_padding() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            for (unit, expected, payload) in [
                (0, vec![100, 0, 0, 0xa8, 2, 0], vec![0x34, 0x12, 0xcd, 0xab]),
                (1, vec![0, 0, 0, 0x90, 3, 0], vec![0x10, 0x10]),
                (0, vec![100, 0, 0, 0xa8, 3, 0], vec![8, 0, 0, 0, 9, 0]),
                (0, vec![100, 0, 0, 0xa8, 3, 0], vec![0, 0, 8, 0, 0, 0]),
            ] {
                let mut request = [0; 21];
                stream.read_exact(&mut request).unwrap();
                assert_eq!(&request[11..15], &[1, 4, unit, 0]);
                assert_eq!(&request[15..], expected.as_slice());
                let mut reply = vec![
                    0xd0,
                    0,
                    0,
                    0xff,
                    0xff,
                    3,
                    0,
                    (2 + payload.len()) as u8,
                    0,
                    0,
                    0,
                ];
                reply.extend(payload);
                stream.write_all(&reply).unwrap();
            }
        });
        let result = read_with(
            &json!({"port":port,"devices":"D100-D101, M0 3, D100.3..D102.3, D100.3 3, D0.3 961"}),
            &format!("tcp://127.0.0.1:{port}"),
        );
        assert_eq!(
            result["partial"]["D100-D101"]["hex"],
            json!(["0x1234", "0xABCD"])
        );
        assert!(result["error"].as_str().unwrap().contains("limit"));
        assert_eq!(
            result["partial"]["D100.3..D102.3"]["values"],
            json!([1, 0, 1])
        );
        assert_eq!(result["partial"]["D100.3 3"]["values"], json!([0, 1, 0]));
        assert_eq!(result["partial"]["M0 3"]["values"], json!([1, 0, 1]));
        peer.join().unwrap();
    }

    #[test]
    fn remote_run_defaults_to_no_clear_and_validates_clear_mode() {
        let mut op = json!({});
        let cmd = ApprovedCommand::parse("plc_remote_control", &json!({"action":"run"}), &mut op)
            .unwrap();
        assert!(matches!(cmd, ApprovedCommand::Cpu { clear_mode: 0, .. }));
        assert!(op.get("clear_mode").is_none());

        let mut op_clear = json!({});
        let cmd_clear = ApprovedCommand::parse(
            "plc_remote_control",
            &json!({"action":"run","clear_mode":"non_latch"}),
            &mut op_clear,
        )
        .unwrap();
        assert!(matches!(cmd_clear, ApprovedCommand::Cpu { clear_mode: 1, .. }));
        assert_eq!(op_clear["clear_mode"], "non_latch");

        let mut op_bad = json!({});
        assert!(ApprovedCommand::parse(
            "plc_remote_control",
            &json!({"action":"stop","clear_mode":"non_latch"}),
            &mut op_bad,
        )
        .is_err());
        assert!(ApprovedCommand::parse(
            "plc_remote_control",
            &json!({"action":"run","clear_mode":"wipe"}),
            &mut op_bad,
        )
        .is_err());
    }
}
