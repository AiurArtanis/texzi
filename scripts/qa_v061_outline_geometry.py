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
    assert narrow and len(seed["tabs"])==1 and seed["tabs"][0]["view"]["rich"] and seed["split"] is None
    assert doc.read_bytes().startswith(b"# QA120 Alpha") and doc.read_bytes().count(b"# Chapter ")==36
    seed["sidebar"]=False
    seed["placement"]["bounds"]["size"]={"width":502,"height":640}
    rec["configuredSide"]="right"
    rec["sourceSHA"]=hashlib.sha256(doc.read_bytes()).hexdigest()


def observe(rec, snap, invoke, ad, check, row, visible, autoid, require, root, private, app, hwnd, wid):
    u = ctypes.WinDLL("user32", use_last_error=True)
    u.GetClientRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
    u.GetDpiForWindow.argtypes = [wintypes.HWND]
    rect = wintypes.RECT()
    check()
    require(u.GetClientRect(hwnd, ctypes.byref(rect)), "client rect inaccessible")
    dpi = u.GetDpiForWindow(hwnd)
    narrow = rec["case"] == "outline-narrow"
    width = 500 if rec["case"]=="outline-dual" else (500 if narrow else 960)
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

    if narrow:
        import re
        def descend(n):
            yield n
            for child in n.get("children",[]):yield from descend(child)
        def find(nodes,ident):
            ns=[n for n in nodes if autoid(n)==ident]
            if len(ns)==1 and visible(ns[0]) and not ns[0].get("identity_unproven"):
                return ns[0]
        def admit(ns,n,action):
            ref=n.get("ref_id") or ""
            require(re.fullmatch(r"@[^:]+:e\d+",ref) and sum(t.get("ref_id")==ref for t in ns)==1
                    and action in n.get("available_actions",[]) and not n.get("identity_unproven")
                    and all(a.get("ref")!=ref for a in rec.get("actions",[])),"ineligible live control")
            return ref
        def observe_frame(tag,opened):
            rec["stage"]=tag
            for attempt in range(6):
                ns=snap(tag+"-"+str(attempt))
                ruler=find(ns,RULER)
                body=find(ns,BODY)
                panel=find(ns,SURFACE)
                scroll=find(ns,SCROLL)
                if body and ruler and ((not opened and not panel) or (panel and scroll and
                   any(n.get("name")=="H1 QA120 Alpha" for n in ns))):break
                time.sleep(.2)
            capture(tag,ns)
            (root/"evidence"/(tag+"-owned-tree.json")).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
            require(body and ruler and ruler.get("role")=="button" and ruler.get("name")=="文档大纲" and ruler["bounds"]["width"]==40 and
                    not any(n.get("role") in ("alert","dialog") and visible(n) for n in ns),"unqualified single pane")
            require(sum(n.get("name")=="QA120-outline.md（已保存）" and "selected" in n.get("states",[]) for n in ns)==1,"active tab")
            if not opened and not any(autoid(n) in (SCROLL,SURFACE) for n in ns):
                admit(ns,ruler,"Click")
                return ns,ruler,None,None
            require(scroll and panel and scroll in list(descend(panel)) and len([n for n in body.get("children",[]) if n.get("role")=="button" and visible(n)])==1,"fixture viewport missing")
            document,=[n for n in body.get("children",[]) if n.get("role")=="button" and visible(n)]
            require((document.get("name") or "").startswith("QA120 Alpha QA120 Beta QA120 Gamma QA body."),"different document")
            data={"offset":body["bounds"]["y"]-document["bounds"]["y"],"outline":{},"content":{}}
            for scope,kind in [(scroll,"outline"),(body,"content")]:
                for n in descend(scope):
                    label=n.get("name") or ""
                    if not visible(n):continue
                    if kind=="outline" and not re.fullmatch(r"H[123] (QA120 (Alpha|Beta|Gamma)|Chapter \d{2})",label):continue
                    if kind=="content" and autoid(n)!="rich-editor-leading-fold":continue
                    y=n["bounds"]["y"]-scope["bounds"]["y"]
                    if 0<=y<scope["bounds"]["height"]:
                        require(label and label not in data[kind],"ambiguous landmark")
                        data[kind][label]=y
            rec["views"][tag]["position"]=data
            return ns,scroll,body,data
        ns,first_node,body,observed=observe_frame("initial",False)
        rec["alreadyOpen"]=observed is not None
        if not rec["alreadyOpen"]:invoke([first_node],"文档大纲")
        ns,outline,body,first=observe_frame("opened",True)
        for kind,label in (("outline","after-outline"),("content","after-body")):
            require(first["content"] and first["outline"],"missing positive landmarks")
            ref=admit(ns,outline if kind=="outline" else body,"Scroll")
            item={"action":"scroll","target":kind,"attempts":1,"ref":ref}
            rec.setdefault("actions",[]).append(item)
            check()
            try:
                result=ad("scroll",ref,"--direction","down","--amount","2")
            except Exception as ex:
                item["error"]=getattr(ex,"report",type(ex).__name__)
                raise
            check()
            def collect(x):
                if not isinstance(x,dict):return
                if x.get("disposition"):item["disposition"]={k:x["disposition"].get(k) for k in ("delivery","retry")}
                for st in x.get("steps") or []:
                    if st.get("label")=="ScrollPattern.Scroll":item.setdefault("steps",[]).append({k:st.get(k) for k in ("label","verified","mechanism","outcome")})
                for k in ("result","action_result","action"):collect(x.get(k))
            collect(result)
            time.sleep(.28)
            ns,outline,body,after=observe_frame(label,True)
            common=set(first[kind])&set(after[kind])
            item["deltas"]={k:after[kind][k]-first[kind][k] for k in sorted(common)}
            item["offsetChange"]=after["offset"]-first["offset"]
            peer="content" if kind=="outline" else "outline"
            item["peerStable"]=first[peer]==after[peer]
            require(common and all(y<0 for y in item["deltas"].values()) and item["peerStable"] and
                    (item["offsetChange"]==0 if kind=="outline" else item["offsetChange"]>0),"scroll result unverified")
            first=after
        rec["stage"]="narrow-two-scrolls-confirmed"
        return
