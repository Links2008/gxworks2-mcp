"""The public MCP tool catalog includes four explicit boolean hints per tool."""

import asyncio
import json
import os
from pathlib import Path
import sys

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


def test_tool_annotations_over_stdio(tmp_path):
    workspace = tmp_path / "absent-workspace"
    root = Path(__file__).resolve().parents[1]
    params = StdioServerParameters(
        command=sys.executable,
        args=["-X", "utf8", "-m", "gxworks2_mcp"],
        cwd=str(root),
        env={**os.environ, "GXWORKS2_MCP_HOME": str(workspace), "PYTHONPATH": str(root / "src")},
    )

    async def check_catalog():
        async with stdio_client(params) as (read, write):
            async with ClientSession(read, write) as client:
                await client.initialize()
                tools = {tool.name: tool for tool in (await client.list_tools()).tools}
                assert len(tools) == 51
                keys = ("readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint")
                hints = {}
                for name, tool in tools.items():
                    assert tool.annotations is not None, name
                    annotations = tool.annotations.model_dump(by_alias=True, exclude_none=True)
                    assert all(type(annotations.get(key)) is bool for key in keys), (name, annotations)
                    hints[name] = tuple(annotations[key] for key in keys)
                assert hints["gx_skill_list"] == hints["gx_simulator_status"] == (True, False, True, False)
                assert hints["gx_write_project"] == (False, False, True, False)
                assert hints["gx_gxw_open"] == (False, True, False, False)
                assert hints["gx_simulator_press"] == (False, True, False, False)
                assert hints["plc_probe"] == (True, False, True, True)
                assert hints["plc_remote_control"] == (False, True, False, True)
                description = tools["gx_gxw_open"].description
                assert all(term in description for term in ("import_into", "overwrite=true", "gxw_manifest.json", ".raw.bin"))
                projects = await client.call_tool("gx_project_list", {})
                assert json.loads(projects.content[0].text)["projects"] == []
                assert not workspace.exists()

    asyncio.run(check_catalog())
