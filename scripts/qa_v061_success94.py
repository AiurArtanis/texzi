"""One owned application with an inherited, separately bound new-window child."""
import hashlib,json,os,subprocess,time,ctypes as C,re
from ctypes import wintypes as W
from pathlib import Path
from types import SimpleNamespace
spot="命令面板（Spotlight）"
cmd="搜索范围：命令"
create="新建窗口"
success="成功：已启动新的 Texzi 窗口"
raw=b'QA94 SUCCESS\nALPHA94\n'
source='QA94.txt — QA94 — texzi'
blank='未命名-1 — texzi'
actions={('button',spot):'click',('button',cmd):'click',('textfield',spot):'set-value',('option',create):'click',('button','Close'):'click'}
def target(ns,sid,key,used,vis,aid):
    choice=[n for n in ns if (n.get('role'),n.get('name'))==key]
    if len(choice)!=1 or key not in actions:return None
    node=choice[0];ref=node.get('ref_id') or ''
    if not vis(node) or node.get('identity_unproven') or ref in used:return None
    if sum(n.get('ref_id')==ref for n in ns)!=1 or not re.fullmatch('@'+re.escape(sid)+r':e\d+',ref):return None
    if key==('button','Close'):
        parents=[n for n in ns if aid(n)=='TitleBar']
        if aid(node)!='Close' or len(parents)!=1 or node not in parents[0].get('children',[]):return None
    if key[0]=='textfield' and 'focused' not in node.get('states',[]):return None
    return ref if ('SetValue' if key[0]=='textfield' else 'Click') in node.get('available_actions',[]) else None

def title_ok(row,pid,tick,name,wid):
    return row.get('pid')==pid and row.get('process_instance')==f"windows-proc-v1:{tick//10**7}:{tick%10**7}" and row.get('id')==wid and row.get('visible') and not row.get('minimized') and row.get('title')==name

class Job:
    def __init__(self,need):
        k=C.WinDLL('kernel32',use_last_error=True)
        def api(name,ret,*args):
            fn=getattr(k,name);fn.argtypes=args;fn.restype=ret;return fn
        D,H,B,P=W.DWORD,W.HANDLE,W.BOOL,C.c_void_p
        self.close=api('CloseHandle',B,H)
        self.add=api('AssignProcessToJobObject',B,H,H)
        self.inside=api('IsProcessInJob',B,H,H,C.POINTER(B))
        self.query=api('QueryInformationJobObject',B,H,D,P,D,P)
        self.open=api('OpenProcess',H,D,B,D)
        self.image=api('QueryFullProcessImageNameW',B,H,D,W.LPWSTR,C.POINTER(D))
        self.wait=api('WaitForSingleObject',D,H,D)
        self.code=api('GetExitCodeProcess',B,H,C.POINTER(D))
        self.need=need
        self.job=api('CreateJobObjectW',H,P,P)(None,None)
        need(self.job and C.sizeof(P)==8,'no private job')
        # x64 JOBOBJECT_EXTENDED_LIMIT_INFORMATION. No breakaway or inherited job handle.
        limits=(D*36)();limits[4]=0x2000
        need(api('SetInformationJobObject',B,H,D,P,D)(self.job,9,limits,C.sizeof(limits)),'job limit')
    def ids(self):
        b=(C.c_size_t*6)()
        self.need(self.query(self.job,3,b,C.sizeof(b),None),'job query')
        count=b[0]>>32
        self.need(count<=2 and count==(b[0]&0xffffffff),'unexpected process count')
        return set(b[1:1+count])
    def valid(self,h,path):
        v=W.BOOL();buf=C.create_unicode_buffer(32768);n=W.DWORD(len(buf))
        self.need(self.wait(h,0)==258 and self.inside(h,self.job,C.byref(v)) and v.value,'not live in private job')
        self.need(self.image(h,0,buf,C.byref(n)) and Path(buf.value)==path,'different image')
    def exit(self,h):
        code=W.DWORD()
        if self.wait(h,10000)!=0 or not self.code(h,C.byref(code)):return None
        return code.value

def run(rec,private,app,env,desk,session,ad,inventory,need,walk,vis,aid):
    def owned(p):
        return p.is_absolute() and p.resolve(strict=True)==p and not p.lstat().st_file_attributes&0x400
    need(all(owned(p) for p in (private,*private.parents,app)),'unexpected ancestry')
    for k in ('USERPROFILE','APPDATA','LOCALAPPDATA','XDG_CONFIG_HOME'):
        p=Path(env[k])
        need(owned(p) and p.is_relative_to(private) and not list(p.iterdir()),'profile in use')
    root=private.parent/'evidence'
    folder=private/'QA94';folder.mkdir()
    config=Path(env['APPDATA'])/'texzi';config.mkdir()
    env['LOCALAPPDATA']=env['XDG_CONFIG_HOME']=env['APPDATA']
    doc=folder/'QA94.txt';peer=folder/'peer94.txt';settings=config/'settings.json'
    initial={doc:raw,peer:b'QA94 GUARD\n',settings:json.dumps({'version':1,'user':{'files.autoSave':'off','updates.checkOnStartup':False,'workbench.layout':'modern'},'folders':{}}).encode()}
    for p,data in initial.items():
        with p.open('xb') as targetfile:targetfile.write(data)
    def disk():
        need(owned(folder) and owned(config) and set(folder.iterdir())=={doc,peer},'workspace changed')
        out={}
        for p,b in initial.items():
            need(owned(p) and p.is_file(),'fixture changed')
            with p.open('rb') as f:
                st=os.fstat(f.fileno())
                need(st.st_nlink==1 and st.st_ino and f.read(len(b)+1)==b,'disk changed')
                out[p.name]=[len(b),hashlib.sha256(b).hexdigest(),st.st_dev,st.st_ino]
        return out
    rec['original']=disk()
    rec['stage']='job'
    job=Job(need)
    need(not inventory() and not job.ids() and desk.check()==session,'unclear environment')
    proc=None;extra=None
    pins={};used=set()
    rec['windows']={};rec['actions']=[];rec['reads']=[];rec['exits']={}
    def pin(who,r,pid,h):
        name=source if who=='source' else blank
        job.valid(h,app)
        tick=desk.generation(SimpleNamespace(_handle=h,poll=lambda:None))
        wid=r['id']
        need(pid in job.ids() and title_ok(r,pid,tick,name,wid) and re.fullmatch(r'w-[1-9]\d*',wid),'generation mismatch')
        if who=='child':
            a=pins['source']
            need(pid!=a.pid and a.wid!=wid and tick>a.tick and job.ids()=={a.pid,pid},'not distinct')
        pins[who]=SimpleNamespace(pid=pid,handle=h,tick=tick,name=name,wid=wid)
        rec['windows'][who]=dict(window=wid,pid=pid,creationFiletime=tick,session=session,title=name)
    def check(who):
        z=pins[who];job.valid(z.handle,app)
        rows=inventory()
        need(desk.check()==desk.session_id(z.pid)==session and z.pid in job.ids() and 1<=len(rows)<=2 and all(r['pid'] in job.ids() for r in rows),'different session or job')
        r,=[r for r in rows if r['pid']==z.pid]
        need(title_ok(r,z.pid,z.tick,z.name,z.wid),'changed owner')
        pid=W.DWORD();hwnd=int(z.wid[2:]);tid=desk.owner(hwnd,C.byref(pid))
        need(tid and pid.value==z.pid and desk.object_name(desk.desktop(tid)).lower()=='default' and not desk.owner_window(hwnd,4),'not an independent root')
        return r
    def snapshot(who,label):
        z=pins[who]
        rec['stage']=label;check(who);a=time.monotonic()
        data=ad('snapshot','--window-id',z.wid,'--include-bounds','--max-depth','48')
        b=time.monotonic();r=check(who)
        need(data['complete'] and data['app'].casefold()==app.name.casefold() and data['window']['id']==z.wid and data['tree']['name']==z.name,'snapshot mismatch')
        ns=list(walk(data['tree']));sid=data['snapshot_id']
        need(not any(n.get('role') in ('dialog','alert') and vis(n) and aid(n)!='texzi.notifications.card' for n in ns),'unexpected modal')
        cards=[n for n in ns if aid(n)=='texzi.notifications.card' and vis(n)]
        state=dict(who=who,tag=label,time=[a,b],snapshot=sid,window=z.wid,foreground=r.get('is_focused'),
           success=len(cards)==1 and cards[0].get('name')==success,cards=len(cards),
           query=any(n.get('role')=='textfield' and n.get('name')==spot and 'focused' in n.get('states',[]) for n in ns),
           clean=any(n.get('name')=='QA94.txt（已保存）' and 'selected' in n.get('states',[]) for n in ns),
           body=any(n.get('role')=='textfield' and n.get('name')==raw.decode() and vis(n) for n in ns))
        rec['reads'].append(state)
        (root/('success-'+label+'-owned-tree.json')).write_text(json.dumps(ns[0],ensure_ascii=False),'utf8')
        return ns,state
    def selector(frame,key):
        ns,state=frame
        return target(ns,state['snapshot'],key,used,vis,aid)
    def deliver(frame,key):
        ns,state=frame;who=state['who']
        ref=selector(frame,key)
        need(ref and check(who)['is_focused'] and disk()==rec['original'],'unsafe target')
        op=actions[key]
        event=dict(key=key,who=who,ref=ref,snapshot=state['snapshot'],command=op,attempts=1,when=time.monotonic())
        rec['actions'].append(event);used.add(ref)
        try:result=ad(op,ref,*([create] if op=='set-value' else []))
        except Exception as exc:
            event['error']=getattr(exc,'report',type(exc).__name__)
            if key!=('button','Close') and not(isinstance(event['error'],dict) and event['error'].get('delivery')=='delivered_unverified'):raise
        else:event['disposition']=result.get('disposition')
        event['end']=time.monotonic()
    def capture(label):
        z=pins['source'];check('source')
        dst=private/('success-'+label+'-owned-window.png')
        need(not dst.exists(),'stale image')
        try:
            res=ad('screenshot','--window-id',z.wid,str(dst))
            check('source')
            need(owned(dst) and res['format']=='png','invalid screenshot')
            (root/dst.name).write_bytes(dst.read_bytes())
        except Exception as exc:rec.setdefault('captureError',{})[label]=getattr(exc,'report',type(exc).__name__)
    def close(who):
        z=pins[who]
        f=snapshot(who,who+'-close')
        need(not f[1]['query'] and (who=='child' or f[1]['clean'] and f[1]['body']),'window not clean')
        deliver(f,('button','Close'))
        rec['exits'][who]=job.exit(z.handle)
        need(rec['exits'][who]==0,'not normally retired')
    def qualify(who):
        nonlocal extra
        deadline=time.monotonic()+14
        while time.monotonic()<deadline:
            ids=job.ids()
            rows=inventory()
            need(isinstance(rows,list) and len(rows)<=2 and all(x['pid'] in job.ids() for x in rows),'unknown image')
            if who=='child':
                check('source')
                rows=[x for x in rows if x['pid']!=proc.pid]
            need(len(rows)<=1,'ambiguous root')
            if rows and rows[0]['visible'] and not rows[0]['minimized'] and rows[0]['title']==(source if who=='source' else blank):
                item=rows[0];pid=item['pid']
                if who=='source':
                    need(pid==proc.pid and job.ids()=={proc.pid},'unexpected primary')
                    h=int(proc._handle)
                else:
                    need(job.ids()=={pid,proc.pid} and pid!=proc.pid,'not private descendant')
                    extra=job.open(0x100400,False,pid)
                    need(extra,'missing child handle')
                    h=extra
                pin(who,item,pid,h);check(who)
                return
            time.sleep(.1)
        need(False,'root not bound')
    try:
        proc=subprocess.Popen([str(app),'--workspace',str(folder),str(doc)],cwd=app.parent,env=env,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        need(job.add(job.job,int(proc._handle)) and job.ids()=={proc.pid},'job assignment failed')
        qualify('source')
        for i in range(5):
            before=snapshot('source','initial'+str(i))
            if before[1]['clean'] and before[1]['body']:break
            time.sleep(.2)
        need(before[1]['clean'] and before[1]['body'] and not before[1]['cards'] and selector(before,('button','Close')),'unexpected initial state')
        deliver(before,('button',spot))
        panel=snapshot('source','open')
        need(panel[1]['query'],'unexpected panel')
        deliver(panel,('button',cmd))
        scoped=snapshot('source','commands')
        def query_ready(frame):
            return frame[1]['query'] and len([n for n in frame[0] if n['role']=='button' and n.get('name')==cmd and vis(n) and 'selected' in n.get('states',[])])==1
        need(query_ready(scoped),'no command scope')
        if not selector(scoped,('option',create)):
            deliver(scoped,('textfield',spot))
            time.sleep(.21)
            scoped=snapshot('source','choice')
        need(query_ready(scoped) and job.ids()=={proc.pid} and len(inventory())==1 and selector(scoped,('button','Close')),'unbound child preflight')
        deliver(scoped,('option',create))
        rec['launchAction']=rec['actions'][-1]
        for i in range(4):
            opened=snapshot('source','shown'+str(i))
            if opened[1]['success']:break
            time.sleep(.12)
        rec['visible']=opened[1]['success']
        if rec['visible']:capture('shown')
        qualify('child')
        child=snapshot('child','blank')
        need(selector(child,('button','Close')) and not child[1]['query'],'child close or state unsupported')
        rec['pairBound']=True
        close('child')
        need(job.ids()=={proc.pid} and len(inventory())==1,'primary no longer alone')
        first=time.monotonic()
        for i in range(9):
            final=snapshot('source','expiry'+str(i))
            if not final[1]['cards'] and time.monotonic()-rec['launchAction']['end']>=3.6:break
            if time.monotonic()-first>7:break
            time.sleep(.55)
        rec['expired']=rec['visible'] and not final[1]['cards'] and final[1]['body'] and final[1]['clean']
        capture('final')
        rec['stage']='readback'
    except Exception as exc:
        rec['firstFault']=dict(stage=rec['stage'],kind=type(exc).__name__,error=getattr(exc,'report',None))
        raise
    finally:
        try:
            for who in ('child','source'):
                if who not in pins or who in rec['exits'] or any(a['who']==who and a['key']==('button','Close') for a in rec['actions']):continue
                if who=='source' and job.ids()!={proc.pid}:continue
                try:close(who)
                except Exception as e:rec.setdefault('cleanupFault',{})[who]=type(e).__name__
            rec['beforeJobClose']=len(job.ids())
        finally:
            job.close(job.job)
            if extra:job.close(extra)
            if proc is not None:
                try:proc.wait(5)
                except subprocess.TimeoutExpired:
                    proc.terminate();proc.wait(5)
                rec['primaryExit']=proc.returncode
            rec['final']=disk()
            rec['empty']=inventory()==[]
    need(rec['primaryExit']==0 and rec['empty'] and rec['exits']=={'child':0,'source':0} and rec['beforeJobClose']==0 and rec['original']==rec['final'],'cleanup failure')
    need(rec['visible'] and rec['expired'],'success lifecycle not observed')
    rec['stage']='success-expired'
