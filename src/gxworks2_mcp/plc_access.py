"""Operator-managed access policy for the MCP server's live PLC tools."""

from __future__ import annotations

import json
import os
from ipaddress import IPv4Address
from pathlib import Path
from types import SimpleNamespace

from .locking import project_lock
from .mcprotocol import MCProtocolError, Transport, normalize_port, normalize_transport


class PlcAccessError(ValueError):
    """The server could not authorize a live MC operation."""


def _endpoint(host: str, port: int, transport: str) -> tuple[str, int, Transport]:
    try:
        address = IPv4Address(host.strip())
    except (AttributeError, ValueError) as exc:
        raise PlcAccessError("实体 PLC 目标必须使用 IPv4 地址") from exc
    if address.is_unspecified or address.is_multicast or int(address) == 0xFFFFFFFF:
        raise PlcAccessError("实体 PLC 目标必须使用单播 IPv4 地址")
    try:
        return str(address), normalize_port(port), normalize_transport(transport)
    except MCProtocolError as exc:
        raise PlcAccessError(str(exc)) from exc


def _configured_endpoints() -> set[tuple[str, int, Transport]]:
    setting = os.environ.get("GXWORKS2_PLC_ALLOWLIST", "").strip()
    if not setting:
        return set()
    allowed = set()
    try:
        for entry in setting.split(","):
            scheme, target = entry.strip().split("://", 1)
            address, port_text = target.rsplit(":", 1)
            allowed.add(_endpoint(address, int(port_text), scheme))
    except ValueError as exc:
        raise PlcAccessError("实体 PLC 白名单格式无效，应为逗号分隔的 tcp://IPv4:端口 或 udp://IPv4:端口") from exc
    return allowed


def allowed_endpoint(host: str, port: int, transport: str) -> tuple[str, int, Transport]:
    """Return a numeric endpoint only if the operator listed the exact tuple."""
    requested = _endpoint(host, port, transport)
    allowed = _configured_endpoints()
    if not allowed:
        raise PlcAccessError("服务端尚未配置实体 PLC 白名单 GXWORKS2_PLC_ALLOWLIST")
    if requested not in allowed:
        raise PlcAccessError("实体 PLC 地址、端口和传输协议未获服务端白名单授权")
    return requested


def remote_control_enabled() -> bool:
    return os.environ.get("GXWORKS2_PLC_REMOTE_CONTROL") == "1"


def _configured_approval_path() -> Path | None:
    setting = os.environ.get("GXWORKS2_PLC_APPROVAL_FILE", "")
    if not setting:
        return None
    try:
        path = Path(setting).expanduser()
    except (RuntimeError, ValueError) as exc:
        raise PlcAccessError("实体 PLC 人工授权文件路径无效") from exc
    if not path.is_absolute():
        raise PlcAccessError("实体 PLC 人工授权文件必须使用绝对路径")
    return path


def access_status() -> dict[str, object]:
    """Summarize the local settings without contacting PLCs or opening approvals."""
    try:
        count = len(_configured_endpoints())
        allowlist = "configured" if count else "not_configured"
    except PlcAccessError:
        count = 0
        allowlist = "invalid"
    try:
        approval = "configured" if _configured_approval_path() is not None else "not_configured"
    except PlcAccessError:
        approval = "invalid"
    return {
        "allowlistStatus": allowlist,
        "allowedEndpointCount": count,
        "remoteControlEnabled": remote_control_enabled(),
        "approvalPathStatus": approval,
    }


def consume_approval(operation: dict[str, object]) -> None:
    """Consume one matching file from the operator before attempting a connection."""
    path = _configured_approval_path()
    if path is None:
        raise PlcAccessError("服务端尚未配置实体 PLC 人工授权文件 GXWORKS2_PLC_APPROVAL_FILE")
    try:
        path = path.resolve(strict=True)
        if not path.is_file():
            raise PlcAccessError("实体 PLC 人工授权必须是一个 JSON 文件")
        # Reuse the server's cross-process file lock to serialize consumption.
        with project_lock(SimpleNamespace(root=path)):
            try:
                approved = json.loads(path.read_text(encoding="utf-8-sig"))
            except (UnicodeError, json.JSONDecodeError) as exc:
                raise PlcAccessError("实体 PLC 人工授权文件不是有效的 UTF-8 JSON") from exc
            if json.dumps(approved, sort_keys=True) != json.dumps(operation, sort_keys=True):
                raise PlcAccessError("本次实体 PLC 操作与人工授权内容不匹配")
            path.unlink()
    except FileNotFoundError as exc:
        raise PlcAccessError("本次操作缺少实体 PLC 一次性人工授权") from exc
    except OSError as exc:
        raise PlcAccessError("服务端无法读取或消耗实体 PLC 人工授权") from exc
