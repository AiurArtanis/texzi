"""R22, current synthetic Rich document only. All controls are semantic references."""
import hashlib
import json
import re
import time


def observe(rec,snap,invoke,visible,ad,check,require,root,private,app,wid,row,autoid,doc,files,file_id,Refused):
    target=doc.name
    scope="搜索范围：文件"
    current="转到行与列，当前第 1 行第 3 列，快捷键 Ctrl+G"
    trigger="命令面板（Spotlight）"
    def exact(nodes,name,role="button"):
        return [n for n in nodes if n.get("name")==name and n.get("role")==role and visible(n)]
    def book(ns):
        tabs=exact(ns,target+"（已保存）")
        return (len(tabs)==1 and "selected" in tabs[0].get("states",[]) and
                len(exact(ns,current))==1 and len(exact(ns,trigger))==1 and not exact(ns,scope) and
                any(n.get("role")=="button" and (n.get("name") or "").startswith("QA120 Alpha QA120 Beta QA120 Gamma") and visible(n) for n in ns))
    def save(ns,tag):
        tree=tag+"-owned-tree.json"
        (root/"evidence"/tree).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
        png=tag+"-owned-window.png"
        dst=private/png
        require(not dst.exists(),"capture collision")
        check()
        info=ad("screenshot","--app",app.name,"--window-id",wid,str(dst))
        check()
        raw=dst.read_bytes()
        require(info.get("format")=="png" and raw[:8]==bytes.fromhex("89504e470d0a1a0a"),"owned PNG absent")
        (root/"evidence"/png).write_bytes(raw)
        def small(n):return {k:n.get(k) for k in ("role","name","bounds","ref_id","states","available_actions")}
        rec.setdefault("images",{})[tag]={"tree":tree,"png":png,"sha":hashlib.sha256(raw).hexdigest(),"size":[info["width"],info["height"]],
            "focus":[small(n) for n in ns if n.get("role")!="window" and "focused" in n.get("states",[])],
            "possibleDismiss":[small(n) for n in ns if autoid(n)=="texzi.spotlight.scrim" or n.get("name") in ("取消","关闭命令面板","关闭 Spotlight","关闭遮罩")],
            "current":book(ns),"filesUnchanged":[file_id(p) for p in files]==rec["originalFiles"]}
        require(rec["images"][tag]["filesUnchanged"],"synthetic files changed")
    def poll(tag,ready):
        for i in range(6):
            ns=snap(tag+"-"+str(i))
            if ready(ns):break
            time.sleep(.2)
        return ns
    def action(ns,name,role="button"):
        hits=exact(ns,name,role)
        require(len(hits)==1 and not hits[0].get("identity_unproven") and "Click" in hits[0].get("available_actions",[]),"unqualified "+name)
        invoke(ns,name,(role,))
    def results(ns):
        return [n for n in ns if n.get("role") in ("listitem","option") and (n.get("name")==target or (n.get("name") or "").startswith(target+" ")) and visible(n)]
    rec["stage"]="read-single-rich"
    ns=poll("before",book)
    save(ns,"before")
    require(book(ns),"active Rich file, chapter, position or trigger unavailable")
    rec["stage"]="open-spotlight"
    action(ns,trigger)
    ns=poll("panel",lambda a:len(exact(a,scope))==1 and bool(results(a)))
    save(ns,"open")
    require(len(exact(ns,scope))==1,"file scope not bound")
    if "selected" not in exact(ns,scope)[0].get("states",[]):
        action(ns,scope)
        ns=poll("results",lambda a:len(exact(a,scope))==1 and "selected" in exact(a,scope)[0].get("states",[]) and bool(results(a)))
        save(ns,"files")
    rec["stage"]="return-via-current-result"
    ns=snap("current-file-action")
    items=results(ns)
    require(len(exact(ns,scope))==1 and "selected" in exact(ns,scope)[0].get("states",[]) and len(items)==1 and sum(n.get("role")==items[0]["role"] and n.get("name")==items[0]["name"] for n in ns)==1,"open-file result unavailable")
    action(ns,items[0]["name"],items[0]["role"])
    ns=poll("after",book)
    save(ns,"after")
    require(book(ns),"selected file, first chapter or 1:3 did not return")
    rec["stage"]="spotlight-returned"
    # File-tree evidence is optional. Never act on a result inside Spotlight.
    folder="QA71-folder"
    rec["folder"]="unavailable"
    for label,expected in (("expanded",1),("collapsed",0)):
        ns=snap("before-"+label)
        rows=exact(ns,folder)
        if not (book(ns) and len(rows)==1 and "Click" in rows[0].get("available_actions",[]) and
                not rows[0].get("identity_unproven") and re.fullmatch(r"@[^:]+:e\d+",rows[0].get("ref_id","")) and
                len(exact(ns,"neighbor.md"))==1-expected):
            break
        try:action(ns,folder)
        except Refused as exc:
            rec["folderRefused"]=exc.report
            break
        ns=poll(label,lambda a:book(a) and len(exact(a,"neighbor.md"))==expected)
        save(ns,label)
        if not book(ns) or len(exact(ns,"neighbor.md"))!=expected:break
        rec["folder"]=label

