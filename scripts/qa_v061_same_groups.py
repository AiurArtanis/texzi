"""One stored document ID, two Source view records in the same window."""
import hashlib
import json
import re
import time


def stage(doc, seed, rec):
    rows = [f"G{i:03d}  editor group reference {i:03d}" for i in range(1, 97)]
    data = ("\n".join(rows)+"\n").encode("ascii")
    doc.write_bytes(data)
    def view(line, col, y):
        anchor = sum(len(text)+1 for text in rows[:line-1])+col-1
        return {"rich":False, "wrap":False, "tabs":None, "scroll":[0.,float(y)], "selection":[[[anchor,anchor]],0]}
    first, = seed["tabs"]
    first["view"] = view(61,2,1080)
    seed.update(sidebar=False,active=first["id"],split={"id":first["id"],"active":False,"down":False,"view":view(37,5,565)})
    rec["seed"]={"firstId":first["id"],"splitId":seed["split"]["id"],"tabs":len(seed["tabs"]),"first":first["view"],"second":seed["split"]["view"],"bytes":len(data),"sha256":hashlib.sha256(data).hexdigest()}


def observe(rec, snap, invoke, position, check, visible, walk, autoid, require, ad, app, wid, root, private, doc, row):
    names=[f"编辑组 {i}：{doc}（已保存）" for i in (1,2)]
    statuses=["转到行与列，当前第 61 行第 2 列，快捷键 Ctrl+G","转到行与列，当前第 37 行第 5 列，快捷键 Ctrl+G"]
    def record(tag, nodes):
        name=rec["case"]+"-"+tag+"-owned-window.png"
        dst=private/name
        require(not dst.exists(),"duplicate capture")
        check();wr=row()["bounds"]
        info=ad("screenshot","--app",app.name,"--window-id",wid,str(dst));check()
        data=dst.read_bytes()
        require(info.get("format")=="png" and data.startswith(b"\x89PNG\r\n\x1a\n"),"capture unavailable")
        (root/"evidence"/name).write_bytes(data)
        tree=rec["case"]+"-"+tag+"-owned-tree.json"
        (root/"evidence"/tree).write_text(json.dumps(nodes[0],ensure_ascii=False),"utf8")
        return {"file":name,"sha256":hashlib.sha256(data).hexdigest(),"size":[info["width"],info["height"]],"windowBounds":wr,"tree":tree}
    def stable(tag, which):
        for i in range(5):
            ns=snap(tag+"-"+str(i))
            buttons=[[n for n in ns if n.get("role")=="button" and n.get("name")==name and visible(n)] for name in names]
            if all(len(g)==1 for g in buttons) and [j for j,g in enumerate(buttons) if "selected" in (g[0].get("states") or [])]==[which] and position(ns)==[statuses[which]]:break
            time.sleep(.2)
        else:
            require(False,"unconfirmed split group/caret "+tag)
        state={"status":position(ns),"groups":[{k:g[0].get(k) for k in ("name","bounds","states","ref_id")} for g in buttons],"image":record(tag,ns)}
        rec.setdefault("groups",{})[tag]=state
    stable("first",0)
    invoke(snap("click-second"),names[1]);stable("second",1)
    invoke(snap("click-first"),names[0]);stable("returned",0)
    rec["stage"]="same-document-source-groups-returned"
    invoke(snap("open-settings"),"设置")
    def settings(tag):
        ns=snap(tag)
        matches=[n for n in ns if autoid(n)=="texzi.settings.scroll" and visible(n)]
        require(len(matches)==1,"unique settings page unavailable "+tag)
        node=matches[0];box=node["bounds"]
        marks={}
        for n in walk(node):
            b=n.get("bounds") or {}
            name=n.get("name")
            if visible(n) and b.get("width",0)>8 and name and len(name)<80 and box["y"]<=b["y"]<box["y"]+box["height"]:
                marks.setdefault((n.get("role"),name),[]).append(b["y"])
        sample={"landmarks":{" ".join(k):v[0] for k,v in marks.items() if len(v)==1},"viewport":box,"image":record(tag,ns)}
        rec.setdefault("settings",{})[tag]=sample
        return node,sample
    node,before=settings("settings-before")
    ref=node.get("ref_id") or ""
    require("Scroll" in (node.get("available_actions") or []) and re.fullmatch(r"@[^:]+:e\d+",ref),"settings scroll unavailable")
    check();event=ad("scroll",ref,"--direction","down","--amount","2");check()
    rec["settingsScrollReturned"]=True
    node,after=settings("settings-scrolled")
    moved={k for k,y in before["landmarks"].items() if k in after["landmarks"] and after["landmarks"][k]<y-1}
    require(moved and before["viewport"]==after["viewport"],"settings landmarks did not confirm movement")
    ns=snap("before-settings-switch")
    invoke(ns,names[0]);stable("while-settings-inactive",0)
    invoke(snap("return-settings"),"设置标签")
    node,last=settings("settings-returned")
    rec["settingsRestored"]=bool(all(after["landmarks"][k]==last["landmarks"].get(k) for k in moved) and last["viewport"]==after["viewport"])
    rec["stage"]="settings-scroll-return-observed"
