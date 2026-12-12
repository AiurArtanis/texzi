"""Owned Save As, once, on disposable R22 with no path aliases or overwrite."""
import json
import re
import time


def observe(rec,snap,invoke,visible,ad,check,require,root,private,app,wid,autoid,walk,project,folder,doc,guard,file_id,proc,instance,inventory,native,owner,title):
    dest=folder/"QA115-saved.txt"
    expected=dest.name+" — "+project.name+" — texzi"
    def local():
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
    known=None
    def listing():
        native(wid)
        rows=inventory()
        event={"stage":rec["stage"],"count":len(rows) if isinstance(rows,list) else None}
        rec.setdefault("inventoryCounts",[]).append(event)
        require(isinstance(rows,list),"invalid list")
        event["rows"]=[]
        for r in rows:
            kind="main" if r.get("id")==wid else "picker" if r.get("title")=="另存为新文件" else "extra"
            match=lambda value,want:None if value is None else value==want
            event["rows"].append({"kind":kind,"visible":r.get("visible"),"pidMatch":match(r.get("pid"),proc.pid),
                "generationMatch":match(r.get("process_instance"),instance),"knownPicker":None if not known or kind!="picker" else r.get("id")==known})
        require(all(x["pidMatch"] is True and x["generationMatch"] is True for x in event["rows"]),"missing or mismatched PID/creation")
        require(not any(x["kind"]=="extra" for x in event["rows"]) and len(rows)<=2,"extra window or unrecognized title")
        main=[r for r in rows if r.get("id")==wid]
        require(len(main)==1 and main[0].get("visible") and main[0].get("title") in (title,expected),"missing or different main window")
        return rows
    def modal():
        nonlocal known
        other=[r for r in listing() if r["id"]!=wid]
        if not other:return None
        r,=other
        require(r.get("visible") and r.get("title")=="另存为新文件" and re.fullmatch(r"w-\d+",r["id"]),"unrecognized picker")
        native(r["id"])
        same=owner(int(r["id"][2:]))==int(wid[2:])
        rec["inventoryCounts"][-1]["sameOwner"]=same
        require(same and (known is None or r["id"]==known),"picker generation or owner mismatch")
        known=r["id"]
        return known
    check()
    send(command,"click")
    rec["stage"]="bind-modal"
    def wait_pair():
        for _ in range(10):
            if modal():return known
            time.sleep(.25)
        require(False,"no distinct owned Save As picker")
    def fault(err):
        return {"stage":rec["stage"],"reason":str(err) if type(err).__name__=="Halt" else getattr(err,"report",type(err).__name__)}
    try:
        mid=wait_pair()
        rec["picker"]={"window":mid,"owner":wid,"sameGeneration":True}
        time.sleep(.35)
        require(modal()==mid,"second picker binding missing")
    except Exception as err:
        rec["firstFault"]=fault(err)
        raise
    def bind():
        require(modal()==mid,"missing picker before stable pair")
        time.sleep(.12)
        require(modal()==mid,"missing consecutive picker")
    def snapshot():
        bind()
        rec["phase"]="picker-snapshot"
        reply=ad("snapshot","--window-id",mid,"--include-bounds","--max-depth","36")
        rec["phase"]="picker-snapshot-returned"
        bind()
        require(reply.get("complete") and reply["window"]["id"]==mid and reply["tree"]["name"]=="另存为新文件","incomplete picker")
        ns=list(walk(reply["tree"]))
        rec.setdefault("pickerChecks",[]).append({"stage":rec["stage"],"complete":True,"fields":[{"id1001":autoid(n)=="1001","nameMatches":(n.get("name") or "").startswith(("File name","文件名")),"visible":visible(n),"actions":n.get("available_actions")} for n in ns if n.get("role") in ("textfield","textbox")],
            "buttons":[n["name"] for n in ns if n.get("role")=="button" and n.get("name") in ("Save","保存","保存(S)","Save as","Cancel","取消")]})
        return ns
    def field(ns):
        hits=[n for n in ns if n.get("role") in ("textfield","textbox") and "SetValue" in n.get("available_actions",[]) and (autoid(n)=="1001" or (n.get("name") or "").startswith(("File name","文件名")))]
        require(len(hits)==1 and visible(hits[0]) and not hits[0].get("identity_unproven") and re.fullmatch(r"@[^:]+:e\d+",hits[0].get("ref_id","")),"no unique filename field")
        return hits[0]
    submitted=False
    try:
        rec["stage"]="filename"
        n=field(snapshot())
        require(local()==folder_id,"folder replaced")
        bind()
        send(n,"set-value",str(dest))
        rec["stage"]="path-readback"
        ns=snapshot()
        f=field(ns)
        got=f.get("value")
        if not isinstance(got,str) or not got:
            bind()
            data=ad("get",f["ref_id"],"--property","value")
            bind()
            require(data.get("property")=="value" and data.get("ref")==f["ref_id"],"wrong property")
            got=data.get("value")
        require(got==str(dest) and local()==folder_id,"unconfirmed path")
        rec["picker"].update(exactAbsolute=True,output=dest.name,privateDestination=True)
        rec["stage"]="submit"
        save=unique(ns,("Save","保存","保存(S)"),("button",),"Click")
        bind()
        require(local()==folder_id,"target changed")
        submitted=True
        send(save,"click")
        rec["stage"]="read-saved-document"
        for _ in range(20):
            rows=listing()
            if len(rows)==1 and rows[0].get("title")==expected and dest.is_file():break
            time.sleep(.25)
        require(len(rows)==1 and rows[0]["title"]==expected and dest.is_file() and not dest.stat().st_file_attributes&0x400,"did not obtain new document")
        require(folder.stat().st_ino==folder_id and set(folder.iterdir())=={guard,dest} and set(project.iterdir())=={folder,doc},"unintended directory contents")
        rec["output"]={"title":expected,**file_id(dest),"exact":dest.read_bytes()==b"QA71draft"}
        ns=snap("saved")
        photo(ns,"saved")
        require(ns[0]["name"]==expected and rec["output"]["exact"],"unexpected bytes or title")
        rec["stage"]="saved-and-renamed"
    except Exception as err:
        rec["firstFault"]=fault(err)
        raise
    finally:
        if not submitted:
            rec["cleanupStage"]=rec["stage"]
            rec["stage"]="cancel-owned-picker"
            try:
                if not rec.get("firstFault") or rec["firstFault"]["reason"] in ("no unique filename field","unconfirmed path","absent or ambiguous Click at submit"):
                    buttons=snapshot()
                    cancel=unique(buttons,("Cancel","取消"),("button",),"Click")
                    bind()
                    send(cancel,"click")
                    for _ in range(8):
                        if modal() is None:break
                        time.sleep(.25)
                else:
                    modal()
                    rec["cleanupFault"]="no modal input after identity or capability failure"
            except Exception as err:
                rec["cleanupFault"]=fault(err)
            rec["stage"]=rec["cleanupStage"]
