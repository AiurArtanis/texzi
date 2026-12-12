"""Two private roots on one owned window, no edits."""
import ctypes as C
from ctypes import wintypes as W
import hashlib, json, os, re, runpy, subprocess, time
from pathlib import Path
from types import SimpleNamespace

HERE=Path(__file__).parent
def load(name):
    return SimpleNamespace(**runpy.run_path(str(HERE/name)))

def run(rec,private,app,env,desk,session,ad,inventory,require,walk,visible,autoid,file_id):

    clock=load("qa_v061_source_fixture.py")
    require(rec['case']=='two-roots' and rec['officialArtifact']==16626105937,'not the pinned package')
    rec['stage']='seed'
    project=private/'QA94-pair';project.mkdir()
    clock.plain(project)
    roots={n:project/('scan-'+n) for n in ('A','B')}
    for label,path in roots.items():
        path.mkdir();clock.plain(path)
        for i in range(2000):
            with (path/f'qa{label}-{i:04d}.md').open('xb') as f:f.write(b'q\n')
    target='QA94-active.md'
    doc=project/target; guard=project/'neighbor.md'
    doc.write_bytes(b'# QA94 active\n');guard.write_bytes(b'# QA Neighbor\n')
    def normal(p):
        st=p.lstat()
        require(not st.st_file_attributes&0x400 and st.st_nlink==1 and p.is_file() and st.st_ino,'not regular')
        return [st.st_dev,st.st_ino]
    def original():
        return [dict(id=normal(f),**file_id(f)) for f in (doc,guard)]
    def catalog():
        require(set(project.iterdir())=={doc,guard,*roots.values()},'unexpected member')
        data={}
        for label,path in roots.items():
            clock.plain(path)
            entries={}
            for f in path.iterdir():
                entries[f.name]=normal(f)
                require(re.fullmatch('qa'+label+r'-[0-9]{4}\.md',f.name) and f.read_bytes()==b'q\n','scan file')
            require(set(entries)=={f'qa{label}-{i:04d}.md' for i in range(2000)},'changed tree')
            data[label]=dict(count=len(entries),rootId=path.stat().st_ino,sha=hashlib.sha256(json.dumps(entries,sort_keys=True).encode()).hexdigest())
        return data
    rec['original']=original()
    rec['catalog']=catalog()
    for key in ('LOCALAPPDATA','XDG_CONFIG_HOME'):env[key]=env['APPDATA']
    config=Path(env['APPDATA'])/'texzi';recovery=config/'recovery';recovery.mkdir(parents=True)
    clock.plain(recovery)
    history=config/'workspaces.json'
    history.write_bytes(json.dumps([chr(92)*2+'?'+chr(92)+str(roots[k]) for k in ('A','B')]).encode())
    seed={"version":1,"folder":clock.wide(roots['A']),"sidebar":False,"sidebar_width":228,
          "placement":{"mode":"normal","bounds":{"origin":{"x":32,"y":32},"size":{"width":960,"height":640}}},
          "active":21,"tabs":[{"id":21,"path":clock.wide(doc),"blank":None,"draft":None,
          "view":{"rich":True,"wrap":None,"tabs":None,"selection":[[[0,0]],0],"scroll":None}}],"split":None}
    (recovery/'95711.json').write_bytes(json.dumps(seed).encode())
    (config/'settings.json').write_bytes(json.dumps({'version':1,'user':{'files.autoSave':'off','updates.checkOnStartup':False,'editor.lineNumbers':True,'workbench.layout':'modern','appearance.theme':'light'},'folders':{}}).encode())
    rec['historySeed']=file_id(history)
    require(not inventory() and desk.check()==session,'window precondition')
    kernel=C.WinDLL("kernel32",use_last_error=True)
    user=C.WinDLL("user32")
    user.GetClientRect.argtypes=(W.HWND,C.POINTER(W.RECT))
    user.GetDpiForWindow.argtypes=(W.HWND,)
    def point():
        x=C.c_int64()
        require(kernel.QueryPerformanceCounter(C.byref(x)),"QPC")
        return x.value
    rec["stage"]="launch"
    rec["clock"]=[clock.clock_sample()]
    hz=rec["clock"][0]["frequency"]
    start=point()
    proc=subprocess.Popen([str(app)],cwd=app.parent,env=env,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    wid=None
    clean=False
    saved_id=None
    try:
        rec["launch"]=[start,point()]
        rec["returnCode"]=None
        born=desk.generation(proc)
        rec["clock"].append(clock.clock_sample())
        rec["process"]={"pid":proc.pid,"creationFiletime":born}
        generation=f"windows-proc-v1:{born//10000000}:{born%10000000}"
        rec["stage"]="clock-bridge"
        rec["timeBase"]="creation"
        try:
            birth=clock.created_qpc(rec,hz)
        except ValueError as exc:
            # Time conversion is not a process identity. Never publish a failed
            # calibration as a creation timestamp. Retain the launch call bounds.
            if str(exc)!="FILETIME/QPC bridge discontinuity or process outside launch":raise
            before,after=rec["clock"]
            limits=[]
            for anchor in (before,after):
                delta=(born-anchor["filetime"])*hz
                l,h=anchor["qpc"]
                limits.append([l+delta//10000000-1,h-(-delta//10000000)+1])
            require(all(rec["launch"][0]<=l<=h<=rec["launch"][1] for l,h in limits) and
                    max(l for l,h in limits)>min(h for l,h in limits) and
                    hz==before["frequency"]==after["frequency"] and desk.generation(proc)==born and
                    proc.poll() is None and desk.check()==desk.session_id(proc.pid)==session,"unqualified launch")
            rec["timeBase"]="launch-call-only"
            rec["failedBridges"]=limits
            birth=rec["launch"]
        rec.update(birth=birth,windows=[],reads=[],actions=[])
        titles={key:target+" — "+path.name+" — texzi" for key,path in roots.items()}
        title=titles['A']; valid={title}
        def bind(r):
            require(r["pid"]==proc.pid and r["process_instance"]==generation and re.fullmatch(r"w-[1-9]\d*",r["id"]),"window owner changed")
            require(wid is None or wid==r["id"],"different HWND")
            pid=W.DWORD()
            tid=desk.owner(int(r["id"][2:]),C.byref(pid))
            require(tid and pid.value==proc.pid and desk.object_name(desk.desktop(tid)).lower()=="default" and
                    desk.check()==desk.session_id(proc.pid)==session and desk.generation(proc)==born,"native owner changed")
        def check():
            rows=inventory()
            require(len(rows)==1,"unexpected inventory")
            r=rows[0];bind(r)
            require(r["visible"] and not r["minimized"] and r["title"] in valid,"unrecognized title or visibility")
            return r
        rec["stage"]="visible"
        limit=time.monotonic()+25
        while time.monotonic()<limit:
            lo=point();rr=inventory();hi=point()
            require(len(rr)<=1,"unexpected window")
            q={"qpc":[lo,hi],"positive":False}
            rec["windows"].append(q)
            if rr:
                r=rr[0];bind(r)
                if r["visible"] and not r["minimized"] and clock.sized(r.get("bounds")):
                    wid=r["id"]
                    q.update(positive=True,wid=wid,bounds=r["bounds"])
                    if "visibleMs" not in rec:
                        negative=rec["windows"][-2]["qpc"] if len(rec["windows"])>1 else None
                        rec["visibleMs"]=[round(1000*((negative[0] if negative else start)-start)/hz,4),round(1000*(hi-start)/hz,4)]
                    if r["title"]==title:break
            time.sleep(.09)
        else:require(False,"active window not visible")
        client=W.RECT()
        require(user.GetClientRect(int(wid[2:]),C.byref(client)),"client unknown")
        rec["client"]=[client.right,client.bottom,user.GetDpiForWindow(int(wid[2:]))]
        rec["identity"]=dict(pid=proc.pid,creationFiletime=born,window=wid,session=session,instance=generation)
        require(rec['client']==[958,638,96],'wrong client')
        proof=private.parent/'evidence'
        spot='命令面板（Spotlight）';scope='搜索范围：文件';warn='警告：目录扫描已达上限'
        assigned=set()
        def read(tag):
            check();lo=point()
            reply=ad('snapshot','--window-id',wid,'--include-bounds','--max-depth','48')
            hi=point();row=check();tree=reply['tree'];sid=reply['snapshot_id']
            require(sid not in assigned and reply['complete'] is True and reply['window']['id']==wid and reply['app'].casefold()==app.name.casefold() and tree['role']=='window' and tree['name']==row['title'],'changed snapshot')
            assigned.add(sid);ns=list(walk(tree))
            require(not any(visible(n) and n['role'] in ('alert','dialog') and autoid(n)!='texzi.notifications.card' for n in ns),'unexpected modal')
            cards=[n for n in ns if autoid(n)=='texzi.notifications.card' and visible(n)]
            focus=[n for n in ns if n['role']!='window' and 'focused' in n.get('states',[])]
            vis=[n for n in ns if visible(n)]
            rec['reads'].append(dict(tag=tag,window=wid,sid=sid,title=row['title'],qpc=[lo,hi],
                  focus=[(n['role'],n.get('bounds')) for n in focus],count=len(ns),
                  cards=[dict(warning=n.get('name')==warn,bounds=n['bounds'],description=n.get('description')=='已达到目录扫描上限，部分结果未列出。') for n in cards],
                  matched={k:[n.get('name') for n in vis if n['role']=='option' and re.fullmatch('qa'+k+r'-[0-9]{4}\.md',n.get('name') or '')][:4] for k in roots},
                  resultCount=[n.get('name') for n in vis if re.fullmatch(r'\d+ 项结果',n.get('name') or '')],
                  footer=sum('部分结果未列出' in (n.get('name') or '') for n in vis),hasCount=any('×2' in (n.get('name') or '') for n in vis)))
            return ns
        def archive(ns,name):
            b=json.dumps(ns[0],ensure_ascii=False)
            b=b.replace(json.dumps(str(project),ensure_ascii=False)[1:-1],'<QA94>').replace(project.as_posix(),'<QA94>')
            (proof/(name+'-tree.json')).write_bytes(b.encode())
        def photo(name):
            check()
            p=private/(name+'.png')
            require(not p.exists(),'duplicate shot')
            res=ad('screenshot','--app',app.name,'--window-id',wid,str(p));check()
            require(res.get('format')=='png' and p.read_bytes().startswith(b'\x89PNG'),'shot')
            (proof/p.name).write_bytes(p.read_bytes())
        def find(ns,label,roles):
            return [n for n in ns if n.get('name')==label and n['role'] in roles]
        def click(ns,label,roles,step):
            rec['stage']=step
            hits=find(ns,label,roles)
            require(len(hits)==1,'ambiguous action')
            n=hits[0];ref=n.get('ref_id') or ''
            require(visible(n) and 'Click' in n.get('available_actions',[]) and not n.get('identity_unproven') and
                    ref.startswith('@'+rec['reads'][-1]['sid']+':e') and sum(t.get('ref_id')==ref for t in ns)==1 and all(z['ref']!=ref for z in rec['actions']),'not actionable')
            require(original()==rec['original'] and check()['title']==ns[0]['name'],'lost binding')
            a=dict(step=step,ref=ref,role=n['role'],attempts=1,qpc=[point()])
            rec['actions'].append(a)
            try:result=ad('click',ref)
            except Exception as exc:
                a['refusal']=getattr(exc,'report',type(exc).__name__); raise
            a.update(disposition=result.get('disposition'));a['qpc'].append(point());check()
        def body(ns):
            f=[n for n in ns if n['role']!='window' and 'focused' in n.get('states',[])]
            b=[n for n in ns if autoid(n)=='rich-editor-document-scroll' and visible(n)]
            active=find(ns,target+'（已保存）',['button'])
            if not (len(b)==len(f)==len(active)==1 and 'selected' in active[0].get('states',[]) and visible(f[0]) and f[0]['role']=='textfield'):return False
            box=b[0]['bounds'];field=f[0]['bounds']
            return (all(box[x]<=field[x] and field[x]+field[y]<=box[x]+box[y] for x,y in [('x','width'),('y','height')])
              and len(find(ns,'转到行与列，当前第 1 行第 3 列，快捷键 Ctrl+G',['button']))==1
              and len(find(ns,str(doc)+' · 已保存',['group']))==1
              and len(find(list(walk(b[0])),'QA94 active 富文第 1 行，源码第 1 行',['button']))==1)
        def warnings(ns):
            return [n for n in ns if n.get('name')==warn and autoid(n)=='texzi.notifications.card' and visible(n)]
        def scan(ns,k):
            require(ns[0]['name']==titles[k] and roots[k].stat().st_ino==rec['catalog'][k]['rootId'],'wrong workspace')
            click(ns,spot,['button'],'open-'+k)
            for i in range(5):
                ns=read(k+'-open'+str(i)); buttons=find(ns,scope,['button'])
                if len(buttons)==1:break
                time.sleep(.1)
            require(len(buttons)==1 and len([n for n in find(ns,spot,['textfield']) if 'focused' in n.get('states',[])])==1,'missing panel')
            if 'selected' not in buttons[0].get('states',[]):click(ns,scope,['button'],'files-'+k)
            rec['stage']='settled-'+k
            for i in range(8):
                ns=read(k+'-files'+str(i));info=rec['reads'][-1];buttons=find(ns,scope,['button'])
                good=(len(buttons)==1 and 'selected' in buttons[0].get('states',[]) and info['resultCount']==['2000 项结果'] and info['footer']==1
                      and info['matched'][k] and not info['matched']['A' if k=='B' else 'B'] and not info['cards'])
                if good:break
                time.sleep(.16)
            archive(ns,'results-'+k)
            require(good and ns[0]['name']==titles[k],'not settled')
            click(ns,target,['option','listitem'],'return-'+k)
            rec['stage']='read-return-'+k
            for i in range(6):
                ns=read(k+'-after'+str(i))
                if not find(ns,scope,['button']) and warnings(ns) and body(ns):break
                time.sleep(.12)
            archive(ns,'returned-'+k);photo('returned-'+k)
            rec.setdefault('results',{})[k]=dict(visible=len(warnings(ns)),body=body(ns),title=ns[0]['name']==titles[k])
            return ns
        rec['stage']='initial'
        for i in range(6):
            ns=read('initial'+str(i))
            if body(ns):break
            time.sleep(.15)
        archive(ns,'initial')
        require(body(ns) and not rec['reads'][-1]['cards'],'not ready')
        ns=scan(ns,'A')
        require(body(ns) and len(warnings(ns))==1 and not rec['reads'][-1]['hasCount'],'A not confirmed')
        click(ns,'工作区菜单',['menubutton'],'workspace')
        ns=read('choices');archive(ns,'choices')
        require(len(warnings(ns))==1 and original()==rec['original'],'A missing before switch')
        valid.add(titles['B'])
        click(ns,str(roots['B']),['menuitem','menuitemradio','radiomenuitem'],'choose-B')
        for i in range(6):
            ns=read('B-active'+str(i))
            if ns[0]['name']==titles['B'] and not find(ns,str(roots['B']),['menuitem']):break
            time.sleep(.1)
        archive(ns,'B-active')
        require(ns[0]['name']==titles['B'] and len(warnings(ns))==1 and len(find(ns,target+'（已保存）',['button']))==1,'lost A or no B')
        valid={titles['B']}
        ns=scan(ns,'B')
        time.sleep(.22)
        ns=read('B-final');archive(ns,'final');photo('final')
        rec['final']=dict(visible=len(warnings(ns)),body=body(ns),hasCount=rec['reads'][-1]['hasCount'])
        require(body(ns) and len(warnings(ns))==2 and not rec['final']['hasCount'],'two distinct warnings not confirmed')
        rec['stage']='paired'
    finally:
        if proc.poll() is None and wid:
            try:
                check();ad('close-app',app.name);proc.wait(12)
                rec['closeReturned']=True
            except Exception as ex:rec['closeError']=type(ex).__name__
        if proc.poll() is None:rec['terminated']=True;proc.terminate();proc.wait(8)
        rec.update(returnCode=proc.returncode,processExited=proc.poll() is not None,naturalExit=proc.returncode==0 and rec.get('closeReturned') is True,emptyAfterExit=inventory()==[],originalAfter=original(),catalogAfter=catalog())
        if history.is_file() and not history.lstat().st_file_attributes&0x400:
            seq=json.loads(history.read_bytes())
            rec['historyAfter']=[next((k for k,p in roots.items() if item==str(p) or item==chr(92)*2+'?'+chr(92)+str(p)),None) for item in seq]
    require(rec['originalAfter']==rec['original'] and rec['catalogAfter']==rec['catalog'] and rec['emptyAfterExit'] and rec['naturalExit'],'exit drift')
