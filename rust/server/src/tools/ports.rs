use serde_json::{Value, json};

#[cfg(windows)]
pub fn inventory() -> Result<Value, String> {
    use std::{collections::BTreeMap, io::ErrorKind, time::Instant};
    use winreg::{
        RegKey,
        enums::{HKEY_LOCAL_MACHINE, REG_SZ},
        types::FromRegValue,
    };
    let started = Instant::now();
    let mut records = BTreeMap::<u32, (String, String)>::new();
    let key = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(r"HARDWARE\DEVICEMAP\SERIALCOMM");
    match key {
        Ok(key) => {
            for entry in key.enum_values() {
                let (device, raw) = match entry {
                    Ok(pair) => pair,
                    Err(e) => return Ok(json!({"ok":false,"error":e.to_string()})),
                };
                if raw.vtype != REG_SZ {
                    continue;
                }
                let name = String::from_reg_value(&raw).map_err(|e| e.to_string())?;
                let name = name.trim().to_ascii_uppercase();
                let Some(digits) = name.strip_prefix("COM") else {
                    continue;
                };
                let Ok(port) = digits.parse::<u32>() else {
                    continue;
                };
                if port == 0 || port.to_string() != digits {
                    continue;
                }
                let lower = device.to_ascii_lowercase();
                let transport = if lower.contains("bthmodem") || lower.contains("bthenum") {
                    "bluetooth"
                } else {
                    "unidentified-serial"
                };
                let row = records
                    .entry(port)
                    .or_insert_with(|| (String::new(), transport.to_owned()));
                if !row.0.split(';').any(|d| d == device) {
                    if !row.0.is_empty() {
                        row.0.push(';');
                    }
                    row.0.push_str(&device);
                }
                if row.1 != transport {
                    row.1 = "ambiguous".into();
                }
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Ok(json!({"ok":false,"error":e.to_string()})),
    }
    let ports:Vec<_>=records.into_iter().map(|(n,(device,transport))|json!({
        "port":format!("COM{n}"),"systemDevice":device,"transport":transport,"plcVerified":false
    })).collect();
    Ok(json!({"ok":true,"ports":ports,"openedPorts":0,"writes":0,
        "source":"Windows SERIALCOMM registry; not a PLC identity probe",
        "elapsedMs":(started.elapsed().as_secs_f64()*100000.0).round()/100.0,
        "note":"端口存在不代表已连接 PLC；原生 USB 设备也可能不显示为 COM 口。同一 COM 出现多种传输时标为 ambiguous，仍不代选。"}))
}

#[cfg(not(windows))]
pub fn inventory() -> Result<Value, String> {
    Ok(json!({"ok":false,"error":"当前端口枚举实现仅支持 Windows"}))
}
