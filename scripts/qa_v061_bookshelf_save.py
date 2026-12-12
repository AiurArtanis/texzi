"""R22: observe one owned named-file picker OR a validated foreground prompt."""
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
            if value==base or value.startswith(base+'\\'):return label
        return 'other-drive-path'
    def scan(n):
        if n.get('role') in ('statictext','text','label','alert','dialog','window','group','paragraph'):
            for key in ('name','description','help_text'):
                token=classify_line(n.get(key))
                if token:yield token
        for c in n.get('children',[]):yield from scan(c)
    kinds=set(scan(tree))
    return next(iter(kinds)) if len(kinds)==1 else 'unknown'


def picker_evidence(tree, project, marker, active, visible, walk):
    # Exact comparisons with pre-existing synthetic strings only.
    paths = [str(project),str(project).removeprefix("\\\\?\\")]
    addresses = {(prefix+x).casefold() for x in paths for prefix in ("","Address: ","地址: ","地址：")}
    listing = {'listitem','dataitem','treeitem','row'}
    found=set()
    for n in walk(tree):
        if not visible(n):continue
        name=n.get("name") or ""
        if n.get('role') in listing:
            for label,target in (('uniqueNeighbor',marker),('inputListed',active)):
                if name in (target.name,target.stem):found.add(label)
        for key in ("name","value","description"):
            text=n.get(key)
            if not isinstance(text,str):continue
            if text.strip().rstrip("\\").casefold() in addresses:found.add("exactAddress")
            if text in (active.stem+"-副本.txt",active.stem+"-副本"):found.add("suggestion")
    return {key:key in found for key in ('uniqueNeighbor','inputListed','exactAddress','suggestion')}



def observe(rec,snap,invoke,visible,ad,check,require,root,private,app,wid,autoid,walk,project,folder,doc,guard,file_id,proc,instance,inventory,native,owner,title,active,marker,pinned,profile):
    def local():
        require(pinned()==rec["startIdentity"] and active.read_bytes()==b"QA71draft","input identity changed")
        require([file_id(p) for p in (doc,guard,active,marker)]==rec["originalFiles"],"original bytes changed")
    local()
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
    require(ns[0]["name"]==title and
        len([n for n in ns if n.get("role")=="textfield" and n.get("name")=="QA71draft" and visible(n)])==1 and
        title==active.name+" — "+project.name+" — texzi" and
        any(n.get("name")=="切换到现代布局" and visible(n) for n in ns),"unexpected named source or layout")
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
            if m["foreground"] and m["class"]=="#32770":
                candidates.append((r,m))
        if not candidates:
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
    local()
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
    local()
    rec["stage"]="read-exact-picker" if picker else "read-exact-auxiliary"
    rec["pickerReads"]=int(picker)
    rec["auxiliaryReads"]=int(not picker)
    try:
        answer=ad("snapshot","--window-id",key)
    finally:
        require(read_bound(key)==first,"foreground modal changed after snapshot")
    window=answer.get("window") or {}
    require(answer.get("complete") is True and window.get("id")==key and window.get("title")==expected_title,"incomplete or mismatched answer")
    if picker:
        rec["listing"]=picker_evidence(answer["tree"],project,marker,active,visible,walk)
        rec["stage"]="picker-scoped-observation"
    else:
        rec["classification"]=classify(expected_title,answer["tree"])
        rec["location"]=location_class(answer["tree"],project,profile)
        rec["stage"]="auxiliary-scoped-observation"
    local()
