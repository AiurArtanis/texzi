"""One disposable Windows runner per scene. Never emit tool replies or OS errors."""
import base64
import ctypes as c
import hashlib
import io
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import sys
import time
from threading import Timer
import urllib.request
import zipfile

HEAD = "c3417302a2cc786e96ef8edaa5020d0b19fd53bc"
TREE = "ad580569feed3b46ba1c14f92116a85d21ca613a"
SCENES = ("locate",)
api = "https://api.github.com/repos/AiurArtanis/texzi"
ZIP = "d8a984cfad3207abab60fdf80e14b9aeefb81f7676d6f71941611efa264abf7c"
EXE = "343d6e7667e2851e3c914c43bbdc9589220c9369e686665595c49f868e185042"
REPO = "AiurArtanis/texzi"
ROOT = Path(os.environ["RUNNER_TEMP"]) / "tx-workbench"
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


def session(pid):
    number = c.c_ulong()
    require(c.windll.kernel32.ProcessIdToSessionId(pid, c.byref(number)))
    return number.value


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


def wait_for(read, seconds=8):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = read()
        if value:
            return value
        time.sleep(.25)
    raise TimeoutError()


def stamp():
    v = c.c_ulonglong()
    kernel.GetSystemTimeAsFileTime(c.byref(v))
    return v.value


def pin(handle, started):
    times = [c.c_ulonglong() for _ in range(4)]
    require(kernel.GetProcessTimes(c.c_void_p(handle), *(c.byref(t) for t in times)))
    require(started <= times[0].value <= stamp())


def live(handle, who):
    h = c.c_void_p(handle)
    require(driver.poll() is None, "driver-exited")
    require(kernel.GetProcessId(h) == who and kernel.WaitForSingleObject(h, 0) == 258, "process-changed")
    require(session(who) == session(driver.pid) == session(os.getpid()), "session-changed")
def class_name(hwnd):
    name = c.create_unicode_buffer(48)
    require(user.GetClassNameW(c.c_void_p(hwnd), name, len(name)))
    return name.value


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
    require(Path(name.value).samefile(expected))


def delivery_evidence(reply):
    # Return only fixed categories, never an error, tool reply or target.
    data = reply.get("structuredContent")
    data = data if isinstance(data, dict) else {}
    terms = set(re.findall(r"[a-z][a-z0-9_]+", json.dumps(reply).lower()))
    allowed = ("background_unavailable", "invalid_batch", "invalid_params", "invalid_arguments",
               "missing_screenshot", "no_screenshot", "capture_required", "stale_snapshot",
               "stale_element", "element_not_found", "time_budget", "timeout", "not_supported")
    category = next((key for key in allowed if key in terms), None)
    if category is None and reply.get("isError"):
        category = next((key for key in ("screenshot", "capture", "coordinates", "occluded",
                                         "permission", "unsupported") if key in terms), "other")
    return dict(tool_error=bool(reply.get("isError")), category=category,
                action_present=bool(data.get("steps")), observation_present="observation" in data)


def call(name, **args):
    require(name in {"get_guide", "check_permissions", "launch_app", "list_windows",
                     "run_steps", "get_window_state", "click", "end_session"})
    if "session" in schema[name]:
        args["session"] = "texzi-252"
    answer = rpc("tools/call", dict(name=name, arguments=args))
    if name == "run_steps":
        report.setdefault("delivery", []).append(delivery_evidence(answer))
    require(not answer.get("isError"), "driver-error")
    if name == "get_window_state" and args.get("include_screenshot"):
        return answer
    if name in ("get_guide", "end_session"):
        return
    if "structuredContent" in answer:
        return answer["structuredContent"]
    return json.loads(answer["content"][0]["text"])


def fixture():
    global east, west, neighbor, known
    # Distinct names for the enclosing folders and one unique sibling.
    # Explorer may hide extensions. Both real tabs use the same basename.
    suffix = os.urandom(4).hex()
    east = FIX / "东 甲" / "同名.md"
    west = FIX / ("西 乙" + suffix) / east.name
    neighbor = west.with_name("00 邻稿 " + suffix + ".md")
    east.parent.mkdir()
    west.parent.mkdir()
    known = {}
    for i, path in enumerate([east, west, neighbor]):
        with path.open("xb") as stream:
            stream.write(("synthetic-252-%d" % i).encode())
        known[path] = identity_of_file(path)
    require(len(set(v[:2] for v in known.values())) == 3)
    recovery = prefs.parent / "recovery"
    recovery.mkdir(parents=True)
    prefs.write_text(json.dumps(dict(version=1, folders={}, user={
        "blitz.globalShortcut": "", "updates.checkOnStartup": False,
        "appearance.theme": "light", "appearance.uiLanguage": "zh-CN",
        "markdown.defaultView": "rich", "files.autoSave": "off",
        # Only bookshelf tabs expose file_actions::tab in this revision.
        "workbench.layout": "bookshelf"})), encoding="ascii")
    tabs = [dict(id=i, path=list(map(ord, str(path))), draft=None, blank=None,
                 view=dict(rich=True, selection=[[[0, 0]], 0]))
            for i, path in enumerate((east, west), start=1)]
    data = dict(version=1, folder=list(map(ord, str(FIX))), active=1, tabs=tabs,
                sidebar=True, sidebar_width=240, split=None)
    (recovery / "900000001.json").write_text(json.dumps(data), encoding="ascii")


def identity_of_file(path):
    require(path.is_relative_to(FIX) and path.resolve(strict=True) == path)
    require(not any(p.lstat().st_file_attributes & 0x400 for p in (FIX, path.parent, path)))
    meta = path.stat()
    require(meta.st_nlink == 1 and meta.st_ino and path.is_file())
    return meta.st_dev, meta.st_ino, sha(path.read_bytes())


def unchanged():
    require(all(identity_of_file(path) == before for path, before in known.items()), "file-change")


def windows(**query):
    require(query.keys() in ({"pid"}, {"app"}))
    result = call("list_windows", on_screen_only=False, **query)
    return result if isinstance(result, list) else result["windows"]


def owns(hwnd, owner, handle):
    live(handle, owner)
    actual = c.c_ulong()
    thread = user.GetWindowThreadProcessId(c.c_void_p(hwnd), c.byref(actual))
    require(thread and actual.value == owner and same_desktop(thread), "window-changed")


def target_window():
    live(process, pid)
    rows = windows(pid=pid)
    require(all(row["pid"] == pid for row in rows))
    require(len(rows) <= 1, "extra-target")
    if not rows or not rows[0].get("is_on_screen"):
        return
    hwnd = int(rows[0]["window_id"])
    owns(hwnd, pid, process)
    return hwnd


def state(hwnd, owner, handle):
    owns(hwnd, owner, handle)
    tree = call("get_window_state", pid=owner, window_id=hwnd, tree_format="elements",
                include_screenshot=False, max_elements=1400, timeout_ms=5000)
    owns(hwnd, owner, handle)
    require(tree["pid"] == owner and int(tree["window_id"]) == hwnd)
    require(tree.get("elements_complete") and not tree.get("truncated"), "partial-tree")
    return tree


def tabs(tree):
    def title(path):
        return path.parent.name + "/" + path.name
    def matches(path):
        return [e for e in tree["elements"] if e.get("role") == "Button"
                and e.get("label", "").replace("\\", "/") == title(path) + "（已保存）"]
    labels = tree["window_title"].replace("\\", "/")
    a, b = matches(east), matches(west)
    if not a or not b:
        return
    require(len(a) == len(b) == 1, "ambiguous-tab")
    require(a[0].get("selected") is True and not b[0].get("selected")
            and labels.startswith(title(east)) and "texzi" in labels.lower(), "wrong-active")
    require(a[0]["parent_index"] == b[0]["parent_index"])
    return b[0]


def tab_center(tree, tab):
    controls = {e["element_index"]: e for e in tree["elements"]}
    track = controls[tab["parent_index"]]
    require(track["role"] == "Pane" and track["label"] == "texzi.bookshelf.tabs"
            and "scroll" in track["actions"])
    require(tab.get("enabled") and not tab.get("offscreen") and "invoke" in tab["actions"])
    require(tab["element_token"].startswith(tree["snapshot_id"] + ":"))
    # Ground the non-primary click inside the latest window-local target.
    # A primary Invoke on a tab would change the very selection being checked.
    window = tree["window_bounds"]
    require(tree["coordinate_frame"] == "window")
    def local(row):
        if row.get("screenshot_frame"):
            return row["screenshot_frame"]
        rect = row["frame"]
        return dict(x=rect["x"] - window["x"], y=rect["y"] - window["y"],
                    w=rect["w"], h=rect["h"])
    rect = local(tab)
    x, y = (round(rect[t] + rect[k] / 2) for t, k in (("x", "w"), ("y", "h")))
    require(8 <= x <= window["width"] - 8 and 8 <= y <= window["height"] - 8)
    for box in (rect, local(track)):
        require(box["x"] + 8 <= x <= box["x"] + box["w"] - 8 and
                box["y"] + 6 <= y <= box["y"] + box["h"] - 6, "tab-clipped")
    for row in controls.values():
        if row.get("parent_index") == tab["parent_index"] and row["element_index"] != tab["element_index"]:
            box = local(row)
            require(not (box["x"] - 4 <= x < box["x"] + box["w"] + 4 and
                         box["y"] - 4 <= y < box["y"] + box["h"] + 4), "tab-overlap")
    return x, y


def pixel_anchor(before, after, png):
    require(png[:16] == b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR" and
            png.endswith(b"\x00\x00\x00\x00IEND\xaeB\x60\x82"), "unverified-image")
    width, height = struct.unpack(">II", png[16:24])
    require((width, height) == (after["screenshot_width"], after["screenshot_height"])
            and after.get("capture_id") and after["screenshot_mime_type"] == "image/png")
    require(after.get("elements_complete") and not after.get("truncated") and not menu_items(after))
    require(all(before[k] == after[k] for k in ("pid", "window_id", "window_title", "window_bounds")))
    bounds = after["window_bounds"]
    dx, dy = bounds["width"] - width, bounds["height"] - height
    require(0 <= dx <= 4 and 0 <= dy <= 4, "scaled-frame")
    old, new = tabs(before), tabs(after)
    require(old and new and old["frame"] == new["frame"], "moving-tab")
    group = [row for row in after["elements"] if row.get("parent_index") == new["parent_index"]
             or row["element_index"] == new["parent_index"]]
    for row in group:
        rc, shot = row["frame"], row["screenshot_frame"]
        require((rc["w"], rc["h"]) == (shot["w"], shot["h"]) and
                0 <= rc["x"] - bounds["x"] - shot["x"] <= dx and
                0 <= rc["y"] - bounds["y"] - shot["y"] <= dy, "frame-mismatch")
    x, y = tab_center(after, new)
    require(8 <= x < width - 8 and 8 <= y < height - 8)
    return x, y


def witnessed_tab(before):
    # One in-memory, full-resolution Texzi-only frame. No Explorer data in this function.
    require(target_window() == main and before["pid"] == pid and before["window_id"] == main)
    owns(main, pid, process)
    reply = call("get_window_state", pid=pid, window_id=main, tree_format="elements",
                 include_screenshot=True, max_image_dimension=0, max_elements=1400, timeout_ms=5000)
    owns(main, pid, process)
    image, = [e for e in reply["content"] if e["type"] == "image"]
    require(image["mimeType"] == "image/png")
    return pixel_anchor(before, reply["structuredContent"], base64.b64decode(image["data"], validate=True))


def menu_items(tree):
    return [e for e in tree["elements"] if e.get("role") == "MenuItem"
            and e.get("label") in ("在资源管理器中定位文件", "Show in File Explorer")]


def act(tag, tool, **fields):
    require(tag not in report["actions"] and target_window() == main)
    require((tag == "menu" and tool == "right_click" and set(fields) == {"x", "y"})
            or (tag == "locate" and tool == "click" and set(fields) == {"element_token"}))
    require(user.IsWindowEnabled(c.c_void_p(main)))
    unchanged()
    args = dict(pid=pid, window_id=main, delivery_mode="background", **fields)
    report["actions"][tag] = {"reply": "pending"}
    stage(tag)
    response = call("run_steps", pid=pid, window_id=main, delivery_mode="background",
                    foreground_fallback=False, steps=[dict(tool=tool, args=args)],
                    observe={"include_screenshot": False})
    report["actions"][tag] = step_receipt(response)
    stage(tag)
    require(response.get("ok") and response.get("executed") == 1 and
            response["steps"][0].get("ok") and response["observation"].get("ok"), "action-unconfirmed")
    owns(main, pid, process)


def folders():
    # No desktop tree, no unfiltered list, no inspection of unrelated windows.
    rows = windows(app="explorer")
    return [r for r in rows if class_name(int(r["window_id"])) in ("CabinetWClass", "ExploreWClass")]


def new_folder():
    found = folders()
    require(len(found) <= 1, "multiple-folders")
    if not found:
        return
    row = found[0]
    title = row.get("title", row.get("window_title", ""))
    if not row.get("is_on_screen") or west.parent.name not in title:
        return
    return int(row["pid"]), int(row["window_id"])


def selection(tree):
    # No raw text leaves this function. The role, provider actions, field presence
    # and an optional status counter are distinct from actual selection.
    rows = tree["elements"]
    def absolute(value):
        s = value.replace("/", "\\").strip().casefold()
        expected = str(west.parent).casefold()
        return s == expected or s.endswith(": " + expected) or s.endswith("：" + expected)
    def selection_value(item):
        if "selected" not in item:
            return "missing"
        flag = item["selected"]
        if type(flag) is not bool:
            return "nonbool"
        return "yes" if flag else "no"

    def counter(value):
        text = " ".join(value.split()).casefold()
        if re.match(r"^1 (?:item|object) selected\b", text):
            return "one-en"
        if re.match(r"^(?:已选择|已选中|选中了?)\s*1\s*个项目", text):
            return "one-zh"
        return "absent"

    fields = [(e, e[k]) for e in rows for k in ("label", "value")
              if isinstance(e.get(k), str) and not e.get("offscreen")]
    address = any(absolute(text) for e, text in fields)
    crumb = any(e["role"] in ("ToolBar", "Button", "SplitButton", "Edit", "MenuItem")
                and west.parent.name in text for e, text in fields)
    status = next((counter(text) for e, text in fields
                   if e["role"] in ("StatusBar", "Text", "Pane") and counter(text) != "absent"), "absent")
    items = [e for e in rows if e["role"] in ("ListItem", "DataItem") and not e.get("offscreen")]
    def match(path):
        return [e for e in items if e.get("label") in (path.name, path.stem)]
    target, other = match(west), match(neighbor)
    sample = dict(address=address, breadcrumb=crumb, status=status,
                  target_count=len(target), sibling_count=len(other))
    if not (len(target) == len(other) == 1):
        return sample
    parent = target[0].get("parent_index")
    peers = [e for e in items if e.get("parent_index") == parent]
    sample.update(same_list=parent is not None and other[0].get("parent_index") == parent,
                  visible_count=len(peers), selected_count=sum(e.get("selected") is True for e in peers),
                  target_state=selection_value(target[0]), sibling_state=selection_value(other[0]),
                  target_select="select" in target[0].get("actions", []),
                  sibling_select="select" in other[0].get("actions", []))
    for side, row in (("target", target[0]), ("sibling", other[0])):
        actions = row.get("actions", [])
        sample[side + "_invoke"] = "invoke" in actions
        sample[side + "_toggle"] = "toggle" in actions
        sample[side + "_select_only"] = actions == ["select"]
    return sample


def selected_pair(pair):
    if len(pair) != 2:
        return False
    for sample in pair:
        if not (sample.get("same_list") and sample["target_count"] == sample["sibling_count"] == 1
                and sample["visible_count"] == 2 and sample["selected_count"] == 1
                and sample["target_state"] == "yes" and sample["sibling_state"] == "no"):
            return False
    return True



import zlib
def rgb_rows(data, width, height):
    # Decode the private in-memory WGC PNG stream. Only approved fixture regions may leave the observer.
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



def control(observed, owner, hwnd, handle):
    # Only after freezing product readback. Neither open files nor use
    # coordinates in Explorer. Never give a foreign folder the foreground.
    result = report['control'] = dict(samples=[])
    def eligible_list(sample):
        return (sample.get('same_list') and sample['visible_count'] == 2 and
                sample['target_select'] and sample['sibling_select'] and
                (sample['address'] or sample['breadcrumb']))
    if not all(eligible_list(s) for s in report['samples']):
        result['state']='not-addressable'
        return
    if 'press_key' not in schema or not {'pid','window_id','key','delivery_mode'}<=schema['press_key'].keys():
        result['state']='unsupported'
        return

    class Info(c.Structure):
        _fields_=[('size',c.c_ulong),('flags',c.c_ulong)]+[(n,c.c_void_p) for n in
            ('active','focus','capture','menu','move','caret')]+[('rect',c.c_long*4)]
    def active():
        if user.GetForegroundWindow()!=hwnd:
            return False
        tid=user.GetWindowThreadProcessId(c.c_void_p(hwnd),None)
        info=Info()
        info.size=c.sizeof(info)
        return bool(tid and user.GetGUIThreadInfo(tid,c.byref(info))
                    and info.active==hwnd and info.focus and not (info.flags & 0x1e)
                    and not (info.capture or info.menu or info.move)
                    and user.IsChild(c.c_void_p(hwnd),c.c_void_p(info.focus))
                    and class_name(info.focus) in ('DirectUIHWND','SysListView32')
                    and user.GetForegroundWindow()==hwnd)
    layout=[]
    def measure(tag):
        prior,base=observed()
        require(active() and eligible_list(base),"before-measure")
        require(new_folder()==(owner,hwnd) and user.IsWindowEnabled(c.c_void_p(hwnd)))
        owns(hwnd,owner,handle)
        reply=call("get_window_state",pid=owner,window_id=hwnd,tree_format="elements",
                   include_screenshot=True,max_image_dimension=0,max_elements=1400,timeout_ms=5000)
        owns(hwnd,owner,handle)
        require(active() and new_folder()==(owner,hwnd),"during-measure")
        tree=reply["structuredContent"]
        require(all(tree[k]==prior[k] for k in ("pid","window_id","window_title","window_bounds")))
        require(tree.get("elements_complete") and not tree.get("truncated") and tree["coordinate_frame"]=="window")
        require(tree.get("capture_id") and selection(tree)==base)
        pic,=[r for r in reply["content"] if r["type"]=="image"]
        require(pic["mimeType"]=="image/png")
        w,h=tree["screenshot_width"],tree["screenshot_height"]
        dx,dy=tree["window_bounds"]["width"]-w,tree["window_bounds"]["height"]-h
        result["border"]=[dx,dy]
        require(0<=dx<=32 and 0<=dy<=32,"non-device-frame")
        def items(t):
            for file in (west,neighbor):
                row,=[r for r in t["elements"] if r["role"] in ("ListItem","DataItem")
                      and not r.get("offscreen") and r.get("label") in (file.name,file.stem)]
                yield row
        tiles=[]
        for row,old in zip(items(tree),items(prior)):
            screen,local=row["frame"],row["screenshot_frame"]
            require(screen==old["frame"] and screen["w"]==local["w"] and screen["h"]==local["h"],"inconsistent-frame")
            x,y=local["x"],local["y"]
            require(0<=screen["x"]-x-tree["window_bounds"]["x"]<=dx
                    and 0<=screen["y"]-y-tree["window_bounds"]["y"]<=dy,"coordinate-offset")
            require(0<=x and y>=25 and local["w"]>=80 and local["h"]>=12
                    and x+75<w and y+local["h"]<=h,"clipped-list")
            tiles.append((x+3,y+3,min(w-1,x+local["w"]-3,x+163),y+local["h"]-3))
        require(tiles[0][0]==tiles[1][0] and
                (tiles[0][3]<=tiles[1][1] or tiles[1][3]<=tiles[0][1]),"different-column")
        if not layout:
            layout.extend(tiles)
        require(tiles==layout,"moving-list")
        result['target_first']=layout[0][1]<layout[1][1]
        pixels=[[],[]]
        for line,(n,row) in enumerate(rgb_rows(base64.b64decode(pic["data"],validate=True),w,h)):
            for j,(x,y,r,b) in enumerate(tiles):
                if y<=line<b:
                    pixels[j].extend(tuple(row[k:k+3]) for k in range(n*x,n*r,n))
        require(active() and new_folder()==(owner,hwnd))
        from collections import Counter
        result[tag+"_rows"]=[dict(rgb=list(color),count=count,total=len(px))
                      for px in pixels for color,count in Counter(px).most_common(1)]
        return pixels
    def diff(a,b):
        return [sum(u!=v for u,v in zip(x,y)) for x,y in zip(a,b)]
    def pair(tag):
        a=measure(tag)
        b=measure(tag+"2")
        result[tag+"_stability"]=diff(a,b)
        require(a==b,"unstable-pixels")
        return a
    stage("verify-two-rows")
    initial=pair("original")
    prior=report['samples'][-1]
    observed_rows={}
    require(not result["target_first"],"unexpected-order")
    for key in ('end','home'):
        _,current=observed()
        if prior!=current or not active():
            result['state']='not-active-or-stable'
            return
        stage('control-'+key)
        owns(hwnd, owner, handle)
        require(active() and not any(user.GetAsyncKeyState(k)&0x8000 for k in (1,2,4,16,17,18,91,92)))
        reply=call('run_steps',pid=owner,window_id=hwnd,delivery_mode='foreground',
            foreground_fallback=False,steps=[dict(tool='press_key',args=dict(pid=owner,window_id=hwnd,
            delivery_mode='foreground',key=key))],observe={'include_screenshot':False})
        result[key]=step_receipt(reply)
        require(reply.get("ok") and reply.get("executed")==1 and reply["steps"][0].get("ok"),'control-not-delivered')
        time.sleep(.5)
        _,prior=observed()
        result['samples'].append(prior)
        require(eligible_list(prior) and active())
        observed_rows[key]=pair(key)
    wanted,other=('home','end') if result['target_first'] else ('end','home')
    desired=observed_rows[wanted]
    opposite=observed_rows[other]
    result["to_target"]=diff(initial,desired)
    result["to_sibling"]=diff(initial,opposite)
    result["between"]=diff(desired,opposite)
    first,second=result[wanted+"_rows"],result[other+"_rows"]
    result["inverted"]=bool(first[0]["rgb"]==second[1]["rgb"] and
                            first[1]["rgb"]==second[0]["rgb"] and first[0]["rgb"]!=first[1]["rgb"])
    result["state"]="target-visual" if (initial==desired and result["inverted"] and
            all(n>len(px)//3 for n,px in zip(result['between'],initial))) else "unconfirmed"


def exercise():
    def ready():
        tree = state(main, pid, process)
        if (row := tabs(tree)) and not menu_items(tree):
            return tab_center(tree, row), tree
    def revealed():
        tree = state(main, pid, process)
        items = menu_items(tree)
        if not items:
            return
        require(tabs(tree), "tabs-changed")
        require(len(items) == 1, "menu-ambiguous")
        row = items[0]
        require(row.get("enabled") and not row.get("offscreen") and "invoke" in row["actions"])
        require(row["element_token"].startswith(tree["snapshot_id"] + ":"))
        return row["element_token"]

    stage("folders-before")
    require(not folders(), "folder-already-open")
    stage("two-saved-tabs")
    first, _ = wait_for(ready)
    time.sleep(.35)
    second, before = ready()
    require(first == second, "moving-tab")
    passed("inactive-tab-confirmed")
    stage("tab-frame")
    x, y = witnessed_tab(before)
    passed("frame-matched")
    act("menu", "right_click", x=x, y=y)
    stage("menu-readback")
    wait_for(revealed)
    require(not folders(), "unexpected-folder")
    token = revealed()
    require(token, "stale-menu")
    passed("menu-confirmed")
    act("locate", "click", element_token=token)
    stage("folder-after")
    owner, hwnd = wait_for(new_folder, seconds=12)
    handle = kernel.OpenProcess(0x101000, False, owner)
    require(handle)
    try:
        owns(hwnd, owner, handle)
        own_image(handle, Path(os.environ["SystemRoot"]) / "explorer.exe")
        level, account = identity(handle)
        require(account == runner_user and level in (8192, 12288) and level <= driver_level)
        report["explorer_level"] = "Medium" if level == 8192 else "High"
        passed("one-synthetic-folder")
        def observed():
            require(new_folder() == (owner, hwnd), "folder-changed")
            require(set(west.parent.iterdir()) == {west, neighbor}, "fixture-change")
            unchanged()
            tree = state(hwnd, owner, handle)
            require(west.parent.name in tree["window_title"], "window-title")
            require(new_folder() == (owner, hwnd), "folder-changed")
            return tree, selection(tree)
        stage("address-list-selection")
        # Only the two synthetic files are present. Both the folder and
        # its sibling contain the fresh nonce. No address or status text
        # substitutes for explicit provider selection on the two rows.
        require(set(west.parent.iterdir()) == {west, neighbor}, "fixture-change")
        report["samples"] = []
        for delay in (4.5, 1.5):
            time.sleep(delay)
            tree, sample = observed()
            report["samples"].append(sample)
            stage("address-list-selection")
        report["product_selected"] = selected_pair(report["samples"])
        report["delays"]=[4.5,1.5]
        stage("product-readback")
        if report["product_selected"]:
            passed("selected-twice")
        # Freeze and report the product result before the control.
        control(observed, owner, hwnd, handle)
    finally:
        kernel.CloseHandle(c.c_void_p(handle))
    unchanged()
    require(target_window() == main and tabs(state(main, pid, process)), "active-changed")
    passed("unchanged")
    require(selected_pair(report["samples"]) or report.get("control",{}).get("state")=="target-visual", "selection-not-proven")


def observe():
    global driver, main, pid, report, schema, process, FIX, prefs, runner_user, driver_level
    report = json.loads(REPORT.read_text(encoding="ascii"))
    require(report["stage"] == "driver-sealed" and report["scene"]==os.environ["SCENE"]=="locate" and report["head"]==HEAD)
    require("GH_READ" not in os.environ, "observe-environment")
    report["actions"] = {}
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
    work = parent / ("texzi-252-" + os.urandom(16).hex())
    work.mkdir(exist_ok=False)
    require(work.resolve(strict=True) == work and not (work.lstat().st_file_attributes & 0x400))
    FIX = work / "Fixture"
    prefs = work / "LOCALAPPDATA/texzi/settings.json"
    report["data_root"] = "fresh-user-temp"
    FIX.mkdir()
    # Only the private fixture created below is used.
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "COMSPEC", "USERPROFILE",
                                       "ProgramFiles", "ProgramData", "TEMP", "TMP") if k in os.environ}
    # Cua 0.73.7 check_permissions queries its own token through the
    # system powershell.exe. Do not import the runner's unrestricted PATH.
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
        stage("driver-contract")
        require({"check_permissions", "launch_app", "get_window_state", "list_windows",
                 "run_steps", "click", "right_click", "end_session"} <= schema.keys())
        require({"pid", "window_id", "x", "y", "delivery_mode"} <= schema["right_click"].keys())
        require({"pid", "window_id", "delivery_mode", "element_token"} <= schema["click"].keys())
        require("foreground_fallback" in schema["run_steps"] and "app" in schema["list_windows"])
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
            # Account for the driver's post-launch settling period without input.
            time.sleep(max(0, launch_returned + 3.2 - time.monotonic()))
            stage("own-window")
            main = wait_for(target_window)
            exercise()
        finally:
            kernel.CloseHandle(c.c_void_p(process))
    finally:
        try:
            if driver.poll() is None and "schema" in globals() and "end_session" in schema:
                call("end_session")
                report["session_ended"] = True
        finally:
            driver.stdin.close()
            report["driver_exited"] = driver.wait(timeout=8)==0
            report["gui_unchanged"] = sha(GUI.read_bytes())==report["candidate"]["gui"]
            require(report["gui_unchanged"])
    require(report.get("session_ended") is True)
    report["passed"] = True
    stage("complete")


if __name__ == "__main__":
    try:
        require(HEAD != "0"*40 and os.environ.get("SCENE") in SCENES and
                os.environ.get("RUNNER_OS") == "Windows" and
                os.environ.get("GITHUB_REPOSITORY") == REPO and os.environ.get("GITHUB_RUN_ATTEMPT") == "1" and
                os.environ.get("GITHUB_REF") == "refs/heads/codex/v073-workbench-qa" and
                os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and
                os.environ.get("RUNNER_ENVIRONMENT_CHECK") == "github-hosted" and
                os.environ.get("RUNNER_ARCH") == "X64" and c.sizeof(c.c_void_p) == 8)
        user, kernel = c.windll.user32, c.windll.kernel32
        for fn in (user.GetForegroundWindow, user.OpenInputDesktop, user.GetThreadDesktop, user.GetProcessWindowStation,
                   user.GetAncestor, user.GetWindow, user.GetParent, user.GetDlgItem, kernel.OpenProcess):
            fn.restype = c.c_void_p
        {"observe": observe}[sys.argv[1]]()
    except Exception as exc:
        if REPORT.exists():
            report["failure"] = failure(exc)
            report["error"] = "timeout" if isinstance(exc, (TimeoutError, subprocess.TimeoutExpired)) else "unverified"
            report["passed"] = False
            stage(report.get("stage", "preflight"))
        sys.exit(1)
