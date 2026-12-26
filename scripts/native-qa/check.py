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

HEAD = "350706189b6e850dd4fbcfc47f50ea033ba37e9d"
TREE = "696a2ff46daa33625c65ad418d0340b945cdf3cf"
SCENES = ('pad-empty',)
CODE_SCENES = ("vscode-keys", "vscode-selection")
NEGATIVE = ("vscode-selection", "password", "button")
SETUP = ("settings", "bindings", "close-settings")
api = "https://api.github.com/repos/AiurArtanis/texzi"
CODE_REV = "5333c1dd678257d8b3d71cbd683e0923ad2d3d0d"
CODE_ZIP = "4e6ab3d7468ea9c0aeb743c81a38af44031605be9e410f62d6f830ed5e46d75a"
ZIP = "d8a984cfad3207abab60fdf80e14b9aeefb81f7676d6f71941611efa264abf7c"
EXE = "343d6e7667e2851e3c914c43bbdc9589220c9369e686665595c49f868e185042"
REPO = "AiurArtanis/texzi"
ROOT = Path(os.environ["RUNNER_TEMP"]) / "tx-native"
REPORT = ROOT / "result.json"
GUI = ROOT / "package/texzi-app.exe"
FIX = ROOT / "Fixture"
DRIVER = ROOT / "driver"
CODE = ROOT / "code/Code.exe"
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
        "run_id": "51932296372",
        "attempt": "1",
        "artifact": "17907062382",
        "job": "160563835918",
        "bytes": 26703235,
        "merge_sha": "139f482ca04dc538c2ea0289a445e867a692c2f0",
        "envelope": "c6d079cb1cd76bb0b7dae4fa9b721c0aebbea04b485c822bd70be88634790f70",
        "portable": "2f3d06684dc8b47a060c8e1b2a46f27dd869b08da7505c6998d65be652ca5499",
        "gui": "ace1749bf745aed63b863ee704c787a3bd894ac2780c0311fd480d69fcc3ab67",
        "cli": "3107b5fde1857cfd4b2e29dd84bbf63adac81668b99fd0bda2a44860e6e41b34"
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
    require(run["head_branch"] == branch and run["check_suite_id"] == 140380948214)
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
    if report["scene"] in CODE_SCENES:
        stage("code-download")
        url = ("https://vscode.download.prss.microsoft.com/dbazure/download/stable/"
               + CODE_REV + "/VSCode-win32-x64-1.151.1.zip")
        editor = archive(read(url), CODE_ZIP)
        require(json.loads(editor.read(CODE_REV[:10] + "/resources/app/package.json"))["version"] == "1.151.1")
        require(json.loads(editor.read(CODE_REV[:10] + "/resources/app/product.json"))["commit"] == CODE_REV)
        editor.extractall(CODE.parent)
        require(not (CODE.parent / "data").exists())
        report["code"] = dict(revision=CODE_REV, archive=CODE_ZIP, image=sha(CODE.read_bytes()))
        require(report["code"]["image"] == "687df4b5cb1ba3858099dbeabe15e1b2b564ceae2b9533c59fcc709aa5b6806f")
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
    attempted = report.get("r8", {})
    if attempted.get("invoked") and (attempted.get("ack") is not True or report["scene"] in NEGATIVE):
        require(name in ("list_windows", "get_window_state", "end_session"), "read-only-after-invoke")
    if name == "launch_app":
        channels = report["channels"]
        require(channels.get("closed") and channels.get("ended") and channels.get("single_gui"))
        require(not channels.get("origin_attempted"))
        launch_whitelist(args)
        channels["origin_attempted"] = True
    if name == "run_steps":
        require(isinstance(audit, str) and audit in sent)
        plain69_rpc(audit, args)
    if "session" in schema[name]:
        args["session"] = "native-check"
    if name == "bring_to_front":
        # Only setup of the original synthetic host. Never activate a draft.
        require((not sent and args["pid"] == pid and args["window_id"] == main)
                or (sent == set(SETUP) and args["pid"] != pid and args["window_id"] != main),
                "activation-forbidden")
    if name == "run_steps" and audit == "invoke":
        require(report["scene"] in SCENES and sensor and sensor.label == "invoke")
        require(args["window_id"] == sensor.source and args["pid"] != pid)
        sensor.start_cursor = r6_cursor()
        require(sensor.start_cursor is not None, "cursor-unavailable")
        sensor.sample()
        require_only("source")
        report["r8"]["invoked"] = True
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
DRAFT = "nihao"
EXPECTED = "左🧭nihao右乙"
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
        if kind == "source" and self.label == "confirm":
            self.mark("origin_returned")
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


def act_once(tag, hwnd, tool, row=None, *, owner=None, **args):
    name = report["scene"]
    require(name == "pad-empty" and tag in (*SETUP, "invoke", "confirm", "undo"), "plain-only")
    require(name in SCENES and tag not in sent, "duplicate-action")
    require(guard.read_bytes() == ORIGINAL.encode(), "origin-changed")
    if name in NEGATIVE:
        allowed = set(SETUP) | {"invoke"}
        if name == "vscode-selection":
            allowed.update(("seed", "left1", "left2", "probe-left", "probe-return", "select-one"))
        require(tag in allowed, "negative-action")
    if "invoke" in sent:
        require(name not in NEGATIVE and (tag.startswith("letter-") or tag in
                ("confirm", "undo", "insert-line", "undo-line")), "after-invoke")
    if owner:
        if name == "local":
            require(owner == (pid, process, main) and hwnd == main and tag in ("invoke", "undo"))
        else:
            require(hwnd != main and owner[0] != pid)
    if tag in ("before-line", "insert-line", "undo-line", "collapse"):
        require(name == "vscode-keys")
    if tag == "select-one" or tag.startswith("probe-"):
        require(name in CODE_SCENES)
    if tag == "undo":
        require(report["actions"].get("confirm") == "ack" and owner, "undo-before-confirm")
    if tag == "confirm" or tag.startswith("letter-"):
        require("invoke" in sent and report["actions"].get("invoke") == "ack" and "confirm" not in sent,
                "invalid-draft-stage")
    if tag == "confirm":
        require(report.get("can_insert") and "filled-focus" in report["checks"] and
                all(report["actions"].get(t) == "ack" for t in TAGS69)
                and tool == "hotkey", "not-filled")
    if tool == "click":
        require(row is not None and hwnd == main and not owner and not args
                and tag in ("settings", "bindings", "close-settings") and "seed" not in sent)
    else:
        require(row is None and (hwnd != main or (name == "local" and owner)))
    if tag == "invoke":
        require(report.get("registered") and report.get("chord_visible") and
                CHORD == "Ctrl+Alt+F9" and owner and tool == "hotkey"
                and all(report["actions"].get(t) == "ack" for t in SETUP))
        key = {"vscode-keys": "before-verified", "vscode-selection": "known-selection",
               "local": "origin-focus", "editable": "right2-exact", "pad-empty": "empty-exact",
               "pad": "left2-exact", "input": "left2-exact", "textarea": "left2-exact",
               "password": "known-password", "button": "known-button"}[name]
        require(key in report["checks"], "source-unproven")
    if tag.startswith("letter-") or tag == "confirm":
        require(report.get("direct_ready") and report.get("natural_focus")
                and not report["assisted"] and "empty-focus" in report["checks"]
                and hwnd == direct_draft and not owner, "unproven-handoff")
    stage(tag)
    if row is not None:
        require(tool == "click" and "invoke" in row.get("actions", []) and not row.get("offscreen"))
        args["element_token"] = row["element_token"]
    require(not any(k in args for k in ("pid", "window_id", "delivery_mode")))
    if tool == "hotkey":
        combos = {"invoke": ["ctrl", "alt", "f9"], "confirm": ["ctrl", "return"], "undo": ["ctrl", "z"]}
        combos["select-one"] = ["shift", "right"]
        combos.update({k + "-line": ["ctrl", "c"] for k in ("before", "insert", "undo")})
        require(tag in combos and args == {"keys": combos[tag]}, "invalid-chord")
    elif tool == "type_text":
        require(tag == "seed" and owner and args == dict(text=ORIGINAL, literal=True, delay_ms=35))
    elif tool == "press_key" and tag.startswith("letter-"):
        names = {"letter-" + str(i): key for i, key in enumerate(DRAFT)}
        require(tag in names and not owner)
        require(args == {"key": names[tag]}, "unexpected-key")
    elif tool == "press_key" and tag in ("right1", "right2"):
        require(report["scene"] == "editable" and owner and hwnd != main
                and args == {"key": "right"} and "seed" not in sent
                and ("static-exact" if tag == "right1" else "right1-exact") in report["checks"])
    elif tool == "press_key":
        require(tag in ("left1", "left2", "probe-left", "probe-return", "collapse") and args == {"key": "right" if tag == "probe-return" else "left"})
    else:
        require(tool == "click")
    require(bool(owner) == (tag in ("seed", "left1", "left2", "right1", "right2", "probe-left", "probe-return", "invoke",
                                     "undo", "before-line", "insert-line", "undo-line", "select-one", "collapse")))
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
        active(hwnd, who, owner[1], owner[2])
    else:
        foreground(hwnd)
    if sensor:
        sensor.start = time.monotonic()
        sensor.phase = "call"
        sensor.sample()
        require_only("source" if tag == "invoke" else hwnd)
    if tag == "invoke" and name == "vscode-keys":
        require(user.GetClipboardSequenceNumber() == copy_ticket[0], "clipboard-changed")
    mode = "foreground"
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
    if tool in ("hotkey", "type_text", "press_key"):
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
    act_once("close-settings", main, "click", one(tree, ("Button",), ("关闭设置标签",)))
    wait_for(lambda: content(state(main), ORIGINAL, 3))
    passed("registered-origin")


def body(tree, kind):
    if kind in ("origin", "returned"):
        require(report["scene"] == "local" and
                (content(tree, ORIGINAL, 3) if kind == "origin" else content(tree, EXPECTED, 8)))
        row = one(tree, ("Edit",))
        require(not row.get("offscreen"))
        return row["screenshot_frame"]
    words = strings(tree)
    require(binding(words) == report["binding"], "binding-changed")
    require(one(tree, ("Button",), ("富文本",)).get("selected") is True)
    if kind == "empty":
        label = "\u200b写下想法…"
        require(not any(r.get("label") == "回填" and r.get("enabled") for r in tree["elements"]))
    else:
        label = DRAFT
        report["can_insert"] = any(r.get("label") == "回填" and r.get("enabled")
                                   and "invoke" in r.get("actions", []) and not r.get("offscreen")
                                   for r in tree["elements"])
    row = one(tree, ("Button",), (label,))
    rect = row["screenshot_frame"]
    require(not row.get("offscreen") and rect["w"] >= 300 and rect["h"] >= 90)
    return rect


def check_draft_text(hwnd, goal=DRAFT):
    # One dispatch. Only bound, unchanged foreground and one visible rich
    # surface. Allow delayed paint of our own prefixes, no additional input.
    stage("draft-readback")
    stats = report.setdefault("filled", {})[str(len(goal))] = {}
    deadline = time.monotonic() + 1.5
    while True:
        foreground(hwnd)
        images = []
        tree = state(hwnd, images)
        foreground(hwnd)
        require(binding(strings(tree)) == report["binding"], "binding-changed")
        require(one(tree, ("Button",), ("富文本",)).get("selected") is True)
        rows = [r for r in tree["elements"] if r.get("role") == "Button"
                and (r.get("screenshot_frame") or {}).get("w", 0) >= 300
                and (r.get("screenshot_frame") or {}).get("h", 0) >= 90
                and not r.get("offscreen")]
        stats.update(rows=len(rows), reads=stats.get("reads", 0) + 1,
                     exact_label=goal in strings(tree),
                     exact_button=any(r.get("label") == goal for r in rows))
        require(len(rows) == 1, "draft-surface")
        label = rows[0].get("label", "")
        stats.update(placeholder=label == "\u200b写下想法…", prefix=bool(label and goal.startswith(label)),
                     hidden_prefix=label == "\u200b" + goal,
                     trailing_line=label in (goal+"\n", goal+"\r\n"))
        stats["can_insert"] = any(r.get("role") == "Button" and r.get("label") == "回填"
                                  and r.get("enabled") for r in tree["elements"])
        stats["other_exact"] = any(r.get("role") != "Button" and
                                    (r.get("label") == goal or r.get("value") == goal)
                                    for r in tree["elements"])
        if stats["exact_button"]:
            return
        require(stats["prefix"] or stats["placeholder"], "draft-text")
        if time.monotonic() >= deadline:
            stats["pixels"] = surface_change(rows[0]["screenshot_frame"], images)
            require(False, "draft-not-ready")
        time.sleep(.08)


def draft_keys(hwnd):
    # New scene only. No fallback from type_text. Observe exact cumulative
    # draft after each real key. No continuation on composition or loss.
    for i, key in enumerate(DRAFT):
        foreground(hwnd)
        act_once("letter-" + str(i), hwnd, "press_key", key=key)
        check_draft_text(hwnd, DRAFT[:i + 1])
        if i == 0:
            report["first_letter_verified"] = True
            passed("first-letter-verified")
    witness(hwnd, "filled")


empty_views = []


def surface_change(rect, current):
    if not (len(empty_views) == 2 and rect == empty_views[0] and len(current) == 1):
        return "unknown"
    exe = Path(os.environ["ProgramFiles"]) / "PowerShell/7/pwsh.exe"
    payload = dict(rect=rect, frames=empty_views[1] + current, kind="compare")
    result = subprocess.run([exe, "-NoProfile", "-NonInteractive", "-File",
                             Path(__file__).with_name("blink.ps1")],
                            input=json.dumps(payload).encode("ascii"),
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15)
    return {21: "same", 22: "changed"}.get(result.returncode, "unknown")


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
    if kind == "empty":
        empty_views[:] = [bounds, images[:]]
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


def compare(a, b, start=0, end=0):
    if not a or not b:
        return None
    v = query(a, 5, I(start), b, I(end), out=I, optional=True)
    return None if v is None else (v.value > 0) - (v.value < 0)


def ranges(leaf, r):
    patterns = {}
    for n, k in ((10014, "text"), (10024, "text2"), (10032, "textEdit"), (10002, "value")):
        got = query(leaf, 16, I(n), optional=True)
        patterns[k] = bool(got) if got is not None else None
    r["patterns"] = patterns
    choice = None
    if patterns["text"]:
        text = query(leaf, 14, I(10014), c.cast(iid("32eba289-3583-42c9-9c59-3b6d9a1e9b6a"), P), optional=True)
        choices = query(text, 5, optional=True) if text else None
        r["selection"] = "error" if choices is None else "null" if not choices else "array"
        if choices:
            r["count"] = query(choices, 3, out=I).value
            if r["count"] == 1:
                choice = query(choices, 4, I(0), optional=True)
                r["collapsed"] = compare(choice, choice, 0, 1) == 0
                doc = query(text, 7, optional=True)
                r["at_start"] = compare(choice, doc) == 0
                r["at_end"] = compare(choice, doc, 1, 1) == 0
    if patterns["text2"]:
        text2 = query(leaf, 14, I(10024), c.cast(iid("506a921a-fcc9-409f-b23b-37eb74106872"), P), optional=True)
        flag = I()
        caret = query(text2, 10, c.pointer(flag), optional=True) if text2 else None
        r["caret_active"] = bool(flag.value) if caret else None
        r["caret_selection"] = compare(caret, choice)
    return query(choice, 3, optional=True) if choice else None


# A moving physical caret is only corroboration. Keep coordinates in memory.
class Child(c.Structure):
    _fields_ = [("vt", c.c_ushort), ("payload", c.c_ubyte * 22)]


def caret_box(focus, r):
    caret = P()
    hr = c.windll.oleacc.AccessibleObjectFromWindow(
        P(focus), c.c_uint(0xfffffff8), iid("618736e0-3c3d-11cf-810c-00aa00389b71"), c.byref(caret))
    r["msaa"] = "no-object"
    if hr != 0 or not caret:
        return None
    refs.append(caret)
    location = c.cast(caret, c.POINTER(c.POINTER(P)))[0][22]
    get_box = c.WINFUNCTYPE(c.c_long, P, *([c.POINTER(I)] * 4), Child)(location)
    box = [I() for _ in range(4)]
    if get_box(caret, *(c.byref(v) for v in box), Child(3)) or box[3].value <= 0:
        r["msaa"] = "no-rectangle"
        return None
    r["msaa"] = "present"
    return tuple(v.value for v in box)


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


def shown_edits(host, who, focus):
    # VT_I4, UIA_ControlTypePropertyId, UIA_EditControlTypeId.
    cond = query(uia, 23, I(30003), StatusArg(3, (c.c_ushort * 3)(), 50004, None), optional=True)
    items = query(host, 6, I(4), cond, optional=True) if cond else None
    n = query(items, 3, out=I, optional=True) if items else None
    result = {"total": n.value if n else (0 if n is not None else None)}
    if n is None or n.value not in range(17):
        return result
    visible = matched = 0
    for index in range(n.value):
        edit = query(items, 4, I(index), optional=True)
        proc = query(edit, 20, out=I, optional=True) if edit else None
        if proc is None or proc.value != who:
            return result
        off = query(edit, 38, out=I, optional=True)
        if off is None:
            return result
        if off.value:
            continue
        visible += 1
        if query(uia, 3, edit, focus, out=I).value and query(edit, 26, out=I).value:
            matched += 1
    result.update(visible=visible, same_focus=matched, unique_focus=visible == matched == 1)
    return result


def status_id(root, who, labels):
    # Exact authored status item only. Never read Name or Value on an editor.
    # A missing ID cannot distinguish unsupported from inaccessible.
    a = c.windll.oleaut32
    a.SysAllocString.restype = P
    data = P(a.SysAllocString(c.c_wchar_p("status.editor.selection")))
    require(data and c.sizeof(StatusArg) == 24, "status-argument")
    try:
        cond = query(uia, 23, I(30011), StatusArg(8, (c.c_ushort * 3)(), data, None), optional=True)
    finally:
        a.SysFreeString(data)
    result = {"filter": bool(cond)}
    if not cond:
        return result
    items = query(root, 6, I(4), cond, optional=True)
    count = query(items, 3, out=I, optional=True) if items else None
    if count is None:
        return result
    result.update(count=count.value, own=0, visible=0, exact=0)
    if not 0 <= count.value <= 4:
        return result
    for i in range(count.value):
        item = query(items, 4, I(i), optional=True)
        proc = query(item, 20, out=I, optional=True) if item else None
        if proc is None or proc.value != who:
            continue
        result["own"] += 1
        off = query(item, 38, out=I, optional=True)
        rect = query(item, 43, out=wt.RECT, optional=True)
        result["bounds"] = bool(rect and rect.bottom > rect.top and rect.right > rect.left)
        if off is None or off.value or not result["bounds"]:
            continue
        result["visible"] += 1
        role = query(item, 21, out=I, optional=True)
        if role is None or role.value not in (50000, 50020, 50025, 50026, 50033, 50032):
            continue
        result["role"] = role.value
        result["unfocused"] = not query(item, 26, out=I).value
        if query(item, 35, out=I).value or not result["unfocused"]:
            continue
        name = query(item, 23, out=StringOut, optional=True)
        if name:
            try:
                size = a.SysStringLen(P(name.value))
                if 0 < size <= 64:
                    title = c.wstring_at(name.value, size)
                    result["single"] = bool(re.fullmatch(
                        r"(?:Ln [1-9][0-9]*, Col [1-9][0-9]*|Line [1-9][0-9]*, Column [1-9][0-9]*|"
                        r"行 [1-9][0-9]*(?:，列 |, 列 )[1-9][0-9]*|第 [1-9][0-9]* 行，第 [1-9][0-9]* 列)", title))
                    if title in labels:
                        result["exact"] += 1
            finally:
                a.SysFreeString(P(name.value))
    return result


def tree_stats(tree):
    rows = tree["elements"] + tree.get("observations", [])
    return dict(depth=max((x.get("depth", 0) for x in rows), default=0), total=len(rows),
                edit=sum(x.get("role") == "Edit" for x in rows),
                document=sum(x.get("role") == "Document" for x in rows),
                status=sum(x.get("role") == "StatusBar" for x in rows))


def host_read(hwnd, owner, tag, sample, anchor=None):
    stage("code-" + tag)
    who, handle, focus = owner
    active(hwnd, *owner)
    tree = state(hwnd, who=who)
    active(hwnd, *owner)
    if tag == "empty":
        report["first_tree"] = tree_stats(tree)
        # Existing origin only. Let the first accessibility request hydrate
        # the tree. Never use the first snapshot for input.
        time.sleep(.8)
        active(hwnd, *owner)
        tree = state(hwnd, who=who)
        active(hwnd, *owner)
    info = eligible_window(hwnd, who, handle)
    r = report.setdefault("frames", {})[tag] = {
        "focus_root": user.GetAncestor(P(focus), 2) == hwnd,
        "focus_child": focus != hwnd, "caret_hwnd": bool(info.caret),
        "caret_rect": info.rect.bottom > info.rect.top,
        "untitled": "Untitled-1" in tree["window_title"],
    }
    require(r["focus_root"] and r["untitled"], "editor-window")
    words = strings(tree)
    r["tree"] = tree_stats(tree)
    r["overtype_visible"] = any(w == "OVR" or w.upper() == "OVERTYPE" for w in words)
    require(not r["overtype_visible"], "overtype")
    require(r["tree"]["edit"] == 1, "ambiguous-editor")
    # Full single-caret label only. Never drop a selection suffix.
    status = {w for w in words if re.match(r"^(?:Ln|Line)\s+\d+,\s*Col(?:umn)?\s+\d+|\d+ selections\b", w)}
    hits = [m for w in status for m in
            [re.fullmatch(r"(?:Ln|Line) 1, Col(?:umn)? ([1-9]\d?)(?: \(([1-9]\d*) selected\))?", w)] if m]
    r["status_seen"] = bool(status)
    r["unique_status"] = len(status) == len(hits) == 1
    r["column"] = int(hits[0][1]) if r["unique_status"] else None
    r["selection_badge"] = any(" selected" in w or " selections" in w for w in status)
    r["selected_one"] = r["unique_status"] and hits[0][2] == "1"
    r["line"] = any(sample == w.rstrip("\r\n") for w in words) if sample else None
    r["editor_label"] = any("editor content" in w.lower() for w in words)
    leaf = query(uia, 8)
    require(query(leaf, 20, out=I).value == who, "focus-process")
    role = query(leaf, 21, out=I).value
    r["role"] = role if role in (50004, 50020, 50025, 50030) else "other"
    for n, k in ((26, "focus"), (28, "enabled"), (35, "password"), (38, "offscreen")):
        r[k] = bool(query(leaf, n, out=I).value)
    require(not r["password"] and r["enabled"] and not r["offscreen"] and r["focus"], "unsafe-leaf")
    node = leaf
    root = query(uia, 6, P(hwnd))
    walker = query(uia, 16)
    for level in range(96):
        r["depth"] = level
        require(query(node, 20, out=I).value == who, "ancestor-process")
        native = query(node, 36, out=c.c_size_t, optional=True)
        if level == 0:
            r["leaf_hwnd"] = "error" if native is None else "present" if native else "zero"
        if native:
            r["root"] = user.GetAncestor(P(native.value), 2) == hwnd
            r["first_native_at"] = level
            break
        if query(uia, 3, root, node, out=I).value:
            r["root"] = True
            r["same_object_at"] = level
            break
        node = query(walker, 3, node)
    require(r.get("root"), "ancestor")
    if report["scene"] in CODE_SCENES:
        r["control_type"] = role if 50000 <= role <= 50040 else None
        require(native and user.GetAncestor(P(native.value), 2) == hwnd, "renderer")
        if tag == "empty":
            seed_host[:] = [node, native.value]
        else:
            require(len(seed_host) == 2 and seed_host[1] == native.value and
                    query(uia, 3, seed_host[0], node, out=I).value, "renderer-changed")
            r["same_renderer"] = True
    if tag in ("empty", "insert"):
        host_relations(hwnd, owner, leaf, node, r)
    if tag in ("selection", "before-retained"):
        strict_metadata(hwnd, focus, leaf, r)
    r["status_id"] = status_id(node, who, status)
    r["edits_in_host"] = shown_edits(node, who, leaf)
    active(hwnd, *owner)
    require(query(uia, 3, query(uia, 8), leaf, out=I).value, "changed-during-read")
    if report["scene"] in CODE_SCENES and tag.startswith("settling-"):
        # The view can expose a transient suggestion item. No keystroke,
        # focus recovery or alternative control while waiting for the *same*
        # unique original Edit to resume owning focus after the seed.
        require(anchor and r["status_id"].get("single") and r["column"] == 5 and
                not r["selection_badge"] and r["edits_in_host"].get("visible") == 1,
                "unstable-origin")
        r["same_seed_edit"] = bool(query(uia, 3, anchor[0], leaf, out=I).value)
        if not r["same_seed_edit"]:
            require(role != 50004 and not r["edits_in_host"].get("unique_focus"),
                    "different-editor")
            return None
        require(r["edits_in_host"].get("unique_focus"), "editor-focus")
    choice = ranges(leaf, r)
    if anchor:
        r["same_leaf"] = bool(query(uia, 3, anchor[0], leaf, out=I).value)
        r["relative"] = compare(choice, anchor[1])
        require(r["same_leaf"], "changed-leaf")
    active(hwnd, *owner)
    stage("code-" + tag)
    box = caret_box(focus, r)
    # Same HWND, same focused leaf only. Pixels never leave memory.
    bounds = query(leaf, 43, out=wt.RECT, optional=True)
    geometry = None
    r["bounds_ok"] = bounds is not None
    if bounds is not None:
        r["positive_width"] = bounds.right > bounds.left
        r["zero_width"] = bounds.right == bounds.left
        r["positive_height"] = bounds.bottom > bounds.top
        r["zero_height"] = bounds.bottom == bounds.top
    if bounds is not None and bounds.right >= bounds.left and bounds.bottom > bounds.top:
        geometry = (bounds.left, bounds.top, bounds.right, bounds.bottom)
    if box and geometry:
        r["msaa_same_top"] = box[1] == bounds.top
        r["msaa_same_height"] = box[3] == bounds.bottom - bounds.top
        r["msaa_to_right"] = box[0] > bounds.left + 2
        r["msaa_near_left"] = abs(box[0] - bounds.left) <= 2
        r["msaa_inside"] = bounds.left <= box[0] < bounds.right
        r["msaa_one_pixel"] = box[2] == 1
    if anchor and geometry and anchor[4]:
        r["same_leaf_rect"] = geometry == anchor[4]
    if anchor and box and anchor[3]:
        r["msaa_right_of_prior"] = box[0] > anchor[3][0]
        r["msaa_same"] = box == anchor[3]
    active(hwnd, *owner)
    if tag == "selection":
        require(r["role"] == 50004 and r["selection_badge"] and r["selected_one"], "one-selection-unproven")
        require(r["column"] == anchor[2]["column"] + 1, "selection-column")
        return leaf, choice, r, box, geometry
    require(r["role"] == 50004 and r["column"] and not r["selection_badge"], "no-editor-caret")
    require(r["editor_label"] or r["line"] or r.get("collapsed"), "editor-unknown")
    require(r.get("count", 1) == 1 and r.get("collapsed", True), "range")
    return leaf, choice, r, box, geometry


def read_probe(words):
    # Fixed metadata emitted by the candidate. Never return any label,
    # provider text or samples from unrelated controls.
    outcome = ("Busy|Timeout|Unavailable|Protected|Unrelated|ReadOnly|NativeEdit|CaretEdit|"
               "VirtualEdit|MissingPosition|AmbiguousProxy|NoReceipt|Submitted|Confirmed|"
               "SelectionConflict|Composing|FocusedEdit|FocusedDocument|Unsupported")
    suffix = re.compile(r" · B2/([0-9]{1,3})/(" + outcome + r")/([01])/([0-9]{1,4})"
                        r"((?:/v[0-9]{1,4}/(?:active|stale|late|changed|guard|request)(?:/p[0-5789])?|/f[0-9]{1,4}|/g[01](?:/e[0-4])?(?:/b[01]/h[0-9]{1,4})?|/k(?:[01]{3}/s[01-](?:/w[01]{3})?|-)/j(?:10|99|[0-9])|/native|/interrupted|/wait|/entry111"
                        r"|/[zq][1-9][0-9]?"
                        r"|/d(?:thread|previous|first|focus|body|hit|source|time(?:-noswitch|-notready)?|cancel|noswitch|notready|platform)){0,16})$")
    plain = set()
    for w in words:
        found = suffix.search(w)
        if found is None:
            plain.add(w)
            if " · B2/" in w:
                report["unknown_probe"] = True
            continue
        plain.add(w[:found.start()])
        step, evidence, allowed, elapsed, rest = found.groups()
        trace = dict(phase=int(step), evidence=evidence, permit=allowed == "1", entry_ms=int(elapsed))
        # These are diagnostic codes only. Visibility is checked by the
        # independent client hit-test, never inferred from an API return.
        lifts = re.findall(r"/z([0-9]+)", rest)
        drops = re.findall(r"/q([0-9]+)", rest)
        if lifts or drops:
            require(len(lifts) == rest.count("/wait") == 1 and "/wait/z" in rest
                    and 1 <= int(lifts[0]) <= 33 and len(drops) <= 1, "lift-code")
            trace["lift"] = int(lifts[0])
            if drops:
                code = int(drops[0])
                require(rest.index("/q") > rest.index("/z")
                        and (1 <= code <= 21 or code in (28, 29) or 34 <= code <= 38),
                        "withdraw-code")
                trace["withdraw"] = code
        visible = re.search(r"/v([0-9]+)/([a-z]+)", rest)
        focused = re.search(r"/f([0-9]+)", rest)
        panel = re.findall(r"/p([0-9]+)", rest)
        require(len(panel) <= 1 and rest.count("/v") <= 1, "ambiguous-panel")
        if panel:
            require(visible and rest[visible.end():].startswith("/p" + panel[0]), "unpaired-panel")
            trace["panel"] = int(panel[0])
        if visible:
            trace.update(visible_ms=int(visible[1]), decision=visible[2])
        if focused:
            trace.update(focus_ms=int(focused[1]))
        grant = re.findall(r"/g([01])", rest)
        probes = re.findall(r"/k(?:([01]{3})(?:/s([01-]))?|-)", rest)
        if len(grant) > 1 or len(probes) > 4:
            report["unknown_probe"] = True
            plain.discard(w[:found.start()])
            continue
        code = re.search(r"/e([0-4])", rest)
        if code:
            trace["grant_status"] = int(code[1])
        if grant:
            trace["grant"] = grant[0] == "1"
        confirmed = re.findall(r"/b([01])/h([0-9]{1,4})", rest)
        if confirmed:
            require(len(confirmed) == 1, "duplicate-bind")
            trace.update(source_confirmed=confirmed[0][0] == "1", capture_ms=int(confirmed[0][1]))
        if probes:
            shown = [int(n) for n in re.findall(r"/j([0-9]+)", rest)]
            require(len(shown) == len(probes), "unpaired-show")
            trace["show"] = shown
            trace["keys"] = [bits or "-" for bits, result in probes]
            if any(result for bits, result in probes):
                trace["set_foreground"] = [result or None for bits, result in probes]
        focus_bits = re.findall(r"/w([01]{3})", rest)
        if focus_bits:
            trace["first_focus"] = focus_bits
        for name in ("wait", "entry111"):
            if "/" + name in rest:
                trace[name] = True
        refusals = [bit[1:] for bit in rest.split("/") if bit.startswith("d")]
        if refusals:
            require(len(refusals) == 1 and not trace.get("entry111"),
                    "ambiguous-refusal")
            trace["entry_stop"] = refusals[0]
        if "/native" in rest:
            trace["native"] = True
        if "/interrupted" in rest:
            trace["interrupted"] = True
        if sensor and sensor.label == "invoke":
            for field in ("grant_status", "first_focus", "wait", "entry111", "interrupted"):
                if field in trace:
                    sensor.mark("saw_" + field)
        traces = report.setdefault("probe", [])
        if not traces or traces[-1] != trace:
            require(len(traces) < 20, "probe-unstable")
            traces.append(trace)
        if refusals:
            if sensor and sensor.label == "invoke":
                sensor.mark("entry_refused")
            raise Rejected("entry-refused")
    return plain


def current_probe(tree):
    words = {w for w in strings(tree) if " · B2/" in w}
    require(len(words) == 1 and not report.get("unknown_probe"), "missing-probe")
    read_probe(words)
    require(not report.get("unknown_probe") and report.get("probe"), "unknown-probe")
    return report["probe"][-1]


def check_veto(tree):
    # The negative cases test denial, independent of foreground transfer.
    reason = {"password": "Protected", "button": "Unsupported"}[report["scene"]]
    words = strings(tree)
    trace = current_probe(tree)
    require(tree["window_title"] == "闪写" and trace["phase"] == 1 and trace["evidence"] == reason
            and trace["permit"] is False and not any(p["permit"] for p in report["probe"])
            and "\u200b写下想法…" in words and "回填" not in words and
            not any(w.startswith("回填目标：") for w in words), "negative-permit")
    require(sent == {"settings", "bindings", "close-settings", "invoke"}, "negative-action")
    status = binding(words)
    require(status in ("expired", "unbound", "host-only", "copy-only", "no-adapter"), "sensitive-bound")
    return status


def binding(words):
    words = read_probe(words)
    require(not report.get("unknown_probe"), "unknown-probe")
    if any(w in words for w in ("原输入位置未能再次确认，草稿已保留，可手动复制", "回填目标不可用",
                                 "曾识别原输入框")) or any(re.fullmatch(r"曾识别 .+ 输入框", w) for w in words):
        return "expired"
    if "请直接切换到本次闪写" in words:
        return "switch-pending"
    if "已检测到文本区域，无法安全回填，可手动复制" in words:
        return "no-adapter"
    if "来自 Texzi 正文" in words:
        return "internal"
    if any("无法确认原输入控件" in w for w in words):
        return "host-only"
    if any("未锁定原输入框" in w for w in words):
        return "unbound"
    if "Ctrl+Shift+C 复制 · Ctrl+Enter 回填" in words:
        return "external"
    if "已识别输入框，无法精确回填，请手动复制" in words:
        return "no-adapter"
    if "Ctrl+Shift+C 复制 · Esc 关闭" in words:
        return "copy-only"
    return "unknown"


# In this single-use Windows VM only. Never clear, restore, paste or open
# arbitrary formats. Use VS Code's default copy-current-line on a collapsed
# caret. No app text is logged. Only CF_UNICODETEXT from our pinned process.
def observe_line(tag, hwnd, owner, frame, text):
    stage(tag + "-guard")
    active(hwnd, *owner)
    require(frame[2].get("collapsed") and not frame[2]["selection_badge"])
    require(user.OpenClipboard(None), "clipboard-busy")
    try:
        seq = user.GetClipboardSequenceNumber()
        if tag == "before":
            require(not user.GetClipboardOwner() and not user.CountClipboardFormats(), "not-empty")
        else:
            require(seq == copy_ticket[0], "clipboard-changed")
            pid_of(user.GetClipboardOwner(), owner[0])
    finally:
        user.CloseClipboard()
    active(hwnd, *owner)
    require(user.GetClipboardSequenceNumber() == seq)
    act_once(tag + "-line", hwnd, "hotkey", owner=owner, keys=["ctrl", "c"])
    stage(tag + "-verify")
    active(hwnd, *owner)
    wait_for(lambda: user.GetClipboardSequenceNumber() != seq, 2)
    active(hwnd, *owner)
    require(user.OpenClipboard(None), "clipboard-busy")
    try:
        pid_of(user.GetClipboardOwner(), owner[0])
        live(owner[1], owner[0])
        require(user.IsClipboardFormatAvailable(13))
        h = P(user.GetClipboardData(13))
        require(h)
        n = kernel.GlobalSize(h)
        require(0 < n <= 256)
        ptr = kernel.GlobalLock(h)
        require(ptr)
        try:
            raw = c.string_at(ptr, n)
            endings = ("", "\n", "\r\n")
            same = any(raw.startswith((text + e + "\0").encode("utf-16-le")) for e in endings)
            report.setdefault("line_verified", {})[tag] = same
            require(same, "different-line")
        finally:
            kernel.GlobalUnlock(h)
        copy_ticket[:] = [user.GetClipboardSequenceNumber()]
    finally:
        user.CloseClipboard()
    after = host_read(hwnd, owner, tag + "-retained", text, frame)
    require(after[2]["column"] == frame[2]["column"] and after[2]["collapsed"], "copy-moved")
    if frame[3]:
        require(after[3] == frame[3], "caret-moved")
    passed(tag + "-verified")
    return after


copy_ticket = []


direct_draft = None


def r6_cursor():
    pt = wt.POINT()
    return (pt.x, pt.y) if user.GetCursorPos(c.byref(pt)) else None


def r6_anchor(hwnd, owner, when):
    require(report["scene"] == "pad-empty" and active_sample[1:] == ["", ""], "wrong-origin")
    classic(owner, hwnd, when == "before")
    def query_edit(code):
        require(code in (0x000E, 0x00B0))
        classic(owner, hwnd, False)
        out = c.c_size_t()
        require(user.SendMessageTimeoutW(P(owner[2]), code, 0, 0, 2, 100, c.byref(out)), "edit-query")
        return out.value
    length, pair = query_edit(0x000E), query_edit(0x00B0)
    same = length == query_edit(0x000E) and pair == query_edit(0x00B0)
    classic(owner, hwnd, when == "before")
    valid = pair < 0xFFFFFFFF and pair >> 16 == (pair & 65535)
    bits = report["r8"][when] = dict(stable=same, collapsed=valid,
        original_length=length == 0, original_position=valid and (pair >> 16) == 0)
    require(all(bits.values()), "edit-changed")


def r6_body(tree, draft, when):
    info = eligible_window(draft, pid, process)
    require(tree["window_title"] == "闪写" and tree["pid"] == pid
            and int(tree["window_id"]) == draft, "draft-changed")
    body_row = one(tree, ("Button",), ("\u200b写下想法…",))
    rich_row = one(tree, ("Button",), ("富文本",))
    sample = report["r8"][when] = dict(
        visible_empty=not body_row.get("offscreen"), rich=rich_row.get("selected") is True,
        no_enabled_write=not any(r.get("label") == "回填" and r.get("enabled") for r in tree["elements"]),
        active=info.active == draft, key_focus=info.focus == draft,
        foreground=user.GetForegroundWindow() == draft)
    require(sample["visible_empty"] and sample["rich"] and sample["no_enabled_write"], "unexpected-draft")



def launch_whitelist(args):
    variant = report["scene"]
    require(variant in SCENES and sent == set(SETUP))
    work = FIX.parent
    if variant in CODE_SCENES:
        image = CODE
        argv = ["--user-data-dir=" + str(work / "isolated-code"), "--extensions-dir=" + str(work / "isolated-ext"),
                "--new-window", "--skip-welcome", "--skip-release-notes", "--disable-extensions", "--locale=en"]
    elif variant in ("input", "password", "button"):
        image = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft/Edge/Application/msedge.exe"
        argv = ["--user-data-dir=" + str(work / "private-edge"), "--no-first-run", "--no-default-browser-check",
                "--disable-extensions", "--disable-sync", "--disable-background-networking",
                "--app=" + (work / "only.html").as_uri()]
    else:
        image = Path(os.environ["SystemRoot"]) / "System32/notepad.exe"
        argv = []
    require(args == dict(path=str(image), additional_arguments=argv, start_minimized=False), "launch-not-fixture")


def r8_pointer(field):
    r = report["r8"]
    after = r6_cursor()
    r[field] = after is not None and sensor.start_cursor == after
    require(r[field], "pointer-changed")


def r8_roundtrip(hwnd, owner):
    r = report["r8"] = {}
    if report["scene"] == "pad-empty":
        r6_anchor(hwnd, owner, "before")
    try:
        act_once("invoke", hwnd, "hotkey", owner=owner, keys=["ctrl", "alt", "f9"])
    except Exception as exc:
        if not r.get("invoked") or report["actions"].get("invoke") != "pending":
            raise
        r["dispatch_failure"] = failure(exc)
        r["ack"] = False
        if sensor.phase == "call":
            sensor.mark("call_failed")
            sensor.phase = "after"
            sensor.sample()
    else:
        r["ack"] = True
    require(r.get("invoked") and sensor.phase == "after", "bad-diagnostic")
    sensor.sample()
    live(process, pid)
    live(owner[1], owner[0])
    require(all(k in ("source", "null") or type(k) is int for _, k in sensor.log), "other-window")
    if user.GetForegroundWindow() == hwnd:
        active(hwnd, *owner)
    r8_pointer("pointer_same_at_return")
    if driver.poll() is not None:
        r["transport_ended"] = True
        raise Rejected("transport-ended")
    stage("invoke-acked-read" if r["ack"] else "invoke-unacknowledged-read")


def r8_read_only(draft, hwnd, owner):
    # Marker in call() prohibits any action after an unacknowledged invocation.
    r = report["r8"]
    require(r["ack"] is False and report["actions"]["invoke"] == "pending")
    while time.monotonic() < sensor.start + 2.2:
        live(owner[1], owner[0])
        eligible_window(draft, pid, process)
        sensor.sample()
        direct_transition(sensor.log, draft)
        if user.GetForegroundWindow() == hwnd:
            active(hwnd, *owner)
        else:
            foreground(draft)
        time.sleep(.06)
    require(window(("闪写",)) == draft)
    last = state(draft)
    r6_body(last, draft, "draft_last")
    current_probe(last)
    report["binding"] = binding(strings(last))
    r["read_complete"] = True
    raise Rejected("hotkey-ack-missing")


def r8_before_entry(draft, hwnd, owner, initial):
    r = report["r8"]
    if r["ack"] is not True:
        r8_read_only(draft, hwnd, owner)
    if report["scene"] in ("password", "button"):
        check_veto(initial)
        wait_draft(draft, hwnd, owner)
        require(window(("闪写",)) == draft)
        last = state(draft)
        r6_body(last, draft, "draft_last")
        report["binding"] = check_veto(last)
        direct_transition(sensor.log, draft)
        if report["natural_focus"]:
            foreground(draft)
        else:
            active(hwnd, *owner)
            require_only("source")
        r["read_complete"] = True
        return
    wait_draft(draft, hwnd, owner)
    foreground(draft)
    require(window(("闪写",)) == draft)
    last = state(draft)
    current_probe(last)
    report["binding"] = binding(strings(last))
    require(report["binding"] == "external", "no-insert-route")
    normal_draft(last, "external")
    sensor.mark("body_ready")
    # Diagnostic UIA suffixes can advance the revision four times.
    # Never extend the 3 s direct handoff gate. Settle read-only BEFORE the
    # original ten-stable-frame witness, without changing that witness.
    while True:
        live(owner[1], owner[0])
        foreground(draft)
        sensor.sample()
        direct_transition(sensor.log, draft, True)
        trace = current_probe(last)
        require(trace.get("permit") is True and not trace.get("interrupted")
                and not trace.get("entry111"), "not-direct")
        if len(trace.get("keys", [])) == 4:
            break
        require(time.monotonic() < sensor.start + 6.0, "last-probe-missing")
        time.sleep(.09)
        last = state(draft)
        require(binding(strings(last)) == "external", "binding-changed")
    r6_body(last, draft, "draft_last")
    require(all(r["draft_last"].values()), "not-foreground")
    foreground(draft)
    report["focused_topmost"] = topmost(draft)
    require(report["focused_topmost"] is False, "draft-still-pinned")
    r["read_complete"] = True


def r8_finish(draft, hwnd, owner):
    r = report["r8"]
    sensor.sample()
    direct_transition(sensor.log, draft)
    live(process, pid)
    live(owner[1], owner[0])
    if report["scene"] == "pad-empty":
        r6_anchor(hwnd, owner, "after")
    if user.GetForegroundWindow() == hwnd:
        active(hwnd, *owner)
        require_only("source")
    else:
        foreground(draft)
    r["draft_foreground_observed"] = any(k == draft for _, k in sensor.log)
    r8_pointer("pointer_same")
    require(guard.read_bytes() == ORIGINAL.encode())





def obtain_draft(hwnd, owner):
    global direct_draft
    report.update(assisted=False, natural_focus=False, direct_ready=False, first_letter_verified=False)
    with Switch(hwnd, "invoke") as report_signal:
        r8_roundtrip(hwnd, owner)
        stage("draft-window")
        draft = window(("闪写",))
        sensor.mark("first_window_readback")
        require(draft not in (main, hwnd))
        sensor.draft = draft
        sensor.sample()
        direct_transition(sensor.log, draft)
        initial = state(draft)
        r6_body(initial, draft, "draft_first")
        report["initial_binding"] = binding(strings(initial))
        report["blitz_markers"] = {
            "empty": "\u200b写下想法…" in strings(initial),
            "mode": "富文本" in strings(initial),
            "action": "回填" in strings(initial),
            "ticket_label": any(w.startswith("回填目标：") for w in strings(initial)),
            "previous": any(w.startswith("曾识别") for w in strings(initial)),
        }
        sensor.mark("first_binding_readback")
        report["initial_blitz_foreground"] = user.GetForegroundWindow() == draft
        sensor.draft = draft
        try:
            r8_before_entry(draft, hwnd, owner, initial)
        finally:
            r8_finish(draft, hwnd, owner)
        require(report["r8"].get("ack") is True and report["actions"]["invoke"] == "ack", "missing-ack")
        if report["scene"] in NEGATIVE:
            return draft
        direct_transition(sensor.log, draft, True)
    direct_transition(report_signal.log, draft, True)
    report["direct_ready"] = True
    direct_draft = draft
    return draft


def outcome(draft):
    # One read-only status snapshot of the same visible Blitz window. No
    # wake-up, no targeting the page/browser after any loss of foreground.
    if not user.IsWindowVisible(P(draft)):
        report["draft_result"] = {"visible": False}
        return
    require(pid_of(draft) == pid)
    snapshot = state(draft)
    require(snapshot["window_title"] == "闪写", "draft-generation")
    words = strings(snapshot)
    tagged = [w for w in words if " · B2/" in w]
    if len(tagged) == 1:
        words = (words - set(tagged)) | {tagged[0].split(" · B2/", 1)[0]}
    report["result_diagnostic_unique"] = len(tagged) == 1
    buttons = [r for r in snapshot["elements"] if r.get("role") == "Button"
               and r.get("label") == "回填" and not r.get("offscreen")]
    report["draft_result"] = dict(
        visible=True,
        no_receipt="写入结果未确认，请先检查原输入框" in words,
        declined="未回填，草稿已保留，可手动复制" in words or
                 "已返回原输入框，无法安全回填，请手动复制" in words,
        changed="原输入位置未能再次确认，草稿已保留，可手动复制" in words or
                "原输入框已变化，草稿已保留，可手动复制" in words,
        return_failed="无法返回原输入框，草稿已保留，可手动复制" in words,
        action_present=len(buttons) == 1,
        enabled=len(buttons) == 1 and bool(buttons[0].get("enabled")),
        unavailable=len(buttons) == 1 and buttons[0].get("enabled") is False)


def confirm_once(hwnd, owner, draft):
    with Switch(hwnd, "confirm") as tap:
        tap.draft = draft
        act_once("confirm", draft, "hotkey", keys=["ctrl", "return"])
        stage("return-focus")
        def returned():
            live(owner[1], owner[0])
            front = user.GetForegroundWindow()
            require(front in (hwnd, draft, None), "foreign-foreground")
            return front == hwnd
        try:
            wait_for(returned, 4)
        finally:
            report["after_confirm"] = dict(
                draft_visible=bool(user.IsWindowVisible(P(draft))),
                draft_active=user.GetForegroundWindow() == draft,
                original_active=user.GetForegroundWindow() == hwnd)
            require_only("source", draft, "null")
            if user.GetForegroundWindow() == draft:
                outcome(draft)
        time.sleep(.35)
        visible = bool(user.IsWindowVisible(P(draft)))
        require_only("source", draft, "null")
        if report["scene"] == "vscode-keys":
            # Leave the product's two reads and dismissal undisturbed.
            # No editor UIA, clipboard action or Undo while waiting.
            tap.mark("early_visible" if visible else "early_hidden")
            deadline = time.monotonic() + 1.45
            start = len(tap.log)
            while True:
                active(hwnd, *owner)
                live(process, pid)
                require(all(k == "source" for _, k in tap.log[start:]), "origin-lost")
                shown = bool(user.IsWindowVisible(P(draft)))
                if shown:
                    require(visible and pid_of(draft) == pid, "draft-generation")
                else:
                    tap.mark("first_hidden")
                visible = shown
                if time.monotonic() >= deadline:
                    break
                time.sleep(.05)
            tap.mark("settled_visible" if visible else "settled_hidden")
            require_only("source", draft, "null")
        report["dismissed"] = not visible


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
            if front == origin and stats["samples"] in (4, 10) and report["scene"] not in NEGATIVE:
                active(origin, *owner)
                snapshot = state(draft)
                current = binding(strings(snapshot))
                report.setdefault("pre_switch_observations", []).append(current)
                sensor.mark("check_" + str(stats["samples"]))
                if current == "switch-pending":
                    sensor.mark("wait_seen")
                    if "before_switch_visibility" not in report:
                        draft_visibility(snapshot, draft, origin)
                elif current in ("expired", "no-adapter", "unbound", "host-only", "copy-only"):
                    require(False, "ticket-absent")
        time.sleep(.06)
    if report["scene"] in ("password", "button"):
        require(stats["source"] == stats["samples"] >= 3 and not stats["stable"], "negative-handoff")
        require_only("source")
        return
    # Observe the synthetic source only if the sample history never left it.
    # No focus request, no click, no second hotkey, and no draft input.
    sensor.sample()
    if stats["source"] == stats["samples"] >= 3 and all(k == "source" for _, k in sensor.log):
        active(origin, *owner)
        tree = state(draft)
        report["binding"] = binding(strings(tree))
        draft_visibility(tree, draft, origin)
        if report["scene"] == "local":
            require(content(state(origin), ORIGINAL, 3))
            report["origin_unchanged_anchor"] = True
        elif report["scene"] == "vscode-keys":
            prior = active_sample[0]
            sensor.mark("observed_no_handoff")
            sample = host_read(origin, owner, "after-wait", ORIGINAL, prior)
            report["origin_unchanged_anchor"] = bool(
                sample[2]["column"] == prior[2]["column"] == 3
                and sample[2].get("same_leaf") and sample[2].get("same_renderer")
                and sample[2]["status_id"].get("single") and sample[2]["edits_in_host"].get("unique_focus")
                and sample[2]["collapsed"] and sample[3] and sample[3] == prior[3]
                and compare(sample[1], prior[1]) == 0)
            require(user.GetClipboardSequenceNumber() == copy_ticket[0], "clipboard-changed")
            pid_of(user.GetClipboardOwner(), owner[0])
        else:
            a, baseline, prefix = active_sample
            peer_read(origin, owner, "after-wait", baseline, prefix, a)
            report["origin_unchanged_anchor"] = True
        require(guard.read_bytes() == ORIGINAL.encode())
        active(origin, *owner)
        sensor.sample()
        require_only("source")
        sensor.mark("source_still_focused")
        stage("draft-handoff")
    require(False, "no-draft-foreground")


active_sample = []


def normal_draft(tree, expected):
    require(report["scene"] in SCENES and report["probe_requested"] is True)
    words = read_probe(strings(tree))
    switch = "请直接切换到本次闪写"
    ready = "Ctrl+Shift+C 复制 · Ctrl+Enter 回填"
    wanted = {"switch-pending": switch, "external": ready, "internal": ready}[expected]
    require(tree["window_title"] == "闪写" and binding(words) == expected
            and words.intersection((switch, ready)) == {wanted}
            and "继续写入" not in words and "写入结果未确认，请先检查原输入框" not in words,
            "ordinary-status")
    require(any(not item.get("offscreen") and wanted in read_probe(
                {v for v in (item.get("label"), item.get("value")) if isinstance(v, str)})
                for item in tree["elements"] + tree.get("observations", [])), "status-not-visible")
    require(one(tree, ("Button",), ("富文本",)).get("selected") is True)
    require(not one(tree, ("Button",), ("\u200b写下想法…",)).get("offscreen"))
    require(not any(r.get("label") == "回填" and r.get("enabled") is not False for r in tree["elements"]))
    report.setdefault("ordinary_ready", []).append(expected)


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


def draft_visibility(tree, draft, origin):
    # Reuse the last screenshot-free Cua snapshot; one
    # hit-test, no activation, no foreign window queries or geometry logs.
    info = report["before_switch_visibility"] = {"center": "unknown"}
    try:
        if (not user.IsWindowVisible(P(draft)) or user.GetForegroundWindow() != origin
                or int(tree["window_id"]) != draft or tree["pid"] != pid):
            return
        if not user.IsWindowEnabled(P(draft)):
            return
        info["stage"] = "style"
        pinned = topmost(draft)
        if pinned is not None:
            info["topmost"] = pinned
        info["stage"] = "client"
        client = wt.RECT()
        if not (user.GetClientRect(P(draft), c.byref(client))
                and client.right > client.left and client.bottom > client.top):
            return
        point = wt.POINT((client.left + client.right) // 2,
                         (client.top + client.bottom) // 2)
        if not user.ClientToScreen(P(draft), c.byref(point)):
            return
        info["stage"] = "point"
        lookup = user.WindowFromPoint
        lookup.argtypes, lookup.restype = [wt.POINT], P
        if user.GetForegroundWindow() != origin or not user.IsWindowVisible(P(draft)):
            return
        hit = lookup(point)
        if user.GetForegroundWindow() != origin or not user.IsWindowVisible(P(draft)):
            return
        if hit == draft or (hit and user.IsChild(P(draft), P(hit))):
            info["center"] = "draft"
        elif hit == origin or (hit and user.IsChild(P(origin), P(hit))):
            info["center"] = "source"
        info["stage"] = "observed"
        # Cross-check only. Neither a missing frame nor a different
        # extended window border invalidates the native client midpoint.
        row = one(tree, ("Button",), ("\u200b写下想法…",))
        f, bounds = row.get("frame"), tree["window_bounds"]
        info["frame"] = bool(f)
        box = wt.RECT()
        if user.GetWindowRect(P(draft), c.byref(box)):
            info["same_box"] = (box.left, box.top, box.right - box.left, box.bottom - box.top) == (
                bounds["x"], bounds["y"], bounds["width"], bounds["height"])
        if f:
            info["body_size"] = f["w"] >= 300 and f["h"] >= 90
            info["in_body"] = (not row.get("offscreen") and f["x"] < point.x < f["x"] + f["w"]
                               and f["y"] < point.y < f["y"] + f["h"])
    except Exception:
        # Keep unknown observations diagnostic only. No input on this path.
        return


seed_host = []  # UIA identity and native renderer retained in memory only


def settled_seed(hwnd, owner, empty):
    stage("seed-settle")
    for i in range(7):
        active(hwnd, *owner)
        sample = host_read(hwnd, owner, "settling-" + str(i), ORIGINAL, empty)
        active(hwnd, *owner)
        if sample is not None:
            break
        time.sleep(.25)
    else:
        require(False, "no-stable-seed")
    require(sample[2].get("collapsed") and sample[3], "seed-caret")
    time.sleep(.3)
    end = host_read(hwnd, owner, "end", ORIGINAL, sample)
    require(end[2].get("same_leaf") and end[2]["column"] == 5 and
            end[2]["status_id"].get("single") and end[2]["edits_in_host"].get("unique_focus")
            and end[2].get("collapsed") and end[2]["relative"] == 0
            and end[3] == sample[3], "seed-moved")
    passed("stable-seed")
    return end


def scene(hwnd, owner):
    a = host_read(hwnd, owner, "empty", "")
    require(a[2]["column"] == 1, "empty-anchor")
    act_once("seed", hwnd, "type_text", owner=owner, text=ORIGINAL, literal=True, delay_ms=35)
    # UIA may briefly point at a suggestion after seeding. No post-seed
    # key until the original Edit, renderer, column and caret are stable.
    time.sleep(.5)
    active(hwnd, *owner)
    end = settled_seed(hwnd, owner, a)
    require(end[2]["column"] in (5, 6, 9), "seed-column")
    prior = end
    for tag, offset in (("left1", -1), ("left2", -2), ("probe-left", -3), ("probe-return", -2)):
        key = "right" if tag == "probe-return" else "left"
        act_once(tag, hwnd, "press_key", owner=owner, key=key)
        last = host_read(hwnd, owner, tag, ORIGINAL, prior)
        if tag == "probe-left":
            require(last[2]["column"] < original[2]["column"], "probe-delta")
        else:
            require(last[2]["column"] == end[2]["column"] + offset, "column-delta")
        if tag == "left1":
            col_four = last
        if tag == "left2":
            original = last
        prior = last
    report["msaa_restored"] = bool(last[3] and last[3] == original[3])
    report["restored"] = compare(last[1], original[1])
    report["text_tracks"] = (report["restored"] == 0 and last[2]["relative"] == 1
                             and report["frames"]["probe-left"]["relative"] == -1)
    require(guard.read_bytes() == ORIGINAL.encode())
    report["physical_control"] = (report["msaa_restored"] and all(
        report["frames"][k].get("msaa_same") is False for k in ("left1", "left2", "probe-left", "probe-return")))
    require(report["physical_control"] or report["text_tracks"], "unchanged-anchor")
    # Compare the selection status with an apparently collapsed UIA proxy.
    # Always restore the original caret before the global shortcut.
    act_once("select-one", hwnd, "hotkey", owner=owner, keys=["shift", "right"])
    selected = host_read(hwnd, owner, "selection", ORIGINAL, last)
    def distinguish(candidate):
        info = candidate[2]
        if a[3] and candidate[3]:
            info["same_as_col1"] = candidate[3] == a[3]
            info["at_col1_x"] = candidate[3][0] == a[3][0]
            info["right_of_col1"] = candidate[3][0] > a[3][0] + 2
            info["same_y_height"] = (candidate[3][1], candidate[3][3]) == (a[3][1], a[3][3])
    for sample in (end, col_four, original, last, selected):
        distinguish(sample)
    report["selection_negative"] = dict(provider_collapsed=selected[2].get("collapsed"),
                                        msaa_present=bool(selected[3]), status_selected=True)
    if report.get("scene") == "vscode-selection":
        # No copy, assistance, draft input or confirm. One foreground
        # registration from the original editor with the real selection.
        require(selected[2]["selected_one"] and selected[2]["same_leaf"] and selected[2]["focus"])
        passed("known-selection")
        with Switch(hwnd, "invoke"):
            r8_roundtrip(hwnd, owner)
            draft = window(("闪写",))
            require(draft not in (main, hwnd))
            sensor.draft = draft
            sensor.mark("first_window_readback")
            if not report["r8"]["ack"]:
                try:
                    r8_read_only(draft, hwnd, owner)
                finally:
                    r8_finish(draft, hwnd, owner)
            for key in ("initial_binding", "binding"):
                require_only("source", draft, "null")
                observed = state(draft)
                r6_body(observed, draft, "draft_first" if key == "initial_binding" else "draft_last")
                view = strings(observed)
                report[key] = binding(view)
                direct_transition(sensor.log, draft)
                trace = current_probe(observed)
                require(observed["window_title"] == "闪写" and "\u200b写下想法…" in view
                        and "回填" not in view and not trace["permit"]
                        and trace["evidence"] in ("SelectionConflict", "AmbiguousProxy"), "selection-bound")
                time.sleep(.25)
            require_only("source", draft, "null")
            report["r8"]["read_complete"] = True
            r8_finish(draft, hwnd, owner)
        stage("selection-veto")
        traces = report.get("probe", [])
        require(traces and all(not p["permit"] for p in traces), "veto-not-proven")
        require(any(p["evidence"] in ("SelectionConflict", "AmbiguousProxy") for p in traces),
                "reason-not-proven")
        require(guard.read_bytes() == ORIGINAL.encode())
        passed("actual-selection-veto")
        return
    act_once("collapse", hwnd, "press_key", owner=owner, key="left")
    collapsed = host_read(hwnd, owner, "collapsed", ORIGINAL, last)
    distinguish(collapsed)
    if all(v[3] for v in (selected, col_four, last, collapsed)):
        report["selection_negative"].update(
            different_same_column=selected[3] != col_four[3],
            restored=collapsed[3] == last[3],
            same_y_height=len({(v[3][1], v[3][3]) for v in (selected, col_four, last, collapsed)}) == 1)
    require(collapsed[2]["column"] == last[2]["column"] and collapsed[2].get("collapsed")
            and (not last[3] or collapsed[3] == last[3]), "selection-retained")
    last = observe_line("before", hwnd, owner, collapsed, ORIGINAL)
    require(last[2].get("column") == 3 and last[2].get("same_leaf") and last[2].get("same_renderer")
            and last[2]["status_id"].get("single") and last[2]["edits_in_host"].get("unique_focus")
            and last[2]["collapsed"] and last[3] and last[3] == original[3], "origin-moved")
    active_sample[:] = [last]
    draft = obtain_draft(hwnd, owner)
    stage("binding")
    require(report["binding"] not in ("internal", "unknown"), "unknown-binding")
    witness(draft, "empty")
    live(owner[1], owner[0])
    stage("old-leaf")
    r = report["away"] = {}
    off = ranges(last[0], r)
    r["relative"] = compare(off, last[1])
    require(r.get("collapsed") and r["relative"] == 0, "old-leaf-changed")
    foreground(draft)
    draft_keys(draft)
    stage("insert-eligibility")
    require(report["binding"] == "external" and report["can_insert"], "draft-only")
    require(report["line_verified"]["before"] and last[2]["collapsed"] and
            last[2]["status_id"].get("single") and last[2]["edits_in_host"].get("unique_focus") and
            last[2]["column"] == 3 and r.get("collapsed") and r["relative"] == 0, "original-unproven")
    require(user.GetClipboardSequenceNumber() == copy_ticket[0], "clipboard-changed")
    require(guard.read_bytes() == ORIGINAL.encode())
    confirm_once(hwnd, owner, draft)
    b = host_read(hwnd, owner, "insert", EXPECTED, last)
    distinguish(b)
    require(b[2]["column"] == last[2]["column"] + len(DRAFT), "insert-mismatch")
    report["msaa_insert_moved"] = bool(last[3] and b[3] and b[3] != last[3])
    require(report["msaa_insert_moved"] and b[2].get("msaa_right_of_prior")
            and b[2]["status_id"].get("single") and b[2]["edits_in_host"].get("unique_focus"), "insert-position")
    observe_line("insert", hwnd, owner, b, EXPECTED)
    act_once("undo", hwnd, "hotkey", owner=owner, keys=["ctrl", "z"])
    u = host_read(hwnd, owner, "undo", ORIGINAL, last)
    distinguish(u)
    require(u[2]["column"] == last[2]["column"], "undo-mismatch")
    require(guard.read_bytes() == ORIGINAL.encode())
    report["msaa_undo_restored"] = bool(last[3] and u[3] == last[3])
    require(report["msaa_undo_restored"] and u[2]["status_id"].get("single")
            and u[2]["edits_in_host"].get("unique_focus"), "undo-position")
    observe_line("undo", hwnd, owner, u, ORIGINAL)
    passed("verified-insert-and-undo")
    outcome(draft)
    if report["scene"] == "vscode-keys":
        require(not report["dismissed"] or not report["draft_result"]["visible"], "draft-generation")
        report["dismissed"] = not report["draft_result"]["visible"]
    require(report["dismissed"], "draft-visible")
    passed("single-insert-and-undo")


def exercise(work, level, account):
    stage("code-profile")
    require(sha(CODE.read_bytes()) == report["code"]["image"])
    data, exts = work / "isolated-code", work / "isolated-ext"
    exts.mkdir()
    (data / "User").mkdir(parents=True)
    (data / "User/settings.json").write_text(json.dumps({
        "workbench.startupEditor": "newUntitledFile", "update.mode": "none",
        "telemetry.telemetryLevel": "off", "extensions.autoUpdate": False,
        "extensions.autoCheckUpdates": False, "workbench.enableExperiments": False,
        "workbench.tips.enabled": False, "chat.disableAIFeatures": True,
    }), encoding="ascii")
    args = ["--user-data-dir=" + str(data), "--extensions-dir=" + str(exts), "--new-window",
            "--skip-welcome", "--skip-release-notes", "--disable-extensions", "--locale=en"]
    stage("code-launch")
    started = stamp()
    result = call("launch_app", path=str(CODE), additional_arguments=args, start_minimized=False)
    who = int(result["pid"])
    require(who > 0 and who != pid and session(who) == session(driver.pid))
    handle = kernel.OpenProcess(0x101000, False, who)
    require(handle)
    try:
        pin(handle, started)
        own_image(handle, CODE)
        require(identity(handle) == (level, account), "code-integrity")
        def find():
            live(handle, who)
            rows = call("list_windows", pid=who, on_screen_only=True)
            items = rows if isinstance(rows, list) else rows["windows"]
            choices = [int(x["window_id"]) for x in items if "Untitled-1" in x.get("title", x.get("window_title", ""))]
            require(len(choices) <= 1)
            return choices[0] if choices else None
        stage("code-untitled")
        time.sleep(3.25)
        hwnd = wait_for(find, 22)
        eligible_window(hwnd, who, handle)
        if user.GetForegroundWindow() != hwnd:
            stage("code-activate")
            reply = call("bring_to_front", pid=who, window_id=hwnd)
            stage("code-activation-reply")
            check_activation(reply, hwnd)
        time.sleep(.55)
        focus = eligible_window(hwnd, who, handle).focus
        require(focus and user.GetAncestor(P(focus), 2) == hwnd)
        active(hwnd, who, handle, focus)
        stage("code-evidence")
        start_metadata()
        try:
            scene(hwnd, (who, handle, focus))
        finally:
            release_metadata()
    finally:
        kernel.CloseHandle(P(handle))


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
    require(goal in ("", NATIVE69) and not r["password"] and r["focus"])
    require(report["scene"] in ("pad", "pad-empty", "input", "textarea", "editable"))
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


def fixed_marker(leaf, slot, expected):
    require(slot in (23, 29) and expected in ("B2Field164", "FixtureInput164"))
    raw = query(leaf, slot, out=StringOut, optional=True)
    if not raw:
        return False
    try:
        return (c.windll.oleaut32.SysStringLen(P(raw.value)) == len(expected) and
                c.wstring_at(raw.value, len(expected)) == expected)
    finally:
        c.windll.oleaut32.SysFreeString(P(raw.value))


# Only fixed synthetic needles. No reading document / page text.

def find_exact(span, needle, *, backward=False):
    require(needle and (needle in (ORIGINAL, EXPECTED, DRAFT, "左🧭", "左🧭" + DRAFT, "左🧭右")
                        or (report.get("scene") == "editable" and needle == "左")))
    auto = c.windll.oleaut32
    auto.SysAllocString.restype = P
    bstr = P(auto.SysAllocString(c.c_wchar_p(needle)))
    require(bstr)
    try:
        return query(span, 8, bstr, I(int(backward)), I(0), optional=True)
    finally:
        auto.SysFreeString(bstr)


def editable_literal(doc, goal, r):
    # This specific local DIV has no ValuePattern and its empty range
    # has distinct endpoints. Compare one short synthetic literal in place.
    # No surrounding page, arbitrary controls or strings enter the report.
    require((report["scene"] == "editable" and goal in ("", ORIGINAL, EXPECTED)
             )
            and r["role"] == 50026 and r["authored_id"] and r["fixture_label"]
            and r["web_document"] and r["focus"] and not r["password"] and not r["offscreen"]
            and r["strict"]["same_leaf"] and r["strict"]["password"] is False
            and r["patterns"]["textEdit"] and not r["value_pattern"])
    expected = goal.encode("utf-16-le")
    value = query(doc, 12, I(len(expected) // 2 + 1), out=StringOut, optional=True)
    require(value, "no-editable-literal")
    try:
        r["exact_range"] = (c.windll.oleaut32.SysStringLen(P(value.value)) * 2 == len(expected)
                            and c.string_at(value.value, len(expected)) == expected)
        require(r["exact_range"], "editable-content")
        return True
    finally:
        c.windll.oleaut32.SysFreeString(P(value.value))


def match_exact(leaf, choice, goal, left, r):
    text = query(leaf, 14, I(10014), c.cast(iid("32eba289-3583-42c9-9c59-3b6d9a1e9b6a"), P))
    doc = query(text, 7)
    flat = compare(doc, doc, 0, 1)
    r["flat"] = flat == 0
    exact = fixed_value(leaf, goal, r)
    if report.get("scene") == "editable":
        if goal:
            exact = editable_literal(doc, goal, r)
        else:
            # Only the pristine DIV is witnessed through CSS. Its UIA
            # structural range is nonempty even with no authored children.
            require(sent == {"settings", "bindings", "close-settings"} and
                    r.get("dom_empty") is True and r["at_start"] and
                    r["role"] == 50026 and not r["value_pattern"], "unverified-empty-field")
            exact = True
    require(exact or not r["value_pattern"], "field-content")
    require(flat in (0, -1) and compare(choice, choice, 0, 1) == 0, "selection")
    if goal:
        whole = find_exact(doc, goal)
        r["matches_start"] = compare(doc, whole) == 0
        r["matches_end"] = compare(doc, whole, 1, 1) == 0
        require(r["matches_start"] and (r["matches_end"] or exact), "text-bounds")
    else:
        require(flat == 0 or exact, "nonempty")
    if left:
        prefix = find_exact(doc, left)
        r["prefix"] = compare(doc, prefix) == 0 and compare(prefix, choice, 1, 0) == 0
    else:
        r["prefix"] = compare(doc, choice) == 0
    require(r["prefix"], "wrong-position")
    return True


# Bounded, inert hosts on a new VM. An application identity is a fixture
# isolation boundary, not part of the Texzi eligibility policy.
def peer_read(hwnd, owner, tag, goal, left, anchor=None):
    who, handle, focus = owner
    stage("peer-" + tag)
    active(hwnd, *owner)
    tree = state(hwnd, who=who)
    active(hwnd, *owner)
    r = report.setdefault("frames", {})[tag] = {"tree": tree_stats(tree)}
    form = report["scene"]
    if form.startswith("pad"):
        classic(owner, hwnd, True)
        row = one(tree, ("Edit",))
        require(not row.get("offscreen") and "Notepad" in tree["window_title"], "classic-editor")
    else:
        require("BlitzLab" in tree["window_title"], "fixture-title")
        require(any("Fixture164" in v for v in strings(tree)), "fixture-sentinel")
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
    if tag in ("empty", "static", "insert"):
        host_relations(hwnd, owner, leaf, node, r)
    if tag == "left2":
        strict_metadata(hwnd, focus, leaf, r)
        active(hwnd, *owner)
        require(query(uia, 3, query(uia, 8), leaf, out=I).value, "changed-during-read")
    if not form.startswith("pad"):
        r["authored_id"] = fixed_marker(leaf, 29, "B2Field164")
        r["fixture_label"] = fixed_marker(leaf, 23, "FixtureInput164")
        require(r["web_document"] and (r["fixture_label"] or r["authored_id"]), "not-page-input")
    if form in ("password", "button"):
        require(r["password"] if form == "password" else role == 50000)
        r["role"] = role if role in (50000, 50004) else "other"
        active(hwnd, *owner)
        require(query(uia, 3, query(uia, 8), leaf, out=I).value, "changed-during-read")
        passed("known-" + form)
        return leaf
    if form == "editable":
        # Only this inert, authored fixture reported Group + TextEdit.
        require(role == 50026 and r["authored_id"] and r["fixture_label"])
        r["role"] = role
        r["dom_empty"] = editable_state(tree)
        require(r["dom_empty"] == (goal == ""), "wrong-page-state")
        if "strict" not in r:
            strict_metadata(hwnd, focus, leaf, r)
        m = r["strict"]
        require(all(m.get(k) is True for k in ("same_leaf", "focusable", "focus", "enabled",
                                                "has_text", "has_text_edit"))
                and m.get("password") is m.get("offscreen") is False, "unsafe-editable")
    require(not r["password"] and r["role"] != "other", "unexpected-control")
    if form.startswith("pad"):
        native_anchor(hwnd, owner, leaf, goal, left, r)
    else:
        sel = ranges(leaf, r)
        require(sel and r["collapsed"], "no-caret")
        if form == "editable":
            require(r["patterns"]["textEdit"] is True and is_read_only(sel) is False and
                    r["patterns"]["text2"] is False and r["patterns"]["value"] is False)
        match_exact(leaf, sel, goal, left, r)
        require(query(uia, 3, query(uia, 8), leaf, out=I).value, "changed-during-read")
    active(hwnd, *owner)
    passed(tag + "-exact")
    return leaf


def local_scene():
    stage("local-origin")
    owner = (pid, process, main)
    foreground(main)
    witness(main, "origin")
    draft = obtain_draft(main, owner)
    require(draft != main and report["binding"] == "internal", "local-binding")
    witness(draft, "empty")
    draft_keys(draft)
    stage("local-write")
    require(report["can_insert"] and guard.read_bytes() == ORIGINAL.encode())
    confirm_once(main, owner, draft)
    foreground(main)
    require(content(state(main), EXPECTED, 8), "local-insert")
    passed("original-context-preserved")
    witness(main, "returned")
    act_once("undo", main, "hotkey", owner=owner, keys=["ctrl", "z"])
    foreground(main)
    require(content(state(main), ORIGINAL, 3), "local-undo")
    witness(main, "origin")
    require(guard.read_bytes() == ORIGINAL.encode(), "source-modified")
    passed("single-insert-and-undo")
    outcome(draft)
    require(report["dismissed"], "draft-visible")


def is_read_only(choice):
    # UIA_IsReadOnlyAttributeId, scoped to the collapsed range only.
    raw = query(choice, 9, I(40015), out=StatusArg, optional=True)
    if raw is None:
        return "error"
    try:
        if raw.vt == 11:
            return {0: False, 65535: True}.get((raw.value or 0) & 65535, "invalid")
        x = query(uia, 53, raw, out=I, optional=True)
        return "unsupported" if x is not None and x.value else "unknown"
    finally:
        require(c.windll.oleaut32.VariantClear(c.byref(raw)) == 0, "variant-clear")


# Pinned R8, empty-only mode admission 51938454352/1 and single-line 51935823359/1.
# Each future change of a lock is a separate review. No runtime/env switch.
PLAIN_PREFLIGHT_REVIEWED = True
PLAIN_INPUT_REVIEWED = True
PLAIN69 = ("", "#", "## 标题", "## 标题\n", "## 标题\n\n", "## 标题\n\n- 列表")
TAGS69 = ("mode69", "first69", "heading69", "break69a", "break69b", "list69")
NATIVE69 = PLAIN69[-1].replace("\n", "\r\n")
local69 = {}


def plain69_eligibility():
    require(PLAIN_PREFLIGHT_REVIEWED and report["scene"] == "pad-empty" and SCENES == ("pad-empty",))
    require(not report["assisted"] and report["natural_focus"] and report["direct_ready"])
    require(report["binding"] == "external" and "empty-focus" in report["checks"])
    require(report.get("focused_topmost") is False and report["actions"].get("invoke") == "ack")
    require(all(report["r8"].get(k) is True for k in ("invoked", "ack", "read_complete",
            "pointer_same_at_return", "pointer_same", "draft_foreground_observed")))
    require(guard.read_bytes() == ORIGINAL.encode() and json.loads(prefs.read_bytes())["user"]["blitz.globalShortcut"] == CHORD)
    return True


def plain69_own():
    plain69_eligibility()
    hwnd, owner, draft = local69["pair"]
    require(draft == direct_draft and draft not in (hwnd, main) and owner[0] != pid)
    require(local69["cursor"] is not None and local69["cursor"] == r6_cursor(), "pointer-changed")
    foreground(draft)
    require(topmost(draft) is False and user.GetClipboardSequenceNumber() == local69["clipboard"])
    r6_anchor(hwnd, owner, "before69")
    foreground(draft)
    if sensor is not None:
        sensor.sample()
        require_only(draft)
    return draft


def plain69_bstr(leaf, expected, row):
    # UIA_HelpTextPropertyId only on OUR confirmed nonpassword synthetic Edit.
    # No default-to-empty, coercion, prefix, normalization or trimming.
    require(expected in PLAIN69 and c.sizeof(StatusArg) == 24)
    raw = query(leaf, 11, I(30013), I(1), out=StatusArg)
    try:
        row["help_kind"] = {0:"empty", 8:"bstr", 13:"unknown"}.get(raw.vt,"other")
        row["explicit_help"] = raw.vt == 8
        require(row["explicit_help"], "plain-help-unavailable")
        want = expected.encode("utf-16-le")
        size = c.windll.oleaut32.SysStringLen(P(raw.value)) if raw.value else 0
        row["exact"] = len(want) == size * 2 and (size == 0 or c.string_at(raw.value, size * 2) == want)
        require(row["exact"], "plain-help-mismatch")
    finally:
        require(c.windll.oleaut32.VariantClear(c.byref(raw)) == 0, "variant-clear")


def plain69_leaf(expected, row):
    draft = plain69_own()
    root = query(uia, 6, P(draft))
    require(root and query(root, 20, out=I).value == pid)
    if "root" in local69:
        require(query(uia, 3, local69["root"], root, out=I).value, "draft-replaced")
    else:
        local69["root"] = root
    # Scope the exact authored AutomationId to the pinned Draft only.
    auto = c.windll.oleaut32
    auto.SysAllocString.restype = P
    s = P(auto.SysAllocString(c.c_wchar_p("texzi.blitz.keyboard-input")))
    require(s and c.sizeof(StatusArg) == 24)
    try:
        cond = query(uia, 23, I(30011), StatusArg(8, (c.c_ushort * 3)(), s, None))
    finally:
        auto.SysFreeString(s)
    require(cond)
    matches = query(root, 6, I(4), cond)
    count = query(matches, 3, out=I).value if matches else -1
    row["id_count"] = "one" if count == 1 else "many" if count > 1 else "zero" if count == 0 else "error"
    row["unique"] = count == 1
    require(row["unique"], "plain-id-count")
    leaf = query(matches, 4, I(0))
    row["own_edit"] = bool(leaf and query(leaf, 20, out=I).value == pid and query(leaf, 21, out=I).value == 50004)
    require(row["own_edit"], "plain-edit")
    if "leaf" in local69:
        require(query(uia, 3, local69["leaf"], leaf, out=I).value, "plain-replaced")
    else:
        local69["leaf"] = leaf
    row["same_leaf"] = True
    # Do not inspect Name/Value, any peer text or any non-Draft descendant.
    for tag, prop, want in (("focus", 30008, True), ("enabled", 30010, True),
                            ("nonpassword", 30019, False), ("onscreen", 30022, False)):
        value = query(leaf, 11, I(prop), I(1), out=StatusArg)
        try:
            row[tag] = value.vt == 11 and ((value.value or 0) & 65535) == (65535 if want else 0)
            require(row[tag], "plain-focus-or-identity")
        finally:
            require(c.windll.oleaut32.VariantClear(c.byref(value)) == 0, "variant-clear")
    foreground(draft)
    plain69_bstr(leaf, expected, row)
    require(query(leaf, 26, out=I).value and query(leaf, 20, out=I).value == pid)
    foreground(draft)


def multi_release(tag, phase, target):
    # Aggregate, scoped read of only the fixed chord modifiers and relevant keys.
    # Never poll, log individual keys, get text, manipulate state or release keys ourselves.
    require(tag in ("invoke", *TAGS69, "confirm", "undo") and phase in ("pre","post"))
    def target_check():
        if target == direct_draft:
            require(plain69_own() == target)
        else:
            require(target == local69["origin"][0])
            active(target, *local69["origin"][1])
    target_check()
    require(user.GetClipboardSequenceNumber() == local69["clipboard"] and r6_cursor() == local69["cursor"])
    checks = report.setdefault("released", {}).setdefault(tag,{})
    require(phase not in checks)
    checks[phase] = all((user.GetAsyncKeyState(key) & 0x8000) == 0 for key in
                        (0x10, 0x11, 0x12, 0x5B, 0x5C, 0x0D, 0x78, 0x5A))
    require(checks[phase], "key-not-released")
    target_check()


def multi_ready(info, index, tree):
    if not index:
        return mode2_admitted(info)
    # After typing, require an actionable and separately UIA-enabled button.
    buttons = [item for item in tree["elements"] if item["role"] == "Button" and item.get("label") == "回填"]
    return (info["elements"] == "one" and info["observations"] == "zero"
            and info["enabled"] == "yes" and not info["listed_offscreen"]
            and len(buttons)==1 and "invoke" in buttons[0].get("actions", [])
            and info.get("send_enabled") is True and info.get("send_offscreen") is False
            and info.get("send_count") == "one" and info.get("send_box") == "inside"
            and all(info.get(k) is True for k in ("send_owned", "original_edit", "original_visible_style",
                                                  "original_anchor", "original_inactive")))


def multi_prior(needed):
    require(report["scene"] == "pad-empty" and report["purpose"] == "plain-multiline")
    require(report["actions"].get("invoke") == "ack" and report["r8"]["ack"] is True)
    require(set(report["released"]) >= {"invoke", *TAGS69[:needed]})
    for tag in ("invoke", *TAGS69[:needed]):
        require(report["released"][tag] == {"pre": True, "post": True}, "keys-not-verified")
        require(report["actions"].get(tag) == "ack", "prior-ack")
    if needed:
        require("plain-empty-exact" in report["checks"] and "plain-empty-focus" in report["checks"])
        for tag in TAGS69[:needed]:
            row = report["multiline"][tag]
            require(all(row.get(k) is True for k in ("unique","same_leaf","own_edit","plain","button_matches",
                    "focus","enabled","onscreen","nonpassword","explicit_help","exact","stable"))
                    and row.get("help_kind")=="bstr" and row.get("id_count")=="one"
                    and tag+"-verified" in report["checks"], "incomplete-before-next")


def multi_origin_again():
    # Preserve the exact original native leaf and CRLF caret proof up to the only Undo.
    hwnd, owner, draft = local69["pair"]
    require(report["dismissed"] and not user.IsWindowVisible(P(draft)))
    require(report.get("multiline_insert") is True and report["actions"].get("confirm") == "ack")
    require(report["released"]["confirm"] == dict(pre=True, post=True))
    active(hwnd,*owner)
    entry = query(uia,6,P(owner[2]))
    require(entry and query(entry,20,out=I).value == owner[0] and query(entry,21,out=I).value == 50004
            and query(entry,36,out=c.c_size_t).value == owner[2] and query(uia,3,active_sample[0],entry,out=I).value)
    r = report["insert_recheck"] = dict(
        focus=bool(query(entry,26,out=I).value), password=bool(query(entry,35,out=I).value))
    require(r["focus"] and not r["password"] and query(entry,28,out=I).value
            and not query(entry,38,out=I).value)
    require(len(NATIVE69.encode("utf-16-le"))==26 and NATIVE69.count("\r\n")==2)
    native_anchor(hwnd, owner, entry, NATIVE69, NATIVE69, r)
    active(hwnd,*owner)



def mode2_count(n):
    return "one" if n == 1 else "many" if n > 1 else "zero" if n == 0 else "unknown"


def mode2_cua(tree):
    rows = [[r for r in tree.get(k, ()) if r.get("label") == "回填" and r.get("role") == "Button"]
            for k in ("elements", "observations")]
    found = rows[0] + rows[1]
    visible = [r for r in found if r.get("offscreen") is not True]
    return dict(elements=mode2_count(len(rows[0])), observations=mode2_count(len(rows[1])),
                no_conflict=len(found) == len(visible) == 1 and not any(r.get("enabled") is True for r in found)
                and all(r.get("enabled") is False for r in rows[0]),
                enabled="absent" if not found else "ambiguous" if len(found)!=1 else
                "yes" if found[0].get("enabled") is True else "no" if found[0].get("enabled") is False else "missing",
                listed_offscreen=any(r.get("offscreen") is True for r in found))


def mode2_property(item, prop):
    require(prop in (30008,30010,30019,30022))
    v = query(item, 11, I(prop), I(1), out=StatusArg, optional=True)
    if v is None:
        return "error"
    try:
        if v.vt != 11:
            return "unsupported"
        return {65535:True, 0:False}.get((v.value or 0) & 65535, "unknown")
    finally:
        require(c.windll.oleaut32.VariantClear(c.byref(v)) == 0, "variant-clear")


def mode2_visible(item, draft):
    # Owned UIA element only. No activation, point dispatch or other window queries.
    foreground(draft)
    r = query(item, 43, out=wt.RECT, optional=True)
    if r is None or r.right <= r.left or r.bottom <= r.top:
        return "no-box"
    client = wt.RECT()
    pt = wt.POINT((r.left + r.right) // 2, (r.top + r.bottom) // 2)
    if not user.GetClientRect(P(draft), c.byref(client)) or not user.ScreenToClient(P(draft), c.byref(pt)):
        return "unknown"
    if not (client.left <= pt.x < client.right and client.top <= pt.y < client.bottom):
        return "outside"
    return "inside"


def mode2_observe(tree, draft):
    # Always distinguish the source HWND from the newly focused *virtual*
    # Edit in the draft. Never query source text while it is not focused.
    source, owner, w = local69["pair"]
    require(w == draft == plain69_own())
    history = report.setdefault("mode_reads", [])
    require(len(history) < 26)
    info = mode2_cua(tree)
    history.append(info)
    entry = query(uia, 6, P(owner[2]), optional=True)
    info["original_edit"] = bool(entry and query(entry,20,out=I).value == owner[0] and
        query(entry,21,out=I).value == 50004 and query(entry,36,out=c.c_size_t).value == owner[2]
        and query(uia,3,active_sample[0],entry,out=I).value)
    info["original_visible_style"] = bool(user.IsWindowVisible(P(owner[2])))
    info["original_anchor"] = all(report["r8"]["before69"].values())
    info["original_inactive"] = user.GetForegroundWindow() == draft and draft != source
    root = query(uia,6,P(draft))
    require(root and query(root,20,out=I).value == pid, "draft-replaced")
    if "root" in local69:
        require(query(uia,3,local69["root"],root,out=I).value, "draft-replaced")
    else:
        local69["root"] = root
    # Metadata only, no Edit names, values, HelpText or other windows.
    edit_filter = query(uia,23,I(30003),StatusArg(3,(c.c_ushort*3)(),50004,None))
    require(edit_filter)
    edits = query(root,6,I(4),edit_filter,optional=True)
    n = query(edits,3,out=I).value if edits else -1
    info["edit_count"] = mode2_count(n)
    if n == 1:
        item = query(edits,4,I(0))
        if item and query(item,20,out=I).value == pid:
            info["edit_focus"] = mode2_property(item,30008)
            info["edit_offscreen"] = mode2_property(item,30022)
            info["edit_box"] = mode2_visible(item,draft)
            local69["only_edit"] = item
    auto = c.windll.oleaut32
    auto.SysAllocString.restype = P
    value = P(auto.SysAllocString(c.c_wchar_p("texzi.blitz.send")))
    require(value and c.sizeof(StatusArg) == 24)
    try:
        cond = query(uia,23,I(30011),StatusArg(8,(c.c_ushort*3)(),value,None))
    finally:
        auto.SysFreeString(value)
    require(cond)
    matches = query(root,6,I(4),cond,optional=True)
    count = query(matches,3,out=I).value if matches else -1
    info["send_count"] = mode2_count(count)
    if count == 1:
        item = query(matches,4,I(0))
        info["send_owned"] = bool(item and query(item,20,out=I).value == pid and query(item,21,out=I).value == 50000)
        if info["send_owned"]:
            info["send_enabled"] = mode2_property(item,30010)
            info["send_offscreen"] = mode2_property(item,30022)
            info["send_box"] = mode2_visible(item,draft)
    # Extra disambiguation for buttons omitted from Cua's actionable rows.
    # Never infer enabled/visible from omission, or from the footer alone.
    require(plain69_own() == draft)
    return info


def mode2_admitted(x):
    return (x.get("no_conflict") is True and x.get("send_count")=="one" and x.get("send_owned") is True
        and x.get("send_enabled") is False and x.get("send_offscreen") is False and x.get("send_box")=="inside"
        and all(x.get(k) is True for k in ("original_edit","original_visible_style","original_anchor","original_inactive")))



def plain69_state(index, row):
    draft = plain69_own()
    tree = state(draft, [] if index == -1 else None)
    require(tree["window_title"] == "闪写" and binding(strings(tree)) == "external")
    trace = current_probe(tree)
    require(trace.get("permit") is True and not trace.get("interrupted") and not trace.get("entry111"))
    plain = one(tree, ("Button",), ("纯文本",))
    rich = one(tree, ("Button",), ("富文本",))
    require(not plain.get("offscreen") and not rich.get("offscreen"))
    require(all(sum(r.get("label") == label and r.get("role") == "Button" for r in tree["elements"]) == 1
                for label in ("纯文本", "富文本")))
    if index == -1:
        body(tree, "empty")
        require(plain.get("selected") is not True and "invoke" in plain.get("actions", []))
        require(sum(r.get("element_token") == plain["element_token"] for r in tree["elements"]) == 1)
        return plain["element_token"]
    require(index in range(len(PLAIN69)))
    row["plain"] = plain.get("selected") is True and rich.get("selected") is not True
    require(row["plain"], "not-plain")
    info = mode2_observe(tree, draft)
    info["prefix"] = index
    row["button_matches"] = multi_ready(info,index,tree)
    plain69_leaf(PLAIN69[index], row)
    require(row["button_matches"], "plain-admission")
    require(info.get("edit_count") == "one" and info.get("edit_focus") is True
            and info.get("edit_offscreen") is False and "only_edit" in local69, "plain-ownership")
    info["same_edit"] = bool(query(uia,3,local69["only_edit"],local69["leaf"],out=I).value)
    require(info["same_edit"] and info.get("edit_box")=="inside", "plain-ownership")
    info["exact_help"] = row["exact"] is True
    info["send_state_matches"] = row["button_matches"] is True
    return tree["ui_tree_revision"]


def plain69_gate(n):
    require(0 <= n <= len(TAGS69))
    plain69_eligibility()
    if n:
        require(PLAIN_INPUT_REVIEWED, "observation-only")
    require(set(sent) == set(SETUP) | {"invoke"} | set(TAGS69[:n]), "unplanned-action")
    require(all(report["actions"].get(t) == "ack" for t in sent), "prior-ack")
    for t in TAGS69[:n]:
        row = report["multiline"][t]
        require(all(row.get(k) is True for k in ("plain", "button_matches", "unique", "same_leaf", "focus",
                "enabled", "nonpassword", "onscreen", "explicit_help", "exact", "stable")), "prior-readback")


def plain69_command(n, token):
    if n == 0:
        require(token)
        return "click", "background", dict(element_token=token)
    if n in (3, 4):
        require(PLAIN69[n] == PLAIN69[n - 1] + "\n")
        return "press_key", "foreground", dict(key="return", modifiers=[])
    require(n in (1, 2, 5))
    tail = PLAIN69[n][len(PLAIN69[n - 1]):]
    require(PLAIN69[n - 1] + tail == PLAIN69[n] and tail in ("#", "# 标题", "- 列表"))
    return "type_text", "foreground", dict(text=tail, literal=True, delay_ms=0)


def plain69_step(n):
    tag = TAGS69[n]
    plain69_gate(n)
    multi_prior(n)
    draft = plain69_own()
    stage(tag + "-before")
    row = report["multiline"][tag] = {"unique_button": True} if not n else {}
    token = plain69_state(n - 1, {})
    local69["token"] = token
    if n:
        local69["revision"] = token
    tool, mode, args = plain69_command(n, token)
    require({"pid", "window_id", "delivery_mode"} <= schema[tool].keys())
    require(set(args) <= schema[tool].keys() and mode in schema[tool]["delivery_mode"].get("enum", []))
    params = dict(pid=pid, window_id=draft, delivery_mode=mode)
    require(tag not in sent)
    sent.add(tag)
    report["actions"][tag] = "pending"
    stage(tag + "-dispatch")
    plain69_own()
    result = call("run_steps", audit=tag, **params, foreground_fallback=False,
                  steps=[dict(tool=tool, args=dict(**params, **args))], observe={"include_screenshot": False})
    receipt = delivery(result, tool)
    receipt["requested"] = mode
    report["delivery"][tag] = receipt
    require(result.get("ok") is True and result.get("executed") == 1)
    require(receipt["reported"] == ("uia-invoke" if n == 0 else "send-input"), "unexpected-delivery")
    report["actions"][tag] = "ack"
    multi_release(tag, "post", draft)
    plain69_own()
    stage(tag + "-read")
    time.sleep(.35)
    revision = plain69_state(n, row)
    time.sleep(.15)
    row["stable"] = revision == plain69_state(n, {})
    require(row["stable"], "plain-revision")
    if n == 1:
        report["first_letter_verified"] = True
    passed(tag + "-verified")



def plain69_rect(tree, shift):
    # The original 846e1593 plain-mode optical witness. Never a click target.
    panes = [r["screenshot_frame"] for r in tree["elements"] if r["role"] == "Pane"]
    require(len(panes) == 2, "plain-panes")
    outer, inner = sorted(panes, key=lambda f: -f["w"])
    require(inner["x"] > outer["x"] and inner["y"] == outer["y"]
            and inner["h"] == outer["h"] and inner["w"] > outer["w"] / 2)
    bodies = [r["screenshot_frame"] for r in tree["elements"] if r["role"] == "Button"
              and not r.get("label") and r.get("screenshot_frame", {}).get("w", 0) > inner["w"] / 2]
    require(len(bodies) == 2 and bodies[0] == bodies[1], "plain-peers")
    rect = bodies[0].copy()
    require(rect["y"] == inner["y"] and rect["h"] == inner["h"]
            and rect["x"] >= inner["x"] and rect["x"] + rect["w"] == inner["x"] + inner["w"])
    # Same validation band as blink.ps1, offset by 2 x 24 DIP on line 3.
    rect["y"] += shift
    rect["h"] -= shift
    require(rect["h"] >= 48 and rect["w"] >= 300)
    return rect


def plain69_witness(index):
    require(index in (0, len(TAGS69) - 1))
    draft = plain69_own()
    kind = "filled" if index else "empty"
    stage("plain-" + kind + "-caret")
    log = dict(kind="plain-" + kind, samples=0, revisions=0, frame_changes=0)
    report["caret_audit"].append(log)
    images = []
    dpi = user.GetDpiForWindow(P(draft))
    require(96 <= dpi <= 240)
    shift = int(48 * dpi / 96) if index else 0
    for n in range(10):
        plain69_own()
        tree = state(draft, images)
        require(tree["window_title"] == "闪写" and binding(strings(tree)) == "external")
        require(one(tree, ("Button",), ("纯文本",)).get("selected") is True)
        rect = plain69_rect(tree, shift)
        if n == 0:
            revision, bounds = tree["ui_tree_revision"], rect
        require(revision == tree["ui_tree_revision"] and bounds == rect, "plain-unsteady")
        log["samples"] += 1
        time.sleep(.155)
    ps = Path(os.environ["ProgramFiles"]) / "PowerShell/7/pwsh.exe"
    check = subprocess.run([ps, "-NoProfile", "-NonInteractive", "-File", Path(__file__).with_name("blink.ps1")],
                           input=json.dumps(dict(rect=bounds, frames=images, kind=kind)).encode("ascii"),
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15)
    log["observed_blink"] = check.returncode == 0
    require(log["observed_blink"] and revision == plain69_state(index, {}), "plain-blink")
    passed("plain-" + kind + "-focus")
    if index:
        report["can_insert"] = True
        passed("filled-focus")


def plain69_rpc(tag, args):
    # At the last Cua boundary restrict the addressed tool, sender and one-step payload.
    if tag in SETUP or tag == "invoke":
        require(not local69.get("pair") and not sent.intersection(TAGS69))
        if tag == "invoke":
            multi_release(tag,"pre",local69["origin"][0])
        return
    require(tag in TAGS69 + ("confirm", "undo") and report["actions"][tag] == "pending")
    hwnd, owner, draft = local69["pair"]
    if tag == "undo":
        require(report["actions"].get("confirm") == "ack" and "insert-exact" in report["checks"]
                and report["dismissed"] and report["multiline_insert"] is True)
        require(PLAIN_INPUT_REVIEWED and set(sent) == set(SETUP) | set(TAGS69) | {"invoke", "confirm", "undo"})
        require(user.GetClipboardSequenceNumber() == local69["clipboard"] and r6_cursor() == local69["cursor"])
        multi_origin_again()
        active(hwnd, *owner)
        tool, mode, keys = "hotkey", "foreground", dict(keys=["ctrl", "z"])
        target, process_id = hwnd, owner[0]
    else:
        target, process_id = draft, pid
        if tag == "confirm":
            require(PLAIN_INPUT_REVIEWED and "plain-filled-focus" in report["checks"])
            multi_prior(len(TAGS69))
            require(all(report["actions"].get(t) == "ack" for t in TAGS69))
            require(plain69_state(len(TAGS69) - 1, {}) == local69["revision"], "plain-before-confirm")
            tool, mode, keys = "hotkey", "foreground", dict(keys=["ctrl", "return"])
        else:
            n = TAGS69.index(tag)
            multi_prior(n)
            tool, mode, keys = plain69_command(n, local69.pop("token"))
            require(set(sent) == set(SETUP) | {"invoke"} | set(TAGS69[:n+1]))
            if n:
                require(PLAIN_INPUT_REVIEWED and "plain-empty-focus" in report["checks"])
                require(plain69_state(n-1, {}) == local69["revision"], "plain-before-key")
        plain69_own()
    request = dict(pid=process_id, window_id=target, delivery_mode=mode)
    req = dict(**request, foreground_fallback=False, steps=[dict(tool=tool,args=dict(**request, **keys))])
    if tag in TAGS69:
        req["observe"] = {"include_screenshot":False}
    require(args == req, "only-fixed-dispatch")
    multi_release(tag,"pre",target)
    if tag not in ("mode69","undo"):
        require(target == direct_draft and local69["pair"][2] == target)
        leaf=local69["leaf"]
        require(query(leaf,20,out=I).value==pid and query(leaf,26,out=I).value
                and query(leaf,28,out=I).value and not query(leaf,35,out=I).value
                and not query(leaf,38,out=I).value, "final-edit-focus")
        foreground(target)
        sensor.sample()
        require_only(target)


def peer_scene(hwnd, owner):
    require(PLAIN_PREFLIGHT_REVIEWED and PLAIN_INPUT_REVIEWED and not local69)
    require(report["scene"] == "pad-empty" and report["head"] == HEAD)
    require(sent == set(SETUP))
    a = peer_read(hwnd, owner, "empty", "", "")
    active_sample[:] = [a, "", ""]
    report["multiline"] = {}
    report["purpose"] = "plain-multiline"
    local69["clipboard"] = user.GetClipboardSequenceNumber()
    local69["cursor"] = r6_cursor()
    local69["origin"] = hwnd, owner
    draft = obtain_draft(hwnd, owner)
    local69["pair"] = hwnd, owner, draft
    with Switch(hwnd, "multiline") as monitor:
        monitor.draft = draft
        witness(draft, "empty")
        multi_release("invoke","post",draft)
        plain69_step(0)
        plain69_witness(0)
        passed("plain-empty-exact")
        require(PLAIN_INPUT_REVIEWED, "observation-only")
        for n in range(1, len(TAGS69)):
            plain69_step(n)
        plain69_gate(len(TAGS69))
        plain69_witness(len(TAGS69)-1)
        local69["revision"] = plain69_state(len(TAGS69)-1, {})
        plain69_own()
    require(monitor.log and all(v == draft for _, v in monitor.log), "plain-foreground")
    confirm_once(hwnd, owner, draft)
    multi_release("confirm","post",hwnd)
    peer_read(hwnd, owner, "insert", NATIVE69, NATIVE69, a)
    report["multiline_insert"] = True
    passed("multiline-insert-exact")
    outcome(draft)
    require(report["dismissed"] and user.GetClipboardSequenceNumber() == local69["clipboard"])
    act_once("undo", hwnd, "hotkey", owner=owner, keys=["ctrl", "z"])
    multi_release("undo","post",hwnd)
    peer_read(hwnd, owner, "undo", "", "", a)
    require(len(report["mode_reads"])==26 and all(rec=={"pre":True,"post":True} for rec in report["released"].values()))
    report["multiline_done"] = True
    require(guard.read_bytes() == ORIGINAL.encode() and r6_cursor() == local69["cursor"]
            and user.GetClipboardSequenceNumber() == local69["clipboard"])
    require(set(sent) == set(SETUP) | set(TAGS69) | {"invoke", "confirm", "undo"})
    passed("single-insert-and-undo")


def editable_state(tree):
    marks = [r["label"] for r in tree["elements"] if r.get("label") in
             ("B2Empty164", "B2Filled164") and r.get("offscreen") is not True]
    require(len(marks) == 1, "ambiguous-page-state")
    return marks == ["B2Empty164"]


def fixture_html(variant, fixture):
    policy = "default-src 'none'; form-action 'none'; base-uri 'none'"
    style = ""
    if variant == "editable":
        import base64
        # No script. These two static nodes are siblings outside the field.
        css = ("#B2Field164:not(:empty)~#empty164,"
               "#B2Field164:empty~#filled164{display:none}")
        digest = base64.b64encode(hashlib.sha256(css.encode("ascii")).digest()).decode("ascii")
        policy += "; style-src 'sha256-" + digest + "'"
        style = "<style>" + css + "</style>"
        fixture += '<p id="empty164">B2Empty164</p><p id="filled164">B2Filled164</p>'
    return ('<!doctype html><meta charset=utf-8><meta http-equiv="Content-Security-Policy" '
            'content="' + policy + '"><title>BlitzLab</title>' + style + '<p>Fixture164</p>' + fixture)


def peer_launch(work, level, account):
    stage("peer-profile")
    variant = report["scene"]
    if variant in ("pad","pad-empty"):
        image = Path(os.environ["SystemRoot"]) / "System32/notepad.exe"
        title, args = "Untitled - Notepad", []
    else:
        # Inert local file; no script, forms, remote resource or navigation.
        page = work / "only.html"
        fixture = {"input": "<input type=text autofocus>", "textarea": "<textarea autofocus></textarea>",
                   "editable": '<div contenteditable="true" autofocus tabindex="0"></div>',
                   "password": "<input type=password autofocus>",
                   "button": "<button type=button autofocus>Button</button>"}[variant]
        if report["scene"] == "editable":
            require(variant == "editable" and ORIGINAL == "左🧭右乙")
            fixture = fixture.replace("></div>", ">" + ORIGINAL + "</div>")
        require(fixture.count(" autofocus") == 1)
        fixture = fixture.replace(" autofocus", ' id="B2Field164" aria-label="FixtureInput164" autofocus')
        page.write_text(fixture_html(variant, fixture), encoding="utf8")
        profile = work / "private-edge"
        profile.mkdir()
        image = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft/Edge/Application/msedge.exe"
        title = "BlitzLab"
        args = ["--user-data-dir=" + str(profile), "--no-first-run", "--no-default-browser-check",
                "--disable-extensions", "--disable-sync", "--disable-background-networking",
                "--app=" + page.as_uri()]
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
            matches = [int(r["window_id"]) for r in rows if
                       title in r.get("title", r.get("window_title", ""))]
            require(len(matches) <= 1)
            return matches[0] if matches else None
        stage("peer-window")
        time.sleep(3.25)
        hwnd = wait_for(find, 16)
        eligible_window(hwnd, who, handle)
        if user.GetForegroundWindow() != hwnd:
            check_activation(call("bring_to_front", pid=who, window_id=hwnd), hwnd)
        time.sleep(.55)
        focus = eligible_window(hwnd, who, handle).focus
        require(focus and user.GetAncestor(P(focus), 2) == hwnd)
        active(hwnd, who, handle, focus)
        state(hwnd, who=who)
        time.sleep(.8)
        active(hwnd, who, handle, focus)
        start_metadata()
        try:
            peer_scene(hwnd, (who, handle, focus))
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
                and ("enum" not in items or {"ctrl", "alt", "f9", "return", "z", "c", "shift", "right"} <= set(items["enum"])),
        "foreground": "foreground" in chord.get("delivery_mode", {}).get("enum", []),
        "batch": {"pid", "window_id", "foreground_fallback"} <= batch.keys()
                 and "foreground" in batch.get("delivery_mode", {}).get("enum", []),
        "step": "hotkey" in step.get("tool", {}).get("enum", []),
    }


def gui_rpc(driver, method, params, notify=False):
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


def gui_request(proc, tools, name):
    # Dedicated launch channel. No arbitrary arguments, no run_steps,
    # no focus, no snapshots and no separate input controller.
    methods = {
        "get_guide": dict(topic="overview"),
        "check_permissions": dict(prompt=False),
        "launch_app": dict(path=str(GUI), additional_arguments=[], start_minimized=False),
        "end_session": dict(session="texzi-once"),
    }
    require(proc is not driver and proc.pid != driver.pid and name in methods and name in tools, "launcher-method")
    require(not sent and not report.get("r6"), "late-launcher")
    args = methods[name]
    if "session" in tools[name]:
        args["session"] = "texzi-once"
    if name == "launch_app":
        r = report["channels"]
        require(r.get("ready") and not r.get("attempted") and not r.get("closed"), "launcher-duplicate")
        r["attempted"] = True
    answer = gui_rpc(proc, "tools/call", dict(name=name, arguments=args))
    require(not answer.get("isError"), "launcher-error")
    if name in ("get_guide", "end_session"):
        return
    if "structuredContent" in answer:
        return answer["structuredContent"]
    return json.loads(answer["content"][0]["text"])


def gui_launch(binary, options, launch_env, runner_level, runner_user, main_caps):
    bits = report["channels"]
    require(not sent and not bits.get("attempted") and bits.get("env_split") is True)
    stage("launcher-open")
    require(sha(binary.read_bytes()) == EXE and sha(GUI.read_bytes()) == report["candidate"]["gui"])
    started = stamp()
    proc = subprocess.Popen([binary, "mcp"], stdin=subprocess.PIPE, **dict(options, env=launch_env))
    tools = {}
    try:
        require(proc.pid > 0 and proc.pid != driver.pid and session(proc.pid) == session(driver.pid))
        stage("launcher-identity")
        check_driver_process(proc, started, binary, runner_level, runner_user)
        stage("launcher-hello")
        hello = gui_rpc(proc, "initialize", dict(protocolVersion="2025-06-18", capabilities={},
                       clientInfo=dict(name="texzi-launch", version="1")))
        require(hello["serverInfo"]["version"] == "0.73.7")
        stage("launcher-desktop")
        check_driver_scope(proc, started, binary, runner_level, runner_user)
        bits["peer_identity"] = True
        gui_rpc(proc, "notifications/initialized", {}, True)
        rows = gui_rpc(proc, "tools/list", {})["tools"]
        tools = {t["name"]: t["inputSchema"].get("properties", {}) for t in rows}
        require(len(rows) == len(tools) and tools == schema, "launcher-schema")
        require({"get_guide", "check_permissions", "launch_app", "end_session"} <= tools.keys())
        require({"path", "additional_arguments", "start_minimized"} <= tools["launch_app"].keys())
        require(all(hotkey_contract(tools).values()), "launcher-mismatch")
        bits["same_schema"] = True
        stage("launcher-permissions")
        gui_request(proc, tools, "get_guide")
        caps = gui_request(proc, tools, "check_permissions")
        require(gui_caps(caps, runner_level) and gui_caps(main_caps, runner_level), "launcher-permission")
        bits["same_permissions"] = True
        check_driver_scope(proc, started, binary, runner_level, runner_user)
        bits["ready"] = True
        stage("launch")
        launch_start = stamp()
        response = gui_request(proc, tools, "launch_app")
        returned = time.monotonic()
        # Admit only the PID. Never pass launch-time windows, IDs or tokens
        # between runtimes. The original controller rediscovers the window.
        target = response["pid"]
        require(type(target) is int and target > 0 and target not in (driver.pid, proc.pid, os.getpid()))
        require(session(target) == session(driver.pid) and proc.poll() is None)
        bits["single_gui"] = True
        return target, launch_start, returned
    finally:
        try:
            if proc.poll() is None and "end_session" in tools:
                gui_request(proc, tools, "end_session")
                bits["ended"] = True
        finally:
            proc.stdin.close()
            require(proc.wait(timeout=8) == 0, "launcher-exit")
            bits["closed"] = True


def split_env(env, flags):
    keys = {"GITHUB_ACTIONS", "RUNNER_ENVIRONMENT", "RUNNER_OS", "TEXZI_TRACE_BLITZ", "TEXZI_BLITZ_PANEL_TRIAL"}
    require(not (keys & {k.upper() for k in env}) and set(flags) <= keys, "main-env")
    expected = {"TEXZI_TRACE_BLITZ"}
    require(flags == {"TEXZI_TRACE_BLITZ": "1"})
    launch = dict(env, **flags)
    require(set(launch) - set(env) == expected and all(launch[k] == env[k] for k in env))
    report["channels"] = {"env_split": True, "panel": "TEXZI_BLITZ_PANEL_TRIAL" in launch}
    return launch


def observe():
    global driver, main, pid, report, schema, process, FIX, guard, prefs
    report = json.loads(REPORT.read_text(encoding="ascii"))
    require(report["stage"] == "driver-sealed")
    scene = os.environ["SCENE"]
    require(scene == report["scene"])
    require(scene in SCENES and report["head"] == HEAD)
    report.update(assisted=False, natural_focus=False, direct_ready=False, first_letter_verified=False)
    report["observer"] = "warm-tree"
    report["mode"] = "direct-trace"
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
    require(scene in SCENES)
    gui_flags = {}
    report["probe_requested"] = True
    if report["probe_requested"]:
        gui_flags["TEXZI_TRACE_BLITZ"] = "1"
    stage("permissions-helper")
    system = Path(env["SystemRoot"]) / "System32"
    helper = system / "WindowsPowerShell" / "v1.0"
    require((helper / "powershell.exe").is_file())
    env["PATH"] = os.pathsep.join((str(system), str(helper)))
    for key in ("APPDATA", "LOCALAPPDATA"):
        (work / key).mkdir()
        env[key] = str(work / key)
    fixture()
    launch_env = split_env(env, gui_flags)
    options = dict(cwd=FIX, env=env, stderr=subprocess.DEVNULL, stdout=subprocess.PIPE)
    version = subprocess.run([binary, "--version"], **options, timeout=10, check=True)
    require(version.stdout.strip() == b"cua-driver 0.73.7")
    stage("doctor")
    subprocess.run([binary, "doctor"], **options, timeout=20, check=True)
    stage("stdio")
    controller_start = stamp()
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
                 "run_steps", "click", "hotkey", "type_text", "press_key"} <= tools)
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
        require(driver_level == runner_level and gui_caps(caps, runner_level))
        check_driver_scope(driver, controller_start, binary, runner_level, runner_user)
        report["channels"]["main_identity"] = True
        pid, started, launch_returned = gui_launch(binary, options, launch_env, runner_level, runner_user, caps)
        require(report["channels"].get("closed") and report["channels"].get("ended"), "launcher-live")
        stage("launch-reply")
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
            main = window(())
            stage("launch-first-state")
            registration(launch_returned)
            passed("own-window")
            if scene == "local":
                local_scene()
            elif scene in CODE_SCENES:
                exercise(work, child_level, runner_user)
            else:
                peer_launch(work, child_level, runner_user)
        finally:
            kernel.CloseHandle(c.c_void_p(process))
    finally:
        try:
            if driver.poll() is None and "end_session" in globals().get("schema", {}):
                call("end_session", session="native-check")
                report["channels"]["main_ended"] = True
        finally:
            driver.stdin.close()
            require(driver.wait(timeout=8) == 0, "controller-exit")
            report["channels"]["main_closed"] = True
    require(report.get("multiline_done") is True)
    if scene in NEGATIVE:
        proof = "actual-selection-veto" if scene == "vscode-selection" else "negative-no-text-sent"
        require(proof in report["checks"] and not report["assisted"] and "invoke" in sent
                and "confirm" not in sent and not any(t.startswith("letter-") for t in sent))
    else:
        require(report["dismissed"] and "confirm" in sent and "undo" in sent)
        require(report["natural_focus"] and report["direct_ready"] and report["first_letter_verified"]
                and not report["assisted"] and "single-insert-and-undo" in report["checks"])
    require(report.get("probe") and not report.get("unknown_probe") and not report["channels"]["panel"])
    require(all(report["r8"].get(k) is True for k in ("invoked", "ack", "pointer_same_at_return",
                "pointer_same", "read_complete")))
    require(scene in NEGATIVE or report["r8"].get("draft_foreground_observed") is True)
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
                   user.GetAncestor, user.GetParent, user.GetDlgItem, kernel.OpenProcess, user.GetClipboardOwner, user.GetClipboardData,
                   kernel.GlobalLock, kernel.GlobalSize):
            fn.restype = c.c_void_p
        {"prepare": prepare, "observe": observe}[sys.argv[1]]()
    except Exception as exc:
        if REPORT.exists():
            report["failure"] = failure(exc)
            report["error"] = "timeout" if isinstance(exc, (TimeoutError, subprocess.TimeoutExpired)) else "unverified"
            report["passed"] = False
            stage(report.get("stage", "preflight"))
        sys.exit(1)
