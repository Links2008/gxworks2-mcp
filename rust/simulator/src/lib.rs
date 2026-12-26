mod data;
#[cfg(windows)]
mod legacy_engine;
#[cfg(windows)]
mod mx;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod q_sim;
#[cfg(windows)]
mod session;
pub use data::{execute_with, Backend, Request};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
pub type Result<T> = std::result::Result<T, String>;
pub const TOOLS: &[&str] = &[
    "gx_simulator_status",
    "gx_simulator_start",
    "gx_simulator_stop",
    "gx_simulator_control",
    "gx_simulator_read",
    "gx_simulator_inputs",
    "gx_simulator_press",
    "gx_simulator_verify",
];

#[cfg(windows)]
struct Guard(windows_sys::Win32::Foundation::HANDLE);
#[cfg(windows)]
impl Guard {
    fn acquire() -> Result<Self> {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Threading::{CreateMutexW, WaitForSingleObject},
        };
        let name: Vec<_> = "Local\\GXWorks2MCP.SimulatorFX"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if h.is_null() {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let res = WaitForSingleObject(h, 1000);
            if res != 0 && res != 128 {
                CloseHandle(h);
                return Err("已有模拟器操作正在进行".into());
            }
            Ok(Self(h))
        }
    }
}
#[cfg(windows)]
impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
pub fn worker_run(tool: &str, args: &Value) -> Result<Value> {
    if tool == "_capture" {
        #[cfg(windows)]
        {
            let mut session = {
                let _guard = Guard::acquire()?;
                if session::Session::use_mx()? {
                    return Err("后台录波只支持内置 FX/Q 虚拟引擎".into());
                }
                let s = session::Session::connect(platform::Engine::require()?, false)?;
                s.validate_target(args)?;
                s
            };
            session.require_running_q()?;
            if let session::Session::Q(s) = &mut session {
                s.record();
            }
            let mut result = data::capture(&mut session, args)?;
            if let session::Session::Q(s) = &session {
                result["timing"]["monitorRechecks"] = serde_json::json!(s.monitor_rechecks);
            }
            session.require_running_q()?;
            return Ok(result);
        }
    }
    if !TOOLS.contains(&tool) {
        return Err("unknown simulator tool".into());
    }
    if !matches!(tool, "gx_simulator_status" | "gx_simulator_read") && args["confirm"] != true {
        return Err("操作模拟器需要确认 confirm=true".into());
    }
    #[cfg(windows)]
    {
        let _guard = Guard::acquire()?;
        match tool {
            "gx_simulator_status" => platform::status(),
            "gx_simulator_start" => platform::start(),
            "gx_simulator_stop" => platform::stop(),
            "gx_simulator_control" => {
                platform::control(args["action"].as_str().ok_or("必须指定 run 或 stop")?)
            }
            _ => {
                let engine = platform::Engine::require()?;
                if engine.q_panel() && tool == "gx_simulator_inputs" {
                    if args["pid"].as_u64() != Some(engine.pid as u64) {
                        return Err("Q 写入需要当前 gx_simulator_status 返回的 pid".into());
                    }
                    let values = args["values"]
                        .as_object()
                        .ok_or("缺少 Q 写入值")?
                        .iter()
                        .map(|(k, v)| {
                            Ok((
                                k.to_owned(),
                                v.as_i64()
                                    .and_then(|x| i32::try_from(x).ok())
                                    .ok_or("Q 写入值须为整数")?,
                            ))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let backend = session::Session::connect(engine, true)?;
                    backend.validate_target(args)?;
                    let session::Session::Q(s) = backend else {
                        return Err("需要 Q 虚拟 CPU".into());
                    };
                    s.write_values(&values)?;
                    return Ok(
                        json!({"ok":true,"pid":s.engine.pid,"cpu":s.cpu,"values":args["values"],"verified":true,"physicalPlc":false}),
                    );
                }
                let request = Request::parse_for(tool, args, engine.q_panel())?;
                let mut backend = session::Session::connect(engine, request.writes_inputs())?;
                backend.validate_target(args)?;
                let verify = tool == "gx_simulator_verify";
                if verify {
                    backend.require_running_q()?;
                }
                let mut value = if args["restore_inputs"] == true && verify {
                    data::verify_restoring(&mut backend, request)
                } else {
                    execute_with(&mut backend, request)
                }?;
                if verify {
                    backend.require_running_q()?;
                }
                if let session::Session::Q(s) = &backend {
                    value["cpu"] = json!(s.cpu);
                    value["xyRadix"] = json!(16);
                }
                Ok(value)
            }
        }
    }
    #[cfg(not(windows))]
    {
        Err("GX Simulator2 需要 Windows".into())
    }
}
pub fn check_mx() -> Result<Value> {
    #[cfg(windows)]
    {
        mx::Mx::available()?;
        Ok(json!({"ok":true,"unitType":48,"targetSimulator":0,"opened":false,"physicalPlc":false}))
    }
    #[cfg(not(windows))]
    {
        Err("MX Component 需要 Windows".into())
    }
}
pub fn installation_status(root: Option<&str>) -> Value {
    #[cfg(windows)]
    {
        platform::installation_status(root)
    }
    #[cfg(not(windows))]
    {
        let _ = root;
        json!({"engineVerified":false,"mxRegistered32Bit":false,"suggestion":"GX Simulator2 需要 Windows"})
    }
}
pub fn start_capture(args: &Value) -> Result<Value> {
    transport("_capture", args)
}
pub use data::{check_capture, check_capture_for};
fn transport(tool: &str, args: &Value) -> Result<Value> {
    let helper = if let Some(configured) = std::env::var_os("GXWORKS2_SIMULATOR_WORKER") {
        let path = std::path::PathBuf::from(configured);
        if !path.is_absolute()
            || path
                .file_name()
                .is_none_or(|s| !s.eq_ignore_ascii_case("gxworks2-simulator-worker.exe"))
            || !path.is_file()
        {
            return Err("GXWORKS2_SIMULATOR_WORKER 须指向现有模拟器辅助程序的绝对路径".into());
        }
        path
    } else {
        std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name("gxworks2-simulator-worker.exe")
    };
    if !helper.is_file() {
        return worker_run(tool, args);
    }
    let mut command = Command::new(helper);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let request =
        serde_json::to_vec(&json!({"tool":tool,"args":args})).map_err(|e| e.to_string())?;
    if let Err(err) = child.stdin.take().unwrap().write_all(&request) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(err.to_string());
    }
    let stdout = child.stdout.take().unwrap();
    let output = thread::spawn(move || {
        let mut data = vec![];
        stdout.take(8 * 1024 * 1024 + 1).read_to_end(&mut data)?;
        Ok::<_, std::io::Error>(data)
    });
    let end = Instant::now()
        + Duration::from_secs(if tool == "_capture" {
            args["timeout_ms"].as_u64().unwrap_or(60000).min(3600000) / 1000 + 130
        } else if tool == "gx_simulator_verify" {
            120
        } else {
            60
        });
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if !status.success() {
                return Err(format!("模拟器辅助进程退出 {status}"));
            }
            break;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return Err("模拟器辅助进程超时，虚拟输入状态尚未确认".into());
        }
        thread::sleep(Duration::from_millis(15))
    }
    let data = output
        .join()
        .map_err(|_| "cannot collect simulator result")?
        .map_err(|e| e.to_string())?;
    if data.len() > 8 * 1024 * 1024 {
        return Err("模拟器返回超过大小限制".into());
    }
    serde_json::from_slice(&data).map_err(|e| e.to_string())
}
pub fn call(tool: &str, args: &Value) -> Option<Result<Value>> {
    if !TOOLS.contains(&tool) {
        return None;
    }
    let result = (|| {
        if tool == "gx_simulator_verify" {
            // Validate the named workspace before allowing any virtual input changes.
            Request::parse(tool, args).or_else(|_| Request::parse_for(tool, args, true))?;
            if let Some(name) = args["project_name"].as_str().filter(|s| !s.is_empty()) {
                let ws = gx_author::current_workspace()?;
                let (cpu, version) = ws.program_version(name)?;
                let mut pinned = args.clone();
                pinned["expected_cpu"] = json!(cpu);
                let mut result = transport(tool, &pinned)
                    .unwrap_or_else(|e| json!({"ok":false,"error":e,"physicalPlc":false}));
                ws.record_simulation(name, &cpu, &version, &mut result)?;
                return Ok(result);
            }
        }
        transport(tool, args)
    })();
    Some(Ok(result.unwrap_or_else(
        |e: String| json!({"ok":false,"error":e,"physicalPlc":false}),
    )))
}
pub fn diagnose(args: &Value) -> Value {
    let result = (|| {
        let ws = gx_author::current_workspace()?;
        ws.diagnose_live(args, |devices| {
            transport("gx_simulator_read", &json!({"devices":devices}))
        })
    })();
    result.unwrap_or_else(
        |e: String| json!({"ok":false,"readOnly":true,"physicalPlc":false,"error":e}),
    )
}
