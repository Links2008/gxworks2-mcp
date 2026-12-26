"""Offline end-to-end checks. Run with Python 3 + olefile and a built server path."""
import hashlib, io, json, os, subprocess, sys, tempfile
from pathlib import Path
import olefile

samples = Path(__file__).resolve().parents[2] / 'compat' / 'samples'
exe = Path(sys.argv[1]).resolve(strict=True)
stage = int(sys.argv[2]) if len(sys.argv)>2 else 4
profile = sys.argv[3] if len(sys.argv)>3 else 'core'
def digest(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()

def dispatch(method, params, notify=False):
    msg = dict(jsonrpc='2.0',method=method,params=params)
    if not notify:
        msg['id']=1
    proc.stdin.write(json.dumps(msg)+'\n')
    proc.stdin.flush()
    if not notify:
        while True:
            res=json.loads(proc.stdout.readline())
            if res.get('id')==1:
                assert 'result' in res,res
                return res['result']

def call(name, path, fail=False, **kw):
    reply=dispatch('tools/call',dict(name=name,arguments={'path':str(path),**kw}))
    obj=json.loads(reply['content'][0]['text'])
    assert bool(reply.get('isError') or obj.get('error') or obj.get('ok') is False)==fail,str(obj)[:950]
    return obj

def build(name, il, **kw):
    path=root/(name+'.gxw')
    call('gx_build_ladder',path,cpu='FX3U',dry_run=False,confirm=True,compile_native=False,il=il,**kw)
    assert path.is_file()
    return path

def fixture(dst, src, stream, transform):
    dst.write_bytes(src.read_bytes())
    with olefile.OleFileIO(str(dst),write_mode=True) as outer:
        buf=io.BytesIO(outer.openstream('_hdb').read())
        inner=olefile.OleFileIO(buf,write_mode=True)
        data=inner.openstream(stream).read()
        inner.write_stream(stream,transform(data))
        inner.close()
        outer.write_stream('_hdb',buf.getvalue())

def check():
    info=dispatch('initialize',dict(protocolVersion='2025-11-25',capabilities={},clientInfo=dict(name='review-test',version='1')))
    dispatch('notifications/initialized',{},True)
    names={t['name'] for t in dispatch('tools/list',{})['tools']}
    print(info['serverInfo']['version'],profile,len(names))
    s6=samples/'S6.gxw'
    broken=root/'partial.gxw'
    fixture(broken,s6,'51',lambda b:b'\0'*len(b))
    original={p:digest(p) for p in (s6,broken,samples/'L.gxw')}
    full=call('gx_project_scan',s6,limit=200)
    assert full['coverage']['completeBlocks']==6,full['blocks']
    partial=call('gx_project_scan',broken,limit=200)
    assert partial['coverage']['completeBlocks']==5,partial['blocks']
    assert partial['blocks'][2]['issues'] and any(l['blockId']=='57' for l in partial['lines'])
    assert all(l['blockId']!='51' for l in partial['lines'])
    last=call('gx_project_scan',broken,block='57',limit=1)
    assert last['nextStart']==1 and last['lines'][0]['block']=='Block5.Program.pou'
    call('gx_project_scan',broken,source_sha256=full['sourceSha256'],fail=True)
    assert call('gx_project_scan',samples/'L.gxw')['coverage']['completeBlocks']==1
    print('PASS 1: six SFC blocks, one corrupt, five retained including final block, paging + stale SHA + ladder')
    if os.getenv('REVIEW_DEBUG'):
        print(full['lines'][:14])
    unknown=root/'unknown.gxw'
    fixture(unknown,s6,'51',lambda b:b.replace(bytes.fromhex('03000304906504'),bytes.fromhex('03ff0304906504'),1))
    original[unknown]=digest(unknown)
    damaged=call('gx_project_scan',unknown,limit=200)
    assert damaged['coverage']['completeBlocks']==5 and damaged['blocks'][2]['status']=='partial',damaged['blocks'][2]
    assert any(l['blockId']=='51' and l['text']=='LD M111' for l in damaged['lines'])
    print('PASS 1b: unsupported instruction isolated, next transition retained',damaged['blocks'][2]['issues'])
    if stage<2:
        return
    line=build('LineA','LD X0\nOUT M10\nLD M10\nAND X1\nOUT M20\nLD M20\nOUT Y0\nEND',device_comments={'X0':'启动请求'})
    words=build('Words','LD X0\nDMOV D100 D200\nMOV K2M10 D20\nEND')
    original.update({f:digest(f) for f in (line,words)})
    m=call('gx_project_xref',line,device='m010',limit=1)
    assert m['counts']=={'W':1,'R':1} and m['nextStart']==1 and m['references'][0]['line']==2,m
    assert call('gx_project_xref',line,device='M10',start=1,source_sha256=m['sourceSha256'])['references'][0]['line']==3
    for dev,kind in [('D101','R'),('D201','W'),('M17','R')]:
        r=call('gx_project_xref',words,device=dev)
        assert r['counts']=={kind:1} and r['references'][0]['implicit'],r
    r=call('gx_project_xref',s6,device='S1')
    assert len({i['blockId'] for i in r['references']})>1 and 'binding' in r['counts'] and 'W' in r['counts'],r
    a=call('gx_project_xref',unknown,device='M111')
    assert a['coverage']['hasIndexGaps'] and a['references'][0]['blockId']=='51',a
    assert call('gx_project_xref',line,device='X0')['references'][0]['deviceComment']=='启动请求'
    print('PASS 2: IL lines, read/write, double words, K2M, cross-block SFC, comments, retained references')
    if stage<3:
        return
    e=call('gx_project_explain',line,io_labels={'X0':'不同的现场名称','x01':'到位反馈'})
    rows={r['device']:r for r in e['devices']}
    assert rows['X0']['existingComment']=='启动请求' and not rows['X0']['draft'] and rows['X0']['nameConflict']
    assert rows['X1']['draft']=='到位反馈' and rows['X1']['draftSource']=='io_labels'
    assert rows['M20']['conditions'][0]['dependsOn']==['M10','X1'] and rows['M20']['drives']==['Y0']
    assert rows['Y0']['draftSource']=='logic_only' and 'M20' in rows['Y0']['draft']
    assert call('gx_project_explain',line,device='M20')['total']==1
    call('gx_project_explain',line,io_labels={'X0':'a','x00':'b'},fail=True)
    e=call('gx_project_explain',s6)
    assert e['overview']['sfcSteps']>6 and any(t['whenIl']=='LD M100' for t in e['transitions'])
    print('PASS 3: preserved original, reported conflict, mapped field label, inferred M20 and Y0, SFC flow')
    if stage<4:
        return
    def fault(p, **points):
        return call('gx_fault_trace',p,device='Y0',snapshot={'M8000':1,'Y0':0,**points})
    f=fault(line,M20=0,M10=1,X0=1,X1=0)
    assert f['status']=='blocked' and f['candidates'][0]['path']==['Y0','M20','X1'],f
    f=fault(line,M20=0,M10=0,X0=0,X1=1)
    assert f['candidates'][0]['path']==['Y0','M20','M10','X0'] and not f['missingDevices'],f
    f=call('gx_fault_trace',line,device='y00')
    assert f['status']=='needs_snapshot' and set(f['missingDevices'])=={'M8000','Y0','M20','M10','X0','X1'},f
    assert fault(line,M8000=0)['status']=='cpu_stopped'
    assert fault(line,Y0=1)['status']=='active'
    assert fault(line,M20=1)['status']=='condition_disagrees'
    assert call('gx_fault_trace',line,device='Y1',snapshot={'M8000':1,'Y1':0})['status']=='no_writer'
    assert call('gx_fault_trace',line,device='Y0',snapshot={'Y0':0,'y00':1},fail=True)
    assert call('gx_fault_trace',line,device='Y0',max_depth=1,snapshot={'Y0':0,'M20':0,'X1':1,'M10':0,'M8000':1})['truncated']
    assert call('gx_fault_trace',broken,device='Y0')['status']=='partial_project'
    for name,il,points,status in [
        ('parallel','LD X0\nOR X1\nANI X2\nOUT Y0\nEND',{'X0':0,'X1':1,'X2':1},'blocked'),
        ('any','LD X0\nOR X1\nOUT Y0\nEND',{'X0':0,'X1':0},'blocked'),
        ('compare','LD>= D0 K10\nOUT Y0\nEND',{'D0':9},'blocked'),
        ('cycle','LD M10\nOUT M20\nLD M20\nOUT M10\nLD M20\nOUT Y0\nEND',{'M10':0,'M20':0},'blocked'),
        ('latch','LD X0\nSET Y0\nEND',{'X0':0},'history_required'),
        ('multiple','LD X0\nSET Y0\nLD X1\nRST Y0\nEND',{'X0':0,'X1':0},'multiple_writers')]:
        path=build(name,il)
        original[path]=digest(path)
        f=fault(path,**points)
        assert f['status']==status,(name,f)
        if name=='parallel':
            assert len(f['candidates'])==1 and f['candidates'][0]['reason']=='inhibit_active' and f['candidates'][0]['path']==['Y0','X2'],f
        if name=='cycle':
            assert f['stops'][0]['reason']=='cycle' and len(f['trace'])==3
        if name=='any':
            assert f['trace'][0]['writers'][0]['unmet']['join']=='any'
        if name=='compare':
            assert f['candidates'][0]['evidence']['leftActual']==9
    print('PASS 4: recursive trace, missing samples, stopped/active, contradiction, aliases, limits, partial read, NC/OR, comparison, loop, latches and multiple writers')
    for f,h in original.items():
        assert digest(f)==h
    print('PASS unchanged source hashes',len(original))

with tempfile.TemporaryDirectory() as temp:
    root=Path(temp)
    env=dict(os.environ,GXWORKS2_MCP_HOME=str(root/'workspace'),GXWORKS2_EVIDENCE_DIR=str(root/'evidence'),GXWORKS2_MCP_TOOL_PROFILE=profile,GXWORKS2_DISABLE_STAR_PROMPT='1')
    proc=subprocess.Popen([str(exe)],cwd=root,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,encoding='utf-8')
    try:
        check()
    finally:
        proc.stdin.close()
        assert proc.wait(timeout=15)==0
