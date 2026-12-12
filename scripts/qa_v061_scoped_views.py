"""Offline selector qualification. No input or system calls."""
import re

BODY="rich-editor-document-scroll"
IDS=(BODY,BODY+".secondary")
SPOT="命令面板（Spotlight）"

def unique(ns, predicate):
    v=[n for n in ns if predicate(n)]
    if len(v)!=1:raise ValueError("not exactly one match")
    return v[0]

def actionable(ns, node, visible, action):
    ref=node.get("ref_id") or ""
    if not (visible(node) and not node.get("identity_unproven") and action in (node.get("available_actions") or []) and re.fullmatch(r"@[^:]+:e\d+",ref) and unique(ns,lambda n:n.get("ref_id")==ref) is node):
        raise ValueError("unusable capability or reference")
    return ref

def panel(ns,tab,visible):
    title=unique(ns, lambda n:n.get("role")=="button" and n.get("name")==SPOT)
    selected=unique(ns, lambda n:n.get("role")=="button" and n.get("name")==tab)
    query=unique(ns, lambda n:n.get("role")=="textfield" and n.get("name")==SPOT)
    focus=unique(ns, lambda n:n.get("role")=="textfield" and "focused" in n.get("states",[]))
    if query is not focus or not visible(query) or "selected" not in selected.get("states",[]):
        raise ValueError("query focus or selected state lost")
    ret={"close":actionable(ns,title,visible,"Click"),"query":actionable(ns,query,visible,"SetValue")}
    if visible(selected) and "Click" in selected.get("available_actions",[]):
        ret["tab"]=actionable(ns,selected,visible,"Click")
    else:
        ret["unavailable"]={"states":selected.get("states"),"actions":selected.get("available_actions")}
    return ret

def paired(ns,autoid,walk,visible):
    result={}
    for ident in IDS:
        node=unique(ns,lambda n:autoid(n)==ident)
        ref=actionable(ns,node,visible,"Scroll")
        box=node["bounds"]
        button=unique(node.get("children",[]),lambda n:n.get("role")=="button" and (n.get("name") or "").startswith("QA120 Alpha QA120 Beta QA120 Gamma QA body. Chapter 01 QA text."))
        bounds=button["bounds"]
        if not (node.get("role")=="group" and box["x"]==bounds["x"] and box["width"]==bounds["width"] and box["height"]<bounds["height"] and box["y"]>=bounds["y"]):
            raise ValueError("viewport or document mismatch")
        headings={}
        for item in walk(node):
            if autoid(item)=="rich-editor-leading-fold" and visible(item):
                key=item.get("name","")
                if not key or key in headings:raise ValueError("missing/duplicate heading")
                headings[key]=item["bounds"]["y"]-box["y"]
        if not headings:raise ValueError("no visible heading")
        result[ident]={"ref":ref,"viewport":box,"document":bounds,"offset":box["y"]-bounds["y"],"headings":headings}
    l,r=(result[k]["viewport"] for k in IDS)
    if l["x"]+l["width"]>r["x"]:raise ValueError("overlapping or reversed")
    return result

def compare(before,after,target):
    if target not in IDS:raise ValueError("unknown target")
    result={}
    for ident in IDS:
        a,b=before[ident],after[ident]
        if a["ref"].split(":")[0]==b["ref"].split(":")[0] or a["viewport"]!=b["viewport"] or any(a["document"][k]!=b["document"][k] for k in ("width","x","height")):raise ValueError("stale or reflowed")
        moved=b["offset"]-a["offset"]
        names=set(a["headings"])&set(b["headings"])
        if not names or any(abs(b["headings"][k]-a["headings"][k]+moved)>1 for k in names):raise ValueError("unmatched landmark")
        if ident==target:
            if moved<=0:raise ValueError("target did not advance")
        elif moved!=0 or a["headings"]!=b["headings"]:raise ValueError("other pane moved")
        result[ident]={"moved":moved,"common":sorted(names)}
    return result
import ctypes,hashlib,struct,json,time
from ctypes import wintypes

def stage(doc,seed,rec):
    t,=seed["tabs"]
    offset=doc.read_bytes().index(b"Chapter 03")+2
    seed["sidebar"]=False
    seed["placement"]["bounds"]["size"]={"width":962,"height":640}
    seed["split"]={"id":t["id"],"down":False,"active":False,"view":{**t["view"],"selection":[[[offset,offset]],0],"scroll":[0.,170.]}}
    rec["splitSeed"]={"id":t["id"],"left":t["view"],"right":seed["split"]["view"],"sha256":hashlib.sha256(doc.read_bytes()).hexdigest()}
    rec["configuredSide"]="left"

def observe(rec,snap,invoke,ad,check,row,visible,autoid,require,root,private,app,hwnd,wid):
    u=ctypes.WinDLL("user32",use_last_error=True)
    u.GetClientRect.argtypes=[wintypes.HWND,ctypes.POINTER(wintypes.RECT)]
    u.GetDpiForWindow.argtypes=[wintypes.HWND]
    rect=wintypes.RECT()
    check()
    require(u.GetClientRect(hwnd,ctypes.byref(rect)),"client bounds")
    dpi=u.GetDpiForWindow(hwnd)
    rec["client"]={"size":[rect.right,rect.bottom],"dpi":dpi}
    require(dpi==96 and rect.right==960 and 636<=rect.bottom<=642,"wrong client size or DPI")
    def walk(n):
        yield n
        for child in n.get("children",[]):yield from walk(child)
    def read(label,prev=None,target=None):
        rec["stage"]=label
        state=None
        for i in range(8):
            ns=snap(label+"-"+str(i))
            try:
                state=paired(ns,autoid,walk,visible)
                if prev:compare(prev,state,target)
                break
            except ValueError:
                time.sleep(.2)
        name="paired-"+label
        tree=name+"-owned-tree.json"
        (root/"evidence"/tree).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
        png=name+"-owned-window.png";dest=private/png
        require(not dest.exists(),"reused proof")
        check()
        bounds=row()["bounds"]
        reply=ad("screenshot","--app",app.name,"--window-id",wid,str(dest))
        check()
        raw=dest.read_bytes()
        require(raw[:8]==bytes.fromhex("89504e470d0a1a0a") and struct.unpack(">II",raw[16:24])==(reply["width"],reply["height"]),"invalid PNG")
        (root/"evidence"/png).write_bytes(raw)
        statuses=[n.get("name") for n in ns if n.get("role")=="button" and (n.get("name") or "").startswith("转到行与列，当前第")]
        frame=rec.setdefault("views",{})[label]={"tree":tree,"png":png,"sha256":hashlib.sha256(raw).hexdigest(),"windowBounds":bounds,"status":statuses}
        state=paired(ns,autoid,walk,visible)
        frame["state"]=state
        require(len(statuses)==1 and not any(n.get('role') in ("dialog","alert") and visible(n) for n in ns),"ambiguous UI")
        if prev:frame["difference"]=compare(prev,state,target)
        fresh=paired(snap(label+"-stable"),autoid,walk,visible)
        for key in IDS:
            require(state[key]["ref"].split(":")[0]!=fresh[key]["ref"].split(":")[0] and all(state[key][k]==fresh[key][k] for k in ("headings","offset","viewport","document")),"unstable pair")
        return fresh
    current=read("initial")
    for ident,label in zip(IDS,("primary","secondary")):
        rec["stage"]="scroll-"+label
        ref=current[ident]["ref"]
        require(all(t["ref"].split(":")[0]!=ref.split(":")[0] for t in rec.get("scrolls",[])),"repeated snapshot")
        entry={"target":ident,"ref":ref,"attempts":1}
        check()
        rec.setdefault("scrolls",[]).append(entry)
        try:
            reply=ad("scroll",ref,"--direction","down","--amount","1")
        except Exception as exc:
            entry["refusal"]=getattr(exc,"report",None)
            raise
        entry.update(returned=True,disposition=reply.get("disposition"))
        check()
        current=read(label,current,ident)
    rec["stage"]="pair-observed"
