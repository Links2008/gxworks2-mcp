"""Offline end-to-end checks. Run with Python 3 and a built server path."""
import hashlib, json, os, subprocess, sys, tempfile
from pathlib import Path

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
    if fail and reply.get('isError'):
        return {'error':reply['content'][0]['text']}
    obj=json.loads(reply['content'][0]['text'])
    assert bool(reply.get('isError') or obj.get('error') or obj.get('ok') is False)==fail,str(obj)[:950]
    return obj

def build(name, il, **kw):
    path=root/(name+'.gxw')
    call('gx_build_ladder',path,cpu='FX3U',dry_run=False,confirm=True,compile_native=False,il=il,**kw)
    assert path.is_file()
    return path

def start():
    global proc
    proc=subprocess.Popen([str(exe)],cwd=root,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,encoding='utf-8')
    info=dispatch('initialize',dict(protocolVersion='2025-11-25',capabilities={},clientInfo=dict(name='review-test',version='1')))
    dispatch('notifications/initialized',{},True)
    names={t['name'] for t in dispatch('tools/list',{})['tools']}
    assert {'gx_retest_plan','gx_fault_replay','gx_project_context','gx_comm_review'}<=names
    print(info['serverInfo']['version'],profile,len(names))

def stop():
    proc.stdin.close()
    assert proc.wait(timeout=15)==0

def check():
    start()
    original={}
    base=build('base','LD X0\nANI X1\nOUT M10\nLD M10\nOUT T0 K10\nLD T0\nOUT Y0\nEND')
    after=build('after','LD X0\nANI X1\nOR X2\nOUT M10\nLD M10\nOUT T0 K20\nLD T0\nOUT Y0\nLD M10\nOUT Y1\nEND')
    original.update({p:digest(p) for p in (base,after)})
    plan={'baseline_path':str(base),'io_csv':'device,direction\nX0,input\nX1,input\nX2,input\nY0,output'}
    a=call('gx_retest_plan',after,**plan)
    kinds={c['code']:c for c in a['cases']}
    assert {'interlock_contact_removed','timer_counter_preset_changed','new_physical_output_write','io_mismatch'}<=set(kinds),a
    assert set(a['affectedOutputs'])=={'Y0','Y1'} and len(a['currentEvidenceIds'])==3
    assert kinds['timer_counter_preset_changed']['writers']['after'][0]['line']==6
    assert all(c['status']=='not_run' and c['steps'] and c['expected'] for c in a['cases'])
    b=call('gx_retest_plan',after,**plan,baseline_sha256=digest(base),source_sha256=digest(after),limit=1)
    assert b['nextStart']==1 and b['planId']==a['planId'] and b['cases'][0]['caseId']==a['cases'][0]['caseId']
    assert call('gx_retest_plan',base,baseline_path=str(base))['total']==0
    assert 'source_changed' in call('gx_retest_plan',base,**plan,source_sha256=digest(after),fail=True)['error']
    print('PASS 1: lost interlock, timer preset, new output, downstream Y0, IO gap, evidence IDs, paging, unchanged and stale input')
    if stage<2:
        return
    line=build('line','LD X0\nOUT M10\nLD M10\nAND X1\nOUT Y0\nEND')
    original[line]=digest(line)
    csv='time_ms,M8000,Y0,M10,X0,X1\n0,1,1,1,1,1\n10,1,0,1,1,0\n20,1,1,1,1,1\n20,1,,1,1,1\n90,1,1,1,1,1'
    r=call('gx_fault_replay',line,device='Y0',expected=1,csv=csv,max_gap_ms=30)
    assert r['firstObservedMismatch']['atMs']==10 and r['singleFrameExcursionCount']==2,r
    assert r['focus']['diagnosis']['candidates'][0]['path']==['Y0','X1']
    q=r['quality']
    assert q['framesWithMissingValues']==1 and q['framesWithEqualTimes']==2 and q['gaps']==1 and q['targetSamples']==4
    assert r['frames'][3]['mismatch'] is None and not r['frames'][4]['changes']
    archived=call('gx_fault_replay',line,device='Y0',expected=1,csv=csv,archive=True,source_sha256=digest(line))
    assert archived['persisted'] and archived['recordingId'] and archived['recordingSha256']==r['recordingSha256']
    stop()
    start()
    replayed=call('gx_fault_replay',line,device='Y0',expected=1,recording_id=archived['recordingId'],max_gap_ms=30)
    assert replayed['frames']==r['frames'] and replayed['recordingSha256']==r['recordingSha256']
    call('gx_fault_replay',after,device='Y0',recording_id=archived['recordingId'],fail=True)
    call('gx_fault_replay',after,device='Y0',recording_id=a['currentEvidenceIds'][0],fail=True)
    print('PASS 2b: archived CSV, closed process, restored by receipt, rejected wrong file and unrelated evidence')
    rec={'sourceSha256':digest(line),'timelineTruncated':True,'maxSampleGapMs':8,'timeline':[
        {'atMs':0.1,'values':{'M8000':1,'Y0':1}},{'atMs':100.2,'values':{'M8000':1,'Y0':0,'X1':0,'M10':1},'step':2}]}
    sim=call('gx_fault_replay',line,device='Y0',expected=1,recording=rec,max_gap_ms=10,frame=1,start=1,limit=1)
    assert sim['quality']['sourceTruncated'] and sim['quality']['gaps']==0 and sim['frames'][0]['step']==2
    assert sim['focus']['diagnosis']['status']=='blocked'
    call('gx_fault_replay',after,device='Y0',recording=rec,fail=True)
    types={'D200':'uint32','D210':'int32'}
    frame={'step':0,'atMs':1,'values':{'D200':74565,'D210':-70000,'M8000':1,'Y0':0,'X1':0,'M10':1}}
    old={'scenario':{'steps':[{'types':types}]},'timeline':[frame]}
    rich={'timeline':[dict(frame,types=types)]}
    for src in (old,rich):
        result=call('gx_fault_replay',line,device='Y0',expected=1,recording=src)
        assert result['focus']['types']==types and result['focus']['diagnosis']['status']=='blocked'
        for dev,n in [('D200',74565),('D210',-70000)]:
            r=call('gx_fault_replay',line,device=dev,expected=n,recording=src)
            assert r['frames'][0]['actual']==n and r['observedMismatchCount']==0
    for bad in [frame,dict(frame,types=dict(types,D210='uint32')),
                dict(frame,types=types,values=dict(frame['values'],D201=1)),
                dict(frame,types={'D7999':'int32'},values={'D7999':0}),
                dict(frame,types={'D8511':'uint32'},values={'D8511':7}),
                dict(frame,types={'X1':'int32'},values={'X1':0}),
                dict(frame,types={'D2':'uint32'},values={'D2':4294967296})]:
        call('gx_fault_replay',line,device=next(iter(bad['values'])),recording={'timeline':[bad]},fail=True)
    call('gx_fault_replay',line,device='D200',expected=-1,recording=rich,fail=True)
    call('gx_fault_replay',line,device='Y0',recording=dict(old,timeline=[dict(frame,types=dict(types,D200='int32'))]),fail=True)
    print('PASS 2c: typed timeline, legacy steps, high word overlap, signed values, invalid pairs and conflicting metadata')
    for bad in ['atMs,Y0\n2,0\n1,1','atMs,Y0,Y00\n0,1,0','atMs,Y0\n0,2','atMs,Y0\nNaN,0','atMs,Y0\n0,1,2']:
        call('gx_fault_replay',line,device='Y0',csv=bad,fail=True)
    print('PASS 2: short excursion, first deviation with trace, missing/tied/gap frames, recorded changes, stale recording, malformed input')
    if stage<3:
        return
    info=call('gx_project_context',after)
    assert info['status']=='not_found'
    note={'action':'save','source_sha256':digest(after),'notes':'复核 X2 并联支路','pending':['确认 Y1 点表'],'watch':['Y1','M10'],'evidence_ids':a['currentEvidenceIds']}
    saved=call('gx_project_context',after,**note)
    assert saved['status']=='saved' and saved['context']['watch'][0]['writerCount']==1
    assert len(saved['verifiedEvidence'])==3 and not saved['projectModified']
    call('gx_project_context',after,**note,fail=True)
    call('gx_project_context',after,action='save',notes='missing hash',fail=True)
    call('gx_project_context',base,**{**note,'source_sha256':digest(base)},fail=True)
    stop()
    start()
    restored=call('gx_project_context',after)
    assert restored['context']==saved['context'] and restored['status']=='restored' and len(restored['verifiedEvidence'])==3
    different=root/'other.gxw'
    different.write_bytes(after.read_bytes())
    assert call('gx_project_context',different)['status']=='not_found'
    a1=call('gx_project_context',different,action='save',notes='old data',source_sha256=digest(different))
    different.write_bytes(base.read_bytes())
    stale=call('gx_project_context',different)
    assert stale['status']=='source_changed' and stale['changedBlockIds'] and 'old data' not in str(stale)
    newer=call('gx_project_context',different,action='save',source_sha256=digest(different),revision=stale['revision'],notes='new data')
    assert newer['context']['notes']=='new data'
    call('gx_project_context',different,action='save',source_sha256=digest(different),revision=stale['revision'],notes='old data',fail=True)
    receipt=root/'evidence'/(a['currentEvidenceIds'][0]+'.json')
    receipt.write_bytes(b'{}')
    invalid=call('gx_project_context',after)
    assert invalid['evidenceWarning'] and invalid['verifiedEvidence']==[]
    print('PASS 3: process restart, restored notes/watch/tasks/3 receipts, duplicate save, path isolation, changed source, concurrent revision, corrupt receipt')
    if stage<4:
        return
    comm=build('comm','LD M8411\nMOV H1087 D8400\nMOV K1000 D8409\nLD M10\nADPRW K2 H3 K100 K2 D100\nLD M11\nADPRW K7 H10 K110 K2 D120\nLD M12\nFROM K0 K10 D200 K2\nLD M13\nTO K0 K11 D210 K1\nLD M14\nIVWR K1 K7 K50 K2\nLD M15\nRS2 D50 K10 D60 K20 K1\nEND')
    original[comm]=digest(comm)
    spec=dict(stations=[1,2],parameters={'D8409':500,'D220':100},serial={'D8400':{'baud':19200,'dataBits':8,'parity':'even','interface':'RS485'}})
    v=call('gx_comm_review',comm,**spec)
    assert v['counts']=={'module_buffer':2,'serial':1,'parameter':2,'inverter_parameter':1,'modbus':2},v
    rows=v['entries']
    assert rows[0]['detail']['serialFormat']['baud']==9600 and rows[0]['condition']=='M8411'
    assert rows[2]['detail']['function']==3 and rows[3]['detail']['function']==16
    assert rows[4]['detail']['direction']=='module_to_plc' and rows[4]['detail']['words']==2 and rows[5]['detail']['direction']=='plc_to_module'
    assert rows[6]['detail']['parameter']=='K7' and rows[7]['detail']['receiveBuffer']=='D60'
    findings={x['code'] for e in rows for x in e['findings']}
    assert {'parameter_mismatch','serial_mismatch','station_not_listed','external_write_review'}<=findings,v
    assert any(x['code']=='no_direct_literal' for x in v['reviewItems'])
    assert call('gx_comm_review',comm,limit=1,start=1,**spec)['entries'][0]==rows[1]
    ok=call('gx_comm_review',comm,serial={'D8400':{'baud':9600,'parity':'even'}},parameters={'D8409':1000})
    assert not ok['entries'][0]['findings'] and not ok['entries'][1]['findings']
    unusual=build('unusual','LD M0\nADPRW K0 H3 K200 K126 D200\nLD M1\nADPRW D10 H3 D20 D30 D300\nLD M2\nMOV D1 D8400\nEND')
    original[unusual]=digest(unusual)
    v=call('gx_comm_review',unusual,parameters={'D8400':1})
    codes={x['code'] for e in v['entries'] for x in e['findings']}
    assert {'broadcast_read','invalid_count','dynamic_station','dynamic_request_range','runtime_or_multiword_value'}<=codes,v
    for d,direction in [('D100','W'),('D101','W'),('D120','R'),('D121','R'),('D50','R'),('D60','W')]:
        ref=call('gx_project_xref',comm,device=d)
        assert ref['counts']=={direction:1},ref
        row=ref['references'][0]
        assert row['bufferScope']==('head_only' if d in ('D50','D60') else 'registers')
        if d in ('D101','D121'):assert row['implicit'] and row['baseDevice']=='D'+str(int(d[1:])-1)
    assert call('gx_project_xref',comm,device='D102')['total']==0
    for d in ['D200','D300']:
        assert call('gx_project_xref',unusual,device=d)['counts']=={'unknown':1}
    assert call('gx_project_xref',unusual,device='D301')['total']==0
    assert call('gx_comm_review',line)['total']==0
    print('PASS 4: ADPRW, RS2, FROM/TO, IVWR, serial format, parameter mismatch/missing, broadcast, dynamic stations and invalid counts')
    # New simulation helpers must validate requests without requiring a virtual CPU.
    preview=call('gx_retest_run',after,baseline_path=str(base),outputs=['Y0','Y1'])
    assert preview['testedVectorsPassed'] is None and not preview['passed'] and not preview['simulationPassed']
    assert preview['versionStatus']=='not_checked' and preview['processAcceptance']=='not_evaluated'
    assert preview['status']=='preview' and not preview['executed'] and len(preview['steps'])==8
    assert preview['skipped'][0]['device']=='Y1'
    current=call('gx_retest_run',after,baseline_path=str(base),outputs=['Y0','Y1'],expect_from='current')
    assert current['coveredOutputs']==['Y0','Y1'] and current['previewId']!=preview['previewId']
    assert all('Y0' in s['expect'] and 'Y1' in s['expect'] for s in current['steps'])
    call('gx_retest_run',after,baseline_path=str(base),outputs=['Y0'],confirm=True,preview_id='invalid',pid=1,fail=True)
    call('gx_retest_run',after,baseline_path=str(base),outputs=['X0'],fail=True)
    dest=root/'instrumented.gxw'
    stamp=dict(artifact_path=str(dest),marker_start='D7300')
    marked=call('gx_runtime_check',line,action='preview',**stamp)
    assert marked['simulationOnly'] and len(marked['reserved'])==9
    call('gx_runtime_check',line,action='build',confirm=True,source_sha256=digest(line),preview_id='wrong',fail=True,**stamp)
    call('gx_runtime_check',line,action='preview',marker_start='D7992',artifact_path=str(dest),fail=True)
    assert not dest.exists()
    sfc=Path(__file__).resolve().parents[2]/'compat/samples/S6.gxw'
    state={'S0':1,'S20':0,'M100':0,'M8000':1}
    for bit,expected in [(0,'blocked'),(1,'condition_met')]:
        state['M100']=bit
        result=call('gx_sfc_stall',sfc,block='Block.Program.pou',snapshot=state)
        assert result['blocks'][0]['status']==expected and not result['blocks'][0]['suspectedStall']
    call('gx_fault_capture',line,action='arm',devices=['D2','D3'],types={'D2':'int32'},trigger={'device':'D2','op':'change'},pid=1,fail=True)
    call('gx_fault_capture',line,action='arm',devices=['D2'],trigger={'device':'D2','op':'rising'},pid=1,fail=True)
    call('gx_fault_capture',line,action='status',job_id='unknown',fail=True)
    print('PASS native workflow guards, expected output sets, SFC snapshots, recording validation, stale build preview')
    # A reviewed copy can extend a populated QCD without replacing names.
    labeled=build('labeled','LD X0\nOUT M10\nLD M10\nOUT Y0\nEND',device_comments={'X0':'原名'})
    original[labeled]=digest(labeled)
    opts=dict(io_csv='地址,注释\nX0,冲突\nY0,运行\nY1,备用',output_path=str(root/'more.gxw'))
    p=call('gx_comment_batch',labeled,**opts)
    assert p['additions']=={'Y0':'运行'} and p['unusedDevices']==['Y1'] and not (root/'more.gxw').exists()
    apply=dict(confirm=True,source_sha256=digest(labeled),preview_id=p['previewId'])
    call('gx_comment_batch',labeled,fail=True,include_inferred=True,**opts,**apply)
    call('gx_comment_batch',labeled,fail=True,io_labels={'Y00':'重名'},**opts)
    assert call('gx_comment_batch',labeled,**opts,**apply)['readbackVerified']
    call('gx_comment_batch',labeled,fail=True,**opts,**apply)
    chart=root/'signals.html'
    opts=dict(csv='time_ms,Y0,M10\n0,0,\n1,1,1\n1,0,1\n99,0,0',device='Y0',expected=0,max_gap_ms=8,output_path=str(chart))
    c=call('gx_timing_chart',line,**opts)
    assert c['firstObservedMismatch']['frame']==1 and c['quality']['gaps']==1 and not chart.exists()
    c=call('gx_timing_chart',line,confirm=True,**opts)
    assert c['htmlSha256']==digest(chart) and '__WAVE_DATA__' not in chart.read_text('utf8')
    call('gx_timing_chart',line,**opts,confirm=True,fail=True)
    call('gx_timing_chart',line,**opts,devices=['X7'],fail=True)
    gap_csv='time_ms,Y0\n0,0\n15,0\n30,0\n30030,0\n30045,0'
    for name in ('gx_timing_chart','gx_fault_replay'):
        quality=call(name,line,device='Y0',csv=gap_csv)['quality']
        assert quality['thresholdSource']=='median' and quality['medianIntervalMs']==15 and quality['gaps']==1
        assert quality['maxGapThresholdMs']==22.5 and quality['orderUncertain'] and quality['gapWindows'][0]['durationMs']==30000
        assert call(name,line,device='Y0',csv=gap_csv,max_gap_ms=30000)['quality']['gaps']==0
        for sparse in ('time_ms,Y0\n0,0','time_ms,Y0\n0,0\n500,1\n500,1'):
            assert call(name,line,device='Y0',csv=sparse)['quality']['gapAssessment']=='insufficient_data'
        assert call(name,line,device='Y0',recording=rec)['quality']['gapAssessment']=='change_only'
    slow={'changeOnly':False,'sampleIntervalMs':15,'timeline':[{'atMs':t,'values':{'Y0':0}} for t in [0,23,46,68,91,114,137,160,184,410,433]]}
    q=call('gx_timing_chart',line,device='Y0',recording=slow)['quality']
    assert q['gaps']==1 and q['requestedPeriodOverruns']==9 and q['thresholdSource']=='observed_cadence'
    assert q['gapWindows'][0]['durationMs']==226 and q['cadenceSlowerThanRequested']
    assert call('gx_fault_replay',line,device='Y0',recording=slow,max_gap_ms=22.5)['quality']['gaps']==9
    moves=build('moves','LD X0\nBMOV D10 D20 K3\nLD X1\nMOV D100Z0 D40\nEND')
    f=call('gx_dataflow',moves,device='D21')
    assert {i['from'] for i in f['edges'] if i['kind']=='data'}=={'D11'},f
    f=call('gx_dataflow',moves,device='D40',indices={'Z0':-3})
    assert any(i['from']=='D97' for i in f['edges']) and f['resolutionCount']==1
    assert call('gx_dataflow',moves,device='D40')['unresolvedCount']==1
    call('gx_dataflow',moves,device='D40',indices={'Z8':0},fail=True)
    assert any(i['kind']=='external_receive' for i in call('gx_dataflow',comm,device='D101')['edges'])
    assert any(i['path']==['X0','M10','Y0'] for i in call('gx_dataflow',line,device='X0',direction='downstream')['edges'])
    for address,endpoint in [('D210','@TO:module=K0:buffer=K11'),('D50','@RS2:channel=K1:tx'),('D121','@ADPRW:station=K7:')]:
        edges=call('gx_dataflow',comm,device=address,direction='downstream')['edges']
        assert any(e['kind']=='external_send' and e['to'].startswith(endpoint) for e in edges),edges
        assert not any(e['to']=='D60' for e in edges)
    branches=build('branches','LD X4\nMOV K314 D100\nLDI X4\nMOV K271 D100\nLD X0\nMOV D100 D200\nEND')
    multi=call('gx_dataflow',branches,device='D200')['multipleWriters'][0]
    assert multi['writerCount']==2 and not multi['orderVerified']
    assert [s['condition'] for s in multi['sites']]==['X4','!X4']
    assert [s['contacts'][0]['negated'] for s in multi['sites']]==[False,True]
    def frame(t,s,d='rx'):
        return dict(at_ms=t,direction=d,hex=s)
    def adu(hex_data):
        data=bytes.fromhex(hex_data)
        crc=0xffff
        for b in data:
            crc^=b
            for _ in range(8):
                crc=(crc>>1)^(0xa001 if crc&1 else 0)
        return (data+crc.to_bytes(2,'little')).hex()
    tx=frame(0,'02 03 00 64 00 02 85 e7','tx')
    normal=frame(5,'02 03 04 01 3a 01 0f a9 56')
    def diagnose(frames,**kw):
        return call('gx_comm_diagnose',comm,frames=frames,timeout_ms=100,**kw)
    ok=diagnose([tx,normal])
    assert ok['normalResponses']==1 and not ok['findingCounts'] and ok['transactions'][0]['matches']
    assert diagnose([tx],end_ms=99)['findingCounts']=={'incomplete_window':1}
    assert diagnose([tx],end_ms=100)['findingCounts']=={'timeout':1}
    assert diagnose([tx,frame(10,'02830230f1')])['transactions'][0]['exceptionCode']==2
    assert diagnose([tx,dict(normal,at_ms=150)])['findingCounts']=={'late_response':1}
    assert diagnose([tx,frame(1,'020304013a010fa957')],end_ms=110)['findingCounts']=={'timeout':1,'bad_crc':1}
    faults=diagnose([normal,dict(tx,at_ms=9),frame(10,adu('03030400010002')),frame(20,adu('02040400010002')),frame(21,adu('02030200ff')),frame(22,'0203')],end_ms=110)
    assert set(faults['findingCounts'])=={'orphan_response','station_mismatch','function_mismatch','response_byte_count','truncated_frame','timeout'}
    assert diagnose([frame(1,adu('000600020001'),'tx')])['broadcasts']==1
    for time in (95,105):
        a=diagnose([tx,dict(tx,at_ms=time),dict(normal,at_ms=time+10)])
        assert a['normalResponses']==0 and a['possibleRetries']==a['ambiguousResponses']==1
        assert [t['status'] for t in a['transactions']]==['ambiguous']*2
        assert a['transactions'][1]['possibleRetryOf']==0
        assert [x['late'] for x in a['findings'][-1]['detail']['candidates']]==[True,False]
    diff_addr=frame(105,adu('0203006a0002'),'tx')
    diff_station=frame(105,adu('030300640002'),'tx')
    assert diagnose([tx,diff_addr,dict(normal,at_ms=115)])['ambiguousResponses']==1
    late=diagnose([tx,diff_station,dict(normal,at_ms=115),frame(122,adu('03030400010002'))])
    assert late['normalResponses']==1 and late['transactions'][0]['status']=='late' and late['transactions'][1]['rx']==3
    assert late['findingCounts']['out_of_order_response']==1
    regular=diagnose([tx,normal,dict(tx,at_ms=95),dict(normal,at_ms=105)])
    assert regular['normalResponses']==2 and regular['possibleRetries']==0
    assert diagnose([tx,dict(normal,at_ms=0)])['normalResponses']==0
    diagnose([normal,tx],fail=True)
    diagnose([frame(0,'xx')],fail=True)
    print('PASS comment merge, chart, indexed dataflow, RTU errors and boundaries')
    for f,h in original.items():
        assert digest(f)==h
    print('PASS unchanged file hashes',len(original))

with tempfile.TemporaryDirectory() as temp:
    root=Path(temp)
    env=dict(os.environ,GXWORKS2_MCP_HOME=str(root/'workspace'),GXWORKS2_EVIDENCE_DIR=str(root/'evidence'),GXWORKS2_MCP_TOOL_PROFILE=profile,GXWORKS2_DISABLE_STAR_PROMPT='1')
    try:
        check()
    finally:
        if proc.poll() is None:
            stop()
