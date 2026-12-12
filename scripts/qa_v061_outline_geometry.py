"""Compare only the owned R18 outline and source viewport on one synthetic document."""
import ctypes
from ctypes import wintypes
import hashlib
import struct
import time


LONG = "QA120 中英文长标题 " + "Nested heading 长标题与排版 " * 7 + "TerminalProof"
NAMES = ("H1 QA120 Root", "H2 QA120 Parent", "H6 " + LONG)
SURFACE = "texzi.editor.accessory.surface"
SCROLL = "texzi.editor.outline.scroll"
RULER = "texzi.editor.outline.ruler"
BODY = "rich-editor-document-scroll"


def stage(doc, seed, rec):
    narrow = rec["case"] == "outline-narrow"
    lines = ["# QA120 Root", "", "QA120 Visible body landmark.", "", "## QA120 Parent", ""]
    lines.extend(f"Stable body line {i:02d}.\n" for i in range(1, 27))
    lines.extend(["###### " + LONG, "", "Last paragraph.", ""])
    doc.write_bytes("\n".join(lines).encode())
    seed["sidebar"] = False
    seed["placement"]["bounds"]["size"]["width"] = 335 if narrow else 962
    rec["outlineLabels"] = NAMES
    rec["configuredSide"] = "left" if rec["case"] == "outline-left" else "right"


def observe(rec, snap, invoke, ad, check, row, visible, autoid, require, root, private, app, hwnd, wid):
    u = ctypes.WinDLL("user32", use_last_error=True)
    u.GetClientRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
    u.GetDpiForWindow.argtypes = [wintypes.HWND]
    rect = wintypes.RECT()
    check()
    require(u.GetClientRect(hwnd, ctypes.byref(rect)), "client rect inaccessible")
    dpi = u.GetDpiForWindow(hwnd)
    narrow = rec["case"] == "outline-narrow"
    width = 335 if narrow else 960
    rec["client"] = {"size":[rect.right, rect.bottom], "dpi":dpi}
    require(dpi == 96 and rect.right == width, "width or DPI outside paired geometry")

    def capture(label, nodes):
        check()
        name = rec["case"] + "-" + label + "-owned-window.png"
        dest = private / name
        require(not dest.exists(), "capture path already exists")
        bounds = row()["bounds"]
        info = ad("screenshot", "--app", app.name, "--window-id", wid, str(dest))
        check()
        raw = dest.read_bytes()
        require(raw[:8] == b"\x89PNG\r\n\x1a\n" and struct.unpack(">II", raw[16:24]) == (info["width"],info["height"]), "invalid owned capture")
        (root/"evidence"/name).write_bytes(raw)
        found = []
        for n in nodes:
            text = n.get("name") or ""
            if autoid(n) in (SURFACE, SCROLL, RULER, BODY) or text in (*NAMES,"文档大纲","收起编辑器辅助区") or text.startswith("转到行与列，当前第"):
                found.append({"name":text,"role":n.get("role"),"id":autoid(n),"bounds":n.get("bounds"),"states":n.get("states"),"visible":visible(n)})
        rec.setdefault("views", {})[label] = {"nodes":found,"windowBounds":bounds,"size":[info["width"],info["height"]],"png":name,"sha256":hashlib.sha256(raw).hexdigest()}

    def ready(label, expect_panel):
        for i in range(6):
            nodes = snap(label + "-" + str(i))
            if expect_panel and any(n.get("name") == NAMES[-1] and visible(n) for n in nodes):
                break
            if not expect_panel and any(autoid(n) == RULER and visible(n) for n in nodes):
                break
            time.sleep(.25)
        capture(label, nodes)
        return nodes

    def unique(nodes, ident):
        return len([n for n in nodes if autoid(n) == ident and visible(n)]) == 1

    def has_panel(nodes):
        return all(unique(nodes, ident) for ident in (SURFACE, SCROLL, BODY)) and all(
            sum(n.get("name") == name and visible(n) for n in nodes) == 1 for name in NAMES)

    nodes = ready("initial", not narrow)
    if narrow:
        require(unique(nodes,RULER) and not unique(nodes,SURFACE) and unique(nodes,BODY), "collapsed outline not established")
        invoke(nodes, "文档大纲")
        nodes = ready("opened", True)
        require(has_panel(nodes), "expanded headings not established")
        invoke(nodes, "收起编辑器辅助区")
        nodes = ready("closed", False)
        require(unique(nodes,RULER) and not unique(nodes,SURFACE) and unique(nodes,BODY), "returned outline not established")
    else:
        require(has_panel(nodes), "full outline labels or geometry missing")
    rec["stage"] = "owned-outline-geometry-observed"
