"""Owned Save As, once, on disposable R22 with no path aliases or overwrite."""
import json
import re
import time


def observe(rec,snap,invoke,visible,ad,check,require,root,private,app,wid,autoid,walk,project,folder,doc,guard,file_id,proc,instance,inventory,native,owner,title):
    dest=folder/"QA115-saved.txt"
    expected=dest.name+" — "+project.name+" — texzi"
    def local():
        require(private.is_dir() and not private.lstat().st_file_attributes&0x400 and private.resolve(strict=True)==private,"scratch alias")
        for child,parent in ((folder,project),(project,private)):
            require(child.is_dir() and child.resolve(strict=True)==child and child.parent==parent and not child.stat().st_file_attributes&0x400,"output directory alias")
        require(set(project.iterdir())=={folder,doc} and set(folder.iterdir())=={guard} and not dest.exists(),"target not fresh")
        require([file_id(doc),file_id(guard)]==rec["originalFiles"],"neighbor changed")
        return folder.stat().st_ino
    folder_id=local()
    require(folder_id>0,"unbound directory")
    def photo(ns,phase):
        tree=phase+"-owned-tree.json"
        (root/"evidence"/tree).write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
        png=phase+"-owned-window.png"
        dst=private/png
        require(not dst.exists(),"frame collision")
        check()
        info=ad("screenshot","--app",app.name,"--window-id",wid,str(dst))
        check()
        require(info.get("format")=="png" and dst.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"),"no PNG")
        (root/"evidence"/png).write_bytes(dst.read_bytes())
        rec.setdefault("images",{})[phase]={"tree":tree,"png":png,**file_id(dst)}
    def unique(ns,names,roles,cap):
        hits=[n for n in ns if n.get("name") in names and n.get("role") in roles and cap in n.get("available_actions",[])]
        require(len(hits)==1 and visible(hits[0]) and not hits[0].get("identity_unproven") and re.fullmatch(r"@[^:]+:e\d+",hits[0].get("ref_id","")),"absent or ambiguous "+cap+" at "+rec["stage"])
        return hits[0]
    def send(n,action,*args):
        item={"ref":n["ref_id"],"attempts":1,"stage":rec["stage"],"action":action,"returned":False}
        rec.setdefault("actions",[]).append(item)
        try:reply=ad(action,n["ref_id"],*args)
        except Exception as err:
            item["refused"]=getattr(err,"report",type(err).__name__)
            raise
        item.update(returned=True,disposition=reply.get("disposition"))
    rec["stage"]="verify-restored"
    ns=snap("before")
    photo(ns,"before")
    require(ns[0]["name"]==title and
        len([n for n in ns if n.get("role")=="textfield" and n.get("name")=="QA71draft" and visible(n)])==1 and
        any(n.get("name")=="QA71draft" and n["role"]=="statictext" and visible(n) for n in ns) and
        any(n.get("name")=="切换到现代布局" and visible(n) for n in ns),"unexpected draft, heading or layout")
    invoke(ns,"菜单",("menubutton",))
    rec["stage"]="file-menu"
    ns=snap("root-menu")
    roles=("menuitem","menubutton","button")
    sub=unique(ns,("文件",),roles,"Expand")
    invoke(ns,sub["name"],roles,"expand")
    rec["stage"]="save-as"
    ns=snap("file-menu")
    (root/"evidence"/"file-menu-tree.json").write_text(json.dumps(ns[0],ensure_ascii=False),"utf8")
    command=unique(ns,("另存为","另存为…"),("menuitem","button"),"Click")
    # Only inspect identity metadata for HWNDs belonging to this private app.
    import ctypes as C
    from ctypes import wintypes as W
    u=C.WinDLL("user32",use_last_error=True)
    def api(name,ret,*args):
        fn=getattr(u,name)
        fn.restype,fn.argtypes=ret,args
        return fn
    cls=api("GetClassNameW",C.c_int,W.HWND,W.LPWSTR,C.c_int)
    ancestor=api("GetAncestor",W.HWND,W.HWND,W.UINT)
    foreground=api("GetForegroundWindow",W.HWND)
    enabled=api("IsWindowEnabled",W.BOOL,W.HWND)
    shown=api("IsWindowVisible",W.BOOL,W.HWND)
    known=None
    pinned={}
    def number(key):
        require(re.fullmatch(r"w-[1-9]\d*",key or ""),"invalid owned key")
        return int(key[2:])
    def meta(key,kind):
        tid=native(key)
        hwnd=number(key)
        c=C.create_unicode_buffer(257)
        require(tid and cls(hwnd,c,len(c))>0,"missing thread or class")
        data={"thread":tid,"class":c.value,"ownerMain":owner(hwnd)==number(wid),
            "rootSelf":ancestor(hwnd,2)==hwnd,"rootOwnerMain":ancestor(hwnd,3)==number(wid),
            "foreground":foreground()==hwnd}
        if kind!="extra":
            data.update(visibleNative=bool(shown(hwnd)),enabled=bool(enabled(hwnd)))
            require(pinned.setdefault(key,(tid,c.value))==(tid,c.value),"class or thread changed")
        require(native(key)==tid,"thread changed")
        return data
    def listing():
        native(wid)
        rows=inventory()
        event={"stage":rec["stage"],"count":len(rows) if isinstance(rows,list) else None,"rows":[]}
        rec.setdefault("inventoryCounts",[]).append(event)
        require(isinstance(rows,list),"invalid list")
        seen=set()
        for r in rows:
            key=r.get("id")
            require(number(key) not in seen,"duplicate window")
            seen.add(number(key))
            kind="main" if key==wid else "picker" if r.get("title")=="另存为新文件" else "extra"
            entry={"kind":kind,"pidMatch":r.get("pid")==proc.pid,"generationMatch":r.get("process_instance")==instance}
            event["rows"].append(entry)
            require(entry["pidMatch"] and entry["generationMatch"],"missing or mismatched PID/creation")
            entry.update(meta(key,kind))
            if kind=="main":
                require(r.get("visible") and r.get("title") in (title,expected) and entry["visibleNative"],"missing or different main")
            elif kind=="picker":
                require(key!=wid and (known is None or known==key),"picker identity conflict")
        require(number(wid) in seen,"main absent")
        require(sum(x["kind"]=="picker" for x in event["rows"])<=1,"multiple exact pickers")
        return rows
    def modal(waiting=False):
        nonlocal known
        rs=listing()
        matches=[r for r in rs if r.get("title")=="另存为新文件" and r["id"]!=wid]
        if not matches:
            require(known is None,"locked picker disappeared")
            return None
        r,=matches
        known=r["id"]
        sample=rec["inventoryCounts"][-1]
        entry,=[x for x in sample["rows"] if x["kind"]=="picker"]
        detail=meta(known,"picker")
        sample["bound"]=detail
        for x in (entry,detail):
            require(x["class"]=="#32770" and x["thread"] and x["ownerMain"] and
                x["rootSelf"] and x["rootOwnerMain"],"picker structural mismatch")
        require(next(x for x in rs if x["id"]==wid)["title"]==title,"draft title changed")
        ready=bool(r.get("visible")) and all(x["foreground"] and x["visibleNative"] and x["enabled"] for x in (entry,detail))
        sample["ready"]=ready
        require(waiting or ready,"picker no longer actionable")
        return known
    def wait_ready():
        # Inventory is read-only. Once observed, even a single missed picker ends this attempt.
        discovery=time.monotonic()
        lock=None
        rounds=0
        streak=0
        log=rec["readiness"]={"samples":[],"accepted":False}
        for _ in range(12):
            require(time.monotonic()-discovery<5,"picker discovery deadline")
            if modal(waiting=True):
                lock=time.monotonic()
                log.update(window=known,discoverySeconds=lock-discovery)
                require(lock-discovery<=5,"picker discovery deadline")
                break
            time.sleep(.22)
        require(lock is not None,"no exact owned picker")
        while rounds<12:
            if rounds:
                require(time.monotonic()-lock+.32<=5,"picker readiness deadline")
                time.sleep(.32)
                require(time.monotonic()-lock<=5,"picker readiness deadline")
                require(modal(waiting=True)==known,"locked picker changed")
            rounds+=1
            sample=rec["inventoryCounts"][-1]
            elapsed=time.monotonic()-lock
            streak=streak+1 if sample["ready"] else 0
            log["samples"].append({"index":len(rec["inventoryCounts"])-1,"elapsed":elapsed,"streak":streak})
            require(elapsed<=5,"picker readiness deadline")
            if streak==2:
                log["accepted"]=True
                return
        require(False,"picker not ready in 12 samples")
    def bind():
        require(known is not None and modal()==known,"missing picker")
        time.sleep(.12)
        require(modal()==known,"missing consecutive picker")
    def snapshot():
        bind()
        reply=ad("snapshot","--window-id",known,"--include-bounds","--max-depth","36")
        bind()
        require(reply.get("complete") is True and reply["window"]["id"]==known and reply["tree"]["name"]=="另存为新文件","incomplete picker")
        ns=list(walk(reply["tree"]))
        # No Shell paths or unrelated dialog contents in the evidence.
        rec.setdefault("pickerChecks",[]).append({"stage":rec["stage"],"complete":True,"window":known,
            "rootBounds":ns[0].get("bounds"),"role":ns[0].get("role"),
            "fields":[{"id1001":autoid(n)=="1001","nameMatches":(n.get("name") or "").startswith(("File name","文件名")),"visible":visible(n),"actions":n.get("available_actions")} for n in ns if n.get("role") in ("textfield","textbox")],
            "buttons":[n["name"] for n in ns if n.get("role")=="button" and n.get("name") in ("Save","保存","保存(S)","Save as","Cancel","取消")]})
        return ns
    def field(ns):
        hits=[n for n in ns if n.get("role") in ("textfield","textbox") and "SetValue" in n.get("available_actions",[]) and (autoid(n)=="1001" or (n.get("name") or "").startswith(("File name","文件名")))]
        require(len(hits)==1 and visible(hits[0]) and not hits[0].get("identity_unproven") and re.fullmatch(r"@[^:]+:e\d+",hits[0].get("ref_id","")),"no unique filename field")
        return hits[0]
    def live(ns,n):
        bind()
        data=ad("get",n["ref_id"],"--property","bounds")
        bind()
        b=data.get("value")
        p=ns[0].get("bounds")
        same=(data.get("ref")==n["ref_id"] and data.get("property")=="bounds" and data.get("live") is True)
        within=(isinstance(b,dict) and isinstance(p,dict) and b==n.get("bounds") and all(
            b[d]>0 and p[a]<=b[a] and b[a]+b[d]<=p[a]+p[d] for a,d in (("x","width"),("y","height"))))
        rec["pickerChecks"][-1].update(live=same,inside=within,ref=n["ref_id"],bounds=b)
        require(same and within,"no live in-picker bounds")
    def fault(err):
        return {"stage":rec["stage"],"reason":str(err) if type(err).__name__=="Halt" else getattr(err,"report",type(err).__name__)}
    check()
    meta(wid,"main")
    require(local()==folder_id and dest.is_absolute(),"output not private")
    send(command,"click")
    rec["stage"]="bind-modal"
    try:
        wait_ready()
        rec["picker"]={"window":known,"owner":wid,"sameGeneration":True}
        rec["stage"]="filename"
        ns=snapshot()
        n=field(ns)
        live(ns,n)
        require(local()==folder_id,"folder replaced")
        require(modal()==known,"picker lost before SetValue")
        send(n,"set-value",str(dest))
        rec["stage"]="path-readback"
        ns=snapshot()
        f=field(ns)
        got=f.get("value")
        if isinstance(got,dict):got=got.get("text") or got.get("value")
        require(got==str(dest) and local()==folder_id,"unconfirmed path")
        rec["picker"].update(exactAbsolute=True,output=dest.name,privateDestination=True)
        rec["stage"]="submit"
        save=unique(ns,("Save","保存","保存(S)"),("button",),"Click")
        require(save["ref_id"].split(":")[0]!=n["ref_id"].split(":")[0],"stale ref")
        live(ns,save)
        require(local()==folder_id,"target changed")
        require(modal()==known,"picker lost before Save")
        send(save,"click")
        rec["stage"]="read-saved-document"
        for _ in range(20):
            rows=listing()
            if all(r["id"]!=known for r in rows) and any(r["id"]==wid and r["title"]==expected for r in rows) and dest.is_file():break
            time.sleep(.25)
        require(all(r["id"]!=known for r in rows) and any(r["id"]==wid and r["title"]==expected for r in rows),"picker remained or no updated title")
        require(dest.is_file() and not dest.lstat().st_file_attributes&0x400 and dest.resolve(strict=True)==dest,"unexpected saved path")
        require(folder.stat().st_ino==folder_id and set(folder.iterdir())=={guard,dest} and set(project.iterdir())=={folder,doc},"unintended directory contents")
        rec["output"]={"title":expected,**file_id(dest),"exact":dest.read_bytes()==b"QA71draft"}
        ns=snap("saved")
        photo(ns,"saved")
        rec["savedStatus"]={"named":[(n["role"],n["name"]) for n in ns if visible(n) and dest.name in (n.get("name") or "")],
            "cleanLabel":any(n.get("name")=="已保存" and visible(n) for n in ns)}
        require(ns[0]["name"]==expected and rec["output"]["exact"],"unexpected bytes or title")
        rec["stage"]="saved-and-renamed"
    except Exception as err:
        rec["firstFault"]=fault(err)
        rec["cleanupPolicy"]="No further picker actions. Only the already bound private process may be retired."
        raise
