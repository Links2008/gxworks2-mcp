"""Compatibility shim so one code base serves both MCP Python SDK generations.

mcp 1.x exposes mcp.server.fastmcp.FastMCP; mcp 2.x renamed it to
mcp.server.mcpserver.MCPServer and otherwise keeps the decorator API. Importing through
this module keeps server.py free of version branching.
"""

from __future__ import annotations

from typing import Any, Callable, TypeVar

SDK_GENERATION: int
McpServerClass: Any

try:  # mcp >= 2.0
    from mcp.server.mcpserver import Context as McpContext
    from mcp.server.mcpserver import MCPServer as McpServerClass  # type: ignore

    SDK_GENERATION = 2
except ImportError:  # mcp 1.x
    try:
        from mcp.server.fastmcp import Context as McpContext
        from mcp.server.fastmcp import FastMCP as McpServerClass  # type: ignore

        SDK_GENERATION = 1
    except ImportError as exc:  # pragma: no cover - no SDK installed at all
        raise SystemExit(
            "the MCP Python SDK is required: pip install 'mcp>=1.2.0'"
        ) from exc


ToolFunction = TypeVar("ToolFunction", bound=Callable[..., Any])


def tool_with_context(server: Any) -> Callable[[ToolFunction], ToolFunction]:
    """注册由 SDK 注入 ctx 的工具，兼容按注解对象识别上下文的 SDK 1.2。"""

    def register(function: ToolFunction) -> ToolFunction:
        function.__annotations__["ctx"] = McpContext
        server.tool()(function)
        return function

    return register


def create_server(name: str, instructions: str = "") -> Any:
    """Build a server instance on either SDK generation."""

    try:
        return McpServerClass(name, instructions=instructions or None)
    except TypeError:  # pragma: no cover - older 1.x signatures
        return McpServerClass(name)


def run_server(server: Any, transport: str = "stdio", port: int = 8931) -> None:
    """Run on stdio (default) or SSE, across SDK generations."""

    if transport == "sse":
        settings = getattr(server, "settings", None)
        if settings is not None and hasattr(settings, "port"):
            settings.port = port
    server.run(transport=transport)
