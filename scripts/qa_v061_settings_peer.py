"""Observe one user-scoped line-number toggle across two owned R18 processes."""
import ctypes
from ctypes import wintypes
import hashlib
import json
import re
import shutil
import subprocess
import time
from pathlib import Path


def run(rec, root, private, env, app, session, desk, ad, require, walk, visible, autoid):
    case=private/"peer-documents"
    case.mkdir()
    settings=Path(env["LOCALAPPDATA"])/"texzi"/"settings.json"
    require(not settings.exists(),"settings already present")
    bg=ctypes.WinDLL("user32").GetForegroundWindow
    bg.restype=wintypes.HWND
    procs={}
    rec.update(steps=[],frames={},timingUnit="monotonic_ns")
    body={}
    def digest(data):
        return hashlib.sha256(data).hexdigest()
    def inventory(p):
        data=ad("list-windows","--app",p["exe"].name)
        return data["windows"] if isinstance(data,dict) else data
    def check(p,initial=False):
        rr=inventory(p)
        if initial and not rr:
            return None
        require(len(rr)==1,"ambiguous own window")
        r=rr[0]
        require(r["pid"]==p["proc"].pid and r["process_instance"]==p["instance"] and desk.generation(p["proc"])==p["born"] and desk.session_id(p["proc"].pid)==session,"generation mismatch")
        if not r["visible"] or r["minimized"] or not r.get("bounds",{}).get("width"):
            if initial:return None
            require(False,"owned window not visible")
        wid=r["id"]
        require(re.fullmatch(r"w-\d+",wid) and (initial or wid==p["wid"]),"window binding")
        pid=wintypes.DWORD()
        tid=desk.owner(int(wid[2:]),ctypes.byref(pid))
        require(tid and pid.value==p["proc"].pid and desk.object_name(desk.desktop(tid)).lower()=="default" and desk.check()==session,"native owner mismatch")
        if p["doc"].name not in r["title"] and not (p["tag"]=="A" and r["title"]=="设置 — "+p["folder"].name+" — texzi"):
            if initial:return None
            require(False,"unexpected owned title")
        return r
    def shot(p,label):
        check(p);name="peer-"+label+"-owned-window.png"
        dst=case/name
        require(not dst.exists(),"new screenshot required")
        info=ad("screenshot","--app",p["exe"].name,"--window-id",p["wid"],str(dst))
        check(p);raw=dst.read_bytes()
        require(raw[:8]==b"\x89PNG\r\n\x1a\n","invalid capture")
        (root/"evidence"/name).write_bytes(raw)
        return {"image":name,"sha256":digest(raw),"size":[info["width"],info["height"]]}
    def snap(p,label):
        check(p);lo=time.perf_counter_ns()
        data=ad("snapshot","--window-id",p["wid"],"--include-bounds","--max-depth","48")
        hi=time.perf_counter_ns();r=check(p)
        require(data["complete"] and data["window"]["id"]==p["wid"] and data["tree"]["name"]==r["title"] and data["app"].lower()==p["exe"].name.lower(),"incomplete or different window")
        nodes=[n for n in walk(data["tree"]) if visible(n)]
        def keep(n):
            s=n.get("name") or ""
            return s in ("切换到富文本","设置","搜索设置","显示行号","开启","关闭","设置标签","1 项匹配","editor.lineNumbers") or s.startswith(("来源 ·","转到行与列，当前第","QA51-","PeerB line")) or s.isdecimal()
        rec["frames"][label]={"qpcNs":[lo,hi],"bIsForeground":bool("B" in procs and procs["B"].get("wid") and bg()==int(procs["B"]["wid"][2:])),"nodes":[{k:n.get(k) for k in ("role","name","value","states","bounds","ref_id","available_actions")}|{"id":autoid(n)} for n in nodes if keep(n)]}
        return nodes
    def named(ns,name,role=None):
        return [n for n in ns if n.get("name")==name and (role is None or n.get("role")==role)]
    def act(p,n,cmd,*args):
        ref=n.get("ref_id") or ""
        require(re.fullmatch(r"@[a-zA-Z0-9]+:e\d+",ref) and ("Click" if cmd=="click" else "SetValue") in (n.get("available_actions") or []) and not n.get("identity_unproven"),"node not actionable")
        check(p)
        step={"target":n["name"],"cmd":cmd,"ref":ref,"startNs":time.perf_counter_ns()}
        rec["steps"].append(step)
        try:step["result"]=ad(cmd,ref,*args)
        except Exception as exc:
            if hasattr(exc,"report"):step["error"]=exc.report
            raise
        finally:step["endNs"]=time.perf_counter_ns()
        check(p)
    def only(ns,name,role):
        matches=named(ns,name,role)
        require(len(matches)==1,"not unique: "+name)
        return matches[0]
    def profile_snapshot():
        if not settings.exists():return {"exists":False,"user":{},"folders":{}}
        require(not (settings.stat().st_file_attributes & 0x400) and settings.resolve()==settings,"redirected settings")
        raw=settings.read_bytes()
        data=json.loads(raw)
        return {"exists":True,"sha256":digest(raw),"user":data.get("user",{}),"folders":data.get("folders",{})}
    try:
        for tag in ("B","A"):
            folder=case/("QA51-"+tag);folder.mkdir()
            doc=folder/("QA51-"+tag+".md")
            body[tag]=("".join(f"Peer{tag} line {i:02d} original.\n" for i in range(1,25))).encode()
            doc.write_bytes(body[tag])
            exe=app if tag=="A" else app.with_name(app.stem+"-peer.exe")
            if tag=="B":shutil.copyfile(app,exe)
            require(digest(exe.read_bytes())=="0d668ee200580aea8e977042d11e95b9de87a2af960043005ce60ca6f5010543","product hash")
            p={"exe":exe,"doc":doc,"folder":folder,"tag":tag}
            require(inventory(p)==[],"image inventory already occupied")
            proc=subprocess.Popen([str(exe),"--texzi-new-window","--workspace",str(folder),"--goto",str(doc)+":3:2"],cwd=exe.parent,env=env,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
            p["proc"]=proc;procs[tag]=p
            tick=desk.generation(proc);p.update(born=tick,instance=f"windows-proc-v1:{tick//10000000}:{tick%10000000}")
            end=time.monotonic()+22
            while time.monotonic()<end:
                r=check(p,True)
                if r:break
                time.sleep(.12)
            else:require(False,"startup title unavailable "+tag)
            p["wid"]=r["id"]
            rec.setdefault("generations",{})[tag]={"pid":proc.pid,"filetime":tick,"window":p["wid"],"initialBounds":r["bounds"],"initialFile":digest(body[tag])}
        b,a=procs["B"],procs["A"]
        require(a["proc"].pid!=b["proc"].pid and a["wid"]!=b["wid"],"not two distinct roots")
        require(bg()!=int(b["wid"][2:]),"B is foreground")
        anchor="转到行与列，当前第 3 行第 2 列，快捷键 Ctrl+G"
        initial=snap(b,"B-before")
        only(initial,anchor,"button");only(initial,"切换到富文本","button")
        rec["frames"]["B-before"].update(shot(b,"B-before"))
        ns=snap(a,"A-initial")
        act(a,only(ns,"设置","button"),"click")
        ns=snap(a,"A-settings")
        act(a,only(ns,"搜索设置","textfield"),"set-value","显示行号")
        for i in range(4):
            ns=snap(a,"A-filter-"+str(i))
            if named(ns,"1 项匹配"):break
            time.sleep(.18)
        only(ns,"1 项匹配","statictext")
        only(ns,"显示行号","statictext");only(ns,"来源 · 默认","statictext")
        on=only(ns,"开启","button")
        choices=[n for n in named(ns,"关闭","button") if abs(n["bounds"]["y"]-on["bounds"]["y"])<1 and n["bounds"]["height"]==on["bounds"]["height"]]
        require(len(choices)==1 and "selected" in (on.get("states") or []) and "selected" not in (choices[0].get("states") or []),"ambiguous line-number toggle")
        baseline=profile_snapshot();rec["configBefore"]=baseline
        require("editor.lineNumbers" not in baseline["user"] and not baseline["folders"] and bg()!=int(b["wid"][2:]),"initial preference or foreground differs")
        act(a,choices[0],"click")
        t0=time.perf_counter_ns();deadline=time.monotonic()+4
        while time.monotonic()<deadline:
            lo=time.perf_counter_ns();saved=profile_snapshot();hi=time.perf_counter_ns()
            if saved["user"].get("editor.lineNumbers") is False:break
            time.sleep(.07)
        else:require(False,"user setting not persisted")
        rec.update(configAfter=saved,firstObservedConfigNs=[lo,hi])
        require(not saved["folders"] and saved["user"]==baseline["user"]|{"editor.lineNumbers":False},"additional setting change")
        for i,delay in enumerate((0,.65,1.2)):
            time.sleep(delay)
            require(bg()!=int(b["wid"][2:]),"B foreground during observation")
            label="B-after-"+str(i)
            ns=snap(b,label)
            only(ns,anchor,"button");only(ns,"切换到富文本","button")
            rec["frames"][label].update(shot(b,label))
        rec["stage"]="setting-persisted-and-peer-sampled"
    finally:
        for tag,p in reversed(procs.items()):
            proc=p["proc"]
            if p.get("wid") and proc.poll() is None:
                try:
                    check(p);ad("close-app",p["exe"].name);proc.wait(8)
                except Exception as exc:rec.setdefault("closeErrors",{})[tag]=type(exc).__name__
            natural=proc.poll()==0
            if proc.poll() is None:proc.terminate();proc.wait(6)
            rec.setdefault("cleanup",{})[tag]={"natural":natural,"empty":inventory(p)==[],"fileUnchanged":p["doc"].read_bytes()==body[tag]}
