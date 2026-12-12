import hashlib
import re
import time


def observe(rec,snap,invoke,visible,require,walk,ad,check,root,private,app,wid):
    case=rec["case"]
    def state(label):
        nodes=snap(label)
        names=lambda n:n.get("name") or ""
        slim=lambda n:{k:n.get(k) for k in ("name","role","bounds","states","ref_id","available_actions")}
        tabs=[n for n in nodes if n.get("role")=="button" and names(n)=="设置标签" and visible(n)]
        buttons=[n for n in nodes if n.get("role")=="button" and names(n)=="关闭设置标签" and visible(n)]
        row={"count":len(tabs),"selected":sum("selected" in (n.get("states") or []) for n in tabs),"closeCount":len(buttons),
             "groups":[slim(n) for n in nodes if names(n).startswith("编辑组 ") and n.get("role")=="button" and visible(n)],
             "untitled":[slim(n) for n in nodes if "未命名" in names(n) and visible(n)],
             "positions":[names(n) for n in nodes if names(n).startswith("转到行与列，当前第") and visible(n)],
             "focus":[slim(n) for n in nodes if "focused" in (n.get("states") or []) and visible(n)]}
        rec.setdefault("checkpoints",{})[label]=row
        return nodes,row
    def png(tag):
        check();name=case+"-"+tag+"-owned-window.png";f=private/name;require(not f.exists(),"duplicate frame")
        meta=ad("screenshot","--app",app.name,"--window-id",wid,str(f));check();data=f.read_bytes()
        require(data.startswith(b"\x89PNG\r\n\x1a\n") and meta.get("format")=="png","missing PNG")
        (root/"evidence"/name).write_bytes(data)
        rec.setdefault("frames",{})[tag]={"file":name,"sha256":hashlib.sha256(data).hexdigest(),"size":[meta["width"],meta["height"]]}
    ns,pre=state("initial")
    require(not pre["count"] and not pre["closeCount"],"preexisting settings")
    if case=="settings-empty":
        require(any(n["role"]=="button" and "selected" in (n["states"] or []) for n in pre["untitled"]),"no confirmed empty buffer")
    else:
        require(len(pre["groups"])==2 and any("QA117-B.md" in n["name"] and "selected" in (n["states"] or []) for n in pre["groups"]),"split pair not bound")
    png("initial")
    for tag in ("opened","opened-again"):
        invoke(ns,"设置")
        ns,now=state(tag)
        require((now["count"],now["selected"],now["closeCount"])==(1,1,1),"settings not uniquely selected")
    invoke(ns,"关闭设置标签");ns,post=state("closed")
    require(post["count"]==post["closeCount"]==0,"settings still open")
    png("closed")
    rec["stage"]="settings-roundtrip"
