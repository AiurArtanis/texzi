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

HEAD = "fe95cc9e04453f35f559da6468f48823303a031c"
TREE = "85d1c3ea4580d722ae759ccbe4511e6abe81fd9d"
SCENES = ('wt-echo',)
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


TERMINAL = "terminal-1.25.3551.0"
WT_SHA = "46ec9ce3b2a5ab413bd16136302b8213fd56a2ea7d5f94a9f6a3866ff31ede52"
WT_FILES = {
    "WindowsTerminal.exe": "f9cdf37e5ea86dd38d3f2b3e72f1ea6d648768c79a34b6c3f6bdade5f4351268",
    "OpenConsole.exe": "2e5cc8d417a065b55815b5ad8e9ade134a7fe6f964025f4ca7a81f32fd67d952",
}


def wt_archive():
    url = ("https://github.com/microsoft/terminal/releases/download/v1.25.3551.0/"
           "Microsoft.WindowsTerminal_1.25.3551.0_x64.zip")
    data = read(url)
    require(len(data) == 12129669)
    z = archive(data, WT_SHA)
    require(len(z.namelist()) == 63 and all(
        n.replace("\\", "/").startswith(TERMINAL + "/") for n in z.namelist()))
    require(all(sha(z.read(TERMINAL + "/" + name)) == digest for name, digest in WT_FILES.items()))
    return data, z


def wt_prepare():
    stage("terminal-seal")
    data, _ = wt_archive()
    with (ROOT / "terminal.zip").open("xb") as f:
        f.write(data)
    report["wt_archive"] = WT_SHA
    passed("terminal-sealed")


def wt_files(work):
    stage("portable-configuration")
    # The Medium process must be able to write only its fresh local state.
    bundle = archive((ROOT / "terminal.zip").read_bytes(), WT_SHA)
    folder = work / TERMINAL
    require(not folder.exists())
    bundle.extractall(work)
    require(folder.resolve(strict=True) == folder and not (folder.stat().st_file_attributes & 0x400))
    for file, digest in WT_FILES.items():
        require(sha((folder / file).read_bytes()) == digest)
    marker = folder / ".portable"
    marker.touch(exist_ok=False)
    # Use Terminal's own portable defaults. No authored settings or state.
    require(not marker.stat().st_size and not (folder / "settings").exists())
    report["wt_fresh_portable"] = True
    interpreter = Path(os.environ["SystemRoot"]) / "System32/cmd.exe"
    require(interpreter.resolve(strict=True) == interpreter and not any(
            ch in str(interpreter) for ch in (' ', '"', '&', '|', '<', '>', '%')))
    return folder / "WindowsTerminal.exe"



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
        "run_id": "51937240299",
        "attempt": "1",
        "artifact": "17908238977",
        "job": "160579479341",
        "bytes": 26729753,
        "merge_sha": "14771d5ee566a3c34341d05d0a0e3d8a0ebc5f45",
        "envelope": "1b2d58a510c4641f927637feb365a29c8cfac2a471f6bba70359727acf962a8a",
        "portable": "15604aa519d2734826f6bc67737d268373d43035ba579210bde87d7447db44cf",
        "gui": "37209b248ef35d078e648442ae28d6fbd497557572235f91049bf2cde30f3867",
        "cli": "0505eabb1ca2adb9f4e1dc26274f55651e27556722c4349ca43d48bd35d73780"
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
    require(run["head_branch"] == branch and run["check_suite_id"] == 140395099217)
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
    wt_prepare()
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
        if audit == "wt-ok":
            require(sent == WT_INIT and report["actions"].get(audit) == "pending"
                    and (args["pid"], args["window_id"]) == wt_lock.pop("startup", None)
                    and args["delivery_mode"] == "background" and args["foreground_fallback"] is False
                    and len(args["steps"]) == 1 and args["steps"][0]["tool"] == "click", "wt-dialog-once")
        else:
            require(isinstance(audit, str) and audit in sent)
        prefix_gate(audit)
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
    require(name in SCENES and tag not in sent, "duplicate-action")
    require(guard.read_bytes() == ORIGINAL.encode(), "origin-changed")
    if name in NEGATIVE:
        allowed = set(SETUP) | {"invoke"}
        if name == "vscode-selection":
            allowed.update(("seed", "left1", "left2", "probe-left", "probe-return", "select-one"))
        require(tag in allowed, "negative-action")
    if "invoke" in sent:
        require(name not in NEGATIVE and (tag.startswith("letter-") or tag in
                ("confirm", "idle-prompt")), "after-invoke")
    if owner:
        if name == "local":
            require(owner == (pid, process, main) and hwnd == main and tag in ("invoke", "undo"))
        else:
            require(hwnd != main and owner[0] != pid)
    require(name == "wt-echo" and tag in WT_STEPS, "terminal-scope")
    if tag == "confirm" or tag.startswith("letter-"):
        require("invoke" in sent and report["actions"].get("invoke") == "ack" and "confirm" not in sent,
                "invalid-draft-stage")
    if tag == "confirm":
        require(report.get("can_insert") and "filled-focus" in report["checks"] and
                all(report["actions"].get("letter-"+str(i)) == "ack" for i in range(len(DRAFT)))
                and tool == "hotkey", "not-filled")
    if tag == "invoke":
        require(CHORD=="Ctrl+Alt+F9" and report.get("registered") and report.get("chord_visible") and owner and row is None and
                all(report["actions"].get(k) == "ack" for k in SETUP) and "stable" in report["frames"])
    elif tag not in WT_INIT:
        require(report["direct_ready"] and report["natural_focus"] and not report["assisted"] and
                "empty-focus" in report["checks"] and hwnd == direct_draft and not owner, "unproven-handoff")
    if tag in WT_INIT or tag=="idle-prompt":
        require(tool=="click" and not owner and not args and row is not None and
                "invoke" in row.get("actions",[]) and not row.get("offscreen"))
        if tag=="idle-prompt":
            require(row["role"]=="Button" and row["label"]==PROMPT_BUTTON and row.get("enabled")
                    and not {"toggle","select"}.intersection(row["actions"]) and not report["can_insert"]
                    and report["frames"]["pending"]["unchanged"] and "filled-focus" in report["checks"])
        args["element_token"]=row["element_token"]
    else:
        require(row is None and tool in ("hotkey","press_key"))
        if tag.startswith("letter-"):
            require(args=={"key":DRAFT[int(tag[-1])]})
    require(not any(k in args for k in ("pid","window_id","delivery_mode")))
    wt_gate(tag, hwnd, owner, tool, args)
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
    mode = "background" if tag=="idle-prompt" else "foreground"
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
    if tag=="idle-prompt":
        require(receipt["reported"]=="uia-invoke", "prompt-invoke")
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
        require(not stats["can_insert"], "early-permission")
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
    keys.update(has_text=30040, has_value=30043, has_text_edit=30149)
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
    if report.get("scene") in ("cmd", "wt-echo") and "排除密码、逐键操作与广播" in words:
        if PROMPT_CAPTION in words and "Ctrl+Shift+C 复制 · Ctrl+Enter 回填" not in words:
            return "prompt-pending"
        return "unknown"
    if "Ctrl+Shift+C 复制 · Ctrl+Enter 回填" in words:
        return "external"
    if "已识别输入框，无法精确回填，请手动复制" in words:
        return "no-adapter"
    if "Ctrl+Shift+C 复制 · Esc 关闭" in words:
        return "copy-only"
    return "unknown"


direct_draft = None


def r6_cursor():
    pt = wt.POINT()
    return (pt.x, pt.y) if user.GetCursorPos(c.byref(pt)) else None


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
    require(variant == "wt-echo" and report["wt_archive"] == WT_SHA)
    image = work / TERMINAL / "WindowsTerminal.exe"
    interpreter = Path(os.environ["SystemRoot"]) / "System32/cmd.exe"
    argv = ["-w", "new", "new-tab", "--title", "B2Fixture164", "--suppressApplicationTitle",
            "--inheritEnvironment", str(interpreter), "/D", "/Q"]
    require(args == dict(path=str(image), additional_arguments=argv, start_minimized=False), "launch-not-fixture")


def r8_pointer(field):
    r = report["r8"]
    after = r6_cursor()
    r[field] = after is not None and sensor.start_cursor == after
    require(r[field], "pointer-changed")


def r8_roundtrip(hwnd, owner):
    r = report["r8"] = {}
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
    require(report["binding"] == "prompt-pending", "no-prompt-ticket")
    normal_draft(last, "prompt-pending")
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
        require(binding(strings(last)) == "prompt-pending", "binding-changed")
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
    if user.GetForegroundWindow() == hwnd:
        active(hwnd, *owner)
        require_only("source")
    else:
        foreground(draft)
    r["draft_foreground_observed"] = any(k == draft for _, k in sensor.log)
    r8_pointer("pointer_same")
    require(guard.read_bytes() == ORIGINAL.encode())


def prefix_gate(audit):
    if not (audit.startswith("letter-") or audit in ("idle-prompt","confirm")):
        return
    prior = len(DRAFT) if audit in ("idle-prompt","confirm") else int(audit[7:])
    require(report["r8"].get("ack") is True and report["r8"].get("read_complete") is True
            and report["r8"].get("pointer_same_at_return") is True and report["r8"].get("pointer_same") is True)
    exact = report.get("filled", {})
    require(len(exact) == prior and (not prior or report.get("first_letter_verified") is True))
    for i in range(prior):
        row = exact[str(i+1)]
        require(row.get("rows") == 1 and row.get("exact_button") is True and row.get("exact_label") is True
                and report["actions"].get("letter-" + str(i)) == "ack", "missing-prefix")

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
        visible=True, exact_draft=DRAFT in words,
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
        wt_live()
        wt_frame(origin, owner, "after-wait", active_sample[0])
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
    wanted = "排除密码、逐键操作与广播"
    require(expected == "prompt-pending" and PROMPT_CAPTION in words)
    require(tree["window_title"] == "闪写" and binding(words) == expected
            and words.intersection((switch, ready, wanted)) == {wanted}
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


def class_name(hwnd):
    name = c.create_unicode_buffer(48)
    require(user.GetClassNameW(c.c_void_p(hwnd), name, len(name)))
    return name.value


def fixed_marker(leaf, slot, expected):
    require(report["scene"]=="wt-echo" and slot==23 and expected in ("B2Fixture164",PROMPT_BUTTON,"回填"))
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
    require(needle in (PROMPT,PROMPT+DRAFT))
    auto = c.windll.oleaut32
    auto.SysAllocString.restype = P
    bstr = P(auto.SysAllocString(c.c_wchar_p(needle)))
    require(bstr)
    try:
        return query(span, 8, bstr, I(int(backward)), I(0), optional=True)
    finally:
        auto.SysFreeString(bstr)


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


PROMPT = "B2Fixture164>"
def unique_prompt(pattern, text, record):
    # The provider's search cursor can survive a direction change. Never use
    # the same TextRange for both directions or for the exact echo search.
    require(text in ("", DRAFT) and DRAFT == "nihao")
    a, b, whole = (query(pattern, 7) for _ in range(3))
    record["equal_bounds"] = all(compare(a, x) == 0 and compare(a, x, 1, 1) == 0
                                 for x in (b, whole))
    require(record["equal_bounds"], "prompt-bounds")
    start = find_exact(a, PROMPT)
    end = find_exact(b, PROMPT, backward=True)
    record["unique_prompt"] = bool(start and end and compare(start, end) == 0
                                   and compare(start, end, 1, 1) == 0)
    require(record["unique_prompt"], "prompt-marker")
    match = find_exact(whole, PROMPT + text)
    require(match and compare(match, start) == 0, "prompt-same-start")
    return match


def one_row(hit):
    # Physical rectangles are retained in memory only. No pixel content.
    point = query(hit, 10, out=c.c_size_t)
    require(point.value, "prompt-rectangle")
    arr = P(point.value)
    lib = c.windll.oleaut32
    try:
        lo, hi = c.c_long(), c.c_long()
        require(lib.SafeArrayGetDim(arr) == 1 and lib.SafeArrayGetElemsize(arr) == 8 and
                lib.SafeArrayGetLBound(arr, 1, c.byref(lo)) == 0 and
                lib.SafeArrayGetUBound(arr, 1, c.byref(hi)) == 0 and hi.value-lo.value == 3,
                "prompt-wrap")
        coords = []
        for index in range(lo.value, hi.value + 1):
            item = c.c_double()
            require(lib.SafeArrayGetElement(arr, c.byref(c.c_long(index)), c.byref(item)) == 0)
            coords.append(item.value)
        require(coords[2] > 0 and coords[3] > 0, "prompt-missing")
        return tuple(coords)
    finally:
        lib.SafeArrayDestroy(arr)


def preceding_cell(hwnd, choice, record):
    # Only a private range clone, no changes to selection or reading character data.
    cell = query(choice, 3)
    moved = query(cell, 14, I(0), I(0), I(-1), out=I, optional=True)
    record["cell"] = bool(moved is not None and moved.value == -1 and
                          compare(cell, choice) == -1 and compare(cell, choice, 1, 0) == 0)
    require(record["cell"], "prompt-cell")
    x, y, width, height = one_row(cell)
    client, origin = wt.RECT(), wt.POINT()
    require(user.GetClientRect(P(hwnd), c.byref(client)) and
            user.ClientToScreen(P(hwnd), c.byref(origin)) and user.GetForegroundWindow() == hwnd)
    record["inside"] = (origin.x <= x and origin.y <= y and
                        x + width < origin.x + client.right and y + height <= origin.y + client.bottom)
    require(record["inside"], "prompt-outside")
    return x, y, width, height


PROMPT_BUTTON = "已确认普通提示符"
PROMPT_CAPTION = "口令状态未知，仅限空闲且有回显的提示符"


def prompt_action(draft, pending):
    # One exact action on this draft only. Never visit or select a console
    # element. Use the product test id as an independent second witness.
    foreground(draft)
    require(draft != main and window(("闪写",)) == draft, "prompt-window")
    ident, label = (("texzi.blitz.confirm-prompt", PROMPT_BUTTON) if pending else
                    ("texzi.blitz.send", "回填"))
    exact_button(draft, ident, label)
    return prompt_row(draft, pending, label)


def exact_button(draft, ident, label):
    root = query(uia, 6, P(draft))
    require(query(root, 20, out=I).value == pid, "prompt-action-root")
    lib = c.windll.oleaut32
    lib.SysAllocString.restype = P
    data = P(lib.SysAllocString(c.c_wchar_p(ident)))
    require(data and c.sizeof(StatusArg) == 24)
    try:
        condition = query(uia, 23, I(30011), StatusArg(8, (c.c_ushort * 3)(), data, None))
    finally:
        lib.SysFreeString(data)
    items = query(root, 6, I(4), condition)
    require(query(items, 3, out=I).value == 1, "prompt-action-id")
    button = query(items, 4, I(0))
    require(query(button, 20, out=I).value == pid and query(button, 21, out=I).value == 50000
            and not query(button, 38, out=I).value and query(button, 28, out=I).value
            and fixed_marker(button, 23, label), "prompt-action-state")


def prompt_row(draft, pending, label):
    tree = state(draft, [])
    words = strings(tree)
    require(PROMPT_CAPTION in words and ("回填" if pending else PROMPT_BUTTON) not in words,
            "prompt-action-ambiguous")
    body(tree, "filled")
    require(report["can_insert"] == (not pending), "prompt-permit")
    row = one(tree, ("Button",), (label,))
    require("invoke" in row.get("actions", []) and not row.get("offscreen"), "prompt-token")
    foreground(draft)
    report.setdefault("prompt_control", {})["pending" if pending else "ready"] = True
    return row


WT_INIT = {"settings", "bindings", "close-settings"}
WT_STEPS = WT_INIT | {"invoke", "idle-prompt", "confirm"} | {"letter-" + str(i) for i in range(5)}
wt_lock = {}


def wt_inspect():
    if report["scene"] == "wt-echo":
        return bool(WT_INIT <= sent <= WT_STEPS and report["registered"] and report["chord_visible"])
    return not sent and report["scene"] in ("wt-read", "wt-ready")


def wt_live():
    hwnd, owner, target, shell, tid = wt_lock["origin"]
    who, handle, focus = owner
    live(shell, target)
    live(handle, who)
    require(pid_of(hwnd, who) == who and user.GetWindowThreadProcessId(P(hwnd), None) == tid
            and same_desktop(tid) and class_name(hwnd) == "CASCADIA_HOSTING_WINDOW_CLASS"
            and user.GetAncestor(P(focus), 2) == hwnd and pid_of(focus, who) == who
            and user.IsWindowVisible(P(hwnd)) and user.IsWindowEnabled(P(hwnd)), "wt-origin")


def wt_gate(tag, hwnd, owner, tool, args):
    # Only the global shortcut registered by the pinned Texzi instance can
    # be requested from this peer. No other actions on the terminal itself.
    require(CHORD == "Ctrl+Alt+F9" and DRAFT == "nihao" and tag in WT_STEPS)
    if tag in WT_INIT:
        require(not owner and hwnd == main and tool == "click" and sent < WT_INIT)
        return
    wt_live()
    require(wt_inspect() and report["actions"].get("wt-ok") == "ack")
    if owner:
        require(tag == "invoke" and sent == WT_INIT and wt_lock["origin"][:2] == (hwnd, owner)
                and tool == "hotkey" and args == {"keys": ["ctrl", "alt", "f9"]}
                and wt_lock.pop("armed", False), "wt-not-armed")
        return
    require(tag != "invoke" and hwnd == wt_lock["draft"] and hwnd != main and pid_of(hwnd) == pid)
    if tag == "confirm":
        require(tool == "hotkey" and sent == WT_STEPS - {"confirm"} and wt_lock.pop("confirmed", False)
                and args == {"keys": ["ctrl", "return"]} and report["binding"] == "external")
    elif tag == "idle-prompt":
        require(tool == "click" and sent == WT_STEPS - {"idle-prompt", "confirm"}
                and wt_lock.pop("pending", False) and report["binding"] == "prompt-pending")
    else:
        require(tool == "press_key" and tag == "letter-" + str(len(sent)-4)
                and report["binding"] == "prompt-pending")


def wt_literal(span, expected):
    # Only a bounded clone for this fixture after both ends are established.
    require(report["scene"] == "wt-echo" and expected in ("B2Fixture164>", "B2Fixture164>nihao", "nihao"))
    value = query(span, 12, I(len(expected) + 1), out=StringOut)
    require(value, "wt-literal-unavailable")
    try:
        return (c.windll.oleaut32.SysStringLen(P(value.value)) == len(expected)
                and c.string_at(value.value, len(expected)*2) == expected.encode("utf-16-le"))
    finally:
        c.windll.oleaut32.SysFreeString(P(value.value))


def wt_exact(hit, choice, record, echo, origin):
    # v1.25.3551.0's UIA FindText for this exact ASCII fixture returned an
    # extra cell in both observations of 51556874428. Never accept an offset
    # without the independent length, range, exact literal and row checks.
    require(report["scene"] == "wt-echo" and PROMPT == "B2Fixture164>" and DRAFT == "nihao")
    expected = PROMPT + (DRAFT if echo else "")
    start = query(hit, 3)
    bounded = query(hit, 3)
    require(compare(hit, choice, 1, 0) == 1 and compare(choice, hit, 0, 1) == -1)
    record["width_exact"] = (query(start, 14, I(0), I(0), I(len(expected)), out=I).value == len(expected)
                             and compare(start, choice) == 0)
    record["tail_exact"] = (query(bounded, 14, I(1), I(0), I(-1), out=I).value == -1
                            and compare(hit, bounded) == compare(bounded, choice, 1, 0) == 0
                            and compare(bounded, choice, 1, 1) == 0)
    require(record["width_exact"] and record["tail_exact"], "wt-offset")
    rect = one_row(bounded)
    require(compare(bounded, choice) == -1)
    if origin:
        record["same_start"] = compare(bounded, origin[2]) == 0
        record["same_row"] = rect[:2] == origin[3][:2] and rect[3] == origin[3][3]
        require(record["same_row"] and record["same_start"], "wt-row")
        if not echo:
            require(compare(choice, origin[1]) == compare(choice, origin[1], 1, 1) == 0 and rect == origin[3])
    if echo:
        added = query(bounded, 3)
        require(origin and compare(origin[1], choice) == -1 and compare(origin[1], origin[1], 0, 1) == 0)
        require(query(added, 14, I(0), I(0), I(13), out=I).value == 13 and
                compare(added, origin[1]) == compare(added, choice, 1, 0) == 0)
        end = query(added, 3)
        require(query(end, 14, I(0), I(0), I(5), out=I).value == 5 and compare(end, choice) == 0)
        x, y, w, h = one_row(added)
        record["delta_cells"] = ((y, h) == (rect[1], rect[3]) and x == rect[0] + origin[3][2]
                                 and x + w == rect[0] + rect[2] and abs(w - 5*origin[3][2]/13) < 1)
        require(record["delta_cells"], "wt-geometry")
        record["exact_delta"] = wt_literal(added, DRAFT)
        require(record["exact_delta"], "wt-delta")
    record["exact_line"] = wt_literal(bounded, expected)
    require(record["exact_line"], "wt-line")
    return bounded


def wt_unchanged(hwnd, draft, initial, label):
    # Retained UIA provider only; no change to focus, selection or contents.
    foreground(draft)
    wt_live()
    leaf = initial[0]
    who = wt_lock["origin"][1][0]
    root = query(uia, 6, P(hwnd))
    require(query(root, 20, out=I).value == who and query(leaf, 20, out=I).value == who
            and not query(leaf, 35, out=I).value and not query(leaf, 38, out=I).value)
    tabs = query(root, 6, I(4), query(uia, 23, I(30003), StatusArg(3, (c.c_ushort * 3)(), 50019, None)))
    require(query(tabs, 3, out=I).value == 1 and fixed_marker(query(tabs, 4, I(0)), 23, "B2Fixture164"))
    r = report["frames"][label] = dict(tab_count=1, tab_title_marker=True, role=50020, away=True)
    _, owner, *_ = wt_lock["origin"]
    r["nearest_focus"] = wt_ancestor(leaf, root, who, owner[2])
    pane = wt_layers(root, leaf, who, state(hwnd, who=who), r)
    require(r["exclusivity"] and r["single_pane"] and r["pane"]["enabled"]
            and query(uia, 3, pane, initial[4], out=I).value, "wt-pane")
    choice = ranges(pane, r["pane"])
    require(choice and r["pane"].get("collapsed") and is_read_only(choice) is False)
    pattern = query(pane, 14, I(10014), c.cast(iid("32eba289-3583-42c9-9c59-3b6d9a1e9b6a"), P))
    wt_exact(unique_prompt(pattern, "", r), choice, r, False, initial)
    wt_live()
    foreground(draft)
    r["unchanged"] = True


def wt_ancestor(leaf, root, who, focus):
    walker, node, nearest = query(uia, 16), leaf, None
    for _ in range(48):
        require(query(node, 20, out=I).value == who)
        native = query(node, 36, out=c.c_size_t)
        if native and not nearest:
            nearest = native.value
        if query(uia, 3, node, root, out=I).value:
            return nearest == focus
        node = query(walker, 3, node)
    require(False, "wt-root")


def wt_submit(hwnd, owner, initial):
    require(sent == WT_INIT and report["scene"] == "wt-echo" and report["frames"]["stable"]["same_anchor"])
    wt_live()
    active_sample[:] = [initial]
    wt_lock["armed"] = True
    draft = obtain_draft(hwnd, owner)
    require(draft != hwnd and (report["natural_focus"] and report["direct_ready"] and not report["assisted"])
            and report["binding"] == "prompt-pending", "no-prompt-ticket")
    wt_lock["draft"] = draft
    wt_unchanged(hwnd, draft, initial, "before_edit")
    witness(draft, "empty")
    draft_keys(draft)
    require(not report["can_insert"] and all(row["can_insert"] is False for row in report["filled"].values()) and guard.read_bytes() == ORIGINAL.encode())
    wt_unchanged(hwnd, draft, initial, "pending")
    row = prompt_action(draft, True)
    wt_lock["pending"] = True
    act_once("idle-prompt", draft, "click", row)
    require(report["delivery"]["idle-prompt"]["reported"] == "uia-invoke", "wt-invoke-only")
    wt_unchanged(hwnd, draft, initial, "after_permission")
    report["binding"] = binding(strings(state(draft)))
    require(report["binding"] == "external", "no-permission")
    prompt_action(draft, False)
    witness(draft, "filled")
    wt_unchanged(hwnd, draft, initial, "before_delivery")
    body(state(draft, []), "filled")
    require(report["can_insert"] and guard.read_bytes() == ORIGINAL.encode())
    foreground(draft)
    wt_lock["confirmed"] = True
    confirm_once(hwnd, owner, draft)
    require(sent == WT_STEPS)
    wt_live()
    echo = wt_frame(hwnd, owner, "echo", initial)
    time.sleep(.4)
    wt_live()
    kept = wt_frame(hwnd, owner, "retained", initial)
    require(compare(echo[1], kept[1]) == 0 and echo[3] == kept[3])
    passed("prompt-exact-retained")
    outcome(draft)
    require(report["dismissed"] and guard.read_bytes() == ORIGINAL.encode(), "draft-visible")
    passed("prompt-exact-no-execution")


def wt_child(who, level, account, start):
    # Narrow process identity check on the verified terminal's direct child
    # only. No other command line read, no shell input or console attachment.
    exe = Path(os.environ["ProgramFiles"]) / "PowerShell/7/pwsh.exe"
    require(type(who) is int and who > 0 and exe.is_file())
    check = r"""
$ErrorActionPreference='Stop'
try {
    $cmd=Join-Path $env:SystemRoot 'System32\cmd.exe'
    foreach ($sample in 0..4) {
        $peers=@(Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId=WT_PID AND Name='OpenConsole.exe'" -Property ProcessId)
        $rows=@(Get-CimInstance -ClassName Win32_Process -Filter "ParentProcessId=WT_PID AND Name='cmd.exe'" -Property ProcessId,CommandLine)
        if ($rows.Count -ne 0 -or $peers.Count -gt 1) {break}
        if ($sample -lt 4) {Start-Sleep -Milliseconds 500}
    }
    $kind='absent'
    $child=0
    if ($rows.Count -gt 1) {$kind='multiple'}
    if ($rows.Count -eq 1) {
        $kind='mismatch'
        if (!$rows[0].CommandLine) {$kind='unavailable'}
        if ($rows[0].CommandLine -in @("$cmd /D /Q",('"' + $cmd + '" /D /Q'))) {
            $kind='exact'
            $child=$rows[0].ProcessId
        }
    }
    [Console]::Write(('{0}:{1}:{2}:{3}' -f $kind,$sample,[Math]::Min(2,$peers.Count),$child))
} catch {exit 5}
"""
    result = subprocess.run([exe, "-NoProfile", "-NonInteractive", "-Command",
                             check.replace("WT_PID", str(who))],
                            timeout=12, capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW)
    report["shell_query"] = {0: "returned", 5: "cim-failed"}.get(result.returncode, "helper-failed")
    x = re.fullmatch(rb"(absent|multiple|unavailable|mismatch|exact):([0-4]):([0-2]):([0-9]{1,10})", result.stdout)
    require(result.returncode == 0 and x, "shell-unknown")
    kind, tick, peers, value = x.groups()
    report.update(shell_query=kind.decode("ascii"), shell_sample=int(tick),
                  sibling_consoles=int(peers), shell_direct=kind in (b"exact", b"unavailable", b"mismatch"),
                  shell_profile=kind == b"exact" if kind in (b"exact", b"mismatch") else None)
    require(kind == b"exact" and int(peers) <= 1, "shell-unknown")
    target = int(value)
    require(target > 0 and target not in (who, pid, driver.pid))
    shell = kernel.OpenProcess(0x101000, False, target)
    require(shell)
    try:
        pin(shell, start)
        own_image(shell, Path(os.environ["SystemRoot"]) / "System32/cmd.exe")
        live(shell, target)
        require(identity(shell) == (level, account) and level == 8192)
        return target, shell
    except Exception:
        kernel.CloseHandle(P(shell))
        raise


def wt_window(rows, who, handle):
    require(wt_inspect())
    live(handle, who)
    report["wt_windows"] = len(rows)
    require(len(rows) <= 1, "extra-terminal")
    if not rows:
        return None
    item, = rows
    hwnd = int(item["window_id"])
    require(hwnd and pid_of(hwnd, who) == who)
    report["wt_list_title"] = "B2Fixture164" in (item.get("title") or item.get("window_title") or "")
    report["wt_top"] = user.GetAncestor(P(hwnd), 2) == hwnd
    report["wt_visible"] = bool(user.IsWindowVisible(P(hwnd)) and user.IsWindowEnabled(P(hwnd)))
    report["wt_win32"] = class_name(hwnd) == "CASCADIA_HOSTING_WINDOW_CLASS"
    require(report["wt_top"] and report["wt_win32"] and report["wt_visible"], "wt-window")
    return hwnd


def wt_button_id(leaf):
    # Compare only automation identifiers on the synthetic button. Never
    # return the raw id, title, name or any text from a Terminal pane.
    raw = query(leaf, 29, out=StringOut, optional=True)
    if not raw:
        return "unavailable"
    try:
        size = c.windll.oleaut32.SysStringLen(P(raw.value))
        for key in ("PrimaryButton", "SecondaryButton", "CloseButton",
                    "NewTabSplitButton", "WindowCloseButton", "WindowMinimizeButton",
                    "WindowMaximizeButton", "TeachingTipCloseButton"):
            if size == len(key) and c.wstring_at(raw.value, size) == key:
                return key
        return "other" if size else "empty"
    finally:
        c.windll.oleaut32.SysFreeString(P(raw.value))


def wt_providers(root, panes, n, leaf, who, record):
    # Fixture provenance only, using the pinned Terminal build's UIA peer.
    # This code cannot grant Texzi a ticket or send any terminal input.
    require(wt_inspect() and report["scene"] in ("wt-ready", "wt-echo") and 1 <= n <= 2, "wt-count")
    lib = c.windll.oleaut32
    lib.SysAllocString.restype = P
    raw = P(lib.SysAllocString(c.c_wchar_p("TermControl")))
    require(raw)
    try:
        cond = query(uia, 23, I(30012), StatusArg(8, (c.c_ushort * 3)(), raw, None))
    finally:
        lib.SysFreeString(raw)
    items = query(root, 6, I(4), cond)
    record["term_controls"] = query(items, 3, out=I).value
    require(record["term_controls"] == 1, "wt-control")
    pane = query(items, 4, I(0))
    require(query(pane, 20, out=I).value == who and query(uia, 3, pane, leaf, out=I).value
            and record["role"] == 50020 and (record["strict"].get("has_text") is True if "strict" in record else
                report["scene"] == "wt-echo" and record.get("away") and query(leaf, 16, I(10014))),
            "wt-focused-control")
    seen = 0
    display = record["additional_providers"] = []
    for index in range(n):
        peer = query(panes, 4, I(index))
        require(query(peer, 20, out=I).value == who, "wt-provider")
        if query(uia, 3, peer, pane, out=I).value:
            seen += 1
            continue
        role = query(peer, 21, out=I).value
        label = dict(role=role if 50000 <= role <= 50040 else "other")
        display.append(label)
        for slot, key in ((26, "focus"), (27, "focusable"), (35, "password"), (38, "offscreen")):
            label[key] = bool(query(peer, slot, out=I).value)
        cls = query(peer, 30, out=StringOut, optional=True)
        label["class"] = "unknown"
        if cls:
            try:
                length = lib.SysStringLen(P(cls.value))
                label["class"] = next((s for s in ("TextBlock", "RichTextBlock", "Text", "Run")
                                       if length == len(s) and c.wstring_at(cls.value, length) == s), "other")
            finally:
                lib.SysFreeString(P(cls.value))
        require(not label["password"] and not label["focus"], "wt-other")
        for pat, key in ((10002, "value"), (10032, "text_edit")):
            result = query(peer, 16, I(pat), optional=True)
            label[key] = bool(result) if result is not None else "unknown"
        text = query(peer, 14, I(10014), c.cast(iid("32eba289-3583-42c9-9c59-3b6d9a1e9b6a"), P))
        span = query(text, 7)
        label["readonly"] = is_read_only(span)
        selections = query(text, 5, optional=True)
        label["selection_count"] = query(selections, 3, out=I).value if selections else None
        label["has_marker"] = bool(find_exact(span, PROMPT))
        label["display_only"] = (role == 50020 and not label["focusable"]
                                 and label["readonly"] is True and label["value"] is False
                                 and label["text_edit"] is False and not label["has_marker"]
                                 and label["selection_count"] == 0)
    require(seen == 1, "wt-peer-membership")
    record["exclusivity"] = all(item["display_only"] for item in display)
    return pane


def wt_layers(root, leaf, who, tree, record):
    require(wt_inspect() and report.get("shell_profile") is True)
    def matches(prop):
        condition = query(uia, 23, I(prop), StatusArg(11, (c.c_ushort * 3)(), 65535, None))
        items = query(root, 6, I(4), condition)
        return items, query(items, 3, out=I).value
    # UIA IsDialog, WindowIsModal, TextPatternAvailable. Count every
    # provider, including those behind an overlay. This never changes focus.
    overlay = record["layers"] = {}
    for key, prop in (("dialogs", 30174), ("modal", 30077)):
        overlay[key] = matches(prop)[1]
    for role in ("Window", "Pane", "Button", "TabItem", "Document", "Text", "Group"):
        overlay[role] = sum(row.get("role") == role for row in tree["elements"])
    if record["role"] == 50000:
        overlay["button_id"] = wt_button_id(leaf)
    # Fixed English resources in TerminalApp/Resources/en-US/Resources.resw.
    # Missing localized strings are not evidence that no modal is present.
    labels = {r.get("label") for r in tree["elements"] if r.get("role") != "Document"}
    overlay["known"] = [k for k, title in (
        ("settings-parse", "Failed to load settings"),
        ("settings-reload", "Failed to reload settings"),
        ("settings-validation", "Encountered errors while loading user settings"),
        ("new-tab", "New Tab"), ("ok", "OK"), ("cancel", "Cancel"),
        ("about", "About")) if title in labels]
    overlay["tip_nodes"] = sum(r.get("role") in ("ToolTip", "TeachingTip")
                               for r in tree["elements"])
    lib = c.windll.oleaut32
    lib.SysAllocString.restype = P
    for prop, marker in ((30012, "TeachingTip"), (30012, "ContentDialog"),
                         (30011, "CloseButton"), (30011, "ControlNoticeDialog")):
        raw = P(lib.SysAllocString(c.c_wchar_p(marker)))
        require(raw)
        try:
            cond = query(uia, 23, I(prop), StatusArg(8, (c.c_ushort * 3)(), raw, None))
        finally:
            lib.SysFreeString(raw)
        overlay[marker] = query(query(root, 6, I(4), cond), 3, out=I).value
    panes, n = matches(30040)
    record["text_providers"] = n
    if report["scene"] in ("wt-ready", "wt-echo"):
        require(record["tab_count"] == 1 and record.get("tab_title_marker")
                and record["nearest_focus"] and report["shell_query"] == "exact"
                and report["sibling_consoles"] == 1 and not overlay["dialogs"]
                and not overlay["modal"] and not overlay["tip_nodes"]
                and not overlay["TeachingTip"] and not overlay["ContentDialog"]
                and not overlay["ControlNoticeDialog"], "wt-layers")
        pane = wt_providers(root, panes, n, leaf, who, record)
    else:
        require(n == 1, "wt-provider-count")
        pane = query(panes, 4, I(0))
    require(query(pane, 20, out=I).value == who)
    require(record["tab_count"] == 1 and record["tab_title_marker"] and record["nearest_focus"]
            and overlay["dialogs"] == overlay["modal"] == 0 and
            not any(overlay[k] for k in ("TeachingTip","ContentDialog","ControlNoticeDialog")), "wt-overlay")
    record["single_pane"] = bool(query(uia, 3, leaf, pane, out=I).value)
    detail = record["pane"] = {}
    role = query(pane, 21, out=I).value
    detail["role"] = role if 50000 <= role <= 50040 else "other"
    for slot, key in ((26, "focus"), (28, "enabled"), (35, "password"), (38, "offscreen")):
        detail[key] = bool(query(pane, slot, out=I).value)
    require(role in (50020, 50030) and not detail["password"] and not detail["offscreen"],
            "wt-pane-unknown")
    return pane


def wt_offsets(hit, choice, record):
    # Read only the isolated UIA ranges. Do not read any buffer text, move
    # a live selection, normalize a discrepancy, or grant an input action.
    require(report["scene"] == "wt-ready" and not sent)
    marks = record["prompt_offsets"] = dict(
        end_vs_caret=compare(hit, choice, 1, 0),
        caret_vs_end=compare(choice, hit, 0, 1),
        start_vs_caret=compare(hit, choice),
        caret_end_vs_end=compare(choice, hit, 1, 1))
    for key, edge, amount in (("end_left", 1, -1), ("end_right", 1, 1),
                              ("ascii_width", 0, len(PROMPT))):
        clone = query(hit, 3, optional=True)
        if not clone:
            marks[key] = {"clone": False}
            continue
        moved = query(clone, 14, I(edge), I(0), I(amount), out=I, optional=True)
        marks[key] = dict(moved=moved is not None and moved.value == amount,
                          vs_caret=compare(clone, choice, edge, 0),
                          vs_end=compare(clone, hit, edge, 1))
    # Compare the rectangle of the preceding cell to the known marker.
    # Keep absolute geometry private, including in the event of failure.
    cell = query(choice, 3, optional=True)
    moved = query(cell, 14, I(0), I(0), I(-1), out=I, optional=True) if cell else None
    if moved is not None and moved.value == -1:
        marks["preceding_vs_end"] = compare(cell, hit, 0, 1)
        try:
            x, y, width, height = one_row(hit)
            cx, cy, cw, ch = one_row(cell)
            marks["geometry"] = dict(same_row=(cy, ch) == (y, height),
                                     marker_width=abs(width - len(PROMPT) * cw) < 1,
                                     touches=abs((cx + cw) - (x + width)) < 1)
        except Rejected:
            marks["geometry"] = None


def wt_frame(hwnd, owner, tag, prior):
    who, handle, focus = owner
    stage("wt-" + tag)
    require(wt_inspect())
    active(hwnd, *owner)
    listed = call("list_windows", pid=who, on_screen_only=True)
    require(wt_window(listed if isinstance(listed, list) else listed["windows"], who, handle) == hwnd)
    tree = state(hwnd, who=who)
    active(hwnd, *owner)
    record = report.setdefault("frames", {})[tag] = dict(
        gui_thread=True, focus_root=hwnd == focus,
        window_title_marker="B2Fixture164" in (tree.get("window_title") or ""))
    leaf, root, walker = query(uia, 8), query(uia, 6, P(hwnd)), query(uia, 16)
    require(query(root, 20, out=I).value == who)
    tabs = query(root, 6, I(4), query(uia, 23, I(30003),
                 StatusArg(3, (c.c_ushort * 3)(), 50019, None)))
    record["tab_count"] = query(tabs, 3, out=I).value
    require(record["tab_count"] <= 1, "wt-ambiguous")
    if record["tab_count"]:
        tab = query(tabs, 4, I(0))
        require(query(tab, 20, out=I).value == who)
        record["tab_title_marker"] = fixed_marker(tab, 23, "B2Fixture164")
    stage("wt-" + tag + "-leaf")
    record["leaf_process"] = query(leaf, 20, out=I).value == who
    require(record["leaf_process"], "wt-provider")
    role = query(leaf, 21, out=I).value
    record["role"] = role if 50000 <= role <= 50040 else "other"
    strict_metadata(hwnd, focus, leaf, record)
    for n, k in ((26, "focus"), (28, "enabled"), (35, "password"), (38, "offscreen")):
        record[k] = bool(query(leaf, n, out=I).value)
    same, nearest, node = True, None, leaf
    for depth in range(48):
        same = same and query(node, 20, out=I).value == who
        native = query(node, 36, out=c.c_size_t)
        if native and nearest is None:
            nearest = native.value
        if query(uia, 3, node, root, out=I).value:
            break
        node = query(walker, 3, node)
    else:
        require(False, "wt-root")
    record.update(depth=depth, same_process=same, nearest_root=nearest == hwnd,
                  nearest_focus=nearest == focus)
    require(same and nearest and user.GetAncestor(P(nearest), 2) == hwnd, "wt-unrelated")
    require(record["enabled"] and record["focus"] and not record["offscreen"]
            and not record["password"] and record["strict"].get("password") in (False, "unsupported"),
            "wt-protected")
    stage("wt-" + tag + "-layers")
    pane = wt_layers(root, leaf, who, tree, record)
    active(hwnd, *owner)
    stage("wt-" + tag + "-selection")
    current = ranges(pane, record["pane"])
    record["collapsed"] = record["pane"].get("collapsed")
    require(current and record.get("collapsed"), "wt-selection")
    record["readonly"] = is_read_only(current)
    pattern = query(pane, 14, I(10014), c.cast(iid("32eba289-3583-42c9-9c59-3b6d9a1e9b6a"), P))
    stage("wt-" + tag + "-prompt")
    echo = report["scene"] == "wt-echo" and tag in ("echo", "retained")
    hit = unique_prompt(pattern, DRAFT if echo else "", record)
    if report["scene"] == "wt-echo":
        require(record["exclusivity"] and record["single_pane"] and record["readonly"] is False
                and record["strict"].get("password") is False and record["strict"].get("offscreen") is False
                and record["strict"].get("focus") and record["strict"].get("enabled"), "wt-protection")
        hit = wt_exact(hit, current, record, echo, prior)
    record["prompt_end"] = compare(hit, current, 1, 0) == 0
    if report["scene"] == "wt-ready":
        wt_offsets(hit, current, record)
    else:
        require(record["prompt_end"], "wt-prompt")
    stage("wt-" + tag + "-geometry")
    rect = one_row(hit)
    preceding_box = preceding_cell(hwnd, current, record)
    if report["scene"] == "wt-echo":
        x, y, w, h = preceding_box
        record["row_cells"] = (y == rect[1] and h == rect[3] and abs(x+w - rect[0]-rect[2]) < 1
                                and abs((18 if echo else 13)*w - rect[2]) < 1)
        require(record["row_cells"], "wt-row-cells")
    if prior:
        record["same_leaf"] = bool(query(uia, 3, leaf, prior[0], out=I).value)
        record["same_provider"] = bool(query(uia, 3, pane, prior[4], out=I).value)
        require(record["same_provider"], "wt-provider-changed")
        record["same_anchor"] = (compare(current, prior[1]) == 0 and compare(hit, prior[2]) == 0
                                 and compare(hit, prior[2], 1, 1) == 0 and prior[3] == rect)
        require(record["same_leaf"] and (record["same_anchor"] if not echo else
                record["exact_delta"] and record["delta_cells"] and record["same_row"]), "wt-moved")
    active(hwnd, *owner)
    require(query(uia, 3, leaf, query(uia, 8), out=I).value, "wt-focus")
    return leaf, current, hit, rect, pane


def wt_dialog(hwnd, who, mandatory):
    require(report["scene"] in ("wt-ready", "wt-echo") and wt_inspect())
    root = query(uia, 6, P(hwnd))
    require(query(root, 20, out=I).value == who)
    def many(owner, prop, literal=None):
        if literal is None:
            cond = query(uia, 23, I(prop), StatusArg(11, (c.c_ushort * 3)(), 65535, None))
        else:
            require(prop == 30005 and literal in ("Failed to load settings", "OK"))
            lib = c.windll.oleaut32
            lib.SysAllocString.restype = P
            raw = P(lib.SysAllocString(c.c_wchar_p(literal)))
            require(raw)
            try:
                cond = query(uia, 23, I(prop), StatusArg(8, (c.c_ushort * 3)(), raw, None))
            finally:
                lib.SysFreeString(raw)
        rows = query(owner, 6, I(4), cond)
        n = query(rows, 3, out=I).value
        return n, query(rows, 4, I(0)) if n == 1 else None
    n, dialog = many(root, 30174)
    m, modal = many(root, 30077)
    snapshot = dict(dialogs=n, modal=m)
    report.setdefault("startup", []).append(snapshot)
    if not mandatory:
        require(n == m == 0, "wt-modal-remains")
        return
    require(n == m == 1 and query(uia, 3, dialog, modal, out=I).value, "wt-dialog")
    require(query(dialog, 20, out=I).value == who and not query(dialog, 38, out=I).value)
    title_count, title = many(dialog, 30005, "Failed to load settings")
    ok_count, button = many(dialog, 30005, "OK")
    snapshot.update(title=title_count, ok=ok_count)
    require(title_count == ok_count == 1 and query(title, 20, out=I).value == who
            and query(title, 21, out=I).value == 50020 and not query(title, 38, out=I).value,
            "wt-not-startup")
    # A frame close control cannot satisfy all three of modal ancestry,
    # exact name OK and keyboard focus on the same snapshot.
    require(query(button, 20, out=I).value == who and query(button, 21, out=I).value == 50000
            and query(button, 26, out=I).value and query(button, 28, out=I).value
            and not query(button, 38, out=I).value and not query(button, 35, out=I).value
            and wt_button_id(button) == "CloseButton"
            and query(uia, 3, button, query(uia, 8), out=I).value, "wt-not-ok")
    require(query(button, 16, I(10000)) and
            not any(query(button, 16, I(pattern), optional=True)
                    for pattern in (10005, 10010, 10015)), "wt-not-invokable")
    snapshot["focused_ok"] = True
    return dialog, button


def wt_ready(hwnd, owner, target, shell):
    who, handle, focus = owner
    if report["scene"] == "wt-echo":
        require(sent == WT_INIT and set(report["actions"]) == WT_INIT and wt_inspect())
    else:
        require(not sent and not report["actions"] and report["scene"] == "wt-ready")
    require(report["shell_profile"] and report["sibling_consoles"] == 1 and report["wt_fresh_portable"])
    stage("wt-startup-dialog")
    live(shell, target)
    active(hwnd, *owner)
    before = wt_dialog(hwnd, who, True)
    tree = state(hwnd, who=who)
    active(hwnd, *owner)
    require("B2Fixture164" in tree["window_title"])
    title = [r for r in tree["elements"] if r.get("label") == "Failed to load settings"
             and not r.get("offscreen")]
    require(title and sum(r.get("label") == "OK" for r in tree["elements"]) == 1, "wt-caption")
    row = one(tree, ("Button",), ("OK",))
    require(not row.get("offscreen") and "invoke" in row.get("actions", [])
            and not {"toggle", "select"}.intersection(row["actions"]), "wt-invoke-only")
    after = wt_dialog(hwnd, who, True)
    require(all(query(uia, 3, a, b, out=I).value for a, b in zip(before, after)))
    tag = "wt-ok"
    wt_lock["startup"] = (who, hwnd)
    report["actions"][tag] = "pending"
    stage("wt-ok-dispatch")
    active(hwnd, *owner)
    live(shell, target)
    require(query(uia, 3, after[1], query(uia, 8), out=I).value)
    active(hwnd, *owner)
    result = call("run_steps", audit=tag, pid=who, window_id=hwnd, delivery_mode="background",
                  foreground_fallback=False, steps=[dict(tool="click", args=dict(
                      pid=who, window_id=hwnd, delivery_mode="background", element_token=row["element_token"]))])
    require(result.get("ok") is True and result.get("executed") == 1 and
            delivery(result, "click")["reported"] == "uia-invoke", "wt-delivery")
    report["actions"][tag] = "ack"
    stage("wt-ok-return")
    time.sleep(.45)
    live(shell, target)
    active(hwnd, *owner)
    wt_dialog(hwnd, who, False)
    active(hwnd, *owner)
    passed("wt-startup-dismissed")



def wt_read(hwnd, owner, target, shell):
    require(wt_inspect())
    report["single_launch"] = True
    if report["scene"] in ("wt-ready", "wt-echo"):
        wt_ready(hwnd, owner, target, shell)
    live(shell, target)
    original = wt_frame(hwnd, owner, "first", None)
    time.sleep(.4)
    wt_frame(hwnd, owner, "stable", original)
    live(shell, target)
    active(hwnd, *owner)
    require(wt_inspect())
    for name in ("first", "stable"):
        sample = report["frames"][name]
        require(sample["layers"]["dialogs"] == sample["layers"]["modal"] == 0 and
                not any(sample["layers"][key] for key in ("TeachingTip", "ContentDialog", "ControlNoticeDialog")) and
                sample["pane"]["focus"] and sample["pane"]["enabled"], "wt-not-focused")
        require(sample["single_pane"] and sample["readonly"] is False,
                "wt-qualification-unknown")
        if report["scene"] == "wt-ready":
            require(sample["exclusivity"], "wt-secondary-unknown")
            delta = sample["prompt_offsets"]
            require(sample["prompt_end"] and delta["end_vs_caret"] == delta["caret_vs_end"] ==
                    delta["caret_end_vs_end"] == 0 and delta["start_vs_caret"] == -1, "wt-prompt")
    if report["scene"] == "wt-echo":
        wt_lock["origin"] = hwnd, owner, target, shell, user.GetWindowThreadProcessId(P(hwnd), None)
        wt_submit(hwnd, owner, original)
    else:
        passed("wt-observer-only")



def peer_launch(work, level, account):
    stage("peer-profile")
    variant = report["scene"]
    require(variant == "wt-echo")
    if variant == "wt-echo":
        require(report["scene"] in ("wt-read", "wt-ready", "wt-echo") and report["wt_archive"] == WT_SHA)
        image = wt_files(work)
        interpreter = Path(os.environ["SystemRoot"]) / "System32/cmd.exe"
        # Explicit Terminal launch options, never cmd /C, /K or a payload.
        # wt_files has verified the path and an initially empty portable root.
        require(interpreter.is_file() and interpreter.resolve() == interpreter
                and ";" not in str(interpreter))
        title = "B2Fixture164"
        args = ["-w", "new", "new-tab", "--title", title, "--suppressApplicationTitle",
                "--inheritEnvironment", str(interpreter), "/D", "/Q"]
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
    wt_shell = None
    try:
        pin(handle, start)
        own_image(handle, image)
        require(identity(handle) == (level, account) and level == 8192)
        def find():
            live(handle, who)
            result = call("list_windows", pid=who, on_screen_only=True)
            return wt_window(result if isinstance(result,list) else result["windows"],who,handle)
        stage("peer-window")
        time.sleep(3.25)
        hwnd = wait_for(find,16)
        if variant=="wt-echo":
            stage("wt-window")
            report["wt_foreground"] = user.GetForegroundWindow() == hwnd
            report["wt_win32"] = class_name(hwnd) == "CASCADIA_HOSTING_WINDOW_CLASS"
            require(report["wt_win32"] and pid_of(hwnd, who) == who)
            tid = user.GetWindowThreadProcessId(P(hwnd), None)
            inspect = c.WinDLL("user32", use_last_error=True).GetGUIThreadInfo
            info = Gui()
            info.size = c.sizeof(info)
            c.set_last_error(0)
            report["wt_gui"] = bool(tid and inspect(tid, c.byref(info)))
            if not report["wt_gui"]:
                report["wt_error"] = c.get_last_error()
            require(report["wt_gui"], "wt-gui")
            stage("wt-child")
            wt_target, wt_shell = wt_child(who, level, account, start)
            require(find() == hwnd)
            live(wt_shell, wt_target)
            stage("wt-activation")
        eligible_window(hwnd, who, handle)
        report["origin_setup_activation"] = user.GetForegroundWindow() != hwnd
        if report["origin_setup_activation"]:
            check_activation(call("bring_to_front", pid=who, window_id=hwnd), hwnd, field="wt_setup_reply")
        time.sleep(.55)
        focus = eligible_window(hwnd, who, handle).focus
        require(focus and user.GetAncestor(P(focus), 2) == hwnd)
        active(hwnd, who, handle, focus)
        state(hwnd, who=who)
        time.sleep(.8)
        active(hwnd, who, handle, focus)
        start_metadata()
        try:
            wt_read(hwnd, (who,handle,focus), wt_target, wt_shell)
        finally:
            release_metadata()
    finally:
        if wt_shell:
            kernel.CloseHandle(P(wt_shell))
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
    # Only the origin launcher, not Texzi, receives this literal.
    env["PROMPT"] = "B2Fixture164$G"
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
    require(scene=="wt-echo" and report["dismissed"] and sent==WT_STEPS)
    require(report["natural_focus"] and report["direct_ready"] and report["first_letter_verified"]
            and not report["assisted"] and "prompt-exact-no-execution" in report["checks"])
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
                   user.GetAncestor, user.GetParent, user.GetDlgItem, kernel.OpenProcess,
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
