use rmcp::model::Tool;
use serde_json::json;
use std::{io, sync::Arc};

const CORE: &[&str] = &[
    "gx_workspace_status",
    "gx_gxw_capabilities",
    "gx_project_read",
    "gx_gxw_st_compare",
    "gx_build_ladder",
    "gx_gxw_patch",
    "gx_sfc_write",
    "gx_change_impact",
    "gx_diagnose_output",
    "gx_simulator_status",
    "gx_simulator_session",
    "gx_simulator_read",
    "gx_simulator_inputs",
    "gx_simulator_verify",
    "gx_device_describe",
    "gx_skill_read",
    "gx_handover_export",
    "gx_handover_verify",
    "plc_list_ports",
    "plc_probe_serial",
];

#[derive(Clone, Copy)]
pub enum Profile {
    Core,
    Legacy,
}

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

impl Profile {
    pub fn from_env() -> io::Result<Self> {
        match std::env::var("GXWORKS2_MCP_TOOL_PROFILE").as_deref() {
            Ok("core") | Err(std::env::VarError::NotPresent) => Ok(Self::Core),
            Ok("legacy") => Ok(Self::Legacy),
            _ => Err(invalid("GXWORKS2_MCP_TOOL_PROFILE 须为 core 或 legacy")),
        }
    }

    pub fn instructions(self) -> &'static str {
        match self {
            Self::Core => include_str!("../instructions_core.txt"),
            Self::Legacy => include_str!("../instructions.txt"),
        }
    }

    pub fn tools(self) -> io::Result<Vec<Tool>> {
        let legacy: Vec<Tool> =
            serde_json::from_str(include_str!("../contracts.json")).map_err(invalid)?;
        if matches!(self, Self::Legacy) {
            return Ok(legacy);
        }
        let overrides: Vec<Tool> =
            serde_json::from_str(include_str!("../core_contracts.json")).map_err(invalid)?;
        CORE.iter()
            .map(|name| {
                overrides
                    .iter()
                    .chain(&legacy)
                    .find(|tool| tool.name == *name)
                    .cloned()
                    .map(core_contract)
                    .ok_or_else(|| invalid(format!("缺少核心工具 {name}")))
            })
            .collect()
    }

    pub fn core(self) -> bool {
        matches!(self, Self::Core)
    }
}

fn core_contract(mut tool: Tool) -> Tool {
    // Core tools return one JSON text block. Legacy clients keep their declared result envelope.
    tool.output_schema = None;
    let schema = Arc::make_mut(&mut tool.input_schema);
    schema.insert("additionalProperties".into(), json!(false));
    match tool.name.as_ref() {
        "gx_build_ladder" => {
            schema.get_mut("properties").unwrap().as_object_mut().unwrap().insert("compile_native".into(),
              json!({"type":"boolean","default":true,"description":"false 时离线另存单 MAIN 梯形图源码副本，必须在目标版本转换检查。"}));
        }
        "gx_sfc_write" => {
            tool.description = Some(
                "FX SFC 定向编辑支持已核验的 2–6 块工程，spec 生成限双块。默认预览，另存需确认。"
                    .into(),
            );
            schema.remove("required");
            let fields = schema
                .get_mut("properties")
                .unwrap()
                .as_object_mut()
                .unwrap();
            fields.insert("dry_run".into(), json!({"type":"boolean","default":true}));
            fields.insert("source_sha256".into(),
                json!({"type":"string","pattern":"^[a-f0-9]{64}$","description":"编辑已有工程时沿用预览返回的源哈希。"}));
            fields.insert("preview_id".into(),
                json!({"type":"string","pattern":"^[a-f0-9]{64}$","description":"定向另存时传回同一操作的 previewId。"}));
        }
        "gx_simulator_verify" => {
            schema
                .get_mut("properties")
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("project_name");
            tool.description =
                Some("确认后对当前虚拟 CPU 批量写入 X，核对期望、保持、超时和禁止组合。".into());
        }
        "plc_probe_serial" => {
            schema
                .get_mut("properties")
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("backend");
            tool.description = Some("后台向指定 COM 发送 FX 只读 D8001 探测帧。".into());
        }
        "gx_skill_read" => {
            schema.get_mut("properties").unwrap()["name"]["enum"] = json!([
                "mitsubishi-io-planner",
                "mitsubishi-mode-review",
                "mitsubishi-scenario-tests"
            ]);
        }
        _ => {}
    }
    tool
}
