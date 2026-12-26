//! Read-only view shared by the MCP host and the x86 bridge. Never take a
//! handle with write, suspend, or terminate rights to an external process.
use std::time::Duration;

pub type Identity = (u32, u64); // PID and creation FILETIME, including PID reuse
pub const EDITOR_STARTUP: Duration = Duration::from_secs(8);
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scene {
    pub editors: Vec<Identity>,
    pub simulators: Vec<Identity>,
    pub other_bridge: bool,
}

impl Scene {
    pub fn editor_age(&self) -> Option<Duration> {
        let newest = self.editors.iter().map(|p| p.1).max()?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
            + 11644473600000;
        Some(Duration::from_millis(now.saturating_sub(newest / 10_000)))
    }

    pub fn conflict(&self) -> Option<&'static str> {
        if !self.simulators.is_empty() {
            Some("GX Simulator2 仍在运行或退出中")
        } else if self.other_bridge {
            Some("其他原生编译桥正在运行")
        } else if self.editor_age().is_some_and(|age| age < EDITOR_STARTUP) {
            Some("GX 编辑器尚在启动")
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
pub fn snapshot() -> Result<Scene, String> {
    Ok(Scene::default())
}

#[cfg(windows)]
pub fn snapshot() -> Result<Scene, String> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{GetLastError, ERROR_NO_MORE_FILES, FILETIME, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };
    let error = || format!("无法核验 GX 进程状态：{}", std::io::Error::last_os_error());
    let mut scene = Scene::default();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(error());
        }
        let _snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut row: PROCESSENTRY32W = std::mem::zeroed();
        row.dwSize = std::mem::size_of_val(&row) as u32;
        if Process32FirstW(snapshot, &mut row) == 0 {
            return Err(error());
        }
        loop {
            let pid = row.th32ProcessID;
            let name = row.szExeFile.split(|n| *n == 0).next().unwrap_or_default();
            let mut name = String::from_utf16_lossy(name);
            name.make_ascii_lowercase();
            let group = match name.as_str() {
                "gd2.exe" | "gppw2.exe" => Some(&mut scene.editors),
                "simmanager.exe" | "fxsimrun2.exe" | "qnxsimrun2.exe" | "qnudsimrun2.exe"
                | "qnsimrun2.exe" | "qutesimrun.exe" => Some(&mut scene.simulators),
                "gxworks2-native-bridge.exe" if pid != std::process::id() => {
                    scene.other_bridge = true;
                    None
                }
                _ => None,
            };
            if let Some(group) = group {
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if process.is_null() {
                    return Err(error());
                }
                let _owner = OwnedHandle::from_raw_handle(process);
                let mut t: [FILETIME; 4] = std::mem::zeroed();
                if GetProcessTimes(process, &mut t[0], &mut t[1], &mut t[2], &mut t[3]) == 0 {
                    return Err(error());
                }
                let born = ((t[0].dwHighDateTime as u64) << 32) | t[0].dwLowDateTime as u64;
                group.push((pid, born));
            }
            if Process32NextW(snapshot, &mut row) == 0 {
                if GetLastError() != ERROR_NO_MORE_FILES {
                    return Err(error());
                }
                break;
            }
        }
    }
    scene.editors.sort_unstable();
    scene.simulators.sort_unstable();
    Ok(scene)
}
