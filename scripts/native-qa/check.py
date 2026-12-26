"""One disposable Windows runner per scene. Never emit tool replies or OS errors."""
import ctypes as c
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import time
from threading import Timer
import urllib.request
import zipfile

HEAD = "c3417302a2cc786e96ef8edaa5020d0b19fd53bc"
TREE = "ad580569feed3b46ba1c14f92116a85d21ca613a"
api = "https://api.github.com/repos/AiurArtanis/texzi"
ZIP = "d8a984cfad3207abab60fdf80e14b9aeefb81f7676d6f71941611efa264abf7c"
EXE = "343d6e7667e2851e3c914c43bbdc9589220c9369e686665595c49f868e185042"
REPO = "AiurArtanis/texzi"
ROOT = Path(os.environ["RUNNER_TEMP"]) / "tx-native"
REPORT = ROOT / "result.json"
GUI = ROOT / "package/texzi-app.exe"
FIX = ROOT / "Fixture"
DRIVER = ROOT / "driver"
report = {"head": HEAD, "passed": False, "checks": []}


class Rejected(ValueError):
    pass


def require(ok, reason="condition"):
    if not ok:
        raise Rejected(reason)


def failure(exc):
    # Only local code locations and fixed enums, never exception text, file
    # paths, frame locals, provider replies or dynamically supplied names.
    sites = []
    tb = exc.__traceback__
    while tb:
        code = tb.tb_frame.f_code
        if code.co_filename == require.__code__.co_filename and code.co_name != "require":
            sites.append({"fn": code.co_name, "line": tb.tb_lineno})
        tb = tb.tb_next
    reason = "other"
    if isinstance(exc, (TimeoutError, subprocess.TimeoutExpired)):
        reason = "timeout"
    elif type(exc) is Rejected:
        reason = exc.args[0]
    elif isinstance(exc, KeyError):
        reason = "missing-field"
    elif isinstance(exc, ValueError):
        reason = "invalid-shape"
    return {"reason": reason, "sites": sites[-3:]}


def stage(name):
    report["stage"] = name
    REPORT.write_text(json.dumps(report, indent=2), encoding="ascii")


def passed(name):
    report["checks"].append(name)
    stage(name)


def sha(data):
    return hashlib.sha256(data).hexdigest()


class NoForward(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, *args):
        result = super().redirect_request(req, *args)
        if result:
            require(result.type == "https")
            result.remove_header("Authorization")
        return result


def read(url):
    req = urllib.request.Request(url)
    if url.startswith(api + "/"):
        req.add_unredirected_header("Authorization", "Bearer " + os.environ["GH_READ"])
    with urllib.request.build_opener(NoForward).open(req, timeout=90) as stream:
        return stream.read()


def archive(data, digest):
    require(sha(data) == digest)
    bundle = zipfile.ZipFile(io.BytesIO(data))
    names = set()
    for item in bundle.infolist():
        name = item.filename.replace("\\", "/").rstrip("/")
        require(all(part not in ("", ".", "..") and not part.endswith((" ", "."))
                    for part in name.split("/")))
        require(":" not in name and name.lower() not in names)
        require((item.external_attr >> 16) & 0o170000 != 0o120000)
        names.add(name.lower())
    require(bundle.testzip() is None)
    return bundle


def session(pid):
    number = c.c_ulong()
    require(c.windll.kernel32.ProcessIdToSessionId(pid, c.byref(number)))
    return number.value


def prepare():
    ROOT.mkdir()
    stage("session")
    require(session(os.getpid()) > 0)
    desktop = user.OpenInputDesktop(0, False, 1)
    require(desktop)
    user.CloseDesktop(c.c_void_p(desktop))
    passed("interactive")
    actual_kernel()
    stage("inputs")
    pin = {
        "run_id": "51933765649",
        "attempt": "1",
        "artifact": "17907013326",
        "job": "160568509653",
        "bytes": 26718209,
        "merge_sha": "0b33b5855d0b9572fc618b5e33002a66d366c597",
        "envelope": "01600ec82a504e283b18bbf6ebb7bb6d1c3a4fd53db62e763c595defcc9147a1",
        "portable": "3f275a1dce67c472e792e999f06d14ff1c03ea4e5a6c9a7ba8fa8af3f66fe142",
        "gui": "6126b93a62881c866d46ae305039246db029b5203efc0ce9f71b1667093152c7",
        "cli": "2c0596d9ed90b4fa22795c9c2a0b8564052f5f8c5e1b55942b7d28ce8da5c8f3"
    }
    rid, attempt, artifact, merge = (pin[k] for k in ("run_id", "attempt", "artifact", "merge_sha"))
    stage("ci-attempt")
    run = json.loads(read(f"{api}/actions/runs/{rid}/attempts/{attempt}"))
    require(run["repository"]["full_name"] == run["head_repository"]["full_name"] == REPO)
    require(run["event"] == "pull_request" and run["path"] == ".github/workflows/windows-ci.yml")
    require(run["head_sha"] == HEAD and run["conclusion"] == "success")
    require(str(run["id"]) == rid and str(run["run_attempt"]) == attempt)
    # GitHub updates the associated PR head on every push. Only the
    # immutable run, job, merge parents and artifact attest this checkout.
    branch = "codex/v073-pre080"
    parent = "1e60c10cf960a0ffad6015d28cf55f4d1b61e320"
    require(run["head_branch"] == branch and run["check_suite_id"] == 140385172306)
    pr, = run["pull_requests"]
    require(pr["number"] == 281 and pr["id"] == 6059915540)
    require(pr["head"]["ref"] == branch and pr["base"]["ref"] == "main")
    require(pr["head"]["repo"]["id"] == pr["base"]["repo"]["id"]
            == run["repository"]["id"] == run["head_repository"]["id"] == 1459030387)
    stage("ci-job")
    job = json.loads(read(api + "/actions/jobs/" + pin["job"]))
    require(str(job["id"]) == pin["job"] and job["name"] == "Windows x64 verify")
    require(str(job["run_id"]) == rid and str(job["run_attempt"]) == attempt
            and job["head_sha"] == HEAD and job["conclusion"] == "success")
    stage("ci-merge")
    commit = json.loads(read(f"{api}/git/commits/{merge}"))
    require(commit["sha"] == merge and commit["tree"]["sha"] == TREE)
    require([c["sha"] for c in commit["parents"]] == [parent, HEAD])
    stage("artifact")
    base = f"{api}/actions/artifacts/{artifact}"
    meta = json.loads(read(base))
    require(str(meta["id"]) == artifact and not meta["expired"])
    require(str(meta["workflow_run"]["id"]) == rid and meta["workflow_run"]["head_sha"] == HEAD)
    require(meta["name"] == f"texzi-win-x64-{merge}-attempt-{attempt}")
    require(meta["digest"] == "sha256:" + pin["envelope"])
    outer = archive(read(base + "/zip"), pin["envelope"])
    name = f"texzi-{merge[:7]}-win-x64.zip"
    require(set(outer.namelist()) == {name, "SHA256SUMS.txt"})
    require(outer.read("SHA256SUMS.txt").decode("ascii").split() == [pin["portable"].upper(), name])
    stage("package")
    require(outer.getinfo(name).file_size == pin["bytes"])
    package = archive(outer.read(name), pin["portable"])
    identity = package.read("build-identity.txt").decode("ascii").splitlines()
    for field in (f"commit={merge}", "version=0.7.3", "target=x86_64-pc-windows-msvc",
                  f"run={rid}", f"attempt={attempt}"):
        require(identity.count(field) == 1)
    sums = package.read("SHA256SUMS.txt").decode("ascii").splitlines()
    for binary in ("texzi.exe", GUI.name):
        digest = sha(package.read(binary))
        require(sums.count(f"{digest.upper()}  {binary}") == 1)
        report[binary] = digest
    require(report[GUI.name] == pin["gui"] and report["texzi.exe"] == pin["cli"])
    package.extractall(GUI.parent)
    report["candidate"] = pin
    passed("sealed")
    report["scene"] = os.environ["SCENE"]
    require(report["scene"] in SCENES)
    stage("driver-download")
    url = ("https://github.com/trycua/cua/releases/download/cua-driver-rs-v0.73.7/"
           "cua-driver-rs-0.73.7-windows-x86_64.zip")
    archive(read(url), ZIP).extractall(DRIVER)
    attest_native_job()
    passed("driver-sealed")


def rpc(method, params, notify=False):
    packet = dict(jsonrpc="2.0", method=method, params=params)
    if not notify:
        packet["id"] = time.monotonic_ns()
    driver.stdin.write(json.dumps(packet).encode() + b"\n")
    driver.stdin.flush()
    if notify:
        return
    # A modal Invoke may block. Time out this private stdio client only.
    permissions = method == "tools/call" and params.get("name") == "check_permissions"
    timer = Timer(65 if permissions else 30, driver.terminate)
    timer.start()
    try:
        while True:
            reply = driver.stdout.readline()
            if not reply:
                raise TimeoutError()
            response = json.loads(reply)
            if response.get("id") == packet["id"]:
                return response["result"]
    finally:
        timer.cancel()


def scroll_intervals(events, frequency, start, end):
    """A notch opens a burst. A motion can have several queued paint offsets."""
    previous = start
    notch = last = None
    pending = False
    frames = 0
    gaps = []
    for kind, a, b in events:
        if a != 0 or not previous < b < end:
            raise ValueError("invalid wheel/scroll timestamp")
        previous = b
        if kind in ("wheel", "notch"):
            # Only input is bounded by the delivery phase. A legitimate
            # last notch may generate motion and Presents during the drain.
            if b - start >= 8 * frequency:
                raise ValueError("wheel input outside delivery window")
            new = notch is None or (b - notch) * 4 >= frequency
            if (kind == "wheel") != new:
                raise ValueError("incorrect wheel boundary")
            if pending:
                raise ValueError("interrupted wheel movement")
            if new:
                if notch is not None and (frames < 2 or last < notch):
                    raise ValueError("unfinished wheel burst")
                last = None
                frames = 0
            notch = b
        elif notch is None or (b - notch) * 4 >= frequency:
            raise ValueError("unarmed or stale scroll")
        elif kind == "motion" and not pending:
            pending = True
        elif kind in ("scroll", "scroll_more") and pending:
            if last is not None:
                gaps.append((b - last) * 1000 / frequency)
            pending = kind == "scroll_more"
            frames += 1
            last = b
        else:
            raise ValueError("unmatched motion or scroll")
    if frames < 2 or pending or last is None or last < notch or (end - last) * 4 < frequency:
        raise ValueError("missing intervals or unfinished wheel burst")
    return gaps


# Pure helpers. No OS input. The sealed controller embeds these functions.
import re, math
BEFORE = "b3e11832e4c5c6ea8e36788d2d51d56f50cb22680d54608a48110cd7c511b142"
AFTER = "67436a2d08a990d38e9a492dc19a40120a0b6d95820d0cc031c0c49e206cb33a"
BODY = b"# TEXZI-STARTUP-HEADING\n\nTEXZI-STARTUP-BODY\n"
SCENES = ("cal226-wheel", "active226-wheel")
PREFIX = ["wheel_case","change","change_large","bound"]
NORMAL = ["body","change","change_source","change","change_large","bound"]
KINDS = set(PREFIX + NORMAL + ["wheel","notch","motion","scroll","scroll_more","hold",
                           "foreign","unmatched","interrupted","expired","invalid"])
def checksum(raw):
    h=2166136261
    for v in raw:
        h=(h^v)*16777619 & 0xffffffff
    return h

def records(data,cal,closed):
    require(0<len(data)<=1100000 and data.endswith(b"\n") and b"\r" not in data,"trace-shape")
    code="TEXZI_CAL1" if cal else "TEXZI_PERF2"
    lines=data.decode("ascii").splitlines()
    if closed:
        footer=lines.pop()
        require(footer==f"{code} end {len(lines)} {checksum(data[:-len(footer)-1])}","trace-tail")
    require(0<len(lines)<=16384,"trace-count")
    out=[]
    for n,line in enumerate(lines,1):
        m=re.fullmatch(rf"{code} {n} ([a-z_]+) ([0-9]{{1,19}}) ([0-9]{{1,19}})",line)
        require(m and m[1] in KINDS,"trace-line")
        out.append((m[1],int(m[2]),int(m[3])))
    return out

def safe_lines(data,cal):
    code=b"TEXZI_CAL1" if cal else b"TEXZI_PERF2"
    require(0<len(data)<=1100000 and data.endswith(b"\n") and b"\r" not in data,"trace-shape")
    for line in data.splitlines():
        m=re.fullmatch(code+rb" [1-9]\d{0,4} ([a-z_]+) \d{1,19} \d{1,19}",line)
        require((m and m[1].decode() in KINDS) or
                re.fullmatch(code+rb" (end|failed) \d{1,5} \d{1,10}",line),"trace-whitelist")
    return data.decode("ascii")

def display(raw):
    m=re.fullmatch(rb"TEXZI_DISPLAY1 stable ([0-9]+) ([0-9]+) ([0-9]+) ([0-9.]+) ([0-9]+)\n",raw)
    require(m,"display-unstable")
    w,h,dpi,hz=[int(m[k]) for k in (1,2,3,5)]
    require(0<w<=65535 and 0<h<=65535 and 48<=dpi<=960 and
            abs(float(m[4])-dpi/96)<1e-5 and 1<hz<10000,"display-mode")
    return dict(native=[w,h],dpi=dpi,scale=float(m[4]),displayRefreshHz=hz)

def preamble(ev,cal,hz,begin):
    keys=PREFIX if cal else NORMAL
    require([k for k,a,b in ev[:len(keys)]]==keys,"binding-order")
    require(ev[0][1]==(hz if cal else 0) and 0<ev[0][2]<=ev[1][1],"binding-start")
    for i in ([1] if cal else [1,3]):
        require(ev[i-1][2]<=ev[i][1]==ev[i][2]==ev[i+1][1]<ev[i+1][2],"revision")
    require(ev[len(keys)-1][1:]==(0,ev[len(keys)-2][2]) and ev[len(keys)-1][2]<begin,"binding-end")
    return len(keys)

def score(raw,cal,hz,begin,end,calls):
    require(all(type(i) is int and i>0 for i in (hz,begin,end)) and end>begin,"clock")
    events=records(raw,cal,True)
    seq=events[preamble(events,cal,hz,begin):]
    times=[b for k,a,b in seq if k in ("wheel","notch")]
    require(1==len(calls) if cal else (2<=len(calls)<=32 and 10*hz<=end-begin<=13*hz),"call-count")
    last=begin
    for l,r in calls:
        require(type(l) is int and type(r) is int and last<=l<r<end and l-begin<8*hz
                and any(l<=u<=r for u in times),"call-no-receipt")
        last=r+1
    require(all(sum(l<=u<=r for l,r in calls)==1 for u in times),"outside-call")
    hs=[j for j,(k,a,b) in enumerate(seq) if k=="hold"]
    require(len(hs)==int(cal),"hold-count")
    shown=[j for j,(k,a,b) in enumerate(seq) if k in ("scroll","scroll_more")]
    hold=None
    if cal:
        i,=hs
        _,a,b=seq[i]
        require(len(shown)>=2 and shown[0]<i and shown[1]==i+1 and seq[i-1][2]<=a<b<=seq[i+1][2]
                and (b-a)*1000>=60*hz and sum(k=="wheel" for k,a,b in seq)==1,"hold-order")
        hold=(b-a)*1000/hz
    gaps=scroll_intervals([r for r in seq if r[0]!="hold"],hz,begin,end)
    require(gaps and (end-seq[-1][2])*4>=hz,"no-drain")
    result=dict(bursts=sum(k=="wheel" for k,a,b in seq),inputs=len(times),present=len(shown),
                intervals=len(gaps),durationMs=(end-begin)*1000/hz)
    if cal:
        result.update(heldMs=hold,secondGapMs=gaps[0])
    else:
        result.update(diagnosticP95Ms=sorted(gaps)[math.ceil(len(gaps)*.95)-1])
    return result

# Embedded in the controller and evaluated again on the isolated seal side.
# No inferred frames. A completed one-frame burst proves no frame interval.
def drained_segments(rows,cal,hz,begin,cut,calls):
    require(all(type(t) is int and t>0 for t in (hz,begin,cut)) and cut>begin,"segment-clock")
    require(type(calls) is list and 1<=len(calls)<=(1 if cal else 32),"segment-count")
    seq=rows[preamble(rows,cal,hz,begin):]
    blocks=[]
    for row in seq:
        if row[0]=="wheel":
            blocks.append([])
        require(blocks,"unarmed-segment")
        blocks[-1].append(row)
    require(len(blocks)==len(calls),"unpaired-segment")
    summary=[]
    prev_call=prev_frame=begin
    previous_notch=None
    for block,(l,r) in zip(blocks,calls):
        require(all(type(t) is int for t in (l,r)) and prev_call<=l<r<cut
                and prev_frame<=l and l-begin<8*hz,"segment-call")
        first=block[0][2]
        inputs=[b for k,a,b in block if k in ("wheel","notch")]
        require(all(l<=t<=r for t in inputs),"outside-call")
        require(previous_notch is None or (first-previous_notch)*4>=hz,"incorrect-boundary")
        previous_notch=inputs[-1]
        frames=[b for k,a,b in block if k in ("scroll","scroll_more")]
        holds=[i for i,(k,a,b) in enumerate(block) if k=="hold"]
        if len(frames)==1:
            # This is the ONLY extra shape. One input, change and completed
            # Present, strictly ordered. No notch, hold, pending or rejection.
            require([k for k,a,b in block]==["wheel","motion","scroll"] and
                    all(a==0 for k,a,b in block) and begin<first<block[1][2]<frames[0]<cut and
                    first-begin<8*hz and (frames[0]-first)*4<hz and
                    (cut-frames[0])*4>=hz,"incomplete-single")
        else:
            require(len(holds)==int(cal),"segment-hold")
            if cal:
                i,=holds
                _,a,b=block[i]
                require(i>0 and i+1<len(block) and len(frames)>=2 and frames[0]<=block[i-1][2]<=a<b<=frames[1]
                        and block[i+1][0] in ("scroll","scroll_more") and block[i+1][2]==frames[1]
                        and (b-a)*1000>=60*hz,"segment-hold-order")
            scroll_intervals([row for row in block if row[0]!="hold"],hz,begin,cut)
        require((cut-r)*4>=hz,"short-call-drain")
        prev_call=r+1
        # No callback may straddle the next call. Runtime independently checks each live drain.
        prev_frame=frames[-1]+1
        summary.append(dict(inputs=len(inputs),frames=len(frames),first_present_ticks=frames[0]-first))
    return summary

def diagnostic_tail(raw,cal,hz,begin,end,calls):
    # A failed CAL1 trailer remains a failure. Parse its checksum only to
    # distinguish a cleanly closed file from a truncated receipt.
    require(raw.endswith(b"\n"),"tail")
    body=raw[:raw.rfind(b"\n",0,-1)+1]
    rows=records(body,cal,False)
    status=raw[len(body):].split()
    require(len(status)==4 and status[1] in (b"end",b"failed"),"tail-type")
    token=status[1].decode("ascii")
    code="TEXZI_CAL1" if cal else "TEXZI_PERF2"
    require(raw[len(body):]==f"{code} {token} {len(rows)} {checksum(body)}\n".encode(),"tail-digest")
    parts=drained_segments(rows,cal,hz,begin,end,calls)
    return dict(trailer=token,segments=parts,singles=sum(i["frames"]==1 for i in parts))



def tab(tree,large,cal):
    name="large.txt" if large else "body.md"
    require(tree["window_title"]==name+(" — texzi" if cal else " — fixtures — texzi"),"active-title")
    es=tree["elements"]
    require(sum(e.get("label")=="关闭此标签" for e in es)==(1 if cal or not large else 2),"tab-count")
    require(sum(e.get("label")==name+"（已保存）" and e.get("enabled") and e.get("selected") is True
                and e["role"]=="Button" for e in es)==1,"active-tab")

def editor(t):
    matches=[e for e in t["elements"] if e["role"]=="Edit" and e.get("enabled") and not e.get("offscreen")
             and "set_value" in e.get("actions",[]) and not e.get("is_password")]
    require(len(matches)==1,"edit-ambiguous")
    return matches[0]

def caption_proxy(t,record=False):
    # Windows localizes the non-client UIA proxy independently of Texzi.
    es=t["elements"]
    bars=[e for e in es if e["role"]=="TitleBar"]
    menus=[e for e in es if e["role"]=="MenuItem"]
    closes=[e for e in es if e["role"]=="Button" and e.get("label") in ("Close","关闭")]
    if record:
        report["frame"]["one_bar"]=len(bars)==1
        report["frame"]["one_menu"]=len(menus)==1
        report["frame"]["one_close"]=len(closes)==1
        report["frame"]["system_en"]=len(menus)==1 and menus[0].get("label")=="System"
        report["frame"]["system_zh"]=len(menus)==1 and menus[0].get("label")=="系统"
    require(len(bars)==len(menus)==len(closes)==1,"caption-count")
    bar,menu,close=bars[0],menus[0],closes[0]
    require(not any(e["role"] in ("Menu","Dialog") for e in es),"unexpected-menu")
    require(bar.get("depth")==1 and bar["element_index"]==0 and bar.get("parent_index") is None
            and bar.get("label")==t["window_title"],"caption-root")
    require((menu.get("label"),close.get("label")) in (("System","Close"),("系统","关闭")),"caption-locale")
    require(menu["parent_index"]==close["parent_index"]==bar["element_index"] and
            menu["element_index"]==1 and menu["depth"]==3 and close["depth"]==2 and
            menu["actions"] in (["expand"],["invoke","expand"]) and not menu.get("expanded")
            and close["actions"]==["invoke"] and all(e.get("enabled") is True and not e.get("offscreen")
            and not e.get("is_password") for e in (bar,menu,close)),"caption-role")
    require(not any(e.get("parent_index")==menu["element_index"] for e in es),"menu-child")
    return close

def verify_snapshot(t):
    f=report["frame"]=dict(pid_ok=t.get("pid")==pid,
        handle_ok=str(t.get("window_id"))==str(main),
        relative=t.get("coordinate_frame")=="window",
        complete=t.get("elements_complete") is True,untruncated=t.get("truncated") is False)
    require(f["pid_ok"] and f["handle_ok"] and int(t["window_id"])==main,"snapshot-owner")
    require(f["relative"],"snapshot-coordinates")
    require(f["complete"] and f["untruncated"],"snapshot-incomplete")
    caption_proxy(t,True)
    lang="en" if f["system_en"] else "zh"
    require(report.setdefault("caption_language",lang)==lang,"caption-changed")

def geometry(t,cal):
    tab(t,True,cal)
    require(t["coordinate_frame"]=="window" and t["elements_complete"] and t["truncated"] is False,"frame-state")
    editor(t)
    w,h=t["screenshot_width"],t["screenshot_height"]
    es=t["elements"]
    caption_proxy(t)
    origins=[]
    for e in es:
        f,r=e.get("frame"),e.get("screenshot_frame")
        if f and r and e.get("enabled") and not e.get("offscreen") and f["w"]==r["w"]>10 and f["h"]==r["h"]>10:
            origins.append((f["x"]-r["x"],f["y"]-r["y"]))
    require(len(origins)>=3 and len(set(origins))==1,"origin")
    ox,oy=origins[0]
    b=t["window_bounds"]
    require(abs(2*(ox-b["x"])+w-b["width"])<=2 and abs(2*(oy-b["y"])+h-b["height"])<=2,"window-extent")
    p,=[e["screenshot_frame"] for e in es if e["role"]=="Pane" and e.get("enabled") and not e.get("offscreen")
        and "scroll" in e.get("actions",[]) and e.get("screenshot_frame",{}).get("w",0)>.45*w
        and e["screenshot_frame"]["h"]>.5*h]
    body,=[e["screenshot_frame"] for e in es if e["role"]=="Button" and e.get("enabled") and
           "TEXZI-LARGE-BODY" in (e.get("label") or "") and e.get("screenshot_frame",{}).get("h",0)>h//2]
    l,r=max(p["x"],body["x"])+45,min(p["x"]+p["w"],body["x"]+body["w"])-45
    a,z=p["y"]+70,p["y"]+p["h"]-60
    require(0<l<r<w and 0<a<z<h and body["y"]+70<=a<z<=body["y"]+body["h"]-60,"editor-bounds")
    x,y=(l+r)//2,(a+z)//2
    lines={}
    for e in es:
        f=e.get("screenshot_frame")
        if e["role"]=="Text" and (e.get("label") or "").isdecimal() and f and p["x"]<=f["x"]<p["x"]+125:
            n=int(e["label"])
            require(n not in lines,"duplicate-line")
            lines[n]=f["y"]
    visible=sorted(n for n,j in lines.items() if p["y"]<=j<p["y"]+p["h"]-30)
    require(len(visible)>=3,"line-witness")
    return (b,p,(x,y),(x+ox,y+oy)),lines,visible[0]

def shifted(a,b):
    require(a[0]==b[0],"geometry-changed")
    d=[a[1][k]-b[1][k] for k in a[1].keys()&b[1].keys()]
    require(len(d)>=3 and min(d)>0 and max(d)-min(d)<=3 and b[2]>=a[2],"no-scroll")
    return True


def pid_of(hwnd, expected=None):
    owner = c.c_ulong()
    thread = user.GetWindowThreadProcessId(c.c_void_p(hwnd), c.byref(owner))
    require(thread and owner.value == (expected or pid))
    if not same_desktop(thread):
        stage("desktop-mismatch")
        raise ValueError()
    return owner.value


def wait_for(read, seconds=8):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = read()
        if value:
            return value
        time.sleep(.25)
    raise TimeoutError()


def strings(tree):
    return {str(node.get(key) or "") for node in tree["elements"] + tree.get("observations", [])
            for key in ("label", "value")}

from ctypes import wintypes as wt
def stamp():
    v = c.c_ulonglong()
    kernel.GetSystemTimePreciseAsFileTime(c.byref(v))
    return v.value


def pin(handle, started):
    times = [c.c_ulonglong() for _ in range(4)]
    require(kernel.GetProcessTimes(c.c_void_p(handle), *(c.byref(t) for t in times)))
    now = stamp()
    report.setdefault("generation", []).append(
        "old" if times[0].value < started else "ahead" if times[0].value > now else "current")
    require(started <= times[0].value <= now, "creation-time")


def live(handle, who):
    h = c.c_void_p(handle)
    require(driver.poll() is None, "driver-exited")
    require(kernel.GetProcessId(h) == who and kernel.WaitForSingleObject(h, 0) == 258, "process-changed")
    require(session(who) == session(driver.pid) == session(os.getpid()), "session-changed")


class Gui(c.Structure):
    _fields_ = [("size", wt.DWORD), ("flags", wt.DWORD)] + [
        (k, wt.HWND) for k in ("active", "focus", "capture", "menu", "move", "caret")
    ] + [("rect", wt.RECT)]


def eligible_window(hwnd, who, handle):
    live(handle, who)
    w = c.c_void_p(hwnd)
    owner = wt.DWORD()
    thread = user.GetWindowThreadProcessId(w, c.byref(owner))
    require(thread and owner.value == who, "window-owner")
    require(same_desktop(thread), "desktop-changed")
    info = Gui()
    info.size = c.sizeof(info)
    require(user.IsWindowVisible(w) and user.IsWindowEnabled(w), "window-inactive")
    require(user.GetGUIThreadInfo(thread, c.byref(info)), "thread-state")
    require(not (info.flags & 0x1e) and not info.capture and not info.menu, "busy")
    return info


def app_windows():
    live(process, pid)
    reply = call("list_windows", pid=pid, on_screen_only=True)
    rows = reply if isinstance(reply, list) else reply["windows"]
    visible = [int(r["window_id"]) for r in rows]
    require(len(visible) == len(set(visible)) and all(pid_of(h) == pid for h in visible))
    return set(visible)

def identity(handle):
    token = c.c_void_p()
    adv = c.windll.advapi32
    require(adv.OpenProcessToken(c.c_void_p(handle), 8, c.byref(token)))
    try:
        def sid_bytes(kind):
            data = c.create_string_buffer(256)
            length = c.c_ulong()
            require(adv.GetTokenInformation(token, kind, data, len(data), c.byref(length)))
            sid = c.c_void_p.from_buffer(data)
            require(sid.value and adv.IsValidSid(sid))
            return c.string_at(sid, adv.GetLengthSid(sid))

        label = sid_bytes(25)  # TokenIntegrityLevel, S-1-16-RID
        require(len(label) == 12 and label[:8] == bytes([1, 1, 0, 0, 0, 0, 0, 16]))
        return int.from_bytes(label[8:], "little"), sid_bytes(1)  # TokenUser, memory only
    finally:
        kernel.CloseHandle(token)

def same_desktop(thread):
    def name(handle):
        require(handle)
        value = c.create_unicode_buffer(256)
        size = c.c_ulong()
        require(user.GetUserObjectInformationW(c.c_void_p(handle), 2, value,
                                                c.sizeof(value), c.byref(size)))
        require(value.value)
        return value.value.casefold()

    # The runner and its stdio driver inherit the interactive desktop.
    # Neither the station nor the thread desktop is changed by this check.
    desktop = user.OpenInputDesktop(0, False, 1)
    require(desktop)
    try:
        return (name(user.GetProcessWindowStation()) == "winsta0"
                and name(desktop) == name(user.GetThreadDesktop(kernel.GetCurrentThreadId()))
                == name(user.GetThreadDesktop(thread)) == "default")
    finally:
        user.CloseDesktop(c.c_void_p(desktop))

def eligible(runner, controller, target, caps):
    levels = {8192: "Medium", 12288: "High"}
    report["levels"] = [levels.get(rid, "unknown") for rid in (runner, controller, target)]
    reported = caps.get("integrity_level_rid")
    report["driver_agrees"] = (type(reported) is int and controller == reported
                               and caps.get("integrity_level") == levels.get(controller)
                               and caps.get("elevated") is (controller == 12288))
    if (reported is None and "integrity_level_rid" in caps
            and caps.get("integrity_level") == "Unavailable" and caps.get("elevated") is False):
        stage("driver-integrity-unavailable")
        raise ValueError()
    stage("driver-capabilities")
    require(report["driver_agrees"])
    stage("level-policy")
    require(runner == controller and controller in levels and target in levels
            and (controller == target or (controller == 12288 and target == 8192)))

def own_image(handle, expected):
    name = c.create_unicode_buffer(32768)
    length = c.c_ulong(len(name))
    require(kernel.QueryFullProcessImageNameW(c.c_void_p(handle), 0, name, c.byref(length)))
    matched = Path(name.value).samefile(expected)
    require(matched, "wrong-image")

def check_driver_process(proc, started, binary, level, ident):
    # Inspect only the already pinned Popen process and one of its own
    # threads. No system-wide process or thread enumeration. No input APIs.
    require(proc.poll() is None)
    h = P(int(proc._handle))
    live(h.value, proc.pid)
    own_image(h.value, binary)
    require(identity(h.value) == (level, ident), "driver-level")
    times = [c.c_ulonglong() for _ in range(4)]
    require(kernel.GetProcessTimes(h, *(c.byref(t) for t in times)))
    require(started <= times[0].value <= stamp(), "driver-generation")
    return h


def check_driver_scope(proc, started, binary, level, ident):
    h = check_driver_process(proc, started, binary, level, ident)
    thread = P()
    getter = c.windll.ntdll.NtGetNextThread
    getter.restype = c.c_long
    require(getter(h, P(), wt.DWORD(0x800), wt.DWORD(0), wt.DWORD(0),
                   c.byref(thread)) == 0 and thread.value, "driver-thread")
    try:
        tid = kernel.GetThreadId(thread)
        require(tid and kernel.GetProcessIdOfThread(thread) == proc.pid and same_desktop(tid),
                "driver-desktop")
    finally:
        kernel.CloseHandle(thread)
    live(h.value, proc.pid)


def gui_caps(caps, level):
    return (caps.get("uia") and caps.get("post_message")
            and level in (8192, 12288) and type(caps.get("integrity_level_rid")) is int
            and caps.get("integrity_level_rid") == level
            and caps.get("integrity_level") == {8192: "Medium", 12288: "High"}[level]
            and caps.get("elevated") is (level == 12288))


def actual_kernel():
    class Version(c.Structure):
        _fields_=[(k,wt.DWORD) for k in ("size","major","minor","build","platform")]+[
                  ("csd",wt.WCHAR*128),("sp",wt.WORD),("minor_sp",wt.WORD),("suite",wt.WORD),
                  ("product",wt.BYTE),("reserved",wt.BYTE)]
    v=Version()
    v.size=c.sizeof(v)
    require(c.windll.ntdll.RtlGetVersion(c.byref(v))==0,"os-query")
    report["os"]=[v.major,v.minor,v.build,v.product]
    require(report["os"]==[10,0,26100,3],"server-version")
    passed("server-26100")


# Hosted-only controller fragment. No receiver or host paths in the report.
import base64, struct
P=c.c_void_p
from ctypes import wintypes as wt

def regular(path):
    require(path.is_file() and path.resolve(strict=True)==path and path.stat().st_nlink==1
            and not path.lstat().st_file_attributes & 1024,"file-identity")
    return path.read_bytes()

def fixture(work,env):
    global FIX,cal,trace,large,src,control,account,argv
    cal=report["scene"]==SCENES[0]
    trace=work/("texzi-startup-"+os.urandom(16).hex())
    trace.mkdir()
    FIX=trace/"fixtures"
    FIX.mkdir()
    local=trace/"local"
    roaming=trace/"roaming"
    roaming.mkdir()
    folder=local/"texzi"
    folder.mkdir(parents=True)
    env.update(TEMP=str(work),TMP=str(work),LOCALAPPDATA=str(local),APPDATA=str(roaming),
               TEXZI_SYNTHETIC_TRACE=str(trace),TEXZI_SYNTHETIC_TRACE_FILE="1",
               TEXZI_SYNTHETIC_DISPLAY="1",TEXZI_SYNTHETIC_WHEEL="1")
    if cal:
        env["TEXZI_SYNTHETIC_CALIBRATION"]="wheel-v1"
    settings={"updates.checkOnStartup":False,"blitz.globalShortcut":"","session.restoreOnStartup":not cal,
              "files.autoSave":"afterDelay","appearance.uiLanguage":"zh-CN","workbench.layout":"modern"}
    (folder/"settings.json").write_text(json.dumps(dict(version=1,user=settings,folders={})),encoding="ascii")
    large,src,control=FIX/"large.txt",FIX/"body.md",FIX/"control.txt"
    raw=bytearray((b"TEXZI-LARGE-BODY".ljust(127,b".")+b"\n")*163840)
    raw[20]=10
    large.write_bytes(raw)
    require(sha(regular(large))==BEFORE and sha(b"~"+raw)==AFTER,"fixture-hash")
    report["before"]=BEFORE
    if not cal:
        src.write_bytes(BODY)
        control.write_bytes(b"CONTROL\n")
        recovery=folder/"recovery"
        recovery.mkdir()
        tab=dict(id=1,path=list(map(ord,str(src))),draft=None,blank=None,view=dict(rich=True))
        session_data=dict(version=1,folder=list(map(ord,str(FIX))),active=1,tabs=[tab],
                          sidebar=True,sidebar_width=240,split=None)
        (recovery/"900000001.json").write_text(json.dumps(session_data),encoding="ascii")
    argv=["--texzi-new-window",str(large)] if cal else []
    account=trace/("calibration.txt" if cal else "events.txt")
    require(not account.exists() and not (trace/"display.txt").exists() and
            FIX.resolve(strict=True)==FIX and trace.parent==work and
            set(FIX.iterdir())==({large} if cal else {large,src,control}),"fixture-scope")

def qpc(counter="QueryPerformanceCounter"):
    t=c.c_longlong()
    require(getattr(kernel,counter)(c.byref(t)) and t.value>0,"clock")
    return t.value

def call(name,**args):
    require(name in {"get_guide","check_permissions","launch_app","get_window_state",
                     "list_windows","bring_to_front","end_session"},"tool")
    if name=="launch_app":
        require(args==dict(path=str(GUI),additional_arguments=argv,start_minimized=False)
                and not report.get("launch"),"launch-scope")
        report["launch"]=True
    if name in ("list_windows","bring_to_front","get_window_state"):
        require(args["pid"]==pid)
        if name!="list_windows":
            require(args["window_id"]==main)
        if name=="bring_to_front":
            require(not report.get("front_request"),"focus-once")
            report["front_request"]=True
    if "session" in schema[name]:
        args["session"]="native-check"
    z=rpc("tools/call",dict(name=name,arguments=args))
    require(not z.get("isError"),"tool-failure")
    if name in ("get_guide","end_session"):
        return
    if name=="get_window_state":
        check_png(z,z["structuredContent"])
    return z["structuredContent"] if "structuredContent" in z else json.loads(z["content"][0]["text"])

def check_png(z,t):
    img,=[e for e in z["content"] if e.get("type")=="image"]
    require(img["mimeType"]=="image/png","image-format")
    blob=base64.b64decode(img["data"],validate=True)
    require(blob.startswith(b"\x89PNG\r\n\x1a\n") and blob[12:16]==b"IHDR" and
            struct.unpack(">II",blob[16:24])==(t["screenshot_width"],t["screenshot_height"]),"image-dimensions")

def stable_native(focus=True):
    w=P(main)
    info=eligible_window(main,pid,process)
    require(user.GetWindowThreadProcessId(w,None)==owner_tid and user.GetAncestor(w,2)==main
            and not user.GetWindow(w,4) and not user.IsIconic(w) and not info.move,"root-window")
    if focus:
        require(user.GetForegroundWindow()==info.active==info.focus==main and
                not any(user.GetAsyncKeyState(i)&0x8000 for i in (1,2,4,5,6,16,17,18,91,92)),
                "foreground-changed")
        require(user.GetForegroundWindow()==main,"focus-race")

def cursor():
    v=wt.POINT()
    require(user.GetCursorPos(c.byref(v)),"pointer-read")
    return (v.x,v.y)

# Cua Driver 0.73.7 fb3fb6b9. Keep all physical rectangles in RAM.
# win32/windows.rs 446-465 and capture.rs 78-95,214-239 describe distinct
# metadata and capture rectangles. Never infer either from an inset guess.
def dimensions(box):
    l,t,r,b=box
    return (r-l,b-t)

def enclosed(outer,inner):
    return outer[0]<=inner[0]<inner[2]<=outer[2] and outer[1]<=inner[1]<inner[3]<=outer[3]

def bitmap(layout):
    outer,dwm,client=layout
    l,t,r,b=dwm
    pixels=l+1,t+1,r-1,b-1
    require(enclosed(outer,pixels),"dwm-crop-invalid")
    require(enclosed(outer,client),"client-outside")
    return pixels

def native_layout():
    stable_native()
    hwnd=P(main)
    def bounds(r):
        return r.left,r.top,r.right,r.bottom
    raw,dwm,client=wt.RECT(),wt.RECT(),wt.RECT()
    require(user.GetWindowRect(hwnd,c.byref(raw)),"window-bounds")
    # DWMWA_EXTENDED_FRAME_BOUNDS, physical pixels. No DPI/system change.
    require(c.windll.dwmapi.DwmGetWindowAttribute(hwnd,9,c.byref(dwm),c.sizeof(dwm))==0,"dwm-unknown")
    require(user.GetClientRect(hwnd,c.byref(client)) and not client.left and not client.top,
            "client-unknown")
    a=wt.POINT(0,0)
    b=wt.POINT(client.right,client.bottom)
    require(user.ClientToScreen(hwnd,c.byref(a)) and user.ClientToScreen(hwnd,c.byref(b))
            and (b.x-a.x,b.y-a.y)==(client.right,client.bottom),"client-map")
    require(user.GetDpiForWindow(hwnd)==report["dpi"],"scale-changed")
    stable_native()
    return bounds(raw),bounds(dwm),(a.x,a.y,b.x,b.y)

def mapping_probe(t,layout):
    raw,dwm,client=layout
    q=t["window_bounds"]
    metadata=q["x"],q["y"],q["x"]+q["width"],q["y"]+q["height"]
    d=dict(outer_match=metadata==raw,client_match=metadata==client,dwm_match=metadata==dwm)
    report["mapping"]=d
    require(d["dwm_match"],"dwm-metadata")
    pixels=bitmap(layout)
    d["crop"]=True
    require(t.get("frame_scale",1)==1 and dimensions(pixels)==(t["screenshot_width"],t["screenshot_height"]),
            "crop-size")
    d["size"]=True
    count=0
    for e in t["elements"]:
        f,p=e.get("frame"),e.get("screenshot_frame")
        if f is None and p is None:
            continue
        require(f and p and (f["w"],f["h"])==(p["w"],p["h"]) and
                (f["x"]-p["x"],f["y"]-p["y"])==pixels[:2],"crop-origin")
        if f["w"]>10 and f["h"]>10 and e.get("enabled") and not e.get("offscreen"):
            count+=1
    require(count>=3,"few-frame-pairs")
    d["origin"]=True

def validate_layout(t,before,after):
    global frozen_layout
    require(before==after,"layout-race")
    mapping_probe(t,before)
    if "frozen_layout" not in globals():
        frozen_layout=before
    require(before==frozen_layout,"layout-changed")
    report["mapping"]["stable"]=True

def physical_point(layout,point,local):
    x,y=point
    pixels=bitmap(layout)
    require((pixels[0]+local[0],pixels[1]+local[1])==(x,y),"pixel-mismatch")
    require(all(inside[0]<=x<inside[2] and inside[1]<=y<inside[3]
                for inside in (*layout,pixels)),"outside-client")
    return x-layout[2][0],y-layout[2][1]

def own_point(point,local):
    require(native_layout()==frozen_layout,"layout-hit")
    expected=physical_point(frozen_layout,point,local)
    p=wt.POINT(*point)
    require(user.ScreenToClient(P(main),c.byref(p)) and (p.x,p.y)==expected
            and user.ClientToScreen(P(main),c.byref(p)) and (p.x,p.y)==point,"point-roundtrip")
    require(user.WindowFromPoint(p)==main,"occluded")
    stable_native()


def single():
    live(process,pid)
    return app_windows()=={main}

def view():
    stable_native()
    require(single(),"other-window")
    before=native_layout()
    t=call("get_window_state",pid=pid,window_id=main,tree_format="elements",
           max_elements=1500,include_screenshot=True,max_image_dimension=0,timeout_ms=4000)
    verify_snapshot(t)
    stable_native()
    validate_layout(t,before,native_layout())
    return t

def token(t,n,action):
    f=n["screenshot_frame"]
    require(n.get("enabled") is True and not n.get("offscreen") and not n.get("is_password")
            and action in n["actions"] and f["w"]>0 and f["h"]>0
            and ((n.get("label") in ("关闭","Close") and n is caption_proxy(t)) or (0<=f["x"]<f["x"]+f["w"]<=t["screenshot_width"]
            and 0<=f["y"]<f["y"]+f["h"]<=t["screenshot_height"])),"control")
    tag=n["element_token"]
    require(tag==t["snapshot_id"]+":"+str(n["element_index"]) and
            sum(e["element_token"]==tag for e in t["elements"])==1,"token")
    return tag

def background(t,key):
    operations={"source":("切换到纯文本","RadioButton","toggle"),
                "rich":("切换到富文本","RadioButton","toggle"),
                "large":("large.txt","Button","invoke"),"close":("关闭","Button","invoke")}
    actions=report["actions"]
    expected=(["plain"] if cal else ["source","edit","rich","large","plain"])+["close"]
    require(list(actions)==expected[:len(actions)] and expected[len(actions)]==key,"operation")
    args=dict(pid=pid,window_id=main,delivery_mode="background")
    if key in ("edit","plain"):
        ed=editor(t)
        large_step=key=="plain"
        tab(t,large_step,cal)
        require(ed.get("label")==("TEXZI-LARGE-BODY...." if large_step else BODY.decode()) and
                any("当前第 1 行第 1 列" in s for s in strings(t)),"anchor")
        args.update(element_token=token(t,ed,"set_value"),value="~")
        tool,needle="set_value","UIA ValuePattern"
    else:
        name,role,verb=operations[key]
        if key=="close":
            n=caption_proxy(t)
            title,=[e for e in t["elements"] if e["role"]=="TitleBar"]
            require(n["parent_index"]==title["element_index"] and n["actions"]==["invoke"],"close-control")
        else:
            n,=[e for e in t["elements"] if e.get("label")==name and e["role"]==role and e.get("enabled")]
            tab(t,False,False)
        args.update(element_token=token(t,n,verb))
        tool,needle="click","Performed UIA "+verb.title()
    actions[key]="pending"
    stage(key)
    stable_native()
    answer=rpc("tools/call",dict(name="run_steps",arguments=dict(session="native-check",pid=pid,
        window_id=main,delivery_mode="background",foreground_fallback=False,
        steps=[dict(tool=tool,args=args)],observe={})))
    ack(answer,tool,needle)
    actions[key]="confirmed"
    if key!="close":
        stable_native()
        time.sleep(.18)

def ack(ans,tool,needle):
    require(not ans.get("isError"),"driver-error")
    r=ans["structuredContent"]
    row,=r["steps"]
    require(r.get("ok") is True and r["total"]==r["executed"]==1 and r.get("failed_step") is None
            and row.get("index")==0 and row.get("ok") is True and row.get("tool")==tool
            and needle in row.get("message",""),"no-ack")
    return row["message"]

def saved(path,amount):
    deadline=time.monotonic()+15
    while time.monotonic()<deadline:
        stable_native()
        try:
            if path.stat().st_size==amount:
                return regular(path)
        except PermissionError:
            pass
        time.sleep(.12)
    raise Rejected("save-timeout")

def intact():
    require(sha(regular(large))==AFTER and (cal or (regular(src)==b"~"+BODY and
            regular(control)==b"CONTROL\n")),"changed-fixture")
    require(sha(regular(GUI))==report["candidate"]["gui"],"changed-gui")
    require(not any((trace/name).exists() for name in
            ("pointer.txt","diagnostics.txt","wheel-verdicts.txt","events.txt" if cal else "calibration.txt")),
            "mixed-trace")

def prepared():
    if not cal:
        stage("source-start")
        t=view()
        tab(t,False,False)
        require("富文本模式" in strings(t) and any("TEXZI-STARTUP-BODY" in s for s in strings(t)),"source-rich")
        background(t,"source")
        t=view()
        require("纯文本模式" in strings(t),"source-plain")
        background(t,"edit")
        require(saved(src,len(BODY)+1)==b"~"+BODY,"source-bytes")
        report["source_verified"]=True
        t=view()
        background(t,"rich")
        t=view()
        require("富文本模式" in strings(t),"return-rich")
        background(t,"large")
    stage("import")
    def full():
        t=view()
        txt=strings(t)
        if "大文件加载完成 · 可编辑" in txt and not any("只读分页正文" in s for s in txt):
            return t
    t=wait_for(full,24)
    require(sha(regular(large))==BEFORE,"large-before")
    background(t,"plain")
    data=saved(large,20971521)
    require(data[:1]==b"~" and sha(data[1:])==BEFORE and sha(data)==AFTER,"large-bytes")
    report["after"]=AFTER
    intact()
    stage("binding")
    ev=records(regular(account),cal,False)
    require(len(ev)==preamble(ev,cal,report["hz"],qpc()),"early-wheel")
    passed("bound")


def pointer_returned(before,after):
    require(before==after,"pointer-change")
    return True

def same_snapshot(t,p,h):
    require(t["pid"]==p and t["window_id"]==h,"window-changed")
    return True

def pair():
    a=view()
    time.sleep(.08)
    b=view()
    require(a["capture_id"]!=b["capture_id"] and a["snapshot_id"]!=b["snapshot_id"],"stale")
    first=geometry(a,cal)
    second=geometry(b,cal)
    require(first==second,"unstable")
    own_point(first[0][3],first[0][2])
    return b,second

def drive():
    hz=report["hz"]
    t,initial=pair()
    require(initial[2]==1 and any("当前第 1 行第 2 列" in x for x in strings(t)),"first-line")
    calls=report["calls"]=[]
    report.update(before_line=1,paired=0,pointer_restored=True,delivered=0,displacements=0)
    last=initial
    prefix=regular(account)
    start=report["begin"]=qpc()
    for index in range(1 if cal else 32):
        if index:
            if qpc()-start>=7.35*hz:
                break
            t,current=pair()
            require(current==last,"changed-prior")
        # No cursor placement here. Cua owns the one scoped wheel and restore.
        require(regular(account)==prefix,"unexpected-event")
        args=dict(pid=pid,window_id=main,x=last[0][2][0],y=last[0][2][1],
                  direction="down",amount=3,delivery_mode="foreground")
        params=dict(name="run_steps",arguments=dict(session="native-check",pid=pid,window_id=main,
            delivery_mode="foreground",foreground_fallback=False,steps=[dict(tool="scroll",args=args)],
            observe=dict(tree_format="elements",max_elements=1500,include_screenshot=True,max_image_dimension=0,since=None)))
        require(single(),"other-window")
        own_point(last[0][3],last[0][2])
        before=cursor()
        if index and qpc()-start>=7.65*hz:
            break
        report.update(inflight=True,pointer_restored=None)
        stage("scroll")
        own_point(last[0][3],last[0][2])
        require(before==cursor(),"pointer-change")
        begin=qpc()
        require(begin-start<7.85*hz,"late-send")
        ans=rpc("tools/call",params)
        finish=qpc()
        report["pointer_restored"]=cursor()==before
        calls.append([begin,finish])
        pointer_returned(before,cursor())
        require(report["pointer_restored"],"pointer-change")
        own_point(last[0][3],last[0][2])
        msg=ack(ans,"scroll","Scrolled down via SendInput wheel (3 tick(s))")
        hit=re.search(r"at screen \((-?\d+),\s*(-?\d+)\)",msg)
        require("(delivery_mode:foreground)" in msg and hit and tuple(map(int,hit.groups()))==last[0][3],
                "wheel-method")
        obs=ans["structuredContent"]["observation"]
        now=obs["state"]
        require(obs["ok"] is True and same_snapshot(now,pid,main)
                and now["capture_id"]!=t["capture_id"] and now["snapshot_id"]!=t["snapshot_id"]
                and geometry(now,cal)[0]==initial[0],"wheel-return")
        check_png(ans,now)
        validate_layout(now,frozen_layout,native_layout())
        report["point_verified"]=len(calls)
        report["inflight"]=False
        report["delivered"]+=1
        # No further action when the application has not acknowledged the call.
        raw=regular(account)
        require(raw.startswith(prefix),"trace-replaced")
        rows=records(raw,cal,False)
        new=rows[len(prefix.splitlines()):]
        wheels=[b for k,a,b in new if k in ("wheel","notch")]
        require(wheels and all(begin<=b<=finish for b in wheels),"no-receipt")
        report["paired"]+=1
        stage("drain")
        while qpc()-finish < .34*hz:
            stable_native()
            time.sleep(.04)
        t,following=pair()
        shifted(last,following)
        report["displacements"]+=1
        prefix=regular(account)
        require(prefix.startswith(raw),"trace-replaced")
        # Reject any incomplete or invalid segment before another gesture.
        partial=records(prefix,cal,False)
        require(len([1 for k,a,b in partial if k in ("wheel","notch")])==
                len([1 for k,a,b in rows if k in ("wheel","notch")]),"unsolicited")
        stream=partial[preamble(partial,cal,hz,start):]
        require(all(k in ("wheel","notch","motion","scroll","scroll_more") or
                    (cal and k=="hold") for k,a,b in stream),"rejected-frame")
        # Not the terminal oracle. A fully paired single Present has no interval.
        cut=qpc()
        observed=drained_segments(partial,cal,hz,start,cut,calls)
        require(cursor()==before,"pointer-change")
        report["observed_segments"]=observed
        report.setdefault("drained_at",[]).append(cut)
        last=following
    while qpc()-start < hz*(.55 if cal else 10):
        stable_native()
        time.sleep(.03)
    report["end"]=qpc()
    stage("post-wheel")
    t,final=pair()
    require(final==last and final[2]>initial[2] and regular(account)==prefix,"end-view")
    report["after_line"]=final[2]
    intact()
    report["preclose_verified"]=True
    background(t,"close")
    require(kernel.WaitForSingleObject(P(process),12000)==0,"close-timeout")
    code=wt.DWORD()
    require(kernel.GetExitCodeProcess(P(process),c.byref(code)) and code.value==0,"nonzero")
    report["natural_exit"]=True
    intact()
    report["postclose_verified"]=True
    stage("tail")
    raw=regular(account)
    require(raw.startswith(prefix),"changed-tail")
    report["protocol"]=safe_lines(raw,cal)
    report["display"]=read_display()
    report["diagnostic_tail"]=diagnostic_tail(raw,cal,hz,start,report["end"],calls)
    report["display_mode"]=display(report["display"].encode("ascii"))
    require(report["dpi"]==report["display_mode"]["dpi"],"dpi-mismatch")
    report["metrics"]=score(raw,cal,hz,start,report["end"],calls)
    passed("wheel-verified")

def read_display():
    raw=regular(trace/"display.txt")
    require(re.fullmatch(rb"TEXZI_DISPLAY1 (stable|unknown|changed)( (unknown|[0-9.]{1,12})){5}\n",raw),
            "display-shape")
    return raw.decode("ascii")

def partial_report():
    # No actions on failure. Retain only protocol lines which are safe to archive.
    try:
        report["protocol"]=safe_lines(regular(account),cal)
    except Exception:
        report["protocol_missing"]=True
    try:
        report["display"]=read_display()
    except Exception:
        report["display_missing"]=True
        report["display_read"]="after-close" if report.get("natural_exit") else "before-exit-unproven"

def exercise(returned):
    global owner_tid
    owner_tid=user.GetWindowThreadProcessId(P(main),None)
    require(owner_tid)
    report["dpi"]=user.GetDpiForWindow(P(main))
    require(report["dpi"]>0,"window-dpi")
    report["hz"]=qpc("QueryPerformanceFrequency")
    stage("settle")
    stable_native(False)
    time.sleep(max(0,returned+3.5-time.monotonic()))
    require(single(),"owner-count")
    stable_native(False)
    def same(value):
        return value==main if type(value) is int else isinstance(value,str) and bool(
            re.fullmatch("0x[0-9A-Fa-f]{1,16}",value)) and int(value,16)==main
    if user.GetForegroundWindow()!=main:
        stage("front-once")
        result=call("bring_to_front",pid=pid,window_id=main)
        require(result["landed_on_target"] is True and same(result["now_fg_hwnd"])
                and ("target_hwnd" not in result or same(result["target_hwnd"])),"front")
    for _ in range(3):
        stable_native()
        time.sleep(.085)
    require(single(),"other-window")
    report["foreground"]=True
    prepared()
    drive()


# Disposable GitHub Windows Server only. No SPI operation in prepare.
from contextlib import contextmanager

SCOPE_SCENE = "active226-wheel"
SCOPE_REF = "refs/heads/codex/v073-qa"
SCOPE_PATH = ".github/workflows/tx00.yml"
SCOPE_LABEL = "Isolated synthetic wheel observation"


def hosted_identity():
    e = os.environ
    require(sys.platform == "win32" and c.sizeof(P) == 8 and
            all(e.get(key) == value for key, value in {
                "RUNNER_ENVIRONMENT_CHECK":"github-hosted", "RUNNER_OS":"Windows", "RUNNER_ARCH":"X64",
                "CI":"true", "GITHUB_ACTIONS":"true", "GITHUB_REPOSITORY":REPO, "GITHUB_REPOSITORY_ID":"1459030387",
                "GITHUB_EVENT_NAME":"workflow_dispatch", "GITHUB_RUN_ATTEMPT":"1", "GITHUB_JOB":"native",
                "GITHUB_WORKFLOW":SCOPE_LABEL, "GITHUB_REF":SCOPE_REF,
                "GITHUB_WORKFLOW_REF":REPO+"/"+SCOPE_PATH+"@"+SCOPE_REF, "SCENE":SCOPE_SCENE}.items()), "vm-scope")
    rid, ref = e["GITHUB_RUN_ID"], e["GITHUB_SHA"]
    require(re.fullmatch("[1-9][0-9]{7,14}", rid) and rid != "51933765649" and
            re.fullmatch("[0-9a-f]{40}", ref) and ref not in ("0"*40, HEAD)
            and ref == e.get("GITHUB_WORKFLOW_SHA"), "vm-generation")
    image = e.get("ImageOS")
    require(image in ("win25", "win25-vs2026"), "vm-image")
    version = sys.getwindowsversion()
    require((version.major,version.minor,version.build,version.product_type)==(10,0,26100,3)
            and report.get("os")==[10,0,26100,3], "vm-version")
    require(report.get("scene")==SCOPE_SCENE and report.get("head")==HEAD and
            report.get("candidate",{}).get("run_id")=="51933765649", "vm-fixture")
    sid = session(os.getpid())
    require(sid > 0, "vm-session")
    return dict(run=rid, sha=ref, image=image, same_session=sha(f"{rid}/{ref}/{sid}".encode("ascii")))


def attest_native_job():
    stage("host-identity")
    context = hosted_identity()
    rid, ref = int(context["run"]), context["sha"]
    require(os.environ.get("GH_READ"), "vm-prepare")
    endpoint = f"{api}/actions/runs/{rid}/attempts/1"
    r = json.loads(read(endpoint))
    jobs = json.loads(read(endpoint+"/jobs"))
    require(r["id"]==rid and r["run_attempt"]==1 and r["head_sha"]==ref and r["head_branch"]=="codex/v073-qa"
            and r["event"]=="workflow_dispatch" and r["path"]==SCOPE_PATH and r["name"]==SCOPE_LABEL
            and r["workflow_id"]==419658612 and r["status"]=="in_progress" and r["conclusion"] is None
            and all(r[k]["id"]==1459030387 and r[k]["full_name"]==REPO for k in ("repository","head_repository")),
            "vm-run")
    require(jobs["total_count"]==len(jobs["jobs"])==1, "vm-count")
    j, = jobs["jobs"]
    require(j["name"]=="native" and j["workflow_name"]==SCOPE_LABEL and j["run_id"]==rid
            and j["run_attempt"]==1 and j["head_sha"]==ref and j["head_branch"]=="codex/v073-qa"
            and j["status"]=="in_progress" and j["conclusion"] is None and j["labels"]==["windows-2025"]
            and j["runner_group_name"]=="GitHub Actions" and type(j["runner_id"]) is int and j["runner_id"]>0
            and type(j["id"]) is int and j["id"]>0, "vm-job")
    report["host_proof"] = dict(context,job=j["id"])


@contextmanager
def hosted_animation():
    # A single linked prepare/observe pair on the one approved, fresh hosted VM.
    context = hosted_identity()
    ticket = report["host_proof"]
    require(type(ticket["job"]) is int and ticket["job"]>0 and ticket==dict(context,job=ticket["job"])
            and report["host_run"]==context["run"] and report["host_sha"]==context["sha"]
            and report["checks"]==["interactive","server-26100","sealed","driver-sealed","driver-ready"]
            and report["driver_verified"] is True and report["driver_sha"]==EXE and report["driver_version"]=="0.73.7"
            and report["ci"] is True and report["data_root"]=="fresh-user-temp" and "GH_READ" not in os.environ
            and not report.get("launch") and "animation" not in report and same_desktop(kernel.GetCurrentThreadId()),
            "vm-live")
    spi = user.SystemParametersInfoW
    spi.argtypes = [wt.UINT, wt.UINT, P, wt.UINT]
    spi.restype = wt.BOOL
    def current():
        flag = wt.BOOL(-1)
        require(spi(0x1042, 0, c.byref(flag), 0) and flag.value in (0,1), "animation-query")
        return bool(flag.value)
    state = report["animation"] = dict(set_attempt=False, restore_attempt=False)
    stage("animation-read")
    initial = state["original"] = current()
    try:
        if not initial:
            state["set_attempt"] = True
            state["enable_ok"] = bool(spi(0x1043, 0, P(1), 0))
            require(state["enable_ok"], "animation-enable")
        state["trial"] = current()
        require(state["trial"] is True, "animation-off")
        try:
            yield
        finally:
            state["trial_end"] = current()
            require(state["trial_end"] is True, "animation-drift")
    finally:
        # Even a failed SET may have taken effect. Always read back after the restore attempt.
        try:
            if state["set_attempt"]:
                state["restore_attempt"] = True
                state["restore_ok"] = bool(spi(0x1043, 0, P(0), 0))
        finally:
            state["after"] = current()
            state["restored"] = state["after"] is initial
        require(state["restored"] and state.get("restore_ok", True), "animation-restore")



def observe():
    global driver, main, pid, report, schema, process
    report = json.loads(REPORT.read_text(encoding="ascii"))
    require(report["stage"] == "driver-sealed")
    require("GH_READ" not in os.environ,"credentials")
    scene = os.environ["SCENE"]
    require(scene == report["scene"])
    require(scene in SCENES and report["head"] == HEAD)
    report.update(assisted=False)
    report["observer"] = "warm-tree"
    report["mode"] = "synthetic-wheel-only"
    report["actions"] = {}
    report["host_run"]=os.environ["GITHUB_RUN_ID"]
    report["host_sha"]=os.environ["GITHUB_SHA"]
    report["scene"] = scene
    stage("preflight")
    binary, = DRIVER.rglob("cua-driver.exe")
    require(sha(binary.read_bytes()) == EXE and sha(GUI.read_bytes()) == report["candidate"]["gui"])
    require(session(os.getpid()) > 0)
    # The hosted job, sealed inputs and output stay in RUNNER_TEMP.
    # Give the ordinary Medium app a fresh user-temp data root. No
    # chmod, ACL adjustment, impersonation or pre-existing profile data.
    stage("fresh-user-temp")
    parent = Path(os.environ["LOCALAPPDATA"]) / "Temp"
    require(parent.is_absolute() and parent.is_dir() and parent.resolve(strict=True) == parent)
    work = parent / ("texzi-189-" + os.urandom(16).hex())
    work.mkdir(exist_ok=False)
    require(work.resolve(strict=True) == work and not (work.lstat().st_file_attributes & 0x400))
    report["data_root"]="fresh-user-temp"
    # Only the private fixture created below is used.
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "COMSPEC", "USERPROFILE",
                                       "ProgramFiles", "ProgramData", "TEMP", "TMP") if k in os.environ}
    # Cua 0.73.7 check_permissions queries its own token through the
    # system powershell.exe. Do not import the runner's unrestricted PATH.
    require("TEXZI_TRACE_BLITZ" not in os.environ and "TEXZI_TRACE_BLITZ" not in env)
    report["probe_requested"] = False
    stage("permissions-helper")
    system = Path(env["SystemRoot"]) / "System32"
    helper = system / "WindowsPowerShell" / "v1.0"
    require((helper / "powershell.exe").is_file())
    env["PATH"] = os.pathsep.join((str(system), str(helper)))
    fixture(work,env)
    require(os.environ.get("CI")=="true" and os.environ.get("GITHUB_ACTIONS")=="true","host")
    env.update(CI=os.environ["CI"],GITHUB_ACTIONS=os.environ["GITHUB_ACTIONS"])
    report["ci"]=True
    options = dict(cwd=FIX, env=env, stderr=subprocess.DEVNULL, stdout=subprocess.PIPE)
    version = subprocess.run([binary, "--version"], **options, timeout=10, check=True)
    require(version.stdout.strip() == b"cua-driver 0.73.7")
    stage("doctor")
    subprocess.run([binary, "doctor"], **options, timeout=20, check=True)
    stage("stdio")
    controller_start=stamp()
    driver = subprocess.Popen([binary, "mcp"], stdin=subprocess.PIPE, **options)
    try:
        require(session(driver.pid) == session(os.getpid()))
        hello = rpc("initialize", dict(protocolVersion="2025-06-18", capabilities={},
                                      clientInfo=dict(name="texzi-ci", version="1")))
        require(hello["serverInfo"]["version"] == "0.73.7")
        rpc("notifications/initialized", {}, True)
        schema = {tool["name"]: tool["inputSchema"].get("properties", {})
                  for tool in rpc("tools/list", {})["tools"]}
        stage("semantic-contract")
        require({"get_guide","check_permissions","launch_app","get_window_state","list_windows","run_steps",
                 "bring_to_front","end_session","click","scroll","set_value"}<=schema.keys())
        for n in ("run_steps","click","scroll","set_value","bring_to_front","get_window_state"):
            require({"pid","window_id"}<=schema[n].keys(),"schema")
        for n in ("run_steps","click","scroll","set_value"):
            require(("foreground" if n=="scroll" else "background") in schema[n]["delivery_mode"]["enum"],"mode")
        require("foreground" in schema["run_steps"]["delivery_mode"]["enum"] and
                {"steps","observe","foreground_fallback","session"}<=schema["run_steps"].keys() and
                {"direction","amount","x","y"}<=schema["scroll"].keys() and
                all("element_token" in schema[n] for n in ("set_value","click")) and
                {"path","additional_arguments","start_minimized"}<=schema["launch_app"].keys(),"schema")
        stage("driver-guide")
        call("get_guide", topic="overview")
        stage("permissions")
        caps = call("check_permissions", prompt=False)
        require(caps.get("uia") and caps.get("post_message"))
        passed("driver-ready")
        stage("runner-desktop")
        require(same_desktop(kernel.GetCurrentThreadId()))
        stage("runner-integrity")
        runner_level, runner_user = identity(-1)
        stage("driver-integrity")
        controller = int(driver._handle)  # original Popen handle, not a PID lookup
        own_image(controller, binary)
        driver_level, driver_user = identity(controller)
        require(driver_user == runner_user)
        require(driver_level==runner_level and gui_caps(caps,driver_level),"caps")
        check_driver_scope(driver,controller_start,binary,runner_level,runner_user)
        report.update(driver_verified=True,driver_version="0.73.7",driver_sha=EXE)
        with hosted_animation():
            stage("launch")
            started = stamp()
            launched = call("launch_app", path=str(GUI), additional_arguments=argv, start_minimized=False)
            launch_returned = time.monotonic()
            stage("launch-reply")
            pid = int(launched["pid"])
            stage("launch-session")
            require(pid > 0 and session(pid) == session(driver.pid))
            stage("launch-handle")
            process = kernel.OpenProcess(0x101000, False, pid)
            require(process)
            try:
                stage("launch-integrity")
                pin(process, started)
                child_level, child_user = identity(process)
                stage("launch-user")
                require(child_user == runner_user)
                eligible(runner_level, driver_level, child_level, caps)
                stage("launch-image")
                own_image(process, GUI)
                stage("launch-title")
                def select_window():
                    wins=app_windows()
                    require(len(wins)<=1,"ambiguous")
                    if wins:
                        w,=wins
                        return w
                main = wait_for(select_window,18)
                first=call("get_window_state",pid=pid,window_id=main,tree_format="elements",
                           max_elements=1500,include_screenshot=True,max_image_dimension=0,timeout_ms=4000)
                require(first["pid"]==pid and first["window_id"]==main and "texzi" in first["window_title"].lower()
                        and ("large.txt" if cal else "body.md") in first["window_title"],"initial-title")
                stage("launch-first-state")
                require(child_level==8192,"medium")
                passed("own-window")
                try:
                    exercise(launch_returned)
                except Exception:
                    partial_report()
                    raise
            finally:
                kernel.CloseHandle(c.c_void_p(process))
    finally:
        if driver.poll() is None and "end_session" in globals().get("schema", {}):
            call("end_session", session="native-check")
        driver.stdin.close()
        require(driver.wait(timeout=8)==0,"driver-exit")
        report["session_closed"]=True
    report["passed"] = True
    stage("complete")


if __name__ == "__main__":
    try:
        require(HEAD != "0"*40 and os.environ.get("SCENE") == SCOPE_SCENE and
                os.environ.get("RUNNER_OS") == "Windows" and
                os.environ.get("GITHUB_REPOSITORY") == REPO and os.environ.get("GITHUB_RUN_ATTEMPT") == "1" and
                os.environ.get("GITHUB_REF") == "refs/heads/codex/v073-qa" and
                os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and
                os.environ.get("RUNNER_ENVIRONMENT_CHECK") == "github-hosted" and
                os.environ.get("RUNNER_ARCH") == "X64" and c.sizeof(c.c_void_p) == 8)
        user, kernel = c.windll.user32, c.windll.kernel32
        for fn in (user.OpenInputDesktop, user.GetThreadDesktop, user.GetProcessWindowStation,
                   user.GetAncestor, user.GetWindow, user.GetParent, user.GetForegroundWindow, user.WindowFromPoint, kernel.OpenProcess):
            fn.restype = c.c_void_p
        user.WindowFromPoint.argtypes=[wt.POINT]
        {"prepare": prepare, "observe": observe}[sys.argv[1]]()
    except Exception as exc:
        if REPORT.exists():
            report["failure"] = failure(exc)
            report["error"] = "timeout" if isinstance(exc, (TimeoutError, subprocess.TimeoutExpired)) else "unverified"
            report["passed"] = False
            stage(report.get("stage", "preflight"))
        sys.exit(1)
