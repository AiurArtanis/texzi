"""Observe only the synthetic R20 workbench's menu or unset document identity."""
import hashlib
import json
import re
import time


def observe(rec,snap,invoke,visible,ad,check,require,root,private,app,wid,row):
    right,down="向右拆分编辑组","向下拆分编辑组"
    names=(right,down)
    def profile(node):
        return {k: node.get(k) for k in ("name","role","states","bounds","ref_id","available_actions")}
    def read(tag):
        nodes=snap(tag)
        def match(p):
            return [profile(n) for n in nodes if p(n) and visible(n)]
        state={
            "trigger":match(lambda n:n.get("role")=="menubutton" and n.get("name") in names),
            "items":match(lambda n:n.get("role") in ("menuitem","menuitemradio","radiomenuitem") and n.get("name") in names),
            "directionNodes":match(lambda n:n.get("name") in names),
            "groups":match(lambda n:n.get("role")=="button" and re.match(r"^编辑组 [12]：",n.get("name") or "")),
            "untitled":match(lambda n:"未命名" in (n.get("name") or "")),
            "focus":match(lambda n:"focused" in (n.get("states") or [])),
            "settings":match(lambda n:n.get("role")=="button" and n.get("name")=="设置标签")
        }
        rec.setdefault("states",{})[tag]=state
        return nodes,state
    def preserve(nodes,tag):
        name=rec["case"]+"-"+tag
        tree=name+"-owned-tree.json"
        (root/"evidence"/tree).write_text(json.dumps(nodes[0],ensure_ascii=False),"utf8")
        png=name+"-owned-window.png";dst=private/png
        require(not dst.exists(),"duplicate shot")
        check();bound=row()["bounds"];info=ad("screenshot","--app",app.name,"--window-id",wid,str(dst));check()
        raw=dst.read_bytes()
        require(info.get("format")=="png" and raw.startswith(b"\x89PNG\r\n\x1a\n"),"missing window frame")
        (root/"evidence"/png).write_bytes(raw)
        rec.setdefault("images",{})[tag]={"file":png,"tree":tree,"sha256":hashlib.sha256(raw).hexdigest(),"size":[info["width"],info["height"]],"windowBounds":bound}
    def act(node,command):
        ref=node.get("ref_id") or ""
        require(command.title() in (node.get("available_actions") or []) and re.fullmatch(r"@[^:]+:e\d+",ref),"scoped "+command+" unavailable")
        check()
        event={"command":command,"ref":ref,"role":node["role"],"name":node["name"],"returned":False}
        rec.setdefault("menuDelivery",[]).append(event)
        try: result=ad(command,ref)
        except Exception as exc:
            event["error"]=getattr(exc,"report",None)
            raise
        event.update(returned=True,disposition=result.get("disposition"),steps=result.get("steps"))
        check()
    def trigger(s):
        require(len(s["trigger"])==1,"unbound split trigger")
        node=s["trigger"][0];bounds=node["bounds"]
        require(bounds["width"]==24 and bounds["height"]==24 and node["name"]==right,"unexpected split control")
        return node

    if rec["case"]=="r20-untitled":
        for phase in ("initial","returned"):
            ns,s=read(phase)
            preserve(ns,phase)
            tabs=[n for n in s["untitled"] if n["role"]=="button" and n["name"]=="未命名-1（未落盘）" and "selected" in (n["states"] or [])]
            crumb=[n for n in s["untitled"] if n["role"]=="statictext" and n["name"]=="未命名-1"]
            require(len(tabs)==len(crumb)==1 and not any("未命名-2" in n["name"] for n in s["untitled"]),"untitled tab and displayed name differ")
            if phase=="initial":
                invoke(snap("before-settings"),"设置")
                nodes,state=read("settings")
                require(len(state["settings"])==1 and "selected" in (state["settings"][0]["states"] or []),"settings did not open")
                invoke(nodes,"关闭设置标签")
        rec["stage"]="untitled-number-confirmed"
        return
    for phase,cmd in (("initial","expand"),("expanded","collapse"),("collapsed","expand"),("expanded-again","click")):
        ns,s=read(phase);preserve(ns,phase)
        ns,s=read("action-"+phase)
        header=trigger(s)
        require(not s["groups"],"split already present")
        expected=2 if phase.startswith("expanded") else 0
        require(len(s["items"])==expected and (not expected or set(n["name"] for n in s["items"])==set(names)),"direction menu count mismatch")
        act(next(n for n in s["items"] if n["name"]==down) if cmd=="click" else header,cmd)
    for i in range(5):
        ns,s=read("after-choice-"+str(i))
        if len(s["groups"])==2 and not s["items"]:break
        time.sleep(.15)
    preserve(ns,"final")
    require(len(s["groups"])==2 and not s["items"],"two resulting groups unavailable")
    rec["stage"]="expand-collapse-choice-bound"
