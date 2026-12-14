use std::{env, path::PathBuf, process::Command};

pub fn mcp_command() -> Command {
    let packaged = env::var_os("GXWORKS2_TEST_EXE");
    let mut command = Command::new(
        packaged
            .clone()
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_gxworks2-mcp").into()),
    );
    if packaged.is_some() {
        // A release must resolve its companion binaries beside the running EXE.
        command.env_clear();
        for name in [
            "SystemRoot",
            "WINDIR",
            "SystemDrive",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "LOCALAPPDATA",
            "APPDATA",
            "PROGRAMDATA",
            "COMSPEC",
        ] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
        if let Some(root) = env::var_os("SystemRoot").or_else(|| env::var_os("WINDIR")) {
            let root = PathBuf::from(root);
            command.env(
                "PATH",
                env::join_paths([root.join("System32"), root]).unwrap(),
            );
        }
    }
    for name in [
        "GXWORKS2_MCP_TRANSPORT",
        "GXWORKS2_MCP_TOOL_PROFILE",
        "GXWORKS2_MCP_PORT",
        "GXWORKS2_PLC_ALLOWLIST",
        "GXWORKS2_MC_FX3U_ENDPOINTS",
        "GXWORKS2_PLC_REMOTE_CONTROL",
        "GXWORKS2_PLC_APPROVAL_FILE",
    ] {
        command.env_remove(name);
    }
    command
}
