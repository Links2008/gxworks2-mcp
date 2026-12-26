//! QnX Simulator2 only. Bind the already-running virtual CPU and its loopback
//! listener before using the 32-bit EZSocketPc 1.23 interfaces. No station route,
//! remote address, or caller-selected port is accepted.
use crate::{
    platform::{verified, Engine},
    Result,
};
use std::{ffi::c_void, mem, os::windows::ffi::OsStrExt, ptr};
use windows::core::GUID;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryExW};
type P = *mut c_void;
const LOCAL: u32 = u32::from_ne_bytes([127, 0, 0, 1]);
#[link(name = "iphlpapi")]
extern "system" {
    fn GetExtendedTcpTable(
        buf: P,
        len: *mut u32,
        order: i32,
        family: u32,
        class: u32,
        reserved: u32,
    ) -> u32;
}
#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(p: P, mode: u32) -> i32;
    fn CoUninitialize();
    fn CoTaskMemFree(p: P);
}

fn tcp_rows() -> Result<Vec<[u32; 6]>> {
    let mut size = 0u32;
    // AF_INET, TCP_TABLE_OWNER_PID_ALL. First DWORD is the row count.
    for _ in 0..4 {
        if size > 16 * 1024 * 1024 {
            return Err("虚拟连接清单过大".into());
        }
        let mut buf = vec![0u32; (size as usize).div_ceil(4)];
        let p = if buf.is_empty() {
            ptr::null_mut()
        } else {
            buf.as_mut_ptr().cast()
        };
        let rc = unsafe { GetExtendedTcpTable(p, &mut size, 0, 2, 5, 0) };
        if rc == 122 {
            continue;
        }
        if rc != 0 || buf.is_empty() || buf[0] as usize > (buf.len() - 1) / 6 {
            return Err(format!("无法核实本机虚拟 CPU 连接 {rc}"));
        }
        return Ok(buf[1..]
            .chunks_exact(6)
            .take(buf[0] as usize)
            .map(|x| x.try_into().unwrap())
            .collect());
    }
    Err("虚拟连接清单正在变化".into())
}
fn listener(rows: &[[u32; 6]], pid: u32) -> Result<u16> {
    let mut found = rows
        .iter()
        .filter(|r| r[5] == pid && r[0] == 2 && r[1] == LOCAL);
    let port = found.next().map(|r| u16::from_be(r[2] as u16)).unwrap_or(0);
    if port == 0 || found.next().is_some() {
        return Err("未找到目标 QnX 的唯一本机仿真端口".into());
    }
    Ok(port)
}
fn bound(rows: &[[u32; 6]], pid: u32, process: u32, port: u16) -> bool {
    let net = port.to_be() as u32;
    rows.iter().any(|r| {
        r[0] == 5
            && r[1] == LOCAL
            && r[3] == LOCAL
            && r[4] == net
            && r[5] == process
            && rows.iter().any(|s| *s == [5, LOCAL, net, LOCAL, r[2], pid])
    })
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
unsafe fn slot(p: P, n: usize) -> P {
    *(*(p as *mut *mut P)).add(n)
}
struct Com(P);
impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            let release: extern "system" fn(P) -> u32 = mem::transmute(slot(self.0, 2));
            release(self.0);
        }
    }
}
fn loopback(port: u16, host: &[u16]) -> [i32; 32] {
    // STIECMOPEN, x86. UNIT_SIMULATOR2 / PLC1 / TCP loopback. D1
    // selects the QnX transport. CheckCPUType reads the actual CPU.
    let mut cfg = [0i32; 32];
    cfg[1] = 255;
    cfg[4] = 0x3ff;
    cfg[5] = 0xd1;
    cfg[6] = 0x30;
    cfg[7] = 1;
    cfg[8] = 5;
    cfg[15] = host.as_ptr() as i32;
    cfg[16] = 4;
    cfg[17] = 1000;
    cfg[21] = i32::from(port);
    cfg
}
impl Com {
    // x86 interfaces from the version-pinned EZSocketPc type library.
    // The worker loads the verified module once and keeps it until exit.
    unsafe fn create(module: P, clsid: u128, iid: u128) -> Result<Self> {
        let class: extern "system" fn(&GUID, &GUID, &mut P) -> i32 = mem::transmute(
            GetProcAddress(module, c"DllGetClassObject".as_ptr().cast())
                .ok_or("未发现 EZSocketPc 工厂")?,
        );
        let mut out = ptr::null_mut();
        let factory = Com::new(
            class(
                &GUID::from_u128(clsid),
                &GUID::from_u128(0x00000001_0000_0000_c000_000000000046),
                &mut out,
            ),
            out,
        )?;
        let create: extern "system" fn(P, P, &GUID, &mut P) -> i32 =
            mem::transmute(slot(factory.0, 3));
        out = ptr::null_mut();
        let connection = Com::new(
            create(factory.0, ptr::null_mut(), &GUID::from_u128(iid), &mut out),
            out,
        )?;
        drop(factory);
        Ok(connection)
    }

    fn new(hr: i32, p: P) -> Result<Self> {
        if hr == 0 && !p.is_null() {
            Ok(Self(p))
        } else {
            Err(format!("GX 仿真组件接口不可用 {hr:08X}"))
        }
    }
    fn query(&self, id: u128) -> Result<Self> {
        unsafe {
            let query: extern "system" fn(P, &GUID, &mut P) -> i32 =
                mem::transmute(slot(self.0, 0));
            let mut out = ptr::null_mut();
            Self::new(query(self.0, &GUID::from_u128(id), &mut out), out)
        }
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
fn checked(hr: i32, code: i32, what: &str) -> Result<()> {
    if hr == 0 && code == 0 {
        Ok(())
    } else {
        Err(format!("QnX {what} 失败 HRESULT={hr:08X} code={code:08X}"))
    }
}
pub struct QSession {
    module: P,
    monitor: Option<Monitor>,
    recording: bool,
    pub monitor_rechecks: u64,
    pub engine: Engine,
    pub cpu: String,
    port: u16,
    devices: Com,
    system: Com,
    connection: Com,
    active: bool,
    _com: Apartment,
}
impl Drop for QSession {
    fn drop(&mut self) {
        drop(self.monitor.take());
        if self.active {
            unsafe {
                let close: extern "system" fn(P, &mut i32) -> i32 =
                    mem::transmute(slot(self.connection.0, 5));
                close(self.connection.0, &mut -1);
            }
        }
    }
}
impl QSession {
    pub fn connect(engine: Engine) -> Result<Self> {
        if !cfg!(target_pointer_width = "32") || !engine.q_panel() || engine.mx {
            return Err("仅支持内置 QnX 的 x86 仿真进程".into());
        }
        engine.bind_desktop()?;
        let port = listener(&tcp_rows()?, engine.pid)?;
        let home = engine
            .path
            .ancestors()
            .nth(4)
            .ok_or("QnX 安装路径无效")?
            .join("Easysocket");
        let path = home.join("EZSocketPc.dll");
        for (file, hash) in [
            (
                "EZSocketPc.dll",
                "4b52897c698954e5a8d7ddb0d54f3aef962ed468c1630961ad566836a8b87cb1",
            ),
            (
                "Communication/ECUNIT_SIMULATOR2.dll",
                "2d038072a628c18ab45e9fb4f87022fcc3eadf04e3c0ec493bfc0cac8e51958c",
            ),
            (
                "Communication/ECHEADER_SIMULATOR2.dll",
                "e29fde6cc4fb1768627a46cbb1f04144f6bea917995b88ddc2e443d0a1cde2e0",
            ),
            (
                "Communication/ECTcp.dll",
                "53de134643e29f40f2fc417733c993cbb7720afd5474841f0c92cf519efcc7af",
            ),
            (
                "Communication/ECCPU_PLC_QN.dll",
                "230569db6ab96e1ed453bf5ebfc3509665579a6fb25a6ae7202dbefaf17c249e",
            ),
        ] {
            verified(&home.join(file), hash)?;
        }
        let dll: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            if CoInitializeEx(ptr::null_mut(), 2) < 0 {
                return Err("QnX COM 初始化失败".into());
            }
            let apartment = Apartment;
            // The single-request worker owns the DLL until process exit.
            let module = LoadLibraryExW(dll.as_ptr(), ptr::null_mut(), 8);
            if module.is_null() {
                return Err("未能加载本机 EZSocketPc".into());
            }
            let connection = Com::create(
                module,
                0x4de725e2_c4b6_4d97_99ec_1e5100be987e,
                0x8ff152d9_fbee_11d4_9d48_00e0292a4fbb,
            )?;
            let devices = connection.query(0x4edd3a65_fc15_11d4_9d48_00e0292a4fbb)?;
            let system = connection.query(0x4edd3a60_fc15_11d4_9d48_00e0292a4fbb)?;
            let mut session = Self {
                module,
                monitor: None,
                recording: false,
                monitor_rechecks: 0,
                engine,
                cpu: String::new(),
                port,
                devices,
                system,
                connection,
                active: false,
                _com: apartment,
            };
            let host = wide("127.0.0.1");
            let cfg = loopback(port, &host);
            let open: extern "system" fn(P, *const i32, &mut i32) -> i32 =
                mem::transmute(slot(session.connection.0, 3));
            let mut err = -1;
            session.engine.check()?;
            checked(
                open(session.connection.0, cfg.as_ptr(), &mut err),
                err,
                "Open",
            )?;
            session.active = true;
            let unit = home.join("Communication/ECUNIT_SIMULATOR2.dll");
            let module_path: Vec<u16> = unit.as_os_str().encode_wide().chain([0]).collect();
            if GetModuleHandleW(module_path.as_ptr()).is_null() {
                return Err("未加载已验证的仿真专用组件".into());
            }
            // The COM provider may defer opening TCP until the CPU identity query.
            let check: extern "system" fn(
                P,
                i32,
                &mut i32,
                &mut i32,
                &mut P,
                &mut P,
                &mut i32,
            ) -> i32 = mem::transmute(slot(session.system.0, 3));
            let (mut kind, mut count, mut code, mut name) =
                (0, 0, ptr::null_mut(), ptr::null_mut());
            checked(
                check(
                    session.system.0,
                    1,
                    &mut kind,
                    &mut count,
                    &mut code,
                    &mut name,
                    &mut err,
                ),
                err,
                "CheckCPUType",
            )?;
            session.check_route()?;
            if !code.is_null() {
                CoTaskMemFree(code)
            }
            if name.is_null() {
                return Err("仿真 CPU 型号为空".into());
            }
            let p = name as *const u16;
            let n = (0..48).take_while(|i| *p.add(*i) != 0).count();
            let label = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            CoTaskMemFree(name);
            let model = label.strip_suffix("CPU").unwrap_or(&label);
            if !model.starts_with('Q') || gx_author::native_ladder_group(model) != Some(model) {
                return Err(format!("未核验的 QnX 型号 {label}"));
            }
            session.cpu = model.to_owned();
            Ok(session)
        }
    }
    fn check_route(&self) -> Result<()> {
        self.engine.check()?;
        self.check_listener()
    }
    fn check_listener(&self) -> Result<()> {
        self.engine.check_handle()?;
        let rows = tcp_rows()?;
        // EZSocket can open a short-lived connection per operation. In that
        // mode TIME_WAIT has PID 0. Recheck the unique simulator listener, and
        // require matching endpoints for every still-open worker connection.
        let worker = std::process::id();
        let wrong = rows
            .iter()
            .filter(|r| r[0] == 5 && r[5] == worker)
            .any(|r| {
                r[1] != LOCAL
                    || r[3] != LOCAL
                    || r[4] != self.port.to_be() as u32
                    || !bound(&rows, self.engine.pid, worker, self.port)
            });
        if listener(&rows, self.engine.pid)? != self.port || wrong {
            return Err("Q 本机连接与当前虚拟 CPU 不符".into());
        }
        Ok(())
    }
    pub fn state(&self) -> Result<&'static str> {
        unsafe {
            self.engine.check()?;
            let status: extern "system" fn(P, *mut u16, &mut i32) -> i32 =
                mem::transmute(slot(self.system.0, 9));
            let mut fields = [0u16; 40];
            let mut err = -1;
            checked(
                status(self.system.0, fields.as_mut_ptr(), &mut err),
                err,
                "GetStatus",
            )?;
            Ok(match fields[0] {
                0 => "run",
                1 => "stop",
                _ => "unknown",
            })
        }
    }
    fn random_read(&self, names: &[&str]) -> Result<Vec<i32>> {
        if names.is_empty() || names.len() > 512 {
            return Err("Q 读取点数超界".into());
        }
        let labels: Vec<_> = names.iter().map(|s| wide(s)).collect();
        let pointers: Vec<_> = labels.iter().map(|s| s.as_ptr()).collect();
        let mut vals = vec![0i32; names.len()];
        let mut err = -1;
        unsafe {
            let read: extern "system" fn(
                P,
                u32,
                *const *const u16,
                i32,
                *mut i32,
                *mut i32,
                *mut i32,
                &mut i32,
            ) -> i32 = mem::transmute(slot(self.devices.0, 4));
            checked(
                read(
                    self.devices.0,
                    names.len() as u32,
                    pointers.as_ptr(),
                    0,
                    &mut 0,
                    &mut 0,
                    vals.as_mut_ptr(),
                    &mut err,
                ),
                err,
                "DeviceRandomRead",
            )?;
        }
        Ok(vals)
    }
    pub fn write_values(&self, values: &[(String, i32)]) -> Result<()> {
        if values.is_empty() || values.len() > 128 {
            return Err("每批限 1–128 个 Q 仿真点".into());
        }
        let mut labels = Vec::new();
        let mut data = Vec::new();
        for (k, v) in values {
            let (prefix, n) = k.split_at_checked(1).ok_or("空地址")?;
            if !match prefix {
                "X" => {
                    u16::from_str_radix(n, 16).is_ok_and(|i| i < 4096 && format!("{i:X}") == n)
                        && matches!(*v, 0 | 1)
                }
                "M" => {
                    n.parse::<u16>()
                        .is_ok_and(|i| i < 8192 && i.to_string() == n)
                        && matches!(*v, 0 | 1)
                }
                "D" => {
                    n.parse::<u16>()
                        .is_ok_and(|i| i < 12288 && i.to_string() == n)
                        && (0..=65535).contains(v)
                }
                _ => false,
            } {
                return Err(format!("拒绝 Q 虚拟写入 {k}"));
            }
            labels.push(wide(k));
            data.push(*v);
        }
        let pointers: Vec<_> = labels.iter().map(|s| s.as_ptr()).collect();
        self.check_route()?;
        let mut err = -1;
        unsafe {
            let write: extern "system" fn(P, u32, *const *const u16, *const i32, &mut i32) -> i32 =
                mem::transmute(slot(self.devices.0, 5));
            checked(
                write(
                    self.devices.0,
                    data.len() as u32,
                    pointers.as_ptr(),
                    data.as_ptr(),
                    &mut err,
                ),
                err,
                "DeviceRandomWrite",
            )?;
        }
        self.check_route()?;
        let actual = self.random_read(&values.iter().map(|v| v.0.as_str()).collect::<Vec<_>>())?;
        if actual.iter().zip(&data).any(|(a, b)| a & 0xffff != *b) {
            return Err("Q 仿真写后读值不符，程序可能已改写，须复查本批全部点".into());
        }
        Ok(())
    }
    pub fn record(&mut self) {
        self.recording = true;
    }
    pub fn reads(&mut self, names: &[&str]) -> Result<Vec<i32>> {
        // This session is pinned to a specific process handle and TCP listener.
        // No repeated system-wide process enumeration on the sampling hot path.
        self.check_listener()?;
        let out = if self.recording {
            if self.monitor.is_none() {
                self.monitor = Some(Monitor::open(self.module, self.port, names)?);
            }
            match self.monitor.as_ref().unwrap().read(names)? {
                Some(values) => values,
                None => {
                    // Discard the entire inconsistent image. Use the original
                    // pinned session for a fresh read and rebuild the monitor
                    // on the next poll. Never combine old and new words.
                    drop(self.monitor.take());
                    self.check_route()?;
                    self.monitor_rechecks += 1;
                    let values = self.random_read(names)?;
                    self.check_route()?;
                    values
                }
            }
        } else {
            self.random_read(names)?
        };
        self.engine.check_handle()?;
        Ok(out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn listener_and_both_ends_must_match() {
        let n = 62671u16.to_be() as u32;
        let mut r = vec![
            [2, LOCAL, n, 0, 0, 77],
            [5, LOCAL, 12, LOCAL, n, 88],
            [5, LOCAL, n, LOCAL, 12, 77],
        ];
        assert_eq!(listener(&r, 77).unwrap(), 62671);
        assert!(bound(&r, 77, 88, 62671));
        r[2][5] = 76;
        assert!(!bound(&r, 77, 88, 62671));
        r.push(r[0]);
        assert!(listener(&r, 77).is_err());
        r.clear();
        r.push([2, 0, n, 0, 0, 77]);
        assert!(listener(&r, 77).is_err());
    }
}

// On a busy virtual CPU a monitor packet can have the expected length
// but the wrong address order. Register a reverse copy in the same call,
// framed by the Q always-on and always-off contacts. Check every word.
fn monitor_image(raw: &[i32], n: usize) -> Option<Vec<i32>> {
    if raw.len() != 2 * n + 4 || raw[0] != 1 || raw[n + 1..n + 3] != [0, 1] || raw[2 * n + 3] != 0 {
        return None;
    }
    let first = &raw[1..n + 1];
    first
        .iter()
        .eq(raw[n + 3..2 * n + 3].iter().rev())
        .then(|| first.to_vec())
}
#[test]
fn reject_reordered_short_and_inconsistent_images() {
    let good = [1, 0, 65535, 42, 0, 1, 42, 65535, 0, 0];
    assert_eq!(monitor_image(&good, 3), Some(vec![0, 65535, 42]));
    for i in 0..good.len() {
        let mut bad = good;
        bad[i] ^= 1;
        assert!(monitor_image(&bad, 3).is_none());
    }
    assert!(monitor_image(&good[1..], 3).is_none());
    assert!(monitor_image(&[0; 10], 3).is_none());
}

struct Monitor {
    device: Com,
    link: Com,
    active: bool,
    labels: Vec<String>,
    _names: Vec<Vec<u16>>,
    pointers: Vec<*const u16>,
}
impl Drop for Monitor {
    fn drop(&mut self) {
        unsafe {
            if self.active {
                let f: extern "system" fn(P, &mut i32) -> i32 =
                    mem::transmute(slot(self.device.0, 7));
                f(self.device.0, &mut -1);
            }
            let f: extern "system" fn(P, &mut i32) -> i32 = mem::transmute(slot(self.link.0, 5));
            f(self.link.0, &mut -1);
        }
    }
}
impl Monitor {
    fn open(module: P, port: u16, names: &[&str]) -> Result<Self> {
        unsafe {
            let link = Com::create(
                module,
                0x64a315a5_9641_4adc_945e_4bae694728e2,
                0x8ff152db_fbee_11d4_9d48_00e0292a4fbb,
            )?;
            let device = link.query(0x4edd3a66_fc15_11d4_9d48_00e0292a4fbb)?;
            let host = wide("127.0.0.1");
            let cfg = loopback(port, &host);
            let open: extern "system" fn(P, *const i32, i32, &mut i32) -> i32 =
                mem::transmute(slot(link.0, 3));
            let mut err = -1;
            checked(open(link.0, cfg.as_ptr(), 5, &mut err), err, "MonitorOpen")?;
            let labels: Vec<_> = std::iter::once("SM400")
                .chain(names.iter().copied())
                .chain(["SM401", "SM400"])
                .chain(names.iter().rev().copied())
                .chain(["SM401"])
                .map(wide)
                .collect();
            let pointers: Vec<_> = labels.iter().map(|s| s.as_ptr()).collect();
            let mut monitor = Self {
                link,
                device,
                active: false,
                labels: names.iter().map(|k| k.to_string()).collect(),
                _names: labels,
                pointers,
            };
            let entry: extern "system" fn(P, u32, *const *const u16, &mut i32) -> i32 =
                mem::transmute(slot(monitor.device.0, 3));
            checked(
                entry(
                    monitor.device.0,
                    monitor.pointers.len() as u32,
                    monitor.pointers.as_ptr(),
                    &mut err,
                ),
                err,
                "MonitorEntry",
            )?;
            let start: extern "system" fn(P, &mut i32) -> i32 =
                mem::transmute(slot(monitor.device.0, 6));
            checked(start(monitor.device.0, &mut err), err, "MonitorStart")?;
            monitor.active = true;
            std::thread::sleep(std::time::Duration::from_millis(150));
            Ok(monitor)
        }
    }
    fn read(&self, keys: &[&str]) -> Result<Option<Vec<i32>>> {
        unsafe {
            if keys != self.labels.as_slice() {
                return Err("监视点改变".into());
            }
            let f: extern "system" fn(P, &mut u32, &mut i32, &mut i32, &mut P, &mut i32) -> i32 =
                mem::transmute(slot(self.device.0, 8));
            let mut n = 0;
            let mut data = ptr::null_mut();
            let mut err = -1;
            // MonitorStart is asynchronous. An empty monitor buffer during startup
            // is not a zero-valued device image. Retry only this result, bounded.
            for k in 0..200 {
                let hr = f(self.device.0, &mut n, &mut 0, &mut 0, &mut data, &mut err);
                if err == 0x02000010 && k < 199 {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                checked(hr, err, "MonitorRead")?;
                break;
            }
            if data.is_null() {
                return Err("监视数据为空".into());
            }
            let result = if n as usize == self.pointers.len() {
                monitor_image(
                    std::slice::from_raw_parts(data as *const i32, n as usize),
                    keys.len(),
                )
            } else {
                None
            };
            CoTaskMemFree(data);
            Ok(result)
        }
    }
}
