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

HEAD = "bceacf11e10ea33b1d64d1eb6a585c592bdf99fc"
TREE = "304f5f9181a8af87de34979b7e36a967b23c3dd8"
SCENES = ("recall",)
SETUP = ("settings", "bindings", "open-independent")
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
    stage("inputs")
    pin = {
        "run_id": "51913448597",
        "attempt": "1",
        "artifact": "17899077999",
        "job": "160503808591",
        "bytes": 25430581,
        "merge_sha": "397adcfdcc2ee1a6913c45d55abf1f5a459ea093",
        "envelope": "843a47b8c2eb68fb5a865aebaf8d8f73767b5b14279628feef38a12cb9897cba",
        "portable": "96a76508e62ee862c0b9802d0a640899d490ace05f46aa6c8ed551033e4a3318",
        "gui": "5c815cc5fe22a97e9ed90ace4e96ed42079f0401d479202a502df3fe69d1ec89",
        "cli": "b2e1a01c853e01403a2704cb4e9943f0b15fefb352e157a3d5223c08535fe827"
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
    require(run["head_branch"] == branch and run["check_suite_id"] == 140327214168)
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


def call(name, shot=None, audit=None, **args):
    require(name in ("get_guide", "check_permissions", "launch_app", "list_windows",
                     "get_window_state", "bring_to_front", "run_steps", "end_session"), "unknown-tool")
    if "session" in schema[name]:
        args["session"] = "native-check"
    if name == "bring_to_front":
        # Only setup of the original synthetic host. Never activate a draft.
        require((not sent and args["pid"] == pid and args["window_id"] == main)
                or (sent == set(SETUP) and args["pid"] != pid and args["window_id"] != main
                    and (args["pid"], args["window_id"]) == pad_source
                    and report.get("source_setup") == "pending" and sensor is None),
                "activation-forbidden")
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

ORIGINAL = "左🧭右乙"
CHORD = "Ctrl+Alt+F9"
guard = FIX / "guard.md"
prefs = ROOT / "LOCALAPPDATA/texzi/settings.json"
sent = set()


def fixture():
    guard.write_bytes(ORIGINAL.encode())
    recovery = prefs.parent / "recovery"
    recovery.mkdir(parents=True)
    prefs.write_text(json.dumps(dict(version=1, folders={}, user={
        "blitz.globalShortcut": CHORD, "updates.checkOnStartup": False,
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


def active(hwnd, who, handle, focus):
    info = eligible_window(hwnd, who, handle)
    require(info.active == hwnd, "wrong-active-window")
    require(info.focus == focus, "wrong-focus")
    require(user.GetForegroundWindow() == hwnd, "not-foreground")


def foreground(hwnd):
    active(hwnd, pid, process, hwnd)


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
            kind = "main"
        else:
            who = wt.DWORD()
            user.GetWindowThreadProcessId(P(front), c.byref(who))
            kind = front if who.value == pid else "other"
        if type(kind) is int:
            self.mark("first_other_texzi_window")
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
            value = ("draft" if item == getattr(self, "draft", None) else "other-app-window") if type(item) is int else item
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


pad_source = None
draft_key = None


def act_once(tag, hwnd, tool, row=None, *, owner=None):
    require(report["scene"] == "recall" and tag not in sent and "invoke" not in sent)
    sequence = SETUP + ("invoke",)
    require(len(sent) < len(sequence) and tag == sequence[len(sent)] and
            list(report["actions"]) == list(sequence[:len(sent)]) and
            all(v == "ack" for v in report["actions"].values()), "sequence")
    require(guard.read_bytes() == ORIGINAL.encode(), "origin-changed")
    if tag in SETUP:
        label = {"settings": "设置", "bindings": "快捷键", "open-independent": "闪写"}[tag]
        require(tool == "click" and owner is None and sensor is None and hwnd == main and row
                and row["label"] == label and row["role"] == "Button"
                and "invoke" in row["actions"] and row.get("enabled", True) and not row.get("offscreen"))
        if tag == "open-independent":
            require(row["actions"] == ["invoke"] and report["registered"] and report["chord_visible"])
        args = {"element_token": row["element_token"]}
    else:
        require(tag == "invoke" and tool == "hotkey" and row is None and owner and
                CHORD == "Ctrl+Alt+F9" and report["registered"] and report["chord_visible"] and
                pad_source == (owner[0], hwnd) and owner[0] != pid and hwnd != main and
                sensor is not None and sensor.source == hwnd and sensor.draft == draft_key[0]
                and report.get("preexisting") and "source-final-exact" in report["checks"],
                "source-unproven")
        args = {"keys": ["ctrl", "alt", "f9"]}
    require(json.loads(prefs.read_bytes())["user"]["blitz.globalShortcut"] == CHORD)
    who = pid if owner is None else owner[0]
    sent.add(tag)
    report["actions"][tag] = "precheck"
    stage(tag)
    live(process, pid)
    if owner:
        active(hwnd, *owner)
    else:
        foreground(hwnd)
    report["delivery"][tag] = delivery(None, tool)
    report["actions"][tag] = "pending"
    stage(tag + "-dispatch")
    if owner:
        classic(owner, hwnd, True)
        same_native(sensor.draft)
        active(hwnd, who, owner[1], owner[2])
    else:
        foreground(hwnd)
    if sensor:
        sensor.start = time.monotonic()
        sensor.phase = "call"
        sensor.sample()
        require_only("source" if tag == "invoke" else hwnd)
    mode = "background" if tag == "open-independent" else "foreground"
    report["delivery"][tag]["requested"] = mode
    result = call("run_steps", audit=tag, pid=who, window_id=hwnd, delivery_mode=mode,
                  foreground_fallback=False, steps=[dict(tool=tool, args=dict(
                      pid=who, window_id=hwnd, delivery_mode=mode, **args))])
    if sensor:
        sensor.mark("driver_return")
        sensor.phase = "after"
        sensor.sample()
    receipt = delivery(result, tool)
    receipt["requested"] = mode
    report["delivery"][tag] = receipt
    require(result.get("ok") is True and result.get("executed") == 1)
    if tag == "open-independent":
        require(receipt["reported"] == "uia-invoke", "not-semantic")
    if tag == "invoke":
        require(receipt["reported"] == "send-input", "unexpected-delivery")
    report["actions"][tag] = "ack"
    passed(tag)
    if tag != "invoke":
        time.sleep(.35)


def content(tree, text, column):
    words = strings(tree)
    report["body_checks"] = {
        "fixture": "guard.md" in tree["window_title"],
        "line": text + " 源码第 1 行" in words,
        "caret": f"转到行与列，当前第 1 行第 {column} 列，快捷键 Ctrl+G" in words,
    }
    return all(report["body_checks"].values())


def await_activation(tag, hwnd, who, handle, focus):
    # Only after a single explicit initial activation. Never follow another
    # window or reacquire focus once all three witnesses have agreed.
    def classify(value, expected):
        return "empty" if not value else "target" if value == expected else "other"

    stats = {"samples": 0, "stable": 0, "counts": {}}
    report.setdefault("activation", {})[tag] = stats
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline:
        before = classify(user.GetForegroundWindow(), hwnd)
        info = eligible_window(hwnd, who, handle)
        after = classify(user.GetForegroundWindow(), hwnd)
        sample = (before, classify(info.active, hwnd), classify(info.focus, focus), after)
        key = "/".join(sample)
        stats["counts"][key] = stats["counts"].get(key, 0) + 1
        stats["samples"] += 1
        if time.monotonic() >= deadline:
            break
        if sample == ("target",) * 4:
            stats["stable"] += 1
            if stats["stable"] == 3:
                return
        else:
            require(not stats["stable"], "activation-lost")
            require("other" not in sample[1:3], "other-thread-target")
        time.sleep(min(.05, max(0, deadline - time.monotonic())))
    require(False, "activation-timeout")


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


def initial_focus(hwnd):
    # The original editor must stay active across separate focus, content
    # and registration checks. Never repair focus after a shortcut.
    tag = "main"
    records = report.setdefault("initial_focus", {})
    require(hwnd == main and not sent)
    who, handle, focus = pid, process, main
    require(content(state(main), ORIGINAL, 3))
    require(guard.read_bytes() == ORIGINAL.encode())
    require(json.loads(prefs.read_bytes())["user"]["blitz.globalShortcut"] == CHORD)
    records[tag] = "already-front"
    eligible_window(hwnd, who, handle)
    if user.GetForegroundWindow() != hwnd:
        stage(tag + "-activation-contract")
        require({"pid", "window_id"} <= schema.get("bring_to_front", {}).keys(), "no-addressed-activation")
        records[tag] = "pending"
        stage(tag + "-activate")
        eligible_window(hwnd, who, handle)
        if user.GetForegroundWindow() != hwnd:
            reply = call("bring_to_front", pid=who, window_id=hwnd)
            records[tag] = "requested"
            stage(tag + "-activation-reply")
            check_activation(reply, hwnd)
            stage(tag + "-await-front")
            await_activation(tag, hwnd, who, handle, focus)
        else:
            records[tag] = "already-front"
    stage(tag + "-focus-readback")
    active(hwnd, who, handle, focus)
    require(content(state(main), ORIGINAL, 3))
    require(guard.read_bytes() == ORIGINAL.encode())
    active(hwnd, who, handle, focus)
    passed(tag + "-focus-verified")


def registration(launch_returned):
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
    stage("main-foreground")
    initial_focus(main)
    for tag, label in (("settings", "设置"), ("bindings", "快捷键")):
        stage(tag + "-target")
        act_once(tag, main, "click", one(state(main), ("Button",), (label,)))
    stage("registered-binding")
    def registered():
        tree = state(main)
        words = strings(tree)
        report["chord_visible"] = CHORD in words
        report["registered"] = "Texzi 已注册当前快捷键。" in words
        return tree if report["chord_visible"] and report["registered"] else None
    tree = wait_for(registered)
    passed("registered-origin")
    # Let the setup clicks' foreground restoration budget elapse before
    # opening any draft. The single hotkey budget has not started yet.
    time.sleep(4.35)
    foreground(main)
    require(app_windows() == {main}, "prior-draft")
    tree = state(main, [])
    require(CHORD in strings(tree) and "Texzi 已注册当前快捷键。" in strings(tree))
    one(tree, ("Button",), ("关闭设置标签",))
    require(ORIGINAL + " 源码第 1 行" not in strings(tree), "body-active")
    row = sidebar_blitz(tree)
    foreground(main)
    act_once("open-independent", main, "click", row)
    stage("independent-window")
    draft = window(("闪写",), owner=main)
    require(draft != main and app_windows() == {main, draft})
    global draft_key
    draft_key = native_key(draft)
    for pause in (.28, .42):
        time.sleep(pause)
        require(user.GetForegroundWindow() in (main, draft), "setup-interference")
        unchanged(draft)
    passed("independent-established")
    return draft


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


def same_pair(draft):
    same_native(draft)
    require(app_windows() == {main, draft}, "draft-count")
    require(topmost(draft) is False, "draft-pinned")
    require(guard.read_bytes() == ORIGINAL.encode())


def body(tree, kind):
    require(kind == "empty" and tree["window_title"] == "闪写")
    words = strings(tree)
    labels = ("内部起草 · 不改动当前文档", "独立草稿，可手动复制")
    for caption in labels:
        require(any(r["role"] == "Text" and r.get("label") == caption and not r.get("offscreen")
                    for r in tree["elements"] + tree.get("observations", [])), "not-independent")
    require(not words.intersection({"回填", "来自 Texzi 正文", "请直接切换到本次闪写",
                                    "Ctrl+Shift+C 复制 · Ctrl+Enter 回填", "查看安全回填说明"})
            and not any(w.startswith("回填目标") for w in words), "bound")
    require(one(tree, ("Button",), ("富文本",)).get("selected") is True)
    one(tree, ("Button",), ("关闭闪写",))
    row = one(tree, ("Button",), ("\u200b写下想法…",))
    rect = row["screenshot_frame"]
    require(not row.get("offscreen") and rect["w"] >= 300 and rect["h"] >= 90)
    return rect


def unchanged(draft):
    same_pair(draft)
    tree = state(draft, [])
    body(tree, "empty")
    same_native(draft)
    report["empty_reads"] = report.get("empty_reads", 0) + 1


def sidebar_blitz(tree):
    # The top bar may share the accessible name. Only admit the single
    # visible button in the settings icon's column on the left rail.
    settings = one(tree, ("Button",), ("设置",))
    s = settings["screenshot_frame"]
    require(not settings.get("offscreen") and 0 <= s["x"] < s["w"] and s["w"] > 0)
    matches = []
    for row in tree["elements"]:
        if row["role"] != "Button" or row.get("label") != "闪写" or row.get("offscreen"):
            continue
        f = row["screenshot_frame"]
        if (abs(f["x"] - s["x"]) <= 1 and abs(f["w"] - s["w"]) <= 1
                and abs(f["h"] - s["h"]) <= 1 and f["h"] > 0
                and f["y"] >= 2 * f["h"] and f["y"] + f["h"] <= s["y"]):
            matches.append(row)
    require(len(matches) == 1, "sidebar-ambiguous")
    button = matches[0]
    require(button.get("enabled") is True and button.get("actions") == ["invoke"] and
            button["element_token"].startswith(tree["snapshot_id"] + ":"), "sidebar-token")
    return button


def witness(hwnd, kind):
    stage(kind + "-caret")
    audit = dict(kind=kind, samples=0, revisions=0, frame_changes=0)
    report.setdefault("caret_audit", []).append(audit)
    # Settle the UI first, then require ten stable full-size frames.
    # A changed revision never counts as a valid input gate.
    if kind == "empty":
        prior = None
        for _ in range(5):
            foreground(hwnd)
            current = state(hwnd, [])
            current_rect = body(current, kind)
            foreground(hwnd)
            token = current["ui_tree_revision"]
            if prior is not None:
                require(current_rect == prior[0], "settle-bounds")
                if token == prior[1]:
                    break
                audit["revisions"] += 1
            prior = current_rect, token
            time.sleep(.13)
        else:
            require(False, "settle-revision")
    images = []
    for i in range(10):
        foreground(hwnd)
        tree = state(hwnd, images)
        foreground(hwnd)
        rect = body(tree, kind)
        if not i:
            bounds, revision = rect, tree["ui_tree_revision"]
        audit["samples"] += 1
        audit["frame_changes"] += int(rect != bounds)
        audit["revisions"] += int(revision != tree["ui_tree_revision"])
        require(rect == bounds, "caret-bounds")
        if tree["ui_tree_revision"] != revision:
            audit["unstable"] = True
        time.sleep(.155)
    exe = Path(os.environ["ProgramFiles"]) / "PowerShell/7/pwsh.exe"
    check = subprocess.run([exe, "-NoProfile", "-NonInteractive", "-File",
                            Path(__file__).with_name("blink.ps1")],
                           input=json.dumps(dict(rect=bounds, frames=images, kind=kind)).encode("ascii"),
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15)
    audit["observed_blink"] = check.returncode == 0
    require(audit["observed_blink"], "caret-unconfirmed")
    require(not audit.get("unstable"), "caret-revision")
    latest = state(hwnd, [])
    require(body(latest, kind) == bounds, "last-bounds")
    require(latest["ui_tree_revision"] == revision, "last-revision")
    foreground(hwnd)
    require(guard.read_bytes() == ORIGINAL.encode())
    passed(kind + "-focus")


# Read-only, scoped evidence supplemental to Cua. No native actions, no text
# retrieval from the provider, no HWNDs or process identifiers in the report.
import re
import uuid
P, I = c.c_void_p, c.c_int
refs = []


def iid(value):
    return c.create_string_buffer(uuid.UUID(value).bytes_le)


def query(ptr, index, *args, out=P, optional=False):
    require(isinstance(ptr, P) and ptr.value, "interface")
    address = c.cast(ptr, c.POINTER(c.POINTER(P)))[0][index]
    fn = c.WINFUNCTYPE(c.c_long, P, *(type(x) for x in args), c.POINTER(out))(address)
    result = out()
    hr = fn(ptr, *args, c.byref(result))
    if hr != 0:
        if optional:
            return None
        require(False, "provider")
    if out is P and result.value:
        refs.append(result)
    return result


def start_metadata():
    global uia
    ole = c.windll.ole32
    require(ole.CoInitializeEx(None, 0) in (0, 1))
    uia = P()
    require(ole.CoCreateInstance(iid("ff48dba4-60ef-4201-aa87-54103eef594e"), None, 1,
                                 iid("30cbe57d-d9d0-452a-ab13-7ac5ac4825ee"), c.byref(uia)) == 0)
    refs.append(uia)


def release_metadata():
    while refs:
        obj = refs.pop()
        address = c.cast(obj, c.POINTER(c.POINTER(P)))[0][2]
        c.WINFUNCTYPE(c.c_ulong, P)(address)(obj)
    c.windll.ole32.CoUninitialize()


class StatusArg(c.Structure):
    _fields_ = [("vt", c.c_ushort), ("reserved", c.c_ushort * 3), ("value", P), ("extra", P)]


class StringOut(c.c_void_p):
    pass


def cache_param(ptr, index, field):
    require(ptr and index in (3, 7), "cache-parameter")
    fn = c.WINFUNCTYPE(c.c_long, P, I)(c.cast(ptr, c.POINTER(c.POINTER(P)))[0][index])
    require(fn(ptr, field) == 0, "cache-parameter")


def strict_metadata(hwnd, focus, leaf, r):
    # Only fixed, non-text metadata on the already verified focused leaf.
    # Match the product's Element-scoped cache. Do not coerce missing to false.
    cache = query(uia, 20)
    cache_param(cache, 7, 1)
    cond = query(uia, 17)
    setter = c.WINFUNCTYPE(c.c_long, P, P)(c.cast(cache, c.POINTER(c.POINTER(P)))[0][9])
    require(cond and setter(cache, cond) == 0, "raw-condition")
    keys = {"password": 30019, "offscreen": 30022, "enabled": 30010,
            "focus": 30008, "process": 30002, "handle": 30020, "role": 30003}
    if report["scene"] == "editable":
        keys.update(has_text=30040, has_value=30043, has_text_edit=30149, focusable=30009)
    for prop in keys.values():
        cache_param(cache, 3, prop)
    record = r["strict"] = {}
    item = query(uia, 12, cache, optional=True)
    record["available"] = bool(item)
    if not item:
        return
    record["same_leaf"] = bool(query(uia, 3, leaf, item, out=I).value)
    require(record["same_leaf"], "cache-focus-changed")
    def category(n):
        if n is None:
            return "error"
        return ("zero" if not n else "root-focus" if n == hwnd == focus else
                "root" if n == hwnd else "focus" if n == focus else "other")
    current = query(item, 36, out=c.c_size_t, optional=True)
    record["current"] = category(current.value if current is not None else None)
    for key, prop in keys.items():
        value = query(item, 13, I(prop), I(1), out=StatusArg, optional=True)
        record[key] = "error"
        if value is None:
            continue
        try:
            missing = query(uia, 53, value, out=I, optional=True)
            if missing is None:
                continue
            if missing.value:
                record[key] = "unsupported"
            elif value.vt == 3 and key in ("handle", "role", "process"):
                unsigned = (value.value or 0) & 0xffffffff
                if key == "handle":
                    record[key] = category(unsigned)
                    record["same_hwnd"] = bool(current is not None and unsigned == current.value)
                else:
                    slot = 20 if key == "process" else 21
                    record[key] = "same" if unsigned == query(item, slot, out=I).value else "different"
            elif value.vt == 11 and key not in ("handle", "role", "process"):
                record[key] = {0: False, 65535: True}.get((value.value or 0) & 65535, "invalid")
            else:
                record[key] = "empty" if value.vt == 0 else "other-type"
        finally:
            require(c.windll.oleaut32.VariantClear(c.byref(value)) == 0, "variant-clear")


def host_relations(hwnd, owner, leaf, nearest, r):
    # Same raw UIA ancestor already reached on this leaf. Repeat the candidate
    # cache normalization separately. Only boolean relations leave the VM.
    who, handle, focus = owner
    active(hwnd, *owner)
    def relation(native):
        if native is None:
            return {"available": False}
        if not native:
            return {"available": True, "zero": True}
        process_id = wt.DWORD()
        thread = user.GetWindowThreadProcessId(P(native), c.byref(process_id))
        same_process = bool(thread and process_id.value == who)
        a = dict(available=True, zero=False, same_pid=same_process)
        if same_process:
            a.update(root=native == hwnd, focus=native == focus, visible=bool(user.IsWindowVisible(P(native))),
                     descendant=bool(user.IsChild(P(hwnd), P(native))),
                     contains_focus=bool(user.IsChild(P(native), P(focus))),
                     below_focus=bool(user.IsChild(P(focus), P(native))),
                     same_root_tid=thread == user.GetWindowThreadProcessId(P(hwnd), None),
                     same_focus_tid=thread == user.GetWindowThreadProcessId(P(focus), None))
        return a
    n = query(nearest, 36, out=c.c_size_t, optional=True)
    strict_metadata(hwnd, focus, leaf, r)
    r["raw"] = relation(n.value if n is not None else None)
    r["focus_is_root"] = focus == hwnd
    native = query(leaf, 36, out=c.c_size_t, optional=True)
    if native:
        r["direct"] = True
    elif native is not None:
        zero = query(uia, 23, I(30020), StatusArg(3, (c.c_ushort * 3)(), 0, None))
        inverse = query(uia, 31, zero)
        walker = query(uia, 13, inverse)
        for key in ("default_cache", "raw_cache"):
            cache = query(uia, 20)
            cache_param(cache, 7, 1)
            if key == "raw_cache":
                cond = query(uia, 17)
                set_filter = c.WINFUNCTYPE(c.c_long, P, P)(
                    c.cast(cache, c.POINTER(c.POINTER(P)))[0][9])
                require(cond and set_filter(cache, cond) == 0, "raw-condition")
            for prop in (30020, 30002):
                cache_param(cache, 3, prop)
            host = query(walker, 14, leaf, cache, optional=True)
            result = r[key] = dict(normalized=bool(host))
            if host:
                cached = query(host, 68, out=c.c_size_t, optional=True)
                current = query(host, 36, out=c.c_size_t, optional=True)
                proc = query(host, 52, out=I, optional=True)
                result["cached"] = relation(cached.value if cached is not None else None)
                result["current"] = relation(current.value if current is not None else None)
                result["same_handle"] = bool(cached and current and cached.value == current.value)
                result["pid_matches"] = bool(proc and proc.value == who)
                result["same_node"] = bool(query(uia, 3, host, nearest, out=I).value)
                result["is_leaf"] = bool(query(uia, 3, host, leaf, out=I).value)
    active(hwnd, *owner)
    require(query(uia, 3, leaf, query(uia, 8), out=I).value, "changed-during-read")


def tree_stats(tree):
    rows = tree["elements"] + tree.get("observations", [])
    return dict(depth=max((x.get("depth", 0) for x in rows), default=0), total=len(rows),
                edit=sum(x.get("role") == "Edit" for x in rows),
                document=sum(x.get("role") == "Document" for x in rows),
                status=sum(x.get("role") == "StatusBar" for x in rows))


def direct_transition(history, draft, final=False):
    # Permit a null transition between surfaces, never an intervening window
    # or a return to the source after any observed Draft foreground.
    items = [value for _, value in history]
    require(items and items[0] == "source" and all(
        item in ("source", "null", draft) for item in items), "foreign-or-lost-focus")
    if draft in items:
        require(all(item == draft for item in items[items.index(draft):]), "handoff-lost")
    if final:
        require(items[-1] == draft, "no-draft-foreground")


def wait_draft(draft, origin, owner):
    stage("draft-handoff")
    stats = report["handoff"] = dict(samples=0, stable=0, source=0)
    deadline = sensor.start + 3.0
    while time.monotonic() < deadline:
        live(owner[1], owner[0])
        info = eligible_window(draft, pid, process)
        front = user.GetForegroundWindow()
        sensor.sample()
        direct_transition(sensor.log, draft)
        stats["samples"] += 1
        if front == draft and info.active == info.focus == draft:
            stats["stable"] += 1
            if stats["stable"] == 3:
                foreground(draft)
                require(time.monotonic() < deadline, "late-handoff")
                sensor.mark("stable_draft")
                report["natural_focus"] = True
                return
        else:
            require(front in (origin, draft, None) and not stats["stable"], "handoff-lost")
            stats["source"] += int(front == origin)
        time.sleep(.06)
    sensor.mark("deadline")
    sensor.sample()
    if stats["source"] == stats["samples"] >= 3 and all(k == "source" for _, k in sensor.log):
        active(origin, *owner)
        unchanged(draft)
        peer_read(origin, owner, "after-wait", old_leaf)
        active(origin, *owner)
        require_only("source")
        report["source_still_empty"] = True
    require(False, "no-draft-foreground")


def topmost(draft):
    # Only the already identified, visible Texzi draft. No activation.
    try:
        if not user.IsWindowVisible(P(draft)) or pid_of(draft) != pid:
            return None
        style = user.GetWindowLongW
        kernel.SetLastError(0)
        flags = style(P(draft), -20)
        if flags or not kernel.GetLastError():
            return bool(flags & 8)
    except Exception:
        return None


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
    require(class_name(hwnd) == "Notepad" and user.GetDlgItem(w, 15) == edit
            and class_name(edit) == "Edit" and user.GetParent(e) == hwnd
            and user.GetDlgCtrlID(e) == 15 and user.IsWindowUnicode(e))
    style = user.GetWindowLongW(e, -16)
    require(style & 4 and not (style & (0x800 | 0x20)))
    if focused:
        active(hwnd, who, handle, edit)


def fixed_value(leaf, goal, r):
    # Only a confirmed nonpassword, same-process synthetic field on this
    # fresh VM. Compare against a known short literal and free immediately.
    require(goal == "" and not r["password"] and r["focus"])
    require(report["scene"] == "recall")
    pat = query(leaf, 14, I(10002), c.cast(iid("a94cd8b1-0844-4cd6-9d2d-640537ab39e9"), P), optional=True)
    r["value_pattern"] = bool(pat)
    if not pat:
        return False
    require(not query(pat, 5, out=I).value, "read-only")
    value = query(pat, 4, out=StringOut, optional=True)
    r["value_read"] = bool(value)
    if not value:
        return False
    try:
        size = c.windll.oleaut32.SysStringLen(P(value.value))
        r["exact_value"] = (size == len(goal.encode("utf-16-le")) // 2 and
                            c.string_at(value.value, 2 * size) == goal.encode("utf-16-le"))
        return r["exact_value"]
    finally:
        c.windll.oleaut32.SysFreeString(P(value.value))


def native_anchor(hwnd, owner, leaf, goal, left, r):
    who, handle, focus = owner
    classic(owner, hwnd, True)
    require(query(leaf, 36, out=c.c_size_t).value == focus)
    # Read-only, no strings or pointers passed into the other process.
    def field(code):
        require(code in (0x000E, 0x00B0))
        classic(owner, hwnd, True)
        out = c.c_size_t()
        require(user.SendMessageTimeoutW(P(focus), code, 0, 0, 2, 100, c.byref(out)), "edit-query")
        return out.value
    length = field(0x000E)
    pair = field(0x00B0)
    r["native_length"] = length == len(goal.encode("utf-16-le")) // 2
    r["native_position"] = (pair < 0xFFFFFFFF and pair >> 16 == pair & 65535
                            and pair >> 16 == len(left.encode("utf-16-le")) // 2)
    require(r["native_length"] and r["native_position"], "edit-position")
    require(fixed_value(leaf, goal, r) or (length == 0 and not r.get("value_read")), "edit-content")
    require(length == field(0x000E) and pair == field(0x00B0), "edit-moved")
    classic(owner, hwnd, True)


def peer_read(hwnd, owner, tag, anchor=None):
    who, handle, focus = owner
    stage("peer-" + tag)
    active(hwnd, *owner)
    tree = state(hwnd, who=who)
    active(hwnd, *owner)
    r = report.setdefault("frames", {})[tag] = {"tree": tree_stats(tree)}
    require(report["scene"] == "recall" and (who, hwnd) == pad_source)
    classic(owner, hwnd, True)
    row = one(tree, ("Edit",))
    require(not row.get("offscreen") and "Notepad" in tree["window_title"], "classic-editor")
    leaf = query(uia, 8)
    require(query(leaf, 20, out=I).value == who, "focus-process")
    role = query(leaf, 21, out=I).value
    r["role"] = role if role in (50004, 50020, 50025, 50030) else "other"
    for n, k in ((26, "focus"), (28, "enabled"), (35, "password"), (38, "offscreen")):
        r[k] = bool(query(leaf, n, out=I).value)
    require(r["enabled"] and not r["offscreen"] and r["focus"], "unsafe-leaf")
    node, walker, root = leaf, query(uia, 16), query(uia, 6, P(hwnd))
    r["web_document"] = False
    for level in range(96):
        require(query(node, 20, out=I).value == who, "ancestor-process")
        if level and query(node, 21, out=I).value == 50030:
            r["web_document"] = True
        native = query(node, 36, out=c.c_size_t, optional=True)
        if native:
            require(user.GetAncestor(P(native.value), 2) == hwnd, "unrelated")
            break
        if query(uia, 3, root, node, out=I).value:
            break
        node = query(walker, 3, node)
    else:
        require(False, "ancestor")
    r["depth"] = level
    if anchor:
        r["same_leaf"] = bool(query(uia, 3, anchor, leaf, out=I).value)
        require(r["same_leaf"], "changed-leaf")
    require(not r["password"] and r["role"] != "other", "unexpected-control")
    if not anchor:
        host_relations(hwnd, owner, leaf, node, r)
    native_anchor(hwnd, owner, leaf, "", "", r)
    require(query(uia, 3, query(uia, 8), leaf, out=I).value, "changed-during-read")
    active(hwnd, *owner)
    passed(tag + "-exact")
    return leaf


def recall(hwnd, owner, draft):
    global old_leaf
    old_leaf = peer_read(hwnd, owner, "source")
    with Switch(hwnd, "invoke") as tap:
        tap.draft = draft
        require_only("source")
        unchanged(draft)
        require_only("source")
        report["preexisting"] = True
        peer_read(hwnd, owner, "source-final", old_leaf)
        require_only("source")
        act_once("invoke", hwnd, "hotkey", owner=owner)
        wait_draft(draft, hwnd, owner)
        foreground(draft)
        unchanged(draft)
        foreground(draft)
        direct_transition(sensor.log, draft, True)
        passed("same-draft-foreground")
        witness(draft, "empty")
        foreground(draft)
        unchanged(draft)
        foreground(draft)
        classic(owner, hwnd, False)
        direct_transition(sensor.log, draft, True)
    direct_transition(tap.log, draft, True)
    report.update(returned_same_draft=True, unbound_after=True, direct_ready=True)
    passed("same-empty-caret")


def peer_launch(draft, level, account):
    global pad_source
    stage("peer-profile")
    image = Path(os.environ["SystemRoot"]) / "System32/notepad.exe"
    title, args = "Untitled - Notepad", []
    require(user.GetForegroundWindow() in (main, draft), "interrupted")
    same_pair(draft)
    stage("peer-launch")
    require(image.is_file() and image.resolve() == image)
    report["peer_image"] = sha(image.read_bytes())
    start = stamp()
    launched = call("launch_app", path=str(image), additional_arguments=args, start_minimized=False)
    # Keep even a coarse OS creation timestamp inside the guarded interval.
    # An earlier or different process is still rejected.
    time.sleep(.12)
    who = launched["pid"]
    require(type(who) is int and who > 0 and who != pid and session(who) == session(driver.pid))
    handle = kernel.OpenProcess(0x101000, False, who)
    require(handle)
    try:
        pin(handle, start)
        own_image(handle, image)
        require(identity(handle) == (level, account) and level == 8192)
        def find():
            live(handle, who)
            result = call("list_windows", pid=who, on_screen_only=True)
            rows = result if isinstance(result, list) else result["windows"]
            require(len(rows) <= 1, "source-count")
            matches = [int(r["window_id"]) for r in rows if
                       title in r.get("title", r.get("window_title", ""))]
            require(len(matches) <= 1)
            return matches[0] if matches else None
        stage("peer-window")
        time.sleep(3.25)
        hwnd = wait_for(find, 16)
        eligible_window(hwnd, who, handle)
        pad_source = (who, hwnd)
        report["source_setup"] = "already-front"
        if user.GetForegroundWindow() != hwnd:
            require(user.GetForegroundWindow() in (draft, main), "foreign-before-source")
            same_pair(draft)
            eligible_window(hwnd, who, handle)
            require(user.GetForegroundWindow() in (draft, main), "changed-before-source")
            report["source_setup"] = "pending"
            check_activation(call("bring_to_front", pid=who, window_id=hwnd), hwnd, field="source_activation")
            report["source_setup"] = "requested"
        time.sleep(.55)
        focus = eligible_window(hwnd, who, handle).focus
        require(focus and user.GetAncestor(P(focus), 2) == hwnd)
        active(hwnd, who, handle, focus)
        state(hwnd, who=who)
        time.sleep(.8)
        active(hwnd, who, handle, focus)
        start_metadata()
        try:
            require(find() == hwnd)
            recall(hwnd, (who, handle, focus), draft)
        finally:
            release_metadata()
    finally:
        kernel.CloseHandle(P(handle))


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


def observe():
    global driver, main, pid, report, schema, process, FIX, guard, prefs
    report = json.loads(REPORT.read_text(encoding="ascii"))
    require(report["stage"] == "driver-sealed")
    scene = os.environ["SCENE"]
    require(scene == report["scene"])
    require(scene in SCENES and report["head"] == HEAD)
    report.update(assisted=False, natural_focus=False, direct_ready=False)
    report["observer"] = "warm-tree"
    report["mode"] = "recall"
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
    work = parent / ("texzi-164-" + os.urandom(16).hex())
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
        stage("hotkey-contract")
        report["hotkey_contract"] = hotkey_contract(schema)
        require(all(report["hotkey_contract"].values()), "unsupported-hotkey")
        tools = set(schema)
        require({"check_permissions", "launch_app", "get_window_state", "list_windows",
                 "run_steps", "click", "hotkey"} <= tools)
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
            draft = registration(launch_returned)
            passed("own-window")
            peer_launch(draft, child_level, runner_user)
        finally:
            kernel.CloseHandle(c.c_void_p(process))
    finally:
        if driver.poll() is None and "end_session" in globals().get("schema", {}):
            call("end_session", session="native-check")
        driver.stdin.close()
        driver.wait(timeout=8)
    require(list(report["actions"]) == [*SETUP, "invoke"] and all(
        a == "ack" for a in report["actions"].values()))
    require(report["natural_focus"] and report["direct_ready"] and report["returned_same_draft"]
            and report["unbound_after"] and not report["assisted"] and "empty-focus" in report["checks"])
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
