use serde_json::Value;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::Path;

pub fn allowed(host: &str, port: u16, scheme: &str, config: &str) -> Result<(), String> {
    let address: Ipv4Addr = host
        .parse()
        .map_err(|_| "实体 PLC 目标必须使用 IPv4 地址")?;
    if address.is_unspecified()
        || address.is_multicast()
        || address.is_broadcast()
        || port == 0
        || !matches!(scheme, "tcp" | "udp")
    {
        return Err("实体 PLC 目标须为单播 IPv4 和有效端口".into());
    }
    if config.trim().is_empty() {
        return Err("服务端尚未配置实体 PLC 白名单 GXWORKS2_PLC_ALLOWLIST".into());
    }
    let mut found = false;
    for item in config.split(',') {
        let (protocol, endpoint) = item.trim().split_once("://").ok_or("白名单格式无效")?;
        let endpoint = endpoint
            .parse::<SocketAddrV4>()
            .map_err(|_| "白名单格式无效")?;
        let protocol = protocol.to_ascii_lowercase();
        if !matches!(protocol.as_str(), "tcp" | "udp")
            || endpoint.port() == 0
            || endpoint.ip().is_multicast()
            || endpoint.ip().is_unspecified()
            || endpoint.ip().is_broadcast()
        {
            return Err("白名单格式无效".into());
        }
        found |= protocol == scheme && endpoint.ip() == &address && endpoint.port() == port;
    }
    if found {
        Ok(())
    } else {
        Err("实体 PLC 地址、端口和传输协议未获服务端白名单授权".into())
    }
}

#[cfg(windows)]
pub fn consume(path: &Path, operation: &Value) -> Result<(), String> {
    use std::fs::OpenOptions;
    use std::io::Read;
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::{
        Foundation::GENERIC_READ,
        Storage::FileSystem::{
            DELETE, FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
        },
    };
    if !path.is_absolute() {
        return Err("实体 PLC 人工授权文件必须使用绝对路径".into());
    }
    // Bind inspection and one-shot consumption to the same exclusive handle.
    let file = OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(0)
        .open(path)
        .map_err(|_| "未取得可用的一次性人工授权")?;
    let mut text = String::new();
    (&file)
        .take(131073)
        .read_to_string(&mut text)
        .map_err(|_| "人工授权格式无效")?;
    if text.len() > 131072 {
        return Err("人工授权文件过大".into());
    }
    let approved: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| "人工授权 JSON 无效")?;
    if approved != *operation {
        return Err("本次实体 PLC 操作与人工授权内容不匹配".into());
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of_val(&disposition) as u32,
        )
    };
    if ok == 0 {
        return Err("一次性授权消耗失败".into());
    }
    drop(file);
    Ok(())
}

#[cfg(not(windows))]
pub fn consume(_: &Path, _: &Value) -> Result<(), String> {
    Err("此版本的现场写入授权需要 Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_endpoint_and_all_entries_must_be_valid() {
        let list = "tcp://127.0.0.1:5555";
        assert!(allowed("127.0.0.1", 5555, "tcp", list).is_ok());
        assert!(allowed("127.0.0.1", 5555, "udp", list).is_err());
        assert!(allowed("127.0.0.1", 5555, "tcp", &format!("{list},bad")).is_err());
    }
    #[test]
    #[cfg(windows)]
    fn mismatched_approval_preserved_and_match_consumed_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("case.json");
        let op = serde_json::json!({"test":"exact"});
        std::fs::write(&path, op.to_string()).unwrap();
        assert!(consume(&path, &Value::Null).is_err());
        assert!(consume(&path, &op).is_ok());
        assert!(!path.exists());
        assert!(consume(&path, &op).is_err());
    }

    #[test]
    #[cfg(windows)]
    fn concurrent_requests_cannot_reuse_one_operator_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("single.json");
        let request = serde_json::json!({"tool":"plc_write","device":"D100","values":[7]});
        std::fs::write(&path, request.to_string()).unwrap();
        let gate = std::sync::Barrier::new(2);
        let outcomes = std::thread::scope(|scope| {
            let take = || {
                gate.wait();
                consume(&path, &request).is_ok()
            };
            let first = scope.spawn(take);
            let second = scope.spawn(take);
            [first.join().unwrap(), second.join().unwrap()]
        });
        assert_eq!(outcomes.into_iter().filter(|won| *won).count(), 1);
        assert!(!path.exists());
    }
}
