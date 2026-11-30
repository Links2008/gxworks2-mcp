"""只读枚举、蓝牙分类、候选端口查找及系统查询失败的边界。"""
import json
import socket
import sys
from types import SimpleNamespace
import pytest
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


def test_plc_write_asks_before_connecting(monkeypatch):
    from gxworks2_mcp import server
    monkeypatch.setattr(server, '_client', lambda *_: pytest.fail('未确认不得连接'))
    asked = json.loads(server.plc_write('D0', [1], host='192.0.2.10', allow_write=True))
    assert asked['ok'] is False and asked['written'] == 0
    assert asked['question'] == '现在写入吗？'
    assert asked['device'] == 'D0' and asked['values'] == [1]
    still = json.loads(server.plc_write('D0', [1], host='192.0.2.10', confirm=True))
    assert still['ok'] is False and still['written'] == 0


@pytest.fixture
def plc_approval_file(monkeypatch, tmp_path):
    path = tmp_path / 'operator-approval.json'
    monkeypatch.setenv('GXWORKS2_PLC_ALLOWLIST', 'tcp://192.0.2.10:5000')
    monkeypatch.setenv('GXWORKS2_PLC_APPROVAL_FILE', str(path))
    monkeypatch.delenv('GXWORKS2_PLC_REMOTE_CONTROL', raising=False)
    return path


def test_plc_write_requires_matching_single_use_approval(monkeypatch, plc_approval_file):
    from gxworks2_mcp import server
    seen = []
    class Client:
        def __enter__(self):
            return self
        def __exit__(self, *_exc):
            return False
        def write_words(self, device, values):
            seen.append((device, list(values)))
            return len(values)
    monkeypatch.setattr(server, '_client', lambda *_args: Client())
    def write():
        return json.loads(server.plc_write('D10', [3, 4], host='192.0.2.10', confirm=True, allow_write=True))
    denied = write()
    assert not denied['ok'] and '一次性人工授权' in denied['error'] and not seen
    approval = denied['approvalRequest']
    assert approval == {'tool': 'plc_write', 'host': '192.0.2.10', 'port': 5000,
                        'transport': 'tcp', 'device': 'D10', 'values': [3, 4]}
    plc_approval_file.write_text(json.dumps({**approval, 'values': [3, 5]}), encoding='utf-8')
    assert not write()['ok'] and plc_approval_file.is_file() and not seen
    plc_approval_file.write_text(json.dumps(approval), encoding='utf-8')
    result = write()
    assert result['ok'] is True and result['written'] == 2
    assert not plc_approval_file.exists() and not write()['ok']
    assert seen == [('D10', [3, 4])]


@pytest.mark.parametrize('host,port,transport', [
    ('192.0.2.11', 5000, 'tcp'), ('192.0.2.10', 5555, 'tcp'),
    ('192.0.2.10', 5000, 'udp'), ('plc.test', 5000, 'tcp'),
])
def test_mcp_rejects_non_allowlisted_endpoints_before_any_connection(
    monkeypatch, plc_approval_file, host, port, transport,
):
    from gxworks2_mcp import server

    def forbidden(*_args, **_kwargs):
        pytest.fail('unapproved endpoints must not reach the MC client')

    monkeypatch.setattr(server, '_client', forbidden)
    monkeypatch.setattr(server, 'mc_probe', forbidden)
    monkeypatch.setenv('GXWORKS2_PLC_REMOTE_CONTROL', '1')
    destination = dict(host=host, port=port, transport=transport)
    assert not json.loads(server.plc_probe(**destination))['reachable']
    assert 'error' in json.loads(server.plc_read('D10', **destination))
    assert not json.loads(server.plc_write('D10', [1], **destination, confirm=True, allow_write=True))['ok']
    assert not json.loads(server.plc_remote_control('stop', **destination, confirm=True, allow_write=True))['ok']


def test_find_ports_only_probes_allowed_candidates(monkeypatch, plc_approval_file):
    from gxworks2_mcp import server

    monkeypatch.setattr('gxworks2_mcp.ports.list_ports', _inventory)
    calls = []

    def fake(host, port, timeout, transport):
        calls.append((host, port, transport))
        return {'reachable': True, 'cpu_type': 'FX3U'}

    monkeypatch.setattr(server, 'mc_probe', fake)
    result = json.loads(server.plc_find_ports('192.0.2.10'))
    assert result['selected']['port'] == 5000
    assert calls == [('192.0.2.10', 5000, 'tcp')]
    monkeypatch.delenv('GXWORKS2_PLC_ALLOWLIST')
    assert json.loads(server.plc_find_ports('192.0.2.10'))['selected'] is None
    assert len(calls) == 1


@pytest.mark.parametrize('action', ['run', 'stop', 'pause', 'latch_clear'])
def test_remote_control_requires_server_enable_and_exact_approval(monkeypatch, plc_approval_file, action):
    from gxworks2_mcp import server

    calls = []

    class Client:
        def __enter__(self):
            assert not plc_approval_file.exists()
            return self

        def __exit__(self, *_exc):
            pass

        def remote(self, requested):
            calls.append(requested)
            return {'action': requested, 'end_code': 0}

        def cpu_run_state(self):
            return {'runState': action}

    monkeypatch.setattr(server, '_client', lambda *_args: Client())
    target = {'host': '192.0.2.10', 'port': 5000, 'transport': 'tcp'}
    approval = dict(tool='plc_remote_control', **target, action=action)
    plc_approval_file.write_text(json.dumps(approval), encoding='utf-8')

    def control(**flags):
        return json.loads(server.plc_remote_control(action, **target, **flags))

    assert '默认关闭' in control(confirm=True, allow_write=True)['error']
    monkeypatch.setenv('GXWORKS2_PLC_REMOTE_CONTROL', '1')
    assert control(allow_write=True)['needsUserConfirmation']
    assert not control(confirm=True)['ok']
    assert plc_approval_file.is_file() and not calls
    wrong_action = 'stop' if action != 'stop' else 'run'
    mismatch = json.loads(server.plc_remote_control(wrong_action, **target, confirm=True, allow_write=True))
    assert '不匹配' in mismatch['error'] and plc_approval_file.is_file()
    result = control(confirm=True, allow_write=True)
    assert result['action'] == action and result['end_code'] == 0
    assert ('verified' in result) == (action in {'run', 'stop'})
    assert not control(confirm=True, allow_write=True)['ok']
    assert calls == [action]


def test_find_ports_tool_returns_failure_without_probing(monkeypatch):
    monkeypatch.setattr(socket, 'socket', lambda *_: pytest.fail('不得打开套接字'))
    from gxworks2_mcp import server
    payload = json.loads(server.plc_find_ports(' '))
    assert payload['ok'] is False and payload['writes'] == 0 and payload['openedSerialPorts'] == 0


def test_concurrent_requests_can_consume_an_approval_only_once(plc_approval_file):
    from concurrent.futures import ThreadPoolExecutor

    from gxworks2_mcp.plc_access import PlcAccessError, consume_approval

    request = {'tool': 'plc_write', 'host': '192.0.2.10', 'port': 5000,
               'transport': 'tcp', 'device': 'D10', 'values': [3, 4]}
    plc_approval_file.write_text(json.dumps(request), encoding='utf-8')

    def approve():
        try:
            consume_approval(request)
        except PlcAccessError:
            return False
        return True

    with ThreadPoolExecutor(max_workers=2) as pool:
        results = [pool.submit(approve), pool.submit(approve)]
    assert sorted(result.result() for result in results) == [False, True]


@pytest.mark.parametrize('configuration,expected', [
    ({}, ('not_configured', 0, False, 'not_configured')),
    ({'GXWORKS2_PLC_ALLOWLIST': 'tcp://192.0.2.10:5000,invalid',
      'GXWORKS2_PLC_APPROVAL_FILE': 'operator-approval.json'}, ('invalid', 0, False, 'invalid')),
    ({'GXWORKS2_PLC_ALLOWLIST': 'tcp://192.0.2.10:5000,tcp://192.0.2.10:5000,udp://192.0.2.10:5000',
      'GXWORKS2_PLC_REMOTE_CONTROL': '1', 'GXWORKS2_PLC_APPROVAL_FILE': '<absolute>'},
     ('configured', 2, True, 'configured')),
])
def test_workspace_status_reports_local_plc_configuration_without_io(monkeypatch, tmp_path, configuration, expected):
    from gxworks2_mcp import __version__, server, ui

    for key in ('GXWORKS2_PLC_ALLOWLIST', 'GXWORKS2_PLC_REMOTE_CONTROL', 'GXWORKS2_PLC_APPROVAL_FILE'):
        monkeypatch.delenv(key, raising=False)
    approval = tmp_path / 'operator-approval.json'
    approval.write_text('sensitive test approval', encoding='utf-8')
    for key, value in configuration.items():
        monkeypatch.setenv(key, str(approval) if value == '<absolute>' else value)
    monkeypatch.setattr(ui, 'gxworks2_running', lambda: {})
    monkeypatch.setattr(ui, 'available', lambda: {})
    monkeypatch.setattr(server, 'consume_approval', lambda *_: pytest.fail('status must not consume approvals'))
    monkeypatch.setattr(socket, 'socket', lambda *_: pytest.fail('status must not open sockets'))
    with monkeypatch.context() as settings:
        settings.setattr(type(approval), 'open', lambda *_a, **_kw: pytest.fail('status must not open files'))
        result = json.loads(server.gx_workspace_status())
    assert result['version'] == __version__
    keys = ('allowlistStatus', 'allowedEndpointCount', 'remoteControlEnabled', 'approvalPathStatus')
    assert result['plcAccess'] == dict(zip(keys, expected))
    assert approval.read_text(encoding='utf-8') == 'sensitive test approval'
