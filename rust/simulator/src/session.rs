use crate::{legacy_engine::Legacy, mx::Mx, platform::Engine, Backend, Result};

/// Backend selection is fixed for the lifetime of a request. An identity,
/// readback, or access failure must never select another connection route.
pub enum Session {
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
    pub fn engine(&self) -> &Engine {
        match self {
            Self::BuiltIn(s) => s.engine(),
            Self::Mx(s) => s.engine(),
        }
    }
}
impl Backend for Session {
    fn pid(&self) -> u32 {
        self.engine().pid
    }
    fn ensure_instance(&self) -> Result<()> {
        match self {
            Self::BuiltIn(s) => s.ensure_instance(),
            Self::Mx(s) => s.ensure_instance(),
        }
    }
    fn read(&mut self, device: &str) -> Result<i32> {
        match self {
            Self::BuiltIn(s) => s.read(device),
            Self::Mx(s) => s.read(device),
        }
    }
    fn read_pair(&mut self, low: &str, high: &str) -> Result<i32> {
        match self {
            Self::BuiltIn(s) => s.read_pair(low, high),
            Self::Mx(s) => s.read_pair(low, high),
        }
    }
    fn input(&mut self, device: &str, value: i32) -> Result<()> {
        match self {
            Self::BuiltIn(s) => s.input(device, value),
            Self::Mx(s) => s.input(device, value),
        }
    }
}
