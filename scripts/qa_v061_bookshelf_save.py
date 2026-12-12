"""R23: fresh private blank, one semantic Source insertion, Save As only."""
import json
import re
import time


def classify(title,tree):
    # Only literal values from these dictionaries can appear in the result.
    titles=("Location is not available","Location not available","File Explorer","Windows Explorer",
        "Windows Security","Windows","Microsoft Windows","Network Error","Error","Warning","Save As",
        "Open","Desktop","Documents","Folder In Use","Select Folder","Confirm Save As",
        "File not found","Access Denied","Browse For Folder","Server Busy","Select a Folder",
        "Windows Script Host","Internet Explorer","Internet Explorer Enhanced Security Configuration",
        "位置不可用","无法访问","另存为","错误","警告","文件资源管理器","网络错误","拒绝访问")
    phrases=("Location is not available","is unavailable","refers to a location that is unavailable",
        "If the location is on this PC","device or drive is connected","disc is inserted",
        "location is on a network","might have been moved or deleted","Access is denied","Access denied",
        "You don't currently have permission","You do not have permission","permission to access",
        "permission to save","You need permission","cannot access","can't access","could not access",
        "cannot find the path specified","cannot find the file specified","path does not exist",
        "does not exist","check the path","check the file name","cannot be found","file not found",
        "not accessible","not available","network path was not found","network location cannot be reached",
        "The parameter is incorrect","not a valid file name","invalid path","path is too long",
        "cannot create","create this folder","cannot open","couldn't open","invalid drive",
        "device is not ready","class not registered","No such interface supported","No mapping between account names",
        "operation has been cancelled","restrictions in effect","not allowed","could not be created",
        "not enough space","not enough memory","An error occurred","Unspecified error",
        "Enter network credentials","sign in","Set up OneDrive","security settings","security warning",
        "Enhanced Security Configuration","not responding","server busy","already exists",
        "拒绝访问","位置不可用","不可用","找不到指定的路径","找不到指定的文件","无法访问","不存在",
        "权限","是否创建","操作已取消","网络路径","位置已移动或删除","已被移动或删除","未注册类",
        "0x80070002","0x80070003","0x80070005","0x80070015","0x80070035","0x80004005","0x80040154")
    buttons=("OK","Cancel","Retry","Try Again","Continue","Close","Yes","No","Ignore","Abort","Help",
        "Details","More details","Show details","Don't Save","Save","Open","确定","取消","关闭","重试","继续","是","否","详细信息")
    def exact(raw,allowed):
        return next((x for x in allowed if x.casefold()==raw.strip().casefold()),None) if isinstance(raw,str) else None
    def tokens(raw):
        if not isinstance(raw,str):return set()
        return {x for x in phrases if x.casefold() in raw.casefold()}
    found=tokens(title)
    labels=set()
    def visit(n):
        role=n.get("role")
        if role in ("window","dialog","alert","text","statictext","group","alertdialog","label","heading","paragraph","document","pane"):
            for prop in ("name","description","help_text"):
                found.update(tokens(n.get(prop)))
        if role=="button":
            label=exact(n.get("name"),buttons)
            if label:labels.add(label)
        for child in n.get("children",[]):visit(child)
    visit(tree)
    found={x for x in found if not any(x!=y and x.casefold() in y.casefold() for y in found)}
    role=tree.get("role")
    return {"title":exact(title,titles) or "unclassified","role":role if role in ("dialog","window","alertdialog","group") else "other",
        "fixedPhrases":sorted(found),"fixedButtons":sorted(labels)}



def location_class(tree, project, profile):
    # Lexical only. Do not resolve, list, hash or store any text from the prompt.
    def classify_line(s):
        if not isinstance(s,str) or not s.strip():return None
        line=s.strip().splitlines()[0]
        hit=re.match(r'^(.+?) (?:is unavailable|refers to a location that is unavailable)(?=[.\s]|$)',line,re.I)
        if not hit:return None
        value=hit[1].strip().strip('"').replace('/','\\').casefold()
        if value.startswith(('\\\\?\\','\\\\.\\')):return 'unknown'
        if re.fullmatch(r'\\\\[^\\:<>|?*"]+\\[^\\:<>|?*"]+(?:\\[^:<>|?*"]*)?',value):return 'network'
        if not re.fullmatch(r'[a-z]:\\[^:<>|?*"\x00-\x1f]*',value):return 'unknown'
        if any(c.endswith(('.', ' ')) or not c for c in value.rstrip('\\').split('\\')[1:]):return 'unknown'
        for root,label in ((project,'private-parent'),(profile,'private-userprofile')):
            base=str(root).casefold().rstrip('\\')
            if value==base or value.startswith(base+'\\'):
                if label=='private-userprofile':
                    part=value[len(base):].lstrip('\\').split('\\')[0]
                    return next((x for x in ('Desktop','Documents','Downloads','Pictures','Music','Videos') if x.casefold()==part),label)
                return label
        return 'other-drive-path'
    def scan(n):
        if n.get('role') in ('statictext','text','label','alert','dialog','window','group','paragraph'):
            for key in ('name','description','help_text'):
                token=classify_line(n.get(key))
                if token:yield token
        for c in n.get('children',[]):yield from scan(c)
    kinds=set(scan(tree))
    return next(iter(kinds)) if len(kinds)==1 else 'unknown'


def observe(rec,snap,invoke,visible,ad,check,require,root,private,app,wid,autoid,walk,project,folder,doc,guard,file_id,proc,instance,inventory,native,owner,title,profile,dirs):
    dest=folder/"QA115-saved.txt"
    expected=dest.name+" — texzi"
    def local():
        require(private.is_dir() and not private.lstat().st_file_attributes&0x400 and private.resolve(strict=True)==private,"scratch alias")
        for child,parent in ((folder,project),(project,private)):
            require(child.is_dir() and child.resolve(strict=True)==child and child.parent==parent and not child.stat().st_file_attributes&0x400,"output directory alias")
        require(set(project.iterdir())=={folder,doc} and set(folder.iterdir())=={guard} and not dest.exists(),"target not fresh")
        require([file_id(doc),file_id(guard)]==rec["originalFiles"],"neighbor changed")
        return folder.stat().st_ino
    folder_id=local()
    require(folder_id>0,"unbound directory")
    def unique(ns,names,roles,cap):
        hits=[n for n in ns if n.get("name") in names and n.get("role") in roles and cap in n.get("available_actions",[])]
        require(len(hits)==1 and sum(t.get("ref_id")==hits[0].get("ref_id") for t in ns)==1 and visible(hits[0]) and not hits[0].get("identity_unproven") and re.fullmatch(r"@[^:]+:e\d+",hits[0].get("ref_id","")),"absent or ambiguous "+cap+" at "+rec["stage"])
        return hits[0]
    def send(n,action,*args):
        item={"ref":n["ref_id"],"attempts":1,"stage":rec["stage"],"action":action,"returned":False}
        rec.setdefault("actions",[]).append(item)
        try:reply=ad(action,n["ref_id"],*args)
        except Exception as err:
            item["refused"]=getattr(err,"report",type(err).__name__)
            raise
        item.update(returned=True,disposition=reply.get("disposition"))
    rec["stage"]="empty-source"
    def qualify(ns,text):
        tag="dirty" if text else "blank"
        expected=("● " if text else "")+"未命名-1 — texzi"
        def role(label,kind):
            return sum(n.get("role")==kind and n.get("name")==label and visible(n) for n in ns)==1
        fs=[n for n in ns if n.get("role")=="textfield" and visible(n)]
        bs=[n for n in ns if n.get("role")=="button" and autoid(n)=="texzi.source.rectangle-selection" and visible(n)]
        current=rec.setdefault("source",{})[tag]=dict(fields=len(fs),rectangles=len(bs),title=ns[0].get("name")==expected,
           noPath=role("未命名-1 · "+("未保存" if text else "未落盘"),"group"),shelf=role("切换到现代布局","button"),
           caret=role(f"转到行与列，当前第 1 行第 {len(text)+1} 列，快捷键 Ctrl+G","button"),
           unobstructed=not any(visible(n) and (n.get("role") in ("dialog","alert") or autoid(n)=="rich-editor-document-scroll") for n in ns))
        require(all(current.values()) and len(fs)==len(bs)==1 and local()==folder_id,"missing sole private Source")
        f=fs[0]; b=bs[0]["bounds"]; x=f["bounds"]
        states=set(f.get("states") or [])
        current.update(inside=all(b[k]<=x[k] and x[k]+x[z]<=b[k]+b[z] for k,z in (("x","width"),("y","height"))),
             focused="focused" in states, writable=not states.intersection({"readonly","read_only","disabled","protected"}) and "SetValue" in f.get("available_actions",[]),
             correctName=(f.get("name") or "")==text,exactRef=not f.get("identity_unproven") and bool(re.fullmatch(r"@[^:]+:e\d+",f.get("ref_id",""))) and sum(n.get("ref_id")==f.get("ref_id") for n in ns)==1)
        require(all(current.values()),"wrong editor")
        current["ref"]=f["ref_id"]
        return f
    require(rec["noRecovery"] and title=="未命名-1 — texzi","not the new untitled window")
    ns=snap("empty")
    f=qualify(ns,"")
    check()
    v=ad("get",f["ref_id"],"--property","value")
    check()
    rec["emptyGet"]=bool(v.get("ref")==f["ref_id"] and v.get("property")=="value" and v.get("value")=="" )
    b=ad("get",f["ref_id"],"--property","bounds")
    check()
    rec["sourceBoundsLive"]=b.get("live") is True and b.get("ref")==f["ref_id"] and b.get("property")=="bounds" and b.get("value")==f["bounds"]
    require(rec["sourceBoundsLive"] and rec["emptyGet"] and local()==folder_id,"live bounds or empty Value not confirmed")
    rec["stage"]="one-source-insertion"
    send(f,"set-value","~")
    check()
    for i in range(5):
        ns=snap("dirty-"+str(i))
        if ns[0].get("name")=="● 未命名-1 — texzi" and any(n.get("role")=="textfield" and n.get("name")=="~" for n in ns):break
        time.sleep(.16)
    qualify(ns,"~")
    title=ns[0]["name"]
    rec["stage"]="root-menu"
    invoke(ns,"菜单",("menubutton",))
    rec["stage"]="file-menu"
    ns=snap("root-menu")
    roles=("menuitem","menubutton","button")
    sub=unique(ns,("文件",),roles,"Expand")
    invoke(ns,sub["name"],roles,"expand")
    rec["stage"]="save-as"
    ns=snap("file-menu")
    command=unique(ns,("另存为","另存为…"),("menuitem","button"),"Click")
    rec["command"]=command["name"]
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
    window_ids={}
    def number(key):
        require(re.fullmatch(r"w-[1-9]\d*",key or ""),"missing owned key")
        return int(key[2:])
    def inspect(key):
        hwnd=number(key)
        tid=native(key)
        c=C.create_unicode_buffer(257)
        require(tid and cls(hwnd,c,len(c))>0,"missing thread or class")
        require(window_ids.setdefault(key,(tid,c.value))==(tid,c.value),"class or thread changed")
        data={"thread":tid,"class":c.value if c.value in ("#32770","NshWindow") else "other",
              "rootSelf":ancestor(hwnd,2)==hwnd,"rootOwnerMain":ancestor(hwnd,3)==number(wid),
              "foreground":foreground()==hwnd,"visible":bool(shown(hwnd))}
        require(native(key)==tid,"thread changed")
        return data
    def read_bound(key):
        rs=inventory()
        require(isinstance(rs,list),"inventory absent")
        sample={"count":len(rs)}
        rec.setdefault("checks",[]).append(sample)
        keys=set()
        for r in rs:
            require(r.get("pid")==proc.pid and r.get("process_instance")==instance,"PID or generation mismatch")
            require(number(r.get("id")) not in keys,"duplicate HWND")
            keys.add(number(r["id"]))
            require(isinstance(r.get("title"),str) and isinstance(r.get("visible"),bool),"missing window metadata")
        main=[r for r in rs if r["id"]==wid and r["title"]==title and r["visible"]]
        require(len(main)==1,"main lost")
        sample["main"]=inspect(wid)
        require(sample["main"]["class"]=="NshWindow" and sample["main"]["rootSelf"] and sample["main"]["visible"],"main changed")
        pick=[r for r in rs if r["id"]!=wid and r["title"]=="另存为新文件"]
        if not pick and not rec.get("lockedPicker"):
            return None
        require(len(pick)==1 and pick[0]["visible"],"missing or conflicting picker")
        mid=pick[0]["id"]
        require(rec.setdefault("lockedPicker",mid)==mid,"picker switched")
        sample["picker"]=p=inspect(mid)
        p.update(ownerMain=owner(number(mid))==number(wid),enabled=bool(enabled(number(mid))))
        require(p["class"]=="#32770" and all(p[k] for k in ("ownerMain","rootSelf","rootOwnerMain","visible")),"picker ownership changed")
        candidates=[]
        for r in rs:
            if r["id"] in (wid,mid) or not r["visible"]:continue
            m=inspect(r["id"])
            require(m["class"]!="#32770" or m["foreground"],"additional owned dialog not ready")
            if m["foreground"] and m["class"]=="#32770":
                candidates.append((r,m))
        if not candidates:
            require(len(rs)==2,"unexpected additional visible window")
            require(key is None or key==mid,"auxiliary lost")
            if p["enabled"] and p["foreground"] and not sample["main"]["foreground"] and foreground()==number(mid):
                require(native(mid)==p["thread"] and native(wid)==sample["main"]["thread"],"changed picker")
                return mid,pick[0]["title"]
            return None
        require(len(candidates)==1,"auxiliary lost or ambiguous")
        r,m=candidates[0]
        uid=r["id"]
        require(key is None or uid==key,"auxiliary changed")
        sample["auxiliary"]=m
        m.update(ownerPicker=owner(number(uid))==number(mid),
                 sameThreadPicker=m["thread"]==p["thread"],sameThreadMain=m["thread"]==sample["main"]["thread"])
        require(m["rootSelf"] and m["rootOwnerMain"] and m["visible"] and m["ownerPicker"],"unproven auxiliary owner chain")
        require(not sample["main"]["foreground"] and not p["foreground"] and foreground()==number(uid),"foreground lost")
        require(native(uid)==m["thread"] and native(mid)==p["thread"] and native(wid)==sample["main"]["thread"],"live thread mismatch")
        return uid,r["title"]
    check()
    inspect(wid)
    require(local()==folder_id and dest.is_absolute(),"output not private")
    send(command,"click")
    rec["stage"]="bind-modal"
    start=time.monotonic()
    first=None
    for _ in range(12):
        was_aux=first and first[0]!=rec["lockedPicker"]
        current=read_bound(first[0] if was_aux else None)
        require(time.monotonic()-start<=5,"modal readiness timeout")
        if current and current==first:break
        if was_aux:require(current==first,"changed foreground or modal")
        first=current
        time.sleep(.23)
    else:require(False,"no stable foreground modal")
    key,expected_title=first
    picker=key==rec["lockedPicker"]
    if not picker:rec["lockedAuxiliary"]=key
    require(local()==folder_id,"target changed")
    rec["stage"]="read-exact-picker" if picker else "read-exact-auxiliary"
    if not picker:
        rec["auxiliaryReads"]=1
        try:
            answer=ad("snapshot","--window-id",key)
        finally:
            require(read_bound(key)==first,"auxiliary changed")
        require(answer.get("complete") is True and answer["window"]["id"]==key and answer["window"]["title"]==expected_title,"different prompt")
        rec["classification"]=classify(expected_title,answer["tree"])
        token=location_class(answer["tree"],project,profile)
        rec["location"]=token
        if token in dirs:
            child=profile/token
            rec["sameChild"]=child.is_dir() and not child.lstat().st_file_attributes&0x400 and child.stat().st_ino==dirs[token]
        require(False,"blocked by owned prompt")
    known=key
    rec["picker"]={"title":expected_title,"window":known,"owner":wid,"sameGeneration":True}
    def bind():
        require(read_bound(known)==first,"locked picker no longer ready")
    def modal():
        bind()
        return known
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
        require(len(hits)==1 and sum(t.get("ref_id")==hits[0].get("ref_id") for t in ns)==1 and visible(hits[0]) and not hits[0].get("identity_unproven") and re.fullmatch(r"@[^:]+:e\d+",hits[0].get("ref_id","")),"no unique filename field")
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
    try:
        rec["stage"]="filename"
        ns=snapshot()
        n=field(ns)
        save0=unique(ns,("Save","保存","保存(S)"),("button",),"Click")
        live(ns,save0)
        rec["initialSaveLive"]=True
        live(ns,n)
        require(local()==folder_id,"folder replaced")
        require(modal()==known,"picker lost before SetValue")
        send(n,"set-value",str(dest))
        rec["stage"]="path-readback"
        ns=snapshot()
        f=field(ns)
        got=f.get("value")
        if got is None:
            bind()
            value=ad("get",f["ref_id"],"--property","value")
            bind()
            require(value.get("ref")==f["ref_id"] and value.get("property")=="value" and value.get("live") is True,"field value unavailable")
            got=value.get("value")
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
            rows=inventory()
            require(isinstance(rows,list) and all(r.get("pid")==proc.pid and r.get("process_instance")==instance for r in rows),"changed generation")
            require(all(r["id"] in (known,wid) for r in rows),"unexpected extra window")
            if all(r["id"]!=known for r in rows) and any(r["id"]==wid and r["title"]==expected for r in rows) and dest.is_file():break
            time.sleep(.25)
        require(all(r["id"]!=known for r in rows) and any(r["id"]==wid and r["title"]==expected for r in rows),"picker remained or no updated title")
        require(dest.is_file() and not dest.lstat().st_file_attributes&0x400 and dest.resolve(strict=True)==dest,"unexpected saved path")
        require(folder.stat().st_ino==folder_id and set(folder.iterdir())=={guard,dest} and set(project.iterdir())=={folder,doc},"unintended directory contents")
        rec["output"]={"title":expected,**file_id(dest),"exact":dest.read_bytes()==b"~"}
        ns=snap("saved")
        rec["absolutePath"]=any(n.get("role")=="group" and n.get("name")==str(dest)+" · 已保存" and visible(n) for n in ns)
        rec["leaf"]=any(n.get("name")=="浏览："+dest.name and visible(n) for n in ns)
        rec["sameBody"]=any(n.get("role")=="textfield" and n.get("name")=="~" and visible(n) for n in ns)
        rec["savedStatus"]={"cleanLabel":any(n.get("name")=="已保存" and visible(n) for n in ns)}
        require(ns[0]["name"]==expected and rec["output"]["exact"],"unexpected bytes or title")
        rec["cleanGroup"]=any(n.get("role")=="group" and n.get("name")==str(dest)+" · 已保存" and visible(n) for n in ns)
        rec["stage"]="saved-and-renamed"
    except Exception as err:
        rec["firstFault"]=dict(stage=rec["stage"],kind=type(err).__name__)
        rec["cleanupPolicy"]="No further picker actions. Only the already bound private process may be retired."
        raise
