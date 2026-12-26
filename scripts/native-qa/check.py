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
SCENES = ("png-gesture",)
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
        require(args["foreground_fallback"] is False and step["tool"]==TOOLS[ORDER.index(audit)] and
                all(k["pid"]==pid and k["window_id"]==main and
                    k["delivery_mode"]==("background" if step["tool"]=="click" else "foreground")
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

P = c.c_void_p
HINT = "滚轮缩放，拖动平移，双击适应窗口。"
ASSET = "pin (A).png"
ORDER = ("open", "wheel", "drag", "fit", "full", "escape")
TOOLS = ("click", "scroll", "drag", "click", "click", "press_key")
DX, DY = -54, -32
prefs = ROOT / "LOCALAPPDATA/texzi/settings.json"
guard = FIX / "route.md"
seen = set()
inputs = {'pin (A).png': ('6e6d01ce0c012029ebf3a83ca49e983304b90ac88142b4301c91254edef334f4', 'iVBORw0KGgoAAAANSUhEUgAAAoAAAAFACAYAAAAszc0KAAAAAXNSR0IArs4c6QAAAARnQU1BAACxjwv8YQUAAAAJcEhZcwAADsMAAA7DAcdvqGQAAAVuSURBVHhe7dYxihxQDAXBOfrefBw4a/CPhCzjKuhMgcL3+Xx+vrcDAGBYB9e1AAAY1sF1LQAAhnVwXQsAgGEdXNcCAGBYB9e1AAAY1sF1LQAAhnVwXQsAgGEdXNcCAGBYB9e1AAAY1sF1LQAAhnVwXQsAgGEdXNcCAGBYB9e1AAAY1sF1LQAAhnVwXQsAgGEdXNcCAGBYB9e1AAAY1sF1LQAAhnVwXQsAgGEdXNcCAGBYB9e1AAAY1sF1LQAAhnVwXQsAgGEdXNcCAGBYB9e1AAAY1sF1LQAAhnVwXQsAgGEdXNcCAGBYB9e1AAAY1sF1LQAAhnVwXQsAgGEdXNcCAGBYB9e1AAAY1sF1LQAAhnVwXQsAgGEdXNcCAGBYB9e1AAAY1sF1LQAAhnVwXQsAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADgf/D9fL5/o/4BAMCSDrOt+gcAAEs6zLbqHwAALOkw26p/AACwpMNsq/4BAMCSDrOt+gcAAEs6zLbqHwAALOkw26p/AACwpMNsq/4BAMCSDrOt+gcAAEs6zLbqHwAALOkwe/X7/M/1/lX/AABgSYfZqw6+1vtX/QMAgCUdZq86+FrvX/UPAACWdJi96uBrvX/VPwAAWNJh9qqDr/X+Vf8AAGBJh9mrDr7W+1f9AwCAJR1mrzr4Wu9f9Q8AAJZ0mL3q4Gu9f9U/AABY0mG2Vf8AAGBJh9lW/QMAgCUdZlv1DwAAlnSYbdU/AABY0mG2Vf8AAGBJh9lW/QMAgCUdZlv1DwAAlnSYbdU/AABY0mG2Vf8AAGBJh9lW/QMAgCUdZlv1DwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADgn/Hz8z0dAADDOriuBQDAsA6uawEAMKyD61oAAAzr4LoWAADDOriuBQDAsA6uawEAMKyD61oAAAzr4LoWAADDOriuBQDAsA6uawEAMKyD61oAAAzr4LoWAADDOriuBQDAsA6uawEAMKyD61oAAAzr4LoWAADDOriuBQDAsA6uawEAMKyD61oAAAzr4LoWAADDOriuBQDAsA6uawEAMKyD61oAAAzr4LoWAADDOriuBQDAsA6uawEAMKyD61oAAAzr4LoWAADDOriuBQDAsA6uawEAMKyD61oAAAzr4LoWAADDOriuBQDAsA6uawEAMKyD61oAAAzr4LoWAADDOriuBQDAsA6uawEAMKyD61i/ANqell1WzhyYAAAAAElFTkSuQmCC'), 'route.md': ('8a7e406ce47913763b4cba61478c99966f8157d40e439a343e5dc83fdee8d522', '5bem8J+nreWPs+S5mQ0KDQpfX0tlZXBfXyAmYW1wOw0KDQojIyBGIOa1geeoiyBGbG93DQoNCn5+fm1lcm1haWQNCmZsb3djaGFydCBMUg0KIEFb6LW354K5IFN0YXJ0XSAtLT4gQlvkuK3mlofplb/moIfnrb7nu4/ov4flsbHosLfliLDmtbfovrkgRmluaXNoXQ0Kfn5+DQoNCiMjIFMg5pe25bqPIFNlcXVlbmNlDQoNCn5+fm1lcm1haWQNCnNlcXVlbmNlRGlhZ3JhbQ0KIOeUqOaIty0+PuacjeWKoTog6K+35rGCIFF1ZXJ5DQog5pyN5YqhLS0+PueUqOaItzog5pS25YiwIFJlcGx5DQp+fn4NCg0KIyMgTSDlr7zlm74gTWluZCBtYXANCg0Kfn5+bWVybWFpZA0KbWluZG1hcA0KICDoiKrnur8gUm91dGUNCiAgICDljJcgTm9ydGgNCiAgICDljZcgU291dGgNCn5+fg0KDQojIyBVIOacquaUr+aMgSBVbnN1cHBvcnRlZA0KDQp+fn5tZXJtYWlkDQpwaWUNCiAgIkEiIDogMQ0Kfn5+DQoNCiMjIEUg56m65Zu+IEVtcHR5DQoNCn5+fm1lcm1haWQNCg0Kfn5+DQoNCiMjIEkg5pys5Zyw5Zu+IEltYWdlDQoNCiFb5a6a5L2NIFBpbl0ocGluJTIwJTI4QSUyOS5wbmcpDQoNCuacq+WwviBFbmQ='), 'site (B).svg': ('0b834f07d4e8f8479edf46a565fca6ac1fb952fe4f18450c80dccb70845ad0c0', 'PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSI2NDAiIGhlaWdodD0iMzIwIiB2aWV3Qm94PSIwIDAgNjQwIDMyMCI+PHJlY3Qgd2lkdGg9IjY0MCIgaGVpZ2h0PSIzMjAiIGZpbGw9IiNmZmYiLz48dGV4dCB4PSIyNCIgeT0iNjAiIGZvbnQtc2l6ZT0iMjQiIGZpbGw9IiMxNDI2M2IiPuS4reaWh+WbvueUsiAxMjM8L3RleHQ+PHJlY3QgeD0iNDY1IiB5PSIyMjUiIHdpZHRoPSIzMCIgaGVpZ2h0PSIzMCIgZmlsbD0iI2YwNDQ0NCIvPjxjaXJjbGUgY3g9IjQ4MCIgY3k9IjI0MCIgcj0iNCIgZmlsbD0iIzExMSIvPjwvc3ZnPg==')}


def fixture():
    for name, (digest, encoded) in inputs.items():
        data = base64.b64decode(encoded, validate=True)
        require(sha(data) == digest and Path(name).name == name)
        with (FIX / name).open("xb") as f:
            f.write(data)
    recovery = prefs.parent / "recovery"
    recovery.mkdir(parents=True)
    prefs.write_text(json.dumps(dict(version=1, folders={}, appShortcuts={}, user={
        "updates.checkOnStartup": False, "blitz.globalShortcut": "",
        "appearance.theme": "light", "appearance.uiLanguage": "zh-CN",
        "files.autoSave": "off", "workbench.layout": "modern"})), encoding="ascii")
    require(str(guard).isascii())
    tab = dict(id=1, path=list(map(ord, str(guard))), draft=None, blank=None,
               view=dict(rich=True, selection=[[[0, 0]], 0]))
    data = dict(version=1, folder=list(map(ord, str(FIX))), active=1, tabs=[tab],
                sidebar=True, sidebar_width=240, split=None)
    (recovery / "900000001.json").write_text(json.dumps(data), encoding="ascii")
    unchanged()


def unchanged():
    require(set(x.name for x in FIX.iterdir()) == set(inputs), "fixture-set")
    for name, (expected, _) in inputs.items():
        f = FIX / name
        require(f.resolve(strict=True) == f and not f.lstat().st_file_attributes & 1024
                and sha(f.read_bytes()) == expected, "fixture-changed")


def geometry(tree, row):
    box, screen = row["screenshot_frame"], row["frame"]
    x, y, w, h = (box[k] for k in "xywh")
    require(all(type(v) is int for v in (x,y,w,h)) and min(w,h)>0)
    require(row["element_token"].startswith(tree["snapshot_id"]+":") and row.get("enabled")
            and not row.get("offscreen") and not row.get("is_password") and "invoke" in row["actions"],
            "not-actionable")
    require((w,h)==(screen["w"],screen["h"]), "frame-size")
    # Fullscreen canvas includes the 1 px native frame on each side. Use only
    # the in-bounds intersection for optical checks. No pointer action in full.
    sw,sh=tree["screenshot_width"],tree["screenshot_height"]
    if row.get("label")==HINT and "退出全屏" in strings(tree):
        require(-2<=x<=1 and -2<=y<=1 and sw-2<=x+w<=sw+2 and y+h<=sh, "overlay-bounds")
        return (max(0,x),max(0,y),min(sw,x+w)-max(0,x),y+h-max(0,y))
    require(0<=x<x+w<=sw and 0<=y<y+h<=sh, "clipped")
    return (x,y,w,h)


def origin(tree):
    require(tree["window_title"] == "route.md — workspace — texzi", "not-route")
    require(one(tree, {"Button"}, {"route.md（已保存）"}).get("selected") is True)
    row = one(tree, {"Button"}, {ASSET})
    require(row["actions"] == ["invoke"] and row.get("selected") is not True)
    x,y,w,h=geometry(tree,row)
    require(x+w <= tree["screenshot_width"]//2 and y>50, "not-sidebar")
    return row


def canvas(tree, full):
    require(tree["window_title"] == "workspace — texzi", "not-preview")
    # A full-screen overlay can keep the older underlying canvas in the UIA tree.
    w,h = tree["screenshot_width"], tree["screenshot_height"]
    rows = [r for r in tree["elements"] if r.get("label")==HINT and r["role"]=="Button"]
    if full:
        one(tree, {"Button"}, {"退出全屏"})
        rows = [r for r in rows if r.get("screenshot_frame",{}).get("w",0) >= w-3
                and r["screenshot_frame"]["h"] >= h-90]
    else:
        tabs=[r for r in tree["elements"] if r.get("label")==ASSET and r["role"]=="Button"
              and r.get("selected") is True and "select" in r.get("actions",[])]
        require(len(tabs)==1 and "退出全屏" not in strings(tree), "active-preview")
        one(tree, {"Button"}, {"route.md（已保存）"})
        one(tree, {"Button"}, {"适应窗口"})
        one(tree, {"Button"}, {"全屏"})
    require(len(rows)==1, "canvas-count")
    x,y,cw,ch = geometry(tree,rows[0])
    require(cw>=420 and ch>=230, "canvas-small")
    return rows[0]


def rgb_rows(data, width, height):
    # Decode the private in-memory WGC PNG stream. No screen capture or saved pixels.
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


def marker(image, w, h, box, corners=False):
    x,y,cw,ch = box
    reds=[]
    rows=[]
    for n,(b,row) in enumerate(rgb_rows(image,w,h)):
        if n>=y+ch: break
        if n<y:continue
        row=row[x*b:(x+cw)*b]
        rows.append(row)
        for m in re.finditer(rb'[\xec-\xff][\x00-\x12][\x00-\x12]',row):
            i=m.start()
            if i%b==0 and (b==3 or row[i+3]>=245):
                reds.append((i//b,n-y))
        require(len(reds)<180000,"red-overflow")
    require(len(reds)>120,"red-absent")
    xs,ys=zip(*reds)
    l,t,r,d=min(xs),min(ys),max(xs)+1,max(ys)+1
    rw,rh=r-l,d-t
    require(15<=rw<=350 and abs(rw-rh)<=2 and min(l,t,cw-r,ch-d)>=5 and
            .78<=len(reds)/(rw*rh)<=.983,"red-shape")
    dark=[(xx,yy) for yy in range(t,d) for xx in range(l,r)
          if max(rows[yy][xx*b:xx*b+3])<24 and (b==3 or rows[yy][xx*b+3]>=245)]
    require(.018<=len(dark)/(rw*rh)<=.122,"core-area")
    xx,yy=zip(*dark)
    require(abs(min(xx)+max(xx)+1-l-r)<=3 and abs(min(yy)+max(yy)+1-t-d)<=3
            and max(xx)-min(xx)<rw*.4 and max(yy)-min(yy)<rh*.4, "off-center")
    cx,cy=(l+r)//2,(t+d)//2
    require(max(rows[cy][cx*b:cx*b+3])<24,"core")
    if corners:
        ratio=min(cw/640,ch/320)
        for sign,rgb in ((-1,(0,0,128)),(1,(0,128,128))):
            px,py=round(cw/2+sign*300*ratio),round(ch/2+sign*140*ratio)
            require(all(abs(actual-expected)<=8 for actual,expected in zip(
                    rows[py][px*b:px*b+3],rgb)), "corner")
    return [cw,ch,cx,cy,rw,rh]


def fitted(row):
    cw,ch,x,y,w,h=row
    scale=min(cw/640,ch/320)
    return (abs(x-(cw/2+160*scale))<=2 and abs(y-(ch/2+80*scale))<=2
            and max(abs(w-30*scale),abs(h-30*scale))<=2.5)


def compare(tag, now, samples):
    base=samples["open"]
    if tag=="open":return fitted(now)
    if tag=="full":return fitted(now) and now[0]>base[0]+100 and now[1]>base[1]+60
    if now[:2]!=base[:2]:return False
    if tag in ("fit","escape"):
        return fitted(now) and max(abs(x-y) for x,y in zip(base,now))<=2
    if tag=="wheel":
        return (all(abs(now[i]-base[i])<=3 for i in (2,3))
                and all(1.045*base[i]<=now[i]<=3*base[i] for i in (4,5)))
    if tag=="drag":
        before=samples["wheel"]
        return (abs(now[2]-before[2]-DX)<=4 and abs(now[3]-before[3]-DY)<=4
                and all(abs(now[i]-before[i])<=2 for i in (4,5)))
    return False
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


def hit(box,row,point):
    ox,oy,w,h=box
    x,y=point
    sf,uf=row["screenshot_frame"],row["frame"]
    require(abs(uf["x"]-sf["x"]-ox)<=1 and abs(uf["y"]-sf["y"]-oy)<=1,"origin-mismatch")
    require(0<x<w and 0<y<h and sf["x"]+4<x<sf["x"]+sf["w"]-4 and sf["y"]+4<y<sf["y"]+sf["h"]-4,
            "outside-surface")
    point=wt.POINT(ox+x,oy+y)
    found=user.WindowFromPoint(point)
    require(found and user.GetAncestor(P(found),2)==main and pid_of(found)==pid,"occluded")


def outer():
    r=wt.RECT()
    require(user.GetWindowRect(P(main),c.byref(r)),"window-rect")
    return (r.left,r.top,r.right-r.left,r.bottom-r.top)


def projection(tree, data, tag, before, after, win0, win1, screen):
    # This classifier has no access to input, and returns no window identifiers.
    # No caller uses a clipped frame for pointer input.
    dims=(tree["screenshot_width"],tree["screenshot_height"])
    png=struct.unpack(">II",data[16:24])
    require(data[:8]==b"\x89PNG\r\n\x1a\n" and data[12:16]==b"IHDR" and png==dims,"png-shape")
    bounds=tuple(tree["window_bounds"][k] for k in ("x","y","width","height"))
    require(all(type(n) is int and 0<n<=8192 for v in (before,after,win0,win1,bounds) for n in v[2:]))
    require(all(type(n) is int and 0<n<=4096 for n in dims))
    obs=dict(client0=list(before[2:]),client1=list(after[2:]),window=list(win1[2:]),bounds=list(bounds[2:]),
             png=list(png),client_stable=before==after,window_stable=win0==win1,
             win_matches=win1==bounds,png_native=dims==after[2:],exit="退出全屏" in strings(tree))
    def result(code):
        obs["kind"]=code
        return obs
    if before!=after or win0!=win1:return result("changing")
    if tag=="escape":
        if obs["exit"] or after!=base_client or win1!=base_outer or bounds!=base_bounds:
            return result("returning")
        return result("restored" if dims==after[2:] else "old-frame")
    require(tag=="full")
    if not obs["exit"] or win1!=screen or bounds!=screen:return result("entering")
    if not all(abs(i-j)<=2 for i,j in zip(after,screen)):return result("client-size")
    if dims==after[2:]:
        inset=0
    elif after==screen and dims==(screen[2]-2,screen[3]-2):
        inset=1
    else:
        return result("frame-size")
    off=(after[0]+inset,after[1]+inset)
    if off[0]!=off[1] or off[0] not in (0,1) or tuple(d+2*off[0] for d in dims)!=screen[2:]:
        return result("asymmetric")
    rows=[r for r in tree["elements"] if r.get("label")==HINT and r["role"]=="Button"
          and r.get("screenshot_frame",{}).get("w",0)>=dims[0]-3
          and r["screenshot_frame"]["h"]>=dims[1]-90]
    if not rows:return result("layout")
    require(len(rows)==1,"canvas-count")
    leave=one(tree,{"Button"},{"退出全屏"})
    def anchor(row):
        a,b=row["frame"],row["screenshot_frame"]
        return ((a["x"]-b["x"],a["y"]-b["y"])==off and (a["w"],a["h"])==(b["w"],b["h"]))
    obs["canvas_origin"]=anchor(rows[0])
    obs["exit_origin"]=anchor(leave)
    cbox=rows[0]["frame"]
    if not (obs["canvas_origin"] and obs["exit_origin"] and
            (cbox["x"],cbox["y"],cbox["w"])==(0,0,screen[2])):
        return result("origin")
    geometry(tree,leave)
    return result("inset-1" if inset else "native")


def snap(armed,transition=None):
    if armed: focus()
    require(app_windows()=={main}, "window-count")
    if transition:win0=outer()
    frame=client()
    images=[]
    tree=call("get_window_state", shot=images, pid=pid, window_id=main, tree_format="elements",
              include_screenshot=True, max_image_dimension=0, max_elements=1000, timeout_ms=5000)
    if armed:focus()
    require(tree["pid"]==pid and int(tree["window_id"])==main and not tree.get("truncated")
            and tree.get("elements_complete") is True and tree["coordinate_frame"]=="window" and
            type(tree["ui_tree_revision"]) is int and tree["snapshot_id"] not in seen,"snapshot")
    seen.add(tree["snapshot_id"])
    after=client()
    data=base64.b64decode(images[0],validate=True)
    if transition:
        require(armed and transition in ("full","escape") and user.GetSystemMetrics(80)==1)
        screen=(0,0,user.GetSystemMetrics(0),user.GetSystemMetrics(1))
        obs=projection(tree,data,transition,frame,after,win0,outer(),screen)
        log=report.setdefault("transition",{}).setdefault(transition,[])
        log.append(obs)
        stage(transition+"-geometry")
        focus()
        if obs["kind"] not in ("native","inset-1","restored"):return None
    else:
        require(frame==after and (tree["screenshot_width"],tree["screenshot_height"])==frame[2:],
                "client-changed")
    return tree,data,frame


def sample(tag):
    # Discard only transitional geometry. Never retry an action or a failed focus/identity guard.
    deadline=time.monotonic()+16
    previous=None
    transition=tag if tag in ("full","escape") else None
    while time.monotonic()<deadline:
        time.sleep(.16)
        got=snap(True,transition)
        if got is None:
            previous=None
            continue
        tree,data,frame=got
        full=tag=="full"
        if ("退出全屏" in strings(tree))!=full or not any(
                x.get("label")==ASSET and x.get("selected") for x in tree["elements"]) and not full:
            previous=None
            continue
        row=canvas(tree,full)
        box=geometry(tree,row)
        if not full:
            require(frame==base_client, "not-original-size")
        dims=tree["screenshot_width"],tree["screenshot_height"]
        point=marker(data,*dims,box,tag in ("open","fit","full","escape"))
        report["samples"][tag]=point
        stage(tag+"-read")
        focus()
        current=(frame,box,point,dims)
        if transition:
            obs=report["transition"][tag][-1]
            obs["marker"]=point
            current+=(obs,geometry(tree,one(tree,{"Button"},{"退出全屏" if full else "全屏"})))
            if client()!=frame or outer()!=(screen_box() if full else base_outer):
                obs["kind"]="post-move"
                previous=None
                continue
        if compare(tag,point,report["samples"]) and previous==current and time.monotonic()<deadline:
            passed(tag+"-verified")
            return tree,frame
        previous=current
    raise TimeoutError()


def screen_box():
    return (0,0,user.GetSystemMetrics(0),user.GetSystemMetrics(1))


def plan(tag,tree,frame):
    if tag=="open":
        row=origin(tree)
    elif tag in ("fit","full"):
        row=one(tree, {"Button"}, {"适应窗口" if tag=="fit" else "全屏"})
    else:
        row=canvas(tree, tag=="escape")
    x,y,w,h=geometry(tree,row)
    points=[(x+w//2,y+h//2)]
    if tag in ("open","fit","full"):
        args=dict(element_token=row["element_token"])
    elif tag=="escape":
        require("退出全屏" in strings(tree))
        args=dict(key="escape")
    else:
        before=report["samples"]["open" if tag=="wheel" else "wheel"]
        require(before[:2]==[w,h])
        cx,cy=x+before[2],y+before[3]
        if tag=="wheel":
            points=[(cx,cy)]
            args=dict(x=cx,y=cy,amount=2,direction="up",by="line")
        else:
            require(tag=="drag")
            points=[(cx+round(DX*i/54),cy+round(DY*i/54)) for i in range(55)]
            args=dict(from_x=cx,from_y=cy,to_x=cx+DX,to_y=cy+DY)
    return row,points,args


def step(tag,tree,frame):
    n=len(report["actions"])
    require(n<len(ORDER) and tag==ORDER[n] and list(report["actions"])==list(ORDER[:n]))
    require(not n or report["checks"][-1]==ORDER[n-1]+"-verified")
    row,points,args=plan(tag,tree,frame)
    tool=TOOLS[n]
    mode="background" if tool=="click" else "foreground"
    require(set(args)<=schema[tool].keys() and mode in schema[tool]["delivery_mode"]["enum"])
    if "ui_tree_revision" in schema[tool]:
        args["ui_tree_revision"]=tree["ui_tree_revision"]
    args.update(pid=pid,window_id=main,delivery_mode=mode)
    unchanged()
    focus()
    require(client()==frame)
    for point in points:hit(frame,row,point)
    if tag=="escape":
        end=report["transition"]["full"]
        require(len(end)>=2 and end[-2]==end[-1] and end[-1]["kind"] in ("native","inset-1") and
                end[-1].get("marker")==report["samples"]["full"] and outer()==screen_box()
                and user.GetSystemMetrics(80)==1, "unverified-full")
    report["actions"][tag]="pending"
    stage(tag+"-dispatch")
    focus()
    require(client()==frame)
    result=call("run_steps",audit=tag,pid=pid,window_id=main,delivery_mode=mode,
                foreground_fallback=False,steps=[dict(tool=tool,args=args)])
    focus()
    rec=report["step"]
    require(rec["reply"]=="structured" and rec["executed"]==1 and rec["ok"] and rec["failed"]=="none")
    action,=result["steps"]
    require(action["ok"] is True and action["tool"]==tool and action["index"]==0 and result["total"]==1)
    if tool=="click": require(report["delivery"][tag]["reported"]=="uia-invoke","not-invoke")
    report["actions"][tag]="ack"
    stage(tag+"-ack")
    return sample(tag)


def exercise(launch_returned):
    global owner_thread,base_client,base_outer,base_bounds
    stage("restore")
    owner_thread=user.GetWindowThreadProcessId(P(main),None)
    require(owner_thread and pid_of(main)==pid)
    user.WindowFromPoint.argtypes=[wt.POINT]
    user.WindowFromPoint.restype=P
    time.sleep(max(0,3.2-(time.monotonic()-launch_returned)))
    previous=None
    for i in range(18):
        tree,_,frame=snap(False)
        eligible_window(main,pid,process)
        row=origin(tree)
        current=(frame,geometry(tree,row))
        if current==previous:break
        previous=current
        time.sleep(.2)
    else:raise TimeoutError()
    unchanged()
    passed("restored")
    stage("initial-foreground")
    if user.GetForegroundWindow()!=main:
        require({"pid","window_id"}<=schema["bring_to_front"].keys())
        report["assisted"]=True
        stage("main-focus-request")
        check_activation(call("bring_to_front",pid=pid,window_id=main),main)
    focus()
    time.sleep(.24)
    tree,_,base_client=snap(True)
    require((base_client,geometry(tree,origin(tree)))==previous,"resized")
    base_outer=outer()
    base_bounds=tuple(tree["window_bounds"][k] for k in ("x","y","width","height"))
    passed("owned-focus")
    frame=base_client
    report["samples"]={}
    for tag in ORDER:
        tree,frame=step(tag,tree,frame)
    time.sleep(.25)
    focus()
    unchanged()
    require(app_windows()=={main})
    focus()
    passed("unchanged")
def observe():
    global driver, main, pid, report, schema, process, FIX, guard, prefs
    report = json.loads(REPORT.read_text(encoding="ascii"))
    require(report["stage"] == "driver-sealed")
    scene = os.environ["SCENE"]
    require(scene == report["scene"])
    require(scene in SCENES and report["head"] == HEAD)
    report.update(assisted=False)
    report["observer"] = "warm-tree"
    report["mode"] = "png-gesture"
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
    work = parent / ("texzi-217-" + os.urandom(16).hex())
    work.mkdir(exist_ok=False)
    require(work.resolve(strict=True) == work and not (work.lstat().st_file_attributes & 0x400))
    FIX = work / "workspace"
    guard = FIX / "route.md"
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
                 "run_steps","click","scroll","drag","press_key","end_session"}<=schema.keys())
        batch=schema["run_steps"]
        require({"pid","window_id","foreground_fallback","delivery_mode"}<=batch.keys())
        require(set(TOOLS)<=set(batch["steps"]["items"]["properties"]["tool"]["enum"]))
        for tool,fields in (("click",{"element_token"}),("scroll",{"x","y","direction","amount","by"}),
                            ("drag",{"from_x","from_y","to_x","to_y"}),("press_key",{"key"})):
            require(fields|{"pid","window_id","delivery_mode"}<=schema[tool].keys(),"unsupported-"+tool)
            require(("background" if tool=="click" else "foreground") in schema[tool]["delivery_mode"]["enum"])
        require("foreground" in batch["delivery_mode"]["enum"] and "background" in batch["delivery_mode"]["enum"])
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
            main = window(("route.md — workspace — texzi",), initial=launched.get("windows") or ())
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
