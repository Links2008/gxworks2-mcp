"""真机 MCP 工具的网络授权和逐次操作审批。"""

from __future__ import annotations

import json
import os
import secrets
import subprocess
import tempfile
import threading
import time
from dataclasses import dataclass
from ipaddress import IPv4Address
from pathlib import Path
from typing import Any

from .mcprotocol import MCProtocolError, Transport, normalize_port, normalize_transport

Endpoint = tuple[str, int, Transport]

ALLOWLIST_ENV = "GXWORKS2_MCP_PLC_ALLOWLIST"
REMOTE_CONTROL_ENV = "GXWORKS2_MCP_ENABLE_PLC_REMOTE_CONTROL"
APPROVERS_ENV = "GXWORKS2_MCP_PLC_ALLOWED_SIGNERS"
APPROVAL_NAMESPACE = "gxworks2-mcp-plc"
APPROVER = "gxworks2-operator"
_APPROVAL_TTL = 300
_MAX_PENDING_APPROVALS = 64
_MAX_SIGNATURE_LENGTH = 8192


class PlcSafetyError(ValueError):
    """服务端策略拒绝真机访问。"""


def plc_host(host: str) -> str:
    """使用 MC IPv4 字面地址，避免批准地址和实际连接的地址不一致。"""

    try:
        address = IPv4Address(host.strip())
    except (AttributeError, ValueError) as exc:
        raise PlcSafetyError("真机 PLC 地址必须是 IPv4 字面地址") from exc
    if address.is_unspecified or address.is_multicast or int(address) == 0xFFFFFFFF:
        raise PlcSafetyError("真机 PLC 地址必须指向单台设备")
    return str(address)


def allowed_endpoints() -> set[Endpoint]:
    raw = os.environ.get(ALLOWLIST_ENV, "").strip()
    if not raw:
        raise PlcSafetyError(f"真机白名单 {ALLOWLIST_ENV} 未配置")
    endpoints: set[Endpoint] = set()
    for entry in raw.split(","):
        address, separator, transport = entry.strip().partition("/")
        host, colon, port = address.partition(":")
        try:
            if not colon or not port.isascii() or not port.isdecimal():
                raise ValueError()
            endpoints.add((
                plc_host(host),
                normalize_port(int(port)),
                normalize_transport(transport if separator else "tcp"),
            ))
        except (ValueError, MCProtocolError) as exc:
            raise PlcSafetyError(
                f"{ALLOWLIST_ENV} 格式错误，需填写逗号分隔的 IPv4:端口[/tcp 或 /udp]"
            ) from exc
    return endpoints


def require_endpoint(host: str, port: int, transport: str) -> Endpoint:
    endpoint = (plc_host(host), normalize_port(port), normalize_transport(transport))
    if endpoint not in allowed_endpoints():
        raise PlcSafetyError("真机 PLC 的地址、端口和传输协议必须同时匹配白名单")
    return endpoint


def require_remote_control_enabled() -> None:
    if os.environ.get(REMOTE_CONTROL_ENV) != "1":
        raise PlcSafetyError(f"真机远程控制已关闭，需由服务管理员配置 {REMOTE_CONTROL_ENV}=1")


@dataclass(frozen=True)
class _PendingApproval:
    message: str
    expires_at: float
    session: object | None


@dataclass(frozen=True)
class _ApprovalTrust:
    path: Path
    signers: bytes


_pending: dict[str, _PendingApproval] = {}
_pending_lock = threading.Lock()


def _ssh_keygen_path() -> Path:
    if os.name == "nt":
        return Path(os.environ.get("SystemRoot", r"C:\Windows")) / "System32" / "OpenSSH" / "ssh-keygen.exe"
    return Path("/usr/bin/ssh-keygen")


def _load_approval_trust() -> _ApprovalTrust | None:
    signers = Path(os.environ.get(APPROVERS_ENV, ""))
    try:
        if signers.is_absolute() and signers.is_file():
            data = signers.read_bytes()
            if data:
                return _ApprovalTrust(signers, data)
    except OSError:
        pass  # 离线工具仍可启动，真机审批会拒绝并提示检查配置。
    return None


# 用启动时的公钥内容作为信任来源，运行期文件变动只能使审批失败。
_approval_trust = _load_approval_trust()


def _require_unchanged_signers(trust: _ApprovalTrust) -> None:
    try:
        if trust.path.is_file():
            with trust.path.open("rb") as file:
                if file.read(len(trust.signers) + 1) == trust.signers:
                    return
    except OSError as exc:
        raise PlcSafetyError("无法读取受信签名者文件，检查配置后重启服务") from exc
    raise PlcSafetyError("受信签名者文件已变更或移除，检查配置后重启服务")


def _approval_verifier() -> tuple[Path, _ApprovalTrust]:
    trust = _approval_trust
    if trust is None:
        raise PlcSafetyError(
            f"真机审批未配置，需为 {APPROVERS_ENV} 指定可读的受信签名者文件的绝对路径并重启服务"
        )
    _require_unchanged_signers(trust)
    keygen = _ssh_keygen_path()
    if not keygen.is_file():
        raise PlcSafetyError("真机审批需要系统 OpenSSH 的 ssh-keygen")
    return keygen, trust


def _approval_message(approval_id: str, operation: dict[str, Any]) -> str:
    return json.dumps(
        {"approval_id": approval_id, **operation}, sort_keys=True, allow_nan=False
    )


def _verify_signature(keygen: Path, signers: bytes, message: str, signature: str) -> None:
    if len(signature) > _MAX_SIGNATURE_LENGTH or not signature.isascii():
        raise PlcSafetyError("人工审批签名格式无效")
    signature = signature.replace("\r\n", "\n").strip()
    if not (
        signature.startswith("-----BEGIN SSH SIGNATURE-----\n")
        and signature.endswith("\n-----END SSH SIGNATURE-----")
    ):
        raise PlcSafetyError("人工审批签名格式无效")

    try:
        with tempfile.TemporaryDirectory(prefix="gxworks2-plc-") as directory:
            signature_path = Path(directory) / "approval.sig"
            signers_path = Path(directory) / "allowed_signers"
            signature_path.write_bytes((signature + "\n").encode("ascii"))
            signers_path.write_bytes(signers)
            result = subprocess.run(
                [str(keygen), "-Y", "verify", "-f", str(signers_path), "-I", APPROVER,
                 "-n", APPROVAL_NAMESPACE, "-s", str(signature_path)],
                input=message.encode("utf-8"),
                capture_output=True,
                timeout=5,
                check=False,
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            )
    except (OSError, subprocess.SubprocessError) as exc:
        raise PlcSafetyError("无法验证人工审批签名") from exc
    if result.returncode != 0:
        raise PlcSafetyError("人工审批签名未通过受信公钥验证")


def authorize(
    operation: dict[str, Any],
    approval_id: str | None,
    approval_signature: str | None,
    *,
    session: object | None,
) -> dict[str, Any] | None:
    """生成待审批请求，或核验并一次性使用操作员签名。"""

    keygen, trust = _approval_verifier()
    if approval_id is None and approval_signature is None:
        approval_id = secrets.token_hex(16)
        message = _approval_message(approval_id, operation)
        with _pending_lock:
            now = time.monotonic()
            expired = [key for key, approval in _pending.items() if approval.expires_at <= now]
            for key in expired:
                del _pending[key]
            if len(_pending) >= _MAX_PENDING_APPROVALS:
                raise PlcSafetyError("待审批请求已满，请等待未使用的请求过期")
            _pending[approval_id] = _PendingApproval(message, now + _APPROVAL_TTL, session)
        return {
            "ok": False,
            "needsUserConfirmation": True,
            "approval_id": approval_id,
            "approval_request": message,
            "expires_in_seconds": _APPROVAL_TTL,
        }

    if not approval_id or not approval_signature:
        raise PlcSafetyError("必须同时提供审批请求的 approval_id 和操作员签名")
    with _pending_lock:
        pending = _pending.get(approval_id)
        if pending is None or pending.expires_at <= time.monotonic():
            raise PlcSafetyError("人工审批请求无效、已使用或已过期")
        if pending.session is not session:
            raise PlcSafetyError("人工审批必须在发起请求的同一 MCP 会话提交")
        if pending.message != _approval_message(approval_id, operation):
            raise PlcSafetyError("本次操作必须与人工审批请求完全一致")

    _verify_signature(keygen, trust.signers, pending.message, approval_signature)
    _require_unchanged_signers(trust)

    with _pending_lock:
        if _pending.get(approval_id) is not pending or pending.expires_at <= time.monotonic():
            raise PlcSafetyError("人工审批请求已使用或已过期")
        # 在首次连接前消耗授权。连接或写入失败后，重试也必须重新审批。
        del _pending[approval_id]
    return None
