"""R32 owned synthetic scenes on a GitHub-hosted Windows desktop. Semantic actions only."""
import ctypes as C
from ctypes import wintypes as W
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import time
from urllib.request import Request, urlopen
from uuid import uuid4
import zipfile

REF = "refs/heads/codex/v061-native-qualification"
REPO = "AiurArtanis/texzi"
HEAD = "53376d6ef133ad8f29141555ee6ecd35bea2d3b5"
TREE = "b522d99039aa9d7814f914d53687afa57af1abe2"
COMMIT = "d40fc5a0507220ce3ccb83205aa67ba016b284e4"
RUN = 48994013750
ARTIFACT = 16626105937
OUTER = "9c166b51c9ba816db0c8ac7cd6be291b18eb28ae9141b69eb8ae479a59a79020"
PORTABLE = "e0f8f4606b5cdd3f8246811247af924ccd2fd05a603928b6f3a537df9bdcbf2a"
TEXZI = "d0aa92446e3bd09087e007fb1032fbeb32d5f749c8f0fcc101e7870941fc9222"
AGENT_NAME = "agent-desktop-v1.3.1-x86_64-pc-windows-msvc.tar.gz"
AGENT_SHA = "6ee4b1e078f4e78792e79f16e32e4a78b9919464aa3c55629b7e27ed53a08c13"
AGENT_EXE = "a7ef5e539fb97287a35eb9ed49d3803b4d6bd705bc4106eb28617229f9be679e"

OLD_ZIP="b3b0c03815bb231f46fe7fef96113d83af986fd40f883d5a6b6e169e488dc3e8"
OLD_EXE="b1f5546160f1dd9c3e11a900580412b27981985d018f07cb17da06649cf6d9bc"
ARMS = ("empty-r32","empty-public")
class Halt(Exception):
    pass

def require(ok, reason):
    if not ok:
        raise Halt(reason)

def digest(data):
    return hashlib.sha256(data).hexdigest()

def file_id(path):
    return {"bytes": path.stat().st_size, "sha256": digest(path.read_bytes())}

def origin_guard(environment):
    return (
        environment.get("GITHUB_ACTIONS") == "true"
        and environment.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
        and environment.get("GITHUB_REF") == REF
        and environment.get("GITHUB_REPOSITORY", "").casefold() == REPO.casefold()
        and environment.get("QA_RUNNER_ENVIRONMENT") == "github-hosted"
        and environment.get("RUNNER_OS") == "Windows"
        and environment.get("RUNNER_ARCH") == "X64"
    )

def fetch(url, target=None, token=None, expected=None):
    request = Request(url, headers={"User-Agent": "texzi-v061-outline"})
    if token:
        # Do not forward the repository token on a signed artifact redirect.
        request.add_unredirected_header("Authorization", "Bearer " + token)
        request.add_unredirected_header("X-GitHub-Api-Version", "2022-11-28")
    with urlopen(request, timeout=30) as source:
        data = source.read(72 * 1024 * 1024 + 1)
    require(len(data) <= 72 * 1024 * 1024, "asset size limit")
    if expected:
        require(digest(data) == expected, "unexpected asset SHA-256")
    if target is not None:
        target.write_bytes(data)
    return data

def safe_member(name):
    parts = name.replace("\\", "/").rstrip("/").split("/")
    return bool(parts) and all(p not in ("", ".", "..") and ":" not in p for p in parts)

def unpack_agent(root, receipt):
    archive = root / AGENT_NAME
    url = "https://github.com/vercel-labs/agent-desktop/releases/download/v1.3.1/" + AGENT_NAME
    fetch(url, archive, expected=AGENT_SHA)
    target = root / "agent"
    target.mkdir()
    with tarfile.open(archive, "r:gz") as bundle:
        entries = bundle.getmembers()
        require(all(safe_member(m.name) and (m.isfile() or m.isdir()) for m in entries),
                "unexpected Agent Desktop tar member")
        require(sum(m.size for m in entries) <= 32 * 1024 * 1024, "Agent Desktop expanded size")
        bundle.extractall(target, filter="data")
    found = list(target.rglob("agent-desktop.exe"))
    require(len(found) == 1, "Agent Desktop binary not unique")
    require(file_id(found[0])["sha256"] == AGENT_EXE, "Agent Desktop CLI mismatch")
    receipt["agent"] = {"archive": file_id(archive), "exe": file_id(found[0]),
                        "adjacentDlls": {p.name: file_id(p) for p in found[0].parent.glob("*.dll")}}
    return found[0]

def prepare_texzi(root, receipt, token):
    require(bool(token), "repository artifact token unavailable")
    base = f"https://api.github.com/repos/{REPO}/actions/artifacts/{ARTIFACT}"
    meta = json.loads(fetch(base, token=token))
    require(meta.get("id") == ARTIFACT and meta.get("workflow_run", {}).get("id") == RUN
            and meta.get("expired") is False, "fixed CI artifact unavailable or mismatched")
    archive = root / "texzi-portable.zip"
    wrapped = fetch(base + "/zip", token=token, expected=OUTER)
    package_name = f"texzi-{COMMIT[:7]}-win-x64.zip"
    outer = root / "texzi-ci.zip"
    outer.write_bytes(wrapped)
    with zipfile.ZipFile(outer) as bundle:
        require(sorted(bundle.namelist()) == sorted([package_name, "SHA256SUMS.txt"]), "outer members differ")
        require(PORTABLE in bundle.read("SHA256SUMS.txt").decode().casefold(),
                "outer checksum list mismatch")
        archive.write_bytes(bundle.read(package_name))
    require(file_id(archive)["sha256"] == PORTABLE, "portable archive mismatch")
    target = root / "texzi"
    target.mkdir()
    with zipfile.ZipFile(archive) as bundle:
        require(all(safe_member(m) for m in bundle.namelist()), "unexpected portable archive path")
        identity = dict(line.split("=", 1) for line in
                        bundle.read("build-identity.txt").decode().splitlines() if "=" in line)
        require(identity.get("commit") == COMMIT and identity.get("run") == str(RUN)
                and identity.get("attempt") == "1", "portable build identity mismatch")
        bundle.extractall(target)
    exe = target / "texzi-app.exe"
    require(file_id(exe)["sha256"] == TEXZI, "Texzi GUI mismatch")
    receipt["texzi"] = {"artifact": ARTIFACT, "run": RUN, "commit": COMMIT,
                        "outer": file_id(outer), "portable": file_id(archive), "exe": file_id(exe)}
    return exe


def bind_api(lib, symbol, result, *args):
    fn = getattr(lib, symbol)
    fn.restype, fn.argtypes = result, args
    return fn


class Session:
    """Only window ownership, creation time and process/window-station association."""
    def __init__(self):
        u, k = C.WinDLL("user32", use_last_error=True), C.WinDLL("kernel32", use_last_error=True)
        self.station = bind_api(u, "GetProcessWindowStation", W.HANDLE)
        self.desktop = bind_api(u, "GetThreadDesktop", W.HANDLE, W.DWORD)
        self.input_desktop = bind_api(u, "OpenInputDesktop", W.HANDLE, W.DWORD, W.BOOL, W.DWORD)
        self.close_desktop = bind_api(u, "CloseDesktop", W.BOOL, W.HANDLE)
        self.name = bind_api(u, "GetUserObjectInformationW", W.BOOL, W.HANDLE, C.c_int, W.LPVOID, W.DWORD, C.POINTER(W.DWORD))
        self.tid = bind_api(k, "GetCurrentThreadId", W.DWORD)
        self.sid = bind_api(k, "ProcessIdToSessionId", W.BOOL, W.DWORD, C.POINTER(W.DWORD))
        self.times = bind_api(k, "GetProcessTimes", W.BOOL, W.HANDLE, *([C.POINTER(W.FILETIME)] * 4))
        self.owner_window = bind_api(u, "GetWindow", W.HWND, W.HWND, W.UINT)
        self.owner = bind_api(u, "GetWindowThreadProcessId", W.DWORD, W.HWND, C.POINTER(W.DWORD))

    def object_name(self, handle):
        b, n = C.create_unicode_buffer(256), W.DWORD()
        require(handle and self.name(handle, 2, b, C.sizeof(b), C.byref(n)), "object name unavailable")
        return b.value

    def session_id(self, pid):
        n = W.DWORD()
        require(self.sid(pid, C.byref(n)) and n.value > 0, "noninteractive session")
        return n.value

    def check(self):
        station = self.object_name(self.station())
        active = self.input_desktop(0, False, 1)
        try:
            require(self.object_name(active).lower() == "default", "input desktop mismatch")
        finally:
            if active:
                self.close_desktop(active)
        desktop = self.object_name(self.desktop(self.tid()))
        require((station.lower(), desktop.lower()) == ("winsta0", "default"), "runner desktop mismatch")
        return self.session_id(os.getpid())

    def generation(self, process):
        ts = [W.FILETIME() for _ in range(4)]
        require(process.poll() is None and self.times(int(process._handle), *map(C.byref, ts)), "process handle lost")
        return (ts[0].dwHighDateTime << 32) | ts[0].dwLowDateTime


class Refused(Halt):
    def __init__(self, command, error, exit_code):
        def tag(value):
            return value if isinstance(value, str) and re.fullmatch(r"[A-Za-z0-9_-]{1,64}", value) else None
        message = error.get("message")
        text = message.lower() if isinstance(message, str) else ""
        categories = (("enumwindows", "enumeration"), ("element not available", "element_unavailable"),
                      ("access is denied", "access_denied"), ("max-depth", "depth_option"),
                      ("depth", "depth"), ("scope", "scope"), ("timeout", "timeout"),
                      ("timed out", "timeout"), ("not found", "not_found"),
                      ("automation", "automation"), ("serialize", "serialization"))
        detail = error.get("details") or {}
        disposition = error.get("disposition") or {}
        category = next((v for k,v in categories if k in text), "unclassified")
        if text == "private file dacl grants an untrusted principal":
            category = "private_file_dacl_rejected"
        self.report = {
            "code": tag(error.get("code")), "exit": exit_code,
            "messageType": type(message).__name__, "messageClass": category,
            "messageDigest": digest(text.encode()), "detailKind": tag(detail.get("kind")),
            "hresult": re.findall(r"0x[0-9a-f]{8}\b", text)[:2],
            "delivery": tag(disposition.get("delivery")), "retry": tag(disposition.get("retry")),
        }
        super().__init__(command + " refused (" + (self.report["code"] or "unknown") + ")")

    def safe_read_retry(self):
        return (self.report["delivery"] == "not_delivered" and self.report["retry"] == "safe"
                and self.report["messageClass"] != "private_file_dacl_rejected")


def guide_cli(exe, env, *args):
    permitted = {"status", "skills", "list-windows", "snapshot", "click", "expand", "close-app", "get", "set-value"}
    require(args[0] in permitted and "--headed" not in args, "command outside semantic scope")
    p = subprocess.run([str(exe), *args], env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=22)
    try:
        wire = json.loads(p.stdout)
    except ValueError:
        raise Halt("no JSON for " + args[0]) from None
    require(wire.get("version") == "2.6", "wire version mismatch")
    if args[0] == "snapshot":
        require(wire.get("command") == "snapshot", "snapshot wire mismatch")
    if p.returncode or wire.get("ok") is not True:
        raise Refused(args[0], wire.get("error") or {}, p.returncode)
    return wire["data"]


def walk(node):
    yield node
    for child in node.get("children", []):
        yield from walk(child)


def autoid(node):
    key = node.get("native_id")
    if isinstance(key, dict):
        return key.get("value") if key.get("kind") == "automation_id" else None
    return key


def visible(node):
    b = node.get("bounds") or {}
    return b.get("width", 0) > 0 and b.get("height", 0) > 0 and not {"disabled", "offscreen"}.intersection(node.get("states", []))


def evidence(root, name, data):
    (root / "evidence" / name).write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")


def prepare(root, record):
    import csv
    account = subprocess.check_output(["whoami", "/user", "/fo", "csv", "/nh"], text=True)
    sid = next(csv.reader(account.splitlines()))[-1]
    require(re.fullmatch(r"S-1-5-21-(?:\d+-){3}\d+", sid), "unexpected runner account type")
    record["runner"] = {"principalSHA256": digest(sid.encode()), "osBuild": sys.getwindowsversion().build,
                       "image": os.environ.get("ImageOS"), "imageVersion": os.environ.get("ImageVersion"),
                       "session": Session().check(), "station": "WinSta0", "desktop": "Default"}
    token = os.environ.pop("QA_ARTIFACT_TOKEN")
    api = "https://api.github.com/repos/" + REPO
    record["stage"] = "job-identity"
    jobs = json.loads(fetch(f"{api}/actions/runs/{os.environ['GITHUB_RUN_ID']}/jobs", token=token))["jobs"]
    require(len(jobs)==1 and jobs[0]["name"]=="outline" and jobs[0]["labels"]==["windows-2025"] and jobs[0]["head_sha"]==os.environ["GITHUB_SHA"], "GitHub job label or commit mismatch")
    record["runner"]["jobId"] = jobs[0]["id"]
    record["runner"]["labels"] = jobs[0]["labels"]
    record["stage"] = "official-source"
    run = json.loads(fetch(f"{api}/actions/runs/{RUN}", token=token))
    merge = json.loads(fetch(f"{api}/git/commits/{COMMIT}", token=token))
    require((run["head_sha"], run["run_attempt"], run["conclusion"]) == (HEAD, 1, "success"), "candidate run mismatch")
    require(merge["tree"]["sha"] == TREE and merge["parents"][-1]["sha"] == HEAD, "candidate tree mismatch")
    record["stage"] = "official-archive"
    prepare_texzi(root, record, token)
    record["stage"]="public-identity"
    import zipfile
    zpath=root/"texzi-04b0b2b-win-x64.zip"
    require(not zpath.exists(),"nonempty archive")
    fetch("https://github.com/AiurArtanis/texzi/releases/download/v0.6.0/"+zpath.name,zpath,expected=OLD_ZIP)
    target=root/"v060-public"
    target.mkdir()
    with zipfile.ZipFile(zpath) as z:
        require(len(z.namelist())==616 and len(set(n.casefold() for n in z.namelist()))==616 and all(safe_member(n) for n in z.namelist()) and not z.testzip(),"public zip")
        meta=dict(line.split("=",1) for line in z.read("build-identity.txt").decode().splitlines() if "=" in line)
        require(meta["commit"]=="04b0b2bb049516379dc36b86323de5b600a5e7ad" and meta["run"]=="48728207597" and meta["version"]=="0.6.0" and meta["attempt"]=="1","public source")
        z.extractall(target)
    public=target/"texzi-app.exe"
    require(file_id(public)["sha256"]==OLD_EXE,"public GUI")
    record["public"]={"commit":meta["commit"],"run":meta["run"],"zip":file_id(zpath),"exe":file_id(public)}
    record["stage"] = "tool-archive"
    unpack_agent(root, record)
    record["stage"] = "prepared"


def observe(root, rec):
    rich87=rec["case"] in ARMS
    require(rich87,"wrong recovery case")
    index=ARMS.index(rec["case"])
    rec.update(order=list(ARMS),ordinal=index+1,version=("public" if index else "r32"),officialArtifact=(None if index else ARTIFACT))
    desk = Session()
    session = desk.check()
    prep = json.loads((root / "evidence/prepare.json").read_bytes())
    require(prep["texzi"]["artifact"]==ARTIFACT and prep["texzi"]["exe"]["sha256"]==TEXZI and prep["stage"] == "prepared" and prep["runner"]["session"] == session, "different runner session")
    acl = json.loads((root/"evidence/acl.json").read_bytes())
    require(acl["ok"] and acl["rootProtected"] and acl["run"]==rec["run"] and len(acl["leaves"])==6,
            "private scratch qualification missing")
    private = (root/"private-observer").resolve(strict=True)
    require(private.parent == root.resolve(strict=True) and not (private.stat().st_file_attributes & 0x400),
            "private scratch changed")
    for i in range(index):
        other=json.loads((root/"evidence"/(ARMS[i]+".json")).read_bytes())
        require(other["case"]==ARMS[i] and other["ordinal"]==i+1 and other["order"]==rec["order"]
                and all(other[k]==rec[k] for k in ("workflowCommit","run","attempt","scope"))
                and other["identity"]["session"]==session and other["status"]=="passed"
                and other["stage"]=="saved-and-renamed" and other["output"]["exact"] and other["officialArtifact"]==ARTIFACT
                and other["naturalExit"] and other["returnCode"]==0 and other["emptyAfterExit"] and other["neighborsUnchanged"],"unclean first arm")
    binroot=root/("v060-public" if index else "texzi")
    app=binroot/("texzi-qa-"+uuid4().hex+".exe")
    shutil.copyfile(binroot/"texzi-app.exe",app)
    rec["executable"]=file_id(app)
    expected=OLD_EXE if index else TEXZI
    candidates = list((root / "agent").rglob("agent-desktop.exe"))
    require(len(candidates) == 1 and file_id(candidates[0])["sha256"] == AGENT_EXE and file_id(app)["sha256"] == expected, "executable identity")
    # No workflow tokens or runtime service credentials are passed to either child.
    keep = {"SYSTEMROOT","WINDIR","PATH","PATHEXT","COMSPEC","PROGRAMFILES","PROGRAMFILES(X86)","PROGRAMW6432","PROGRAMDATA","SYSTEMDRIVE","PROCESSOR_ARCHITECTURE","NUMBER_OF_PROCESSORS","USERNAME","USERDOMAIN"}
    env = {k:v for k,v in os.environ.items() if k.upper() in keep}
    for k in ("USERPROFILE","TEMP","APPDATA","LOCALAPPDATA","XDG_CONFIG_HOME","AGENT_DESKTOP_HOME"):
        target = private / k.lower()
        require(target.is_dir() and target.resolve(strict=True).parent == private and not (target.stat().st_file_attributes & 0x400),
                "private child not bound")
        env[k] = str(target)
    if rich87:
        for key in ("USERPROFILE","TEMP","APPDATA","LOCALAPPDATA","XDG_CONFIG_HOME","AGENT_DESKTOP_HOME"):
            target=Path(env[key])/rec["case"]
            target.mkdir()
            env[key]=str(target)
    env["TMP"] = env["TEMP"]
    env["DO_NOT_TRACK"] = "1"
    agent_path=candidates[0]
    ad = lambda *cmd: guide_cli(agent_path, env, *cmd)
    rec["stage"] = "desktop-guides"
    status = ad("status")
    require(status.get("version") == "1.3.1" and status["platform"] == "windows" and Path(status["state_root"]).resolve() == Path(env["AGENT_DESKTOP_HOME"]).resolve(), "status binding mismatch")
    require(status["permissions"]["accessibility"]["state"] == "granted" and "window" in status["supported_surfaces"], "accessibility unavailable")
    rec["guideDigests"] = {}
    for scope in ("desktop","platform"):
        content = ad("skills","get",scope)["content"]
        require("agent-desktop" in content, "guide missing")
        rec["guideDigests"][scope] = digest(content.encode())

    require(rec["guideDigests"]=={'desktop': 'ffce70ca3655952054941be5be43d2464715e7556746b76d9b346d53fe94e68a', 'platform': 'dcc401ef56df1b0f40540dd403869144ae05e19830a1ea84739b4de5af555102'},"unreviewed guide")
    def inventory():
        rows = ad("list-windows","--app", app.name)
        return rows.get("windows") if isinstance(rows,dict) else rows

    rec["stage"] = "empty-application-inventory"
    require(inventory() == [], "owned name already present or inventory unknown")
    import runpy
    runner=runpy.run_path(str(Path(__file__).with_name("qa_v061_87_run.py")))
    runner["run"](rec,private,app,env,desk,session,ad,inventory,require,walk,visible,autoid,file_id)


def main():
    require(os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("GITHUB_REF") == REF, "outside dedicated Actions ref")
    mode=sys.argv[1];require(mode in ("prepare",*ARMS) and os.environ["GITHUB_RUN_ATTEMPT"]=="1","unexpected arm or attempt")
    root=Path(os.environ["RUNNER_TEMP"])/"qa061-outline"
    if mode=="prepare": (root/"evidence").mkdir(parents=True)
    require(not (root/"evidence"/(mode+".json")).exists(),"arm already observed")
    rec={"case":mode,"run":os.environ["GITHUB_RUN_ID"],"attempt":os.environ["GITHUB_RUN_ATTEMPT"],"ref":REF,"workflowCommit":os.environ["GITHUB_SHA"],"status":"blocked","stage":mode}
    try:
        rec["scope"] = {"repository":os.environ.get("GITHUB_REPOSITORY")==REPO, "dispatch":os.environ.get("GITHUB_EVENT_NAME")=="workflow_dispatch",
                        "runnerEnvironment":os.environ.get("QA_RUNNER_ENVIRONMENT"),"os":os.environ.get("RUNNER_OS"),"arch":os.environ.get("RUNNER_ARCH"),
                        "imageOS":os.environ.get("ImageOS"),"imageVersion":os.environ.get("ImageVersion"),"build":sys.getwindowsversion().build}
        require(origin_guard(os.environ),"repo, event or hosted runner identity mismatch")
        require(sys.getwindowsversion().build==26100,"Windows build differs from Server 2025")
        require(os.environ.get("ImageVersion")=="20261207.335.1","image release differs from observed windows-2025-vs2026")
        (prepare if mode=="prepare" else observe)(root,rec)
        rec["status"]="passed"
        return 0
    except Exception as exc:
        if isinstance(exc,OSError):rec.update(errno=exc.errno,winerror=getattr(exc,"winerror",None))
        rec["stop"]=str(exc) if isinstance(exc,Halt) else type(exc).__name__
        return 2
    finally:
        evidence(root,mode+".json",rec)
        print(mode,rec["stage"],rec["status"],rec.get("stop",""))

if __name__=="__main__":
    sys.exit(main())
