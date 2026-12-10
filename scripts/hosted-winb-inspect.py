"""Read-only Shell qualification for the explicitly dispatched disposable #69 job."""
import ctypes as c
from ctypes import wintypes as w
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tarfile
import tempfile
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, build_opener
import winreg

REPO = "AiurArtanis/texzi"
REF = "refs/heads/codex/v060-69-hosted-qa"
WORKFLOW = f"{REPO}/.github/workflows/tx00.yml@{REF}"
URL = ("https://github.com/vercel-labs/agent-desktop/releases/download/v1.3.1/"
       "agent-desktop-v1.3.1-x86_64-pc-windows-msvc.tar.gz")
ARCHIVE = "6ee4b1e078f4e78792e79f16e32e4a78b9919464aa3c55629b7e27ed53a08c13"
AGENT = "a7ef5e539fb97287a35eb9ed49d3803b4d6bd705bc4106eb28617229f9be679e"
COMMANDS = {
    "version": ("version",),
    "status": ("status",),
    "desktopGuide": ("skills", "get", "desktop"),
    "platformGuide": ("skills", "get", "platform"),
    "taskbar": ("snapshot", "--surface", "taskbar", "--timeout-ms", "900"),
    "tray": ("snapshot", "--surface", "system-tray", "--timeout-ms", "900"),
    "start": ("snapshot", "--surface", "start-menu", "--timeout-ms", "900"),
}
TOOL_CODES = frozenset((
    "WINDOW_NOT_FOUND", "PERM_DENIED", "POLICY_DENIED", "PLATFORM_NOT_SUPPORTED",
    "TIMEOUT", "INVALID_ARGS", "ACTION_FAILED",
))
ASSET_HOSTS = frozenset(("github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com"))


class Stop(Exception):
    pass


def job_identity(e):
    expected = {
        "GITHUB_ACTIONS": "true", "GITHUB_EVENT_NAME": "workflow_dispatch",
        "GITHUB_REPOSITORY": REPO, "GITHUB_REF": REF, "GITHUB_WORKFLOW_REF": WORKFLOW,
        "RUNNER_ENVIRONMENT": "github-hosted", "RUNNER_OS": "Windows", "RUNNER_ARCH": "X64",
    }
    return (all(e.get(k) == v for k, v in expected.items())
            and bool(re.fullmatch(r"[a-f0-9]{40}", e.get("GITHUB_SHA", "")))
            and e.get("GITHUB_WORKFLOW_SHA") == e["GITHUB_SHA"]
            and all(re.fullmatch(r"[0-9]{1,20}", e.get(k, "")) for k in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))
            and all(re.fullmatch(r"[A-Za-z0-9._-]{1,40}", e.get(k, "")) for k in ("ImageOS", "ImageVersion")))


def sha(b):
    return hashlib.sha256(b).hexdigest()


def approved_url(url):
    parts = urlsplit(url)
    return parts.scheme == "https" and parts.hostname in ASSET_HOSTS and parts.port in (None, 443)


class ReleaseOnly(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not approved_url(newurl):
            raise Stop("asset-redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def unpack_agent(blob, archive_pin=ARCHIVE, executable_pin=AGENT):
    if sha(blob) != archive_pin:
        raise Stop("archive-digest")
    with tarfile.open(fileobj=io.BytesIO(blob), mode="r:gz") as pack:
        entries = pack.getmembers()
        def safe(member):
            p = PurePosixPath(member.name)
            return (not p.is_absolute() and ".." not in p.parts and "\\" not in member.name
                    and ":" not in member.name and (member.isfile() or member.isdir()))
        if not all(safe(m) for m in entries) or sum(m.size for m in entries) > 32 * 1024 * 1024:
            raise Stop("archive-members")
        matches = [m for m in entries if m.isfile() and PurePosixPath(m.name).name == "agent-desktop.exe"]
        if len(matches) != 1:
            raise Stop("archive-exe")
        with pack.extractfile(matches[0]) as src:
            exe = src.read()
    if sha(exe) != executable_pin:
        raise Stop("exe-digest")
    return exe


def provision(folder):
    cap = 4 * 1024 * 1024
    with build_opener(ReleaseOnly()).open(URL, timeout=15) as response:
        if not approved_url(response.geturl()):
            raise Stop("asset-url")
        blob = response.read(cap + 1)
    if len(blob) > cap:
        raise Stop("archive-too-large")
    binary = folder / "agent-desktop.exe"
    with binary.open("xb") as out:
        out.write(unpack_agent(blob))
    return binary


def bind(dll, name, result, *args):
    f = getattr(dll, name)
    f.restype = result
    f.argtypes = list(args)
    return f


def system_identity():
    k = c.WinDLL("kernel32", use_last_error=True)
    u = c.WinDLL("user32", use_last_error=True)
    process_session = bind(k, "ProcessIdToSessionId", w.BOOL, w.DWORD, c.POINTER(w.DWORD))
    session = w.DWORD()
    if not process_session(os.getpid(), c.byref(session)):
        raise Stop("process-session-unavailable")

    def name(handle):
        api = bind(u, "GetUserObjectInformationW", w.BOOL, w.HANDLE, c.c_int, c.c_void_p, w.DWORD, c.POINTER(w.DWORD))
        value = c.create_unicode_buffer(256)
        required = w.DWORD()
        return value.value if handle and api(handle, 2, value, c.sizeof(value), c.byref(required)) else None

    station = name(bind(u, "GetProcessWindowStation", w.HANDLE)())
    tid = bind(k, "GetCurrentThreadId", w.DWORD)()
    own = name(bind(u, "GetThreadDesktop", w.HANDLE, w.DWORD)(tid))
    h = bind(u, "OpenInputDesktop", w.HANDLE, w.DWORD, w.BOOL, w.DWORD)(0, False, 1)
    try:
        input_desktop = name(h)
    finally:
        if h:
            bind(u, "CloseDesktop", w.BOOL, w.HANDLE)(h)
    console = bind(k, "WTSGetActiveConsoleSessionId", w.DWORD)()
    interactive = station == "WinSta0" and own == input_desktop == "Default" and session.value == console != 0
    admin = bool(bind(c.WinDLL("shell32"), "IsUserAnAdmin", w.BOOL)())

    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") as key:
        def version(field):
            return winreg.QueryValueEx(key, field)[0]
        server = (version("InstallationType") == "Server" and version("CurrentBuildNumber") == "26100"
                  and "Server 2025" in version("ProductName"))
    category = {"windowsServer2025": server, "activeConsoleInputDesktop": interactive, "administrator": admin}
    if not server or not interactive:
        return category, None

    # The native check binds only the known taskbar class to its Explorer image.
    # Every semantic observation uses Agent Desktop; no arbitrary window data is read.
    tray = bind(u, "FindWindowW", w.HWND, w.LPCWSTR, w.LPCWSTR)("Shell_TrayWnd", None)
    owner = w.DWORD()
    taskbar_thread = bind(u, "GetWindowThreadProcessId", w.DWORD, w.HWND, c.POINTER(w.DWORD))
    if tray:
        taskbar_thread(tray, c.byref(owner))
    ps = ("$ErrorActionPreference='Stop';"
          "$p=@(Get-Process -Name explorer,StartMenuExperienceHost -ErrorAction SilentlyContinue | "
          "Select-Object Id,SessionId,Path,ProcessName);ConvertTo-Json -InputObject $p -Compress")
    result = subprocess.run(["pwsh", "-NoProfile", "-NonInteractive", "-Command", ps], capture_output=True,
                            timeout=8, creationflags=subprocess.CREATE_NO_WINDOW)
    if result.returncode:
        raise Stop("shell-process-metadata")
    system = Path(os.environ["SystemRoot"])
    processes = [p for p in json.loads(result.stdout.decode("utf-8-sig"))
                 if p["SessionId"] == session.value and p.get("Path")]
    explorer = bool(tray and any(p["Id"] == owner.value and Path(p["Path"]) == system / "explorer.exe"
                                for p in processes))
    start = [p for p in processes if p["ProcessName"].casefold() == "startmenuexperiencehost"
             and Path(p["Path"]).parent.parent == system / "SystemApps"
             and Path(p["Path"]).parent.name.startswith("Microsoft.Windows.StartMenuExperienceHost_")
             and Path(p["Path"]).name.casefold() == "startmenuexperiencehost.exe"]
    category.update(explorerOwnsTaskbar=explorer, distinctStartHost=len(start) == 1)
    return category, f"w-{tray}" if explorer else None


def tool(binary, state, label):
    # Closed command table: no subprocess can receive a desktop mutation command.
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "PATH", "TEMP", "TMP", "LOCALAPPDATA",
                                    "APPDATA", "USERPROFILE", "ComSpec") if k in os.environ}
    env["AGENT_DESKTOP_HOME"] = str(state)
    process = subprocess.run([str(binary), *COMMANDS[label]], env=env, cwd=state,
                              capture_output=True, timeout=5, creationflags=subprocess.CREATE_NO_WINDOW)
    reply = json.loads(process.stdout.decode("utf-8-sig"))
    if process.returncode and reply.get("ok") is True:
        raise Stop("inconsistent-tool-status")
    return reply


def semantic_tree(reply):
    data = reply.get("data")
    if reply.get("ok") is True and isinstance(data, dict) and data.get("complete") is True:
        return data
    return {}


def nodes(tree):
    if isinstance(tree, dict):
        yield tree
        for child in tree.get("children", []):
            yield from nodes(child)


def signatures(tree):
    for node in nodes(tree):
        ident = node.get("native_id")
        role = node.get("role")
        if (role in ("button", "menuitem", "togglebutton") and isinstance(ident, dict)
                and isinstance(ident.get("value"), str) and ident["value"]):
            yield (role, ident.get("kind"), ident["value"], node.get("name")), "focused" in (node.get("states") or [])


def tool_status(reply):
    if reply.get("ok") is True:
        return "ok"
    code = (reply.get("error") or {}).get("code")
    return code if code in TOOL_CODES else "unknown-error"


def shell_category(task, tray, start, taskbar_id):
    a, b, x = (semantic_tree(reply) for reply in (task, tray, start))
    task_id = (a.get("window") or {}).get("id")
    start_id = (x.get("window") or {}).get("id")
    task_ids = list(signatures(a.get("tree")))
    tray_ids = list(signatures(b.get("tree")))
    bound = {key for key, _ in tray_ids
             if sum(candidate == key for candidate, _ in task_ids) == 1
             and sum(candidate == key for candidate, _ in tray_ids) == 1}
    return {
        "taskbar": tool_status(task), "taskbarMatchesExplorer": bool(taskbar_id and taskbar_id == task_id),
        "tray": tool_status(tray), "trayItemCount": len(tray_ids), "uniquelyBoundItemCount": len(bound),
        "trayFocusObservable": bool(bound),
        "trayFocusedAtSample": sum((key, True) in task_ids and (key, True) in tray_ids for key in bound),
        "start": tool_status(start), "startVisibleSeparately": bool(start_id and start_id != taskbar_id),
        "startClosedAtSample": tool_status(start) == "WINDOW_NOT_FOUND",
    }


def qualification(host, shell):
    return {
        "semanticPrerequisites": (host.get("explorerOwnsTaskbar") is True
            and host.get("distinctStartHost") is True and shell.get("taskbarMatchesExplorer") is True
            and shell.get("trayFocusObservable") is True
            and (shell.get("startClosedAtSample") is True or shell.get("startVisibleSeparately") is True)),
        "ordinaryToken": host.get("administrator") is False,
        "baselineAttempted": False,
    }


def run_inspection():
    e = os.environ
    if sys.platform != "win32" or not job_identity(e):
        print("texzi-69: job-identity-rejected")
        return 2
    root = Path(e["RUNNER_TEMP"]).resolve(strict=True)
    report_dir = root / "texzi-69-inspect"
    report_dir.mkdir()
    report = {"schema": 1, "scope": "hosted-server-read-only",
              "run": e["GITHUB_RUN_ID"], "attempt": e["GITHUB_RUN_ATTEMPT"], "commit": e["GITHUB_SHA"],
              "image": e["ImageOS"], "imageVersion": e["ImageVersion"], "baselineAttempted": False}
    phase = "host"
    try:
        host, taskbar_id = system_identity()
        report["host"] = host
        if not host["windowsServer2025"] or not host["activeConsoleInputDesktop"]:
            raise Stop("no-qualified-input-session")
        with tempfile.TemporaryDirectory(prefix="texzi-69-tool-", dir=root) as folder:
            phase = "agent-provision"
            folder = Path(folder)
            binary = provision(folder)
            report["agent"] = {"version": "1.3.1", "archiveSha256": ARCHIVE, "exeSha256": AGENT}
            state = folder / "state"
            state.mkdir()
            phase = "agent-guides"
            guides = {label: tool_status(tool(binary, state, label))
                      for label in ("version", "status", "desktopGuide", "platformGuide")}
            report["guides"] = guides
            if set(guides.values()) != {"ok"}:
                raise Stop("agent-preflight-refused")
            phase = "shell"
            shell = shell_category(*(tool(binary, state, label) for label in ("taskbar", "tray", "start")), taskbar_id)
            report["shell"] = shell
            report["qualification"] = qualification(host, shell)
            report["outcome"] = "read-only-complete"
    except Stop as ex:
        report.update(outcome="stopped", phase=phase, reason=str(ex))
    except (OSError, ValueError, TypeError, KeyError, AttributeError, tarfile.TarError, subprocess.SubprocessError):
        report.update(outcome="stopped", phase=phase, reason="inspection-unavailable")
    with (report_dir / "qualification.json").open("x", encoding="utf-8") as out:
        json.dump(report, out, indent=2)
    print("texzi-69:", report["outcome"])
    return 0 if report["outcome"] == "read-only-complete" else 2


if __name__ == "__main__":
    raise SystemExit(run_inspection() if len(sys.argv) == 1 else 64)
