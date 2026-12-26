use crate::{legacy_engine::Legacy, mx::Mx, platform::Engine, Backend, Result};

/// Backend selection is fixed for the lifetime of a request. An identity,
/// readback, or access failure must never select another connection route.
pub enum Session {
    Q(crate::q_sim::QSession),
    BuiltIn(Legacy),
    Mx(Mx),
}
impl Session {
    pub(crate) fn use_mx() -> Result<bool> {
        match std::env::var("GXWORKS2_SIMULATOR_BACKEND").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("builtin") => Ok(false),
            Ok("mx") => Ok(true),
            _ => Err("GXWORKS2_SIMULATOR_BACKEND 须为 builtin 或 mx".into()),
        }
    }
    pub fn preflight() -> Result<()> {
        if Self::use_mx()? {
            Mx::available()?;
        }
        Ok(())
    }
    pub fn connect(engine: Engine, writable: bool) -> Result<Self> {
        if engine.q_panel() {
            return crate::q_sim::QSession::connect(engine).map(Self::Q);
        }
        if engine.mx != Self::use_mx()? {
            return Err("仿真后端已变更".into());
        }
        engine.bind_desktop()?;
        if engine.mx {
            let mut mx = Mx::connect(engine)?;
            crate::platform::verify_mx_session(&mut mx)?;
            Ok(Self::Mx(mx))
        } else {
            Legacy::connect(engine, writable).map(Self::BuiltIn)
        }
    }
    pub fn require_running_q(&self) -> Result<()> {
        if let Self::Q(s) = self {
            if s.state()? != "run" {
                return Err("Q 虚拟 CPU 未处于 RUN".into());
            }
        }
        Ok(())
    }
    pub fn validate_target(&self, args: &serde_json::Value) -> Result<()> {
        for field in ["pid", "expected_pid"] {
            if let Some(v) = args.get(field) {
                if v.as_u64() != Some(self.pid() as u64) {
                    return Err("虚拟 CPU PID 已变更".into());
                }
            }
        }
        if let Some(v) = args.get("expected_cpu") {
            let cpu = v.as_str().ok_or("缺少项目型号")?.to_ascii_uppercase();
            if !match self {
                Self::Q(q) => cpu.trim_end_matches("CPU") == q.cpu,
                _ => cpu.starts_with("FX"),
            } {
                return Err("工程与虚拟 CPU 型号不匹配".into());
            }
        }
        Ok(())
    }
    pub fn engine(&self) -> &Engine {
        match self {
            Self::Q(s) => &s.engine,
            Self::BuiltIn(s) => s.engine(),
            Self::Mx(s) => s.engine(),
        }
    }
}
impl Backend for Session {
    fn q_series(&self) -> bool {
        matches!(self, Self::Q(_))
    }
    fn batch(&mut self, keys: &[&str]) -> Result<Option<Vec<i32>>> {
        match self {
            Self::Q(s) => s.reads(keys).map(Some),
            _ => Ok(None),
        }
    }
    fn batch_inputs(&mut self, values: &[(String, i32)]) -> Result<bool> {
        if let Self::Q(s) = self {
            if values.iter().any(|(key, _)| !key.starts_with('X')) {
                return Err("复测仅允许虚拟 X".into());
            }
            s.write_values(values)?;
            return Ok(true);
        }
        Ok(false)
    }
    fn pid(&self) -> u32 {
        self.engine().pid
    }
    fn ensure_instance(&self) -> Result<()> {
        match self {
            Self::Q(s) => s.engine.check_handle(),
            Self::BuiltIn(s) => s.ensure_instance(),
            Self::Mx(s) => s.ensure_instance(),
        }
    }
    fn read(&mut self, device: &str) -> Result<i32> {
        match self {
            Self::Q(s) => Ok(s.reads(&[device])?[0]),
            Self::BuiltIn(s) => s.read(device),
            Self::Mx(s) => s.read(device),
        }
    }
    fn read_pair(&mut self, low: &str, high: &str) -> Result<i32> {
        match self {
            Self::Q(s) => {
                let v = s.reads(&[low, high])?;
                Ok((v[0] & 65535) | ((v[1] & 65535) << 16))
            }
            Self::BuiltIn(s) => s.read_pair(low, high),
            Self::Mx(s) => s.read_pair(low, high),
        }
    }
    fn input(&mut self, device: &str, value: i32) -> Result<()> {
        match self {
            Self::Q(s) => s.write_values(&[(device.to_owned(), value)]),
            Self::BuiltIn(s) => s.input(device, value),
            Self::Mx(s) => s.input(device, value),
        }
    }
}
