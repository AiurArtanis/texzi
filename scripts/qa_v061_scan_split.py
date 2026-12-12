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
    right="".join(f"R{i:02d}  Row-{i:02d}\n" for i in range(1,49))
    def status(tag):
        check()
        info=row()
        require(info and info["id"]==wid,"missing original window")
        state={k:info.get(k) for k in ("id","pid","process_instance","is_focused","visible","accessible","minimized","bounds")}
        rec.setdefault("owned",{})[tag]=state
        return state
    def focused(ns):
        hits=[n for n in ns if n.get("role")=="textfield" and "focused" in n.get("states",[]) and visible(n)]
        return hits[0]["bounds"] if len(hits)==1 and hits[0].get("name")==right else None
    def covered(ns):
        return (ready(ns) and focused(ns) and not cards(ns) and len(badge(ns))==1
                and badge(ns)[0].get("name")=="1 条通知暂时收起" and visible(badge(ns)[0])
                and autoid(badge(ns)[0])=="texzi.notifications.collapsed")
    rec["stage"]="resize-preflight"
    require(covered(ns),"19:6 or collapsed count unavailable")
    pre=status("pre")
    ds=ad("list-displays")
    if isinstance(ds,dict):ds=ds.get("displays")
    require(isinstance(ds,list) and len(ds)==1 and ds[0].get("is_primary") and ds[0].get("scale")==1,"no single 96 dpi hosted display")
    display=ds[0]["bounds"]
    # AD exposes monitor bounds, not rcWork. Reserve a lower strip for taskbar space.
    b=pre["bounds"]
    margin=48
    width=420
    height=min(760,int(display["y"]+display["height"]-margin-b["y"]))
    rec["space"]={"display":display,"scale":ds[0]["scale"],"reservedBottom":margin}
    require(display["x"]<=b["x"] and b["x"]+b["width"]<=display["x"]+display["width"] and display["y"]<=b["y"] and height>b["height"],"display limits")
    ns=snap("pre-resize")
    now=status("immediate")
    require(covered(ns) and now==pre and now["is_focused"] and now["visible"] and not now["minimized"],"owner or active position changed")
    event={"action":"resize-window","window":wid,"width":width,"height":height,"attempts":1,"returned":False}
    rec["actions"].append(event)
    rec["stage"]="resize"
    try:
        reply=ad("resize-window","--window-id",wid,"--width",str(width),"--height",str(height))
    except Exception as ex:
        event["error"]=getattr(ex,"report",type(ex).__name__)
        raise
    event.update(returned=True,report={k:reply.get(k) for k in ("action","disposition","width","height","verified","delivery","target","steps")})
    start=time.monotonic()
    status("immediate-after")
    rec["stage"]="readback"
    def sample(tag):
        lower=time.monotonic()-start
        ns=snap(tag)
        rec.setdefault("progress",[]).append({"tag":tag,"low":lower,"high":time.monotonic()-start,
             "status":position(ns),"focus":focused(ns),"cards":[n["bounds"] for n in cards(ns)],
             "badge":[n.get("name") for n in badge(ns)]})
        status(tag)
        return ns
    ns=sample("resized")
    capture("resized",ns)
    for delay in (1.2,3.2,5.7,8.5,11.0):
        time.sleep(max(0,start+delay-time.monotonic()))
        ns=sample("wait-"+str(delay))
        if cards(ns) and not rec["frames"]["resized"]["cardCount"] and "late" not in rec["frames"]:
            capture("late",ns)
        if delay>=3 and not cards(ns) and not badge(ns) and any(p["cards"] for p in rec["progress"]):break
    capture("last",ns)
    status("final")
    rec["stage"]="resize-readback-finished"
