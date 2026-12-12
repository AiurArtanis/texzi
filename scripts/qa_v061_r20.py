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
    for number in range(1,4):
        phase=f"draft-{number}"
        ns,state=read(phase)
        preserve(ns,phase)
        names={f"未命名-{i}（未落盘）" for i in range(1,number+1)}
        tabs=[n for n in state["untitled"] if n["role"]=="button" and re.fullmatch(r"未命名-\d+（未落盘）",n.get("name") or "")]
        selected=[n["name"] for n in tabs if "selected" in (n.get("states") or [])]
        active=f"未命名-{number}"
        title=row()["title"]
        layout="切换到现代布局" if rec["case"]=="drafts-bookshelf" else "切换到书架布局"
        rec.setdefault("observed",[]).append({"active":active,"title":title,"tabs":tabs,"layoutSwitch":sum(n.get("name")==layout and visible(n) for n in ns),"activeLabel":sum(n.get("name")==active and n.get("role")=="statictext" and visible(n) for n in ns)})
        require(len(tabs)==number and len({n["ref_id"] for n in tabs})==number and {n["name"] for n in tabs}==names and selected==[active+"（未落盘）"],"draft identities or selection differ")
        require(title.startswith(active+" — ") and rec["observed"][-1]["layoutSwitch"]==1,"active window title or layout differs")
        if number<3:invoke(snap("new-action-"+str(number)),"新建标签")
    rec["stage"]="three-distinct-unsaved-tabs"
