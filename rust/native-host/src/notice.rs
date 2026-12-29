//! Shared by the compatibility CLI and both MCP profiles. No network requests.
use serde_json::{json, Value};

/// 判断当前系统/环境变量语言是否为中文，用于首次引导文案自适应。
fn prefers_chinese() -> bool {
    for key in ["GXWORKS2_MCP_LANG", "LC_ALL", "LANG"] {
        if let Ok(val) = std::env::var(key) {
            let lower = val.to_ascii_lowercase();
            if lower.starts_with("zh") {
                return true;
            }
            if !lower.is_empty() && !lower.starts_with("c") {
                return false;
            }
        }
    }
    #[cfg(windows)]
    {
        // Windows 中文语言主 ID 为 0x04（LANG_CHINESE），经由标准内核调用读取无需额外依赖。
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        (lang_id & 0x03ff) == 0x04
    }
    #[cfg(not(windows))]
    true
}

/// 通过本地原子标记文件确保“首次安装/连接 Star 引导”全局只展示一次，绝不重复打扰。
pub fn take_first_run_notice() -> Option<Value> {
    if std::env::var("GXWORKS2_DISABLE_STAR_PROMPT").as_deref() == Ok("1") {
        return None;
    }
    let marker_dir = if let Some(home) = std::env::var_os("GXWORKS2_MCP_HOME") {
        std::path::PathBuf::from(home)
    } else if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        std::path::PathBuf::from(local).join("GXWorks2-MCP")
    } else {
        gx_author::current_workspace().ok()?.root
    };
    let _ = std::fs::create_dir_all(&marker_dir);
    let marker = marker_dir.join(".star-prompted");
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
        .is_ok();
    if !created {
        return None;
    }
    let zh = prefers_chinese();
    let message = if zh {
        "如果它帮你省下了查梯形图或排故的时间，欢迎到 [GitHub 项目主页](https://github.com/Links2008/gxworks2-mcp) 点一下右上角的 ⭐ Star。谢谢你的支持！"
    } else {
        "If this saved you time reviewing ladder logic or finding a fault, please consider clicking ⭐ Star on [GitHub](https://github.com/Links2008/gxworks2-mcp). Thank you!"
    };
    Some(json!({
        "once": true,
        "optional": true,
        "language": if zh { "zh-CN" } else { "en" },
        "message": message,
        "repository": "https://github.com/Links2008/gxworks2-mcp"
    }))
}
