use crate::{platform::Engine, Backend, Result};
use std::mem::ManuallyDrop;
use windows::{
    core::{GUID, HSTRING, PCWSTR},
    Win32::System::{
        Com::{
            CLSIDFromProgID, CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch,
            CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, DISPATCH_FLAGS,
            DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPATCH_PROPERTYPUT, DISPPARAMS,
        },
        Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BYREF, VT_I4},
    },
};

struct Apartment;
impl Apartment {
    fn new() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|e| e.to_string())?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct Dispatch(IDispatch);
impl Dispatch {
    fn open(id: &str) -> Result<Self> {
        // CLSIDFromProgID can manufacture an OLE 1.0 registration when a ProgID
        // is missing. Only resolve a control already installed for this bitness.
        let classes = winreg::RegKey::predef(winreg::enums::HKEY_CLASSES_ROOT);
        let _: String = classes
            .open_subkey(format!("{id}\\CLSID"))
            .and_then(|k| k.get_value(""))
            .map_err(|e| format!("本机未注册 {id}：{e}"))?;
        let wide = HSTRING::from(id);
        let cls = unsafe { CLSIDFromProgID(PCWSTR(wide.as_ptr())) }
            .map_err(|e| format!("MX Component 组件 {id} 未注册 ({e})"))?;
        // 同时允许进程内 DLL 与进程外 LocalServer 注册，兼容不同版本 MX Component 控件。
        let dispatch: IDispatch = unsafe {
            CoCreateInstance(&cls, None, CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER)
        }
        .map_err(|e| format!("无法启动 {id}: {e}"))?;
        Ok(Self(dispatch))
    }
    fn invoke(&self, name: &str, kind: DISPATCH_FLAGS, args: &mut [VARIANT]) -> Result<VARIANT> {
        let wide = HSTRING::from(name);
        let mut id = 0i32;
        let iid = GUID::zeroed();
        let mut put = -3;
        unsafe {
            self.0
                .GetIDsOfNames(&iid, &PCWSTR(wide.as_ptr()), 1, 0, &mut id)
        }
        .map_err(|e| format!("MX {name}: {e}"))?;
        let property = kind == DISPATCH_PROPERTYPUT;
        let dp = DISPPARAMS {
            rgvarg: args.as_mut_ptr(),
            rgdispidNamedArgs: if property {
                &mut put
            } else {
                std::ptr::null_mut()
            },
            cArgs: args.len() as u32,
            cNamedArgs: property as u32,
        };
        let mut result = VARIANT::default();
        unsafe {
            self.0
                .Invoke(id, &iid, 0, kind, &dp, Some(&mut result), None, None)
        }
        .map_err(|e| format!("MX {name}: {e}"))?;
        Ok(result)
    }
    fn fixed_property(&self, name: &str, value: i32) -> Result<()> {
        self.invoke(name, DISPATCH_PROPERTYPUT, &mut [value.into()])?;
        let result = self.invoke(name, DISPATCH_PROPERTYGET, &mut [])?;
        if i32::try_from(&result).map_err(|e| e.to_string())? != value {
            return Err(format!("MX {name} 读回未匹配模拟器专用设置"));
        }
        Ok(())
    }
    fn method(&self, name: &str, args: &mut [VARIANT]) -> Result<()> {
        let result = self.invoke(name, DISPATCH_METHOD, args)?;
        let code = i32::try_from(&result).map_err(|e| format!("MX {name} 回执无效: {e}"))?;
        if code != 0 {
            return Err(format!("MX {name} returned 0x{:08X}", code as u32));
        }
        Ok(())
    }
}
// SH-082395ENG §10.11 lists only the unit and simulator target.
// Explicit FX3U settings are opt-in: other FX models have different CPU codes.
fn simulator_properties(
    explicit: bool,
    mut set: impl FnMut(&str, i32) -> Result<()>,
) -> Result<()> {
    set("ActUnitType", 0x30)?;
    set("ActTargetSimulator", 0)?;
    if explicit {
        set("ActCpuType", 0x208)?;
        set("ActProtocolType", 0x06)?;
    }
    Ok(())
}
fn configure(dispatch: &Dispatch) -> Result<()> {
    let explicit = match std::env::var("GXWORKS2_MX_PROFILE").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("simulator2") => false,
        Ok("fx3u-explicit") => true,
        _ => return Err("GXWORKS2_MX_PROFILE 须为 simulator2 或 fx3u-explicit".into()),
    };
    simulator_properties(explicit, |name, v| dispatch.fixed_property(name, v))?;
    // Recheck the route after all property setters, before opening COM.
    for (key, expected) in [("ActUnitType", 0x30), ("ActTargetSimulator", 0)] {
        let value = dispatch.invoke(key, DISPATCH_PROPERTYGET, &mut [])?;
        if i32::try_from(&value).ok() != Some(expected) {
            return Err(format!("MX 模拟路由 {key} 已变化"));
        }
    }
    Ok(())
}

pub struct Mx {
    dispatch: Dispatch,
    _apartment: Apartment,
    engine: Engine,
    opened: bool,
}
impl Mx {
    pub fn available() -> Result<()> {
        let _apt = Apartment::new()?;
        let obj = Dispatch::open(Self::progid())?;
        configure(&obj)
    }
    fn progid() -> &'static str {
        if cfg!(target_pointer_width = "32") {
            "ActProgType.ActProgType"
        } else {
            "ActProgType64.ActProgType64"
        }
    }
    pub fn connect(engine: Engine) -> Result<Self> {
        let apartment = Apartment::new()?;
        let dispatch = Dispatch::open(Self::progid())?;
        // SH-082395ENG §10.11: UNIT_SIMULATOR2, target 0 for the FX simulator.
        // No serial, network, logical-station, or external target is accepted.
        configure(&dispatch)?;
        engine.check()?;
        dispatch.method("Open", &mut [])?;
        let client = Self {
            dispatch,
            _apartment: apartment,
            engine,
            opened: true,
        };
        client.ensure_instance()?;
        Ok(client)
    }
    pub fn engine(&self) -> &Engine {
        &self.engine
    }
}
impl Backend for Mx {
    fn pid(&self) -> u32 {
        self.engine.pid
    }
    fn ensure_instance(&self) -> Result<()> {
        self.engine.check()
    }
    fn read(&mut self, d: &str) -> Result<i32> {
        // SH-082395ENG §11 GetDevice uses LONG and returns both words of FX CN200+.
        // GetDevice2, which returns only the low word, is intentionally not used.
        let mut val = 0i32;
        let byref = VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                    vt: VT_BYREF | VT_I4,
                    Anonymous: VARIANT_0_0_0 { plVal: &mut val },
                    ..Default::default()
                }),
            },
        };
        self.dispatch
            .method("GetDevice", &mut [byref, VARIANT::from(d)])?;
        Ok(val)
    }
    fn read_pair(&mut self, low: &str, high: &str) -> Result<i32> {
        read_pair_consistent(|dev| self.read(dev), low, high)
    }
    fn input(&mut self, d: &str, value: i32) -> Result<()> {
        if d.strip_prefix('X').is_none_or(|s| {
            s.is_empty()
                || !s.bytes().all(|c| (b'0'..=b'7').contains(&c))
                || u32::from_str_radix(s, 8).map_or(true, |n| n > 0o377)
        }) || !(0..=1).contains(&value)
        {
            return Err("MX 仅允许虚拟 X 输入".into());
        }
        self.engine.check()?;
        self.dispatch
            .method("SetDevice", &mut [value.into(), VARIANT::from(d)])
    }
}
impl Drop for Mx {
    fn drop(&mut self) {
        if self.opened {
            let _ = self.dispatch.method("Close", &mut []);
        }
    }
}

/// 通过 high -> low -> high 一致性重读避免跨进程 COM 读取 32 位双字时高低字进位撕裂。
fn read_pair_consistent(
    mut read_word: impl FnMut(&str) -> Result<i32>,
    low: &str,
    high: &str,
) -> Result<i32> {
    for _ in 0..5 {
        let hi1 = read_word(high)? & 0xffff;
        let lo = read_word(low)? & 0xffff;
        let hi2 = read_word(high)? & 0xffff;
        if hi1 == hi2 {
            return Ok(lo | (hi1 << 16));
        }
    }
    Err(format!("MX 双字 {low}/{high} 在采样期间持续进位变化，已拒绝返回撕裂数值"))
}

#[test]
fn read_pair_consistent_retries_torn_carry_and_fails_closed() {
    // 第 1 轮模拟低字进位期间高字由 0 跳变为 1，第 2 轮稳定后返回正确双字 0x0001_0002。
    let mut seq = [0, 0xffff, 1, 1, 2, 1].into_iter();
    let value = read_pair_consistent(|_| Ok(seq.next().unwrap()), "D8340", "D8341").unwrap();
    assert_eq!(value, 0x0001_0002);

    // 持续撕裂超过重试上限时 fail-closed 拒绝返回脏值。
    let mut counter = 0i32;
    let err = read_pair_consistent(
        |_| {
            counter += 1;
            Ok(counter)
        },
        "D8340",
        "D8341",
    )
    .unwrap_err();
    assert!(err.contains("撕裂"), "{err}");
}

#[test]
fn explicit_simulator_properties_are_fixed_and_fail_closed() {
    let mut calls = Vec::new();
    simulator_properties(true, |k, v| {
        calls.push((k.to_owned(), v));
        Ok(())
    })
    .unwrap();
    assert_eq!(
        calls,
        vec![
            ("ActUnitType".into(), 48),
            ("ActTargetSimulator".into(), 0),
            ("ActCpuType".into(), 520),
            ("ActProtocolType".into(), 6)
        ]
    );
    assert!(simulator_properties(true, |k, _| if k == "ActCpuType" {
        Err("bad readback".into())
    } else {
        Ok(())
    })
    .is_err());
    let mut count = 0;
    simulator_properties(false, |_, _| {
        count += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(count, 2);
}
