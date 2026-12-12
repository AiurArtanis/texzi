"""R31 owned synthetic scenes on a GitHub-hosted Windows desktop. Semantic actions only."""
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
HEAD = "ef569e4038e7065ebb17e16a6788865b7df1918f"
TREE = "f7a10645083501233141102e15e100f7838fadbd"
COMMIT = "ba7e11384cce02568dee98896095bbb54d2c8f50"
RUN = 48985783779
ARTIFACT = 16622721529
OUTER = "c888abe1178a31f3fc59cd9e07b3dfdecceee382ba4129249a5687e985ceac4f"
PORTABLE = "bf06eb45fca5503008befe1fdf9923dd12bd0c1ea75e628b9050e2acdd4b2f52"
TEXZI = "98c853142f4cd2c406b6d28b0c7c4b6d46c0a94e94a94b1a2cdc134b9d332969"
AGENT_NAME = "agent-desktop-v1.3.1-x86_64-pc-windows-msvc.tar.gz"
AGENT_SHA = "6ee4b1e078f4e78792e79f16e32e4a78b9919464aa3c55629b7e27ed53a08c13"
AGENT_EXE = "a7ef5e539fb97287a35eb9ed49d3803b4d6bd705bc4106eb28617229f9be679e"

OLD_ZIP="b3b0c03815bb231f46fe7fef96113d83af986fd40f883d5a6b6e169e488dc3e8"
OLD_EXE="b1f5546160f1dd9c3e11a900580412b27981985d018f07cb17da06649cf6d9bc"
ARMS = ("v060-rich-1","r031-rich-1","r031-rich-2","v060-rich-2")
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
    permitted = {"status", "skills", "list-windows", "snapshot", "click", "expand", "close-app"}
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


def scroll_evidence(ad,check,snap,rec,body_only=False):
    ids = ("texzi.editor.outline.scroll","rich-editor-document-scroll")
    def surface(nodes, key):
        found = [n for n in nodes if autoid(n)==key and visible(n)]
        return found[0] if len(found)==1 else None

    def landmarks(container):
        if container is None: return {}
        result = {}
        rect = container.get("bounds") or {}
        for n in walk(container):
            name = n.get("name") or ""
            if not re.fullmatch(r"(?:H[123] )?(?:QA120 (?:Alpha|Beta|Gamma)|Chapter \d{2})",name):
                continue
            b = n.get("bounds") or {}
            if visible(n) and "y" in b and rect["y"] <= b["y"] < rect["y"]+rect["height"]:
                result.setdefault((n.get("role",""),name),[]).append(round(b["y"]-rect["y"],2))
        return {" ".join(k):v[0] for k,v in result.items() if len(v)==1}

    attempts=rec["independentScroll"]=[]
    for key,other in ([ids[::-1]] if body_only else [ids,ids[::-1]]):
        row={"target":key,"delivered":False,"targetMoved":None,"peerStable":None}
        attempts.append(row)
        nodes=snap("before-scroll-"+key)
        n,peer=surface(nodes,key),surface(nodes,other)
        if n is None or peer is None:
            row["stop"]="two unique visible scroll surfaces unavailable"
            break
        ref=n.get("ref_id") or ""
        if "Scroll" not in (n.get("available_actions") or []) or not re.fullmatch(r"@[^:]+:e\d+",ref):
            row["stop"]="scoped scroll capability unavailable"
            break
        before,peer_before=landmarks(n),landmarks(peer)
        row.update(ref=ref,before=before,peerBefore=peer_before, beforeBounds=n.get("bounds"))
        check()
        try:
            outcome=ad("scroll",ref,"--direction","down","--amount","2")
        except Refused as exc:
            row["error"]=exc.report
            break
        row["delivered"]=True
        if isinstance(outcome,dict):
            def extract(result):
                if not isinstance(result,dict): return
                disp=result.get("disposition")
                if isinstance(disp,dict):
                    row["disposition"]={k:v for k,v in disp.items() if k in ("delivery","retry","recovery") and isinstance(v,str)}
                for step in result.get("steps") or []:
                    if isinstance(step,dict) and step.get("label")=="ScrollPattern.Scroll":
                        row.setdefault("scrollSteps",[]).append({k:step.get(k) for k in ("label","outcome","verified","mechanism")})
                for k in ("result","action_result","action"):
                    if isinstance(result.get(k),dict): extract(result[k])
            extract(outcome)
            row["wireKeys"]=sorted(outcome)
        check()
        after=snap("after-scroll-"+key)
        current=surface(after,key)
        row["afterBounds"]=current.get("bounds") if current else None
        a,pa=landmarks(current),landmarks(surface(after,other))
        row.update(after=a,peerAfter=pa)
        common=a.keys() & before.keys()
        if common:
            row["targetMoved"]=any(a[k] < before[k]-.5 for k in common)
        if pa and peer_before:
            row["peerStable"]=pa==peer_before
        if row["peerStable"] is False: break


def observe(root, rec):
    rich87=rec["case"] in ARMS
    require(rich87,"wrong recovery case")
    index=ARMS.index(rec["case"])
    old=rec["case"].startswith("v060-")
    rec.update(order=list(ARMS),ordinal=index+1,version="v0.6.0" if old else "R31")
    rich_tabs=rec["case"] in ("rich-modern","rich-shelf","rich-drawer")
    icons=rec["case"]=="icons-light"
    spotlight=rec["case"]=="spotlight-dark"
    savecase=rec["case"]=="bookshelf-save"
    layout=rec["case"]=="layout-draft" or savecase
    r20=rec["case"] in ("r20-untitled","r20-split")
    same_groups=rec["case"]=="same-groups"
    face_case=rec["case"] in ("shortcut-custom","shortcut-default")
    panel_case=rec["case"]=="line-left"
    split_scan=rec["case"]=="scan-2000-split"
    scan_case=rec["case"].startswith("scan-")
    settings_case=rec["case"] in ("settings-empty","settings-split")
    omni = rec["case"].startswith("omni-")
    shelf_paths = rec["case"] in ("omni-shelf","omni-single")
    book = shelf_paths or rec["case"] in ("bookshelf-71","draft-115","scroll-121")
    desk = Session()
    session = desk.check()
    prep = json.loads((root / "evidence/prepare.json").read_bytes())
    require(prep["stage"] == "prepared" and prep["runner"]["session"] == session, "different runner session")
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
                and other["stage"] in ("saved-confirmed","saved-no-editor-focus")
                and other["returnCode"]==0 and other["naturalExit"] and other["processExited"] and other["emptyAfterExit"]
                and other["disk"]["exit"]==other["disk"]["stable"]==other["disk"]["afterSave"],"unclean prior arm")
    binroot=root/("v060-public" if old else "texzi")
    app=binroot/("texzi-qa-"+uuid4().hex+".exe")
    shutil.copyfile(binroot/"texzi-app.exe",app)
    rec["executable"]=file_id(app)
    expected=OLD_EXE if old else TEXZI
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
    if rich87 or omni or scan_case or settings_case or panel_case or face_case or same_groups or r20 or layout or icons or spotlight or rich_tabs or rec["case"]=="settings-peer" or rec["case"].startswith("blitz-") or rec["case"] in ("draft-115","tabs-117"):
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

    def inventory():
        rows = ad("list-windows","--app", app.name)
        return rows.get("windows") if isinstance(rows,dict) else rows

    rec["stage"] = "empty-application-inventory"
    require(inventory() == [], "owned name already present or inventory unknown")
    if rec["case"]=="status-compact":
        prior=json.loads((root/"evidence/status-eol.json").read_bytes())
        require(prior["case"]=="status-eol" and prior["workflowCommit"]==rec["workflowCommit"] and prior["attempt"]==rec["attempt"] and prior["run"]==rec["run"] and prior["identity"]["session"]==session and prior["naturalExit"] and prior["processExited"] and prior["processExit"]==0 and prior["inventoryEmpty"] and prior["originalFiles"]==prior["finalFiles"] and prior["initialIds"]==prior["finalIds"],"previous owner not retired cleanly")
    if rich87:
        import runpy
        runner=runpy.run_path(str(Path(__file__).with_name("qa_v061_87_run.py")))
        runner["run"](rec,private,app,env,desk,session,ad,inventory,require)
        return
    if rec["case"]=="settings-peer":
        import runpy
        peer=runpy.run_path(str(Path(__file__).with_name("qa_v061_settings_peer.py")))
        peer["run"](rec,root,private,env,app,session,desk,ad,require,walk,visible,autoid)
        require(all(x["natural"] and x["empty"] and x["fileUnchanged"] for x in rec["cleanup"].values()),"peer cleanup")
        return
    project = private / ("QA061-"+rec["case"] if omni or scan_case or settings_case or panel_case or face_case or same_groups or r20 or layout or icons or spotlight or rich_tabs or rec["case"].startswith("blitz-") or rec["case"] in ("draft-115","tabs-117") else "QA061");project.mkdir()
    if face_case:
        project=project/"QA127";project.mkdir()
        require(project.resolve(strict=True)==project and not project.lstat().st_file_attributes&0x400,"project alias")
    folder = project / "QA71-folder";folder.mkdir()
    guard = folder / "neighbor.md";guard.write_bytes(b"# QA Neighbor\n")
    doc = project / ("QA71.md" if layout else "QA118.md" if spotlight or icons else "QA23-right.md")
    # Target heading is visible near the top; footer has an independent source-coordinate label.
    lines = ["# QA120 Alpha","","## QA120 Beta","","### QA120 Gamma","","QA body.",""]
    doc.write_bytes(("\n".join(lines)+"\n"+"".join(f"# Chapter {i:02d}\n\nQA text.\n\n" for i in range(1,37))).encode())
    def wide(path):
        b = ("\\\\?\\"+str(path)).encode("utf-16-le")
        return [int.from_bytes(b[i:i+2],"little") for i in range(0,len(b),2)]
    config = Path(env["APPDATA"]) / "texzi";recovery = config / "recovery";recovery.mkdir(parents=True)
    seed = {"version":1,"folder":wide(project),"sidebar":True,"sidebar_width":228,
            "placement":{"mode":"normal","bounds":{"origin":{"x":32,"y":32},"size":{"width":960,"height":640}}},
            "active":21,"tabs":[{"id":21,"path":wide(doc),"blank":None,"draft":None,
            "view":{"rich":True,"wrap":None,"tabs":None,"selection":[[[0,0]],0],"scroll":None}}],"split":None}
    if face_case:
        doc.write_bytes(b"# QA127\n\nShortcut registration only.\n")
        seed["sidebar"]=False
    if rec["case"]=="goto-23":
        doc.write_bytes(b"# A\n\nchild\n\n# B\n\nend\n")
        seed["sidebar"]=False
    if layout:
        first,=seed["tabs"]
        first["id"]=1
        first["view"]["rich"]=False
        draft=dict(first,id=2,path=None,draft={"text":"QA71draft","encoding":"utf-8","bom":False,"eol":"LF","disk_sha256":None},
                   view=dict(first["view"],selection=[[[9,9]],0]))
        seed.update(active=2,sidebar=False,tabs=[first,draft])
        if savecase:
            profile=Path(env["USERPROFILE"])
            names=("Desktop","Documents","Downloads","Pictures","Music","Videos")
            def owned_dir(path):
                require(path.is_dir() and not path.lstat().st_file_attributes&0x400 and path.resolve(strict=True)==path,"private directory alias")
                return path.stat().st_ino
            require(profile==private/"userprofile"/rec["case"] and private.parent==root and all(owned_dir(p) for p in (root,private,profile.parent,profile)),"unbound profile")
            require(not any(profile.iterdir()),"profile already in use")
            dirs={}
            for name in names:
                child=profile/name
                child.mkdir()
                dirs[name]=owned_dir(child)
                require(dirs[name] and not any(child.iterdir()),"child not fresh")
            require(len(set(dirs.values()))==len(names),"aliased profile child")
            rec["profile"]={"directEmpty":list(dirs),"protectedRoot":acl["rootProtected"],"private":True}
    if rich_tabs:
        import runpy
        suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_rich_tabs.py")))
        rec["anchors"]=suite["seed_views"](project,seed,wide)
        seed["sidebar"]=rec["case"]=="rich-shelf"
        if rec["case"]=="rich-drawer":seed["placement"]["bounds"]["size"]["width"]=422
        doc=project/"QA117-A.md"
        second_doc=project/"QA117-B.md"
    if r20:
        seed.update(sidebar=False)
        if rec["case"]=="r20-untitled":seed.update(tabs=[],active=0,split=None)
        else:seed["placement"]["bounds"]["size"]["width"]=702
    if same_groups:
        import runpy
        group_suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_same_groups.py")))
        group_suite["stage"](doc,seed,rec)
    if panel_case:
        import runpy
        panel_suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_scoped_views.py" if rec["case"]=="outline-wide-pair" else "qa_v061_lineonly.py")))
        second_doc=panel_suite["stage"](doc,seed,rec,wide)
    if scan_case:
        import runpy
        scan_suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_scan.py")))
        doc,zone=scan_suite["stage"](private,project,seed,wide,int(rec["case"].split("-")[1]))
        if split_scan:
            split_suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_scan_split.py")))
            second_doc=split_suite["split_stage"](doc,project,wide,seed,rec)
        def scan_files():
            leaves=list(zone.iterdir())
            require(all(f.is_file() and (f.stat().st_file_attributes & 0x400)==0 and f.read_bytes()==b"q\n" for f in leaves),"unexpected scratch member")
            return {"count":len(leaves),"namesSHA256":digest("\n".join(sorted(f.name for f in leaves)).encode()),"bodySHA256":digest(b"q\n")}
        rec["scanRootBefore"]=scan_files()
        require(rec["scanRootBefore"]["count"]==int(rec["case"].split("-")[1]),"wrong seed size")
    if settings_case:
        if rec["case"]=="settings-empty":
            seed.update(tabs=[],active=0,split=None)
        else:
            import runpy
            seed_root=project/"source-pair"
            seed_module=runpy.run_path(str(Path(__file__).with_name("qa_v061_tabs_seed.py")))
            rec["sourceGoldens"]=seed_module["stage"](seed_root)
            seed=json.loads((seed_root/"recovery-input.json").read_bytes())
            for tab,tag,y in zip(seed["tabs"],"AB",(1080,565)):
                offset=rec["sourceGoldens"][tag]["sourceByte"]
                tab["view"].update(selection=[[[offset,offset]],0],scroll=[0.0,float(y)])
            seed.update(folder=wide(project),active=21,split={"id":22,"down":False,"active":True,"view":seed["tabs"][1]["view"]})
            doc=seed_root/"QA117-A.md";second_doc=seed_root/"QA117-B.md"
    if omni:
        import runpy
        omni_suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_omnibar.py")))
        if shelf_paths:
            shelf_suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_bookshelf_path.py")))
            doc,second_doc=shelf_suite["stage"](private,project,seed,wide,omni_suite["stage"],rec["case"]=="omni-single")
        else:
            rec["requestedWidth"]=int(rec["case"].split("-")[1])
            doc,second_doc=omni_suite["stage"](private,project,seed,wide,rec["requestedWidth"])
    if rec["case"]=="tabs-117":
        import runpy
        seed_root=private/"qa117-sources"
        seed_module=runpy.run_path(str(Path(__file__).with_name("qa_v061_tabs_seed.py")))
        rec["sourceGoldens"]=seed_module["stage"](seed_root)
        seed=json.loads((seed_root/"recovery-input.json").read_bytes())
        rec["storedSourceViews"]={}
        for tab,tag,y in zip(seed["tabs"],"AB",(1080,565)):
            offset=rec["sourceGoldens"][tag]["sourceByte"]
            tab["view"].update(selection=[[[offset,offset]],0],scroll=[0.0,float(y)])
            rec["storedSourceViews"][tag]={"sourceByte":offset,"requestedScrollY":y}
        doc=seed_root/rec["sourceGoldens"]["A"]["file"]
        second_doc=seed_root/rec["sourceGoldens"]["B"]["file"]
    if rec["case"]=="draft-115":
        body="#C\n\n"+doc.read_text("utf8")
        seed["active"]=1
        seed["tabs"]=[dict(seed["tabs"][0],id=1,path=None,draft={"text":body,"encoding":"utf-8","bom":False,"eol":"LF","disk_sha256":None})]
        rec["draftFixture"]={"sha256":digest(body.encode()),"firstLine":"#C","expectedBadge":"草稿"}
    # Same profile directory for all app resolution mechanisms as in the original fixture.
    for key in ("LOCALAPPDATA","XDG_CONFIG_HOME"):
        env[key]=env["APPDATA"]
    if savecase:
        require(not any(recovery.iterdir()) and set(config.iterdir())=={recovery},"nonempty config")
    (recovery/"95711.json").write_text(json.dumps(seed),encoding="utf-8")
    (config/"settings.json").write_text(json.dumps({"version":1,"user":{"files.autoSave":"off","updates.checkOnStartup":False,"editor.lineNumbers":True,"workbench.layout":"bookshelf" if book or layout or rec["case"] in ("rich-shelf","rich-drawer","status-compact") else "modern","appearance.theme":"dark" if rec["case"] in ("blitz-dark","spotlight-dark","scan-2000") else "light","editor.minimap":rec.get("configuredSide","right")},"folders":{}}),encoding="utf-8")
    if face_case:
        path=config/"settings.json"
        base=json.loads(path.read_bytes())
        rec["baseSHA"]=digest(path.read_bytes())
        base["user"]["blitz.globalShortcut"]={"shortcut-custom":"Ctrl+Alt+F9","shortcut-default":"meta+b"}[rec["case"]]
        path.write_text(json.dumps(base),encoding="utf-8")
        require(json.loads(path.read_bytes())==base,"wrong private settings")
        rec["settings"]=base
        rec["settingsBefore"]=file_id(path)
    files = [doc, guard] if (not omni or rec["case"]=="omni-single") and not rich_tabs and not split_scan and not panel_case and rec["case"] not in ("tabs-117","settings-split") else [doc, second_doc, guard]
    if rich_tabs:
        rec["configuration"]=json.loads((config/"settings.json").read_bytes())
        rec["seedSidebar"]=seed["sidebar"]
        if rec["case"]=="rich-shelf":
            prior=json.loads((root/"evidence/rich-modern.json").read_bytes())
            require(prior["run"]==rec["run"] and prior["workflowCommit"]==rec["workflowCommit"] and prior["naturalExit"] and prior["inventoryEmpty"],"prior process not retired")
    original = [file_id(p) for p in files]
    rec["originalFiles"]=original
    if panel_case:rec["firstIDs"]=panel_suite["files"](files)
    if rec["case"]=="shortcut-default":
        prior=json.loads((root/"evidence/shortcut-custom.json").read_bytes())
        require(prior["workflowCommit"]==rec["workflowCommit"] and prior["run"]==rec["run"] and prior["attempt"]==rec["attempt"] and prior["naturalExit"] and prior["processExited"] and prior["inventoryEmpty"] and prior["exitCode"]==0,"prior owner not retired")
        require(prior["baseSHA"]==rec["baseSHA"] and prior["originalFiles"]==original and prior["identity"]["session"]==session,"pair changed")
    if rec["case"]=="rich-drawer":
        for k in ("rich-modern",):
            sibling=json.loads((root/"evidence"/(k+".json")).read_bytes())
            require(sibling["run"]==rec["run"] and sibling["workflowCommit"]==rec["workflowCommit"] and sibling["naturalExit"] and sibling["processExited"] and sibling["inventoryEmpty"],"previous owner retained")
    rec["stage"]="launch"
    proc=subprocess.Popen([str(app)],cwd=app.parent,env=env,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    bound=False
    try:
        tick=desk.generation(proc)
        instance=f"windows-proc-v1:{tick//10_000_000}:{tick%10_000_000}"
        require(desk.session_id(proc.pid)==session,"guest process session mismatch")
        if rec["case"]=="shortcut-default":
            require(tick>prior["identity"]["creationFiletime"] and proc.pid!=prior["identity"]["pid"],"not two distinct instances")
        rec["stage"]="window-binding"
        def row():
            matches=inventory()
            require(isinstance(matches,list),"invalid inventory")
            if not matches:return None
            require(len(matches)==1 and matches[0].get("pid")==proc.pid and matches[0].get("process_instance")==instance,"nonunique generation")
            return matches[0]
        limit=time.monotonic()+28
        while time.monotonic()<limit:
            r=row()
            if r and r.get("visible"):
                actual=r.get("title","")
                if panel_case:
                    if actual==second_doc.name+" — "+project.name+" — texzi":break
                elif split_scan:
                    if actual==doc.name+" — "+zone.name+" — texzi":break
                elif rich_tabs:
                    if actual==doc.name+" — texzi":break
                elif spotlight or icons or face_case:
                    if actual==doc.name+" — "+project.name+" — texzi":break
                elif layout:
                    if actual=="● 未命名-1 — "+project.name+" — texzi":break
                elif rec["case"]=="r20-untitled":
                    if actual in ("未命名-1 — "+project.name+" — texzi","未命名-2 — "+project.name+" — texzi"):break
                elif settings_case:
                    label="未命名-1" if rec["case"]=="settings-empty" else "QA117-B.md"
                    if actual==label+" — "+project.name+" — texzi": break
                elif rec["case"]=="draft-115":
                    if actual in ("未命名-1 — QA061-draft-115 — texzi","● 未命名-1 — QA061-draft-115 — texzi"): break
                elif doc.name in actual: break
            time.sleep(.3)
        else: raise Halt("no owned window with synthetic document title")
        wid=r["id"];title=r["title"]
        require(re.fullmatch(r"w-\d+",wid),"invalid window id")
        hwnd=int(wid[2:])
        allow_settings_title=False
        def title_matches(actual):
            if face_case:
                return actual==doc.name+" — "+project.name+" — texzi" or (allow_settings_title and actual=="设置 — "+project.name+" — texzi")
            if shelf_paths:return actual==title or (second_doc is not None and actual==title.replace(doc.name,second_doc.name,1))
            if rich_tabs:return actual in (title,"QA117-B.md — texzi")
            if savecase:return actual in (title,"QA115-saved.txt — "+project.name+" — texzi")
            if layout:return actual==title
            return actual==title or ((settings_case or face_case or same_groups or r20) and allow_settings_title and actual=="设置 — "+project.name+" — texzi") or ((omni or rec["case"]=="tabs-117") and actual==title.replace(doc.name,second_doc.name,1)) or (allow_settings_title and actual=="设置 — QA061 — texzi")
        def check():
            r=row()
            pid=W.DWORD()
            if face_case:
                # Never inspect a second image or expand the permitted title set.
                proof={"stage":rec["stage"],"found":r is not None,"sameHWND":bool(r and r["id"]==wid),
                    "sameFiletime":desk.generation(proc)==tick,"sameSession":desk.check()==session,
                    "samePid":bool(r and r["pid"]==proc.pid),"sameInstance":bool(r and r["process_instance"]==instance)}
                rec.setdefault("bindingChecks",[]).append(proof)
                require(all(proof.values()),"missing or different owner")
                proof.update(original=r["title"]==title,settings=r["title"]=="设置 — "+project.name+" — texzi",visible=r.get("visible") is True)
                require(proof["visible"] and title_matches(r["title"]),"unexpected title or visibility")
            else:
                require(r and r["id"]==wid and title_matches(r["title"]) and desk.generation(proc)==tick and desk.check()==session,"owned generation changed")
            tid=desk.owner(hwnd,C.byref(pid))
            require(tid and pid.value==proc.pid and desk.object_name(desk.desktop(tid)).lower()=="default","window owner changed")
            if face_case:proof.update(nativeOwner=True,defaultDesktop=True)
        check();bound=True
        require(desk.check()==desk.session_id(proc.pid)==session and row()["is_focused"],"changed session or inactive")
        rec["identity"]={"pid":proc.pid,"creationFiletime":tick,"window":wid,"session":session,"titleDigest":digest(title.encode()),"uniqueImage":app.name}
        readers = ((False, 48),)
        selected_reader = None

        def snap(label):
            nonlocal selected_reader
            modes = readers if selected_reader is None else (selected_reader,)
            for index, (include_app, depth) in enumerate(modes):
                check()
                attempt = {"label": label, "appFilter": include_app, "depth": depth, "beforeBound": True}
                rec.setdefault("reads", []).append(attempt)
                args = ["snapshot"]
                if include_app:
                    args += ["--app", app.name]
                args += ["--window-id", wid, "--include-bounds", "--max-depth", str(depth)]
                try:
                    data = ad(*args)
                except Refused as exc:
                    attempt["error"] = exc.report
                    state = Path(env["AGENT_DESKTOP_HOME"])
                    attempt["privateState"] = {"storeLockExists":(state/"refstore.lock").is_file(),
                                               "snapshotsDirExists":(state/"snapshots").is_dir()}
                    check()
                    attempt["afterBound"] = True
                    if index+1 < len(modes) and exc.safe_read_retry():
                        continue
                    raise
                check()
                attempt.update(afterBound=True, complete=data.get("complete") is True,
                               sameWindow=(data.get("window") or {}).get("id")==wid,
                               sameTitle=title_matches((data.get("tree") or {}).get("name")))
                require(attempt["complete"] and attempt["sameWindow"] and attempt["sameTitle"] and data["app"].casefold()==app.name.casefold(),
                        "incomplete or different snapshot")
                selected_reader = (include_app, depth)
                break
            nodes=list(walk(data["tree"]))
            sid=data["snapshot_id"]
            require(isinstance(sid,str) and sid and all(re.fullmatch("@"+re.escape(sid)+r":e\d+",n["ref_id"]) for n in nodes if n.get("ref_id")),"mixed snapshot references")
            attempt["snapshot"]=sid
            def safe(n):
                name=n.get("name") or ""
                return (name in ("#C","草稿","切换到现代布局","QA117-A.md（已保存）","QA117-B.md（已保存）") or "QA71-folder" in name or "neighbor.md" in name or "QA120-outline.md" in name or name in ("转到行与列","目标行号或行:列","转到指定行列","行号超出文档","设置","设置标签","关闭设置标签","切换到现代布局","切换到书架布局")) or name in ("文档大纲","关闭文档大纲","H1 QA120 Alpha","H2 QA120 Beta","H3 QA120 Gamma","在 QA71-folder 中新建文件") or bool(re.fullmatch(r"转到行与列，当前第 \d+ 行第 \d+ 列，快捷键 Ctrl\+G",name)) or autoid(n) in ("texzi.editor.outline.scroll","rich-editor-document-scroll")
            rec.setdefault("snapshots",{})[label]=[{"name":n.get("name") if safe(n) else None,"id":autoid(n),"role":n.get("role"),"actions":n.get("available_actions"),"states":n.get("states"),"bounds":n.get("bounds"),"ref":n.get("ref_id")} for n in nodes if safe(n)]
            return nodes
        def invoke(nodes,name,roles=("button",),action="click"):
            found=[n for n in nodes if n.get("role") in roles and n.get("name")==name and visible(n)]
            require(len(found)==1,"missing or nonunique "+name)
            n=found[0];ref=n.get("ref_id")
            require(action in ("click","expand") and action.title() in (n.get("available_actions") or []) and isinstance(ref,str) and re.fullmatch(r"@[^:]+:e\d+",ref),"no unique scoped click for "+name)
            check()
            rec.setdefault("actions",[]).append({"name":name,"role":n["role"],"action":action,"ref":ref,"attempts":1,"returned":False})
            try:
                reply=ad(action,ref)
                rec["actions"][-1]["disposition"]=reply.get("disposition")
            except Refused as exc:
                rec["actions"][-1]["error"] = exc.report
                raise
            rec["actions"][-1]["returned"]=True
            if face_case and name=="设置":
                rec["stage"]="await-tab"
                time.sleep(.55)
            check()
        def position(nodes):
            return [n.get("name") for n in nodes if n.get("role")=="button" and re.fullmatch(r"转到行与列，当前第 \d+ 行第 \d+ 列，快捷键 Ctrl\+G",n.get("name") or "")]
        if rich_tabs:
            suite["observe"](rec,snap,invoke,visible,ad,check,require,root,private,app,wid,autoid,walk,Refused,hwnd)
        elif icons:
            import runpy
            suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_icons_light.py")))
            suite["observe"](rec,snap,invoke,visible,ad,check,require,root,private,app,wid,row,autoid,doc,files,file_id,Refused)
        elif spotlight:
            import runpy
            suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_spotlight_dark.py")))
            suite["observe"](rec,snap,invoke,visible,ad,check,require,root,private,app,wid,row,autoid,doc,files,file_id,Refused)
        elif savecase:
            import runpy
            suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_bookshelf_save.py")))
            def native(key):
                pid=W.DWORD()
                tid=desk.owner(int(key[2:]),C.byref(pid))
                require(desk.generation(proc)==tick and desk.check()==session and tid and pid.value==proc.pid and
                        desk.object_name(desk.desktop(tid)).lower()=="default","native generation changed")
                require(desk.session_id(proc.pid)==session,"process session changed")
                return tid
            suite["observe"](rec,snap,invoke,visible,ad,check,require,root,private,app,wid,autoid,walk,project,folder,doc,guard,file_id,proc,instance,inventory,native,lambda key:desk.owner_window(key,4),title,profile,dirs)
        elif layout:
            import runpy
            suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_layout_draft.py")))
            suite["observe"](rec,snap,invoke,visible,ad,check,require,root,private,app,wid,row,autoid,project,files,file_id,Refused)
        elif r20:
            import runpy
            allow_settings_title=rec["case"]=="r20-untitled"
            suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_r20.py")))
            suite["observe"](rec,snap,invoke,visible,ad,check,require,root,private,app,wid,row)
        elif same_groups:
            allow_settings_title=True
            group_suite["observe"](rec,snap,invoke,position,check,visible,walk,autoid,require,ad,app,wid,root,private,doc,row)
        elif face_case:
            import runpy
            allow_settings_title=True
            faces=runpy.run_path(str(Path(__file__).with_name("qa_v061_settings_face.py")))
            faces["observe"](rec,snap,invoke,visible,check,ad,app,wid,root,private,row,require)
        elif panel_case:
            panel_suite["observe"](rec,snap,ad,check,row,visible,require,root,private,app,hwnd,wid,files,walk)
        elif split_scan:
            split_suite["observe"](rec,snap,invoke,visible,require,autoid,ad,check,root,private,app,wid,row,position)
        elif scan_case:
            scan_suite["observe"](rec,snap,invoke,visible,require,autoid,ad,check,root,private,app,wid,zone)
        elif settings_case:
            import runpy
            allow_settings_title=True
            suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_settings_scopes.py")))
            suite["observe"](rec,snap,invoke,visible,require,walk,ad,check,root,private,app,wid)
        elif shelf_paths:
            shelf_suite["observe"](ad,check,snap,invoke,visible,walk,require,rec,root,private,project,doc,second_doc,wid,app,row)
        elif omni:
            rec["stage"]="omnibar-client-and-snapshots"
            omni_suite["observe"](ad,check,snap,invoke,visible,autoid,walk,require,rec,root,private,project,doc,second_doc,hwnd,wid,app,row)
        elif rec["case"].startswith("blitz-"):
            import runpy
            module=runpy.run_path(str(Path(__file__).with_name("qa_v061_inner_modes.py")))
            module["run"](ad,check,snap,inventory,walk,visible,autoid,require,desk,proc,app,root,private,wid,title,instance,tick,session,rec)
        elif rec["case"] in ("goto-23","tabs-117"):
            import runpy
            module=runpy.run_path(str(Path(__file__).with_name("qa_v061_goto.py")))
            def capture_frame(label,bounds):
                require(label in ("before","folded","expanded","source","invalid","A-before","B-before","A-after","B-after"),"unknown frame")
                filename=label+"-owned-window.png"
                import struct
                check()
                binding = row()
                require(binding["id"]==wid and binding["process_instance"]==instance, "capture binding changed")
                target = private/filename
                require(not target.exists(), "capture destination not fresh")
                record={"window":wid,"dialogBounds":bounds,"windowBounds":binding.get("bounds")}
                try:
                    data=ad("screenshot","--app",app.name,"--window-id",wid,str(target))
                except (Halt,subprocess.SubprocessError) as exc:
                    record["error"]=getattr(exc,"report",{"class":type(exc).__name__})
                    check()
                    return record
                check()
                raw=target.read_bytes()
                require(data.get("format")=="png" and raw[:8]==b"\x89PNG\r\n\x1a\n" and
                        tuple(struct.unpack(">II",raw[16:24]))==(data.get("width"),data.get("height")),
                        "owned screenshot metadata mismatch")
                record.update(bytes=len(raw),sha256=digest(raw),width=data["width"],height=data["height"],
                              scale=data.get("scale_factor"))
                (root/"evidence"/filename).write_bytes(raw)
                return record
            if rec["case"]=="tabs-117":
                suite=runpy.run_path(str(Path(__file__).with_name("qa_v061_tabs.py")))
                suite["run"](ad,snap,check,invoke,position,walk,visible,require,capture_frame,rec)
            else:
                module["observe_goto"](ad,check,snap,invoke,position,walk,visible,require,doc,rec,capture_frame,autoid,root)
        elif rec["case"]=="draft-115":
            ns=snap("draft-title")
            rec["draftLabels"]={}
            for name in ("#C","草稿","切换到现代布局"):
                rec["draftLabels"][name]=[{"role":n["role"],"bounds":n["bounds"]} for n in ns if n.get("name")==name and visible(n)]
            require(all(rec["draftLabels"].values()),"draft title, badge or bookshelf layout unavailable")
            rec["stage"]="draft-title-read"
            scroll_evidence(ad,check,snap,rec,body_only=True)
        elif rec["case"]=="scroll-121":
            ns=snap("wide-owned-outline")
            ids=("texzi.editor.outline.scroll","rich-editor-document-scroll")
            if not any(autoid(n) in ("texzi.editor.accessory.surface",ids[0]) for n in ns):
                invoke(ns,"文档大纲")
            for i in range(8):
                ns=snap("wide-scroll-ready-"+str(i))
                if all(len([n for n in ns if autoid(n)==k and visible(n)])==1 for k in ids): break
                time.sleep(.25)
            require(all(len([n for n in ns if autoid(n)==k and visible(n)])==1 for k in ids),"two bound wide-document scroll surfaces unavailable")
            rec["stage"]="outline-then-document-scroll"
            scroll_evidence(ad,check,snap,rec)
        elif book:
            import runpy
            suite = runpy.run_path(str(Path(__file__).with_name("qa_v061_bookshelf.py")))
            def native_check(key):
                pid = W.DWORD()
                tid = desk.owner(int(key[2:]), C.byref(pid))
                require(desk.generation(proc)==tick and desk.check()==session and tid and pid.value==proc.pid and
                        desk.object_name(desk.desktop(tid)).lower()=="default", "native generation changed")
            title = suite["bookshelf"](ad, snap, inventory, check, native_check, lambda hwnd:desk.owner_window(hwnd,4),
                                       proc, instance, wid, title, folder, guard, rec, walk, autoid, visible, require, file_id)
            if not rec.get("created"):
                rec["stage"]="body-scroll-readback"
                scroll_evidence(ad,check,snap,rec,body_only=True)
                allow_settings_title=True
                def buttons(nodes,label):
                    return [n for n in nodes if n.get("role")=="button" and n.get("name")==label and visible(n)]
                rec["settingsLayouts"]=[]
                for layout, switch in (("bookshelf","切换到现代布局"),("modern","切换到书架布局")):
                    rec["stage"]=layout+"-settings"
                    nodes=snap(layout+"-frame")
                    state={"layout":layout,"layoutControl":len(buttons(nodes,switch)), "opened":False}
                    rec["settingsLayouts"].append(state)
                    if len(buttons(nodes,switch))!=1 or len(buttons(nodes,"设置"))!=1 or buttons(nodes,"设置标签"):
                        state["stop"]="missing unique layout, settings launcher or initial tab state"
                        break
                    invoke(nodes,"设置")
                    nodes=snap(layout+"-open")
                    state["opened"]=len(buttons(nodes,"设置标签"))==len(buttons(nodes,"关闭设置标签"))==len(buttons(nodes,switch))==1
                    if not state["opened"]: break
                    invoke(nodes,"设置")
                    nodes=snap(layout+"-repeat")
                    state["afterRepeat"]=len(buttons(nodes,"设置标签"))
                    if state["afterRepeat"]!=1 or len(buttons(nodes,"关闭设置标签"))!=1: break
                    invoke(nodes,"关闭设置标签")
                    nodes=snap(layout+"-closed")
                    state["closed"]=not buttons(nodes,"设置标签") and len(buttons(nodes,switch))==1
                    if not state["closed"]: break
                    if layout=="bookshelf": invoke(nodes,switch)
                rec["stage"]="scoped-followup-complete"
        else:
            rec["stage"]="outline-open"
            nodes=snap("initial")
            mounted_ids = {"texzi.editor.accessory.surface","texzi.editor.outline.scroll"}
            if not any(autoid(n) in mounted_ids for n in nodes) and not any(n.get("name")=="H3 QA120 Gamma" for n in nodes):
                invoke(nodes,"文档大纲")
            for i in range(5):
                if any(n.get("name")=="H3 QA120 Gamma" and visible(n) for n in nodes): break
                time.sleep(.35)
                nodes=snap("outline-ready-"+str(i))
            require(all(len([n for n in nodes if n.get("name")==label and visible(n)])==1 for label in ("H1 QA120 Alpha","H2 QA120 Beta","H3 QA120 Gamma")),"nested outline not visible and unique")
            rec["stage"]="starting-caret"
            old=position(nodes);require(len(old)==1,"initial caret not accessible")
            rec["initialCaret"]=old[0]
            goal="转到行与列，当前第 5 行第 5 列，快捷键 Ctrl+G"
            require(old[0]!=goal,"caret already on target")
            rec["stage"]="nested-heading-invoke"
            invoke(nodes,"H3 QA120 Gamma")
            rec["stage"]="source-caret-readback"
            for i in range(4):
                after=snap("after-"+str(i));pos=position(after)
                if pos==[goal]:break
                time.sleep(.35)
            rec["finalCaret"]=pos
            require(pos==[goal],"source caret differs from 5:5")
            rec["stage"]="nested-heading-position-confirmed"
            scroll_evidence(ad,check,snap,rec)
    finally:
        if (not savecase or rec["stage"]=="saved-and-renamed") and bound and proc.poll() is None:
            try:
                check()
                ad("close-app",app.name)
                proc.wait(8)
            except (Halt,subprocess.SubprocessError):
                pass
        rec["naturalExit"]=proc.poll()==0
        if proc.poll() is None:
            proc.terminate();proc.wait(6)
        rec["processExited"]=proc.poll() is not None
        rec["processExit"]=proc.returncode
        if layout:
            rec["onlyOriginalFiles"]=sorted(project.rglob("*"))==sorted([doc,folder,guard])
            if savecase:
                out=folder/"QA115-saved.txt"
                rec["finalOutput"]={"present":out.is_file(),"expectedOnly":set(project.rglob("*"))=={doc,folder,guard,out}}
                if out.is_file() and not out.lstat().st_file_attributes&0x400 and out.resolve()==out:rec["finalOutput"].update(file_id(out))
            if rec["naturalExit"]:
                for item in recovery.glob("*.json"):
                    value=json.loads(item.read_bytes())
                    if value.get("folder")==seed["folder"]:
                        rec.setdefault("restored",[]).append({"active":value.get("active"),"tabs":[{"id":t["id"],"noPath":t.get("path") is None,"matchesFile":t.get("path")==wide(doc),"matchesOutput":savecase and t.get("path")==wide(out),"bodySHA":digest((t.get("draft") or {}).get("text","").encode("utf8")),"rich":t["view"]["rich"]} for t in value["tabs"]]})
        if rich_tabs or panel_case:rec["inventoryEmpty"]=inventory()==[]
        if rich_tabs and rec["naturalExit"]:
            for item in recovery.glob("*.json"):
                value=json.loads(item.read_bytes())
                if [t.get("path") for t in value.get("tabs",[])]==[wide(doc),wide(second_doc)]:
                    rec.setdefault("restored",[]).append({"active":value["active"],"tabs":[{"id":t["id"],"view":t["view"]} for t in value["tabs"]]})
        if panel_case:
            rec["lastIDs"]=panel_suite["files"](files)
            require(rec["lastIDs"]==rec["firstIDs"] and sorted(project.rglob("*"))==sorted([doc,second_doc,folder,guard]),"fixture identity or contents changed")
            if rec["naturalExit"]:
                for item in recovery.glob("*.json"):
                    val=json.loads(item.read_bytes())
                    if val.get("folder")!=seed["folder"]:continue
                    sp=val.get("split") or {}
                    rec.setdefault("recoveries",[]).append(dict(active=val.get("active"),split={k:sp.get(k) for k in ("id","active","down","view")},tabs=[dict(id=t["id"],pathBound=t["path"]==wide(second_doc if t["id"]==21 else doc),view=t["view"]) for t in val.get("tabs",[])]))
        if split_scan and rec["naturalExit"]:
            for file in recovery.glob("*.json"):
                actual=json.loads(file.read_bytes())
                if actual.get("folder")==seed["folder"]:
                    rec.setdefault("sessionEnd",[]).append({"active":actual["active"],"split":actual.get("split"),"tabs":[{"id":t["id"],"view":t["view"]} for t in actual["tabs"]]})
        if scan_case: rec["scanRootAfter"]=scan_files()
        if face_case:
            rec.update(exitObserved=proc.poll(),afterCloseEmpty=inventory()==[])
        rec["finalFiles"]=[file_id(p) for p in files]
        require(original==rec["finalFiles"],"fixture bytes changed")
    if face_case:
        rec["settingsAfter"]=file_id(config/"settings.json")
        rec["exitCode"]=proc.poll()
        rec["inventoryEmpty"]=inventory()==[]
        require(rec["inventoryEmpty"] and rec["settingsBefore"]==rec["settingsAfter"],"settings or owner state changed")
    require(rec["naturalExit"] and rec["inventoryEmpty"],"normal window close unconfirmed")
    if savecase:require(rec["finalOutput"]["expectedOnly"] and rec["finalOutput"]["present"],"unexpected final files")

    if savecase and rec["stage"]=="saved-and-renamed":
        # Optional read-only observation of the application's own recovery. Never pass an external path to the app.
        aux=rec["reopen"]={"stage":"eligibility","launched":False}
        def exact_path(units,path):
            if units==wide(path):return "prefixed"
            raw=str(path).encode("utf-16-le")
            if units==[int.from_bytes(raw[i:i+2],"little") for i in range(0,len(raw),2)]:return "plain"
            return None
        def owned_bytes():
            require(out.is_file() and out.resolve(strict=True)==out and out.parent==folder and folder.resolve(strict=True)==folder
                    and not any(q.lstat().st_file_attributes&0x400 for q in (private,project,folder,doc,guard,out))
                    and out.stat().st_nlink==1 and set(project.rglob("*"))=={doc,folder,guard,out}
                    and out.read_bytes()==b"QA71draft" and [file_id(p) for p in files]==original,"unexpected private bytes")
            return [out.stat().st_dev,out.stat().st_ino]
        if not (rec.get("leaf") and rec.get("sameBody") and rec.get("relativePath") and rec.get("output",{}).get("exact")
                and rec.get("cleanGroup") and inventory()==[] and desk.check()==session and proc.poll()==0):
            aux["reason"]="main window result or retirement not proven"
            return
        def idtoken(pair):return digest(str(tuple(pair)).encode("ascii"))
        first_id=owned_bytes()
        aux["fileIdAfterFirstExit"]=idtoken(first_id)
        require(rec["publishedId"]==aux["fileIdAfterFirstExit"],"published file changed")
        aux["stage"]="recovery-identity"
        recovery_files=list(recovery.glob("*.json"))
        if len(recovery_files)!=1 or any(x.is_symlink() or not x.is_file() or x.lstat().st_file_attributes&0x400 for x in recovery_files):
            aux["reason"]="no sole local recovery"
            return
        saved_record=json.loads(recovery_files[0].read_bytes())
        opened=saved_record.get("tabs") or []
        if (saved_record.get("active")!=2 or not exact_path(saved_record.get("folder"),project)
            or saved_record.get("split") is not None or [x.get("id") for x in opened]!=[1,2]
            or any(x.get("draft") is not None or x.get("view",{}).get("rich") is not False for x in opened)):
            aux["reason"]="different restored views"
            return
        aux["pathEncodings"]=[exact_path(t.get("path"),f) for t,f in zip(opened,(doc,out))]
        if not all(aux["pathEncodings"]):
            aux["reason"]="not exact owned paths"
            return
        aux["stage"]="check-executable"
        require(file_id(app)["sha256"]==TEXZI and file_id(agent_path)["sha256"]==AGENT_EXE,"altered executable")
        aux["stage"]="check-file"
        same_id=owned_bytes()==first_id
        require(same_id,"file ID changed")
        aux["stage"]="check-inventory"
        require(inventory()==[] and desk.check()==session,"private inventory changed")
        aux["sameFileIdBefore"]=same_id
        title=rec["output"]["title"]
        aux["stage"]="relaunch"
        require(out.stat().st_ino==first_id[1],"wrong target")
        proc=subprocess.Popen([str(app)],cwd=app.parent,env=env,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        bound=False
        try:
            tick=desk.generation(proc)
            instance=f"windows-proc-v1:{tick//10_000_000}:{tick%10_000_000}"
            aux.update(launched=True,pid=proc.pid,creationFiletime=tick,session=desk.session_id(proc.pid))
            require(proc.pid!=rec["identity"]["pid"] and tick>rec["identity"]["creationFiletime"] and aux["session"]==session,"different PID and generation required")
            limit=time.monotonic()+22
            while time.monotonic()<limit:
                r=row()
                if r and r.get("visible") and r.get("title")==title:break
                time.sleep(.25)
            else:raise Halt("no owned restored title")
            wid=r["id"]
            require(re.fullmatch(r"w-[1-9]\d*",wid),"unknown reopened window")
            hwnd=int(wid[2:])
            check();bound=True
            aux.update(stage="read",window=wid,title=title)
            for i in range(6):
                ns=snap("reopened-"+str(i))
                require(ns[0]["name"]==title and not any(visible(n) and n.get("role") in ("alert","dialog") for n in ns),"unexpected modal or title")
                fields=[n for n in ns if n.get("role")=="textfield" and n.get("name")=="QA71draft" and visible(n)]
                aux.update(sameBody=len(fields)==1,focused=len(fields)==1 and "focused" in fields[0].get("states",[]),
                    writable=len(fields)==1 and "SetValue" in fields[0].get("available_actions",[]) and not set(fields[0].get("states",[]))&{"disabled","protected","readonly","read_only"},
                    relativePath=any(n.get("role")=="group" and n.get("name")==" › ".join((project.name,folder.name,out.name)) and visible(n) for n in ns),
                    clean=any(n.get("role")=="group" and n.get("name")==str(out)+" · 已保存" and visible(n) for n in ns),
                    shelf=any(n.get("name")=="切换到现代布局" and visible(n) for n in ns))
                if all(aux[k] for k in ("sameBody","relativePath","clean","shelf","focused","writable")):break
                time.sleep(.22)
            aux["fileIdDuring"]=idtoken(owned_bytes())
            aux["readOnlyObservation"]=True
            aux["stage"]="observed"
        except Exception as exc:
            aux.update(stop=type(exc).__name__,errno=getattr(exc,"errno",None),winerror=getattr(exc,"winerror",None))
        finally:
            if bound and proc.poll() is None:
                try:
                    check()
                    ad("close-app",app.name)
                    proc.wait(10)
                except Exception as exc:aux["closeError"]=type(exc).__name__
            if proc.poll() is None:
                proc.terminate();proc.wait(6)
            aux.update(naturalExit=proc.poll()==0,exited=proc.poll() is not None,empty=inventory()==[],stable=owned_bytes()==first_id,final=file_id(out))
            aux["fileIdAfterSecondExit"]=idtoken(owned_bytes())
            aux["originalFilesAfterSecondExit"]=[file_id(f) for f in files]
            require(aux["exited"] and aux["naturalExit"] and aux["empty"] and aux["stable"],"reopened process or file cleanup failed")
        require(aux.get("stage")=="observed" and aux.get("fileIdDuring")==rec["publishedId"] and all(aux.get(k) for k in ("sameBody","relativePath","clean","shelf","focused","writable")),"reopen not confirmed")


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
