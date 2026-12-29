use rmcp::model::Tool;
use serde_json::json;
use std::{io, sync::Arc};

const CORE: &[&str] = &[
    "gx_workspace_status",
    "gx_gxw_capabilities",
    "gx_project_read",
    "gx_project_scan",
    "gx_project_xref",
    "gx_project_explain",
    "gx_fault_trace",
    "gx_retest_plan",
    "gx_fault_replay",
    "gx_project_context",
    "gx_comm_review",
    "gx_comm_diagnose",
    "gx_dataflow",
    "gx_timing_chart",
    "gx_comment_batch",
    "gx_runtime_check",
    "gx_sfc_stall",
    "gx_fault_capture",
    "gx_retest_run",
    "gx_gxw_st_compare",
    "gx_build_ladder",
    "gx_gxw_patch",
    "gx_sfc_write",
    "gx_change_impact",
    "gx_safety_audit",
    "gx_io_table_check",
    "gx_baseline_drift",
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
    // Core clients already have the tool name and a localized description.
    // Discard presentation-only duplicates, never validation or safety annotations.
    tool.title = None;
    let schema = Arc::make_mut(&mut tool.input_schema);
    schema.insert("additionalProperties".into(), json!(false));
    schema.remove("title");
    if let Some(fields) = schema
        .get_mut("properties")
        .and_then(serde_json::Value::as_object_mut)
    {
        for field in fields
            .values_mut()
            .filter_map(serde_json::Value::as_object_mut)
        {
            field.remove("title");
            if matches!(
                field.get("description").and_then(|d| d.as_str()),
                Some("本地 .gxw 文件" | "可选，核对上次的 sourceSha256")
            ) {
                field.remove("description");
            }
            if field.get("default").is_some_and(|v| v.is_null() || v == "") {
                field.remove("default");
            }
        }
    }
    // Keep compact discovery within the existing wire budget. The complete
    // contracts remain available to legacy clients. Only prose is abbreviated.
    let summary = match tool.name.as_ref() {
        "gx_workspace_status" => "检查本机读取、编译和仿真环境。",
        "gx_gxw_capabilities" => "查 CPU 与格式支持，可核验 SFC 模板指纹。",
        "gx_project_read" => "读梯形图、SFC 或 Q 系列 ST，program 填完整块名。",
        "gx_project_scan" => "分块读源码和覆盖缺口。残段不可拼接回写。",
        "gx_project_xref" => "跨块查读写、隐式占用及 SFC 绑定。ST 仅词法。",
        "gx_project_explain" => "按地址解释条件和步序，保留原注释并建议草稿。",
        "gx_fault_trace" => "按快照追踪 FX 的 Y/M 阻断条件和缺采点。",
        "gx_retest_plan" => "比较 FX/Q 与基线，列影响及未执行用例。",
        "gx_fault_replay" => "回放 csv、recording 或 recording_id。归档另传源哈希。",
        "gx_project_context" => "load 读交接，save 全量存需源哈希，覆盖另需 revision。",
        "gx_comm_review" => "静态核查 FX3U 通信、站号、D 参数及串口格式。",
        "gx_dataflow" => "跨块查来源或去向，indices 可传 Z0..Z7 假设值。",
        "gx_comment_batch" => "预览批量补注释。保留原文，确认需源哈希和预览 ID，另存 FX3U 副本。",
        "gx_timing_chart" => "对照 csv、recording 或 recording_id，确认后另存 HTML 时序图。",
        "gx_gxw_st_compare" => "比较两份 Q 系列 ST，续页回传 nextCursor。",
        "gx_change_impact" => "比较两版梯形图或指定 SFC 块。",
        "gx_safety_audit" => "静态查写重叠、互锁、急停覆盖、孤立步和 I/O 注释。",
        "gx_io_table_check" => "双向核验 CSV 点表、I/O 方向及注释，建议 device_comments。",
        "gx_baseline_drift" => "查基线与回读版的旁路、互锁删减、输出和预设值变化。",
        "gx_diagnose_output" => "按 snapshot 查输出条件，省略则读当前虚拟 CPU。",
        "gx_simulator_status" => "查仿真 PID、CPU 和 RUN/STOP。",
        "gx_simulator_read" => "读仿真点。X/Y 在 Q 为十六进制，FX 为八进制。",
        "gx_simulator_inputs" => "仿真写入。FX 仅 X，Q 需 pid，X/M 位、D 字。",
        "gx_device_describe" => "查软元件类型、进制及连续地址边界。",
        "gx_skill_read" => "按枚举名称读取工程指导。",
        "gx_handover_export" => "导出源指纹和会话证据至新 ZIP。",
        "gx_handover_verify" => "核对 ZIP 摘要及可选 source_path。",
        "plc_list_ports" => "列出 Windows 串口登记。",
        "gx_build_ladder" => {
            "FX2N/NC、FX3G/GC/GA/GE、FX3U/UC、Q03/04/06/13/26UDV 单 MAIN。il 或 rungs，dry_run 预览。"
        }
        "gx_gxw_patch" => "FX/Q 单 MAIN 差异预览。沿用源哈希、预览 ID 和操作，确认后另存。",
        _ => "",
    };
    if !summary.is_empty() {
        tool.description = Some(summary.to_owned().into());
    }
    match tool.name.as_ref() {
        "gx_build_ladder" => {
            let props = schema
                .get_mut("properties")
                .unwrap()
                .as_object_mut()
                .unwrap();
            for key in ["cpu", "dry_run", "limit", "path", "start"] {
                if let Some(o) = props
                    .get_mut(key)
                    .and_then(serde_json::Value::as_object_mut)
                {
                    o.remove("description");
                }
            }
            props.get_mut("il").unwrap()["description"] = json!("输出行末可用 // 写回路说明。");
            props.get_mut("rungs").unwrap()["description"] = json!("按扫描顺序提交全部回路。");
        }
        "gx_retest_run" => {
            tool.description = Some(
                "稳态复测仅改虚拟 X 并尝试恢复。执行传 pid、preview_id。通过需前后标记匹配。"
                    .into(),
            )
        }
        "gx_fault_capture" => {
            tool.description =
                Some("录波 arm 传 path、pid、devices、trigger。边沿计数加 build_id。".into())
        }
        "gx_runtime_check" => {
            tool.description =
                Some("仿真副本占 9D。加 edge_device、edge_memory 计双沿占 11D+1M。".into())
        }
        "gx_sfc_stall" => {
            tool.description = Some("查 SFC 活动步与转移阻断。传 snapshot 或虚拟 pid。".into())
        }
        "gx_sfc_write" => {
            tool.description = Some(
                "FX SFC 定向编辑支持已核验的 2–6 块工程，spec 生成限双块。预览传 template_path 可检查模板，分别看 specValid、templateChecked 和 templateReady。另存需确认。"
                    .into(),
            );
            schema.remove("required");
            let fields = schema
                .get_mut("properties")
                .unwrap()
                .as_object_mut()
                .unwrap();
            fields.insert("dry_run".into(), json!({"type":"boolean","default":true}));
        }
        "gx_simulator_verify" => {
            schema
                .get_mut("properties")
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("project_name");
            let props = schema.get_mut("properties").unwrap();
            props["path"] = json!({"type":"string","description":"归档关联的 GXW，不证明虚拟 CPU 已加载该程序"});
            props["program"] = json!({"type":"string"});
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
