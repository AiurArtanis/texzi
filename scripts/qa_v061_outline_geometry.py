"""Compare only the owned R18 outline and source viewport on one synthetic document."""
import ctypes
from ctypes import wintypes
import hashlib
import json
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
    if rec["case"] in ("outline-dual","outline-wide-pair"):
        frame_width = 502 if rec["case"]=="outline-dual" else 962
        seed["placement"]["bounds"]["size"]={"width":frame_width,"height":640}
        t,=seed["tabs"]
        offset=doc.read_bytes().index(b"Stable body line 12.")+1
        seed["split"]={"id":t["id"],"down":False,"active":False,"view":{**t["view"],"selection":[[[offset,offset]],0],"scroll":[0.,170.]}}
        rec["splitSeed"]={"id":t["id"],"right":seed["split"]["view"],"left":t["view"],"width":frame_width,"bytes":doc.stat().st_size,"sha256":hashlib.sha256(doc.read_bytes()).hexdigest()}
    rec["outlineLabels"] = NAMES
    rec["configuredSide"] = "left" if rec["case"] in ("outline-left","outline-dual","outline-wide-pair") else "right"


def observe(rec, snap, invoke, ad, check, row, visible, autoid, require, root, private, app, hwnd, wid):
    u = ctypes.WinDLL("user32", use_last_error=True)
    u.GetClientRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
    u.GetDpiForWindow.argtypes = [wintypes.HWND]
    rect = wintypes.RECT()
    check()
    require(u.GetClientRect(hwnd, ctypes.byref(rect)), "client rect inaccessible")
    dpi = u.GetDpiForWindow(hwnd)
    narrow = rec["case"] == "outline-narrow"
    width = 500 if rec["case"]=="outline-dual" else (335 if narrow else 960)
    rec["client"] = {"size":[rect.right, rect.bottom], "dpi":dpi}
    require(dpi == 96 and ((498 <= rect.right <= 502 and 636 <= rect.bottom <= 642) if rec["case"]=="outline-dual" else rect.right == width), "width or DPI outside paired geometry")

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

    if rec["case"] in ("outline-dual","outline-wide-pair"):
        def keyed(ns,key):
            return sorted((n for n in ns if autoid(n)==key and visible(n)),key=lambda n:n["bounds"]["x"])
        def groups(ns):
            return sorted((n for n in ns if visible(n) and n.get("role")=="button" and (n.get("name") or "").startswith(("编辑组 1：","编辑组 2：")) and n["name"].endswith("QA120-outline.md（已保存）")),key=lambda n:n["name"])
        switch = rec["case"] == "outline-wide-pair"
        for phase in ("initial","opened","switched" if switch else "closed"):
            rec["stage"] = phase
            for i in range(6):
                ns = snap(phase+"-"+str(i))
                rulers, bodies, cards = (keyed(ns, key) for key in (RULER, BODY, SURFACE))
                headings = any(n.get("name")==NAMES[-1] and visible(n) for n in ns)
                targets = [n for n in groups(ns) if n["name"].startswith("编辑组 2：")]
                if (len(rulers)==len(bodies)==2 and len(cards)==int(phase=="opened")
                        and headings==(phase=="opened") and (not switch or phase=="initial"
                        or (len(targets)==1 and ("selected" in targets[0].get("states",[]))==(phase=="switched")))):
                    break
                time.sleep(.2)
            capture(phase, ns)
            tree = rec["case"]+"-"+phase+"-owned-tree.json"
            (root/"evidence"/tree).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
            require(len(rulers)==len(bodies)==2 and len(cards)==int(phase=="opened"),"unexpected pane or card count")
            left,right = [n["bounds"] for n in bodies]
            rail,peer = [n["bounds"] for n in rulers]
            require(all(q["width"]==40 for q in (rail,peer))
                    and left["x"]+left["width"]==rail["x"]
                    and rail["x"]+rail["width"]<=right["x"]
                    and right["x"]+right["width"]==peer["x"],"unbound left ruler")
            if phase=="initial":
                selected = [n for n in ns if n.get("role")=="button" and
                            (n.get("name") or "").startswith("编辑组 1：") and
                            n["name"].endswith("QA120-outline.md（已保存）") and
                            "selected" in (n.get("states") or [])]
                focus = [n["bounds"] for n in ns if n.get("role")=="textfield" and
                         visible(n) and "focused" in (n.get("states") or [])]
                require(len(selected)==len(focus)==1 and left["x"]<=focus[0]["x"]<rail["x"]
                        and left["y"]<=focus[0]["y"]<left["y"]+left["height"],"left Rich focus not established")
                name="切换组内大纲或缩略图"
                roles=("menuitem","menubutton","button")
                def menu_nodes(tag,labels):
                    rec["stage"]=tag
                    for i in range(5):
                        nodes=snap(tag+"-"+str(i))
                        if any(n.get("role") in roles and n.get("name") in labels and visible(n) for n in nodes):
                            break
                        time.sleep(.16)
                    filename=rec["case"]+"-"+tag+"-owned-tree.json"
                    (root/"evidence"/filename).write_text(json.dumps(nodes[0],ensure_ascii=False),"utf8")
                    return nodes
                invoke(ns,"菜单",("menubutton",))
                menu=menu_nodes("root-menu",(name,"外观"))
                if not any(n.get("name")==name and n.get("role") in roles and visible(n) for n in menu):
                    subs=[n for n in menu if n.get("name")=="外观" and n.get("role") in roles and visible(n)]
                    require(len(subs)==1,"no distinct Appearance submenu")
                    action="expand" if "Expand" in (subs[0].get("available_actions") or []) else "click"
                    invoke(menu,"外观",roles,action)
                    menu=menu_nodes("appearance-menu",(name,))
                invoke(menu,name,roles)
            elif phase=="opened":
                card=cards[0]["bounds"]
                require(left["x"]<=card["x"] and card["x"]+card["width"]<=right["x"],"card outside first pane")
                if switch:
                    require(len(targets)==1 and "selected" not in targets[0].get("states",[]),"second group unavailable")
                    invoke(targets,targets[0]["name"])
                else:
                    invoke(ns,"收起编辑器辅助区")
            elif switch:
                require(len(targets)==1 and "selected" in targets[0].get("states",[]),"second group not selected")
        rec["stage"]="two-rich-outline-frames"
        return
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
