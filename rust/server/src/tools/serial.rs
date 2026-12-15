use serde_json::{Value, json};

const BAUDS: [u32; 5] = [9600, 19200, 38400, 57600, 115200];
const READ_D8001: &[u8] = b"\x0200E0202\x036C";

fn decode(data: &[u8], baud: u32) -> Value {
    let mut out = json!({"baud":baud,"receivedBytes":data.len(),"errorCode":null});
    let parsed = || -> Option<u16> {
        if data.len() != 8 || data[0] != 2 || data[5] != 3 {
            return None;
        }
        let hex = |s: &[u8]| u8::from_str_radix(std::str::from_utf8(s).ok()?, 16).ok();
        if !data[1..5]
            .iter()
            .chain(data[6..].iter())
            .all(u8::is_ascii_hexdigit)
        {
            return None;
        }
        let sum = data[1..=5].iter().fold(0u8, |s, &b| s.wrapping_add(b));
        if Some(sum) != hex(&data[6..]) {
            return None;
        }
        Some(u16::from_le_bytes([hex(&data[1..3])?, hex(&data[3..5])?]))
    };
    let (status, message) = if let Some(value) = parsed() {
        out["deviceRead"] = json!({"address":"D8001","value":value});
        ("connected", None)
    } else if data.is_empty() {
        ("no_response", Some("COM 口已打开，PLC 未返回字节。"))
    } else if data == [0x15] {
        ("device_rejected", Some("串口收到 NAK，未取得设备值。"))
    } else {
        (
            "invalid_response",
            Some("收到字节，但未通过 FX 读响应的帧长和校验和验证。"),
        )
    };
    out["status"] = json!(status);
    if let Some(message) = message {
        out["message"] = json!(message);
    }
    out
}

fn read_frame(
    mut read: impl FnMut(&mut [u8], u32) -> std::io::Result<usize>,
) -> std::io::Result<Vec<u8>> {
    let started = std::time::Instant::now();
    let mut buf = [0u8; 32];
    let mut frame = Vec::with_capacity(8);
    let mut noise = Vec::with_capacity(2);
    while started.elapsed().as_millis() < 1000 {
        let left = 1000u32
            .saturating_sub(started.elapsed().as_millis() as u32)
            .max(1);
        let n = read(&mut buf, left)?;
        if n == 0 {
            std::thread::sleep(std::time::Duration::from_millis(2));
            continue;
        }
        for &byte in &buf[..n] {
            if byte == 2 {
                frame.clear();
            } else if frame.is_empty() {
                // A lone NAK is conclusive only if no frame or other bytes follow.
                if noise.len() < 2 {
                    noise.push(byte);
                }
                continue;
            }
            frame.push(byte);
            if frame.len() == 8 {
                return Ok(frame);
            }
        }
    }
    Ok(if frame.is_empty() { noise } else { frame })
}

type ExchangeResult = Result<(Vec<u8>, Option<String>), (&'static str, std::io::Error)>;

#[cfg(windows)]
fn exchange(name: &str, baud: u32) -> ExchangeResult {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use std::{io, mem, ptr};
    use windows_sys::Win32::{
        Devices::Communication::*,
        Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{CreateFileW, OPEN_EXISTING, ReadFile, WriteFile},
    };
    let path: Vec<u16> = format!(r"\\.\{}", name).encode_utf16().chain([0]).collect();
    let raw = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        let e = io::Error::last_os_error();
        return Err((
            if matches!(e.raw_os_error(), Some(5 | 32)) {
                "port_unavailable"
            } else {
                "port_open_failed"
            },
            e,
        ));
    }
    let _handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let check = |b: i32| {
        if b == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    };
    let transact = || -> io::Result<(Vec<u8>, Option<String>)> {
        unsafe {
            let mut old: DCB = mem::zeroed();
            old.DCBlength = mem::size_of::<DCB>() as u32;
            let mut old_time: COMMTIMEOUTS = mem::zeroed();
            check(GetCommState(raw, &mut old))?;
            check(GetCommTimeouts(raw, &mut old_time))?;
            let mut d = old;
            d.BaudRate = baud;
            d.ByteSize = 7;
            d.Parity = EVENPARITY;
            d.StopBits = ONESTOPBIT;
            // Assert DTR/RTS while probing. Neither line is used for hardware flow control.
            d._bitfield = 3 | (1 << 4) | (1 << 12);
            let waits = COMMTIMEOUTS {
                ReadIntervalTimeout: 80,
                ReadTotalTimeoutMultiplier: 0,
                ReadTotalTimeoutConstant: 1000,
                WriteTotalTimeoutMultiplier: 0,
                WriteTotalTimeoutConstant: 1000,
            };
            let result = (|| {
                check(SetCommState(raw, &d))?;
                check(SetCommTimeouts(raw, &waits))?;
                check(PurgeComm(raw, PURGE_RXCLEAR))?;
                let mut sent = 0;
                check(WriteFile(
                    raw,
                    READ_D8001.as_ptr(),
                    READ_D8001.len() as u32,
                    &mut sent,
                    ptr::null_mut(),
                ))?;
                if sent as usize != READ_D8001.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "incomplete read request",
                    ));
                }
                read_frame(|buf, left| {
                    let mut timeouts = waits;
                    timeouts.ReadTotalTimeoutConstant = left;
                    check(SetCommTimeouts(raw, &timeouts))?;
                    let mut n = 0;
                    check(ReadFile(
                        raw,
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        &mut n,
                        ptr::null_mut(),
                    ))?;
                    Ok(n as usize)
                })
            })();
            let restore = check(SetCommState(raw, &old));
            let time = check(SetCommTimeouts(raw, &old_time));
            let warning = restore.and(time).err().map(|e| e.to_string());
            result.map(|data| (data, warning))
        }
    };
    transact().map_err(|e| ("serial_io_error", e))
}

#[cfg(not(windows))]
fn exchange(_: &str, _: u32) -> ExchangeResult {
    Err((
        "driver_unavailable",
        std::io::Error::other("Windows required"),
    ))
}

pub fn probe(args: &Value) -> Result<Value, String> {
    probe_with(args, super::ports::inventory, exchange)
}

fn probe_with(
    args: &Value,
    inventory: impl FnOnce() -> Result<Value, String>,
    mut exchange: impl FnMut(&str, u32) -> ExchangeResult,
) -> Result<Value, String> {
    let port = args["port"]
        .as_str()
        .ok_or("port must be a string")?
        .trim()
        .to_ascii_uppercase();
    let backend = args["backend"].as_str().unwrap_or("headless");
    let mut out = json!({"ok":false,"port":port,"backend":backend,"portRegistered":null,"connected":false,
        "plcVerified":false,"cpu_type":null,"attempts":[],"writes":0});
    let failure = |mut v: Value, status: &str, error: &str| {
        v["status"] = json!(status);
        v["error"] = json!(error);
        Ok(v)
    };
    if backend != "headless" {
        return failure(out, "invalid_backend", "请选择 headless 或 gxworks2。");
    }
    if !port.strip_prefix("COM").is_some_and(|n| {
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|c| c.is_ascii_digit())
    }) {
        out["port"] = Value::Null;
        return failure(out, "invalid_port", "请明确指定一个 COM 口，例如 COM7。");
    }
    let speeds = match args.get("baud").filter(|v| !v.is_null()) {
        None => BAUDS.to_vec(),
        Some(v) => match v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| BAUDS.contains(n))
        {
            Some(n) => vec![n],
            None => return failure(out, "invalid_baud", "请选择支持的波特率"),
        },
    };
    let inventory = inventory()?;
    out["stage"] = json!("port_inventory");
    let Some(ports) = inventory["ports"].as_array() else {
        return failure(
            out,
            "inventory_failed",
            inventory["error"].as_str().unwrap_or("串口枚举失败"),
        );
    };
    let entry = ports.iter().find(|v| v["port"] == port);
    out["portRegistered"] = json!(entry.is_some());
    let Some(entry) = entry else {
        return failure(
            out,
            "port_not_registered",
            &format!("Windows 未登记 {port}。"),
        );
    };
    if entry["transport"] == "ambiguous" {
        return failure(out, "port_ambiguous", "Windows 登记了不同类型的映射");
    }
    let mut attempts = Vec::new();
    for baud in speeds {
        let attempt = match exchange(&port, baud) {
            Ok((bytes, warning)) => {
                let mut result = decode(&bytes, baud);
                if let Some(warning) = warning {
                    result["restoreWarning"] = json!(warning);
                }
                result
            }
            Err((status, e)) => json!({
            "baud":baud,"status":status,"errorCode":e.raw_os_error(),"message":e.to_string()}),
        };
        let again = attempt["restoreWarning"].is_null()
            && matches!(
                attempt["status"].as_str(),
                Some("no_response" | "invalid_response")
            );
        attempts.push(attempt);
        if !again {
            break;
        }
    }
    let last = attempts.last().expect("at least one supported speed");
    for (key, value) in last.as_object().unwrap() {
        out[key] = value.clone();
    }
    out["stage"] = json!(if last.get("receivedBytes").is_some() {
        "serial_result"
    } else {
        "serial_transport"
    });
    out["connected"] = json!(last["status"] == "connected");
    out["ok"] = out["connected"].clone();
    out["attempts"] = json!(attempts);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragmented_response_and_restore_warning() {
        let mut parts = [
            &b"\x00\x15\x023"[..],
            &b""[..],
            &b"41"[..],
            &b"2\x03CD\x00"[..],
        ]
        .into_iter();
        let bytes = read_frame(|buf, _| {
            let part = parts.next().unwrap();
            buf[..part.len()].copy_from_slice(part);
            Ok(part.len())
        })
        .unwrap();
        let report = probe_with(
            &json!({"port":"COM7"}),
            || Ok(json!({"ports":[{"port":"COM7"}]})),
            |_, _| Ok((bytes.clone(), Some("restore failed".into()))),
        )
        .unwrap();
        assert_eq!(report["connected"], true);
        assert_eq!(report["restoreWarning"], "restore failed");
    }
    #[test]
    fn checksummed_two_byte_read_only() {
        let sum = READ_D8001[1..9].iter().fold(0u8, |s, &v| s.wrapping_add(v));
        assert_eq!(&READ_D8001[9..], format!("{sum:02X}").as_bytes());
        assert_eq!(
            decode(b"\x023412\x03CD", 9600)["deviceRead"]["value"],
            0x1234
        );
        assert_eq!(
            decode(b"\x023412\x03CE", 9600)["status"],
            "invalid_response"
        );
    }
    #[test]
    fn invalid_parameters_never_open_a_port() {
        for (args, status) in [
            (json!({"port":"COM0"}), "invalid_port"),
            (json!({"port":"COM7,COM8"}), "invalid_port"),
            (json!({"port":"COM7","baud":12345}), "invalid_baud"),
            (json!({"port":"COM7","backend":"typo"}), "invalid_backend"),
        ] {
            let report = probe_with(
                &args,
                || panic!("inventory touched"),
                |_, _| panic!("port opened"),
            )
            .unwrap();
            assert_eq!(report["status"], status);
            assert_eq!(report["writes"], 0);
        }
        let result = probe_with(
            &json!({"port":"COM7"}),
            || Ok(json!({"ports":[]})),
            |_, _| panic!("port opened"),
        )
        .unwrap();
        assert_eq!(result["status"], "port_not_registered");
    }
    #[test]
    fn retries_silence_and_bad_frames_but_stops_after_a_verified_reply() {
        let mut seen = Vec::new();
        let report = probe_with(
            &json!({"port":" com7 "}),
            || Ok(json!({"ports":[{"port":"COM7"}]})),
            |port, baud| {
                assert_eq!(port, "COM7");
                seen.push(baud);
                Ok((
                    match baud {
                        9600 => vec![],
                        19200 => vec![6],
                        38400 => b"\x023412\x03CD".to_vec(),
                        _ => panic!("excess retry"),
                    },
                    None,
                ))
            },
        )
        .unwrap();
        assert_eq!(seen, [9600, 19200, 38400]);
        assert_eq!(report["deviceRead"]["value"], 0x1234);
        assert_eq!(report["connected"], true);
        assert_eq!(report["plcVerified"], false);
        assert_eq!(report["writes"], 0);
    }
    #[test]
    fn rejected_or_busy_does_not_retry() {
        for rejected in [true, false] {
            let r = probe_with(
                &json!({"port":"COM7"}),
                || Ok(json!({"ports":[{"port":"COM7"}]})),
                |_, _| {
                    if rejected {
                        Ok((vec![0x15], None))
                    } else {
                        Err(("port_unavailable", std::io::Error::from_raw_os_error(5)))
                    }
                },
            )
            .unwrap();
            assert_eq!(r["attempts"].as_array().unwrap().len(), 1);
            assert_eq!(r["connected"], false);
            assert_eq!(
                r["status"],
                if rejected {
                    "device_rejected"
                } else {
                    "port_unavailable"
                }
            );
        }
    }
}
