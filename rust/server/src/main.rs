use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, service::RequestContext};
use serde_json::{Value, json};

mod catalog;
mod codex_config;
mod core;
mod schema;
mod sse;
mod tools;

struct Server {
    tools: Vec<Tool>,
    profile: catalog::Profile,
    evidence: gx_author::EvidenceStore,
}

impl Server {
    fn new() -> std::io::Result<Self> {
        let profile = catalog::Profile::from_env()?;
        let tools = profile.tools()?;
        let mut names = std::collections::BTreeSet::new();
        for tool in &tools {
            let supported = tools::supports(&tool.name)
                || core::shared(&tool.name)
                || profile.core() && core::supports(&tool.name);
            if !names.insert(tool.name.as_ref()) || !supported {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("duplicate tool or missing implementation: {}", tool.name),
                ));
            }
        }
        Ok(Self {
            tools,
            profile,
            evidence: Default::default(),
        })
    }
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("gxworks2", env!("CARGO_PKG_VERSION")))
            .with_instructions(self.profile.instructions())
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools.iter().find(|t| t.name == name).cloned()
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.tools.clone()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = Value::Object(request.arguments.unwrap_or_default());
        let tool = self.get_tool(&request.name).ok_or_else(|| {
            ErrorData::invalid_params(format!("Unknown tool: {}", request.name), None)
        })?;
        if let Err(issue) = schema::check(&Value::Object((*tool.input_schema).clone()), &args, "") {
            return Err(ErrorData::invalid_params(
                format!("{} 的参数 {} {}", tool.name, issue.field, issue.expected),
                Some(json!({"field":issue.field,"expected":issue.expected})),
            ));
        }
        let tool_has_output_schema = tool.output_schema.is_some();
        let profile = self.profile;
        let evidence = self.evidence.clone();
        let response = tokio::task::spawn_blocking(move || {
            if profile.core()
                || core::shared(&tool.name)
                || (tool.name == "gx_sfc_write" && args.get("dry_run").is_some())
            {
                core::call(&tool.name, &args, &evidence)
            } else {
                tools::call(&tool.name, &args)
            }
        })
        .await
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let mut value = match response {
            Ok(value) => value,
            Err(message) => {
                return Ok(CallToolResult::error(vec![ContentBlock::text(message)]).into());
            }
        };
        if request.name == "gx_workspace_status" && value.is_object() {
            if value["ok"] != false
                && let Some(notice) = gx_native_host::take_first_run_notice()
            {
                value["firstRunNotice"] = notice;
            }
            value["serverVersion"] = json!(env!("CARGO_PKG_VERSION"));
            value["toolProfile"] = json!(if profile.core() { "core" } else { "legacy" });
            value["toolCount"] = json!(self.tools.len());
            value["availableTools"] = json!(
                self.tools
                    .iter()
                    .map(|t| t.name.as_ref())
                    .collect::<Vec<_>>()
            );
            value["executable"] = json!(std::env::current_exe().ok());
            value["persistentEvidence"] = json!(
                std::env::var_os("GXWORKS2_EVIDENCE_DIR")
                    .is_some_and(|d| std::path::Path::new(&d).is_absolute())
            );
        }
        let text = match value {
            Value::String(text) => text,
            other => other.to_string(),
        };
        let mut result = CallToolResult::success(vec![ContentBlock::text(text.clone())]);
        if tool_has_output_schema {
            result.structured_content = Some(json!({"result": text}));
        }
        Ok(result.into())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "--codex-config-plan" => {
                println!(
                    "{}",
                    codex_config::run(&std::env::args().skip(2).collect::<Vec<_>>())
                );
                return Ok(());
            }
            "--version" | "-V" => {
                println!("gxworks2-mcp {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                println!(
                    "GX Works2 MCP Server ({})\n\
                     用法:\n\
                     \x20 gxworks2-mcp.exe                       以 MCP stdio 模式启动（供 AI 客户端调用）\n\
                     \x20 gxworks2-mcp.exe compat-test [选项]    运行本机四项兼容性自检\n\
                     \x20 gxworks2-mcp.exe --version             输出版本号\n\
                     \x20 gxworks2-mcp.exe --help                输出帮助\n\n\
                     项目主页: https://github.com/Links2008/gxworks2-mcp",
                    env!("CARGO_PKG_VERSION")
                );
                return Ok(());
            }
            #[cfg(windows)]
            "compat-test" => {
                return gx_native_host::compat::run(std::env::args().skip(2));
            }
            _ => {}
        }
    }
    let transport = std::env::var("GXWORKS2_MCP_TRANSPORT").unwrap_or_else(|_| "stdio".into());
    match transport.as_str() {
        "stdio" => Server::new()?
            .serve(rmcp::transport::stdio())
            .await?
            .waiting()
            .await
            .map(|_| ())?,
        "sse" | "streamable-http" => {
            let default_port = if transport == "sse" { "8931" } else { "8000" };
            let port = std::env::var("GXWORKS2_MCP_PORT")
                .unwrap_or_else(|_| default_port.into())
                .parse()?;
            if transport == "sse" {
                sse::run(port).await?;
            } else {
                sse::run_streamable(port).await?;
            }
        }
        _ => return Err(format!("Unknown MCP transport: {transport}").into()),
    }
    Ok(())
}
