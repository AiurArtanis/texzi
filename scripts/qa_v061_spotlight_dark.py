"""R23, current synthetic Rich document only. All controls are semantic references."""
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
    def body_focus(ns):
        scopes=[n for n in ns if autoid(n)=="rich-editor-document-scroll" and visible(n)]
        fields=[n for n in ns if n.get("role")=="textfield" and visible(n) and "focused" in n.get("states",[])]
        if len(scopes)!=1 or len(fields)!=1 or any(n.get("role")=="textfield" and n.get("name")==trigger for n in ns):return False
        vp=scopes[0]["bounds"]; b=fields[0]["bounds"]
        return all(vp[k]<=b[k] and b[k]+b[d]<=vp[k]+vp[d] for k,d in (("x","width"),("y","height")))
    def editor(ns):
        return book(ns) and body_focus(ns)
    def invoke_top(ns):
        btns=[n for n in ns if n.get("role")=="button" and n.get("name")==trigger]
        require(len(btns)==1 and visible(btns[0]),"no unique visible button")
        ref=btns[0].get("ref_id")
        require(ref and sum(n.get("ref_id")==ref for n in ns)==1 and
                not any(a["ref"]==ref for a in rec.get("actions",[])) and
                not any(n.get("role") in ("alert","dialog") and visible(n) for n in ns),"ineligible or stale")
        action(ns,trigger)
    rec["stage"]="initial"
    ns=poll("before",editor)
    save(ns,"before")
    require(editor(ns),"initial focus missing")
    rect=exact(ns,trigger)[0]["bounds"]
    rec["stage"]="open"
    invoke_top(ns)
    def opened(ns):
        fields=exact(ns,trigger,"textfield")
        return len(fields)==1 and "focused" in fields[0].get("states",[]) and len(exact(ns,scope))==1 and len(exact(ns,trigger))==1
    ns=poll("open",opened)
    save(ns,"open")
    require(opened(ns) and exact(ns,trigger)[0]["bounds"]==rect,"open dialog or button not proven")
    rec["stage"]="close-via-title-bar"
    invoke_top(ns)
    ns=poll("after",editor)
    save(ns,"after")
    rec.update(textfieldGone=not any(n.get("role")=="textfield" and n.get("name")==trigger for n in ns),
               bookActive=book(ns),bodyFocused=body_focus(ns))
    require(editor(ns),"close or focus not confirmed")
    rec["stage"]="title-toggle-returned"
