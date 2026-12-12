"""Observe the unmodified R22 scan card above two private source views."""
import hashlib
import json
import re
import time


def split_stage(active, project, wide, seed, rec):
    left = project/"QA94-left.md"
    def draft(path, side, line, col, key):
        lines = [f"{side}{i:02d}  {side}ow-{i:02d}" for i in range(1,49)]
        data = ("\n".join(lines)+"\n").encode("ascii")
        path.write_bytes(data)
        offset = sum(len(t)+1 for t in lines[:line-1])+col-1
        rec.setdefault("anchors", {})[side] = {"line":line, "column":col, "byte":offset,
            "marker":lines[line-1], "sha256":hashlib.sha256(data).hexdigest()}
        return dict(seed["tabs"][0],id=key,path=wide(path),view={
            "rich":False, "wrap":False, "tabs":None, "scroll":[0.,0.], "selection":[[[offset,offset]],0]})
    a = draft(left,"L",3,2,21)
    b = draft(active,"R",19,6,22)
    seed.update(active=21,tabs=[a,b],sidebar=False,split={"id":22,"active":True,"down":False,"view":b["view"]})
    seed["placement"]["bounds"]["size"]["width"]=560
    assert len({left.resolve(),active.resolve()})==2 and all(f.resolve().parent==project.resolve() for f in (left,active))
    return left


def observe(rec,snap,invoke,visible,require,autoid,ad,check,root,private,app,wid,row,position):
    warning="警告：目录扫描已达上限"
    command="命令面板（Spotlight）"
    scope="搜索范围：文件"
    doc="QA94-active.md"
    goal="转到行与列，当前第 19 行第 6 列，快捷键 Ctrl+G"
    def exact(ns,name,roles):
        return [n for n in ns if n.get("name")==name and n.get("role") in roles]
    def cards(ns):
        return [n for n in ns if autoid(n)=="texzi.notifications.card" or n.get("name")==warning]
    def badge(ns):
        return [n for n in ns if autoid(n)=="texzi.notifications.collapsed" or "条通知暂时收起" in (n.get("name") or "")]
    def only(ns,name,roles):
        hits=exact(ns,name,roles)
        require(len(hits)==1 and visible(hits[0]) and "Click" in hits[0].get("available_actions",[]),"target not unique or clickable: "+name)
    def capture(tag,ns):
        label="scan-split-"+tag
        raw=json.dumps(ns[0],ensure_ascii=False).encode()
        (root/"evidence"/(label+"-owned-tree.json")).write_bytes(raw)
        entry=rec.setdefault("frames",{})[tag]={"treeSHA":hashlib.sha256(raw).hexdigest(),"time":time.monotonic(),"status":position(ns),"cardCount":len(cards(ns)),"badgeCount":len(badge(ns)),"window":row()["bounds"]}
        name=label+"-owned-window.png"
        dest=private/name
        require(not dest.exists(),"duplicate capture")
        check()
        info=ad("screenshot","--app",app.name,"--window-id",wid,str(dest))
        check()
        data=dest.read_bytes()
        require(info.get("format")=="png" and data.startswith(b"\x89PNG\r\n\x1a\n"),"missing PNG")
        (root/"evidence"/name).write_bytes(data)
        entry.update(pngSHA=hashlib.sha256(data).hexdigest(),size=[info["width"],info["height"]],end=time.monotonic())
    def ready(ns):
        focus=[n for n in ns if n.get("role")=="textfield" and "focused" in n.get("states",[]) and visible(n)]
        x=ns[0]["bounds"]["x"]+ns[0]["bounds"]["width"]/2
        if len(focus)!=1:return False
        b=focus[0]["bounds"]
        # Previous verified warning x=[219,579), y=[566,633). Only proceed if insertion point falls in it.
        if not (219<=b["x"]<579 and 566<=b["y"] and b["y"]+b["height"]<=633):return False
        if b["x"]!=436 or b["y"]!=579 or b["height"]!=24:return False
        return (position(ns)==[goal] and len(focus)==1 and focus[0]["bounds"]["x"]>x
                and all(any(n.get("role")=="button" and v["marker"] in (n.get("name") or "") for n in ns) for v in rec["anchors"].values())
                and len([n for n in ns if n.get("role")=="slider" and n.get("name")=="左右编辑组分隔线"])==1)
    rec["stage"]="initial-dual-source"
    for i in range(5):
        ns=snap("initial-"+str(i))
        if ready(ns):break
        time.sleep(.2)
    capture("initial",ns)
    require(ready(ns) and not cards(ns) and not badge(ns) and rec["frames"]["initial"]["size"]==[560,640],"right source, size or caret not confirmed")
    rec["stage"]="open-command"
    ns=snap("open")
    require(ready(ns),"initial state changed")
    only(ns,command,("button",));invoke(ns,command)
    rec["stage"]="select-files"
    ns=snap("file-scope")
    only(ns,scope,("button",))
    if "selected" not in exact(ns,scope,("button",))[0].get("states",[]):invoke(ns,scope)
    def settled(ns):
        opts=exact(ns,scope,("button",))
        return (len(opts)==1 and "selected" in opts[0].get("states",[]) and not cards(ns)
                and any("部分结果未列出" in (n.get("name") or "") and visible(n) for n in ns)
                and any(n.get("name")=="2001 项结果" for n in ns))
    rec["stage"]="wait-truncation"
    for i in range(10):
        ns=snap("files-"+str(i))
        if settled(ns):break
        time.sleep(.24)
    capture("files",ns)
    require(settled(ns),"files scope did not settle with two opened files and limit")
    ns=snap("current-result")
    require(settled(ns),"files scope changed")
    rec["stage"]="click-current-only"
    only(ns,doc,("option","listitem"))
    invoke(ns,doc,("option","listitem"))
    start=time.monotonic()
    rec["stage"]="notice"
    for i in range(4):
        ns=snap("notice-"+str(i))
        if badge(ns) or cards(ns):break
        time.sleep(.12)
    capture("notice",ns)
    require(not exact(ns,scope,("button",)),"panel remained open")
    caption="转到行与列"
    label="目标行号或行:列"
    accept="转到指定行列"
    value="13:6"
    dest_status="转到行与列，当前第 13 行第 6 列，快捷键 Ctrl+G"
    right="".join(f"R{i:02d}  Row-{i:02d}\n" for i in range(1,49))
    def walk(node):
        yield node
        for c in node.get("children",[]):yield from walk(c)
    def right_focused(ns):
        focused=[n for n in ns if n.get("role")=="textfield" and "focused" in n.get("states",[]) and visible(n)]
        return len(focused)==1 and focused[0].get("name")==right
    def collapsed(ns):
        return (ready(ns) and right_focused(ns) and not cards(ns) and len(badge(ns))==1
                and badge(ns)[0].get("name")=="1 条通知暂时收起" and visible(badge(ns)[0])
                and autoid(badge(ns)[0])=="texzi.notifications.collapsed")
    def dialog(ns):
        ds=exact(ns,caption,("dialog",))
        if len(ds)!=1 or not visible(ds[0]):return []
        return list(walk(ds[0]))
    def field(ns):
        hits=exact(ns,label,("textfield","textbox"))
        if len(hits)!=1 or hits[0] not in dialog(ns):return None
        n=hits[0]
        return n if visible(n) and "SetValue" in (n.get("available_actions") or []) else None
    def entered(ns):
        n=field(ns)
        v=n.get("value") if n else None
        if isinstance(v,dict):v=v.get("text") or v.get("value")
        return v
    rec["stage"]="status-entry"
    ns=snap("status-button")
    require(collapsed(ns) and not dialog(ns),"no confirmed focused 19:6 with one collapsed notice")
    only(ns,goal,("button",));invoke(ns,goal)
    rec["stage"]="goto-field"
    for i in range(5):
        ns=snap("goto-open-"+str(i))
        if field(ns):break
        time.sleep(.18)
    capture("dialog",ns)
    ns=snap("goto-edit")
    n=field(ns)
    require(n is not None and re.fullmatch(r"@[^:]+:e\d+",n.get("ref_id") or ""),"no uniquely scoped coordinate field")
    ref=n["ref_id"]
    event={"name":label,"action":"set-value","value":value,"ref":ref,"attempts":1,"returned":False}
    rec["actions"].append(event)
    check()
    try:response=ad("set-value",ref,value)
    except Exception as ex:
        event["error"]=getattr(ex,"report",{"class":type(ex).__name__})
        raise
    event.update(returned=True,disposition=response.get("disposition"))
    check()
    ns=snap("goto-value")
    capture("value",ns)
    rec["stage"]="coordinate-confirm"
    ns=snap("goto-confirm")
    event["readback"]=entered(ns)==value
    require(event["readback"],"value not independently observed")
    only(ns,accept,("button",))
    only(dialog(ns),accept,("button",))
    invoke(dialog(ns),accept)
    start=time.monotonic()
    rec["stage"]="after-coordinate"
    def sample(tag):
        t=time.monotonic()
        ns=snap(tag)
        rec.setdefault("progress",[]).append(dict(tag=tag,lower=t-start,upper=time.monotonic()-start,
             position=position(ns),focus=right_focused(ns),card=[n.get("name") for n in cards(ns)],
             badge=[n.get("name") for n in badge(ns)],dialog=bool(dialog(ns))))
        return ns
    ns=sample("submitted")
    capture("submitted",ns)
    for delay in (1.0,3.0,5.5,8.5,11.0):
        time.sleep(max(0,start+delay-time.monotonic()))
        ns=sample("wait-"+str(delay))
        if cards(ns) and not rec["frames"]["submitted"]["cardCount"] and "late" not in rec["frames"]:
            capture("late",ns)
        if delay>=3 and not cards(ns) and not badge(ns) and any(p["card"] for p in rec["progress"]):
            break
    capture("last",ns)
    rec["finalReadback"]={"goal":position(ns)==[dest_status],"rightFocus":right_focused(ns),
        "dialogClosed":not dialog(ns),"card":len(cards(ns)),"badge":len(badge(ns))}
    rec["stage"]="completed-bounded-readback"
