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
SCENES = ("texzi", "quiet")
api = "https://api.github.com/repos/AiurArtanis/texzi"
ZIP = "d8a984cfad3207abab60fdf80e14b9aeefb81f7676d6f71941611efa264abf7c"
EXE = "343d6e7667e2851e3c914c43bbdc9589220c9369e686665595c49f868e185042"
REPO = "AiurArtanis/texzi"
ROOT = Path(os.environ["RUNNER_TEMP"]) / "tx-markdown"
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
    report["image"] = re.sub("[^0-9.]", "", os.environ.get("ImageVersion", ""))[:40]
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


def step_receipt(data):
    # In Cua 0.73.7 a failed action can count as executed. Never infer a
    # successful write from that count or serialize the error text/options.
    if not isinstance(data, dict):
        return {"reply": "no-structure"}
    rows = data.get("steps")
    row = rows[0] if isinstance(rows, list) and len(rows) == 1 and isinstance(rows[0], dict) else {}
    count = data.get("executed")
    failed = data.get("failed_step")
    phase = row.get("phase")
    code = row.get("code", data.get("code"))
    return {
        "reply": "structured",
        "executed": count if type(count) is int and count in (0, 1) else None,
        "failed": "first" if type(failed) is int and failed == 0 else "none" if failed is None else "unknown",
        "phase": phase if phase in ("find", "wait_for", "action", "expect", "time_budget") else "other",
        "code": code if code in ("invalid_batch", "option_not_found", "time_budget") else "other",
        "ok": data.get("ok") is True,
    }


def delivery(data, tool):
    # Never persist the driver's free-form message. In particular a
    # background refusal may itself suggest retrying in foreground.
    info = {"requested": "background", "reported": "unknown", "effect": "unknown"}
    steps = data.get("steps") if isinstance(data, dict) else None
    if not isinstance(steps, list) or len(steps) != 1:
        return info
    step = steps[0]
    if not isinstance(step, dict) or step.get("index") != 0 or step.get("tool") != tool:
        return info
    msg = step.get("message")
    msg = msg.casefold().split("if it didn't land", 1)[0] if isinstance(msg, str) else ""
    if "not verified" in msg or "unverified" in msg or step.get("verified") is False:
        info["effect"] = "not-verified"
    elif step.get("verified") is True:
        info["effect"] = "verified"
    if step.get("ok") is True:
        matched = [value for phrase, value in (
            ("via sendinput", "send-input"), ("via postmessage", "post-message"),
            ("performed uia invoke", "uia-invoke")) if phrase in msg]
        if len(matched) == 1:
            info["reported"] = matched[0]
    return info




def call(name, shot=None, audit=None, **args):
    require(name in ("get_guide","check_permissions","launch_app","list_windows","get_window_state",
                     "run_steps","bring_to_front","end_session"),"unknown-tool")
    if name=="bring_to_front":
        require(report["stage"]=="main-focus-request" and
                args==dict(pid=pid,window_id=main),"activation-blocked")
    if name=="launch_app":
        require(args==dict(path=str(GUI),additional_arguments=launch_args(),start_minimized=False) and report["stage"] in ("launch", "reopen"))
    if name=="run_steps":
        step,=args["steps"]
        action=step["args"]
        require(args["foreground_fallback"] is False and step["tool"] in TOOLS and
                all(k["pid"]==pid and k["window_id"]==main and
                    k["delivery_mode"]=="foreground"
                    for k in (action,args)) and report["actions"][audit]=="pending")
    if name=="get_window_state":
        require(args["pid"]==pid and args["window_id"]==main and args["include_screenshot"] is True)
    if name=="list_windows":require(args["pid"]==pid)
    if "session" in schema[name]:
        args["session"]="native-check"
    answer=rpc("tools/call",dict(name=name,arguments=args))
    if name=="run_steps":
        data=answer.get("structuredContent")
        report["step"]=step_receipt(data)
        facts=delivery(data,step["tool"])
        facts["requested"]=args["delivery_mode"]
        report["delivery"][audit]=facts
    require(not answer.get("isError"),"cua-rejected")
    if shot is not None:
        img,=[x for x in answer["content"] if x["type"]=="image"]
        require(img["mimeType"]=="image/png" and len(img["data"])<=11000000)
        shot.append(img["data"])
    if name=="get_guide":return
    if "structuredContent" in answer:return answer["structuredContent"]
    return json.loads(answer["content"][0]["text"])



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

import base64
import re
import struct
import zlib
from ctypes import wintypes as wt


def rgb_rows(data, width, height):
    # Decode the private in-memory WGC PNG stream. Only approved fixture regions may leave the observer.
    require(data[:8] == b"\x89PNG\r\n\x1a\n" and len(data) <= 8000000)
    require(0 < width <= 4096 and 0 < height <= 2304 and width*height <= 8400000)
    pos = 8
    compressed = bytearray()
    channels = None
    while pos < len(data):
        n, kind = struct.unpack_from(">I4s",data,pos)
        pos += 8
        require(pos+n+4<=len(data) and zlib.crc32(data[pos-4:pos+n])==int.from_bytes(data[pos+n:pos+n+4],"big"))
        chunk=data[pos:pos+n]
        if kind == b"IHDR":
            require(pos==16 and n==13)
            w,h,depth,color,comp,filt,inter=struct.unpack(">IIBBBBB",chunk)
            require((w,h)==(width,height) and (depth,comp,filt,inter)==(8,0,0,0) and color in (6,2))
            channels=4 if color==6 else 3
        if kind == b"IDAT":
            compressed.extend(chunk)
        pos+=n+4
        if kind == b"IEND":break
    require(pos==len(data) and kind==b"IEND" and channels)
    stride=width*channels
    limit=height*(stride+1)
    z=zlib.decompressobj()
    buf=z.decompress(compressed,limit+1)
    require(len(buf)==limit and z.eof and not z.unused_data)
    prior=bytes(stride)
    for i in range(0,limit,stride+1):
        mode=buf[i]
        cur=bytearray(buf[i+1:i+stride+1])
        if mode==2:
            cur=bytearray((a+b)&255 for a,b in zip(cur,prior))
        elif mode in (1,3,4):
            for j,x in enumerate(cur):
                left=cur[j-channels] if j>=channels else 0
                if mode==1:
                    predictor=left
                elif mode==3:
                    predictor=(left+prior[j])//2
                else:
                    up=prior[j]
                    ul=prior[j-channels] if j>=channels else 0
                    pa,pb,pc=abs(up-ul),abs(left-ul),abs(up+left-2*ul)
                    predictor=left if pa<=pb and pa<=pc else (up if pb<=pc else ul)
                cur[j]=(x+predictor)&255
        else:
            require(mode==0)
        yield channels,cur
        prior=cur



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


def active(hwnd, who, handle, focus):
    info = eligible_window(hwnd, who, handle)
    require(info.active == hwnd, "wrong-active-window")
    require(info.focus == focus, "wrong-focus")
    require(user.GetForegroundWindow() == hwnd, "not-foreground")


def foreground(hwnd):
    active(hwnd, pid, process, hwnd)


def check_activation(reply, hwnd, previous=None, *, field="activation_reply"):
    # 0.73.7 reports hexadecimal handles. Only keep match booleans.
    def matches(value, hwnd=hwnd):
        if type(value) is int:
            return value == hwnd
        return (isinstance(value, str) and value.startswith("0x") and 3 <= len(value) <= 18
                and all(c in "0123456789abcdefABCDEF" for c in value[2:]) and int(value, 16) == hwnd)

    require(isinstance(reply, dict), "activation-response")
    facts = report[field] = {
        "landed": reply.get("landed_on_target") is True,
        "current": matches(reply.get("now_fg_hwnd")),
        "target": matches(reply.get("target_hwnd")),
    }
    if previous is not None:
        facts["previous"] = matches(reply.get("previous_fg_hwnd"), previous)
    require(all(facts.values()), "activation-unconfirmed")



def client():
    h=P(main)
    r,pt=wt.RECT(),wt.POINT()
    require(user.GetClientRect(h,c.byref(r)) and user.ClientToScreen(h,c.byref(pt)))
    return (pt.x,pt.y,r.right,r.bottom)


def focus():
    foreground(main)
    h=P(main)
    require(user.GetWindowThreadProcessId(h,None)==owner_thread and user.GetAncestor(h,2)==main
            and not user.GetWindow(h,4) and not user.IsIconic(h),"surface-changed")
    require(not any(user.GetAsyncKeyState(code)&0x8000 for code in (1,2,4,5,6,16,17,18,91,92)), "busy")
    require(user.GetForegroundWindow()==main)




P = c.c_void_p
TOOLS = ("press_key", "hotkey", "type_text")
def crop(tag, rows, xy):
    # Encode only synthetic subregions. No path, file list or outer desktop.
    require(re.fullmatch("[a-z0-9-]{1,35}", tag))
    x,y,u,v = xy
    require(0<=x<u<=len(rows[0])//3 and 0<=y<v<=len(rows))
    payload = b"".join(b"\0"+row[x*3:u*3] for row in rows[y:v])
    def chunk(k,d):
        return struct.pack(">I",len(d))+k+d+struct.pack(">I",zlib.crc32(k+d))
    png = b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",u-x,v-y,8,2,0,0,0))
    png+=chunk(b"IDAT",zlib.compress(payload))+chunk(b"IEND",b"")
    with (ROOT/("sample-"+tag+".png")).open("xb") as f:
        f.write(png)
    report.setdefault("samples",{})[tag]=dict(hash=sha(png),size=[u-x,v-y])
    return sha(png)



# One synthetic file only. The references are phase labels, not acceptance
# criteria for a third-party writer's Markdown spelling or undo grouping.
seed = "- outer\n  - QA beta\n  - item\n- last\n\nQA-tail\n"
guard_bytes = b"untouched-95\n"
seen = set()
QUIET_SETUP = "66498865b63715f204d30af25c3a5edc719502133cd2a7ba99c442a500739e47"
QUIET_GUI = "cadacf76e2c2cdd1b10749a68d620efdb66152a44246c79eb921a5db422f8ad4"
RUNTIME = "d5e4d9a3e835fa679450145d6a7d94e36573a509317111904d9b3712c30d9066"


def prepare_quiet():
    stage("quiet-asset")
    require("GH_READ" not in os.environ and os.environ["SCENE"] == "quiet")
    url = ("https://github.com/s1dashu/quiet-md/releases/download/v0.2.3/"
           "quiet-md-0.2.3-windows-x64-setup.exe")
    data = read(url)
    require(len(data) == 26013976 and sha(data) == QUIET_SETUP, "quiet-pin")
    installer = work / "quiet-md-0.2.3-windows-x64-setup.exe"
    with installer.open("xb") as out:
        out.write(data)
    require(sha(installer.read_bytes()) == QUIET_SETUP)
    directory = work / "quiet-md"
    require(not directory.exists())
    stage("quiet-private-install")
    import winreg

    def path_value():
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment") as key:
            try:
                return winreg.QueryValueEx(key, "Path")
            except FileNotFoundError:
                return None

    before = path_value()
    # Official per-user installer, never UPDATE, no application launch.
    result = subprocess.run([installer, "/VERYSILENT", "/NORESTART", "/NOCLOSEAPPLICATIONS",
                             "/NORESTARTAPPLICATIONS", "/MERGETASKS=!addtopath,!desktopicon",
                             "/DIR=" + str(directory)], cwd=work, timeout=75, stdin=subprocess.DEVNULL,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            creationflags=subprocess.CREATE_NO_WINDOW)
    report["setup_exit"] = result.returncode
    report["path_unchanged"] = path_value() == before
    require(result.returncode == 0 and report["path_unchanged"], "setup")
    require(directory.resolve(strict=True) == directory)
    gui = directory / "quiet_md.exe"
    dll = directory / "vcruntime140.dll"
    require(gui.stat().st_size == 65959936 and sha(gui.read_bytes()) == QUIET_GUI, "quiet-gui")
    require(dll.stat().st_size == 124544 and sha(dll.read_bytes()) == RUNTIME, "quiet-dll")
    require(all((directory / x).is_file() for x in ("LICENSE", "THIRD_PARTY.md")))
    report["quiet"] = dict(installer=QUIET_SETUP, gui=QUIET_GUI, runtime=RUNTIME)
    passed("quiet-verified")
    return gui


def expected_gui():
    return QUIET_GUI if quiet else report["candidate"]["gui"]


def fixture():
    global GUI, target, neighbor
    require("GH_READ" not in os.environ and os.environ["SCENE"] == report["scene"])
    target = FIX / "Parity95.md"
    neighbor = FIX / "guard.md"
    for path, data in [(target, seed.encode()), (neighbor, guard_bytes)]:
        with path.open("xb") as f:
            f.write(data)
    report["disk"] = {}
    report["states"] = {}
    if quiet:
        GUI = prepare_quiet()
    else:
        # Reopen one synthetic document in rich mode, with an unambiguous
        # collapsed caret between be and ta. No injection into the editor.
        recovery = prefs.parent / "recovery"
        recovery.mkdir(parents=True)
        prefs.write_text(json.dumps(dict(version=1, folders={}, appShortcuts={}, user={
            "updates.checkOnStartup":False, "blitz.globalShortcut":"",
            "appearance.theme":"light", "appearance.uiLanguage":"zh-CN",
            "files.autoSave":"off", "workbench.layout":"modern"})), encoding="ascii")
        pos = len(seed.split("ta\n")[0].encode())
        require(pos == 17)
        tab = dict(id=1, path=list(map(ord, str(target))), draft=None, blank=None,
                   view=dict(rich=True, selection=[[[pos,pos]],0]))
        data = dict(version=1,folder=list(map(ord,str(FIX))),active=1,tabs=[tab],
                    sidebar=False,sidebar_width=240,split=None)
        (recovery/"900000001.json").write_text(json.dumps(data), encoding="ascii")
    record("original")


def launch_args():
    return [str(target)] if quiet or reopening else []


def record(tag):
    require(target.resolve(strict=True) == target and neighbor.resolve(strict=True) == neighbor)
    require(neighbor.read_bytes() == guard_bytes, "changed-neighbor")
    require(target.stat().st_size < 256, "size")
    data = target.read_bytes()
    text = data.decode()
    require(set(text) <= set(seed + "λ\\0123456789.()\r\t"), "foreign-bytes")
    report["disk"][tag] = dict(length=len(data), sha=sha(data), raw=text)
    stage(report["stage"])
    return text


def select_main():
    def find():
        value = call("list_windows", pid=pid, on_screen_only=True)
        rows = value if isinstance(value, list) else value["windows"]
        report["visible_count"] = len(rows)
        if len(rows) == 1:
            hwnd = int(rows[0]["window_id"])
            require(pid_of(hwnd) == pid)
            return hwnd
    return wait_for(find, 14)


def state(tag=None, init=False):
    if not init:
        focus()
    require(app_windows()=={main}, "window-count")
    imgs = [] if tag else None
    t = call("get_window_state", shot=imgs, pid=pid, window_id=main, tree_format="elements",
             include_screenshot=True, max_image_dimension=0, max_elements=1000, timeout_ms=5000)
    require(t["pid"] == pid and int(t["window_id"]) == main and
            t["coordinate_frame"] == "window" and t["snapshot_id"] not in seen, "snapshot")
    seen.add(t["snapshot_id"])
    if not init:
        focus()
    title = t.get("window_title", "").casefold()
    named = "parity95" in title
    report["file_title"] = named
    require(named or (quiet and "quiet" in title), "window-title")
    if tag:
        data = base64.b64decode(imgs[0], validate=True)
        w,h = t["screenshot_width"],t["screenshot_height"]
        require(w>=380 and h>=300 and w<=2048 and h<=1600,"size")
        rows=[]
        for n, row in rgb_rows(data,w,h):
            if n == 4:
                a=bytearray(w*3)
                for channel in range(3):
                    a[channel::3] = row[channel::4]
                row=a
            rows.append(bytes(row))
        # Restrict evidence to the content band of this fresh single-file
        # test window. No title bar, system UI, clipboard or neighboring app.
        x0 = max(8, w//12) if quiet else 42
        crop(tag,rows,(x0,55,min(w-8,1100),min(h-15,480)))
        labels = strings(t)
        pos = [list(map(int,m)) for label in labels for m in
               re.findall(r"当前第 (\d+) 行第 (\d+) 列",label) if len(str(m))<30]
        report["states"][tag] = dict(
            size=[w,h],client=list(client()[2:]),title=named,
            rich="富文本模式" in labels or "切换到纯文本" in labels,
            content=any("QA beta" in x or "QA be" in x for x in labels),
            position=pos,controls=len(t["elements"]))
        stage(report["stage"])
    return t


def dispatch(tag,t,key,closing=False):
    require(tag not in report["actions"] and len(report["actions"])<45)
    if key=="λ":
        method,args="type_text",dict(text=key)
    elif "+" in key:
        require(key in ("ctrl+end","ctrl+z","ctrl+y","ctrl+s","alt+f4"))
        method,args="hotkey",dict(keys=key.split("+"))
    else:
        require(key in ("up","left","end","backspace","enter"))
        method,args="press_key",dict(key=key)
    require(closing == (key=="alt+f4") and set(args)<=schema[method].keys())
    if "ui_tree_revision" in schema[method] and type(t.get("ui_tree_revision")) is int:
        args["ui_tree_revision"]=t["ui_tree_revision"]
    args.update(pid=pid,window_id=main,delivery_mode="foreground")
    require(app_windows()=={main} and t["snapshot_id"] in seen)
    report["actions"][tag]="pending"
    stage(tag+"-dispatch")
    focus()
    try:
        reply=call("run_steps",audit=tag,pid=pid,window_id=main,delivery_mode="foreground",
                   foreground_fallback=False,steps=[dict(tool=method,args=args)])
        require(reply["ok"] and reply["executed"]==1 and reply["steps"][0]["ok"],"action")
        report["actions"][tag]=key
    except Exception:
        if not closing:
            raise
        report["actions"][tag]="close-unconfirmed"
    if closing:
        stage(tag+"-exit")
        require(kernel.WaitForSingleObject(P(process),10000)==0, "process-alive")
        code=wt.DWORD()
        require(kernel.GetExitCodeProcess(P(process),c.byref(code)))
        report.setdefault("exits",[]).append(code.value)
        require(code.value==0 and not user.IsWindow(P(main)), "close")
        return
    time.sleep(.42)
    return state()


def save(tag,t):
    record(tag+"-pre")
    dispatch(tag+"-save",t,"ctrl+s")
    stage(tag+"-saved")
    sample=state(tag)
    a=record(tag)
    time.sleep(.45)
    require(a == record(tag+"-stable"), "unstable")
    return sample,a


def exercise():
    require(record("initial") == seed)
    t = state("start")
    if quiet:
        # PC DocEnd, three physical rows back to QA beta, then ta.
        # The first saved split independently proves the actual anchor.
        for i,key in enumerate(("ctrl+end","up","up","up","end","left","left")):
            t=dispatch(f"anchor-{i}",t,key)
    t=state("anchor")
    require(record("anchor")==seed)
    if not quiet:
        labels=strings(t)
        require(any("富文本" in x or "切换到纯文本" in x for x in labels), "not-rich")
    history=[]
    for i,key in enumerate(("enter","λ","backspace","backspace"),1):
        tag=f"step{i}"
        t,disk=save(tag,dispatch(tag,t,key))
        history.append(disk)
        logical=disk.replace("\r\n","\n")
        if i<=3:
            require(re.search(r"QA be\n +[-] (λ?ta)\n +[-] item\n",logical)
                    and logical.count("λ") == int(i==2), "edit-position")
        require(logical.startswith("- outer\n") and "QA-tail" in logical, "survivors")
    # Keep third-party normalization and undo grouping observable. Never
    # assume the two histories have identical counts or restored bytes.
    for i in range(1,5):
        tag=f"undo{i}"
        t,disk=save(tag,dispatch(tag,t,"ctrl+z"))
        if "QA beta" in disk:
            break
    require("QA beta" in disk, "undo-incomplete")
    report["undo_steps"]=i
    for j in range(1,i+1):
        tag=f"redo{j}"
        t,disk=save(tag,dispatch(tag,t,"ctrl+y"))
    report["redo_restored"]=disk==history[-1]
    require(report["redo_restored"], "redo-mismatch")
    passed("history-observed")


def run_one(again):
    global main,pid,process,owner_thread,reopening
    reopening=again
    label="reopen" if again else "launch"
    stage(label)
    require(sha(GUI.read_bytes())==expected_gui())
    started=stamp()
    launched=call("launch_app",path=str(GUI),additional_arguments=launch_args(),start_minimized=False)
    returned=time.monotonic()
    pid=int(launched["pid"])
    require(pid>0 and session(pid)==session(driver.pid))
    process=kernel.OpenProcess(0x101000,False,pid)
    require(process)
    try:
        pin(process,started)
        child_level,child_user=identity(process)
        require(child_user==runner_user)
        eligible(runner_level,driver_level,child_level,caps)
        own_image(process,GUI)
        stage(label+"-window")
        time.sleep(max(0,3.6-(time.monotonic()-returned)))
        main=select_main()
        owner_thread=user.GetWindowThreadProcessId(P(main),None)
        require(owner_thread and pid_of(main)==pid and child_level==8192,"medium")
        state(init=True)
        if user.GetForegroundWindow()!=main:
            report["assisted"].append(label)
            stage("main-focus-request")
            check_activation(call("bring_to_front",pid=pid,window_id=main),main,field=label+"-activation")
        time.sleep(.65)
        focus()
        if again:
            t=state("reopened")
            require(record("reopened")==report["final"],"reopen-disk")
        else:
            exercise()
            t=state("terminal")
            report["final"]=record("terminal")
        dispatch(label+"-close",t,"alt+f4",True)
        require(record(label+"-closed")==report["final"],"post-close")
        passed(label+"-complete")
    finally:
        kernel.CloseHandle(P(process))



def observe():
    global driver, work, quiet, runner_level, driver_level, caps, runner_user, report, schema, FIX, prefs
    report = json.loads(REPORT.read_text(encoding="ascii"))
    require(report["stage"] == "driver-sealed")
    scene = os.environ["SCENE"]
    require(scene == report["scene"])
    require(scene in SCENES and report["head"] == HEAD)
    quiet=scene=="quiet"
    report.update(assisted=[])
    report["observer"] = "single-child"
    report["mode"] = "rich"
    report["actions"] = {}
    report["delivery"] = {}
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
    work = parent / ("texzi-markdown-" + os.urandom(16).hex())
    work.mkdir(exist_ok=False)
    require(work.resolve(strict=True) == work and not (work.lstat().st_file_attributes & 0x400))
    FIX = work / "workspace"
    prefs = work / "LOCALAPPDATA/texzi/settings.json"
    report["data_root"] = "fresh-user-temp"
    FIX.mkdir()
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
    for key in ("APPDATA", "LOCALAPPDATA"):
        (work / key).mkdir()
        env[key] = str(work / key)
    fixture()
    options = dict(cwd=FIX, env=env, stderr=subprocess.DEVNULL, stdout=subprocess.PIPE)
    version = subprocess.run([binary, "--version"], **options, timeout=10, check=True)
    require(version.stdout.strip() == b"cua-driver 0.73.7")
    stage("doctor")
    subprocess.run([binary, "doctor"], **options, timeout=20, check=True)
    stage("stdio")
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
        require({"check_permissions","launch_app","get_window_state","list_windows","bring_to_front",
                 "run_steps","end_session",*TOOLS}<=schema.keys())
        batch=schema["run_steps"]
        require({"pid","window_id","foreground_fallback","delivery_mode"}<=batch.keys())
        require(set(TOOLS)<=set(batch["steps"]["items"]["properties"]["tool"]["enum"]))
        for tool in TOOLS:
            require({"pid","window_id","delivery_mode"}<=schema[tool].keys())
            expected="foreground"
            require(expected in schema[tool]["delivery_mode"]["enum"])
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
        for reopen in [False,True]:
            run_one(reopen)
        report["gui_unchanged"] = sha(GUI.read_bytes()) == expected_gui()
    finally:
        if driver.poll() is None and "end_session" in globals().get("schema", {}):
            call("end_session", session="native-check")
        driver.stdin.close()
        driver.wait(timeout=8)
        report["driver_exited"] = driver.returncode == 0
        stage(report["stage"])
    require(report["gui_unchanged"] and report["driver_exited"])
    report["passed"] = True
    stage("complete")


if __name__ == "__main__":
    try:
        require(HEAD != "0"*40 and os.environ.get("SCENE") in SCENES and
                os.environ.get("GITHUB_ACTIONS") == "true" and
                os.environ.get("GITHUB_REPOSITORY_ID") == "1459030387" and
                os.environ.get("RUNNER_OS") == "Windows" and
                os.environ.get("GITHUB_REPOSITORY") == REPO and os.environ.get("GITHUB_RUN_ATTEMPT") == "1" and
                os.environ.get("GITHUB_REF") == "refs/heads/codex/v073-markdown-qa" and
                os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and
                os.environ.get("RUNNER_ENVIRONMENT_CHECK") == "github-hosted" and
                os.environ.get("RUNNER_ARCH") == "X64" and c.sizeof(c.c_void_p) == 8)
        user, kernel = c.windll.user32, c.windll.kernel32
        for fn in (user.GetForegroundWindow, user.OpenInputDesktop, user.GetThreadDesktop, user.GetProcessWindowStation,
                   user.GetAncestor, user.GetWindow, user.GetParent, user.GetDlgItem, kernel.OpenProcess):
            fn.restype = c.c_void_p
        {"prepare": prepare, "observe": observe}[sys.argv[1]]()
    except Exception as exc:
        if REPORT.exists():
            report["failure"] = failure(exc)
            report["error"] = "timeout" if isinstance(exc, (TimeoutError, subprocess.TimeoutExpired)) else "unverified"
            report["passed"] = False
            stage(report.get("stage", "preflight"))
        sys.exit(1)
