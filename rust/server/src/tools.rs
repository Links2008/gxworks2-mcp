use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod approval;
mod device;
pub(crate) mod mc;
mod ports;
mod serial;

struct Skill {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    content: &'static str,
}

macro_rules! skill {
    ($name:literal, $title:literal, $description:literal) => {
        Skill {
            name: $name,
            title: $title,
            description: $description,
            content: include_str!(concat!(
                "../../../src/gxworks2_mcp/data/skills/",
                $name,
                "/SKILL.md"
            )),
        }
    };
}

const SKILLS: &[Skill] = &[
    skill!(
        "mitsubishi-io-planner",
        "三菱软元件与标签规划",
        "新增或修改地址规划时核对占用、隐含多字范围、保留区及接线依据"
    ),
    skill!(
        "mitsubishi-mode-review",
        "三菱模式与报警审查",
        "审查手动/自动、暂停/停止、报警锁存及复位的优先级和输出控制"
    ),
    skill!(
        "mitsubishi-scenario-tests",
        "三菱工艺场景验收",
        "将明确的工艺要求转换为正常、异常及恢复场景，复用真实仿真批量验收"
    ),
];

pub fn supports(name: &str) -> bool {
    matches!(
        name,
        "gx_skill_list"
            | "gx_skill_read"
            | "gx_device_describe"
            | "plc_list_ports"
            | "plc_probe"
            | "plc_read"
            | "plc_write"
            | "plc_remote_control"
            | "plc_find_ports"
            | "plc_probe_serial"
    ) || gx_author::TOOLS.contains(&name)
        || gxw_reader::TOOLS.contains(&name)
        || gx_native_host::TOOLS.contains(&name)
        || gx_desktop::TOOLS.contains(&name)
        || gx_simulator::TOOLS.contains(&name)
}

pub fn call(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "gx_skill_list" => {
            let skills: Vec<_> = SKILLS
                .iter()
                .map(|s| {
                    json!({"name":s.name, "title":s.title,
                "description":s.description, "version":"1.0.0"})
                })
                .collect();
            Ok(json!({"ok":true, "skills":skills}))
        }
        "gx_skill_read" => {
            let key = args["name"].as_str().ok_or("name must be a string")?;
            let Some(s) = SKILLS.iter().find(|s| s.name == key) else {
                return Ok(
                    json!({"ok":false,"error":"未知工程技能；使用 gx_skill_list 查询可用名称"}),
                );
            };
            let content = s.content.replace("\r\n", "\n");
            Ok(
                json!({"ok":true,"name":s.name,"version":"1.0.0","content":content,
                      "sha256":format!("{:x}",Sha256::digest(content.as_bytes())),
                      "role":"工程指导；程序仍需原生编译、读回及适用范围内的验收"}),
            )
        }
        "gx_device_describe" => device::describe(args),
        "plc_list_ports" => ports::inventory(),
        "plc_probe" => Ok(mc::probe(args)),
        "plc_read" => Ok(mc::read(args)),
        "plc_write" | "plc_remote_control" => Ok(mc::operator_command(name, args)),
        "plc_find_ports" => mc::find_ports(args),
        "plc_probe_serial" if args["backend"] == "gxworks2" => Ok(gx_desktop::serial_probe(args)),
        "plc_probe_serial" => serial::probe(args),
        "gx_simulator_start" | "gx_simulator_stop" if args["confirm"] == true => {
            let _guard =
                match gx_native_host::simulator_transition_guard(name == "gx_simulator_start") {
                    Ok(guard) => guard,
                    Err(e) => return Ok(json!({"ok":false,"error":e,"physicalPlc":false})),
                };
            gx_simulator::call(name, args).unwrap()
        }
        "gx_diagnose_output" if args["snapshot"].is_null() => Ok(gx_simulator::diagnose(args)),
        "gx_sfc_preview" if !args["spec"].is_null() => gx_native_host::call(name, args).unwrap(),
        _ => gx_author::call(name, args)
            .or_else(|| gxw_reader::call(name, args))
            .or_else(|| gx_native_host::call(name, args))
            .or_else(|| gx_desktop::call(name, args))
            .or_else(|| gx_simulator::call(name, args))
            .unwrap_or_else(|| Err(format!("Unknown tool: {name}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_skill_cannot_select_a_file() {
        assert_eq!(
            call("gx_skill_read", &json!({"name":"../main.rs"})).unwrap()["ok"],
            false
        );
    }
}
