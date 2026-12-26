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
A, B = "0.7.1", "0.7.2"
PUBLIC = "0c8jmtORi2G+rZPyOGuaeRQGD9TvV6MC9sUrB4v7Yxg="
REPO = "AiurArtanis/texzi"
REF = "refs/heads/codex/v073-upgrade-qa"
WEB = "https://github.com/" + REPO + "/releases/"
API = "https://api.github.com/repos/" + REPO + "/"
CUA = ("https://github.com/trycua/cua/releases/download/cua-driver-rs-v0.73.7/"
       "cua-driver-rs-0.73.7-windows-x86_64.zip")
ZIP = "d8a984cfad3207abab60fdf80e14b9aeefb81f7676d6f71941611efa264abf7c"
EXE = "343d6e7667e2851e3c914c43bbdc9589220c9369e686665595c49f868e185042"
APP = "texzi-app.exe"
INVENTORY = "texzi-install.sha256"
SETUP = "texzi-v0.7.1-win-x64-setup.exe"
OWNER = r"Software\Texzi\Installer"
UNINSTALL = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Texzi.Windows.x64_is1"
VERBS = (r"Software\Classes\Directory\shell\Texzi",
         r"Software\Classes\Directory\Background\shell\Texzi")
FIXTURE = "QA20AdjacentMarker"
PREFS = {"blitz.globalShortcut": "", "updates.checkOnStartup": True,
         "appearance.theme": "light", "appearance.uiLanguage": "zh-CN",
         "markdown.defaultView": "rich", "files.autoSave": "off", "workbench.layout": "modern"}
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
    require(row["event"] == "workflow_dispatch" and row["head_branch"] == "codex/v073-upgrade-qa")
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
                                        branch="codex/v073-upgrade-qa", per_page=2))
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
    return row["element_token"]


def acknowledged(data):
    if not isinstance(data, dict) or data.get("ok") is not True or data.get("executed") != 1:
        return False
    if data.get("failed_step") is not None or len(data.get("steps", [])) != 1:
        return False
    row, = data["steps"]
    return (row.get("index") == 0 and row.get("tool") == "click"
            and "performed uia invoke" in str(row.get("message", "")).casefold())


def invoke(target, tree, tag, label):
    pid, h, hwnd = target
    control = token(tree, label)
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


def settings_ok(checked):
    data = json.loads(plain(prefs).read_text(encoding="utf-8-sig"))
    require(all(data["user"].get(k) == val for k, val in PREFS.items()), "settings-changed")
    if checked:
        require(type(data["updateState"]["lastCheck"]) is int and data["updateState"]["lastCheck"] > 0)
    require(plain(doc).read_bytes() == FIXTURE.encode(), "fixture-changed")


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
        if "正在下载 v0.7.2" in text:
            stage("visible-download")
        if "正在核验 SHA-256、安装包身份和签名…" in text:
            stage("visible-verification")
        if any("无法检查更新" in item or "安装包校验失败" in item for item in text):
            raise Stop("visible-error")
        f = download(pid)
        if seen and "查看更新" in text and ("更新已就绪" in text or "成功：更新已就绪" in text):
            stage("visible-ready-on-startup")
            require(f is not None, "no-package")
            size, digest = PINS[B]["assets"]["texzi-v0.7.2-win-x64.nsh.zip"][1:]
            require(f.stat().st_size == size and sha(f.read_bytes()) == digest, "download-mismatch")
            settings_ok(True)
            report["checks"].append("app-downloaded-signed-target")
            invoke(target, tree, "view", "查看更新")
            return
        time.sleep(.15)
    raise TimeoutError()


def native_offer(text):
    return {"Texzi v0.7.1 · Windows x64 安装版", "更新已就绪 · v0.7.2", "立即升级并重启",
            "已验证官方清单签名、版本、架构和 SHA-256。选择稍后不会在退出时安装。"} <= text


def await_restart_button(target):
    deadline = time.monotonic() + 9
    while time.monotonic() < deadline:
        tree = state(target)
        if native_offer(labels(tree)):
            stage("signed-target-ready")
            # Do not race a newer stable release or silently select a different channel.
            release(B, api("releases/latest"))
            settings_ok(True)
            require(process_ids() == [target[0]] and window(*target[:2]) == target[2])
            check = state(target)
            require(native_offer(labels(check)))
            return invoke(target, check, "upgrade", "立即升级并重启")
        time.sleep(.2)
    raise TimeoutError()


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
        if has_fixture(labels(state(target))):
            stage("target-readable")
            time.sleep(.45)
            settings_ok(True)
            require(has_fixture(labels(state(target))) and process_ids() == [target[0]])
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
    since = await_restart_button(target)
    handoff(target, since)
    require(report["actions"] == {"setup": "medium", "app": "medium", "view": "uia-invoke",
                                   "upgrade": "uia-invoke"})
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
