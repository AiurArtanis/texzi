"""One fresh workbench, one new tab, one semantic insertion, one private Save As."""
import ctypes as C
from ctypes import wintypes as W
import hashlib, json, os, re, runpy, subprocess, time
from pathlib import Path
from types import SimpleNamespace

HERE=Path(__file__).parent
def load(name):
    return SimpleNamespace(**runpy.run_path(str(HERE/name)))

def run(rec,private,app,env,desk,session,ad,inventory,require,walk,visible,autoid,file_id):
    old=rec["case"]=="empty-public"
    require(rec['version']==('public' if old else 'r32') and rec['officialArtifact']==(None if old else 16626105937),'wrong version')
    import hashlib
    clock=load("qa_v061_source_fixture.py")
    m=load("qa_v061_87_model.py")
    def code(name):return hashlib.sha256((HERE/name).read_bytes().replace(b"\r\n",b"\n")).hexdigest()
    require(code("qa_v061_87_model.py")=="12e9cf76eaf3437790f8d3eda2ce4c23df0ae068106ce3f1b3f8320c7432d4a2" and code("qa_v061_source_fixture.py")=="31e6d2d5237b0fab783ae3425cd1ca4ede195b9eeed7d069f3818c532e83cc51","unknown code")
    rec["stage"]="profile"
    profile=Path(env["USERPROFILE"])
    clock.plain(profile)
    require(profile==private/"userprofile"/rec['case'] and not any(profile.iterdir()),"private profile")
    dirs={}
    for name in ("Desktop","Documents","Downloads","Pictures","Music","Videos"):
        child=profile/name
        child.mkdir()
        clock.plain(child)
        dirs[name]=child.stat().st_ino
        require(dirs[name] and not any(child.iterdir()),"not empty")
    require(len(set(dirs.values()))==6,"directory aliases")
    rec["directEmpty"]=list(dirs)
    project=private/("synthetic-"+rec["case"])
    project.mkdir()
    folder=project/"QA71-folder";folder.mkdir()
    clock.plain(folder)
    dest=folder/"QA115-saved.txt";guard=folder/"neighbor.md";doc=project/"other.md"
    doc.write_bytes(b"private QA87 unmounted\n");guard.write_bytes(b"# QA Neighbor\n")
    rec['originalFiles']=[file_id(doc),file_id(guard)]
    def keys():
        out=[]
        for f in (doc,guard):
            clock.plain(f)
            st=f.stat()
            require(f.is_file() and st.st_nlink==1 and st.st_ino,"aliased peer")
            out.append([st.st_dev,st.st_ino])
        return out
    rec['keys']=keys()
    def baseline():return keys()==rec['keys'] and [file_id(doc),file_id(guard)]==rec['originalFiles']
    config=Path(env["LOCALAPPDATA"])/'texzi'
    for key in ('LOCALAPPDATA','APPDATA','XDG_CONFIG_HOME'):
        f=Path(env[key]);clock.plain(f);require(not any(f.iterdir()),'not fresh')
    config.mkdir()
    settings=config/"settings.json"
    settings.write_bytes(json.dumps({"version":1,"user":{"files.autoSave":"off","updates.checkOnStartup":False,"editor.lineNumbers":True,"workbench.layout":"modern"},"folders":{}}).encode())
    rec['settings']=file_id(settings)
    rec['noRecovery']=list(config.iterdir())==[settings]
    require(rec['noRecovery'] and not inventory() and desk.check()==session,"not a fresh workbench")
    rec['launchArguments']=[]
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
        title="未命名-1 — texzi"
        valid={title,"未命名-2 — texzi","● 未命名-2 — texzi","QA115-saved.txt — texzi"}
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
        def native(key):
            pid=W.DWORD()
            tid=desk.owner(int(key[2:]),C.byref(pid))
            require(desk.generation(proc)==born and desk.check()==session and tid and pid.value==proc.pid and
                    desk.object_name(desk.desktop(tid)).lower()=="default" and desk.session_id(proc.pid)==session,"native generation changed")
            return tid
        seen=set()
        def snap(label):
            check();lo=point()
            reply=ad("snapshot","--window-id",wid,"--include-bounds","--max-depth","48")
            hi=point();row=check();tree=reply["tree"];sid=reply["snapshot_id"]
            require(sid and sid not in seen and reply['complete'] is True and reply['window']['id']==wid and reply['app'].casefold()==app.name.casefold() and
                    tree['role']=='window' and tree['name']==row['title'],'stale or different snapshot')
            seen.add(sid)
            ns=list(walk(tree))
            require(all(n['ref_id'].startswith('@'+sid+':e') for n in ns if n.get('ref_id')),'stale tree')
            rec["reads"].append(dict(stage=label,qpc=[lo,hi],snapshot=sid,title=row['title'],complete=True,
             fields=sum(n['role']=='textfield' and visible(n) for n in ns),focus=[n['role'] for n in ns if 'focused' in n.get('states',[])],
             newButtons=sum(n.get('name')=='新建标签' and n['role']=='button' and visible(n) for n in ns)))
            return ns
        def invoke(ns,name,roles,action='click'):
            found=[n for n in ns if n['role'] in roles and n.get('name')==name]
            require(len(found)==1 and visible(found[0]) and not found[0].get('identity_unproven') and action.title() in found[0]['available_actions'],'menu unavailable')
            ref=found[0]['ref_id']
            require(ref and sum(n.get('ref_id')==ref for n in ns)==1 and not any(a['ref']==ref for a in rec['actions']),'menu ref')
            check()
            step=dict(ref=ref,stage=rec['stage'],action=action,attempts=1,qpc=[point()])
            rec['actions'].append(step)
            out=ad(action,ref)
            step.update(returned=True,disposition=out.get('disposition'));step["qpc"].append(point())
            check()
        m.observe(rec,snap,invoke,visible,ad,check,require,private.parent,private,app,wid,autoid,walk,project,folder,doc,guard,file_id,proc,generation,inventory,native,lambda key:desk.owner_window(key,4),title,point,baseline)
        clean=True
    finally:
        if proc.poll() is None and wid and (clean or not any(z['stage']=='one-source-insertion' for z in rec.get('actions',[]))):
            try:
                changed=check()['title']
                require(changed in ({'QA115-saved.txt — texzi'} if clean else {title,'未命名-2 — texzi'}),'unsafe close')
                ad('close-app',app.name)
                proc.wait(12)
                rec['closeReturned']=True
            except Exception as ex:rec['closeError']=type(ex).__name__
        if proc.poll() is None:
            rec['terminated']=True
            proc.terminate();proc.wait(8)
        rec.update(returnCode=proc.returncode,processExited=proc.poll() is not None,naturalExit=proc.returncode==0 and rec.get('closeReturned') is True,emptyAfterExit=inventory()==[],neighborsUnchanged=baseline())
        if dest.exists():
            clock.plain(dest)
            require(dest.is_file() and dest.stat().st_nlink==1,'output alias')
            rec['exitDisk']=file_id(dest)
    require(rec['naturalExit'] and rec['emptyAfterExit'] and rec['neighborsUnchanged'] and rec['exitDisk']==file_id(dest) and dest.read_bytes()==b'~' and set(folder.iterdir())=={dest,guard},'exit drift')
