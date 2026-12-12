"""One semantic insert at an independently bound Source sink in a private hosted fixture."""
from pathlib import Path
import ctypes
from ctypes import wintypes
import json
import os
import re
import runpy
import shutil
import subprocess
import sys
import time
import zipfile

BASE=Path(__file__).resolve().parent
c=runpy.run_path(str(BASE/"qa-v061-outline.py"))
f=runpy.run_path(str(BASE/"qa_v061_source_fixture.py"))
require=c["require"]
clock=f["clock_sample"]
old_sha="b1f5546160f1dd9c3e11a900580412b27981985d018f07cb17da06649cf6d9bc"
old_zip="b3b0c03815bb231f46fe7fef96113d83af986fd40f883d5a6b6e169e488dc3e8"


def package(root, old):
    if not old:
        return root/"texzi",c["TEXZI"]
    if old=="v055":
        target=root/"v055-public"
        if not target.exists():
            name="texzi-78d5ca4-win-x64.zip"
            zip_path=root/name
            c["fetch"]("https://github.com/AiurArtanis/texzi/releases/download/v0.5.5/"+name,zip_path,expected="b230a79f7251fc0e6920639610f0cd9ad413a0d23be81f86d3d816f707b74e05")
            require(zip_path.stat().st_size==22641154,"v055 archive size")
            with zipfile.ZipFile(zip_path) as z:
                require(len(z.namelist())==615 and all(c["safe_member"](n) for n in z.namelist()) and not z.testzip(),"v055 members")
                meta=dict(line.split("=",1) for line in z.read("build-identity.txt").decode().splitlines() if "=" in line)
                require(meta["commit"]=="78d5ca4d7b5db2c84003ca5954b4063b54439224" and meta["run"]=="47998518965" and meta["version"]=="0.5.5" and meta["attempt"]=="1","v055 identity")
                target.mkdir();z.extractall(target)
        return target,"1893da842f6103e50cdb9ae9c8ef5a7fa032808b18cc175149eb22811036b602"
    target=root/"v060-public"
    if not target.exists():
        name="texzi-04b0b2b-win-x64.zip"
        p=root/name
        c["fetch"]("https://github.com/AiurArtanis/texzi/releases/download/v0.6.0/"+name,p,expected=old_zip)
        with zipfile.ZipFile(p) as z:
            require(len(z.namelist())==616 and all(c["safe_member"](s) for s in z.namelist()) and not z.testzip(),"public archive members")
            meta=dict(line.split("=",1) for line in z.read("build-identity.txt").decode().splitlines() if "=" in line)
            require(meta["commit"]=="04b0b2bb049516379dc36b86323de5b600a5e7ad" and meta["run"]=="48728207597","public build identity")
            target.mkdir()
            z.extractall(target)
    return target,old_sha


def collect(root,rec,mode):
    old="v055" if mode.startswith("public055-") else mode.startswith("public-")
    blank=mode=="blank"
    prep=json.loads((root/"evidence/prepare.json").read_bytes())
    acl=json.loads((root/"evidence/acl.json").read_bytes())
    require(prep["workflowCommit"]==os.environ["GITHUB_SHA"] and prep["status"]=="passed" and acl["rootProtected"] and acl["ok"] and acl["run"]==rec["run"],"private preflight")
    private=root/"private-observer"
    f["plain"](private)
    report=f["seed"](private/("write-"+mode),"blank-window" if blank else "small-workspace")
    folder=private/("write-"+mode)/"workspace"
    rec["seed"]={k:v for k,v in report.items() if k!="env"}
    desk=c["Session"]()
    session=desk.check()
    require(prep["runner"]["session"]==session,"different session")
    env={k:v for k,v in os.environ.items() if k.upper() in {"SYSTEMROOT","WINDIR","PATH","PATHEXT","COMSPEC","PROGRAMFILES","PROGRAMFILES(X86)","PROGRAMW6432","PROGRAMDATA","SYSTEMDRIVE","PROCESSOR_ARCHITECTURE","NUMBER_OF_PROCESSORS","USERNAME","USERDOMAIN"}}
    for key in ("USERPROFILE","AGENT_DESKTOP_HOME"):
        p=private/key.lower()/("write-"+mode)
        p.mkdir()
        f["plain"](p)
        env[key]=str(p)
    env.update(report["env"])
    env["XDG_CONFIG_HOME"]=env["LOCALAPPDATA"]
    env["DO_NOT_TRACK"]="1"
    cli,=list((root/"agent").rglob("agent-desktop.exe"))
    require(c["file_id"](cli)["sha256"]==c["AGENT_EXE"],"Agent binary")
    def ad(*args):
        return c["guide_cli"](cli,env,*args)
    status=ad("status")
    require(status["version"]=="1.3.1" and status["platform"]=="windows" and Path(status["state_root"]).resolve()==Path(env["AGENT_DESKTOP_HOME"]).resolve() and status["permissions"]["accessibility"]["state"]=="granted","status scope")
    for scope in ("desktop","platform"):
        guide=ad("skills","get",scope)["content"]
        require("agent-desktop" in guide,"guide")
        rec.setdefault("guideDigests",{})[scope]=c["digest"](guide.encode())
    dist,pin=package(root,old)
    app=dist/("texzi-own-"+rec["run"]+("-055" if old=="v055" else "-060" if old else "-061")+".exe")
    if not app.exists():
        shutil.copyfile(dist/"texzi-app.exe",app)
    require(c["file_id"](app)["sha256"]==pin,"product image")
    rec.update(imageSHA256=pin,product="v055" if old=="v055" else "v060" if old else "R18",actions=[],reads=[],windows=[],session=session)
    def rows():
        data=ad("list-windows","--app",app.name)
        return data["windows"] if isinstance(data,dict) else data
    require(rows()==[],"existing image generation")
    def point():
        return clock()["qpc"][1]
    def disk():
        d=f["disk_sample"](folder)
        for key in ("a","b"):
            if "path" in d[key]:
                path=Path(d[key]["path"])
                require(path.parent==folder and path.name==f[key.upper()],"disk path binding")
                d[key]["path"]=path.name
        return d
    initial=None if blank else disk()
    rec["original"]=initial
    b0=f["file_read"](folder/f["B"])
    rec["clock"]=[clock()]
    start=point()
    proc=subprocess.Popen([str(app)],cwd=dist,env=env,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    rec["launch"]=[start,point()]
    wid=None
    def check():
        rr=rows()
        require(len(rr)==1,"window count changed")
        r=rr[0]
        require(r["id"]==wid and r["pid"]==proc.pid and r["process_instance"]==instance and r["visible"] and not r["minimized"] and desk.generation(proc)==born and desk.check()==session,"window generation changed")
        require((not blank and f["A"] in r["title"]) or (blank and "未命名" in r["title"]),"unexpected active document")
        pid=wintypes.DWORD()
        tid=desk.owner(int(wid[2:]),ctypes.byref(pid))
        require(pid.value==proc.pid and tid and desk.object_name(desk.desktop(tid)).lower()=="default","native window ownership")
        return r
    try:
        born=desk.generation(proc)
        instance=f"windows-proc-v1:{born//10000000}:{born%10000000}"
        rec["process"]={"pid":proc.pid,"creationFiletime":born}
        rec["clock"].append(clock())
        require(desk.session_id(proc.pid)==session,"product session")
        deadline=time.monotonic()+25
        while time.monotonic()<deadline:
            lo=point();rr=rows();hi=point()
            require(len(rr)<=1,"more than one window")
            if rr:
                r=rr[0]
                require(r["pid"]==proc.pid and r["process_instance"]==instance,"returned different process")
                bb=r.get("bounds") or {}
                if r["visible"] and not r["minimized"] and bb.get("width",0)>0 and bb.get("height",0)>0:
                    wid=r["id"]
                    require(re.fullmatch(r"w-[0-9]+",wid),"window ref")
                    rec["windows"].append({"qpc":[lo,hi],"state":"visible","id":wid,"bounds":bb})
                    if (f["A"] in r["title"] if not blank else "未命名" in r["title"]):
                        break
                    continue
            rec["windows"].append({"qpc":[lo,hi],"state":"absent" if not rr else "not-visible"})
            time.sleep(.06)
        else: raise c["Halt"]("expected visible window and title not reached")
        check()
        client=wintypes.RECT()
        u=ctypes.WinDLL("user32")
        u.GetClientRect.argtypes=[wintypes.HWND,ctypes.POINTER(wintypes.RECT)]
        u.GetDpiForWindow.argtypes=[wintypes.HWND]
        require(u.GetClientRect(int(wid[2:]),ctypes.byref(client)),"client dimensions unavailable")
        rec["client"]={"width":client.right,"height":client.bottom,"dpi":u.GetDpiForWindow(int(wid[2:]))}
        def frame(label):
            check();lo=point()
            data=ad("snapshot","--app",app.name,"--window-id",wid,"--include-bounds","--max-depth","48")
            hi=point();binding=check()
            require(data["complete"] and data["app"].casefold()==app.name.casefold() and data["window"]["id"]==wid and data["tree"]["name"]==binding["title"],"snapshot scope")
            ns=list(c["walk"](data["tree"]))
            vis=[n for n in ns if c["visible"](n)]
            def buttons(name):
                return [n for n in vis if n.get("role")=="button" and n.get("name")==name]
            textfields=[n for n in ns if n.get("role")=="textfield" and "SetValue" in (n.get("available_actions") or []) and not {"disabled","readonly","read_only","protected"}.intersection(n.get("states") or [])]
            ink=[n.get("name") for n in vis if (c["autoid"](n) or "").startswith(f["ROW"])]
            lines=("QA87ACTIVE ABCD","QA87TAIL 314159")
            corpus=" ".join(lines)
            target_names={*lines,"~"+lines[0],corpus,"~"+corpus}
            candidates=[]
            for n in vis:
                name=n.get("name") or ""
                if n.get("role") in ("statictext","text","group","button","textfield") and (name in target_names or name.splitlines()[:2] in (list(lines),["~"+lines[0],lines[1]])):
                    candidates.append({k:n.get(k) for k in ("role","name","bounds","states","ref_id")}|{"id":c["autoid"](n)})
            def independent_line(needle):
                match=[n for n in candidates if n["name"]==needle and n["role"] in ("statictext","text") and n["bounds"] and len(textfields)==1 and textfields[0].get("bounds")]
                if len(match)!=1:return False
                line=match[0]["bounds"];sink=textfields[0]["bounds"]
                return line["x"]<sink["x"]+sink["width"] and sink["x"]<line["x"]+line["width"] and abs(line["y"]-sink["y"])<=sink["height"]
            a_selected=[n for n in vis if n.get("role")=="button" and "selected" in (n.get("states") or []) and re.fullmatch(r"QA87-A\.md(?:（[^）]+）)?",n.get("name") or "")]
            e={"label":label,"qpc":[lo,hi],"snapshotId":data["snapshot_id"],"workbench":len(buttons("命令面板（Spotlight）")+buttons("搜索文件、命令或设置"))==1,"source":len(buttons("切换到富文本"))==1,"activeA":len(a_selected)==1,"modal":any(n.get("role") in ("dialog","alert") for n in vis),"caretAtStart":len(buttons("转到行与列，当前第 1 行第 1 列，快捷键 Ctrl+G")+buttons("转到行/列（当前：行 1，列 1）"))==1,"beforeBody":independent_line(lines[0]),"afterBody":independent_line("~"+lines[0]),"bodyCandidates":candidates,"inkRowCount":len(ink),"editableCount":len(textfields),"sinkEmpty":False}
            rec["reads"].append(e)
            if not blank and len(textfields)==1 and e["workbench"] and e["source"] and e["activeA"] and not e["modal"]:
                n=textfields[0];ref=n.get("ref_id") or ""
                if re.fullmatch("@"+re.escape(data["snapshot_id"])+r":e[0-9]+",ref) and not n.get("identity_unproven"):
                    e.update(sink=ref,sinkBounds=n.get("bounds"),sinkStates=n.get("states"))
                    original=f["TEXT"].decode("ascii")
                    def full_document(text):
                        holders=[h for h in candidates if h["role"]=="button" and h["name"]==" ".join(text.splitlines()) and h["bounds"]]
                        if len(holders)!=1 or n.get("name")!=text or "focused" not in (n.get("states") or []):
                            return False
                        if len([x for x in candidates if x["role"]=="textfield" and x["name"]==text])!=1:return False
                        outer=holders[0]["bounds"];inner=n["bounds"]
                        return all(outer[k]<=inner[k] and inner[k]+inner[m]<=outer[k]+outer[m] for k,m in (("x","width"),("y","height")))
                    e["fullNamePairBefore"]=full_document(original)
                    e["fullNamePairAfter"]=full_document("~"+original)
                    e["beforeBody"] |= e["fullNamePairBefore"]
                    e["afterBody"] |= e["fullNamePairAfter"]
                    if "value" in n:
                        e["sinkEmpty"]=n["value"]==""
                        e["valueSource"]="tree"
                    elif label=="pre" and e["caretAtStart"]:
                        check()
                        got=ad("get",ref,"--property","value")
                        check()
                        require(got.get("ref")==ref and got.get("property")=="value","readback scope")
                        e.update(sinkEmpty=got.get("value")=="",valueSource="get",valueType=type(got.get("value")).__name__,getCompleted=point())
            if not blank:
                check()
                name=mode+"-"+label+"-"+str(len(rec["reads"]))+"-owned-window.png"
                dst=private/("write-"+mode)/name
                require(not dst.exists(),"capture collision")
                info=ad("screenshot","--app",app.name,"--window-id",wid,str(dst))
                check()
                raw=dst.read_bytes()
                require(raw[:8]==bytes.fromhex("89504e470d0a1a0a"),"invalid owned PNG")
                (root/"evidence"/name).write_bytes(raw)
                e["ownedPNG"]={"file":name,"sha256":c["digest"](raw),"size":[info["width"],info["height"]],"windowBounds":binding["bounds"]}
            return e
        e=frame("blank" if blank else "pre")
        if blank:
            require(e["workbench"],"blank workbench unresolved")
            rec["outcome"]="visible-untitled-observation"
            return
        if not e["activeA"] or not e["workbench"] or not e["bodyCandidates"]:
            time.sleep(.3)
            e=frame("pre")
        before=disk()
        require(before["a"]==initial["a"] and before["b"]==initial["b"],"initial file or ID changed")
        rec["beforeDisk"]=before
        if not (e["workbench"] and e["activeA"] and e["source"] and not e["modal"] and e.get("sink") and e["sinkEmpty"] and e["caretAtStart"] and e["beforeBody"] and not e["afterBody"]):
            rec["outcome"]="pre-edit-qualification-unavailable"
            return
        req=f["ready_payload"](e,"small-workspace",before)
        check()
        action={"request":req,"start":point(),"attempts":1,"headed":False}
        rec["actions"].append(action)
        try:
            action["result"]=ad("set-value",req["args"]["ref_id"],req["args"]["text"])
        except c["Refused"] as exc:
            action["refused"]=exc.report
        finally:
            action["end"]=point()
        check()
        e=frame("post")
        rec["diskPolls"]=[]
        limit=time.monotonic()+6
        while time.monotonic()<limit:
            sample=disk()
            rec["diskPolls"].append(sample)
            require(sample["b"]==initial["b"],"guard file changed")
            if sample["a"].get("sha256")==report["goldenSha256"]: break
            time.sleep(.10)
        if not e["afterBody"]:
            e=frame("post-final")
        rec["outcome"]="semantic-attempt-observed"
    finally:
        if wid and proc.poll() is None:
            try:
                check()
                ad("close-app",app.name)
                proc.wait(9)
            except (c["Halt"],subprocess.TimeoutExpired):
                pass
        rec["naturalExit"]=proc.poll()==0
        if proc.poll() is None:
            proc.terminate()
            proc.wait(6)
        rec["processExited"]=proc.poll() is not None
        rec["inventoryAfter"]=rows()==[]
        require(b0==f["file_read"](folder/f["B"]),"neighbor bytes or ID changed")
        if not blank:
            final=disk();rec["afterExitDisk"]=final
            rec["written"]=any(f["exact_disk"](initial,p,final,"small-workspace") for p in rec.get("diskPolls",[]))
            if not rec["actions"]:
                require(initial["a"]==final["a"] and initial["b"]==final["b"],"unmodified fixture changed")
        require(rec["naturalExit"] and rec["inventoryAfter"],"cleanup incomplete")


def main():
    mode=sys.argv[1]
    require(mode in ("first","repeat","blank","public-first","public-repeat","public055-first","public055-repeat") and c["origin_guard"](os.environ),"scope")
    root=Path(os.environ["RUNNER_TEMP"])/"qa061-outline"
    rec={"mode":mode,"run":os.environ["GITHUB_RUN_ID"],"workflowCommit":os.environ["GITHUB_SHA"],"status":"blocked"}
    try:
        collect(root,rec,mode)
        rec["status"]="observed"
        complete=rec.get("written") and any(e["afterBody"] for e in rec["reads"])
        with open(os.environ["GITHUB_OUTPUT"],"a",encoding="utf8") as output:
            print("qualified="+str(bool(complete)).lower(),file=output)
            safe = bool(rec.get("naturalExit") and rec.get("inventoryAfter") and rec.get("processExited")
                and any(w.get("state")=="visible" for w in rec["windows"])
                and (complete or (not rec["actions"] and all(rec["original"][k]==rec["afterExitDisk"][k] for k in ("a","b")))))
            print("continued="+str(safe).lower(),file=output)
        return 0
    except Exception as exc:
        rec["stop"]=str(exc) if isinstance(exc,(ValueError,c["Halt"])) else type(exc).__name__
        return 2
    finally:
        c["evidence"](root,"source-"+mode+".json",rec)
        print(mode,rec["status"],rec.get("outcome"),rec.get("stop"))


if __name__=="__main__":
    sys.exit(main())
