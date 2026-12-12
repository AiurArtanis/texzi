"""R23 dark Explorer selection only, using the same owned dark profile. All controls are semantic references."""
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
    explorer="资源管理器"
    folder="QA71-folder"
    def match(ns,expanded,selected):
        controls=exact(ns,explorer)
        return (book(ns) and len(controls)==1 and ("selected" in controls[0].get("states",[]))==selected and
            len(exact(ns,folder))==int(selected) and len(exact(ns,"neighbor.md"))==int(expanded) and
            len(exact(ns,target))==int(selected))
    for tag,expanded,selected,name in (("selected",False,True,explorer),("inactive",False,False,None)):
        rec["stage"]=tag
        ns=poll(tag,lambda nodes:match(nodes,expanded,selected))
        save(ns,tag)
        require(match(ns,expanded,selected),"missing Explorer or tree evidence at "+tag)
        if name:
            ns=snap("target-"+tag)
            require(match(ns,expanded,selected) and len([n for n in ns if n.get("name")==name and n.get("role")=="button"])==1,"nonunique scoped control")
            button=exact(ns,name)[0]
            require(button.get("ref_id") and sum(n.get("ref_id")==button["ref_id"] for n in ns)==1 and
                    not any(n.get("role") in ("dialog","alert") and visible(n) for n in ns),"unsafe target")
            action(ns,name)
            time.sleep(.35)
    rec["stage"]="dark-explorer-deselected"
