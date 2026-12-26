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

import re,struct
P=c.c_void_p
HEAD=os.environ["GITHUB_SHA"]
SCENES=("native-both",)
CPP="124f05ecab1cdbde936c05c72c591646011688140a49dbf4e6592918485116ea"
ZIP = "d8a984cfad3207abab60fdf80e14b9aeefb81f7676d6f71941611efa264abf7c"
EXE = "343d6e7667e2851e3c914c43bbdc9589220c9369e686665595c49f868e185042"
REPO = "AiurArtanis/texzi"
ROOT = Path(os.environ["RUNNER_TEMP"]) / "tx-native"
REPORT = ROOT / "result.json"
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


def build_native():
    # No shell, package installer, network shares or user-supplied paths.
    stage("compile-fixture")
    pf = Path(os.environ["ProgramFiles(x86)"])
    vswhere = pf / "Microsoft Visual Studio/Installer/vswhere.exe"
    kit = pf / "Windows Kits/10"
    src = Path(__file__).with_name("receiver.cpp").resolve(strict=True)
    require(sha(src.read_bytes().replace(b"\r\n",b"\n")) == CPP)
    env = {k:os.environ[k] for k in ("SystemRoot","WINDIR","TEMP","TMP","ProgramFiles","ProgramFiles(x86)")}
    opt = dict(cwd=ROOT, env=env, stderr=subprocess.DEVNULL, timeout=60, check=True)
    discovery = {**env, **{k:os.environ[k] for k in ("ProgramData","ALLUSERSPROFILE","SystemDrive","COMSPEC")}}
    out = subprocess.run([vswhere,"-latest","-products","*","-requires",
                          "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                          "-property","installationPath","-utf8"], stdout=subprocess.PIPE, **{**opt, "env":discovery})
    vs = Path(out.stdout.decode("utf-8-sig").strip())
    roots = [Path(env[k])/"Microsoft Visual Studio" for k in ("ProgramFiles","ProgramFiles(x86)")]
    if not out.stdout.decode("utf-8-sig").strip():
        candidates = [v for base in roots for year in ("18","2022") for edition in
                      ("Enterprise","Professional","Community","BuildTools")
                      if ((v:=base/year/edition)/"VC/Auxiliary/Build/Microsoft.VCToolsVersion.default.txt").is_file()]
        require(len(candidates)==1, "installation-count")
        vs,=candidates
    require(vs.is_absolute() and vs.resolve(strict=True)==vs and vs.parent.parent in roots, "installation-root")
    ver = (vs/"VC/Auxiliary/Build/Microsoft.VCToolsVersion.default.txt").read_text().strip()
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+",ver))
    msvc = vs / "VC/Tools/MSVC" / ver
    sdk = max((p for p in (kit/"Include").iterdir() if re.fullmatch(r"10\.0\.[0-9]+\.0",p.name)
               and (p/"um/Windows.h").is_file() and (kit/"Lib"/p.name/"um/x64/user32.lib").is_file()),
              key=lambda p:int(p.name.split(".")[2]))
    tools = msvc/"bin/Hostx64/x64"
    includes = [msvc/"include",sdk/"um",sdk/"ucrt",sdk/"shared"]
    libs = [msvc/"lib/x64",kit/"Lib"/sdk.name/"um/x64",kit/"Lib"/sdk.name/"ucrt/x64"]
    env["PATH"]=os.pathsep.join(map(str,[tools,Path(env["SystemRoot"])/"System32"]))
    cmd = [tools/"cl.exe","/nologo","/EHsc","/MT","/O2","/std:c++17","/utf-8","/X",
           *("/I"+str(d) for d in includes),src,"/Fe:receiver.exe",
           "/link","/SUBSYSTEM:WINDOWS","/MACHINE:X64",*("/LIBPATH:"+str(d) for d in libs),
           "user32.lib","advapi32.lib","kernel32.lib","gdi32.lib","comctl32.lib"]
    require(all(f.is_dir() and f.resolve()==f for f in [tools,*includes,*libs]),"kit-layout")
    require((tools/"cl.exe").is_file(),"compiler")
    build=subprocess.run(cmd, stdout=subprocess.PIPE, **{**opt,"check":False,"stderr":subprocess.STDOUT})
    if build.returncode:
        code=re.search(rb"\b(?:LNK|C|D)[0-9]{4}\b",build.stdout)
        raise Rejected(code[0].decode("ascii") if code else "build-rejected")
    report["fixture"]=dict(source=CPP,image=sha((ROOT/"receiver.exe").read_bytes()))
    passed("fixture-compiled")


def prepare():
    ROOT.mkdir()
    stage("session")
    require(session(os.getpid()) > 0)
    desktop = user.OpenInputDesktop(0, False, 1)
    require(desktop)
    user.CloseDesktop(c.c_void_p(desktop))
    passed("interactive")
    stage("inputs")
    build_native()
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
    info = {"requested": "foreground", "reported": "unknown", "effect": "unknown"}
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


def call(name, audit=None, **args):
    require(name in ("get_guide", "check_permissions", "launch_app", "list_windows",
                     "get_window_state", "bring_to_front", "run_steps", "end_session"), "unknown-tool")
    if "session" in schema[name]:
        args["session"] = "native-check"
    if name=="bring_to_front":
        require(sensor is None and report.get("source_setup")=="pending" and args["pid"]==origin[0]
                and args["window_id"]==src and not report["actions"], "not-initial-source")
    if name=="run_steps":
        exact=dict(pid=origin[0],window_id=src,delivery_mode="foreground")
        require(audit=="invoke" and report.get("actions")=={"invoke":"pending"}
                and report.get("stable_pair") and report.get("registration")=="ready"
                and sensor and sensor.phase=="call" and args.get("foreground_fallback") is False
                and all(args[k]==v for k,v in exact.items()) and
                args["steps"]==[dict(tool="hotkey",args=dict(**exact,keys=["ctrl","alt","f9"]))])
        require_only("source")
    answer = rpc("tools/call", dict(name=name, arguments=args))
    if name == "run_steps":
        report["step"] = step_receipt(answer.get("structuredContent"))
        if audit:
            report["delivery"][audit] = delivery(answer.get("structuredContent"), args["steps"][0]["tool"])
            report["delivery"][audit]["requested"] = args["delivery_mode"]
    require(not answer.get("isError"))
    if name == "bring_to_front":
        return answer.get("structuredContent")
    if name == "get_guide":
        return
    if "structuredContent" in answer:
        return answer["structuredContent"]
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


def one(tree, roles, names=None):
    matches = [x for x in tree["elements"] if x["role"] in roles and
            (names is None or x.get("label") in names) and x.get("enabled", True)]
    require(matches, "control-missing")
    require(len(matches) == 1, "control-ambiguous")
    row = matches[0]
    require(not row.get("is_password"), "sensitive-control")
    require(row["element_token"].startswith(tree["snapshot_id"] + ":"), "stale-token")
    return row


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


def active(hwnd, who, handle, focus):
    info = eligible_window(hwnd, who, handle)
    require(info.active == hwnd, "wrong-active-window")
    require(info.focus == focus, "wrong-focus")
    require(user.GetForegroundWindow() == hwnd, "not-foreground")


# Sample foreground classes during the call too. No hooks, titles, foreign
# identifiers or polling of other controls. Samples do not prove causation.
from threading import Thread, Event


class Switch:
    def __init__(self, source, label):
        self.source = source
        self.label = label
        self.phase = "pre"
        self.start = None
        self.marks = report.setdefault("observed_ms", {})[label] = {}
        self.setup()

    def mark(self, what):
        if self.start is not None:
            self.marks.setdefault(what, round(1000 * (time.monotonic() - self.start), 1))

    def setup(self):
        self.log = []
        self.done = Event()
        self.worker = Thread(target=self.watch, daemon=True)

    def sample(self):
        when = self.phase
        front = user.GetForegroundWindow()
        if front == self.source:
            kind = "source"
        elif not front:
            kind = "null"
        elif front == main:
            kind=main
            self.mark("first_receiver")
        else:
            kind="other"
        self.log.append((when, kind))

    def watch(self):
        while not self.done.wait(.005):
            self.sample()

    def __enter__(self):
        global sensor
        sensor = self
        self.sample()
        self.worker.start()
        return self

    def __exit__(self, *exc):
        global sensor
        self.done.set()
        self.worker.join(1)
        self.sample()
        sensor = None
        labels = []
        for phase, item in self.log:
            value = ("receiver" if item == main else "other") if type(item) is int else item
            if labels and labels[-1][:2] == [phase, value]:
                labels[-1][2] += 1
            else:
                labels.append([phase, value, 1])
        report.setdefault("switch", {})[self.label] = labels[:64]
        require(len(labels) <= 64 and not self.worker.is_alive(), "switch-unknown")


sensor = None


def require_only(*allowed):
    if sensor:
        require(all(k in allowed for _, k in sensor.log), "foreign-or-lost-focus")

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


def direct_transition(history, receiver, final=False):
    # Permit a null transition between windows, never an intervening window
    # or a return to the source after any observed receiver foreground.
    items = [value for _, value in history]
    require(items and items[0] == "source" and all(
        item in ("source", "null", receiver) for item in items), "foreign-or-lost-focus")
    if receiver in items:
        require(all(item == receiver for item in items[items.index(receiver):]), "handoff-lost")
    if final:
        require(items[-1] == receiver, "no-receiver-foreground")


def class_name(hwnd):
    name = c.create_unicode_buffer(48)
    require(user.GetClassNameW(c.c_void_p(hwnd), name, len(name)))
    return name.value


def classic(owner, hwnd, focused):
    who, handle, edit = owner
    live(handle, who)
    w, e = c.c_void_p(hwnd), c.c_void_p(edit)
    for item in (w, e):
        actual = wt.DWORD()
        thread = user.GetWindowThreadProcessId(item, c.byref(actual))
        require(thread and actual.value == who and same_desktop(thread)
                and user.IsWindowVisible(item) and user.IsWindowEnabled(item))
    require(class_name(hwnd) == "TXHostedSource" and user.GetDlgItem(w, 15) == edit
            and class_name(edit) == "Edit" and user.GetParent(e) == hwnd
            and user.GetDlgCtrlID(e) == 15 and user.IsWindowUnicode(e))
    style = user.GetWindowLongW(e, -16)
    require(style & 4 and not (style & (0x800 | 0x20)))
    if focused:
        active(hwnd, who, handle, edit)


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


def hotkey_contract(schema):
    chord = schema.get("hotkey", {})
    batch = schema.get("run_steps", {})
    keys = chord.get("keys", {})
    items = keys.get("items", {})
    step = batch.get("steps", {}).get("items", {}).get("properties", {})
    return {
        "addressed": {"pid", "window_id"} <= chord.keys(),
        "keys": keys.get("type") == "array" and items.get("type") == "string"
                and ("enum" not in items or {"ctrl", "alt", "f9"} <= set(items["enum"])),
        "foreground": "foreground" in chord.get("delivery_mode", {}).get("enum", []),
        "batch": {"pid", "window_id", "foreground_fallback"} <= batch.keys()
                 and "foreground" in batch.get("delivery_mode", {}).get("enum", []),
        "step": "hotkey" in step.get("tool", {}).get("enum", []),
    }


def only_window(owner, handle, expected=None):
    live(handle, owner)
    out = call("list_windows", pid=owner, on_screen_only=True)
    rows = out if isinstance(out,list) else out["windows"]
    require(len(rows)==1, "count")
    h = int(rows[0]["window_id"])
    require(h and (expected is None or h==expected) and pid_of(h,owner)==owner,"different-window")
    eligible_window(h,owner,handle)
    w=P(h)
    require(user.GetAncestor(w,2)==h and not user.GetWindow(w,4) and not user.IsIconic(w))
    kernel.SetLastError(0)
    style = user.GetWindowLongW(w,-20)
    require((style or not kernel.GetLastError()) and not style & 8, "topmost")
    return h,rows[0].get("title",rows[0].get("window_title",""))


def own_start(image, kind, account, handles):
    stage(kind+"-launch")
    require(image.is_absolute() and image.is_file() and image.resolve(strict=True)==image)
    digest=sha(image.read_bytes())
    require(image.name==kind+".exe" and digest==report["fixture"]["image"])
    if kind=="source":report["source_image"]=digest
    started=stamp()
    launch=call("launch_app",path=str(image),additional_arguments=[],start_minimized=False)
    process_id=launch["pid"]
    require(type(process_id) is int and process_id>0 and session(process_id)==session(driver.pid))
    h=kernel.OpenProcess(0x101000,False,process_id)
    require(h)
    handles.append(h)
    time.sleep(.12)
    pin(h,started)
    own_image(h,image)
    require(sha(image.read_bytes())==digest and identity(h)==(8192,account),"identity")
    time.sleep(3.25)
    w,title=only_window(process_id,h)
    if kind=="receiver":
        require(title=="NF waiting" and class_name(w)=="TXHostedNativeBaseline","receiver-not-ready")
    else:
        require(title=="NF waiting" and class_name(w)=="TXHostedSource","source-fixture")
    passed(kind+"-identity")
    return process_id,h,w


def born(h):
    a,b,d,e=[c.c_ulonglong() for _ in range(4)]
    require(kernel.GetProcessTimes(P(h),c.byref(a),c.byref(b),c.byref(d),c.byref(e)))
    return a.value


def verify_origin():
    who,h,edit=origin
    classic(origin,src,True)
    _,title=only_window(who,h,src)
    require(title==("NF final" if report.get("association_cleared") else
                    "NF ready" if report.get("source_bound") else "NF waiting"),"source-state")
    tree=call("get_window_state",pid=who,window_id=src,tree_format="elements",
              include_screenshot=False,max_elements=1000,timeout_ms=4000)
    require(int(tree["window_id"])==src and tree["pid"]==who and not tree.get("truncated")
            and tree.get("elements_complete",True))
    row=one(tree,("Edit",))
    require(not row.get("offscreen"))
    for code in (0x000E,0x00B0):
        classic(origin,src,True)
        value=c.c_size_t()
        require(user.SendMessageTimeoutW(P(edit),code,0,0,2,100,c.byref(value)) and value.value==0,"edit-nonempty")
    classic(origin,src,True)


def receiver_label():
    h,title=only_window(pid,process,main)
    require(class_name(h)=="TXHostedNativeBaseline")
    require(re.fullmatch(r"NF (waiting|ready|conflict|rejected|mismatch|invalid|unbound|final|no-marker)",title),"unknown-state")
    return title[3:]


def source_label():
    who,h,_=origin
    w,title=only_window(who,h,src)
    require(class_name(w)=="TXHostedSource" and title in ("NF waiting","NF ready","NF final"),"source-state")
    return title[3:]


def armed():
    label=receiver_label()
    if label=="waiting":return False
    report["registration"]=label if label in ("ready","conflict","rejected","mismatch","invalid","unbound") else "unexpected"
    require(label=="ready","registration-failed")
    report["unique_association"]=True
    report["association_readback"]=True
    return True


def send_once(pair_at):
    require(report["registration"]=="ready" and report["actions"]=={} and sensor is not None)
    require(armed())
    verify_origin()
    require_only("source")
    report["actions"]["invoke"]="pending"
    stage("invoke")
    args=dict(pid=origin[0],window_id=src,delivery_mode="foreground")
    steps=[dict(tool="hotkey",args=dict(**args,keys=["ctrl","alt","f9"]))]
    eligible_window(main,pid,process)
    require(armed() and source_label()=="ready")
    classic(origin,src,True)
    require(0<=kernel.GetTickCount64()-pair_at<2000,"association-age")
    sensor.start=time.monotonic()
    sensor.phase="call"
    sensor.sample()
    require_only("source")
    sensor.boundary=qpc()
    try:
        result=call("run_steps",audit="invoke",**args,foreground_fallback=False,steps=steps)
    except Rejected:
        # On a structured one-step action failure only, the original call stays
        # unconfirmed. Observe the fixture's own message order. Never act again.
        step=report.get("step",{})
        if (step.get("reply")=="structured" and step.get("executed")==1
            and step.get("failed")=="first" and step.get("phase")=="action" and step.get("ok") is False):
            sensor.mark("driver_return")
            sensor.phase="after"
            sensor.sample()
            try:
                direct_transition(sensor.log,main,True)
                live(origin[1],origin[0])
                eligible_window(main,pid,process)
                watch_result()
                report["post_read"]="completed"
            except Exception:
                report["post_read"]="stopped"
                if "native" not in report:
                    try:
                        direct_transition(sensor.log,main,True)
                        report["native"]=wait_for(final_marker,6)
                    except Exception:
                        pass
            report["stage"]="invoke"
        raise
    sensor.mark("driver_return")
    sensor.phase="after"
    sensor.sample()
    require(result.get("ok") is True and result.get("executed")==1 and
            report["delivery"]["invoke"]["reported"]=="send-input","unconfirmed")
    report["actions"]["invoke"]="ack"
    passed("single-hotkey")


EVENTS=('source.root.SC_HOTKEY', 'source.edit.SC_HOTKEY', 'source.root.WM_KILLFOCUS', 'source.edit.WM_KILLFOCUS', 'receiver.SC_HOTKEY', 'receiver.WM_ACTIVATEAPP', 'receiver.WM_WINDOWPOSCHANGING', 'receiver.WM_NCACTIVATE', 'receiver.WM_ACTIVATE', 'receiver.WM_SETFOCUS')

def qpc():
    stamp=c.c_longlong()
    require(kernel.QueryPerformanceCounter(c.byref(stamp)) and stamp.value>0,"clock")
    return stamp.value


def decode(raw,offset,boundary,now):
    require(len(raw)==160 and offset in (0,4) and now>boundary>0,"marker-length")
    facts={}
    for i,(stamp,fg,active,focus,caret,point,relation,kind,reserved) in enumerate(struct.iter_unpack("<q8B",raw)):
        if not stamp:
            require(not any((fg,active,focus,caret,point,relation,kind,reserved)),"missing-slot")
            continue
        require((i<4)==(offset==0) and 0<stamp<=now and fg<=3 and not reserved,"slot")
        require((active==focus==caret==0 or all(v in (1,2) for v in (active,focus,caret))) and
                point<=2 and (not point or caret==1),"geometry")
        require(relation in ((1,2) if i in (0,1,4,5,8) else (0,)) and
                kind in ((1,2) if i==8 else (0,)),"link")
        tri=("unknown","same","different")
        row=dict(front=("null","source","receiver","other")[fg],source_active=tri[active],
                 edit_focus=tri[focus],edit_caret=tri[caret],caret_geometry=tri[point],
                 phase="pre" if stamp<=boundary else "after-call-start")
        if i in (0,1,4):row["target_receiver"]=relation==1
        if i==5:row["previous_source_thread"]=relation==1
        if i==8:row.update(previous_source_window=relation==1,activation="active" if kind==1 else "click")
        facts[EVENTS[i]]=(stamp,row)
    return facts


def event_file(exe):
    file=exe.with_suffix(".exe.pair.events")
    require(file.is_file() and file.resolve(strict=True)==file and
            not (file.lstat().st_file_attributes&0x400) and file.stat().st_size==160,"missing-marker")
    return file.read_bytes()


def final_marker():
    classic(origin,src,False)
    state=receiver_label()
    a=source_label()
    sensor.sample()
    direct_transition(sensor.log,main)
    require(state in ("ready","final") and a in ("ready","final"),"marker-state")
    if (state,a)!=("final","final"):return False
    report["association_cleared"]=True
    now=qpc()
    facts=decode(event_file(source),0,sensor.boundary,now)
    facts.update(decode(event_file(receiver),4,sensor.boundary,now))
    order=sorted(set(t for t,_ in facts.values()))
    # Equal ticks are a tie. Neighboring ticks on different cores can be
    # ambiguous as well. No absolute counters or raw slots leave this VM.
    items={k:dict(facts[k][1],rank=order.index(facts[k][0])+1) for k in EVENTS if k in facts}
    sc={k:("observed" if k in items else "not-observed") for k in EVENTS if k.endswith("SC_HOTKEY")}
    return dict(events=items,sc=sc,dual=True,
                adjacent_ticks=any(b-a<=1 for a,b in zip(order,order[1:])))


def watch_result():
    stats=report["handoff"]=dict(samples=0,source=0,stable=0,
        receiver_foreground=0,receiver_active=0,receiver_focus=0)
    while time.monotonic()<sensor.start+3.0:
        live(origin[1],origin[0])
        info=eligible_window(main,pid,process)
        front=user.GetForegroundWindow()
        sensor.sample()
        direct_transition(sensor.log,main)
        stats["samples"]+=1
        stats["receiver_foreground"]+=int(front==main)
        stats["receiver_active"]+=int(info.active==main)
        stats["receiver_focus"]+=int(info.focus==main)
        if front==main and info.active==info.focus==main:
            stats["stable"]+=1
            if stats["stable"]==3:
                active(main,pid,process,main)
                require(time.monotonic()<sensor.start+3.0,"late-focus")
                sensor.mark("stable")
                report["natural_focus"]=True
                break
        else:
            require(not stats["stable"] and front in (None,src,main),"focus-lost")
            stats["source"]+=int(front==src)
        time.sleep(.06)
    if not report["natural_focus"]:sensor.mark("deadline")
    native=report["native"]=wait_for(final_marker,6)
    if not report["natural_focus"] and stats["samples"]==stats["source"] and all(v=="source" for _,v in sensor.log):
        verify_origin()
        require_only("source")
        report["unchanged_source"]=True
    stage("observation")
    require(report["natural_focus"],"no-receiver-focus")
    facts=native["events"]
    require(facts.get(EVENTS[8],{}).get("activation")=="active" and EVENTS[9] in facts and
            all(facts.get(EVENTS[i],{}).get("phase")=="after-call-start" for i in (3,8,9)) and
            all(v.get("target_receiver",True) and v["front"]!="other" for v in facts.values()),"receiver-events")
    active(main,pid,process,main)
    direct_transition(sensor.log,main,True)

def run_pair(work, system, account, runner, controller, caps):
    global origin,src,main,pid,process,receiver,source
    receiver=work/"receiver.exe"
    source=work/"source.exe"
    for image in (receiver,source):
        with image.open("xb") as f:f.write((ROOT/"receiver.exe").read_bytes())
        require(sha(image.read_bytes())==report["fixture"]["image"])
    handles=[]
    main=0
    try:
        who,h,src=own_start(source,"source",account,handles)
        eligible(runner,controller,8192,caps)
        edit=user.GetDlgItem(P(src),15)
        require(edit)
        origin=(who,h,edit)
        classic(origin,src,False)
        report["source_setup"]="already-front"
        if user.GetForegroundWindow()!=src:
            require({"pid","window_id"}<=schema["bring_to_front"].keys())
            report["source_setup"]="pending"
            classic(origin,src,False)
            check_activation(call("bring_to_front",pid=who,window_id=src),src,field="initial_source")
            report["source_setup"]="requested"
        stage("source-initial")
        begin=time.monotonic()
        while True:
            classic(origin,src,False)
            info=eligible_window(src,who,h)
            require(info.active==src and user.GetForegroundWindow()==src,"source-changed")
            if info.focus==edit:break
            require(info.focus in (None,src) and time.monotonic()-begin<1.25,"source-focus")
            time.sleep(.045)
        verify_origin()
        passed("source-empty")
        with Switch(src,"invoke") as tap:
            pid,process,main=own_start(receiver,"receiver",account,handles)
            require(pid!=who and src!=main and process!=h)
            require_only("source")
            verify_origin()
            stage("stable-pair")
            begin=time.monotonic()
            while time.monotonic()-begin<3.05:
                classic(origin,src,True)
                eligible_window(main,pid,process)
                require_only("source")
                time.sleep(.075)
            require(receiver_label()=="waiting")
            verify_origin()
            require_only("source")
            report["stable_pair"]=True
            stage("register")
            # This private record exists only in the new VM fixture. It
            # contains no text, never leaves the VM and is never uploaded.
            pair_at=kernel.GetTickCount64()
            data=struct.pack("<8Q",pid,born(process),main,who,born(h),src,edit,pair_at)
            for image in (source,receiver):
                pair=image.with_suffix(".exe.pair")
                pending=image.with_suffix(".exe.pending")
                with pending.open("xb") as f:f.write(data)
                pending.rename(pair)
                if image==source:
                    wait_for(lambda:source_label()=="ready",1.2)
                    report["source_bound"]=True
                    require_only("source")
                    classic(origin,src,True)
                    require(0<=kernel.GetTickCount64()-pair_at<1200,"bind-late")
            wait_for(armed,2.5)
            require_only("source")
            passed("registered")
            send_once(pair_at)
            watch_result()
        direct_transition(tap.log,main,True)
        passed("native-both")
    finally:
        for handle in handles:kernel.CloseHandle(P(handle))


def observe():
    global driver, report, schema
    report = json.loads(REPORT.read_text(encoding="ascii"))
    require(report["stage"] == "driver-sealed")
    scene = os.environ["SCENE"]
    require(scene == report["scene"])
    require(scene in SCENES and report["head"] == HEAD)
    report.update(assisted=False, natural_focus=False)
    report["observer"] = "warm-tree"
    report["mode"] = "native-both"
    report["actions"] = {}
    report["delivery"] = {}
    report["scene"] = scene
    stage("preflight")
    binary, = DRIVER.rglob("cua-driver.exe")
    require(sha(binary.read_bytes())==EXE and report["fixture"]["source"]==CPP)
    require(session(os.getpid()) > 0)
    # The hosted job, sealed inputs and output stay in RUNNER_TEMP.
    # Give the ordinary Medium app a fresh user-temp data root. No
    # chmod, ACL adjustment, impersonation or pre-existing profile data.
    stage("fresh-user-temp")
    parent = Path(os.environ["LOCALAPPDATA"]) / "Temp"
    require(parent.is_absolute() and parent.is_dir() and parent.resolve(strict=True) == parent)
    work = parent / ("texzi-164-" + os.urandom(16).hex())
    work.mkdir(exist_ok=False)
    require(work.resolve(strict=True) == work and not (work.lstat().st_file_attributes & 0x400))
    FIX = work / "Fixture"
    report["data_root"] = "fresh-user-temp"
    FIX.mkdir()
    # Only the private fixture created below is used.
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "COMSPEC", "USERPROFILE",
                                       "ProgramFiles", "ProgramData", "TEMP", "TMP") if k in os.environ}
    # Cua 0.73.7 check_permissions queries its own token through the
    # system powershell.exe. Do not import the runner's unrestricted PATH.
    env["TX_HOSTED_NF"]="1"
    stage("permissions-helper")
    system = Path(env["SystemRoot"]) / "System32"
    helper = system / "WindowsPowerShell" / "v1.0"
    require((helper / "powershell.exe").is_file())
    env["PATH"] = os.pathsep.join((str(system), str(helper)))
    for key in ("APPDATA", "LOCALAPPDATA"):
        (work / key).mkdir()
        env[key] = str(work / key)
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
        stage("hotkey-contract")
        report["hotkey_contract"] = hotkey_contract(schema)
        require(all(report["hotkey_contract"].values()), "unsupported-hotkey")
        tools = set(schema)
        require({"check_permissions", "launch_app", "get_window_state", "list_windows",
                 "run_steps", "hotkey"} <= tools)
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
        run_pair(work,system,runner_user,runner_level,driver_level,caps)
    finally:
        if driver.poll() is None and "end_session" in globals().get("schema", {}):
            call("end_session", session="native-check")
        driver.stdin.close()
        driver.wait(timeout=8)
    require(report["actions"]=={"invoke":"ack"} and not report["assisted"] and report["natural_focus"])
    report["passed"] = True
    stage("complete")


if __name__ == "__main__":
    try:
        require(re.fullmatch("[0-9a-f]{40}",HEAD) and HEAD != "0"*40 and os.environ.get("SCENE") in SCENES and
                os.environ.get("RUNNER_OS") == "Windows" and
                os.environ.get("GITHUB_REPOSITORY") == REPO and os.environ.get("GITHUB_RUN_ATTEMPT") == "1" and
                os.environ.get("GITHUB_REF") == "refs/heads/codex/v073-qa" and
                os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and
                os.environ.get("RUNNER_ENVIRONMENT_CHECK") == "github-hosted" and
                os.environ.get("RUNNER_ARCH") == "X64" and c.sizeof(c.c_void_p) == 8)
        user, kernel = c.windll.user32, c.windll.kernel32
        for fn in (user.GetForegroundWindow, user.OpenInputDesktop, user.GetThreadDesktop, user.GetProcessWindowStation,
                   user.GetAncestor, user.GetWindow, user.GetParent, user.GetDlgItem, kernel.OpenProcess):
            fn.restype = c.c_void_p
        kernel.GetTickCount64.restype=c.c_ulonglong
        {"prepare": prepare, "observe": observe}[sys.argv[1]]()
    except Exception as exc:
        if REPORT.exists():
            report["failure"] = failure(exc)
            report["error"] = "timeout" if isinstance(exc, (TimeoutError, subprocess.TimeoutExpired)) else "unverified"
            report["passed"] = False
            stage(report.get("stage", "preflight"))
        sys.exit(1)
