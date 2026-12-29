"""One hosted disposable Windows VM. No tokens, raw UI, path or exception output."""
import base64
import ctypes as c
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
from threading import Timer
import time
import urllib.parse
import urllib.request
import zipfile

HERE = Path(__file__).resolve().parent
PINS = json.loads((HERE / "releases.json").read_text(encoding="ascii"))
A, B = "0.7.4", "0.7.5"
PUBLIC = "0c8jmtORi2G+rZPyOGuaeRQGD9TvV6MC9sUrB4v7Yxg="
REPO = "AiurArtanis/texzi"
REF = "refs/heads/codex/v075-upgrade-qa"
WEB = "https://github.com/" + REPO + "/releases/"
API = "https://api.github.com/repos/" + REPO + "/"
CUA = ("https://github.com/trycua/cua/releases/download/cua-driver-rs-v0.73.7/"
       "cua-driver-rs-0.73.7-windows-x86_64.zip")
ZIP = "d8a984cfad3207abab60fdf80e14b9aeefb81f7676d6f71941611efa264abf7c"
EXE = "343d6e7667e2851e3c914c43bbdc9589220c9369e686665595c49f868e185042"
APP = "texzi-app.exe"
INVENTORY = "texzi-install.sha256"
SETUP = "texzi-v0.7.4-win-x64-setup.exe"
OWNER = r"Software\Texzi\Installer"
UNINSTALL = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Texzi.Windows.x64_is1"
VERBS = (r"Software\Classes\Directory\shell\Texzi",
         r"Software\Classes\Directory\Background\shell\Texzi")
FIXTURE = "QA20AdjacentMarker"
PREFS = {"blitz.globalShortcut": "", "updates.checkOnStartup": True,
         "appearance.theme": "light", "appearance.uiLanguage": "zh-CN",
         "session.restoreOnStartup": True, "markdown.defaultView": "source", "files.autoSave": "off", "workbench.layout": "modern"}
report = {"passed": False, "stages_ms": {}, "actions": {}, "checks": []}
P = c.c_void_p


class Stop(Exception):
    pass


def require(ok, reason="condition"):
    if not ok:
        raise Stop(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def guard(env, checkout):
    require(env.get("GITHUB_REPOSITORY_ID") == "1459030387" and env.get("GITHUB_REF_TYPE") == "branch", "repo")
    require(set(PINS) == {A, B} and PINS[A]["release"] == 499234250
            and PINS[A]["commit"] == "4fcc0acc988d6c9334107ee0d6e5e9bc6873d9f4", "base-release")
    require(isinstance(PINS[B], dict) and PINS[B]["tag"] == "v" + B
            and PINS[B]["release"] > PINS[A]["release"] and PINS[B]["run"] > PINS[A]["run"]
            and PINS[B]["pe"]["gui"] != PINS[A]["pe"]["gui"], "target-not-frozen")
    require(env.get("GITHUB_ACTIONS") == "true" and env["QA_ENVIRONMENT"] == "github-hosted")
    require(env.get("RUNNER_OS") == "Windows", "runner-os")
    require(env.get("RUNNER_ARCH") == "X64", "runner-arch")
    require(env.get("ImageOS") in ("win25", "win25-vs2026"), "runner-image")
    require(env.get("GITHUB_RUN_ATTEMPT") == "1", "runner-attempt")
    version = sys.getwindowsversion()
    require((version.major, version.minor, version.build) == (10, 0, 26100), "runner-build")
    require(version.product_type == 3, "runner-server")
    require(env["GITHUB_EVENT_NAME"] == "workflow_dispatch" and env["GITHUB_REPOSITORY"] == REPO)
    require(env["GITHUB_REF"] == REF and env["GITHUB_WORKFLOW_REF"] == REPO + "/.github/workflows/tx00.yml@" + REF)
    require(re.fullmatch("[0-9a-f]{40}", checkout) and re.fullmatch("[0-9]+", env["GITHUB_RUN_ID"]))
    require(env["GITHUB_SHA"] == env["QA_APPROVED"] == env["GITHUB_WORKFLOW_SHA"] == checkout)
    require(not any(env.get(k) for k in ("GH_TOKEN", "GITHUB_TOKEN", "ACTIONS_ID_TOKEN_REQUEST_TOKEN")))


def stage(name):
    report["stage"] = name
    report["stages_ms"].setdefault(name, (time.monotonic_ns() - start) // 1_000_000)
    receipt.write_text(json.dumps(report, indent=2), encoding="ascii")


def valid_url(url):
    p = urllib.parse.urlparse(url)
    return p.scheme == "https" and not p.username and not p.password and p.port in (443, None) and p.hostname in {
        "api.github.com", "github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com"}


class Redirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        require(valid_url(newurl), "redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def read(url, ceiling):
    require(valid_url(url))
    req = urllib.request.Request(url, headers={"User-Agent": "texzi-qa-adjacent-20"})
    with urllib.request.build_opener(Redirect).open(req, timeout=60) as reply:
        require(reply.status == 200 and valid_url(reply.geturl()))
        content = reply.read(ceiling + 1)
        require(len(content) <= ceiling and int(reply.headers.get("Content-Length", len(content))) == len(content))
        return content


def api(path):
    return json.loads(read(API + path, 1 << 20))


def first_dispatch(data, sha_id, run_id):
    # Distinct manual invocations can both report attempt 1. Serialize QA jobs
    # and also require this to be the sole public dispatch on this exact SHA.
    require(data["total_count"] == len(data["workflow_runs"]) == 1, "not-single-dispatch")
    row, = data["workflow_runs"]
    require(row["id"] == run_id and row["run_attempt"] == 1 and row["head_sha"] == sha_id)
    require(row["event"] == "workflow_dispatch" and row["head_branch"] == "codex/v075-upgrade-qa")
    require(row["repository"]["full_name"] == REPO and row["head_repository"]["full_name"] == REPO)
    require(row["path"] == ".github/workflows/tx00.yml" and row["status"] == "in_progress")


def release(v, data):
    pin = PINS[v]
    require(data["id"] == pin["release"] and data["tag_name"] == "v" + v and data["published_at"])
    require(data["target_commitish"] == pin["commit"] and data["html_url"] == WEB + "tag/v" + v)
    require(data["prerelease"] is False and data["draft"] is False and len(data["assets"]) == 6)
    urls = {}
    for row in data["assets"]:
        name = row["name"]
        ident, size, digest = pin["assets"][name]
        url = WEB + "download/v" + v + "/" + name
        require(row["browser_download_url"] == url and row["state"] == "uploaded")
        require((row["id"], row["size"], row["digest"]) == (ident, size, "sha256:" + digest))
        urls[name] = url
    require(len(urls) == len(pin["assets"]) == 6)
    return urls


def provenance(v, ref, tag, commit):
    pin = PINS[v]
    require(ref["ref"] == "refs/tags/v" + v and ref["object"]["type"] == "tag")
    require(ref["object"]["sha"] == tag["sha"] == pin["tagObject"] and tag["tag"] == "v" + v)
    require(tag["object"]["type"] == "commit" and tag["object"]["sha"] == commit["sha"] == pin["commit"])
    require(commit["tree"]["sha"] == pin["tree"])


def payload(v, files):
    pin = PINS[v]
    require(files.keys() == pin["assets"].keys())
    for name, data in files.items():
        require([len(data), sha(data)] == pin["assets"][name][1:], "asset-digest")
    sums = "SHA256SUMS.txt"
    require(sorted(files[sums].decode("utf-8-sig").splitlines()) ==
            sorted(sha(b).upper() + "  " + n for n, b in files.items() if n != sums))
    name = "texzi-v" + v + "-win-x64.nsh.zip"
    target = {"size": len(files[name]), "sha256": sha(files[name]), "url": WEB + "download/v" + v + "/" + name}
    require(json.loads(files["latest.json"]) == {"id": "dev.texzi.windows", "version": v,
                                                  "platforms": {"windows-x86_64": target}})
    require(len(base64.b64decode(files["latest.json.sig"], validate=True)) == 64)
    require(sha(base64.b64decode(PUBLIC, validate=True)) ==
            "0b98888a4f7928b995eaa22fcb0fd3cd1687e4f7eb69c326f5f02b09db2a40c5")
    portable = "texzi-" + pin["commit"][:7] + "-win-x64.zip"
    with zipfile.ZipFile(io.BytesIO(files[name])) as z, zipfile.ZipFile(io.BytesIO(files[portable])) as p:
        require(len(p.namelist()) == len({n.lower() for n in p.namelist()}))
        hashes = {it.filename: sha(p.read(it)) for it in p.infolist() if not it.is_dir()}
        require(hashes[APP] == pin["pe"]["gui"] and hashes["texzi.exe"] == pin["pe"]["cli"])
        require(PUBLIC.encode() in p.read(APP))
        build = dict(row.split("=", 1) for row in p.read("build-identity.txt").decode("utf-8-sig").splitlines())
        require((build["version"], build["commit"], build["run"], build["attempt"], build["target"]) ==
                (v, pin["commit"], str(pin["run"]), "1", "x86_64-pc-windows-msvc"))
        index = "dev.texzi.windows\nx86_64-pc-windows-msvc\n" + v + "\n"
        for n in sorted(hashes):
            require(":" not in n and "\\" not in n and not {"", ".", ".."}.intersection(n.split("/")))
            require(sha(z.read("App/" + n)) == hashes[n])
            index += hashes[n] + "  " + n + "\n"
        require(z.read("App/" + INVENTORY) == index.encode())
        hashes[INVENTORY] = sha(index.encode())
        require(len(z.namelist()) == len(hashes) and set(z.namelist()) == {"App/" + n for n in hashes})
    return hashes


def verify_signature(files):
    # Only the pinned public key, Node's standard Ed25519 verification and public bytes.
    code = """
const c = require('node:crypto');
const [pub, bytes, sig] = process.argv.slice(1).map(x => Buffer.from(x, 'base64'));
const key = c.createPublicKey({key:Buffer.concat([Buffer.from('302a300506032b6570032100','hex'),pub]),
                              type:'spki',format:'der'});
const msg = Buffer.concat([Buffer.from('nsh-updater-manifest'),Buffer.from([0]),bytes]);
if(key.asymmetricKeyType !== 'ed25519' || !c.verify(null,msg,key,sig)) process.exit(1);
"""
    sp.run([node, "-e", code, PUBLIC, base64.b64encode(files["latest.json"]).decode(),
            files["latest.json.sig"].decode("ascii")], check=True, timeout=12,
           stdout=sp.DEVNULL, stderr=sp.DEVNULL, env=env, cwd=root)


def prepare():
    stage("single-dispatch")
    query = urllib.parse.urlencode(dict(event="workflow_dispatch", head_sha=report["head"],
                                        branch="codex/v075-upgrade-qa", per_page=2))
    first_dispatch(api("actions/workflows/tx00.yml/runs?" + query), report["head"], report["run"])
    stage("stable-channel")
    release(B, api("releases/latest"))
    expected = {}
    for v, pin in PINS.items():
        stage("public-" + v)
        provenance(v, api("git/ref/tags/v" + v), api("git/tags/" + pin["tagObject"]),
                   api("git/commits/" + pin["commit"]))
        urls = release(v, api("releases/tags/v" + v))
        files = {n: read(url, pin["assets"][n][1]) for n, url in urls.items()}
        expected[v] = payload(v, files)
        verify_signature(files)
        if v == A:
            with (root / SETUP).open("xb") as f:
                f.write(files[SETUP])
        del files
        report["checks"].append("signed-" + v)
    stage("cua-archive")
    data = read(CUA, 200 * 1024**2)
    require(sha(data) == ZIP)
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        names = set()
        for part in z.infolist():
            n = part.filename.replace("\\", "/").rstrip("/")
            require(not {"", ".", ".."}.intersection(n.split("/")) and ":" not in n)
            require(n.lower() not in names and (part.external_attr >> 16) & 0o170000 != 0o120000)
            names.add(n.lower())
        z.extractall(root / "driver")
    return expected

def plain(path):
    require(path.is_absolute() and path.resolve(strict=True) == path)
    for part in [path, *path.parents]:
        require(not (part.lstat().st_file_attributes & 0x400), "reparse")
    return path


def reg(key, name=None):
    import winreg
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key, 0, winreg.KEY_READ | winreg.KEY_WOW64_64KEY) as h:
            if name is None:
                return True
            value, kind = winreg.QueryValueEx(h, name)
            require(kind == winreg.REG_SZ)
            return value
    except FileNotFoundError:
        return None


def inventory(v):
    stage("app-inventory-" + v)
    require(Path(reg(OWNER, "AppRoot")) == app and reg(OWNER, "OwnDefault") == "1")
    require(reg(OWNER, "DefaultBlitzShortcut") == "Ctrl+Win+B" and reg(OWNER, "OwnVerbs") == "1")
    require(all(reg(x + r"\command", "") == '"' + str(gui) + '" "--workspace" "%V\\."' for x in VERBS))
    uninstall = reg(UNINSTALL, "UninstallString")
    require(uninstall and uninstall == '"' + str(app.parent / "unins000.exe") + '"')
    plain(app.parent / "unins000.exe")
    require(plain(app).is_dir())
    actual = {}
    for item in app.rglob("*"):
        plain(item)
        if item.is_file():
            require(item.stat().st_nlink == 1)
            actual[item.relative_to(app).as_posix()] = sha(item.read_bytes())
    require(actual == expected[v], "installed-bytes")
    report["checks"].append("exact-app-and-registration-" + v)


def session(pid):
    value = c.c_ulong()
    require(kernel.ProcessIdToSessionId(pid, c.byref(value)) and value.value > 0)
    return value.value


def identity(handle):
    token = P()
    adv = c.windll.advapi32
    require(adv.OpenProcessToken(P(handle), 8, c.byref(token)))
    try:
        def sid(kind):
            data = c.create_string_buffer(256)
            length = c.c_ulong()
            require(adv.GetTokenInformation(token, kind, data, len(data), c.byref(length)))
            ptr = P.from_buffer(data)
            require(ptr.value and adv.IsValidSid(ptr))
            return c.string_at(ptr, adv.GetLengthSid(ptr))
        label = sid(25)
        require(len(label) == 12 and label[:8] == bytes([1, 1, 0, 0, 0, 0, 0, 16]))
        return int.from_bytes(label[8:], "little"), sid(1)
    finally:
        kernel.CloseHandle(token)


def desktop(thread):
    def name(handle):
        value, size = c.create_unicode_buffer(256), c.c_ulong()
        require(handle and user.GetUserObjectInformationW(P(handle), 2, value, c.sizeof(value), c.byref(size)))
        return value.value.casefold()
    h = user.OpenInputDesktop(0, False, 1)
    require(h)
    try:
        require(name(user.GetProcessWindowStation()) == "winsta0")
        require(name(h) == name(user.GetThreadDesktop(kernel.GetCurrentThreadId()))
                == name(user.GetThreadDesktop(thread)) == "default")
    finally:
        user.CloseDesktop(P(h))


def process_ids():
    # Filter by exact executable basename only. Never collect titles or command lines.
    query = "[Diagnostics.Process]::GetProcessesByName('texzi-app') | ForEach-Object { $_.Id }"
    text = sp.check_output([pwsh, "-NoProfile", "-NonInteractive", "-Command", query],
                           cwd=root, timeout=10, stderr=sp.DEVNULL, env=env)
    return [int(n) for n in text.split()]


def stamp():
    value = c.c_ulonglong()
    kernel.GetSystemTimePreciseAsFileTime(c.byref(value))
    return value.value


def process(pid, since, path):
    require(type(pid) is int and pid > 0 and session(pid) == session(driver.pid) == session(os.getpid()))
    h = kernel.OpenProcess(0x101000, False, pid)
    require(h, "no-process")
    handles.append(h)
    times = [c.c_ulonglong() for _ in range(4)]
    require(kernel.GetProcessTimes(P(h), *(c.byref(t) for t in times)))
    require(since <= times[0].value <= stamp(), "generation")
    name = c.create_unicode_buffer(32768)
    length = c.c_ulong(len(name))
    require(kernel.QueryFullProcessImageNameW(P(h), 0, name, c.byref(length)))
    require(Path(name.value) == path and plain(path).samefile(name.value), "image")
    require(identity(h) == (8192, account), "not-medium")
    return h


def live(h):
    value = kernel.WaitForSingleObject(P(h), 0)
    require(value in (0, 258))
    return value == 258


def rpc(method, params, notify=False):
    packet = dict(jsonrpc="2.0", method=method, params=params)
    if not notify:
        packet["id"] = time.monotonic_ns()
    driver.stdin.write(json.dumps(packet).encode() + b"\n")
    driver.stdin.flush()
    if notify:
        return
    timer = Timer(65 if params.get("name") == "check_permissions" else 35, driver.kill)
    timer.start()
    try:
        while True:
            line = driver.stdout.readline()
            if not line:
                raise TimeoutError()
            reply = json.loads(line)
            if reply.get("id") == packet["id"]:
                return reply["result"]
    finally:
        timer.cancel()


def call(name, **args):
    require(name in ("get_guide", "check_permissions", "launch_app", "list_windows",
                     "get_window_state", "run_steps"))
    if "session" in schema[name]:
        args["session"] = "upgrade20"
    result = rpc("tools/call", dict(name=name, arguments=args))
    require(not result.get("isError"), "driver-error")
    if name == "get_guide":
        return
    if "structuredContent" in result:
        return result["structuredContent"]
    return json.loads(result["content"][0]["text"])


def connect():
    global schema
    hello = rpc("initialize", dict(protocolVersion="2025-06-18", capabilities={},
                                   clientInfo=dict(name="texzi-qa", version="1")))
    require(hello["serverInfo"]["version"] == "0.73.7")
    rpc("notifications/initialized", {}, True)
    schema = {t["name"]: t["inputSchema"].get("properties", {}) for t in rpc("tools/list", {})["tools"]}
    require({"check_permissions", "launch_app", "list_windows", "get_window_state",
             "click", "run_steps", "get_guide"} <= schema.keys())
    for tool in ("click", "run_steps"):
        require({"pid", "window_id", "delivery_mode"} <= schema[tool].keys())
        require("background" in schema[tool]["delivery_mode"]["enum"])
    require("foreground_fallback" in schema["run_steps"] and "element_token" in schema["click"])
    require({"path", "additional_arguments"} <= schema["launch_app"].keys())
    call("get_guide", topic="overview")
    caps = call("check_permissions", prompt=False)
    level, who = identity(int(driver._handle))
    require(session(driver.pid) == session(os.getpid()) and (level, who) == identity(-1))
    require(level in (8192, 12288) and caps.get("uia") and caps.get("integrity_level_rid") == level)
    require(caps.get("elevated") is (level == 12288))
    report["driver"] = "0.73.7"
    report["controller"] = "Medium" if level == 8192 else "High"
    stage("driver-ready")


def once(tag):
    require(tag not in report["actions"], "repeat")
    report["actions"][tag] = "pending"
    stage(tag + "-request")


def launch(tag, path, arguments):
    once(tag)
    since = stamp()
    reply = call("launch_app", path=str(path), start_minimized=False, additional_arguments=arguments)
    pid = reply["pid"]
    h = process(pid, since, path)
    report["actions"][tag] = "medium"
    stage(tag + "-identified")
    return pid, h


def window(pid, h, hwnd=None):
    require(driver.poll() is None and live(h) and kernel.GetProcessId(P(h)) == pid)
    require(session(pid) == session(driver.pid))
    if hwnd is None:
        data = call("list_windows", pid=pid, on_screen_only=True)
        rows = data if isinstance(data, list) else data["windows"]
        require(len(rows) <= 1, "unexpected-window")
        if not rows:
            return None
        hwnd = int(rows[0]["window_id"])
    owner = c.c_ulong()
    tid = user.GetWindowThreadProcessId(P(hwnd), c.byref(owner))
    require(tid and owner.value == pid and user.GetAncestor(P(hwnd), 2) == hwnd)
    require(user.IsWindowVisible(P(hwnd)) and not user.IsIconic(P(hwnd))
            and user.IsWindowEnabled(P(hwnd)) and not user.GetWindow(P(hwnd), 4))
    desktop(tid)
    return hwnd


def first_window(pid, h):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        hwnd = window(pid, h)
        if hwnd:
            return pid, h, hwnd
        time.sleep(.1)
    raise TimeoutError()


def state(target):
    pid, h, hwnd = target
    window(*target)
    tree = call("get_window_state", pid=pid, window_id=hwnd, tree_format="elements",
                include_screenshot=False, max_image_dimension=0, max_elements=1000, timeout_ms=4000)
    require(tree["pid"] == pid and int(tree["window_id"]) == hwnd)
    require(not tree.get("truncated") and tree.get("elements_complete", True))
    window(*target)
    return tree


def labels(tree):
    return {str(row.get(key) or "") for row in tree["elements"] + tree.get("observations", [])
            for key in ("label", "value", "description")}


def token(tree, label):
    rows = [x for x in tree["elements"] if x["role"] == "Button" and x.get("label") == label]
    require(len(rows) == 1, "not-unique")
    row = rows[0]
    require(row.get("enabled") is True and not row.get("offscreen") and not row.get("is_password"))
    require(row["actions"] == ["invoke"] and row["element_token"].startswith(tree["snapshot_id"] + ":"))
    require(row["element_token"] == tree["snapshot_id"] + ":" + str(row["element_index"])
            and sum(e.get("element_token") == row["element_token"] for e in tree["elements"]) == 1, "token-mismatch")
    return row["element_token"]


def acknowledged(data):
    if not isinstance(data, dict) or data.get("ok") is not True or data.get("executed") != 1 or data.get("total") != 1:
        return False
    if data.get("failed_step") is not None or len(data.get("steps", [])) != 1:
        return False
    row, = data["steps"]
    return (row.get("ok") is True and row.get("index") == 0 and row.get("tool") == "click"
            and "performed uia invoke" in str(row.get("message", "")).casefold())


def invoke(target, tree, tag, label):
    pid, h, hwnd = target
    control = menu_token(tree, tag, label) if tag in MENU else token(tree, label)
    require(window(*target) == hwnd and live(h))
    once(tag)
    exact = dict(pid=pid, window_id=hwnd, delivery_mode="background")
    since = stamp()
    reply = call("run_steps", **exact, foreground_fallback=False,
                 steps=[dict(tool="click", args=dict(**exact, element_token=control))])
    require(acknowledged(reply), "uncertain-invoke")
    report["actions"][tag] = "uia-invoke"
    stage(tag + "-ack")
    return since


def settings_ok(checked, disk=FIXTURE):
    data = json.loads(plain(prefs).read_text(encoding="utf-8-sig"))
    require(all(data["user"].get(k) == val for k, val in PREFS.items()), "settings-changed")
    if checked:
        require(type(data["updateState"]["lastCheck"]) is int and data["updateState"]["lastCheck"] > 0)
    require(plain(doc).read_bytes() == disk.encode(), "fixture-changed")
    return data


def download(pid):
    # The native updater creates exactly one per-process temporary folder.
    matches = set()
    # TEMP may use an 8.3 alias. Enumerate only preverified long roots.
    profile, runner = plain(local / "Temp"), plain(root.parent)
    directories = {profile}
    for key in ("TEMP", "TMP"):
        raw = Path(env[key])
        require(raw.is_absolute() and raw.drive in (profile.drive, runner.drive)
                and ".." not in raw.parts, "temp-path")
        for part in [*reversed(raw.parents), raw]:
            require(not (part.lstat().st_file_attributes & 0x400), "temp-reparse")
        resolved = raw.resolve(strict=True)
        require(resolved in (profile, runner) and raw.samefile(resolved), "temp-identity")
        directories.add(resolved)
    for directory in directories:
        for candidate in directory.glob(f"texzi-update-{pid}-*"):
            if re.fullmatch(r"texzi-update-\d+-\d+-\d+", candidate.name):
                f = plain(candidate) / "texzi-update.nsh.zip"
                if f.is_file():
                    matches.add(plain(f))
    require(len(matches) < 2, "multiple-downloads")
    if matches:
        f, = matches
        stage("native-download-observed")
        return f


def has_fixture(text):
    return any(FIXTURE in s for s in text)


def await_offer(target):
    pid = target[0]
    deadline = time.monotonic() + 85
    seen = False
    while time.monotonic() < deadline:
        tree = state(target)
        text = labels(tree)
        if not seen and has_fixture(text):
            stage("original-readable")
            seen = True
        if "正在检查更新…" in text:
            stage("visible-checking")
        if "正在下载 v0.7.5" in text:
            stage("visible-download")
        if "正在核验 SHA-256、安装包身份和签名…" in text:
            stage("visible-verification")
        if any("无法检查更新" in item or "安装包校验失败" in item for item in text):
            raise Stop("visible-error")
        f = download(pid)
        if seen and "查看更新" in text and ("更新已就绪" in text or "成功：更新已就绪" in text):
            stage("visible-ready-on-startup")
            require(f is not None, "no-package")
            size, digest = PINS[B]["assets"]["texzi-v0.7.5-win-x64.nsh.zip"][1:]
            require(f.stat().st_size == size and sha(f.read_bytes()) == digest, "download-mismatch")
            settings_ok(True)
            report["checks"].append("app-downloaded-signed-target")
            invoke(target, tree, "view", "查看更新")
            return
        time.sleep(.15)
    raise TimeoutError()


def native_offer(text):
    return {"Texzi v0.7.4 · Windows x64 安装版", "更新已就绪 · v0.7.5", "立即升级并重启", "稍后提醒",
            "已验证官方清单签名、版本、架构和 SHA-256。选择稍后不会在退出时安装。"} <= text


def await_choice(target, defer, saved=False):
    deadline = time.monotonic() + (9 if defer else 85)
    while time.monotonic() < deadline:
        tree = state(target)
        words = labels(tree)
        if any("无法检查更新" in s or "安装包校验失败" in s for s in words):
            raise Stop("visible-error")
        if native_offer(words):
            stage("signed-target-ready" if defer else "saved-target-ready" if saved else "manual-target-ready")
            release(B, api("releases/latest"))
            settings_ok(True, CHANGED if saved else FIXTURE)
            require(process_ids() == [target[0]] and window(*target[:2]) == target[2])
            f = download(target[0])
            size, digest = PINS[B]["assets"][f"texzi-v{B}-win-x64.nsh.zip"][1:]
            require(f and f.stat().st_size == size and sha(f.read_bytes()) == digest, "download-mismatch")
            check = state(target)
            require(native_offer(labels(check)))
            if defer:
                invoke(target, check, "later", "稍后提醒")
                return
            if not saved:
                require(BLOCK not in labels(check) and "proof.md（未保存）" in labels(check), "missing-dirty-tab")
                report["checks"].append("manual-download-verified")
                invoke(target, check, "dirty-guard", "立即升级并重启")
                return
            require("proof.md（已保存）" in labels(check) and "proof.md（未保存）" not in labels(check)
                    and {"关闭设置标签", "关于与更新"} <= labels(check), "missing-clean-tab")
            require(sha(plain(gui).read_bytes()) == PINS[A]["pe"]["gui"] and
                    window(*target[:2]) == target[2] and process_ids() == [target[0]], "source-changed")
            report["checks"].append("saved-download-verified")
            return invoke(target, check, "upgrade", "立即升级并重启")
        time.sleep(.2)
    raise TimeoutError()


def deferred(data, first, last=None):
    update = data["updateState"]
    pending = update.get("reminder")
    require(isinstance(pending, dict) and pending.get("version") == B
            and type(pending.get("after")) is int
            and first + 86400 <= pending["after"] <= int(time.time()) + 86400
            and pending["after"] > int(time.time())
            and not update.get("awaitingResult") and not update.get("skippedVersion"), "not-deferred")
    require(last is None or last == pending["after"], "reminder-changed")
    return pending["after"]


def caption(tree):
    es = tree["elements"]
    bars = [e for e in es if e["role"] == "TitleBar"]
    menus = [e for e in es if e["role"] == "MenuItem"]
    closes = [e for e in es if e["role"] == "Button" and e.get("label") in ("Close", "关闭")]
    require(len(bars) == len(menus) == len(closes) == 1, "caption-count")
    bar, menu, close = bars[0], menus[0], closes[0]
    require(not any(e["role"] in ("Menu", "Dialog") for e in es), "unexpected-menu")
    require(bar["depth"] == 1 and bar["element_index"] == 0 and bar.get("parent_index") is None
            and bar.get("label") == tree["window_title"] and bool(tree["window_title"]), "caption-root")
    require((menu.get("label"), close.get("label")) in (("System", "Close"), ("系统", "关闭")), "caption-locale")
    require(menu["parent_index"] == close["parent_index"] == bar["element_index"] and
            menu["element_index"] == 1 and menu["depth"] == 3 and close["depth"] == 2 and
            menu["actions"] in (["expand"], ["invoke", "expand"]) and not menu.get("expanded")
            and close["actions"] == ["invoke"] and all(e.get("enabled") is True and not e.get("offscreen")
            and not e.get("is_password") for e in (bar, menu, close)), "caption-role")
    require(not any(e.get("parent_index") == menu["element_index"] for e in es), "menu-child")
    return close["label"]


def idle(words):
    return (f"Texzi v{A} · Windows x64 安装版" in words and "检查更新" in words
            and not {"稍后提醒", "立即升级并重启", "正在检查更新…", "查看更新"}.intersection(words))


def until_state(target, condition, seconds=10):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        tree = state(target)
        if condition(labels(tree)):
            return tree
        time.sleep(.15)
    raise TimeoutError()


def defer_close(old):
    first = int(time.time())
    await_choice(old, True)
    # Native 0.7.4 dismisses the notification but keeps the verified package Ready
    # in this session. Idle is required only after a clean close and a fresh check.
    tree = until_state(old, native_offer)
    require(not idle(labels(tree)) and process_ids() == [old[0]] and window(*old[:2]) == old[2])
    f = download(old[0])
    size, digest = PINS[B]["assets"][f"texzi-v{B}-win-x64.nsh.zip"][1:]
    require(f and f.stat().st_size == size and sha(f.read_bytes()) == digest, "retained-download")
    stage("later-ready-retained")
    settings = settings_ok(True)
    until = deferred(settings, first)
    checked = settings["updateState"]["lastCheck"]
    tree = state(old)
    require(native_offer(labels(tree)) and "查看更新" not in labels(tree), "still-notifying")
    stage("deferred-on-disk")
    invoke(old, tree, "close-settings", "关闭设置标签")
    tree = until_state(old, lambda w: has_fixture(w) and "关闭设置标签" not in w)
    require("立即升级并重启" not in labels(tree) and not tree["window_title"].startswith("●"))
    require(process_ids() == [old[0]] and window(*old[:2]) == old[2])
    deferred(settings_ok(True), first, until)
    tree = state(old)
    require(has_fixture(labels(tree)) and "关闭设置标签" not in labels(tree)
            and not tree["window_title"].startswith("●"), "original-lost")
    invoke(old, tree, "close", caption(tree))
    require(kernel.WaitForSingleObject(P(old[1]), 20000) == 0, "close-timeout")
    code = c.c_ulong()
    require(kernel.GetExitCodeProcess(P(old[1]), c.byref(code)) and code.value == 0, "close-failed")
    stage("normal-source-exit")
    for _ in range(2):
        time.sleep(1.0)
        require(not process_ids() and not live(old[1]), "unexpected-restart")
        require(not os.path.lexists(app.parent / f".nsh-updater-staged-{old[0]}-App") and
                not os.path.lexists(app.parent / f"retained-gui-{old[0]}.bak"), "unexpected-staging")
        deferred(settings_ok(True), first, until)
    inventory(A)
    report["checks"].append("later-clean-exit-still-source")
    stage("deferred-source-intact")
    return first, until, checked


def reopen(old, first, until, checked):
    require(not process_ids() and not live(old[1]))
    require(sha(plain(gui).read_bytes()) == PINS[A]["pe"]["gui"])
    target = first_window(*launch("reopen", gui, []))
    require(target[0] != old[0] and process_ids() == [target[0]], "reopen-generation")
    stage("reopened-source-visible")
    deadline = time.monotonic() + 55
    while time.monotonic() < deadline:
        data = settings_ok(True)
        deferred(data, first, until)
        require(download(target[0]) is None, "auto-downloaded-after-later")
        tree = state(target)
        words = labels(tree)
        require(not {"查看更新", "立即升级并重启", "更新已就绪", "成功：更新已就绪"}.intersection(words),
                "auto-ready-after-later")
        if has_fixture(words) and data["updateState"]["lastCheck"] > checked:
            break
        time.sleep(.2)
    else:
        raise Stop("deferred-reopen-not-observed")
    require(sha(plain(gui).read_bytes()) == PINS[A]["pe"]["gui"])
    stage("reopened-document-and-fresh-check")
    require(editor(tree, FIXTURE, False), "reopened-editor")
    key(target, "type-x")
    tree = observe_editor(target, CHANGED, True)
    require("转到行与列，当前第 1 行第 2 列，快捷键 Ctrl+G" in labels(tree), "typed-caret")
    settings_ok(True)
    report["checks"].append("dirty-original-on-disk")
    stage("edited-in-place")
    invoke(target, tree, "settings", "设置")
    tree = until_state(target, lambda w: "关闭设置标签" in w and "关于与更新" in w)
    invoke(target, tree, "about", "关于与更新")
    tree = until_state(target, idle)
    require(window(*target[:2]) == target[2] and process_ids() == [target[0]])
    release(B, api("releases/latest"))
    deferred(settings_ok(True), first, until)
    require(download(target[0]) is None, "unexpected-download")
    tree = state(target)
    require(idle(labels(tree)), "source-not-idle")
    report["checks"].append("source-reopened-no-automatic-download")
    stage("reopened-source-idle")
    invoke(target, tree, "manual", "检查更新")
    return target



CHANGED = "x" + FIXTURE
BLOCK = "请先保存文稿和所有暂存页，处理恢复草稿后再升级。"


def editor(tree, text, dirty):
    if tree.get("window_title") != ("● " if dirty else "") + "proof.md — texzi":
        return False
    words = labels(tree)
    rows = tree["elements"]
    # NSH's input proxy may show just the last keystroke. Its label cannot prove the document.
    body = [e for e in rows if e["role"] == "Button" and e.get("label") == text and "invoke" in e.get("actions", [])]
    if len(body) != 1 or body[0].get("enabled") is not True or body[0].get("offscreen"):
        return False
    fields = [e for e in rows if e["role"] == "Edit" and e.get("label") in (text, "x" if text == CHANGED else text)]
    tab = "proof.md（未保存）" if dirty else "proof.md（已保存）"
    return (len(fields) == 1 and fields[0].get("enabled") is True and not fields[0].get("offscreen")
            and not fields[0].get("is_password") and tab in words and "关闭设置标签" not in words
            and not any(e["role"] in ("Dialog", "Menu") or e.get("is_password")
                        or (e.get("focused") and e["role"] == "Edit" and e != fields[0]) for e in rows))


def observe_editor(target, text, dirty):
    end = time.monotonic() + 8
    while time.monotonic() < end:
        tree = state(target)
        if editor(tree, text, dirty):
            return tree
        time.sleep(.12)
    raise Stop("document-readback")


def key(target, tag):
    require(tag == "type-x")
    tool, fields = "press_key", {"key": "x"}
    pid, h, hwnd = target
    exact = dict(pid=pid, window_id=hwnd, delivery_mode="background")
    require((set(fields) | set(exact)) <= schema[tool].keys() and
            "background" in schema[tool]["delivery_mode"]["enum"], "key-schema")
    require(process_ids() == [pid] and window(pid, h) == hwnd, "not-unique-source")
    settings_ok(True)
    t = state(target)
    require(editor(t, FIXTURE, False), "wrong-editor")
    require("转到行与列，当前第 1 行第 1 列，快捷键 Ctrl+G" in labels(t), "initial-caret")
    window(*target)
    once(tag)
    r = call("run_steps", **exact, foreground_fallback=False, steps=[dict(tool=tool, args=dict(**fields, **exact))])
    require(r.get("ok") is True and r.get("executed") == r.get("total") == 1 and r.get("failed_step") is None
            and len(r.get("steps", [])) == 1 and r["steps"][0].get("index") == 0
            and r["steps"][0].get("ok") is True and r["steps"][0].get("tool") == tool, "uncertain-key")
    window(*target)
    report["actions"][tag] = "cua-background"
    stage(tag + "-ack")


MENU = {"open-menu": ("Button", "菜单"), "file-menu": ("MenuItem", "文件"), "save": ("MenuItem", "保存")}


def menu_token(t, tag, name):
    role, expected_name = MENU[tag]
    require(name == expected_name and t["window_title"] == "● proof.md — texzi", "menu-source")
    rows = t["elements"]
    require(not any(e["role"] == "Dialog" or e.get("is_password") for e in rows), "dialog")
    matches = [e for e in rows if (e["role"], e.get("label")) == (role, name)]
    require(len(matches) == 1, "menu-unique")
    e = matches[0]
    require(e.get("enabled") is True and not e.get("offscreen") and "invoke" in e.get("actions", ()), "menu-invoke")
    require(set(e["actions"]) <= ({"invoke"} if tag == "save" else {"invoke", "expand"}), "menu-actions")
    if tag == "open-menu":
        require(editor(t, CHANGED, True) and not e.get("expanded"), "menu-editor")
    elif tag == "file-menu":
        require(not e.get("expanded") and {"文件", "外观", "模式"} <= labels(t), "file-menu-scope")
    else:
        require(any(x["role"] == "MenuItem" and x.get("label") == "另存为" for x in rows), "file-commands")
    key = t["snapshot_id"] + ":" + str(e["element_index"])
    require(e["element_token"] == key and sum(x.get("element_token") == key for x in rows) == 1, "menu-token")
    return key


def caret_readback(tree):
    exact = "转到行与列，当前第 1 行第 2 列，快捷键 Ctrl+G"
    return sum(e["role"] == "Button" and e.get("label") == exact and e.get("enabled") is True
               and not e.get("offscreen") for e in tree["elements"]) == 1


def menu_save(target):
    pid, h, hwnd = target
    for tag, (role, label) in MENU.items():
        require(window(pid, h) == hwnd and process_ids() == [pid], "menu-owner")
        settings_ok(True)
        t = until_state(target, lambda words: label in words)
        require(any(e["role"] == role and e.get("label") == label for e in t["elements"]), "menu-role")
        invoke(target, t, tag, label)
    end = time.monotonic() + 8
    while time.monotonic() < end:
        t = state(target)
        raw = plain(doc).read_bytes()
        obs = dict(same=window(*target) == hwnd and process_ids() == [pid],
                   old=raw == FIXTURE.encode(), saved=raw == CHANGED.encode(),
                   dirty=t["window_title"].startswith("● "), clean=t["window_title"] == "proof.md — texzi",
                   saved_tab="proof.md（已保存）" in labels(t), dirty_tab="proof.md（未保存）" in labels(t),
                   exact=sum(e["role"] == "Button" and e.get("label") == CHANGED for e in t["elements"]) == 1)
        report["save_readback"] = obs
        stage("save-observed")
        require(obs["same"], "save-owner")
        if obs["saved"] and obs["clean"] and obs["saved_tab"] and not obs["dirty_tab"] and obs["exact"] and editor(t, CHANGED, False):
            return t
        time.sleep(.15)
    raise Stop("menu-save-readback")


def save_after_refusal(target):
    tree = until_state(target, lambda w: native_offer(w) and any(BLOCK in x for x in w))
    stage("native-dirty-refusal")
    pid, h, hwnd = target
    require(live(h) and process_ids() == [pid] and window(pid, h) == hwnd)
    require(not os.path.lexists(app.parent / f".nsh-updater-staged-{pid}-App")
            and not os.path.lexists(app.parent / f"retained-gui-{pid}.bak"), "unexpected-staging")
    require(sha(plain(gui).read_bytes()) == PINS[A]["pe"]["gui"])
    settings_ok(True)
    tree = state(target)
    require(native_offer(labels(tree)) and "proof.md（未保存）" in labels(tree), "lost-dirty-tab")
    invoke(target, tree, "return-editor", "关闭设置标签")
    observe_editor(target, CHANGED, True)
    settings_ok(True)
    report["checks"].append("refused-dirty-same-process-original-bytes")
    stage("dirty-preserved")
    tree = menu_save(target)
    settings_ok(True, CHANGED)
    report["checks"].append("saved-exact-on-disk")
    report["caret_after_save"] = caret_readback(tree)
    stage("save-verified")
    invoke(target, tree, "settings-again", "设置")
    tree = until_state(target, lambda w: "关闭设置标签" in w and "关于与更新" in w)
    # On this build closing the pane retains the selected settings category.
    # A fresh native offer plus the original PID's pinned archive is required.
    if not native_offer(labels(tree)):
        end = time.monotonic() + 4
        while time.monotonic() < end and not native_offer(labels(tree)):
            time.sleep(.15)
            tree = state(target)
        if not native_offer(labels(tree)):
            token(tree, "关于与更新")
            raise Stop("about-reachable-not-ready")
    require({"关闭设置标签", "关于与更新", "proof.md（已保存）"} <= labels(tree), "wrong-settings")
    token(tree, "立即升级并重启")
    stage("retained-ready-page")
    return await_choice(target, False, True)


def handoff(old, since):
    stage("observe-transition")
    pid, h, hwnd = old
    scratch = app.parent / f".nsh-updater-staged-{pid}-App"
    backup = app.parent / f"retained-gui-{pid}.bak"
    deadline = time.monotonic() + 70
    while live(h) and time.monotonic() < deadline:
        if scratch.is_dir():
            stage("staging-directory-seen")
        if backup.is_file():
            stage("old-gui-retained")
        if user.IsWindow(P(hwnd)) and user.IsWindowVisible(P(hwnd)) and user.IsWindowEnabled(P(hwnd)):
            try:
                text = labels(state(old))
            except Exception:
                # A read can race the old window closing. No new input is ever sent.
                if live(h) and user.IsWindow(P(hwnd)):
                    raise
                stage("old-window-closed-in-read")
            else:
                if "正在保护会话并准备安装更新…" in text:
                    stage("visible-preparing")
                if any(s.startswith(("请关闭其他 Texzi 窗口", "请先保存文稿", "更新已停")) for s in text):
                    raise Stop("guarded")
        time.sleep(.08)
    require(not live(h), "source-not-exited")
    stage("source-exit")
    code = c.c_ulong()
    require(kernel.GetExitCodeProcess(P(h), c.byref(code)))
    report["clean_exit"] = code.value == 0
    require(report["clean_exit"], "old-exit-code")
    while time.monotonic() < deadline:
        ids = process_ids()
        if ids:
            require(len(ids) == 1 and ids[0] != pid, "replacement-count")
            other = process(ids[0], since, gui)
            stage("new-generation")
            require(sha(gui.read_bytes()) == PINS[B]["pe"]["gui"], "wrong-relaunch")
            target = first_window(ids[0], other)
            stage("target-visible")
            break
        time.sleep(.25)
    else:
        raise TimeoutError()
    inventory(B)
    deadline = time.monotonic() + 18
    while time.monotonic() < deadline:
        newtree = state(target)
        if editor(newtree, CHANGED, False):
            report["caret_first"] = caret_readback(newtree)
            stage("target-readable")
            time.sleep(.45)
            settings_ok(True, CHANGED)
            settled = state(target)
            require(editor(settled, CHANGED, False) and process_ids() == [target[0]])
            report["caret_settled"] = caret_readback(settled)
            report["caret_match"] = (report["caret_after_save"] and report["caret_settled"])
            report["checks"].append("saved-document-and-settings")
            return
        time.sleep(.2)
    raise Stop("restore-not-observed")


def exercise():
    stage("clean-vm")
    require(not process_ids() and not any(reg(k) for k in (OWNER, UNINSTALL, *VERBS)))
    for path in (app.parent, prefs.parent, Path(env["APPDATA"]) / "texzi", doc.parent):
        require(not os.path.lexists(path), "not-blank")
    plain(local)
    if (local / "Programs").exists():
        plain(local / "Programs")
    setup = plain(root / SETUP)
    require(sha(setup.read_bytes()) == PINS[A]["assets"][SETUP][2])
    _, installer = launch("setup", setup, ["/VERYSILENT", "/NORESTART", "/SP-"])
    require(kernel.WaitForSingleObject(P(installer), 90_000) == 0, "installer-wait")
    code = c.c_ulong()
    require(kernel.GetExitCodeProcess(P(installer), c.byref(code)) and code.value == 0, "setup-exit")
    inventory(A)
    require(not process_ids())
    require(not os.path.lexists(prefs.parent) and not os.path.lexists(doc.parent), "changed-profile")
    prefs.parent.mkdir()
    doc.parent.mkdir()
    plain(prefs.parent)
    plain(doc.parent)
    with prefs.open("x", encoding="ascii") as f:
        json.dump({"version": 1, "folders": {}, "user": PREFS}, f)
    with doc.open("xb") as f:
        f.write(FIXTURE.encode())
    settings_ok(False)
    stage("cold-start")
    target = first_window(*launch("app", gui, [str(doc)]))
    stage("source-visible")
    await_offer(target)
    previous = defer_close(target)
    second = reopen(target, *previous)
    await_choice(second, False)
    since = save_after_refusal(second)
    handoff(second, since)
    require(report["actions"] == {"setup": "medium", "app": "medium", "view": "uia-invoke",
                                   "later": "uia-invoke", "close-settings": "uia-invoke", "close": "uia-invoke",
                                   "reopen": "medium", "settings": "uia-invoke", "about": "uia-invoke",
                                   "manual": "uia-invoke", "upgrade": "uia-invoke", "dirty-guard": "uia-invoke",
                                   "return-editor": "uia-invoke", "type-x": "cua-background", "save": "uia-invoke",
                                   "open-menu": "uia-invoke", "file-menu": "uia-invoke",
                                   "settings-again": "uia-invoke"})
    report["passed"] = True
    stage("verified")


def run():
    global driver, account, expected, node, pwsh, kernel, user, local, app, gui, prefs, doc, env, handles
    kernel, user = c.windll.kernel32, c.windll.user32
    for fn in (kernel.OpenProcess, user.GetProcessWindowStation, user.OpenInputDesktop,
               user.GetThreadDesktop, user.GetWindow, user.GetAncestor):
        fn.restype = P
    handles = []
    require(session(os.getpid()) > 0)
    desktop(kernel.GetCurrentThreadId())
    _, account = identity(-1)
    local = plain(Path(os.environ["LOCALAPPDATA"]))
    app = local / "Programs/Texzi/App"
    gui = app / APP
    prefs = local / "texzi/settings.json"
    doc = local / "Temp" / ("qa20-" + os.urandom(12).hex()) / "proof.md"
    profile = plain(Path(os.environ["USERPROFILE"]))
    require(local == profile / "AppData/Local" and plain(Path(os.environ["APPDATA"])) == profile / "AppData/Roaming")
    plain(doc.parent.parent)
    env = {key: os.environ[key] for key in ("SystemRoot", "WINDIR", "COMSPEC", "USERPROFILE", "ProgramFiles",
           "ProgramData", "TEMP", "TMP", "LOCALAPPDATA", "APPDATA")}
    system = Path(env["SystemRoot"]) / "System32"
    env["PATH"] = os.pathsep.join(map(str, [system, system / "WindowsPowerShell/v1.0"]))
    pwsh, node = (Path(shutil.which(n)).resolve(strict=True) for n in ("pwsh.exe", "node.exe"))
    require(pwsh.name.lower() == "pwsh.exe" and node.name.lower() == "node.exe")
    require(all(not p.is_relative_to(HERE.parents[1]) and not p.is_relative_to(root) for p in (pwsh, node)))
    expected = prepare()
    stage("driver-preflight")
    binary, = (root / "driver").rglob("cua-driver.exe")
    require(sha(plain(binary).read_bytes()) == EXE)
    options = dict(cwd=root, env=env, stderr=sp.DEVNULL, stdout=sp.PIPE)
    version = sp.run([binary, "--version"], **options, timeout=10, check=True)
    require(version.stdout.strip() == b"cua-driver 0.73.7")
    sp.run([binary, "doctor"], **options, timeout=20, check=True)
    driver = sp.Popen([binary, "mcp"], stdin=sp.PIPE, **options)
    try:
        connect()
        exercise()
    finally:
        for handle in handles:
            kernel.CloseHandle(P(handle))
        try:
            driver.stdin.close()
            driver.wait(4)
        except sp.TimeoutExpired:
            driver.kill()
            driver.wait(3)


if __name__ == "__main__":
    # Refuse before touching any user installation, profile or registry on a local machine.
    if os.name != "nt" or os.environ.get("QA_ENVIRONMENT") != "github-hosted":
        sys.exit(2)
    guard(os.environ, (HERE.parents[1] / ".git/HEAD").read_text(encoding="ascii").strip())
    root = plain(Path(os.environ["RUNNER_TEMP"])) / "qa-upgrade20"
    root.mkdir()
    receipt = root / "result.json"
    start = time.monotonic_ns()
    report.update(head=os.environ["GITHUB_SHA"], run=int(os.environ["GITHUB_RUN_ID"]), attempt=1,
                  releases=[PINS[v]["release"] for v in (A, B)], pins=sha((HERE/"releases.json").read_bytes()
                      .replace(b"\r\n", b"\n")), assisted=False)
    stage("start")
    try:
        run()
    except Exception as exc:
        report["passed"] = False
        if type(exc) is Stop:
            report["failure"] = exc.args[0]
        else:
            report["failure"] = "timeout" if isinstance(exc, (TimeoutError, sp.TimeoutExpired)) else "unverified"
        tb = exc.__traceback__
        while tb:
            if tb.tb_frame.f_code.co_filename == __file__ and tb.tb_frame.f_code.co_name != "require":
                report["line"] = tb.tb_lineno
            tb = tb.tb_next
        stage(report["stage"])
        sys.exit(1)
