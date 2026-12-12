"""Measure two R15 restore arms by owned-window inventory in one hosted job."""
import ctypes as C
from ctypes import wintypes as W
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import sys
import subprocess
import threading
import time
from uuid import uuid4

here = Path(__file__).resolve().parent
qa = runpy.run_path(str(here / "qa-v061-outline.py"))
require, file_id = qa["require"], qa["file_id"]
SEED_SHA = "bc4f35a56bc66fd4b2b8f010f9c0a700045ad3fab1bda4a07924504ed5bcc653"
ACTIVE_SHA = "1ae4ca6b2f061340579133aec3ffc6a9d92ee9ddbba4b2b4c64f5bdb0596346e"


def prepare_mode(base, arm, shared_files, seed):
    seed(base, "single-rich")
    plan = json.loads((base / "seed.json").read_bytes())
    recovery = Path(plan["env"]["LOCALAPPDATA"]) / "texzi" / "recovery" / "900000010.json"
    record = json.loads(recovery.read_bytes())
    tabs = record["tabs"]
    require(record["active"] == 1 and [t["id"] for t in tabs] == [1, 2, 3, 4] and
            all(t["view"]["rich"] is True for t in tabs), "unexpected expert seed")
    stamp = recovery.stat().st_mtime_ns
    for tab, name in zip(tabs, plan["expectedMainTabFiles"], strict=True):
        path = shared_files / name
        require(file_id(path)["sha256"] == plan["files"]["fixtures/"+name]["sha256"].lower(),
                "shared file differs from expert seed")
        raw = str(path).encode("utf-16-le")
        tab["path"] = [int.from_bytes(raw[i:i+2], "little") for i in range(0,len(raw),2)]
        if tab["id"] != record["active"]:
            tab["view"]["rich"] = arm == "background-rich"
    encode = lambda doc: json.dumps(doc, separators=(",",":")).encode("ascii")
    recovery.write_bytes(encode(record))
    os.utime(recovery, ns=(stamp, stamp))
    actual = json.loads(recovery.read_bytes())
    require(actual == record, "restore record differs on readback")
    modes = [t["view"]["rich"] for t in actual["tabs"]]
    for t in actual["tabs"][1:]:
        t["view"]["rich"] = True
    return plan, {"richByTab":modes, "active":record["active"], "record":file_id(recovery),
                  "allRichNormalizedSha":qa["digest"](encode(actual)),
                  "settings":file_id(recovery.parent.parent/"settings.json")}


def pair(root, report, scenario):
    desk = qa["Session"]()
    session = desk.check()
    prep = json.loads((root / "evidence/prepare.json").read_bytes())
    require(prep["stage"] == "prepared" and prep["runner"]["session"] == session, "preflight session changed")
    report["session"] = session
    app = root / "texzi" / ("texzi-qa-" + uuid4().hex + ".exe")
    shutil.copyfile(root / "texzi/texzi-app.exe", app)
    tools = list((root / "agent").rglob("agent-desktop.exe"))
    require(len(tools) == 1 and file_id(tools[0])["sha256"] == qa["AGENT_EXE"]
            and file_id(app)["sha256"] == qa["TEXZI"], "app/tool mismatch")
    root = root / scenario
    root.mkdir()
    seed_file = here / "qa-v061-recovery-seed.py"
    require(file_id(seed_file)["sha256"] == SEED_SHA, "expert fixture differs")
    seed = runpy.run_path(str(seed_file))["seed"]
    keep = {"SYSTEMROOT","WINDIR","PATH","PATHEXT","COMSPEC","PROGRAMFILES","PROGRAMFILES(X86)",
            "PROGRAMW6432","PROGRAMDATA","SYSTEMDRIVE","PROCESSOR_ARCHITECTURE","NUMBER_OF_PROCESSORS",
            "USERNAME","USERDOMAIN"}
    env = {k:v for k,v in os.environ.items() if k.upper() in keep}
    for key in ("USERPROFILE","TEMP","APPDATA","LOCALAPPDATA","XDG_CONFIG_HOME","AGENT_DESKTOP_HOME"):
        folder = root / key.lower()
        folder.mkdir()
        env[key] = str(folder)
    env.update(TMP=env["TEMP"], DO_NOT_TRACK="1")
    def agent(*args):
        require(args[0] in {"status","skills","list-windows","close-app"}, "recovery observation action scope")
        return qa["guide_cli"](tools[0], env, *args)
    status = agent("status")
    require(status["version"] == "1.3.1" and status["platform"] == "windows"
            and status["permissions"]["accessibility"]["state"] == "granted"
            and Path(status["state_root"]).resolve() == Path(env["AGENT_DESKTOP_HOME"]).resolve(), "status binding")
    report["guideDigests"] = {scope:qa["digest"](agent("skills","get",scope)["content"].encode())
                             for scope in ("desktop","platform")}
    clock = time.perf_counter_ns
    require(time.get_clock_info("perf_counter").implementation == "QueryPerformanceCounter()", "QPC required")
    user32, kernel = C.WinDLL("user32"), C.WinDLL("kernel32")
    client = qa["bind_api"](user32,"GetClientRect",W.BOOL,W.HWND,C.POINTER(W.RECT))
    dpi = qa["bind_api"](user32,"GetDpiForWindow",W.UINT,W.HWND)
    precise = qa["bind_api"](kernel,"GetSystemTimePreciseAsFileTime",None,C.POINTER(W.FILETIME))
    def anchor():
        ft = W.FILETIME()
        start = clock()
        precise(C.byref(ft))
        return dict(begin=start,end=clock(),filetime=(ft.dwHighDateTime<<32)|ft.dwLowDateTime)
    def inventory():
        start = clock()
        data = agent("list-windows","--app",app.name)
        end = clock()
        rows = data["windows"] if isinstance(data,dict) else data
        require(isinstance(rows,list), "inventory schema")
        return rows, dict(begin=start,end=end)

    shared_files = root / "background-rich" / "fixtures"
    arms = {"load":("single-small","single-rich"),"modes":("background-rich","background-source"),
            "trace":("background-rich",)}[scenario]
    for name in arms:
        arm = {"arm":name,"queries":[],"activeBody":None,"editable":None}
        report["arms"].append(arm)
        base = root / name
        if scenario == "load":
            seed(base,name)
            plan = json.loads((base/"seed.json").read_bytes())
            shared_files = base/"fixtures"
        else:
            plan,arm["seedMode"] = prepare_mode(base,name,shared_files,seed)
        require(plan["activeSha256"].lower() == ACTIVE_SHA and plan["restoreAllArgs"] == [], "activity seed")
        arm["seed"] = file_id(base/"seed.json")
        fixtures = sorted(shared_files.glob("*.md"))
        arm["sourceFiles"] = {p.name:file_id(p) for p in fixtures}
        require([p.name for p in fixtures] == plan["expectedMainTabFiles"] and
                all(file_id(p)["sha256"] == plan["files"]["fixtures/"+p.name]["sha256"].lower() for p in fixtures),
                "document root and hashes")
        child = dict(env,**plan["env"])
        child["XDG_CONFIG_HOME"] = child["LOCALAPPDATA"]
        rows, before = inventory()
        require(not rows and desk.check() == session, "app initially present or desktop changed")
        arm["emptyBeforeLaunch"] = before
        arm["clockBefore"] = anchor()
        trace_type = None
        if scenario == "trace":
            trace_type = runpy.run_path(str(here/"qa-v061-projection-trace.py"))["ProjectionTrace"]
            child["TEXZI_TRACE_IME"] = "1"
            child["TEXZI_TRACE_PROJECTION"] = "1"
        arm["launchBegin"] = clock()
        proc = subprocess.Popen([str(app)],cwd=app.parent,env=child,stdin=subprocess.DEVNULL,
                                stdout=subprocess.DEVNULL,stderr=subprocess.PIPE if trace_type else subprocess.DEVNULL)
        bound = None
        try:
            arm["launchEnd"] = clock()
            if trace_type:
                trace = trace_type(arm["launchBegin"])
                reader = threading.Thread(target=trace.read,args=(proc.stderr,time.monotonic()+90),daemon=True)
                reader.start()
            ft = desk.generation(proc)
            arm.update(pid=proc.pid,creationFiletime=ft,clockAfter=anchor())
            require(desk.session_id(proc.pid) == session, "process session changed")
            generation = f"windows-proc-v1:{ft//10000000}:{ft%10000000}"
            def own(row):
                require(row.get("pid")==proc.pid and row.get("process_instance")==generation
                        and re.fullmatch(r"w-[0-9]+",row.get("id","")), "inventory owner mismatch")
                hwnd = int(row["id"][2:])
                pid = W.DWORD()
                tid = desk.owner(hwnd,C.byref(pid))
                require(tid and pid.value==proc.pid and desk.generation(proc)==ft and
                        desk.object_name(desk.desktop(tid)).lower()=="default", "native owner changed")
                return hwnd
            limit = time.monotonic()+65
            while time.monotonic()<limit:
                rows, q = inventory()
                require(len(rows)<=1, "ambiguous owned windows")
                arm["queries"].append(q)
                q["positive"] = False
                if rows:
                    row = rows[0]
                    hwnd = own(row)
                    bounds = row.get("bounds") or {}
                    q.update(id=row["id"],visible=row.get("visible"),bounds=bounds)
                    if row.get("visible") and bounds.get("width",0)>0 and bounds.get("height",0)>0:
                        q["positive"] = True
                        if bound is None:
                            bound = hwnd
                            arm["firstPositive"] = dict(q)
                        require(bound == hwnd, "initial visible root replaced")
                        title = row.get("title","")
                        if re.search(r"(?<![\w.-])active-87\.md(?![\w.-])",title):
                            rect = W.RECT()
                            require(client(hwnd,C.byref(rect)) and dpi(hwnd)>0, "owned client geometry unavailable")
                            arm.update(titleFile="active-87.md",titleDigest=qa["digest"](title.encode()),
                                       client=[rect.right-rect.left,rect.bottom-rect.top],dpi=dpi(hwnd))
                            break
                time.sleep(.09)
            else:
                raise qa["Halt"]("active fixture title not observed")
            first = arm["firstPositive"]["begin"]
            arm["lastNegative"] = next((q for q in reversed(arm["queries"]) if q["end"] <= first and not q["positive"]),before)
            if trace_type:
                arm["traceObservedBeforeCloseRequest"] = trace.finished.wait(15) and trace.complete()
                arm["closeRequestEarliest"] = clock()
        finally:
            try:
                if bound and proc.poll() is None:
                    rows,_ = inventory()
                    if len(rows)==1 and own(rows[0])==bound and desk.check()==session:
                        agent("close-app",app.name)
                        proc.wait(12)
            except (qa["Halt"],subprocess.SubprocessError) as exc:
                arm["closeError"] = type(exc).__name__
            arm["naturalExit"] = proc.poll()==0
            if proc.poll() is None:
                proc.terminate()
                proc.wait(8)
            if trace_type:
                reader.join(5)
                require(not reader.is_alive(), "private stderr reader did not finish")
                proc.stderr.close()
                arm["trace"] = {"events":trace.events,"issues":sorted(trace.issues),"completeAtExit":trace.complete()}
            arm["finalFiles"] = {p.name:file_id(p) for p in fixtures}
            arm["emptyAfterExit"] = not inventory()[0]
        require(arm["naturalExit"] and arm["emptyAfterExit"] and arm["finalFiles"]==arm["sourceFiles"],
                "clean exit / fixture verification")
    if scenario == "trace":
        return
    a,b = report["arms"]
    require(a["client"]==b["client"] and a["dpi"]==b["dpi"], "client or dpi differ")
    if scenario == "modes":
        require(a["sourceFiles"]==b["sourceFiles"] and
                a["seedMode"]["allRichNormalizedSha"]==b["seedMode"]["allRichNormalizedSha"] and
                a["seedMode"]["settings"]==b["seedMode"]["settings"], "extra differences in recovery inputs")


if __name__=="__main__":
    require(qa["origin_guard"](os.environ), "outside dedicated hosted ref")
    root = Path(os.environ["RUNNER_TEMP"])/"qa061-outline"
    scenario, = sys.argv[1:]
    require(scenario in ("load","modes","trace"), "unknown recovery scenario")
    record = {"case":"recovery87","scenario":scenario,"run":os.environ["GITHUB_RUN_ID"],"workflowCommit":os.environ["GITHUB_SHA"],
              "status":"blocked","arms":[]}
    try:
        pair(root,record,scenario)
        record["status"]="observation-completed"
    except Exception as exc:
        record["stop"] = str(exc) if isinstance(exc,qa["Halt"]) else type(exc).__name__
    finally:
        qa["evidence"](root,scenario+".json",record)
    sys.exit(0 if record["status"]=="observation-completed" else 2)
