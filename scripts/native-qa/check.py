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

HEAD = "2c746bc189d46538e5bb4ee502723a5e976b9ce0"
TREE = "bed78149318f956a663f4fe5b45f08829e9911f1"
SCENES = ("old-region",)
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
        "run_id": "51925894971",
        "attempt": "1",
        "artifact": "17903672830",
        "job": "160543678209",
        "bytes": 26665896,
        "merge_sha": "403bc6057bac2ab9a189ebbbce39e90b0fde1083",
        "envelope": "380b5cd788ec285d92272fe922f9cda924489766e4ea13f0d885f151b28976a8",
        "portable": "6ec5f5b41b9c2f3d9c33192e8c69287d94ff0601c3d666c076ef0f12c2a90e8f",
        "gui": "745b7cf47f99efabfd5913034af483d27012420ada226f2f06d8586e8f795cca",
        "cli": "9724c226e793955dfa856ac880f7b7bc48d6b14f7b7f44a6281dc82a34f93b01"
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
    require(run["head_branch"] == branch and run["check_suite_id"] == 140362678834)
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


def call(name, audit=None, **args):
    require(name in ("get_guide", "check_permissions", "launch_app", "list_windows",
                     "get_window_state", "run_steps", "end_session"), "unknown-tool")
    if "session" in schema[name]:
        args["session"] = "native-check"
    if name=="run_steps":
        require(args.get("foreground_fallback") is False and args["delivery_mode"]=="background")
        step,=args["steps"]
        require(step["tool"]=="click" and set(step["args"])=={"pid","window_id","delivery_mode","element_token"})
        require(all(a["pid"]==pid and a["window_id"]==main and a["delivery_mode"]=="background"
                    for a in (args,step["args"])) and report["actions"]=={"open":"pending"})
    if name=="get_window_state":require(args["pid"]==pid and args["include_screenshot"] is False)
    if name=="list_windows":require(args["pid"]==pid)
    answer = rpc("tools/call", dict(name=name, arguments=args))
    if name == "run_steps":
        report["step"] = step_receipt(answer.get("structuredContent"))
        if audit:
            report["delivery"][audit] = delivery(answer.get("structuredContent"), args["steps"][0]["tool"])
            report["delivery"][audit]["requested"] = args["delivery_mode"]
    require(not answer.get("isError"))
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


def window(titles, owner=None, initial=()):
    def select(rows):
        found = []
        for row in rows:
            hwnd = int(row["window_id"])
            title = row.get("title", row.get("window_title", ""))
            if not (title in titles if titles else "guard.md" in title and "texzi" in title.lower()):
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


def state(hwnd, who=None):
    who = who or pid
    require(pid_of(hwnd, who) == who)
    result = call("get_window_state", pid=who, window_id=hwnd, tree_format="elements",
                  include_screenshot=False, max_image_dimension=0, max_elements=1000, timeout_ms=4000)
    require(result["pid"] == who and int(result["window_id"]) == hwnd)
    require(not result.get("truncated") and result.get("elements_complete", True))
    return result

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

from ctypes import wintypes as wt

ORIGINAL = "左🧭右乙"
P=c.c_void_p
guard = FIX / "guard.md"
prefs = ROOT / "LOCALAPPDATA/texzi/settings.json"
sent = set()


def fixture():
    guard.write_bytes(ORIGINAL.encode())
    recovery = prefs.parent / "recovery"
    recovery.mkdir(parents=True)
    prefs.write_text(json.dumps(dict(version=1, folders={}, user={
        "updates.checkOnStartup": False,
        "appearance.theme": "light", "appearance.uiLanguage": "zh-CN",
        "markdown.defaultView": "rich", "files.autoSave": "off",
        "workbench.layout": "modern"})), encoding="ascii")
    require(str(guard).isascii())
    tab = dict(id=1, path=list(map(ord, str(guard))), draft=None, blank=None,
               view=dict(rich=True, selection=[[[7, 7]], 0]))
    data = dict(version=1, folder=list(map(ord, str(FIX))), active=1, tabs=[tab],
                sidebar=True, sidebar_width=240, split=None)
    (recovery / "900000001.json").write_text(json.dumps(data), encoding="ascii")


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


def content(tree, text, column):
    words = strings(tree)
    report["body_checks"] = {
        "fixture": "guard.md" in tree["window_title"],
        "line": text + " 源码第 1 行" in words,
        "caret": f"转到行与列，当前第 1 行第 {column} 列，快捷键 Ctrl+G" in words,
    }
    return all(report["body_checks"].values())

def app_windows():
    live(process, pid)
    reply = call("list_windows", pid=pid, on_screen_only=True)
    rows = reply if isinstance(reply, list) else reply["windows"]
    visible = [int(r["window_id"]) for r in rows]
    require(len(visible) == len(set(visible)) and all(pid_of(h) == pid for h in visible))
    return set(visible)

def native_key(hwnd):
    eligible_window(hwnd, pid, process)
    eligible_window(main, pid, process)
    thread = user.GetWindowThreadProcessId(P(hwnd), None)
    require(hwnd != main and thread and thread == user.GetWindowThreadProcessId(P(main), None)
            and user.GetAncestor(P(hwnd), 2) == hwnd and user.GetWindow(P(hwnd), 4) == main
            and not user.IsIconic(P(hwnd)), "draft-native")
    return hwnd, thread

def same_native(draft):
    require(native_key(draft) == draft_key, "replaced-draft")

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

def warm(launch_returned):
    # WINDOWS.md: launch_app may restore the old foreground every 100 ms
    # for 3 s. Use the existing origin-ready budget, not a longer focus wait.
    stage("origin-ready")
    stats = report["origin_ready"] = {"samples": 0, "stable": 0, "restore_elapsed": False}
    previous = None
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        live(process, pid)
        tree = state(main)
        live(process, pid)
        stats["samples"] += 1
        if content(tree, ORIGINAL, 3):
            require(guard.read_bytes() == ORIGINAL.encode(), "origin-bytes")
            bounds = tree["window_bounds"]
            require(bounds["width"] > 0 and bounds["height"] > 0, "origin-bounds")
            current = (bounds, tree["window_title"], tree["ui_tree_revision"])
            stats["stable"] = stats["stable"] + 1 if current == previous else 1
            previous = current
        else:
            require(previous is None, "origin-changed")
        now = time.monotonic()
        stats["restore_elapsed"] = now - launch_returned >= 3.1
        if stats["restore_elapsed"] and stats["stable"] >= 3 and now < deadline:
            break
        time.sleep(min(.25, max(0, deadline - now)))
    else:
        require(False, "origin-unstable")

def sidebar_blitz(tree):
    # The top bar may share the accessible name. Only admit the single
    # visible button in the settings icon's column on the left rail.
    settings = one(tree, ("Button",), ("设置",))
    s = settings["frame"]
    require(not settings.get("offscreen") and 0 <= s["x"]-tree["window_bounds"]["x"] < 2*s["w"] and s["w"] > 0)
    matches = []
    for row in tree["elements"]:
        if row["role"] != "Button" or row.get("label") != "闪写" or row.get("offscreen"):
            continue
        f = row["frame"]
        if (abs(f["x"] - s["x"]) <= 1 and abs(f["w"] - s["w"]) <= 1
                and abs(f["h"] - s["h"]) <= 1 and f["h"] > 0
                and f["y"] - tree["window_bounds"]["y"] >= 2 * f["h"] and f["y"] + f["h"] <= s["y"]):
            matches.append(row)
    require(len(matches) == 1, "sidebar-ambiguous")
    button = matches[0]
    require(button.get("enabled") is True and button.get("actions") == ["invoke"] and
            button["element_token"].startswith(tree["snapshot_id"] + ":"), "sidebar-token")
    return button


def actual_kernel():
    class Version(c.Structure):
        _fields_=[(k,wt.DWORD) for k in ("size","major","minor","build","platform")]+[
                  ("csd",wt.WCHAR*128),("sp",wt.WORD),("minor_sp",wt.WORD),("suite",wt.WORD),
                  ("product",wt.BYTE),("reserved",wt.BYTE)]
    v=Version()
    v.size=c.sizeof(v)
    require(c.windll.ntdll.RtlGetVersion(c.byref(v))==0,"os-query")
    report["os"]=[v.major,v.minor,v.build,v.product]
    require(report["os"]==[10,0,20348,3],"server-version")
    passed("server-20348")


def inspect_region(hwnd):
    # No SetWindowRgn or changes to DPI awareness. Only caller-owned GDI regions.
    h=P(hwnd)
    dpi=user.GetDpiForWindow(h)
    r,b,box,other=wt.RECT(),wt.RECT(),wt.RECT(),wt.RECT()
    p=wt.POINT()
    require(48<=dpi<=960 and user.GetWindowRect(h,c.byref(r)) and
            user.GetClientRect(h,c.byref(b)) and user.ClientToScreen(h,c.byref(p)),"geometry")
    ww,wh=r.right-r.left,r.bottom-r.top
    w,height=b.right-b.left,b.bottom-b.top
    x,y=p.x-r.left,p.y-r.top
    d=(24*dpi+48)//96
    require(2*d<w<=ww<=32768 and 2*d<height<=wh<=32768,"client-size")
    out=dict(dpi=dpi,window=[ww,wh],client=[w,height],diameter=d)
    g=c.windll.gdi32
    for fun in (g.CreateRectRgn,g.CreateRoundRectRgn):fun.restype=P
    owned=[]
    def own(region):
        require(region,"region-alloc")
        owned.append(P(region))
        return owned[-1]
    try:
        region=own(g.CreateRectRgn(0,0,0,0))
        status=user.GetWindowRgn(h,region)
        boxed=user.GetWindowRgnBox(h,c.byref(box))
        names={0:"no-region-or-error",1:"empty",2:"rectangle",3:"complex"}
        require(status in names and boxed in names,"region-code")
        out.update(region=names[status],direct_box=names[boxed])
        if status not in (2,3):return out
        copied=g.GetRgnBox(region,c.byref(other))
        def xywh(a):return (a.left,a.top,a.right-a.left,a.bottom-a.top)
        out.update(copied_box_same=boxed==copied==status and xywh(box)==xywh(other),
                   client_box=xywh(other)==(x,y,w,height),size=list(xywh(other)[2:]))
        def inside(a,b):return bool(g.PtInRegion(region,x+a,y+b))
        x1,y1=w-1,height-1
        out["corners_out"]=[not inside(a,b) for a,b in ((0,0),(x1,0),(0,y1),(x1,y1))]
        out["edges_in"]=[inside(a,b) for a,b in ((w//2,0),(x1,height//2),(w//2,y1),(0,height//2))]
        out["center_in"]=inside(w//2,height//2)
        # Measure the first included edge pixel from each corner, along each axis.
        edges=[]
        for i,j in ((0,0),(x1,0),(0,y1),(x1,y1)):
            for a,b in ((-1 if i else 1,0),(0,-1 if j else 1)):
                edges.append(next((t for t in range(d+1) if inside(i+t*a,j+t*b)),None))
        out["insets"]=edges
        rounded=own(g.CreateRoundRectRgn(x,y,x+w+1,y+height+1,d,d))
        bounds=own(g.CreateRectRgn(x,y,x+w,y+height))
        require(g.CombineRgn(rounded,rounded,bounds,1)==3,"reference-shape")
        out["exact_12dip"]=bool(g.EqualRgn(region,rounded))
        return out
    finally:
        for item in reversed(owned):g.DeleteObject(item)


def matches(r):
    return (r["region"]==r["direct_box"]=="complex" and r.get("client_box") is True and
        r.get("copied_box_same") is True and r.get("center_in") is True and r.get("exact_12dip") is True and
        all(r["corners_out"]+r["edges_in"]) and all(n and n<=r["diameter"] for n in r["insets"]))


def read_draft(draft):
    require(app_windows()=={main,draft},"window-count")
    same_native(draft)
    require(guard.read_bytes()==ORIGINAL.encode(),"changed-source")
    tree=state(draft)
    require(tree["window_title"]=="闪写","draft-title")
    row=one(tree,("Button",),("\u200b写下想法…",))
    require(not row.get("offscreen"),"draft-placeholder")
    one(tree,("Button",),("关闭闪写",))
    same_native(draft)
    require(not user.IsHungAppWindow(P(draft)),"draft-hung")
    data=inspect_region(draft)
    same_native(draft)
    data.update(owned=True,visible=True,responding=True,empty=True)
    report.setdefault("regions",[]).append(data)


def exercise(launch_returned):
    global draft_key
    warm(launch_returned)
    require(app_windows()=={main},"prior-draft")
    eligible_window(main,pid,process)
    tree=state(main)
    require(content(tree,ORIGINAL,3) and guard.read_bytes()==ORIGINAL.encode(),"origin-changed")
    row=sidebar_blitz(tree)
    passed("unique-sidebar")
    require(not report["actions"])
    eligible_window(main,pid,process)
    report["actions"]["open"]="pending"
    stage("invoke")
    target=dict(pid=pid,window_id=main,delivery_mode="background")
    click=dict(tool="click",args=dict(**target,element_token=row["element_token"]))
    reply=call("run_steps",audit="open",**target,foreground_fallback=False,steps=[click])
    require(reply.get("ok") is True and reply.get("executed")==1 and
            report["delivery"]["open"]["reported"]=="uia-invoke","unconfirmed")
    report["actions"]["open"]="ack"
    passed("opened-once")
    stage("draft")
    draft=window(("闪写",),owner=main)
    draft_key=native_key(draft)
    require(draft!=main)
    for delay in (.85,.55):
        time.sleep(delay)
        read_draft(draft)
    require(app_windows()=={main,draft} and guard.read_bytes()==ORIGINAL.encode(),"post-state")
    report["guard_preserved"]=True
    passed("dual-read")
    stage("shape")
    a,b=report["regions"]
    report["stable"]=a==b
    require(a==b and matches(a),"region-not-confirmed")
    passed("matched-region")


def observe():
    global driver, main, pid, report, schema, process, FIX, guard, prefs
    report = json.loads(REPORT.read_text(encoding="ascii"))
    require(report["stage"] == "driver-sealed")
    scene = os.environ["SCENE"]
    require(scene == report["scene"])
    require(scene in SCENES and report["head"] == HEAD)
    report.update(assisted=False)
    report["observer"] = "warm-tree"
    report["mode"] = "old-region"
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
    work = parent / ("texzi-189-" + os.urandom(16).hex())
    work.mkdir(exist_ok=False)
    require(work.resolve(strict=True) == work and not (work.lstat().st_file_attributes & 0x400))
    FIX = work / "Fixture"
    guard = FIX / "guard.md"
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
        require({"check_permissions","launch_app","get_window_state","list_windows","run_steps","click"}<=schema.keys())
        batch=schema["run_steps"]
        click=schema["click"]
        require({"pid","window_id","foreground_fallback"}<=batch.keys() and
                {"pid","window_id","element_token"}<=click.keys() and
                all("background" in props["delivery_mode"]["enum"] for props in (batch,click)),"background-policy")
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
            main = window((), initial=launched.get("windows") or ())
            stage("launch-first-state")
            require(child_level==8192,"medium")
            passed("own-window")
            exercise(launch_returned)
        finally:
            kernel.CloseHandle(c.c_void_p(process))
    finally:
        if driver.poll() is None and "end_session" in globals().get("schema", {}):
            call("end_session", session="native-check")
        driver.stdin.close()
        driver.wait(timeout=8)
    report["passed"] = True
    stage("complete")


if __name__ == "__main__":
    try:
        require(HEAD != "0"*40 and os.environ.get("SCENE") in SCENES and
                os.environ.get("RUNNER_OS") == "Windows" and
                os.environ.get("GITHUB_REPOSITORY") == REPO and os.environ.get("GITHUB_RUN_ATTEMPT") == "1" and
                os.environ.get("GITHUB_REF") == "refs/heads/codex/v073-qa" and
                os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and
                os.environ.get("RUNNER_ENVIRONMENT_CHECK") == "github-hosted" and
                os.environ.get("RUNNER_ARCH") == "X64" and c.sizeof(c.c_void_p) == 8)
        user, kernel = c.windll.user32, c.windll.kernel32
        for fn in (user.OpenInputDesktop, user.GetThreadDesktop, user.GetProcessWindowStation,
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
