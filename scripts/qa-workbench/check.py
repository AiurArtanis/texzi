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
SCENES = ("conflict", "compare", "receipt", "locate", "moderate", "compact", "marks", "links", "groups", "settings", "outline", "reflow", "range", "table", "folders")
api = "https://api.github.com/repos/AiurArtanis/texzi"
ZIP = "d8a984cfad3207abab60fdf80e14b9aeefb81f7676d6f71941611efa264abf7c"
EXE = "343d6e7667e2851e3c914c43bbdc9589220c9369e686665595c49f868e185042"
REPO = "AiurArtanis/texzi"
ROOT = Path(os.environ["RUNNER_TEMP"]) / "tx-workbench"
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
        require(not report["actions"] and report["stage"]=="main-focus-request" and
                args==dict(pid=pid,window_id=main),"activation-blocked")
    if name=="launch_app":
        require(args==dict(path=str(GUI),additional_arguments=[],start_minimized=False) and not report["actions"])
    if name=="run_steps":
        step,=args["steps"]
        action=step["args"]
        require(args["foreground_fallback"] is False and step["tool"] in TOOLS and
                all(k["pid"]==pid and k["window_id"]==main and
                    k["delivery_mode"]==("background" if step["tool"] in ("click","set_value") else "foreground")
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


def window(titles, owner=None, initial=()):
    def select(rows):
        found = []
        for row in rows:
            hwnd = int(row["window_id"])
            title = row.get("title", row.get("window_title", ""))
            if not (title in titles):
                continue
            require(pid_of(hwnd) == pid)
            if owner:
                require(user.GetWindow(c.c_void_p(hwnd), 4) == owner)
            found.append(hwnd)
        require(len(found) <= 1)
        return found[0] if found else None
    def find():
        result = call("list_windows", pid=pid, on_screen_only=True)
        return select(result if isinstance(result, list) else result["windows"])

    return select(initial) or wait_for(find)


def strings(tree):
    return {str(node.get(key) or "") for node in tree["elements"] + tree.get("observations", [])
            for key in ("label", "value")}

def one(tree, roles, names=None):
    matches = [x for x in tree["elements"] if x["role"] in roles and
            (names is None or x.get("label") in names) and x.get("enabled", True)]
    require(matches, "control-missing")
    require(len(matches) == 1, "control-ambiguous")
    row = matches[0]
    require(not row.get("is_password"), "sensitive-control")
    require(row["element_token"].startswith(tree["snapshot_id"] + ":"), "stale-token")
    return row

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
TOOLS = ("press_key", "hotkey", "type_text", "click", "set_value")
seen = set()
expected = {}
original = "a1\na2\na3\na4\na5\na6\na7\na8\n"
peer = "b1\nb2\nb3\nb4\nb5\nb6\nb7\n"
conflict = "A/下层/同名.md"
created = "A/下层/draft.md"
plus = "在 下层 中新建文件"
clock = re.compile(r"\d\d:\d\d:\d\d")


def folder_roots():
    return [FIX/name/"同名" for name in ("A","B",*[f"other{i:02d}" for i in range(12)])]


def fixture():
    global prefs,original,peer
    scene=report["scene"]
    options={"markdown.defaultView":"source"} if scene in ("conflict","marks","links") else {}
    caret=6
    if scene=="reflow":
        peer="".join("章节%02d "%i+"春夏秋冬，四季有序。" * 6+"\n\n" for i in range(1,36))
    if scene=="settings":
        options.update({"editor.tabDisplayWidth":2,"editor.lineNumbers":False})
    second=0
    if scene=="folders":
        for path in folder_roots():
            path.mkdir(parents=True)
            expected[(path/"safe.md").relative_to(FIX).as_posix()]=b"guard"
    if scene=="table":
        def row(labels):
            return "| "+" | ".join(labels)+" |\n"
        values=[f"Q{i:02d}" for i in range(11)]
        values[1]="汉字e\u0301"
        values[3]="https://example.invalid/abcdef0123456789abcdef"
        peer=("TOP MARKER\n\n"+row([f"H{i:02d}" for i in range(11)])
              +row(["---"]*11)+row(values)+"\nBOTTOM MARKER\n")
        second=len(peer.split("Q09")[0].encode())+1
        options["markdown.fitTables"]=True
    if scene=="range":
        options.update({"markdown.outlineRange":[2,4],"editor.minimap":"right"})
    if scene=="links":
        original="# 中文标题\n\n[链接]()\n"
        caret=len(original.split(")")[0].encode())
    if scene in views:
        options.update({"markdown.richListSpacing":("moderate" if scene=="outline" else scene), "markdown.headingNumbers":True,
                        "markdown.outlineRange":[2,4],"markdown.fitTables":True})
        if scene=="outline":
            options.update({"editor.minimap":"right","editor.minimapStyle":"blocks"})
        peer=article
        expected["check.sql"]=sql.encode()
        expected["list.md"]=wrapped.encode()
    expected.update({"alpha.md":original.encode(), "beta.md":peer.encode(),
                     "A/other/beta.md":b"decoy\n", conflict:b"keep\n","B/guard.md":b"guard\n"})
    for name, data in expected.items():
        file = FIX / name
        file.parent.mkdir(parents=True,exist_ok=True)
        with file.open("xb") as f:
            f.write(data)
    recovery = prefs.parent / "recovery"
    recovery.mkdir(parents=True)
    if scene=="folders":
        (prefs.parent/"workspaces.json").write_text(json.dumps(list(map(str,folder_roots()))),encoding="ascii")
    prefs.write_text(json.dumps(dict(version=1, folders={}, appShortcuts={}, user={
        "updates.checkOnStartup":False, "blitz.globalShortcut":"",
        "appearance.theme":"light", "appearance.uiLanguage":"zh-CN",
        "files.autoSave":"off", "workbench.layout":"modern",
        **options})),encoding="ascii")
    tabs = [dict(id=i, path=list(map(ord,str(FIX/name))), draft=None, blank=None,
                 view=dict(rich=((scene in views or scene in ("table","reflow")) and i==2), selection=[[[pos,pos]],0]))
            for i,name,pos in ((1,"alpha.md",caret),(2,"beta.md",second))]
    if scene in views:
        for i,name in ((3,"check.sql"),(4,"list.md")):
            tabs.append(dict(id=i,path=list(map(ord,str(FIX/name))),draft=None,blank=None,
                             view=dict(rich=i==4,selection=[[[0,0]],0])))
    data = dict(version=1,folder=list(map(ord,str(FIX))),active=1,tabs=tabs,
                sidebar=True,sidebar_width=240,split=None)
    (recovery/"900000001.json").write_text(json.dumps(data),encoding="ascii")
    require(inventory(),"originals")


def inventory():
    actual = {}
    for p in FIX.rglob("*"):
        require(p.resolve(strict=True)==p and not p.lstat().st_file_attributes & 0x400)
        if p.is_file():
            require(p.stat().st_size<8192 and p.stat().st_nlink==1)
            actual[p.relative_to(FIX).as_posix()] = p.read_bytes()
    report["actual_files"] = len(actual)
    report["preserved"] = {k:actual.get(k)==data for k,data in expected.items()}
    return actual==expected


def crop(tag, rows, xy):
    # Encode only synthetic subregions. No path, file list or outer desktop.
    require(tag in ("name","collision","valid","second","recovered","saved","resaved",
                    "gone","dirty","stale1","stale2","refresh1","refresh2","reselect",
                    "two","one","zero","first","other","repeat","draft","retried","returned","suggest0","suggest1",
                    "after0","after1","groups","active","peer","read","expanded","code","list","base","pg1",
                    "pg2","wide","narrow","linequery","lines-on","lines-off","range","range-set",
                    "table-start","table-next","table-edited","table-undo"))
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


def state(picture=False,init=False):
    if not init: focus()
    require(app_windows()=={main},"window-count")
    images=[] if picture else None
    t=call("get_window_state",shot=images,pid=pid,window_id=main,tree_format="elements",
           include_screenshot=True,max_image_dimension=0,max_elements=1000,timeout_ms=5000)
    require(t["pid"]==pid and int(t["window_id"])==main and not t.get("truncated")
            and t.get("elements_complete") is True and t["coordinate_frame"]=="window"
            and type(t["ui_tree_revision"]) is int and t["snapshot_id"] not in seen,"snapshot")
    seen.add(t["snapshot_id"])
    if not init: focus()
    require(t["window_title"].endswith(" — workspace — texzi"),"unexpected-title")
    if picture:
        data=base64.b64decode(images[0],validate=True)
        w,h=t["screenshot_width"],t["screenshot_height"]
        require((w,h)==client()[2:] and w>=800 and h>=520,"geometry")
        rows=[]
        for c0,row in rgb_rows(data,w,h):
            if c0==4:
                row0=bytearray(w*3)
                for channel in range(3):
                    row0[channel::3]=row[channel::4]
                row=row0
            rows.append(bytes(row))
        return t,rows
    return t


def has(tree,*labels):
    return set(labels)<=strings(tree)


def body(tree,text):
    return any(r["role"]=="Button" and r.get("label")==" ".join(text.split())
               for r in tree["elements"])


def pos(tree,line,col):
    return any(f"当前第 {line} 行第 {col} 列，快捷键" in x for x in strings(tree))


def observed(name, pred, timeout=7):
    stage(name+"-wait")
    until=time.monotonic()+timeout
    while True:
        t=state()
        if pred(t):
            passed(name)
            return t
        if time.monotonic()>=until:
            raise Rejected("postcondition")
        time.sleep(.2)


def send(tag,t,method,**args):
    mode="background" if method in ("click","set_value") else "foreground"
    require(tag not in report["actions"] and method in TOOLS and len(report["actions"])<42)
    if method=="press_key":
        require(args["key"] in ("tab","pagedown","right","enter","escape","home","end","up","down"))
    if method=="hotkey":
        require(args["keys"] in (["ctrl","s"],["ctrl","z"],["ctrl","end"],["ctrl","w"]))
    if method=="type_text":
        require(args["text"] in ("L","R","X","Y","#"))
    if method=="set_value":
        require(args["value"] in ("同名.md","draft.md","主动比较文稿","书签 +校订","书签","editor.lineNumbers","大纲层级","3000","4000","*.json","dist/**"))
    require(set(args)<=schema[method].keys())
    if "ui_tree_revision" in schema[method]:
        args["ui_tree_revision"]=t["ui_tree_revision"]
    args.update(pid=pid,window_id=main,delivery_mode=mode)
    require(app_windows()=={main})
    report["actions"][tag]="pending"
    stage(tag+"-dispatch")
    focus()
    reply=call("run_steps",audit=tag,pid=pid,window_id=main,delivery_mode=mode,
               foreground_fallback=False,steps=[dict(tool=method,args=args)])
    require(reply["ok"] and reply["executed"]==1 and reply["steps"][0]["ok"],"action")
    report["actions"][tag]="ack"
    time.sleep(.45)
    focus()
    return state()


def click(tag,t,label):
    allowed={"A","下层",plus,"知道了","命令面板（Spotlight）","主动比较文稿","另一标签",
             "beta.md","重新比较","关闭比较","beta.md（已保存）","alpha.md（已保存）"}
    require(label in ("展开侧边栏","文件夹","保存此目录规则") or label in allowed or label in special or label=="list.md（已保存）")
    rr=[x for x in t["elements"] if x.get("label")==label and x.get("enabled")
        and "invoke" in x.get("actions",[]) and not x.get("offscreen") and
        (label!="beta.md" or x["screenshot_frame"]["w"]>450)]
    if label=="beta.md（未保存）":
        report["dirty-tabs"]=len(rr)
        # Both the tree and the tab can expose the dirty suffix. Bind the
        # actual visible tab in the top strip; never fall back to a row.
        holders={r["parent_index"] for r in t["elements"] if r.get("label")=="关闭此标签"}
        report["candidates"]=[dict(top=r["screenshot_frame"]["y"]<32,
             same_parent=r.get("parent_index") in holders,selected=r.get("selected")==True) for r in rr]
        # An inactive tab only has Invoke in Cua. A matching visible close
        # affordance in the same pane distinguishes it from a tree row.
        rr=[r for r in rr if r.get("parent_index") in holders and not r.get("selected")]
        if len(rr)>1:
            rr=[r for r in rr if 0<=r["screenshot_frame"]["y"]<32]
        report["dirty-strip"]=len(rr)
    require(len(rr)==1,"invoke-target")
    return send(tag,t,"click",element_token=rr[0]["element_token"])


def edit(tag,t,label,value):
    e=one(t,("Edit",),(label,))
    require("set_value" in e["actions"] and not e.get("value") and not e.get("offscreen"))
    t=send(tag,t,"set_value",element_token=e["element_token"],value=value)
    require(one(t,("Edit",),(label,)).get("value")==value,"field-value")
    return t


def naming(t,tag,value):
    require(has(t,plus,"同名.md","取消","新建文件"))
    t=edit(tag+"-name",t,"新建文件",value)
    e=one(t,("Edit",),("新建文件",))
    t,pic=state(True)
    n=one(t,("Edit",),("新建文件",))
    require(n["screenshot_frame"]==e["screenshot_frame"] and n.get("value")==value)
    f=n["screenshot_frame"]
    x,y=f["x"],f["y"]
    require(0<x<300 and 90<y and y+f["h"]<len(pic))
    crop(tag,pic,(x-3,y-3,x+f["w"]+3,y+f["h"]+3))
    require(inventory())
    return send(tag+"-enter",t,"press_key",key="enter")


def enabled(t):
    rr=[x for x in t["elements"] if x.get("label") in (plus,"在 A 中新建文件","在 B 中新建文件")]
    report["buttons"]=dict(found=len(rr),enabled=sum(r.get("enabled")==True for r in rr))
    return len(rr)==3 and all(x.get("enabled")==True for x in rr)


def check_conflict(t):
    t=click("expand-a",t,"A")
    t=click("expand-child",t,"下层")
    require(has(t,"同名.md") and enabled(t))
    for i in (1,2):
        t=click("new"+str(i),t,plus)
        naming(t,("name" if i==1 else "second"),"同名.md")
        stage("dialog"+str(i))
        t,pic=state(True)
        w,h=len(pic[0])//3,len(pic)
        crop("collision" if i==1 else "repeat",pic,(w//2-240,h//2-122,w//2+240,h//2+122))
        report["dialog"+str(i)]=dict(
            ack=has(t,"知道了"), detail=any("目标文件已存在" in x for x in strings(t)),
            title=any("文件操作失败" in x or "保存失败" in x for x in strings(t)),
            buttons=sum(x["role"]=="Button" and x.get("enabled")==True for x in t["elements"]),
            field=has(t,"新建文件"),cancel=has(t,"取消"))
        # FullDescription is not part of the driver's label/value columns.
        # Retain both dialog crops for independent message verification.
        t=observed("rejected"+str(i),lambda t:has(t,"知道了") and not has(t,"取消"))
        require(inventory(),"conflict-wrote")
        t=click("ack"+str(i),t,"知道了")
        t=observed("unlocked"+str(i),lambda t:not has(t,"知道了") and enabled(t) and has(t,"同名.md"))
        t=click("again"+str(i),t,plus)
        require(has(t,"新建文件","取消"))
        if i==1:
            t=naming(t,"valid","draft.md")
            t=observed("created",lambda t:"draft.md" in t["window_title"] and has(t,"draft.md"))
            require((FIX/created).read_bytes() in (b"",b"\xef\xbb\xbf"))
            expected[created]=(FIX/created).read_bytes()
            require(inventory())
            t=send("insert-x",t,"type_text",text="X")
            t,pic=state(True)
            crop("draft",pic,(297,76,615,185))
            report["input"]=dict(visible=body(t,"X"),dirty="●" in t["window_title"],caret=pos(t,1,2))
            require(report["input"]["dirty"],"not-dirty")
            require(report["input"]["visible"] and report["input"]["caret"],"missing-edit")
        else:
            t=send("escape",t,"press_key",key="escape")
            t,pic=state(True)
            crop("retried",pic,(297,76,615,185))
            require(not has(t,"新建文件") and enabled(t) and body(t,"X") and "●" in t["window_title"])
        passed("cycle"+str(i))
    require(inventory())

def writable(t,contents):
    return (t["window_title"].endswith("alpha.md — workspace — texzi") and
            body(t,contents) and not ({"新建文件","关闭比较","命令面板（Spotlight）"} &
            {x.get("label") for x in t["elements"] if x["role"]=="Edit" or x.get("label")=="关闭比较"}))


def frame(tag,expected_body):
    t,pic=state(True)
    require(body(t,expected_body) and "alpha.md" in t["window_title"])
    if tag in ("two","one","zero"):
        area=(321,75,570,290)
    elif tag in ("first","dirty","saved","resaved","gone","other"):
        area=(0,len(pic)-24,200,len(pic))
    else:
        area=(28,57,len(pic[0])//3-25,505)
    return t,crop(tag,pic,area)


def check_compare(t):
    first=original.replace("a3","La3")
    both=first.replace("a8","Ra8")
    require(writable(t,original) and pos(t,3,1))
    t=send("left-insert",t,"type_text",text="L")
    require(writable(t,first) and pos(t,3,2) and "●" in t["window_title"],"first-edit")
    # A real caret move even when consecutive text edits otherwise merge.
    for i in range(1,6):
        t=send("line-"+str(i),t,"press_key",key="down")
        require(pos(t,3+i,2) and writable(t,first),"move")
    t=send("begin",t,"press_key",key="home")
    require(pos(t,8,1) and inventory())
    t=send("right-insert",t,"type_text",text="R")
    require(pos(t,8,2) and writable(t,both) and inventory(),"second-edit")
    t,_=frame("two",both)
    t=click("menu",t,"命令面板（Spotlight）")
    t=edit("filter",t,"命令面板（Spotlight）","主动比较文稿")
    t=click("compare",t,"主动比较文稿")
    t=click("tabs",t,"另一标签")
    t=click("choose",t,"beta.md")
    def open_view(t):
        return (has(t,"交换左右","关闭比较","alpha.md（未保存）","beta.md（已保存）","另一标签")
                and body(t,both) and not has(t,"重新比较"))
    for i,line in enumerate(("外部更新QA207\n","新增QA207B\n"),1):
        require(open_view(t) and inventory(),"peer-view")
        with (FIX/"beta.md").open("ab") as f:
            f.write(line.encode())
        expected["beta.md"]+=line.encode()
        require(inventory())
        t=observed("expired"+str(i),lambda t:has(t,"重新比较","关闭比较"))
        t,_=frame("stale"+str(i),both)
        require(has(t,"重新比较"))
        click("refresh"+str(i),t,"重新比较")
        t=observed("side-by-side"+str(i),open_view)
        t,prev=frame("refresh"+str(i),both)
    t=click("tabs-again",t,"另一标签")
    t=click("choose-again",t,"beta.md")
    require(open_view(t))
    t,now=frame("reselect",both)
    report["visual_equal"]=prev==now
    require(open_view(t))
    t=click("close",t,"关闭比较")
    require(writable(t,both) and inventory())
    for n,content in (("one",first),("zero",original)):
        send("undo-"+n,t,"hotkey",keys=["ctrl","z"])
        t=observed("restored-"+n,lambda s:writable(s,content))
        t,_=frame(n,content)
        require(inventory() and ("●" in t["window_title"])==(n=="one"),"source")
    passed("undo-twice")


def local_clock(t):
    found=set()
    for item in strings(t):
        for x in clock.findall(item):
            if item==x or "alpha.md" in item or "beta.md" in item:
                found.add(x)
    require(len(found)<=1)
    return next(iter(found),None)


def clock_frame(tag,content):
    t,pic=state(True)
    require(body(t,content))
    crop(tag,pic,(0,len(pic)-24,210,len(pic)))
    v=local_clock(t)
    report.setdefault("clock",{})[tag]=dict(displayed=v is not None,dirty="●" in t["window_title"],
        accessible=any(("alpha.md" in x or "beta.md" in x) and " · " in x and
                       ("已保存" in x or "未保存" in x) for x in strings(t)))
    return t,v


def check_receipt(t):
    require(writable(t,original) and pos(t,3,1))
    t,val=clock_frame("first",original)
    require(val is None,"on-open")
    first=original.replace("a3","Xa3")
    second=original.replace("a3","XYa3")
    for n,txt,content in ((1,"X",first),(2,"Y",second)):
        t=send("input"+str(n),t,"type_text",text=txt)
        require(writable(t,content) and "●" in t["window_title"] and inventory(),"receipt-edit")
        if n==1:
            t,_=clock_frame("dirty",content)
        require(local_clock(t) is None)
        before=time.time()
        send("save"+str(n),t,"hotkey",keys=["ctrl","s"])
        t=observed("saved"+str(n),lambda t:writable(t,content) and
                   "●" not in t["window_title"] and guard.read_bytes()==content.encode())
        expected["alpha.md"]=content.encode()
        require(inventory())
        stamp0=time.monotonic()
        t,val=clock_frame("saved" if n==1 else "resaved",content)
        expected_hours={time.strftime("%H:%M:%S",time.localtime(k)) for k in range(int(before)-1,int(time.time())+2)}
        report["clock"][("saved" if n==1 else "resaved")]["matches_local"]=val in expected_hours
        if n==1:
            t=click("to-peer",t,"beta.md（已保存）")
            require("beta.md" in t["window_title"] and body(t,peer))
            t,foreign=clock_frame("other",peer)
            require(foreign is None,"foreign")
            t=click("back",t,"alpha.md（已保存）")
            require(writable(t,content) and pos(t,3,2))
            time.sleep(max(0,stamp0+5-time.monotonic()))
            t=state()
            require(writable(t,content) and pos(t,3,2))
    time.sleep(max(0,stamp0+6-time.monotonic()))
    t=state()
    report["clock"]["renewed"]=bool(val and val==local_clock(t))
    time.sleep(max(0,stamp0+10.5-time.monotonic()))
    t,cleared=clock_frame("gone",second)
    require(cleared is None and writable(t,second) and inventory())
    passed("content")


views=("moderate","compact","outline")
sql="--历史\n-- 历史记录，中文斜体 ABC\nSELECT 1;\nSELECT 2; --ABC历史\n--中文ABC历史\n"
article=("# 一级\n\n## 二级\n\n### 三级\n\n#### 四级\n\n##### 五级\n\n###### 六级\n\n"
         "####### 普通文本\n\n历史记录 ABC *历史记录 ABC*\n")
wrapped=("- 历史记录，中文斜体 ABC "+("文稿内容需要换行。" * 7)+"\n"
         "- 第二条目\n  - 里面条目\n  - 里面次项\n- 第三条目\n\n末段\n")
command="命令面板（Spotlight）"
add_label="添加书签 · 书签 +校订"
go_label="书签 · alpha.md:3 · 校订"
remove_label="移除书签 · alpha.md:3 · 校订"
special=("在 A 中新建文件","beta.md（未保存）","check.sql（已保存）","向右拆分编辑组",
         "文档大纲","设置","收起侧边栏",add_label,go_label,remove_label)


def area(tag,kind="page"):
    time.sleep(.35)
    t,pic=state(True)
    w,h=len(pic[0])//3,len(pic)
    box={"panel":(w//2-270,65,w//2+270,310),"page":(292,74,w-3,h-27),"clock":(0,h-24,215,h),"short":(294,77,w-5,270),
         "wide":(6,74,w-3,h-27),"rail":(w-55,78,w-3,h-30)}[kind]
    crop(tag,pic,box)
    return t


def check_views(t):
    require(inventory())
    t=click("sql",t,"check.sql（已保存）")
    require("check.sql" in t["window_title"] and body(t,sql),"sql-view")
    t=area("code","short")
    report["minimap"]=dict(active=has(t,"缩略图滚动位置"),trigger=has(t,"代码缩略图"))
    passed("code")
    t=click("page",t,"beta.md（已保存）")
    require("beta.md" in t["window_title"] and "●" not in t["window_title"])
    t=area("read")
    report["page"]={k:has(t,k) for k in ("文档大纲","收起编辑器辅助区","展开至层级",
                       "富文本模式","切换到纯文本","缩略图滚动位置")}
    require(inventory())
    if has(t,"文档大纲") and not has(t,"收起编辑器辅助区"):
        t=click("outline",t,"文档大纲")
    t=area("expanded")
    report["outline"]={k:sum(x["role"]=="Button" and x.get("label","").startswith(k)
                        for x in t["elements"]) for k in ("H1","H2","H3","H4","H5","H6","H7")}
    report["levels"]=has(t,"展开至层级")
    require(inventory() and "beta.md" in t["window_title"] and "●" not in t["window_title"])
    passed("view-samples")
    if report["scene"]=="outline":return
    t=click("list",t,"list.md（已保存）")
    require("list.md" in t["window_title"] and "●" not in t["window_title"])
    area("list")
    passed("list-sample")


def check_marks(t):
    require(pos(t,3,1) and writable(t,original))
    def query(tag,text):
        out=click("open"+tag,t,command)
        return edit("search"+tag,out,command,text)
    def mark_status(t):
        return {k:has(t,k) for k in (add_label,go_label,remove_label,"上一处书签","下一处书签",
               "已添加书签","未能保存书签，请检查本地设置。","无法唯一确认书签位置。可从书签列表移除后重新添加。")}
    def marks():
        return json.loads(prefs.read_bytes()).get("readingBookmarks",[])
    t=query("add","书签 +校订")
    report["add"]=mark_status(t)
    t=click("add",t,add_label)
    t=observed("saved-mark",lambda s:writable(s,original) and len(marks())==1)
    mark,=marks()
    require(Path(mark["path"]).samefile(FIX/"alpha.md") and mark["note"]=="校订"
            and mark["place"]["line"]==2 and inventory())
    require("●" not in t["window_title"] and has(t,"alpha.md（已保存）","beta.md（已保存）"))
    t=send("close-alpha",t,"hotkey",keys=["ctrl","w"])
    require("beta.md" in t["window_title"] and not has(t,"alpha.md（已保存）") and body(t,peer))
    passed("closed-mark")
    t=query("goto","书签")
    report["goto"]=mark_status(t)
    t=click("goto",t,go_label)
    t=observed("reopened",lambda s:writable(s,original) and pos(s,3,1))
    require(has(t,"alpha.md（已保存）") and inventory())
    t=area("returned","short")
    t=query("remove","书签")
    t=click("remove",t,remove_label)
    t=observed("removed",lambda s:not marks() and writable(s,original))
    require(inventory() and has(t,"alpha.md（已保存）"))
    passed("bookmark-readback")


def check_links(t):
    require(pos(t,3,6) and writable(t,original))
    typed=original.replace("()","(#)")
    expanded=original.replace("()","(#中文标题)")
    for i,action in enumerate(("escape","enter")):
        require(writable(t,original) and pos(t,3,6))
        t=send("hash"+str(i),t,"type_text",text="#")
        require(writable(t,typed) and pos(t,3,7) and inventory(),"hash-at-caret")
        t=area("suggest"+str(i),"short")
        report["suggest"+str(i)]=dict(exact=has(t,"#中文标题"),matches=sum("#中文标题" in v for v in strings(t)))
        require(has(t,"#中文标题"),"provider-no-item")
        t=send(action,t,"press_key",key=action)
        require(writable(t,typed if i==0 else expanded) and not has(t,"#中文标题")
                and inventory(),"completion-response")
        t=area("after"+str(i),"short")
        t=send("undo-"+str(i),t,"hotkey",keys=["ctrl","z"])
        require(writable(t,original if i==0 else typed) and inventory(),"single-undo")
    passed("typed-accepted-once")


def check_groups(t):
    require(writable(t,original) and inventory())
    t=click("peer",t,"beta.md（已保存）")
    require(body(t,peer) and pos(t,1,1))
    t=send("peer-dirty",t,"type_text",text="Y")
    require(body(t,"Y"+peer) and has(t,"beta.md（未保存）") and inventory())
    t=click("main",t,"alpha.md（已保存）")
    require(writable(t,original) and pos(t,3,1) and has(t,"向右拆分编辑组"))
    t=click("split",t,"向右拆分编辑组")
    t=area("groups")
    def panes(t,text):
        return sum(x["role"]=="Button" and x.get("label")==" ".join(text.split()) for x in t["elements"])
    report["panes"]=panes(t,original)
    require(report["panes"]==2 and writable(t,original) and pos(t,3,1),"split")
    changed=original.replace("a3","Xa3")
    t=send("group-edit",t,"type_text",text="X")
    require(writable(t,changed) and panes(t,changed)==2 and pos(t,3,2) and inventory(),"both-panes")
    t=send("group-save",t,"hotkey",keys=["ctrl","s"])
    t=observed("active-saved",lambda s:writable(s,changed) and local_clock(s)
               and guard.read_bytes()==changed.encode())
    expected["alpha.md"]=changed.encode()
    t=area("active","clock")
    require(local_clock(t) and inventory())
    t=click("dirty-tab",t,"beta.md（未保存）")
    t=area("peer","clock")
    require("beta.md" in t["window_title"] and "●" in t["window_title"] and
            body(t,"Y"+peer) and local_clock(t) is None and inventory(),"dirty-attribution")
    passed("split-dirty-separate")



def check_reflow(t):
    t=click("to-long",t,"beta.md（已保存）")
    require("beta.md" in t["window_title"] and has(t,"富文本模式","收起侧边栏"))
    def inspect(tag,kind):
        t=area(tag,kind)
        require("beta.md" in t["window_title"] and "●" not in t["window_title"] and inventory())
        nums=[]
        for node in t["elements"]:
            s=node.get("label","")
            if node["role"]=="Button" and re.fullmatch("[0-9]{1,3}",s) and not node.get("offscreen"):
                y=node.get("screenshot_frame",{}).get("y",-1)
                if y>=106:
                    nums.append((y,int(s)))
        report.setdefault("lines",{})[tag]=sorted(nums)[:3]
        return t
    t=inspect("base","page")
    for i in (1,2):
        require(has(t,"富文本模式") and "beta.md" in t["window_title"])
        t=send("pg"+str(i),t,"press_key",key="pagedown")
        t=inspect("pg"+str(i),"page")
    t=click("collapse",t,"收起侧边栏")
    require(has(t,"展开侧边栏"))
    time.sleep(.7)
    t=inspect("wide","wide")
    t=click("restore",t,"展开侧边栏")
    require(has(t,"收起侧边栏"))
    time.sleep(.7)
    inspect("narrow","page")
    passed("changed-width-observations")


def check_range(t):
    t=click("range-settings",t,"设置")
    require(has(t,"搜索设置"),"not-settings")
    t=edit("range-query",t,"搜索设置","大纲层级")
    for tag in ("range","range-set"):
        time.sleep(.6)
        t,pic=state(True)
        require(one(t,("Edit",),("搜索设置",)).get("value")=="大纲层级")
        w,h=len(pic[0])//3,len(pic)
        nodes=[n for n in t["elements"] if n.get("label") in ("大纲起始层级","大纲末尾层级","展开至层级")]
        report[tag]=[dict(name=n.get("label"),rect=n.get("screenshot_frame"),enabled=n.get("enabled"),
                       role=n.get("role") if n.get("role") in ("Slider","Button","Group") else "other") for n in nodes]
        crop(tag,pic,(325,82,w-5,min(495,h-30)))
        require(inventory())
    passed("range-observed")


def check_settings(t):
    key="editor.lineNumbers"
    def value():
        return json.loads(prefs.read_bytes())["user"].get(key)
    def field(t):
        return one(t,("Edit",),(command,)).get("value")==key
    require(value() is False and pos(t,3,1))
    t=click("open-query",t,command)
    t=edit("query-lines",t,command,key)
    t=area("linequery","panel")
    require(field(t) and any("显示行号" in s for s in strings(t)),"line-item")
    t=send("next-item",t,"press_key",key="down")
    require(field(t))
    report["toggles"]=[]
    for tag,want in (("on",True),("off",False)):
        t=send("right-"+tag,t,"press_key",key="right")
        t=area("lines-"+tag,"panel")
        report["toggles"].append(dict(expected=want,matched=value() is want,field=field(t)))
        require(value() is want and field(t) and inventory(),"toggle")
    t=send("escape-panel",t,"press_key",key="escape")
    require(writable(t,original) and pos(t,3,1))
    passed("settings-roundtrip")
    t=click("settings-tab",t,"设置")
    require(has(t,"文件夹"))
    report["folder"]=dict(invokable=any(r.get("label")=="文件夹" and "invoke" in r.get("actions",[])
                                     for r in t["elements"]))
    if report["folder"]["invokable"]:
        t=click("folder",t,"文件夹")
        t=state()
        report["folder"].update(roots=sum("workspace" in s for s in strings(t)),
             exclusions=any("排除" in s for s in strings(t)),limit=any("扫描上限" in s for s in strings(t)))
        require(inventory())
        passed("folder-settings-observed")



folders_limit="最大扫描文件数"
folders_glob="排除 glob 规则（每行一条）"
save_folder="保存此目录规则"
def check_folders(t):
    roots=folder_roots()
    def disk():
        return json.loads(prefs.read_bytes()).get("folderDiscovery",{})
    def key(p):
        return str(p).lower()
    def tab(t,path):
        return [x for x in t["elements"] if x.get("label","").replace("/","\\")==str(path)]
    def content(t):
        return tuple(one(t,("Edit",),(k,)).get("value","") for k in (folders_limit,folders_glob))
    def choose(t,i,tag):
        rr=tab(t,roots[i])
        report.setdefault("targets",{})[tag]=dict(total=len(rr),available=sum(r.get("enabled")==True for r in rr),
            invoke=sum("invoke" in x.get("actions",[]) for x in rr),select=sum("select" in x.get("actions",[]) for x in rr),
            in_frame=sum(not x.get("offscreen") for x in rr))
        rr=[r for r in rr if r.get("enabled") and not r.get("offscreen") and
            set(r.get("actions",[])) & {"invoke","select"}]
        require(len(rr)==1,"folder-tab")
        return send(tag,t,"click",element_token=rr[0]["element_token"])
    def set_one(t,idx,value,tag):
        n=one(t,("Edit",),((folders_limit,folders_glob)[idx],))
        require("set_value" in n["actions"] and not n.get("offscreen"))
        t=send(tag,t,"set_value",element_token=n["element_token"],value=value)
        require(content(t)[idx]==value,"rules-update")
        return t
    def checkpair(t,i,original):
        return content(t)==values[i] and disk()==original and inventory()
    t=click("open-settings",t,"设置")
    require(has(t,"文件夹"))
    t=click("choose-folder",t,"文件夹")
    report["folders"]=dict(seen=[len(tab(t,path)) for path in roots],scroll=has(t,"横向滚动文件夹标签"),
        fields=[has(t,k) for k in (folders_limit,folders_glob,save_folder)],strip=has(t,"文件夹设置"))
    require(not disk() and inventory())
    values=[("3000","dist/**"),("4000","*.json")]
    for i in range(2):
        t=choose(t,i,"select"+str(i))
        require(not content(t)[1] and content(t)[0].isdigit() and not disk())
        for j,s in enumerate(values[i]):
            t=set_one(t,j,s,"draft"+str(i)+str(j))
        require(checkpair(t,i,{}),"uncommitted")
    passed("isolated-drafts")
    stored={}
    for i in range(2):
        t=choose(t,i,"reselect"+str(i))
        require(checkpair(t,i,stored),"draft-mix")
        buttons=[r for r in t["elements"] if r.get("label")==save_folder]
        report["save-target"+str(i)]=dict(total=len(buttons),visible=sum(not r.get("offscreen") for r in buttons))
        t=click("save-"+str(i),t,save_folder)
        stored[key(roots[i])]=dict(maxScanFiles=int(values[i][0]),excludeGlobs=[values[i][1]])
        require(disk()==stored and inventory(),"independent-disk")
        passed("persisted"+str(i))
    t=click("editor",t,"alpha.md（已保存）")
    require(writable(t,original))
    t=click("reopen",t,"设置")
    t=click("category",t,"文件夹")
    for i in (0,1):
        t=choose(t,i,"read"+str(i))
        require(checkpair(t,i,stored),"settings-roundtrip")
    passed("two-rules")


def check_table(t):
    def witness(t,tag):
        matches=[]
        for s in strings(t):
            if s.startswith("转到行与列，当前第 "):
                matches.append([int(n) for n in re.findall("[0-9]+",s)])
        report.setdefault("cursor",{})[tag]=matches
        return matches
    def guarded(t):
        return ("beta.md" in t["window_title"] and has(t,"富文本模式") and
                not has(t,"知道了") and not has(t,"取消") and not has(t,"重新比较"))
    t=click("switch-table",t,"beta.md（已保存）")
    require(guarded(t) and inventory())
    t=area("table-start")
    start=witness(t,"original")
    require(len(start)==1 and has(t,"beta.md（已保存）"))
    t=send("next-cell",t,"press_key",key="tab")
    t=area("table-next")
    end=witness(t,"next")
    require(guarded(t) and inventory() and "●" not in t["window_title"] and start!=end and len(end)==1,"table-next")
    t=send("type-x",t,"type_text",text="X")
    t=area("table-edited")
    witness(t,"edit")
    require(guarded(t) and inventory() and "●" in t["window_title"],"table-dirty")
    send("save-cell",t,"hotkey",keys=["ctrl","s"])
    t=observed("cell-saved",lambda t:guarded(t) and "●" not in t["window_title"] and has(t,"beta.md（已保存）"))
    actual=(FIX/"beta.md").read_bytes()
    report["edit-match"]={m:actual==peer.replace("Q10",s).encode() for m,s in
        (("replace","X"),("append","Q10X"),("before","XQ10"))}
    report["edit-sha"]=sha(actual)
    require(any(report["edit-match"].values()),"unexpected-cell")
    expected["beta.md"]=actual
    require(inventory())
    t=send("undo-cell",t,"hotkey",keys=["ctrl","z"])
    t=area("table-undo")
    witness(t,"undo")
    require(guarded(t) and "●" in t["window_title"] and inventory())
    send("save-old",t,"hotkey",keys=["ctrl","s"])
    t=observed("old-saved",lambda t:guarded(t) and "●" not in t["window_title"] and has(t,"beta.md（已保存）"))
    expected["beta.md"]=peer.encode()
    require(inventory())
    passed("table-history")




def exercise(launch_returned):
    global owner_thread
    owner_thread=user.GetWindowThreadProcessId(P(main),None)
    require(owner_thread and pid_of(main)==pid)
    time.sleep(max(0,2.5-(time.monotonic()-launch_returned)))
    stage("restore")
    t=state(init=True)
    require(writable(t,original) and has(t,"beta.md（已保存）") and inventory())
    if user.GetForegroundWindow()!=main:
        report["assisted"]=True
        stage("main-focus-request")
        check_activation(call("bring_to_front",pid=pid,window_id=main),main)
    time.sleep(.75)
    focus()
    t=state()
    require(writable(t,original))
    passed("owned-focus")
    {"conflict":check_conflict, "compare":check_compare, "receipt":check_receipt,
     "moderate":check_views,"compact":check_views,"marks":check_marks,
     "table":check_table,"folders":check_folders,
     "range":check_range,"settings":check_settings,"reflow":check_reflow,"outline":check_views,
     "links":check_links,"groups":check_groups}[report["scene"]](t)
    require(inventory())
    focus()
    passed("scene-complete")



def observe():
    global driver, main, pid, report, schema, process, FIX, guard, prefs
    report = json.loads(REPORT.read_text(encoding="ascii"))
    require(report["stage"] == "driver-sealed")
    scene = os.environ["SCENE"]
    require(scene == report["scene"])
    require(scene in SCENES and report["head"] == HEAD)
    report.update(assisted=False)
    report["observer"] = "warm-tree"
    report["mode"] = "workbench"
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
    work = parent / ("texzi-workbench-" + os.urandom(16).hex())
    work.mkdir(exist_ok=False)
    require(work.resolve(strict=True) == work and not (work.lstat().st_file_attributes & 0x400))
    FIX = work / "workspace"
    guard = FIX / "alpha.md"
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
            expected="background" if tool in ("click","set_value") else "foreground"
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
        stage("launch")
        started = stamp()
        launched = call("launch_app", path=str(GUI), additional_arguments=[], start_minimized=False)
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
            main = window(("alpha.md — workspace — texzi",), initial=launched.get("windows") or ())
            stage("launch-first-state")
            require(child_level==8192,"medium")
            passed("own-window")
            exercise(launch_returned)
        finally:
            try:
                report["inventory"] = inventory()
                report["gui_unchanged"] = sha(GUI.read_bytes()) == report["candidate"]["gui"]
                stage(report["stage"])
            finally:
                kernel.CloseHandle(c.c_void_p(process))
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
                os.environ.get("RUNNER_OS") == "Windows" and
                os.environ.get("GITHUB_REPOSITORY") == REPO and os.environ.get("GITHUB_RUN_ATTEMPT") == "1" and
                os.environ.get("GITHUB_REF") == "refs/heads/codex/v073-workbench-qa" and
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
