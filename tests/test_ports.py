"""只读枚举、蓝牙分类、候选端口查找及系统查询失败的边界。"""
import json
import socket
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from types import SimpleNamespace
import pytest
from gxworks2_mcp import mcprotocol
from gxworks2_mcp.mcprotocol import MCClient, MCConfig, MCProtocolError, probe
from gxworks2_mcp.ports import find_ports, list_ports


def test_registry_inventory_is_not_a_plc_probe(monkeypatch):
    class Key:
        def __enter__(self): return self
        def __exit__(self, *args): pass
    rows = [(r'\Device\BthModem0', 'COM6', 1), (r'\Device\USBSER000', 'COM12', 1),
            (r'\Device\Serial0', 'COM2', 1), ('invalid', 'LPT1', 1)]
    registry = SimpleNamespace(HKEY_LOCAL_MACHINE=1, REG_SZ=1,
        OpenKey=lambda *a: Key(), QueryInfoKey=lambda k: (0, len(rows), 0), EnumValue=lambda k, i: rows[i])
    monkeypatch.setattr(sys, 'platform', 'win32')
    monkeypatch.setitem(sys.modules, 'winreg', registry)
    result = list_ports()
    assert [p['port'] for p in result['ports']] == ['COM2', 'COM6', 'COM12']
    assert result['ports'][1]['transport'] == 'bluetooth'
    assert all(not p['plcVerified'] for p in result['ports'])
    assert result['openedPorts'] == result['writes'] == 0


def test_access_denied_is_not_reported_as_empty_inventory(monkeypatch):
    def denied(*args): raise PermissionError('denied')
    monkeypatch.setattr(sys, 'platform', 'win32')
    monkeypatch.setitem(sys.modules, 'winreg', SimpleNamespace(HKEY_LOCAL_MACHINE=1, OpenKey=denied))
    with pytest.raises(PermissionError): list_ports()


def test_non_string_and_duplicate_com_entries_do_not_crash_or_select_a_plc(monkeypatch):
    class Key:
        def __enter__(self): return self
        def __exit__(self, *args): pass
    rows = [
        (r'\Device\BthModem0', ' com6 ', 1),
        (r'\Device\USBSER000', 'COM6', 1),
        (r'\Device\BTHENUM{abc}', 'COM4', 1),
        (None, 12, 1),
        (r'\Device\Serial0', 'LPT1', 1),
    ]
    registry = SimpleNamespace(HKEY_LOCAL_MACHINE=1, REG_SZ=1,
        OpenKey=lambda *a: Key(), QueryInfoKey=lambda k: (0, len(rows), 0), EnumValue=lambda k, i: rows[i])
    monkeypatch.setattr(sys, 'platform', 'win32')
    monkeypatch.setitem(sys.modules, 'winreg', registry)
    result = list_ports()
    assert [p['port'] for p in result['ports']] == ['COM4', 'COM6']
    assert result['ports'][0]['transport'] == 'bluetooth'
    assert result['ports'][1]['transport'] == 'ambiguous'
    assert result['ports'][1]['systemDevice'] == r'\Device\BthModem0;\Device\USBSER000'
    assert result['openedPorts'] == result['writes'] == 0
    assert all(not p['plcVerified'] for p in result['ports'])


def _inventory():
    return dict(ok=True, ports=[dict(port='COM6', transport='bluetooth', plcVerified=False)],
        openedPorts=0, writes=0)


def test_find_ports_selects_only_one_identified_cpu(monkeypatch):
    monkeypatch.setattr('gxworks2_mcp.ports.list_ports', _inventory)
    calls = []
    def fake(host, port, timeout, transport):
        calls.append((host, port, transport))
        if port == 5556:
            return dict(reachable=True, cpu_type='FX3U', writes=0, command='0101')
        return dict(reachable=False, error='refused', writes=0)
    found = find_ports('192.0.2.10', probe=fake)
    assert calls == [('192.0.2.10', 5000, 'tcp'), ('192.0.2.10', 5555, 'tcp'), ('192.0.2.10', 5556, 'tcp')]
    assert found['selected'] == dict(host='192.0.2.10', port=5556, transport='tcp', cpu_type='FX3U')
    assert found['ambiguous'] is False
    assert found['openedSerialPorts'] == found['writes'] == 0
    assert found['serialPorts'][0]['plcVerified'] is False


def test_empty_or_multiple_cpu_replies_are_not_chosen(monkeypatch):
    monkeypatch.setattr('gxworks2_mcp.ports.list_ports', _inventory)
    def empty(*_):
        return dict(reachable=True, cpu_type='   ')
    none = find_ports('192.0.2.10', probe=empty)
    assert none['selected'] is None and none['matches'] == []
    def both(host, port, timeout, transport):
        if port in (5000, 5555):
            return dict(reachable=True, cpu_type='Q03UDV')
        return dict(reachable=False)
    many = find_ports('192.0.2.10', probe=both)
    assert many['selected'] is None and many['ambiguous'] is True
    assert [item['port'] for item in many['matches']] == [5000, 5555]


def test_bad_host_and_unknown_transport_do_not_open_sockets(monkeypatch):
    def boom(*_args, **_kwargs):
        raise AssertionError('不得打开套接字')
    monkeypatch.setattr(socket, 'socket', boom)
    with pytest.raises(ValueError):
        find_ports('192.0.2.10 192.0.2.11', probe=lambda *_: pytest.fail('不得探测网段'))
    refused = probe('192.0.2.10', transport='serial')
    assert refused['reachable'] is False and refused['writes'] == 0
    with pytest.raises(MCProtocolError):
        MCClient(MCConfig(host='192.0.2.10', transport='serial')).connect()


def test_uppercase_tcp_is_not_sent_as_udp(monkeypatch):
    seen = []
    class Sock:
        def settimeout(self, _timeout): pass
        def connect(self, _address): raise OSError('refused')
        def close(self): pass
    def factory(_family, kind):
        seen.append(kind)
        return Sock()
    monkeypatch.setattr(socket, 'socket', factory)
    result = probe('192.0.2.10', 5555, 0.1, 'TCP')
    assert seen == [socket.SOCK_STREAM]
    assert result['reachable'] is False and result['transport'] == 'tcp'


def test_cpu_model_probe_does_not_write_or_remote_control(monkeypatch):
    class Sock:
        def settimeout(self, _timeout): pass
        def connect(self, _address): pass
        def close(self): pass
    monkeypatch.setattr(socket, 'socket', lambda *_: Sock())
    monkeypatch.setattr(MCClient, 'write_words', lambda *_: pytest.fail('不得写字'))
    monkeypatch.setattr(MCClient, 'write_bits', lambda *_: pytest.fail('不得写位'))
    monkeypatch.setattr(MCClient, 'remote', lambda *_: pytest.fail('不得远程控制'))
    monkeypatch.setattr(MCClient, 'cpu_type', lambda _self: 'FX3U')
    assert probe('192.0.2.10', 9, 0.1, 'tcp')['cpu_type'] == 'FX3U'


@pytest.fixture
def guarded_server(monkeypatch):
    from gxworks2_mcp import server

    safety = server.plc_safety
    for name in (safety.ALLOWLIST_ENV, safety.REMOTE_CONTROL_ENV, safety.APPROVERS_ENV):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setattr(safety, '_pending', {})
    monkeypatch.setattr(safety, '_approval_trust', None)
    monkeypatch.setattr(socket, 'socket', lambda *_: pytest.fail('测试不得连接真实设备'))
    return server


@pytest.fixture
def plc_signer(guarded_server, monkeypatch, tmp_path):
    safety = guarded_server.plc_safety
    keygen = safety._ssh_keygen_path()
    if not keygen.is_file():
        pytest.skip('签名集成测试需要系统 OpenSSH')
    key = tmp_path / 'operator'
    subprocess.run([str(keygen), '-q', '-t', 'ed25519', '-N', '', '-f', str(key)],
                   check=True, capture_output=True, timeout=10)
    signers = tmp_path / 'allowed_signers'
    signers.write_bytes(f'{safety.APPROVER} namespaces="{safety.APPROVAL_NAMESPACE}" '.encode()
                        + key.with_suffix('.pub').read_bytes())
    monkeypatch.setenv(safety.APPROVERS_ENV, str(signers))
    monkeypatch.setenv(safety.ALLOWLIST_ENV, '192.0.2.10:5000,192.0.2.11:5000')
    trust = safety._load_approval_trust()
    assert trust is not None
    monkeypatch.setattr(safety, '_approval_trust', trust)

    def sign(message):
        signed = subprocess.run(
            [str(keygen), '-Y', 'sign', '-f', str(key), '-n', safety.APPROVAL_NAMESPACE],
            input=message.encode('utf-8'), check=True, capture_output=True, timeout=10,
        )
        return signed.stdout.decode('ascii')

    return sign


@pytest.mark.parametrize('setting', [None, '0', 'true'])
def test_remote_control_closed_without_explicit_enable(guarded_server, plc_signer, monkeypatch, setting):
    server = guarded_server
    if setting is not None:
        monkeypatch.setenv(server.plc_safety.REMOTE_CONTROL_ENV, setting)
    denied = json.loads(server.plc_remote_control('stop', host='192.0.2.10'))
    assert denied['ok'] is False and '已关闭' in denied['error']


def test_no_allowlist_rejects_all_live_network_tools(guarded_server, monkeypatch):
    server = guarded_server
    monkeypatch.setenv(server.plc_safety.REMOTE_CONTROL_ENV, '1')
    results = [
        server.plc_probe(),
        server.plc_find_ports(),
        server.plc_read('D0'),
        server.plc_write('D0', [1], confirm=True, allow_write=True),
        server.plc_remote_control('stop'),
    ]
    for result in results:
        assert '白名单' in json.loads(result)['error']


def test_allowlist_matches_exact_ip_port_and_transport(guarded_server, monkeypatch):
    server = guarded_server
    name = server.plc_safety.ALLOWLIST_ENV
    monkeypatch.setenv(name, '192.0.2.10:5556/tcp,192.0.2.11:5000/udp')
    contacts = []

    def probe_model(host, port, timeout, transport):
        contacts.append((host, port, transport))
        return {'reachable': True, 'cpu_type': 'FX3U'}

    monkeypatch.setattr(server, 'mc_probe', probe_model)
    assert json.loads(server.plc_probe('192.0.2.10', 5556, transport='TCP'))['reachable']
    assert json.loads(server.plc_probe('192.0.2.11', 5000, transport='udp'))['reachable']
    assert not json.loads(server.plc_probe('192.0.2.10', 5556, transport='udp'))['reachable']
    assert not json.loads(server.plc_probe('192.0.2.10', 5555))['reachable']
    assert not json.loads(server.plc_probe('plc.local', 5556))['reachable']
    assert '白名单' in json.loads(server.plc_read('D0', '192.0.2.12', 5556))['error']
    monkeypatch.setenv(name, '192.0.2.10:5556,192.0.2.0/24')
    assert '格式错误' in json.loads(server.plc_probe('192.0.2.10', 5556))['error']
    assert contacts == [('192.0.2.10', 5556, 'tcp'), ('192.0.2.11', 5000, 'udp')]


def test_port_scan_tool_probes_only_allowed_tcp_candidates(guarded_server, monkeypatch):
    server = guarded_server
    monkeypatch.setenv(server.plc_safety.ALLOWLIST_ENV,
                       '192.0.2.10:5000/udp,192.0.2.10:5556,192.0.2.11:5555')
    monkeypatch.setattr('gxworks2_mcp.ports.list_ports', _inventory)
    contacts = []

    def probe_model(host, port, timeout, transport):
        contacts.append((host, port, transport))
        return {'reachable': True, 'cpu_type': 'FX3U'}

    monkeypatch.setattr(server, 'mc_probe', probe_model)
    result = json.loads(server.plc_find_ports('192.0.2.10'))
    assert result['ok'] and result['selected']['port'] == 5556
    assert [attempt['port'] for attempt in result['attempts']] == [5556]
    assert contacts == [('192.0.2.10', 5556, 'tcp')]


def test_plc_write_and_remote_control_require_trusted_signers_config(guarded_server, monkeypatch):
    server = guarded_server
    monkeypatch.setenv(server.plc_safety.ALLOWLIST_ENV, '192.0.2.10:5000')
    monkeypatch.setenv(server.plc_safety.REMOTE_CONTROL_ENV, '1')
    denied = json.loads(server.plc_write('D0', [1], '192.0.2.10', confirm=True, allow_write=True))
    assert denied['written'] == 0 and '审批未配置' in denied['error']
    denied = json.loads(server.plc_remote_control('pause', '192.0.2.10'))
    assert denied['ok'] is False and '审批未配置' in denied['error']


def test_plc_write_approval_binds_actual_values_and_endpoint(guarded_server, plc_signer, monkeypatch):
    server = guarded_server
    seen = []

    class Client:
        def __enter__(self):
            return self

        def __exit__(self, *_exc):
            return False

        def write_words(self, device, values):
            seen.append((device, list(values)))
            return len(values)

    request = {'device': 'D10', 'values': [-1, 4], 'host': '192.0.2.10',
               'confirm': True, 'allow_write': True}
    asked = json.loads(server.plc_write(**request))
    assert asked['ok'] is False and asked['written'] == 0
    assert asked['question'] == '现在写入吗？'
    payload = json.loads(asked['approval_request'])
    assert payload['device'] == 'D10' and payload['values'] == [65535, 4]
    assert payload['host'] == '192.0.2.10' and payload['port'] == 5000
    assert payload['transport'] == 'tcp'
    proof = {'approval_id': asked['approval_id'], 'approval_signature': plc_signer(asked['approval_request'])}
    wrong_signature = plc_signer(asked['approval_request'] + '\n')
    wrong_proof = {**proof, 'approval_signature': wrong_signature}
    denied = json.loads(server.plc_write(**request, **wrong_proof))
    assert denied['written'] == 0 and '公钥验证' in denied['error']
    for change in ({'host': '192.0.2.11'}, {'values': [2, 4]}, {'device': 'D11'}):
        denied = json.loads(server.plc_write(**{**request, **change}, **proof))
        assert denied['written'] == 0 and '完全一致' in denied['error']
    denied = json.loads(server.plc_write(**{**request, 'allow_write': False}, **proof))
    assert denied['written'] == 0

    monkeypatch.setattr(server, '_client', lambda *_: Client())
    result = json.loads(server.plc_write(**request, **proof))
    assert result['ok'] is True and result['written'] == 2
    assert json.loads(server.plc_write(**request, **proof))['written'] == 0
    assert seen == [('D10', [65535, 4])]


@pytest.mark.parametrize('device, reason', [
    ('D100.3', '字内位地址'),
    ('M16777216', '超出 MC 协议限制'),
    ('S0', '只读'),
])
def test_unencodable_or_readonly_writes_do_not_request_approval(guarded_server, monkeypatch, device, reason):
    server = guarded_server
    monkeypatch.setenv(server.plc_safety.ALLOWLIST_ENV, '192.0.2.10:5000')
    result = json.loads(server.plc_write(device, [1], '192.0.2.10'))
    assert result['written'] == 0 and reason in result['error']
    assert 'approval_id' not in result


@pytest.mark.parametrize('device, value', [
    ('D0', 65536), ('D0', -32769), ('D0', True), ('D0', 1.0), ('D0', '1'),
    ('M0', 2), ('M0', -1),
])
def test_plc_write_rejects_invalid_value_before_approval(guarded_server, monkeypatch, device, value):
    server = guarded_server
    monkeypatch.setenv(server.plc_safety.ALLOWLIST_ENV, '192.0.2.10:5000')
    result = json.loads(server.plc_write(device, [value], '192.0.2.10'))
    assert result['written'] == 0 and '第 1 个写入值' in result['error']
    assert 'approval_id' not in result


@pytest.mark.parametrize('change_timing', ['before_verification', 'during_verification'])
def test_approval_denied_if_trusted_signers_change_since_startup(
    guarded_server, plc_signer, monkeypatch, change_timing
):
    server = guarded_server
    safety = server.plc_safety
    trust = safety._approval_trust
    request = {'device': 'D0', 'values': [1], 'host': '192.0.2.10', 'confirm': True, 'allow_write': True}
    asked = json.loads(server.plc_write(**request))
    proof = {'approval_id': asked['approval_id'], 'approval_signature': plc_signer(asked['approval_request'])}

    if change_timing == 'before_verification':
        trust.path.write_bytes(trust.signers + b'# operator file updated\n')
    else:
        verify = safety._verify_signature

        def verify_and_remove_signers(*args):
            verify(*args)
            trust.path.unlink()

        monkeypatch.setattr(safety, '_verify_signature', verify_and_remove_signers)

    denied = json.loads(server.plc_write(**request, **proof))
    assert denied['written'] == 0 and '重启服务' in denied['error']
    new_request = json.loads(server.plc_write(**request))
    assert 'approval_id' not in new_request


def test_remote_approval_can_only_authorize_one_matching_call(guarded_server, plc_signer, monkeypatch):
    server = guarded_server
    monkeypatch.setenv(server.plc_safety.REMOTE_CONTROL_ENV, '1')
    request = {'action': 'stop', 'host': '192.0.2.10', 'ctx': SimpleNamespace(session=object())}
    asked = json.loads(server.plc_remote_control(**request))
    assert asked['ok'] is False and json.loads(asked['approval_request'])['action'] == 'stop'
    proof = {'approval_id': asked['approval_id'], 'approval_signature': plc_signer(asked['approval_request'])}
    changed = json.loads(server.plc_remote_control(**{**request, 'action': 'run'}, **proof))
    assert '完全一致' in changed['error']
    other_session = SimpleNamespace(session=object())
    denied = json.loads(server.plc_remote_control(**{**request, 'ctx': other_session}, **proof))
    assert '同一 MCP 会话' in denied['error']
    seen = []

    class Client:
        def __enter__(self):
            return self

        def __exit__(self, *_exc):
            return False

        def remote(self, action):
            seen.append(action)
            return {'ok': True, 'action': action}

        def cpu_run_state(self):
            return {'state': 'STOP'}

    monkeypatch.setattr(server, '_client', lambda *_: Client())

    def submit(_):
        return json.loads(server.plc_remote_control(**request, **proof))

    with ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(submit, range(2)))
    assert sum(result['ok'] for result in results) == 1
    assert next(result for result in results if result['ok'])['verified'] == {'state': 'STOP'}
    assert seen == ['stop']


@pytest.mark.parametrize('observed', ['STOP', 'UNKNOWN', None])
def test_remote_run_ack_never_substitutes_for_state_readback(guarded_server, plc_signer, monkeypatch, observed):
    server = guarded_server
    monkeypatch.setenv(server.plc_safety.REMOTE_CONTROL_ENV, '1')
    request = {'action': 'run', 'host': '192.0.2.10'}
    asked = json.loads(server.plc_remote_control(**request))
    assert json.loads(asked['approval_request'])['clear_mode'] == 'preserve_devices'
    proof = {'approval_id': asked['approval_id'], 'approval_signature': plc_signer(asked['approval_request'])}

    class Client:
        def __enter__(self):
            return self

        def __exit__(self, *_exc):
            return False

        def remote(self, action):
            return {'action': action, 'end_code': 0}

        def cpu_run_state(self):
            if observed is None:
                raise MCProtocolError('回读超时')
            return {'state': observed}

    monkeypatch.setattr(server, '_client', lambda *_: Client())
    result = json.loads(server.plc_remote_control(**request, **proof))
    assert result['commandAcknowledged'] and not result['ok']
    assert result['verified'] == ({'state': observed} if observed else {'error': '回读超时'})


def test_plc_write_lost_reply_keeps_outcome_unknown(guarded_server, plc_signer, monkeypatch):
    server = guarded_server
    request = {'device': 'D10', 'values': [1], 'host': '192.0.2.10', 'confirm': True, 'allow_write': True}
    asked = json.loads(server.plc_write(**request))
    proof = {'approval_id': asked['approval_id'], 'approval_signature': plc_signer(asked['approval_request'])}

    class Client:
        def __enter__(self):
            return self

        def __exit__(self, *_exc):
            return False

        def write_words(self, _device, _values):
            raise MCProtocolError('写入响应丢失')

    monkeypatch.setattr(server, '_client', lambda *_: Client())
    result = json.loads(server.plc_write(**request, **proof))
    assert not result['ok'] and result['outcomeUnknown'] and result['written'] is None
    assert json.loads(server.plc_write(**request, **proof))['written'] == 0


@pytest.mark.parametrize('spec', ['', 'D0,D16777216', 'X0.1', 'D100.3-D102.4'])
def test_plc_read_rejects_invalid_specs_before_connecting(guarded_server, monkeypatch, spec):
    server = guarded_server
    monkeypatch.setenv(server.plc_safety.ALLOWLIST_ENV, '192.0.2.10:5000')
    result = json.loads(server.plc_read(spec, '192.0.2.10'))
    assert result['error'] and result['partial'] == {}


def test_mc_socket_configuration_failure_closes_socket(monkeypatch):
    calls = []

    class Socket:
        def settimeout(self, _timeout):
            raise OverflowError('timeout too large')

        def close(self):
            calls.append('closed')

    monkeypatch.setattr(socket, 'socket', lambda *_: Socket())
    with pytest.raises(MCProtocolError):
        MCClient(MCConfig(timeout=1e100)).connect()
    assert calls == ['closed']


def test_mc_receive_reset_is_a_protocol_failure(monkeypatch):
    class Socket:
        def settimeout(self, _timeout):
            pass

        def sendall(self, _frame):
            pass

        def recv(self, _size):
            raise ConnectionResetError('test connection reset')

        def close(self):
            pass

    client = MCClient()
    monkeypatch.setattr(client, '_socket', Socket())
    with pytest.raises(MCProtocolError, match='收发失败'):
        client.read_typed('D0')
    assert client._socket is None


def test_mc_fragmented_exchange_obeys_total_deadline_without_retry(monkeypatch):
    elapsed = 0.0
    timeouts = []
    sends = []
    closed = []

    class Socket:
        def settimeout(self, timeout):
            timeouts.append(timeout)

        def sendall(self, frame):
            nonlocal elapsed
            sends.append(frame)
            elapsed += 0.25

        def recv(self, _size):
            nonlocal elapsed
            if timeouts[-1] < 0.4:
                elapsed += timeouts[-1]
                raise socket.timeout()
            elapsed += 0.4
            return b'\xd0'

        def close(self):
            closed.append(True)

    client = MCClient(MCConfig(timeout=1.0))
    monkeypatch.setattr(client, '_socket', Socket())
    monkeypatch.setattr(mcprotocol, 'monotonic', lambda: elapsed)
    monkeypatch.setattr(socket, 'socket', lambda *_: pytest.fail('当前请求不得自动重连或重发'))
    with pytest.raises(MCProtocolError, match='收发超时'):
        client.read_typed('D0')
    assert elapsed == pytest.approx(1.0)
    assert timeouts == pytest.approx([1.0, 0.75, 0.35])
    assert len(sends) == 1 and closed == [True] and client._socket is None


def test_mc_malformed_frame_closes_connection(monkeypatch):
    closed = []
    old_socket = SimpleNamespace(close=lambda: closed.append(True))
    client = MCClient()
    monkeypatch.setattr(client, '_socket', old_socket)
    monkeypatch.setattr(client, '_exchange', lambda _: b'\xd0')
    with pytest.raises(MCProtocolError):
        client.read_typed('D0')
    assert closed == [True] and client._socket is None


def test_expired_remote_approval_is_rejected(guarded_server, plc_signer, monkeypatch):
    server = guarded_server
    monkeypatch.setenv(server.plc_safety.REMOTE_CONTROL_ENV, '1')
    monkeypatch.setattr(server.plc_safety, '_APPROVAL_TTL', 0)
    request = {'action': 'pause', 'host': '192.0.2.10'}
    asked = json.loads(server.plc_remote_control(**request))
    proof = {'approval_id': asked['approval_id'], 'approval_signature': plc_signer(asked['approval_request'])}
    result = json.loads(server.plc_remote_control(**request, **proof))
    assert result['ok'] is False and '过期' in result['error']


def test_find_ports_tool_returns_failure_without_probing(guarded_server):
    payload = json.loads(guarded_server.plc_find_ports(' '))
    assert payload['ok'] is False and payload['writes'] == 0 and payload['openedSerialPorts'] == 0
