"""One trusted Rich selection, one semantic bold, one existing-path save. No alternative input."""
import ctypes as C
from ctypes import wintypes as W
import hashlib, json, os, re, runpy, subprocess, time
from pathlib import Path
from types import SimpleNamespace

HERE=Path(__file__).parent
def load(name):
    return SimpleNamespace(**runpy.run_path(str(HERE/name)))

def run(rec,private,app,env,desk,session,ad,inventory,require):
    seed=load("qa-v061-recovery-seed.py")
    clock=load("qa_v061_source_fixture.py")
    m=load("qa_v061_87_model.py")
    def sha(b): return hashlib.sha256(b).hexdigest()
    def code(name):
        return sha((HERE/name).read_bytes().replace(b"\r\n",b"\n"))
    require(code("qa-v061-recovery-seed.py")=="bc4f35a56bc66fd4b2b8f010f9c0a700045ad3fab1bda4a07924504ed5bcc653" and
            code("qa_v061_source_fixture.py")=="31e6d2d5237b0fab783ae3425cd1ca4ede195b9eeed7d069f3818c532e83cc51","fixture changed")
    require(code("qa_v061_87_model.py")=="d222f16f2ba8245fa29e94e0ef12acfda7a153c077254126a4b735de18ce41cf","changed model")
    rec["stage"]="seed"
    arm="single-rich"
    base=private/("edit-"+rec["case"])
    seed.seed(base,arm)
    plan=json.loads((base/"seed.json").read_bytes())
    env.update(plan["env"])
    env["XDG_CONFIG_HOME"]=env["LOCALAPPDATA"]
    fixtures=base/"fixtures"
    record=Path(env["LOCALAPPDATA"])/"texzi"/"recovery"/"900000010.json"
    recovery=m.with_selection(json.loads(record.read_bytes()),arm,fixtures)
    record.write_bytes(seed.json_bytes(recovery))
    os.utime(record,(seed.RECORD_EPOCH+120,)*2)
    with (fixtures/m.NEIGHBOR).open("xb") as out:out.write(m.GUARD)
    names=[m.A,m.NEIGHBOR,*m.ARMS[arm]]
    require(plan["expectedMainTabFiles"]==[m.A,*m.ARMS[arm]] and not plan["restoreAllArgs"],"seed order")
    settings=record.parent.parent/"settings.json"
    require(json.loads(settings.read_bytes())["user"]["files.autoSave"]=="off","autosave")
    normalized=json.loads(record.read_bytes())
    for t,n in zip(normalized["tabs"],plan["expectedMainTabFiles"],strict=True): t["path"]=n
    rec["normalizedSeedSHA"]=sha(seed.json_bytes(normalized))
    rec.update(recoverySHA=sha(record.read_bytes()),selection=recovery["tabs"][0]["view"]["selection"],
               modelSHA=code("qa_v061_87_model.py"),settingsSHA=sha(settings.read_bytes()),files=names)
    kernel=C.WinDLL("kernel32",use_last_error=True)
    user=C.WinDLL("user32")
    user.GetClientRect.argtypes=(W.HWND,C.POINTER(W.RECT))
    user.GetDpiForWindow.argtypes=(W.HWND,)
    def point():
        x=C.c_int64()
        require(kernel.QueryPerformanceCounter(C.byref(x)),"QPC")
        return x.value
    ident={}
    def sample(name):
        path=fixtures/name
        clock.plain(fixtures)
        require(name in names and path.parent==fixtures,"file scope")
        lo=point()
        try:
            with path.open('rb') as f:
                st=os.fstat(f.fileno())
                require(st.st_ino and st.st_nlink==1 and not st.st_file_attributes&0x400 and st.st_size<=2097152,"invalid file identity")
                raw=f.read(st.st_size)
                require(len(raw)==st.st_size and not f.read(1),"partial file")
        except (FileNotFoundError,PermissionError):
            return None,None,[lo,point()]
        hi=point()
        return raw,[st.st_dev,st.st_ino],[lo,hi]
    def disk(tag,saved=False):
        require({p.name for p in fixtures.iterdir()}==set(names),"file set changed")
        samples={};keys={}
        for name in names:
            raw,key,_=sample(name)
            require(raw is not None,"file not readable")
            samples[name]=raw;keys[name]=key
            old=ident.setdefault(name,key)
            require(old==key or (name==m.A and saved and old[0]==key[0]),"identity changed")
        require(len(set(tuple(k) for k in keys.values()))==len(keys),"aliased file")
        rec.setdefault("disk",{})[tag]={"ids":keys,"digests":m.files(arm,samples,saved)}
        return keys[m.A]
    disk("original")
    if rec["case"]=={"public-first":"r027-rich","r27-first":"v060-rich"}[rec["order"]]:
        other=json.loads((private.parent/"evidence"/(("v060-rich" if rec["case"]=="r027-rich" else "r027-rich")+".json")).read_bytes())
        require(all(rec[k]==other[k] for k in ("settingsSHA","normalizedSeedSHA","files","selection")) and {n:list(v) for n,v in rec['disk']['original']['digests'].items()}==other['disk']['original']['digests'],"mismatched datasets")
    require(not inventory() and desk.check()==session,"unexpected initial app")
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
        title=m.A+" — texzi"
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
            require(r["visible"] and not r["minimized"] and r["title"] in (title,"● "+title),"unrecognized title or visibility")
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
                        rec["visibleMs"]=m.window_ms(birth,q["qpc"],hz,negative=negative)
                    if r["title"]==title:break
            time.sleep(.09)
        else:require(False,"active window not visible")
        client=W.RECT()
        require(user.GetClientRect(int(wid[2:]),C.byref(client)),"client unknown")
        rec["client"]=[client.right,client.bottom,user.GetDpiForWindow(int(wid[2:]))]
        rec["identity"]=dict(pid=proc.pid,creationFiletime=born,window=wid,session=session,instance=generation)
        require(rec["client"]==[960,640,96],"different geometry")
        def frame(phase):
            rec["stage"]="read-"+phase
            for i in range(5):
                check()
                lo=point()
                data=ad("snapshot","--window-id",wid,"--include-bounds","--max-depth","48")
                hi=point()
                row=check()
                tree=data["tree"]
                require(data["complete"] and data["window"]["id"]==wid and data["app"].casefold()==app.name.casefold()
                        and tree["name"]==row["title"],"snapshot scope")
                ns=[n for n in m.walk(tree) if m.visible(n)]
                require(not any(n["role"] in ("dialog","alert") for n in ns),"modal present")
                info={"phase":phase,"qpc":[lo,hi],"snapshot":data["snapshot_id"],"dirty":row["title"]!=title,
                      "focusedFields":sum(n["role"]=="textfield" and "focused" in n.get("states",[]) for n in ns),
                      "status":[n["name"] for n in ns if re.fullmatch(r"转到行与列，当前第 \d+ 行第 \d+ 列，(已选中 \d+ 个字符，)?快捷键 Ctrl\+G|转到行/列（当前：行 \d+，列 \d+(，已选中 \d+ 个字符)?）",n.get("name") or "")],
                      "hasBody":any(' '.join((n.get('name') or '').split())=='Start87 RECOVERY87ACTIVE' for n in ns),
                      "boldStates":[n.get('states',[]) for n in ns if n.get("name")=="粗体"],
                      "mode":[n.get('states',[]) for n in ns if n.get("name")=="富文本模式"],
                      "menu":[[n.get("name"),n.get("role"),n.get("states",[])] for n in ns if n.get("name") in ("文件","菜单","保存")]}
                info["document"]={}
                try:
                    m.document87(m.surface(tree,'rich-editor-document-scroll'),info['document'])
                    info['hasBody']=True
                except ValueError as reason:
                    info['document']['stop']=str(reason)
                    info['hasBody']=False
                rec["reads"].append(info)
                try:
                    got=m.reading(data,app.name,wid,phase,rec["version"])
                except ValueError as e:
                    info["guard"]=str(e)
                    time.sleep(.15)
                    continue
                info["accepted"]=got
                info["observedMs"]=m.window_ms(birth,[lo,hi],hz)
                return got["ref"]
            require(False,"predicate not observed: "+phase)
        def send(label,ref,action="click"):
            rec["stage"]="invoke-"+label
            require(ref and ref not in [item["ref"] for item in rec["actions"]],"stale reference")
            check()
            item={"label":label,"ref":ref,"action":action,"attempts":1}
            rec["actions"].append(item)
            lo=point()
            try:
                result=ad(action,ref)
                item["disposition"]=result.get("disposition")
            except Exception as err:
                item["error"]=type(err).__name__
                raise
            finally:item["qpc"]=[lo,point()]
            check()
        try:
            bold=frame("before")
        except Exception:
            if rec.get("reads") and not rec["actions"] and check()["title"]==title and disk("stable")==ident[m.A]:
                clean=True
            raise
        disk("qualified")
        send("bold",bold)
        menu=frame("edited")
        disk("edited")
        send("menu",menu)
        send("file",frame("file"),"expand")
        save=frame("save")
        disk("beforeSave")
        send("save",save)
        rec["stage"]="read-disk"
        rec["polls"]=[]
        deadline=time.monotonic()+5
        while time.monotonic()<deadline:
            raw,key,qpc=sample(m.A)
            kind={None:"unavailable",m.SEED:"old",m.GOLD:"gold"}.get(raw,"unexpected")
            rec["polls"].append({"qpc":qpc,"kind":kind,"key":key})
            require(kind!="unexpected","unexpected saved bytes")
            if kind=="gold":
                saved_id=key
                break
            time.sleep(.05)
        require(saved_id and disk("afterSave",True)==saved_id,"unstable save")
        try:
            frame("saved")
            rec["postSaveFocus"]=True
        except Exception:
            recent=[x for x in rec["reads"] if x["phase"]=="saved"]
            if len(recent)!=5 or any(x.get("guard")!="editor focus" or x["dirty"] or x["focusedFields"] or not x["hasBody"] for x in recent):raise
            rec["postSaveFocus"]=False
        require(check()["title"]==title and disk("stable",True)==saved_id,"different stable bytes")
        clean=True
        rec["stage"]="saved-confirmed" if rec["postSaveFocus"] else "saved-no-editor-focus"
    finally:
        if clean and proc.poll() is None:
            try:
                require(check()["title"]==title,"unexpected exit title")
                ad("close-app",app.name)
                proc.wait(12)
            except Exception as ex:rec["closeError"]=type(ex).__name__
        if proc.poll() is None:
            proc.terminate();proc.wait(8)
        rec["processExited"]=proc.poll() is not None
        rec["returnCode"]=proc.returncode
        rec["naturalExit"]=proc.returncode==0 and clean and "closeError" not in rec
        rec["emptyAfterExit"]=inventory()==[]
        final_id=disk("exit",saved_id is not None)
        if saved_id:require(saved_id==final_id,"final save identity drift")
    require(rec["processExited"] and rec["naturalExit"] and rec["emptyAfterExit"],"unclean exit")
