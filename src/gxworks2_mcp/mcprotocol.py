"""MC protocol client (QnA-compatible 3E frame, binary), dependency-free.

Frame layout and byte order were verified byte-for-byte against a reference
implementation (pymcprotocol) and captured as golden frames in the test suite.

    request  = 50 00 | network(1) | pc(1) | module-io(2) | station(1)
               | request-data-length(2) | monitor-timer(2) | command(2)
               | subcommand(2) | data
    response = D0 00 | network(1) | pc(1) | module-io(2) | station(1)
               | response-data-length(2) | end-code(2) | data

**Byte order is the trap**: only the two-byte subheader is big-endian; every other
numeric field - the length, the monitor timer, the command and sub-command, the device
number, the point count and every data word - is little-endian. A device reference is
a 3-byte little-endian number followed by a **1-byte** device code on Q/L/QnA/iQ-L;
only iQ-R uses 4-byte numbers and 2-byte codes.

The length field counts from the monitor timer onward in a request, and from the end
code onward in a response.
"""

from __future__ import annotations

import re
import socket
import struct
from contextlib import suppress
from dataclasses import dataclass
from time import monotonic
from typing import Iterable, Literal

from .devices import DeviceRange, DeviceRef, device_code, parse_device, parse_range

Transport = Literal["tcp", "udp"]
RemoteAction = Literal["run", "stop", "pause", "latch_clear"]

#: End codes seen most often; the full table is in the reference manual.
END_CODES: dict[int, str] = {
    0x0000: "normal completion",
    0xC050: "the request data is longer than the maximum",
    0xC051: "the request data length does not match the number of data",
    0xC052: "the request data is shorter than the minimum",
    0xC053: "the number of points is out of range",
    0xC054: "the head device number is out of range",
    0xC055: "the device code is out of range",
    0xC056: "the head device number + number of points is out of range",
    0xC057: "the sub-command is invalid",
    0xC058: "the command is invalid",
    0xC059: "the network number is out of range",
    0xC05A: "the PC number is out of range",
    0xC05B: "the request destination module I/O number is out of range",
    0xC05C: "the request destination module station number is out of range",
    0xC05D: "the monitor timer is invalid",
    0xC05E: "the request data is invalid",
    0xC05F: "the request is unsupported by the target CPU",
    0xC060: "the data cannot be written to the target device",
    0xC061: "the target device is write-protected (remote password / device write protect)",
    0xC070: "the target CPU is busy",
    0xC0B5: "the target CPU rejects the request in its current state (e.g. write while running)",
}

#: 只读查找用的少量候选。5001 没有官方定义，不在表内；也不扫描 1..65535。
MC_PORT_CANDIDATES = (
    (5000, "tcp", "库常用 MC TCP，不是协议规定；Q 系列自局端口示例排除 5000–5009"),
    (5555, "tcp", "FX3U-ENET 常见端口"),
    (5556, "tcp", "FX3U-ENET-ADP 官方 FAQ 要求改为 5556"),
)

COMMANDS = {
    "batch_read": 0x0401,
    "batch_write": 0x1401,
    "random_read": 0x0403,
    "random_write": 0x1402,
    "monitor": 0x0801,
    "remote_run": 0x1001,
    "remote_stop": 0x1002,
    "remote_pause": 0x1003,
    "remote_latch_clear": 0x1005,
    "remote_password_unlock": 0x1630,
    "cpu_type_read": 0x0101,
}

SUBCMD_WORD = 0x0000
SUBCMD_BIT = 0x0001          # bit units, two points packed per byte

MAX_WORDS = 960
MAX_BITS = 7168


class MCProtocolError(RuntimeError):
    """Protocol-level failure: bad end code, timeout, or a malformed response."""

    def __init__(self, message: str, end_code: int | None = None, raw: bytes | None = None) -> None:
        super().__init__(message)
        self.end_code = end_code
        self.raw = raw

    @property
    def description(self) -> str:
        if self.end_code is None:
            return "no end code"
        return END_CODES.get(self.end_code, "unknown end code")


@dataclass
class MCConfig:
    host: str = "127.0.0.1"
    port: int = 5000
    timeout: float = 3.0
    network: int = 0
    pc: int = 0xFF
    dest_module_io: int = 0x03FF
    dest_station: int = 0
    #: Monitor timer in 250 ms units; the PLC aborts the request when it elapses.
    monitor_timer: int = 4
    transport: Transport = "tcp"


def _le16(value: int) -> bytes:
    return struct.pack("<H", value & 0xFFFF)


def _le24(value: int) -> bytes:
    """A device number is a 3-byte little-endian integer on Q/L/QnA/iQ-L."""

    return value.to_bytes(3, "little")


def build_request(config: MCConfig, command: int, subcommand: int, data: bytes = b"") -> bytes:
    """Assemble one 3E binary request frame."""

    # Length counts monitor timer + command + subcommand + data.
    tail = _le16(config.monitor_timer) + _le16(command) + _le16(subcommand) + data
    return (
        b"\x50\x00"                                   # subheader: the only big-endian field
        + bytes([config.network & 0xFF])
        + bytes([config.pc & 0xFF])
        + _le16(config.dest_module_io)
        + bytes([config.dest_station & 0xFF])
        + _le16(len(tail))
        + tail
    )


def parse_response(response: bytes) -> tuple[int, bytes]:
    """Return (end_code, payload) from a 3E response frame."""

    if len(response) < 11:
        raise MCProtocolError("response too short: " + response.hex(), raw=response)
    if response[0:2] != b"\xD0\x00":
        raise MCProtocolError(
            "unexpected response subheader " + response[0:2].hex() + " (expected d000)", raw=response
        )
    length = struct.unpack("<H", response[7:9])[0]
    if length < 2 or len(response) != 9 + length:
        raise MCProtocolError("MC 响应长度与帧声明不一致", raw=response)
    end_code = struct.unpack("<H", response[9:11])[0]
    return end_code, response[11:]


class MCClient:
    """Synchronous MC protocol client; use it as a context manager."""

    def __init__(self, config: MCConfig | None = None) -> None:
        self.config = config or MCConfig()
        self._socket: socket.socket | None = None

    # -- transport ---------------------------------------------------------

    def connect(self) -> "MCClient":
        if self._socket is not None:
            return self
        self.config.transport = normalize_transport(self.config.transport)
        self.config.port = normalize_port(self.config.port)
        self.config.timeout = normalize_timeout(self.config.timeout)
        kind = socket.SOCK_STREAM if self.config.transport == "tcp" else socket.SOCK_DGRAM
        sock = None
        try:
            sock = socket.socket(socket.AF_INET, kind)
            sock.settimeout(self.config.timeout)
            sock.connect((self.config.host, self.config.port))
        except (OSError, OverflowError, ValueError) as exc:
            if sock is not None:
                sock.close()
            raise MCProtocolError(
                "cannot reach " + self.config.host + ":" + str(self.config.port) + " (" + str(exc) + "); "
                "check the PLC/emulator address, the port (5000 for Q/L over TCP), and that the "
                "Ethernet module is configured for MC protocol with an open connection"
            ) from exc
        self._socket = sock
        return self

    def close(self) -> None:
        if self._socket is not None:
            try:
                self._socket.close()
            finally:
                self._socket = None

    def __enter__(self) -> "MCClient":
        return self.connect()

    def __exit__(self, *exc_info: object) -> None:
        self.close()

    def _exchange(self, frame: bytes) -> bytes:
        if self._socket is None:
            self.connect()
        assert self._socket is not None
        deadline = monotonic() + self.config.timeout
        try:
            self._set_exchange_timeout(deadline)
            self._socket.sendall(frame)
            if self.config.transport == "tcp":
                head = self._recv_exact(9, deadline)
                length = struct.unpack("<H", head[7:9])[0]
                return head + self._recv_exact(length, deadline)
            self._set_exchange_timeout(deadline)
            return self._socket.recv(65535)
        except socket.timeout as exc:
            raise MCProtocolError(
                f"MC 请求收发超时（{self.config.timeout} 秒）"
            ) from exc
        except OSError as exc:
            raise MCProtocolError(f"MC 数据收发失败：{exc}") from exc

    def _set_exchange_timeout(self, deadline: float) -> None:
        remaining = deadline - monotonic()
        if remaining <= 0:
            raise TimeoutError("MC 请求收发期限已到")
        assert self._socket is not None
        self._socket.settimeout(remaining)

    def _recv_exact(self, size: int, deadline: float) -> bytes:
        assert self._socket is not None
        chunks: list[bytes] = []
        remaining = size
        while remaining > 0:
            self._set_exchange_timeout(deadline)
            chunk = self._socket.recv(remaining)
            if not chunk:
                raise MCProtocolError("connection closed by the PLC")
            chunks.append(chunk)
            remaining -= len(chunk)
        return b"".join(chunks)

    def request(self, command: int, subcommand: int, data: bytes = b"") -> bytes:
        frame = build_request(self.config, command, subcommand, data)
        try:
            response = self._exchange(frame)
            end_code, payload = parse_response(response)
        except MCProtocolError:
            # 丢弃帧边界不再可信的连接。同一个请求可能已发出，因此这里不重发。
            with suppress(OSError):
                self.close()
            raise
        if end_code != 0:
            raise MCProtocolError(
                "PLC returned end code 0x"
                + format(end_code, "04X")
                + " ("
                + END_CODES.get(end_code, "unknown")
                + ")",
                end_code=end_code,
                raw=response,
            )
        return payload

    # -- reads -------------------------------------------------------------

    def read_words(self, device: str, count: int | None = None) -> list[int]:
        """Read 16-bit words from a word device (D, W, R, ZR, TN, CN, ...)."""

        ref, points = _resolve(device, count)
        validate_batch(ref, points, bit_units=False)
        payload = self.request(
            COMMANDS["batch_read"],
            SUBCMD_WORD,
            _le24(ref.index) + bytes([device_code(ref)]) + _le16(points),
        )
        if len(payload) != points * 2:
            raise MCProtocolError("MC 字响应长度与请求点数不一致")
        return list(struct.unpack("<" + "H" * points, payload))

    def read_bits(self, device: str, count: int | None = None, *, word_packed: bool = False) -> list[int]:
        """按位单位读取，或按字单位每 16 点读取后提取指定数量的位。"""

        ref, points = _resolve(device, count)
        validate_batch(ref, points, bit_units=True)
        if word_packed:
            words = self.read_words(str(ref), (points + 15) // 16)
            return [(words[index // 16] >> (index % 16)) & 1 for index in range(points)]
        payload = self.request(
            COMMANDS["batch_read"],
            SUBCMD_BIT,
            _le24(ref.index) + bytes([device_code(ref)]) + _le16(points),
        )
        return unpack_bits(payload, points)

    def read_typed(self, device: str, count: int | None = None) -> list[int]:
        """Read bits or words depending on the device family."""

        ref, points = _resolve(device, count)
        if ref.bit is not None:
            validate_batch(ref, points)
            words = self.read_words(str(DeviceRef(ref.device, ref.index)), points)
            return [(word >> ref.bit) & 1 for word in words]
        if ref.kind == "bit":
            return self.read_bits(str(ref), points)
        return self.read_words(str(ref), points)

    # -- writes ------------------------------------------------------------

    def write_words(self, device: str, values: Iterable[int]) -> int:
        ref = parse_device(device)
        words = prepare_write(ref, values, bit_units=False)
        body = _le24(ref.index) + bytes([device_code(ref)]) + _le16(len(words))
        body += struct.pack("<" + "H" * len(words), *words)
        if self.request(COMMANDS["batch_write"], SUBCMD_WORD, body):
            raise MCProtocolError("MC 写入应答包含多余数据")
        return len(words)

    def write_bits(self, device: str, values: Iterable[int]) -> int:
        ref = parse_device(device)
        bits = prepare_write(ref, values, bit_units=True)
        body = _le24(ref.index) + bytes([device_code(ref)]) + _le16(len(bits)) + pack_bits(bits)
        if self.request(COMMANDS["batch_write"], SUBCMD_BIT, body):
            raise MCProtocolError("MC 写入应答包含多余数据")
        return len(bits)

    # -- remote control -----------------------------------------------------

    def remote(self, action: RemoteAction = "run") -> dict[str, object]:
        """发送远程操作并返回协议应答，CPU 实际状态需另外回读。"""

        if action == "run":
            # SH-080008：保留软元件数据，且不接管其他设备发起的远程操作。
            command, data = COMMANDS["remote_run"], _le16(1) + b"\x00\x00"
        elif action == "stop":
            command, data = COMMANDS["remote_stop"], _le16(1)
        elif action == "pause":
            command, data = COMMANDS["remote_pause"], _le16(1)
        elif action == "latch_clear":
            command, data = COMMANDS["remote_latch_clear"], _le16(1)
        else:  # pragma: no cover - guarded by the annotation
            raise MCProtocolError("unknown remote action " + repr(action))
        payload = self.request(command, 0x0000, data)
        if payload:
            raise MCProtocolError("MC 远程操作应答包含多余数据")
        return {"action": action, "end_code": 0, "payload": payload.hex()}

    def cpu_type(self) -> str:
        payload = self.request(COMMANDS["cpu_type_read"], 0x0000, b"")
        # 型号占 16 个 ASCII 字节，末尾的 2 字节为二进制型号代码。
        if len(payload) != 18:
            raise MCProtocolError("MC CPU 型号响应长度无效")
        try:
            name = payload[:16].decode("ascii").strip(" \x00")
        except UnicodeDecodeError as exc:
            raise MCProtocolError("MC CPU 型号包含无效字符") from exc
        if not name or not name.isprintable():
            raise MCProtocolError("MC CPU 型号为空或包含无效字符")
        return name

    def cpu_run_state(self) -> dict[str, object]:
        """按已核对的 CPU 系列读取运行状态。"""

        model = self.cpu_type()
        normalized = model.upper()
        if re.fullmatch(r"Q[0-9]{2,3}[A-Z]*CPU|L(?:02S?|06|26)CPU(?:-P(?:BT)?|-BT)?", normalized):
            value = self.read_words("SD203", 1)[0]
            state = {0: "RUN", 2: "STOP", 3: "PAUSE"}.get(value & 0xF, "UNKNOWN")
            return {"cpu_type": model, "device": "SD203", "value": value, "state": state}
        if normalized.removesuffix("CPU") in {"FX3S", "FX3G", "FX3GC", "FX3U", "FX3UC"}:
            value = self.read_bits("M8000", 1)[0]
            return {"cpu_type": model, "device": "M8000", "value": value, "state": "RUN" if value else "NOT_RUN"}
        raise MCProtocolError(f"CPU 型号 {model} 没有已核对的状态回读方式")


def _resolve(device: str, count: int | None) -> tuple[DeviceRef, int]:
    if count is not None:
        return parse_device(device), count
    rng: DeviceRange = parse_range(device)
    return rng.start, rng.count


def validate_batch(ref: DeviceRef, points: int, *, bit_units: bool | None = None) -> None:
    """检查点数和 3E 帧地址范围。省略单位时按软元件类型读取。"""

    if ref.bit is not None:
        if bit_units is not None or DeviceRef(ref.device, ref.index).kind != "word":
            raise MCProtocolError("字内位仅支持从字软元件读取")
    elif bit_units is True and ref.kind != "bit":
        raise MCProtocolError("位单位操作需要位软元件")

    if bit_units is None:
        bit_units = ref.kind == "bit" and ref.bit is None
    limit = MAX_BITS if bit_units else MAX_WORDS
    if isinstance(points, bool) or not isinstance(points, int) or not 1 <= points <= limit:
        raise MCProtocolError("操作点数超出 MC 协议限制")
    span = 16 * points if not bit_units and ref.kind == "bit" and ref.bit is None else points
    if ref.index < 0 or ref.index + span - 1 > 0xFFFFFF:
        raise MCProtocolError("软元件范围超出 MC 协议限制")


def prepare_write(ref: DeviceRef, values: Iterable[int], *, bit_units: bool) -> list[int]:
    """核对写入目标和值，返回与 MC 帧一致的整数。"""

    if ref.is_read_only:
        raise MCProtocolError(f"软元件 {ref} 在 MC 协议中只读")
    if ref.bit is not None:
        raise MCProtocolError("真机批量写入不支持字内位地址")

    values = list(values)
    validate_batch(ref, len(values), bit_units=bit_units)
    minimum, maximum = (0, 1) if bit_units else (-32768, 65535)
    for index, value in enumerate(values, start=1):
        if isinstance(value, bool) or not isinstance(value, int) or not minimum <= value <= maximum:
            raise MCProtocolError(f"第 {index} 个写入值必须是 {minimum} 至 {maximum} 的整数")

    # 保留合法的有符号 16 位整数，按它实际传输的位模式展示审批文本。
    return [value & 0xFFFF for value in values]


def unpack_bits(payload: bytes, points: int, word_packed: bool = False) -> list[int]:
    """解码位数据。位单位每字节两点，字单位每字对应 16 点。"""

    if points < 0:
        raise MCProtocolError("位点数不能为负")
    if word_packed:
        if len(payload) != 2 * ((points + 15) // 16):
            raise MCProtocolError("MC 位响应长度与请求点数不一致")
        return [(payload[index // 8] >> (index % 8)) & 1 for index in range(points)]

    if len(payload) != (points + 1) // 2:
        raise MCProtocolError("MC 位响应长度与请求点数不一致")
    if any(value & 0xEE for value in payload) or (points % 2 and payload[-1] & 0x0F):
        raise MCProtocolError("MC 位响应含未定义的位值")
    bits = [bit for value in payload for bit in (value >> 4, value & 0x0F)]
    return bits[:points]


def pack_bits(bits: Iterable[int]) -> bytes:
    """Encode bits for a bit-unit batch write (two points per byte)."""

    values = [1 if bit else 0 for bit in bits]
    packed = bytearray((len(values) + 1) // 2)
    for index, bit in enumerate(values):
        if bit:
            # Even-numbered points occupy bit 4 of their byte, odd ones bit 0.
            packed[index // 2] |= 0x10 if index % 2 == 0 else 0x01
    return bytes(packed)


def normalize_transport(transport: object) -> Transport:
    """接受 tcp/udp 的大小写。其他值直接拒绝，不能把它们当成 UDP。"""

    if not isinstance(transport, str):
        raise MCProtocolError("transport 只支持 tcp 或 udp，收到 " + repr(transport))
    text = transport.strip().lower()
    if text not in ("tcp", "udp"):
        raise MCProtocolError("transport 只支持 tcp 或 udp，收到 " + repr(transport))
    return text  # type: ignore[return-value]


def normalize_port(port: object) -> int:
    if isinstance(port, bool) or not isinstance(port, int) or not 1 <= port <= 65535:
        raise MCProtocolError("port 必须是 1..65535 的整数")
    return port


def normalize_timeout(timeout: object) -> float:
    if isinstance(timeout, bool) or not isinstance(timeout, (int, float)) or not 0 < timeout < float("inf"):
        raise MCProtocolError("timeout 必须是有限的正数秒")
    try:
        return float(timeout)
    except OverflowError as exc:
        raise MCProtocolError("timeout 超出系统套接字支持范围") from exc


def probe(
    host: str,
    port: int = 5000,
    timeout: float = 2.0,
    transport: Transport = "tcp",
) -> dict[str, object]:
    """Read the CPU model at one endpoint. This command does not write or remote-control."""

    try:
        transport = normalize_transport(transport)
        port = normalize_port(port)
        if not isinstance(host, str) or not host.strip():
            raise MCProtocolError("host 必须是非空字符串")
        config = MCConfig(host=host.strip(), port=port, timeout=normalize_timeout(timeout), transport=transport)
        with MCClient(config) as client:
            cpu = client.cpu_type()
        if not isinstance(cpu, str) or not cpu.strip():
            raise MCProtocolError("CPU 型号读取为空，不把该端口当成已识别 PLC")
        return {"reachable": True, "host": host.strip(), "port": port, "transport": transport,
            "cpu_type": cpu.strip(), "writes": 0, "command": "0101"}
    except MCProtocolError as exc:
        return {
            "reachable": False,
            "host": host.strip() if isinstance(host, str) else host,
            "port": port,
            "transport": transport,
            "error": str(exc),
            "writes": 0,
            "command": "0101",
            "end_code": None if exc.end_code is None else "0x" + format(exc.end_code, "04X"),
            "end_code_text": exc.description,
        }
