use crate::{
    gui::{dialogs, wait, wide, Session, Window},
    text, Result,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use winreg::{enums::*, RegKey};

const SETUP: &str = "连接目标设置 Connection1";
const SERIES: &str = "PLC系列选择";
const SERIAL: &str = "计算机侧 I/F 串行详细设置";
const ROUTE: &str = "连接路径一览";
const MESSAGE: &str = "MELSOFT应用程序";
const SPEEDS: &[(i32, &str)] = &[
    (9600, "9.6Kbps"),
    (19200, "19.2Kbps"),
    (38400, "38.4Kbps"),
    (57600, "57.6Kbps"),
    (115200, "115.2Kbps"),
];

fn parse_message(msg: &str, baud: i32) -> Value {
    use regex::Regex;
    let compact: String = msg.chars().filter(|c| !c.is_whitespace()).collect();
    let model = r"FX\d[A-Z]+?(?:-\d[A-Z0-9-]*?)?(?:\(C\))?";
    let family = format!(r"{model}(?:/{model})?");
    let ok = Regex::new(&format!(
        r"^(?:已成功与({family})(?:CPU)?连接|与({family})(?:CPU)?连接成功)[。.！!]?$"
    ))
    .unwrap();
    let error = Regex::new(r"(?i)<ES:([0-9a-f]{8})>")
        .unwrap()
        .captures(msg)
        .map(|m| m[1].to_ascii_lowercase());
    let cpu = ok
        .captures(&compact)
        .and_then(|m| m.get(1).or_else(|| m.get(2)))
        .map(|s| s.as_str());
    let status = if cpu.is_some() {
        "connected"
    } else if error.is_some() || compact.starts_with("无法与PLC通信") {
        "communication_failed"
    } else {
        "unrecognized_result"
    };
    json!({"baud":baud,"status":status,"cpu_type":cpu,"errorCode":error,"message":msg})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identifies_only_an_explicit_vendor_success() {
        for (msg, cpu) in [
            ("已成功与 FX3U/FX3UC CPU 连接。", "FX3U/FX3UC"),
            ("与 FX3U-64M CPU 连接成功。", "FX3U-64M"),
        ] {
            let a = parse_message(msg, 9600);
            assert_eq!(a["cpu_type"], cpu);
            assert_eq!(a["status"], "connected");
        }
        let failed = parse_message("无法与PLC通信。\n<ES:0180840B>", 115200);
        assert_eq!(failed["status"], "communication_failed");
        assert_eq!(failed["errorCode"], "0180840b");
        assert_eq!(
            parse_message("与 FX3U 连接是否成功？", 9600)["status"],
            "unrecognized_result"
        );
    }
}
struct GuiProbe {
    ui: Session,
    owned: Vec<(Window, String)>,
    stage: &'static str,
    pending: bool,
}
impl GuiProbe {
    fn new() -> Result<Self> {
        let ui = Session::attach("")?;
        if ui.frame.label() != "MELSOFT系列 GX Works2" {
            return Err("请保留一个未打开工程的简体中文 GX Works2 窗口，再测试串口。".into());
        }
        Ok(Self {
            ui,
            owned: vec![],
            stage: "gx_window",
            pending: false,
        })
    }
    fn check(&self) -> Result<()> {
        if dialogs(self.ui.pid)
            .into_iter()
            .all(|w| self.owned.iter().any(|(h, t)| *h == w && *t == w.label()))
        {
            Ok(())
        } else {
            Err("GX Works2 出现其他对话框，已保留窗口。".into())
        }
    }
    fn opened(&mut self, title: &str, timeout: f64) -> Result<Window> {
        let w = wait(timeout, title, || {
            let new: Vec<_> = dialogs(self.ui.pid)
                .into_iter()
                .filter(|w| !self.owned.iter().any(|(h, t)| h == w && *t == w.label()))
                .collect();
            (new.len() == 1 && new[0].label() == title).then(|| new[0])
        })?;
        self.owned.push((w, title.to_owned()));
        Ok(w)
    }
    fn close(&mut self, dialog: Window, button: Window) -> Result<()> {
        self.check()?;
        if !self
            .owned
            .iter()
            .any(|(h, t)| *h == dialog && *t == dialog.label())
        {
            return Err("窗口所有权无法核对".into());
        }
        let title = dialog.label();
        button.click()?;
        wait(4., "关闭本次对话框", || {
            (!dialogs(self.ui.pid)
                .iter()
                .any(|h| *h == dialog && h.label() == title))
            .then_some(())
        })?;
        self.owned.retain(|(h, _)| *h != dialog);
        Ok(())
    }
    fn setup(&mut self) -> Result<Window> {
        self.stage = "cpu_series";
        self.ui.menu(&["在线"], &["PLC读取"])?;
        let series = self.opened(SERIES, 5.)?;
        select(series.control(10002, "ComboBox", None)?, "FXCPU")?;
        self.stage = "connection_route";
        self.check()?;
        series.control(1, "Button", Some("确定"))?.click()?;
        let setup = self.opened(SETUP, 5.)?;
        self.owned.retain(|(h, _)| *h != series);
        if setup.control(1254, "Edit", None)?.label() != "FXCPU" {
            return Err("连接目标 CPU 不是 FXCPU".into());
        }
        setup
            .control(1001, "Button", Some("连接路径一览(&L)..."))?
            .click()?;
        let route = self.opened(ROUTE, 5.)?;
        let summary = route.control(1152, "Static", None)?.label();
        self.close(route, route.control(2, "Button", Some("取消"))?)?;
        if summary.split_whitespace().collect::<Vec<_>>() != ["1", "串行通信CPU模块连接"] {
            return Err(format!("当前通路不是 CPU 串行直连: {summary}"));
        }
        Ok(setup)
    }
    fn attempt(&mut self, setup: Window, port: &str, baud: i32, label: &str) -> Result<Value> {
        self.stage = "serial_settings";
        self.check()?;
        setup.control(1134, "Static", Some("Serial\nUSB"))?;
        let icon = setup.control(1003, "Button", Some("1"))?;
        icon.post(WM_LBUTTONDOWN, 1, 0)?;
        icon.post(WM_LBUTTONUP, 0, 0)?;
        icon.post(WM_LBUTTONDBLCLK, 1, 0)?;
        icon.post(WM_LBUTTONUP, 0, 0)?;
        let d = self.opened(SERIAL, 5.)?;
        let radio = d.control(40962, "Button", Some("RS-232C"))?;
        if radio.send(BM_GETCHECK, 0, 0)? != 1 {
            radio.click()?;
            wait(2., "选择串行接口", || {
                (radio.send(BM_GETCHECK, 0, 0).ok() == Some(1)).then_some(())
            })?
        }
        select(
            d.control(1114, "ComboBox", None)?,
            &format!("COM {}", &port[3..]),
        )?;
        select(d.control(1259, "ComboBox", None)?, label)?;
        self.close(d, d.control(1, "Button", Some("确定"))?)?;
        if setup.control(1056, "Edit", None)?.label().replace(' ', "") != port
            || setup.control(1057, "Edit", None)?.label() != label
        {
            return Err("设置读回不同，通信测试未执行".into());
        }
        self.stage = "communication_result";
        self.check()?;
        setup
            .control(1000, "Button", Some("通信测试(&T)"))?
            .click()?;
        self.pending = true;
        let message = self.opened(MESSAGE, 12.)?;
        let msg = message
            .children()
            .into_iter()
            .filter(|w| w.class() == "Static")
            .map(|w| w.label())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let result = parse_message(msg.trim(), baud);
        if result["status"] != "unrecognized_result" {
            let buttons: Vec<_> = message
                .children()
                .into_iter()
                .filter(|b| b.visible() && b.class() == "Button")
                .collect();
            if buttons.len() != 1 || buttons[0].label() != "确定" {
                return Err("通信结果包含未知选项，已保留窗口".into());
            }
            self.close(message, buttons[0])?;
            self.pending = false;
        }
        Ok(result)
    }
    fn finish(&mut self) -> Result<()> {
        if self.pending {
            return Err("GX Works2 尚有待处理的通信测试窗口。".into());
        }
        self.check()?;
        for (h, t) in self.owned.clone().into_iter().rev() {
            if dialogs(self.ui.pid).contains(&h) && h.label() == t {
                self.close(h, h.control(2, "Button", Some("取消"))?)?
            }
        }
        Ok(())
    }
}
fn select(combo: Window, value: &str) -> Result<()> {
    if !combo.enabled() {
        return Err("串口选项不可用".into());
    }
    let v = wide(value);
    let index = combo.send(CB_FINDSTRINGEXACT, usize::MAX, v.as_ptr() as isize)?;
    if index >= combo.send(CB_GETCOUNT, 0, 0)?
        || index > u16::MAX as usize
        || combo.send(CB_SETCURSEL, index, 0)? != index
    {
        return Err(format!("GX 未提供 {value}"));
    }
    let parent = Window(unsafe { GetParent(combo.0) });
    parent.send(
        WM_COMMAND,
        ((CBN_SELCHANGE as usize) << 16) | (combo.id() as usize),
        combo.0 as isize,
    )?;
    if combo.send(CB_GETCURSEL, 0, 0)? != index || combo.label() != value {
        return Err(format!("GX 选项读回不匹配 {value}"));
    }
    Ok(())
}
pub fn probe(a: &Value) -> Value {
    let p = text(a, "port", "")
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    let valid = p.strip_prefix("COM").is_some_and(|n| {
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|c| c.is_ascii_digit())
    });
    let mut r = json!({"ok":false,"port":if valid{json!(p)}else{Value::Null},"portRegistered":null,"connected":false,"plcVerified":false,"cpu_type":null,"attempts":[],"writes":0,"backend":"gxworks2"});
    let mut fail = |status: &str, msg: &str| {
        r["status"] = json!(status);
        r["error"] = json!(msg);
        r.clone()
    };
    if a["backend"] != "gxworks2" {
        return fail(
            "invalid_backend",
            "请明确指定 gxworks2 以调用可选桌面通信测试。",
        );
    }
    if !valid {
        return fail("invalid_port", "请明确指定一个 COM 口，例如 COM7。");
    }
    let requested = if a["baud"].is_null() {
        None
    } else if let Some(n) = a["baud"]
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .filter(|n| SPEEDS.iter().any(|s| s.0 == *n))
    {
        Some(n)
    } else {
        return fail("invalid_baud", "请选择受支持的波特率。");
    };
    let mut kinds = BTreeSet::new();
    match RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"HARDWARE\DEVICEMAP\SERIALCOMM", KEY_READ)
    {
        Ok(key) => {
            for item in key.enum_values() {
                let (name, _) = match item {
                    Ok(v) => v,
                    Err(e) => return fail("inventory_failed", &e.to_string()),
                };
                if key
                    .get_value::<String, _>(&name)
                    .is_ok_and(|v| v.trim().eq_ignore_ascii_case(&p))
                {
                    let s = name.to_ascii_lowercase();
                    kinds.insert(s.contains("bthmodem") || s.contains("bthenum"));
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return fail("inventory_failed", &e.to_string()),
    }
    r["portRegistered"] = json!(!kinds.is_empty());
    if kinds.len() != 1 {
        r["stage"] = json!("port_inventory");
        r["status"] = json!(if kinds.is_empty() {
            "port_not_registered"
        } else {
            "port_ambiguous"
        });
        return r;
    }
    let mut gui = match GuiProbe::new() {
        Ok(x) => x,
        Err(e) => {
            r["status"] = json!("gx_unavailable");
            r["stage"] = json!("gx_window");
            r["error"] = json!(e);
            return r;
        }
    };
    let result = gui.setup().and_then(|setup| {
        for &(baud, label) in SPEEDS {
            if requested.is_some_and(|v| v != baud) {
                continue;
            }
            r["baud"] = json!(baud);
            let attempt = gui.attempt(setup, &p, baud, label)?;
            r["attempts"].as_array_mut().unwrap().push(attempt.clone());
            for k in ["cpu_type", "status", "errorCode"] {
                r[k] = attempt[k].clone()
            }
            let ok = attempt["status"] == "connected";
            r["connected"] = json!(ok);
            r["ok"] = json!(ok);
            r["plcVerified"] = json!(ok && attempt["cpu_type"].is_string());
            if attempt["errorCode"] != "0180840b"
                || !attempt["message"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("无法与PLC通信"))
            {
                break;
            }
        }
        Ok(())
    });
    r["stage"] = json!(gui.stage);
    if let Err(e) = result {
        r["status"] = json!("gx_unavailable");
        r["error"] = json!(e)
    }
    if let Err(e) = gui.finish() {
        r["cleanupError"] = json!(e)
    }
    r
}
