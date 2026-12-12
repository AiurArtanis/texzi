"""Only the private candidate rich document view and two named tabs."""
import hashlib
import json
import re
import time


def seed_views(root,seed,wide):
    out={}
    tabs=[]
    for tag,anchor,column,requested in (("A",17,4,555),("B",10,6,260)):
        file=root/("QA117-"+tag+".md")
        paragraphs=[("# " if i%5==1 else "")+f"{tag}{i:02d} paragraph {tag} section {i:02d}." for i in range(1,49)]
        text="\n\n".join(paragraphs)+"\n"
        assert not paragraphs[anchor-1].startswith("#")
        source=text.index(paragraphs[anchor-1])+column-1
        file.write_bytes(text.encode("ascii"))
        tabs.append({"id":21+len(tabs),"path":wide(file),"draft":None,"blank":None,"view":{"rich":True,"wrap":None,"tabs":None,"selection":[[[source,source]],0],"scroll":[0.,float(requested)]}})
        out[tag]={"file":file.name,"source":source,"line":anchor*2-1,"column":column,"scroll":requested,"sha":hashlib.sha256(file.read_bytes()).hexdigest()}
    seed.update(active=21,tabs=tabs,sidebar=False,folder=None)
    return out


def observe(rec,snap,invoke,visible,ad,check,require,root,private,app,wid,autoid,walk,Refused,hwnd=None):
    def inspect(ns,tag):
        title=rec["anchors"][tag]
        status=f"转到行与列，当前第 {title['line']} 行第 {title['column']} 列，快捷键 Ctrl+G"
        surface=[n for n in ns if autoid(n)=="rich-editor-document-scroll"]
        if len(surface)!=1 or not visible(surface[0]):return None
        ss=list(walk(surface[0]))
        buttons=[n for n in ns if n.get("role")=="button" and visible(n)]
        labels=[n["name"] for n in buttons if "selected" in n.get("states",[]) and (n.get("name") or "").endswith("（已保存）")]
        bodies=[n for n in ss if n.get("role")=="button" and (n.get("name") or "").startswith(f"{tag}01 paragraph {tag} section 01.")]
        focus=[n for n in ns if n.get("role")=="textfield" and "focused" in n.get("states",[]) and visible(n)]
        if len(bodies)!=1 or labels!=[title["file"]+"（已保存）"] or sum(n.get("name")==status for n in buttons)!=1 or sum(n.get("name")=="切换到纯文本" for n in buttons)!=1:
            return None
        layout="切换到现代布局" if rec["case"]=="rich-shelf" else "切换到书架布局"
        if ns[0].get("name")!=title["file"]+" — texzi" or not any(n.get("name")==layout for n in buttons):return None
        if any(n.get("role") in ("dialog","alert") and visible(n) for n in ns):return None
        landmarks={n.get("name"):n["bounds"]["y"] for n in ss if visible(n) and autoid(n)=="rich-editor-leading-fold"}
        s=surface[0];view=s["bounds"]
        return {"tag":tag,"active":labels,"status":status,"viewport":view,"document":bodies[0]["bounds"],"offset":view["y"]-bodies[0]["bounds"]["y"],
                "landmarks":landmarks,"fieldInBody":len(focus)==1 and all(view[k]<=focus[0]["bounds"][k] and focus[0]["bounds"][k]+focus[0]["bounds"][dim]<=view[k]+view[dim] for k,dim in (("x","width"),("y","height"))),
                "focus":[n["bounds"] for n in focus]}
    def read(tag,label):
        rec["stage"]=label
        for i in range(7):
            ns=snap(label+str(i));state=inspect(ns,tag)
            if state and state["fieldInBody"] and state["landmarks"]:break
            time.sleep(.2)
        label=rec["case"]+"-"+label
        tree=label+"-owned-tree.json";(root/"evidence"/tree).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
        png=label+"-owned-window.png";dst=private/png
        require(not dst.exists(),"duplicate shot")
        check()
        info=ad("screenshot","--app",app.name,"--window-id",wid,str(dst))
        check()
        raw=dst.read_bytes()
        require(info.get("format")=="png" and raw[:8]==bytes.fromhex("89504e470d0a1a0a"),"owned PNG unavailable")
        (root/"evidence"/png).write_bytes(raw)
        rec.setdefault("frames",{})[label.removeprefix(rec["case"]+"-")]={"tree":tree,"png":png,"sha256":hashlib.sha256(raw).hexdigest(),"state":state}
        require(state,"rich selection or mode not proven")
        ns=snap(label+"-confirmed");current=inspect(ns,tag)
        require(current and current["status"]==state["status"] and current["landmarks"]==state["landmarks"] and current["offset"]==state["offset"],"unstable rich readback")
        require(current["fieldInBody"] and state["fieldInBody"],"no sole focused Rich editor")
        return ns,state
    from pathlib import Path
    import runpy
    helper=runpy.run_path(str(Path(__file__).with_name("query_scope.py")))
    A,B,SPOT,tab_ref,sheet,closed,unique,fresh=(helper[k] for k in ("A","B","SPOT","tab_ref","sheet","closed","unique","fresh"))
    def used():
        return [x["ref"] for x in rec.get("actions",[])]
    def compare(a,b):
        return {k:a[k]==b[k] for k in ("status","active","document","viewport","offset","landmarks","fieldInBody","focus")}
    if rec["case"]=="rich-drawer":
        import ctypes
        from ctypes import wintypes as W
        user=ctypes.WinDLL("user32",use_last_error=True)
        user.GetClientRect.argtypes=[W.HWND,ctypes.POINTER(W.RECT)]
        user.GetDpiForWindow.argtypes=[W.HWND]
        rect=W.RECT()
        check()
        require(user.GetClientRect(hwnd,ctypes.byref(rect)),"client bounds unavailable")
        dpi=user.GetDpiForWindow(hwnd)
        rec["client"]={"width":rect.right,"height":rect.bottom,"dpi":dpi}
        require(dpi==96 and 418<=rect.right<=422,"not expected compact client")
        drawer="关闭资源管理器"
        nav="资源管理器"
        def eligible(ns,label):
            node=unique(ns,"button",label)
            return fresh(ns,node,visible,"Click",used())
        status="转到行与列，当前第 33 行第 4 列，快捷键 Ctrl+G"
        def editor(ns):
            vs=[n for n in ns if autoid(n)=="rich-editor-document-scroll" and visible(n)]
            focus=[n for n in ns[1:] if "focused" in n.get("states",[])]
            if len(vs)!=1 or len(focus)!=1 or focus[0].get("role")!="textfield" or not visible(focus[0]):return None
            view=vs[0];box=view["bounds"];f=focus[0]["bounds"]
            if not all(box[k]<=f[k] and f[k]+f[m]<=box[k]+box[m] for k,m in (("x","width"),("y","height"))):return None
            body=[n for n in walk(view) if n.get("role")=="button" and (n.get("name") or "").startswith("A01 paragraph A section 01.")]
            if len(body)!=1:return None
            return {"field":f,"viewport":box,"offset":box["y"]-body[0]["bounds"]["y"],"landmarks":{n["name"]:n["bounds"] for n in walk(view) if autoid(n)=="rich-editor-leading-fold" and visible(n)}}
        def data(ns):
            query=[n for n in ns if n.get("role")=="textfield" and n.get("name")==SPOT]
            focus=[n for n in ns[1:] if "focused" in n.get("states",[])]
            return dict(queries=len(query),focusedQuery=len(query)==1 and focus==query and visible(query[0]),
                 editor=editor(ns),drawer=sum(n.get("name")==drawer for n in ns),
                 rail=sum(n.get("role")=="button" and n.get("name")==nav for n in ns),
                 nav=sum(n.get("role")=="button" and n.get("name")==nav and "selected" in n.get("states",[]) for n in ns),
                 activeTab=sum(n.get('role')=='button' and n.get('name')==A and "selected" in n.get("states",[]) for n in ns),
                 tabs=sum(n.get("role")=="button" and n.get("name") in (A,B) for n in ns),
                 documents=sum(autoid(n)=="rich-editor-document-scroll" for n in ns),
                 status=[n.get("name") for n in ns if n.get("role")=="button" and (n.get("name") or "").startswith("转到行与列，当前第")])
        def capture(label,ready):
            rec["stage"]=label
            for i in range(6):
                ns=snap(label+str(i))
                step=data(ns)
                if ready(step):break
                time.sleep(.20)
            tree="drawer-"+label+"-owned-tree.json"
            (root/"evidence"/tree).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
            png="drawer-"+label+"-owned-window.png"
            dest=private/png
            require(not dest.exists(),"duplicate proof")
            check()
            reply=ad("screenshot","--app",app.name,"--window-id",wid,str(dest))
            check()
            raw=dest.read_bytes()
            require(reply.get("format")=="png" and raw[:8]==bytes.fromhex("89504e470d0a1a0a"),"invalid PNG")
            (root/"evidence"/png).write_bytes(raw)
            item=rec.setdefault("drawer",{})[label]={"state":step,"tree":tree,"png":png,"sha256":hashlib.sha256(raw).hexdigest()}
            require(ready(step),"drawer or focus precondition unconfirmed")
            ns=snap(label+"-confirmed")
            confirm=data(ns);item["confirmed"]=confirm
            require(ready(confirm) and ns[0].get("name")=="QA117-A.md — texzi" and not any(n.get("role") in ("alert","dialog") and visible(n) for n in ns),"drawer identity or precondition changed")
            return ns
        ns=capture("initial",lambda s:not s["queries"] and not s["drawer"] and not s["nav"] and s["status"]==[status] and s["editor"] and s["editor"]["offset"]>0)
        origin=data(ns)["editor"]
        require(origin==rec["drawer"]["initial"]["state"]["editor"],"unstable initial body")
        eligible(ns,nav)
        invoke(ns,nav)
        ns=capture("expanded",lambda s:not s["queries"] and s["drawer"]==1 and s["nav"]==1 and s["activeTab"]==1)
        rec["drawerBefore"]=eligible(ns,drawer)
        eligible(ns,SPOT)
        invoke(ns,SPOT)
        ns=capture("open",lambda s:s["focusedQuery"])
        rec["stage"]="open-isolation"
        opened=rec["drawer"]["open"]
        for s in (opened["state"],opened["confirmed"]):
            require(not s["drawer"] and not s["tabs"],"covered workbench still exposed")
        trigger=eligible(ns,SPOT)
        query=fresh(ns,unique(ns,"textfield",SPOT),visible,"SetValue",used())
        require(trigger.split(":")[0]==query.split(":")[0],"query and toolbar snapshot differ")
        rec["queryAndClose"]=[query,trigger]
        rec["stage"]="close-toolbar"
        invoke(ns,SPOT)
        ns=capture("restored",lambda s:not s["queries"] and s["drawer"]==1 and s["nav"]==1 and s["activeTab"]==1 and s["editor"]==origin and s["status"]==[status])
        rec["drawerAfter"]=eligible(ns,drawer)
        require(rec["drawerBefore"].split(":")[0]!=rec["drawerAfter"].split(":")[0],"stale drawer identity")
        rec["stage"]="drawer-hidden-and-restored"
        return
    ns,baseline=read("A","A-initial")
    require(baseline["offset"]>0,"no initial document offset")
    rec["selectedBefore"]=closed(ns,visible)
    rec["peerBefore"]=tab_ref(ns,B,visible,selected=False)
    rec["stage"]="open"
    fresh(ns,unique(ns,'button',SPOT),visible,'Click',used())
    invoke(ns,SPOT)
    def record_open(label):
        rec["stage"]=label
        for i in range(6):
            ns=snap(label+str(i))
            try:
                phase=sheet(ns,visible,used())
                break
            except ValueError as e:
                phase={"error":str(e)}
                time.sleep(.18)
        frame=rec["case"]+"-"+label
        tree=frame+"-owned-tree.json"
        (root/"evidence"/tree).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
        png=frame+"-owned-window.png"
        dest=private/png
        require(not dest.exists(),"duplicate proof")
        check()
        reply=ad("screenshot","--app",app.name,"--window-id",wid,str(dest))
        check()
        raw=dest.read_bytes()
        require(reply.get("format")=="png" and raw[:8]==bytes.fromhex("89504e470d0a1a0a"),"invalid PNG")
        (root/"evidence"/png).write_bytes(raw)
        item=rec.setdefault("panel",{})[label]={"observed":phase,"tree":tree,"png":png,"sha256":hashlib.sha256(raw).hexdigest()}
        require("error" not in phase,phase.get("error","ambiguous panel"))
        ns=snap(label+"-confirmed")
        current=sheet(ns,visible,used()+[phase["query"]])
        item["confirmed"]=current
        require(current["state"]==phase["state"],"panel changed")
        return ns,current
    ns,state=record_open("opened")
    rec["guard"]=state["state"]
    require(state["state"]=="absent-from-complete-tree" and state["peerCount"]==0 and rec["panel"]["opened"]["observed"]["peerCount"]==0,"covered tab exposed")
    rec["stage"]="close-toolbar"
    require(fresh(ns,unique(ns,"button",SPOT),visible,"Click",used())==state["close"],"close identity changed")
    invoke(ns,SPOT)
    ns,restored=read("A","A-closed")
    rec["selectedAfter"]=closed(ns,visible,used())
    rec["peerAfter"]=tab_ref(ns,B,visible,used(),selected=False)
    rec["sameClosed"]=compare(baseline,restored)
    require(all(rec["sameClosed"].values()),"restored body state changed")
    require(rec["guard"] in ("exposed","disabled","absent-from-complete-tree"),"no proof of provider behavior")
    rec["stage"]="open-close-confirmed"
