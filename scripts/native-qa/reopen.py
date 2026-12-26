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

HEAD = "aef00de9df1a8fd983b37e0d7d95da88e6ace0c0"
TREE = "f095d5d1c6d354a41ca97d33ddd7e128ec60a729"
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
    report["scene"] = os.environ["SCENE"]
    stage("session")
    require(session(os.getpid()) > 0)
    desktop = user.OpenInputDesktop(0, False, 1)
    require(desktop)
    user.CloseDesktop(c.c_void_p(desktop))
    passed("interactive")
    stage("inputs")
    pin = {
        "run_id": "51911541990",
        "attempt": "1",
        "job": "160497752280",
        "artifact": "17898098464",
        "merge_sha": "474f274292496049d520332d4468136c047f17d3",
        "tree": "f095d5d1c6d354a41ca97d33ddd7e128ec60a729",
        "head": "aef00de9df1a8fd983b37e0d7d95da88e6ace0c0",
        "bytes": 25389150,
        "envelope_bytes": 24489721,
        "envelope": "eee6f7e6744af7e49f35fb91029af22153a52927dbf89b4ba09a270d14fdde02",
        "portable": "5244d04d75d26e3041f75e6c28b110afb94464e97896c46de9638ff68fafe5b3",
        "gui": "353e9ce1f27e318bb99f0bc7f92b0fb8fa614b7d86bfe04409bca3ea81c6e1bb",
        "cli": "fdb4de90c4eccc17a71e175468ce3ff1bcd8536dc04671517cb4f28d96fbfc54",
        "seal_sha256": "a4f63db5466466e54fdbe9d432fe40a890c99b088c8ecb8497663f23adc02607"
    }
    stage("ci-attempt")
    rid, attempt, artifact, merge = (pin[k] for k in ("run_id", "attempt", "artifact", "merge_sha"))
    api = "https://api.github.com/repos/" + REPO
    token = os.environ.pop("GH_READ")
    require(token, "missing-read")
    def fetch(route):
        req = urllib.request.Request(api + route)
        req.add_unredirected_header("Authorization", "Bearer " + token)
        with urllib.request.build_opener(NoForward).open(req, timeout=90) as stream:
            return stream.read()
    run = json.loads(fetch(f"/actions/runs/{rid}/attempts/{attempt}"))
    require(run["repository"]["full_name"] == run["head_repository"]["full_name"] == REPO)
    require(run["event"] == "pull_request" and run["path"] == ".github/workflows/windows-ci.yml"
            and run["name"] == "Windows CI" and run["workflow_id"] == 430527811)
    require(run["head_sha"] == run["head_commit"]["id"] == HEAD and run["head_commit"]["tree_id"] == TREE)
    require(run["conclusion"] == "success" and run["status"] == "completed")
    require(str(run["id"]) == rid and str(run["run_attempt"]) == attempt)
    # Associated PR SHAs may move. Run, checkout and both parents are immutable.
    branch = "codex/v073-pre080"
    require(run["head_branch"] == branch and run["check_suite_id"] == 140321725832)
    pr, = run["pull_requests"]
    require(pr["number"] == 281 and pr["id"] == 6059915540)
    require(pr["head"]["ref"] == branch and pr["base"]["ref"] == "main")
    require(pr["head"]["repo"]["id"] == pr["base"]["repo"]["id"]
            == run["repository"]["id"] == run["head_repository"]["id"] == 1459030387)
    stage("ci-job")
    job = json.loads(fetch("/actions/jobs/" + pin["job"]))
    require(str(job["id"]) == pin["job"] and job["name"] == "Windows x64 verify"
            and job["workflow_name"] == "Windows CI" and job["labels"] == ["windows-2022"])
    require(str(job["run_id"]) == rid and str(job["run_attempt"]) == attempt and job["head_branch"] == branch
            and job["head_sha"] == HEAD and job["status"] == "completed" and job["conclusion"] == "success")
    stage("ci-merge")
    commit = json.loads(fetch(f"/git/commits/{merge}"))
    require(commit["sha"] == merge and commit["tree"]["sha"] == TREE)
    require([c["sha"] for c in commit["parents"]] == ["1e60c10cf960a0ffad6015d28cf55f4d1b61e320", HEAD])
    stage("artifact")
    base = f"/actions/artifacts/{artifact}"
    meta = json.loads(fetch(base))
    require(str(meta["id"]) == artifact and meta["expired"] is False)
    origin = meta["workflow_run"]
    require(str(origin["id"]) == rid and origin["head_sha"] == HEAD and origin["head_branch"] == branch
            and origin["repository_id"] == origin["head_repository_id"] == 1459030387)
    require(meta["name"] == f"texzi-win-x64-{merge}-attempt-{attempt}")
    require(meta["digest"] == "sha256:" + pin["envelope"] and meta["size_in_bytes"] == pin["envelope_bytes"])
    data = fetch(base + "/zip")
    del token
    require(len(data) == pin["envelope_bytes"])
    outer = archive(data, pin["envelope"])
    name = f"texzi-{merge[:7]}-win-x64.zip"
    require(sorted(outer.namelist()) == sorted([name, "SHA256SUMS.txt"]))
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
    require(report["scene"] == "reopen-default")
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
    require(name in ("get_guide", "check_permissions", "launch_app", "list_windows",
                     "get_window_state", "run_steps", "end_session"), "unexpected-tool")
    if "session" in schema[name]:
        args["session"] = "native-check"
    answer = rpc("tools/call", dict(name=name, arguments=args))
    if name == "run_steps":
        report["step"] = step_receipt(answer.get("structuredContent"))
        if audit:
            report["delivery"][audit] = delivery(answer.get("structuredContent"), args["steps"][0]["tool"])
            report["delivery"][audit]["requested"] = args["delivery_mode"]
    require(not answer.get("isError"))
    if shot is not None:
        img, = [x for x in answer["content"] if x["type"] == "image"]
        require(img["mimeType"] == "image/png" and len(img["data"]) <= 4000000)
        shot.append(img["data"])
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


def state(hwnd, shot=None, who=None):
    who = who or pid
    require(pid_of(hwnd, who) == who)
    result = call("get_window_state", pid=who, window_id=hwnd, tree_format="elements",
                  shot=shot, include_screenshot=shot is not None, max_image_dimension=0, max_elements=1000, timeout_ms=4000)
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


import base64
import re
import struct
import zlib

ORIGINAL = "左🧭右乙"
CHORD = "Ctrl+Win+B"
sent = set()
pin_handles = []


def fixture():
    guard.write_bytes(ORIGINAL.encode())
    prefs.parent.mkdir()
    # Never set a shortcut. This is the VM's private, brand-new data root.
    prefs.write_text(json.dumps(dict(version=1, folders={}, user={
        "updates.checkOnStartup": False, "appearance.theme": "light",
        "appearance.uiLanguage": "zh-CN", "markdown.defaultView": "rich",
        "files.autoSave": "off", "workbench.layout": "modern"})), encoding="ascii")


def untouched():
    require(guard.read_bytes() == ORIGINAL.encode(), "guard-changed")
    require("blitz.globalShortcut" not in json.loads(prefs.read_bytes())["user"], "override")
    require(sha(GUI.read_bytes()) == report["candidate"]["gui"], "binary-changed")


def original(tree):
    return ("guard.md" in tree["window_title"] and "texzi" in tree["window_title"].lower()
            and ORIGINAL + " 源码第 1 行" in strings(tree))


def register_state(words):
    require(CHORD in words, "not-default")
    known = {"Texzi 已注册当前快捷键。": "registered",
             "Windows 拒绝注册当前快捷键，组合已被占用（1409）。": "conflict-1409",
             "Texzi 尚未注册当前快捷键。": "not-registered",
             "等待 Texzi 注册当前快捷键。": "pending"}
    states = [known[s] for s in words if s in known]
    states += ["other-error" for s in words if re.fullmatch(r"Windows 拒绝注册当前快捷键（0x[0-9A-F]{8}）。", s)]
    require(len(states) == 1, "registration-state")
    return states[0]


def pinned():
    live(process, pid)
    h = c.c_void_p(main)
    require(user.GetWindowThreadProcessId(h, None) == tid and pid_of(main) == pid, "thread")
    require(user.GetAncestor(h, 2) == main and user.GetAncestor(h, 3) == main
            and not user.GetWindow(h, 4) and not user.IsIconic(h), "not-root")
    eligible_window(main, pid, process)


def shot():
    pinned()
    tree = state(main)
    pinned()
    return tree


def button(tree, label):
    row = one(tree, ("Button",), (label,))
    require(row.get("enabled") is True and not row.get("offscreen")
            and row.get("actions") == ["invoke"], "not-invokable")
    return row


def dispatch(tag, row):
    # Each label is used only once on a given generation. Never send screen
    # coordinates, keys, or a native close message, even after tool failure.
    allowed = {"settings": ("设置",), "bindings": ("快捷键",), "back": ("关闭设置标签",),
               "x": ("关闭", "Close")}
    require(tag in allowed and row.get("label") in allowed[tag] and row["actions"] == ["invoke"])
    key = phase + "-" + tag
    require(key not in sent and (phase == "first" or tag != "x"))
    sent.add(key)
    report["actions"][key] = "pending"
    stage(key + "-dispatch")
    pinned()
    if tag == "x":
        close_hit()
    reply = call("run_steps", audit=key, pid=pid, window_id=main,
                 delivery_mode="background", foreground_fallback=False,
                 steps=[dict(tool="click", args=dict(pid=pid, window_id=main,
                             delivery_mode="background", element_token=row["element_token"]))])
    require(reply.get("ok") is True and reply.get("executed") == 1 and
            report["delivery"][key]["reported"] == "uia-invoke", "invoke-uncertain")
    report["actions"][key] = "ack"
    passed(key)


def probe():
    facts = report[phase]
    for tag, label in (("settings", "设置"), ("bindings", "快捷键")):
        stage(phase + "-" + tag + "-target")
        tree = wait_for(lambda: (t if label in strings(t := shot()) else None))
        dispatch(tag, button(tree, label))
    stage(phase + "-registered")
    last = None
    for _ in range(25):
        time.sleep(.22)
        tree = shot()
        words = strings(tree)
        if CHORD not in words and not last:
            continue
        value = register_state(words)
        facts["default"] = True
        facts["state"] = value
        facts["conflict_1409"] = value == "conflict-1409"
        if value == last and value != "pending":
            facts["stable"] = True
            break
        last = value
    else:
        require(False, "registration-inconclusive")
    passed(phase + "-observed")
    untouched()
    if phase == "first":
        dispatch("back", button(tree, "关闭设置标签"))
        wait_for(lambda: original(shot()))
        time.sleep(.35)
        require(original(shot()), "return-changed")


def caption(tree):
    bar = one(tree, ("TitleBar",))
    require(bar["depth"] == 1 and "guard.md" in bar["label"] and "texzi" in bar["label"].lower())
    rows = [x for x in tree["elements"] if x.get("role") == "Button" and
            x.get("parent_index") == bar["element_index"] and x.get("label") in ("关闭", "Close")]
    require(len(rows) == 1 and rows[0]["depth"] == 2, "caption-ambiguous")
    row = rows[0]
    require(row["enabled"] is True and not row.get("offscreen") and not row.get("is_password")
            and row["actions"] == ["invoke"] and row["element_token"] ==
            tree["snapshot_id"] + ":" + str(row["element_index"]), "caption-not-actionable")
    # Custom non-client geometry reports the standard proxy above the client.
    # Its X slot must match. Do not use its Y, or click that proxy by position.
    frame = row["screenshot_frame"]
    w = tree["screenshot_width"]
    require(43 <= frame["w"] <= 49 and abs(frame["x"] + frame["w"] - w) <= 2, "caption-x")
    return row


def png_cross(raw, width, height):
    # Only decode the first 32 scanlines, in memory. Require a dark diagonal
    # cross and its quiet surround in the sole expected 96-DPI close slot.
    require(raw[:8] == b"\x89PNG\r\n\x1a\n" and raw[12:16] == b"IHDR", "bad-image")
    w, h, depth, kind, cmp, flt, interlace = struct.unpack(">IIBBBBB", raw[16:29])
    require((w, h) == (width, height) and 400 <= w <= 4096 and 200 <= h <= 4096)
    require((depth, cmp, flt, interlace) == (8, 0, 0, 0) and kind in (2, 6))
    stride = 4 if kind == 6 else 3
    length = stride * w
    chunks = []
    i = 8
    while i < len(raw):
        size = int.from_bytes(raw[i:i+4], "big")
        block = raw[i+4:i+8+size]
        i += size + 12
        require(i <= len(raw) and zlib.crc32(block) == int.from_bytes(raw[i-4:i], "big"))
        if block[:4] == b"IDAT":
            chunks.append(block[4:])
    data = zlib.decompressobj().decompress(b"".join(chunks), 32 * (length + 1))
    require(len(data) == 32 * (length + 1))
    prior = bytearray(length)
    for y in range(32):
        idx = y * (length + 1)
        mode = data[idx]
        require(mode <= 4)
        line = bytearray(data[idx+1:idx+1+length])
        for j in range(length):
            a = line[j-stride] if j >= stride else 0
            b = prior[j]
            d = prior[j-stride] if j >= stride else 0
            if mode == 4:
                p = a + b - d
                da, db, dd = abs(p-a), abs(p-b), abs(p-d)
                add = a if da <= db and da <= dd else b if db <= dd else d
            else:
                add = (0, a, b, (a+b)//2)[mode]
            line[j] = (line[j] + add) & 255
        prior = line
        if 9 <= y <= 30:
            dark = set()
            for x in range(-7, 17):
                k = (w-28+x)*stride
                require(stride == 3 or line[k+3] >= 240)
                if sum(line[k:k+3]) < 3*170:
                    dark.add(x)
            if 15 <= y < 25:
                a, b = y-15, 24-y
                require({a, b} <= dark and all(min(abs(x-a), abs(x-b)) <= 1 for x in dark), "glyph")
            else:
                require(not dark, "surround")


def geometry():
    pinned()
    h = c.c_void_p(main)
    rect, origin = wt.RECT(), wt.POINT()
    require(user.GetDpiForWindow(h) == 96 and user.GetClientRect(h, c.byref(rect))
            and user.ClientToScreen(h, c.byref(origin)), "client-geometry")
    return origin.x, origin.y, rect.right, rect.bottom


def close_hit():
    require(geometry() == box and time.monotonic() - capture_started < 5, "client-moved-or-stale")
    x, y, w, _ = box
    point = wt.POINT(x+w-23, y+20)
    require(all(-32768 <= v < 32768 for v in (point.x, point.y)), "point-range")
    require(user.WindowFromPoint(point) == main, "obscured")
    reply = c.c_size_t()
    xy = (point.x & 65535) | ((point.y & 65535) << 16)
    # Supplemental read only: WM_NCHITTEST. All actions are Cua UIA Invoke.
    require(user.SendMessageTimeoutW(c.c_void_p(main), 0x84, 0, c.c_ssize_t(xy), 3, 100,
                                     c.byref(reply)) and reply.value == 20, "not-htclose")
    require(geometry() == box and user.WindowFromPoint(point) == main, "hit-changed")
    report["htclose"] = True


def close_once():
    global box, capture_started
    stage("first-caption")
    untouched()
    box = geometry()
    capture_started = time.monotonic()
    image = []
    tree = state(main, image)
    require(original(tree) and geometry() == box and tree["coordinate_frame"] == "window")
    row = caption(tree)
    require((tree["screenshot_width"], tree["screenshot_height"]) == box[2:])
    png_cross(base64.b64decode(image[0], validate=True), *box[2:])
    report["title_cross"] = True
    try:
        dispatch("x", row)
    except Exception:
        # The RPC may lose its final observation when the target closes.
        # Query only the pinned generation. No retry and no second launch.
        if report["actions"].get("first-x") == "pending" and report.get("htclose"):
            report["unconfirmed_after"] = closed_state(process, main, pid, tid)
        raise


def exited(handle):
    result = kernel.WaitForSingleObject(c.c_void_p(handle), 0)
    require(result in (0, 258), "wait-failed")
    return result == 0


def closed_state(handle, old_main, old_pid, old_tid):
    if exited(handle):
        return "process-exited"
    h = c.c_void_p(old_main)
    if not user.IsWindow(h):
        return "window-gone"
    owner = wt.DWORD()
    thread = user.GetWindowThreadProcessId(h, c.byref(owner))
    if not thread:
        return "unknown"
    if thread != old_tid or owner.value != old_pid:
        return "unknown"
    return "visible" if user.IsWindowVisible(h) else "hidden"


def close_readback(old):
    start = time.monotonic()
    observed = report["close"] = {}
    stage("close-readback")
    while True:
        current = closed_state(*old)
        elapsed = time.monotonic() - start
        if current in ("window-gone", "hidden", "process-exited"):
            observed.setdefault("first_change_ms", round(1000 * elapsed))
        if current == "process-exited" or elapsed >= 5:
            break
        time.sleep(.05)
    observed.update(state=current, elapsed_ms=round(1000 * elapsed), exited=exited(old[0]))
    require(current in ("window-gone", "hidden", "process-exited"), "close-uncertain")
    if observed["exited"]:
        code = wt.DWORD()
        require(kernel.GetExitCodeProcess(c.c_void_p(old[0]), c.byref(code)))
        observed["clean_exit"] = code.value == 0
    untouched()
    passed("close-observed")


def launch(which, runner_level, driver_level, runner_user, caps, old=None):
    global pid, process, phase, main, tid
    phase = which
    facts = report[phase] = {}
    stage(phase + "-launch")
    untouched()
    if old:
        facts["old_exited_before"] = exited(old[0])
    started = stamp()
    launched = call("launch_app", path=str(GUI), additional_arguments=["--", str(guard)], start_minimized=False)
    returned = time.monotonic()
    pid = int(launched["pid"])
    if old:
        facts["new_pid"] = pid != old[2]
        facts["old_exited_on_reply"] = exited(old[0])
        require(facts["new_pid"], "existing-process")
    require(pid > 0 and session(pid) == session(driver.pid))
    process = kernel.OpenProcess(0x101000, False, pid)
    require(process)
    pin_handles.append(process)
    pin(process, started)
    own_image(process, GUI)
    level, owner = identity(process)
    require(owner == runner_user)
    eligible(runner_level, driver_level, level, caps)
    facts["levels"] = report["levels"]
    stage(phase + "-window")
    main = window((), initial=launched.get("windows") or ())
    tid = user.GetWindowThreadProcessId(c.c_void_p(main), None)
    require(tid)
    deadline = time.monotonic() + 15
    previous = None
    stable = 0
    while time.monotonic() < deadline:
        tree = shot()
        if original(tree):
            key = (tree["window_bounds"], tree["window_title"], tree["ui_tree_revision"])
            stable = stable + 1 if key == previous else 1
            previous = key
            if stable >= 3 and time.monotonic() - returned >= 3.1:
                break
        else:
            require(not previous, "fixture-lost")
        time.sleep(.25)
    else:
        require(False, "startup-timeout")
    facts["stable_fixture"] = True
    probe()
    if old:
        facts["old_exited_after"] = exited(old[0])
    return process, main, pid, tid


def verdict():
    first, second, close = report["first"], report["second"], report["close"]
    if first["conflict_1409"]:
        return "preexisting-conflict"
    if first["state"] != "registered":
        return "initial-failure"
    if second["conflict_1409"]:
        return "reopen-conflict"
    if second["state"] != "registered":
        return "reopen-failure"
    if not close.get("clean_exit"):
        return "exit-unconfirmed"
    return "registered-both"



def observe():
    global driver, main, pid, report, schema, process, FIX, guard, prefs
    report = json.loads(REPORT.read_text(encoding="ascii"))
    require("GH_READ" not in os.environ and "GH_TOKEN" not in os.environ and "GITHUB_TOKEN" not in os.environ)
    require(report["stage"] == "driver-sealed")
    scene = os.environ["SCENE"]
    require(scene == report["scene"])
    require(scene == "reopen-default" and report["head"] == HEAD)
    report["observer"] = "reopen"
    report["mode"] = "registration-only"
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
    work = parent / ("texzi-20-" + os.urandom(16).hex())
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
        require({"check_permissions", "launch_app", "get_window_state", "list_windows",
                 "run_steps", "click"} <= set(schema))
        for method in ("click", "run_steps"):
            properties = schema[method]
            require({"pid", "window_id", "delivery_mode"} <= properties.keys())
            require("background" in properties["delivery_mode"]["enum"])
        require("element_token" in schema["click"] and "foreground_fallback" in schema["run_steps"])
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
        args = runner_level, driver_level, runner_user, caps
        old = launch("first", *args)
        close_once()
        close_readback(old)
        launch("second", *args, old=old)
        report["verdict"] = verdict()
        report["observed"] = True
    finally:
        for handle in pin_handles:
            kernel.CloseHandle(c.c_void_p(handle))
        if driver.poll() is None and "end_session" in globals().get("schema", {}):
            call("end_session", session="native-check")
        driver.stdin.close()
        driver.wait(timeout=8)
    report["passed"] = report["verdict"] == "registered-both"
    stage("complete")
    if not report["passed"]:
        sys.exit(2)


if __name__ == "__main__":
    try:
        require(os.environ.get("SCENE") == "reopen-default" and
                os.environ.get("RUNNER_OS") == "Windows" and
                os.environ.get("GITHUB_REPOSITORY") == REPO and os.environ.get("GITHUB_RUN_ATTEMPT") == "1" and
                os.environ.get("GITHUB_REF") == "refs/heads/codex/v073-qa" and
                os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and
                os.environ.get("RUNNER_ENVIRONMENT_CHECK") == "github-hosted" and
                os.environ.get("RUNNER_ARCH") == "X64" and c.sizeof(c.c_void_p) == 8)
        user, kernel = c.windll.user32, c.windll.kernel32
        for fn in (user.GetForegroundWindow, user.OpenInputDesktop, user.GetThreadDesktop, user.GetProcessWindowStation,
                   user.GetAncestor, user.GetWindow, user.WindowFromPoint, kernel.OpenProcess):
            fn.restype = c.c_void_p
        {"prepare": prepare, "observe": observe}[sys.argv[1]]()
    except Exception as exc:
        if REPORT.exists():
            report["failure"] = failure(exc)
            report["error"] = "timeout" if isinstance(exc, (TimeoutError, subprocess.TimeoutExpired)) else "unverified"
            report["passed"] = False
            stage(report.get("stage", "preflight"))
        sys.exit(1)
