"""Two owned, no-recovery startup cases. No alternate input or fallback actions."""
import re,time
def source_guard(ns,num,text,old,visible,autoid,require,rec,tag):
    label='未命名-'+str(num)
    expected=('● ' if text else '')+label+' — texzi'
    def hits(label,role):return [n for n in ns if n.get('name')==label and n['role']==role and visible(n)]
    def single(label,role):return len(hits(label,role))==1
    col=len(text)+1
    caret=(f'转到行/列（当前：行 1，列 {col}）' if old else f'转到行与列，当前第 1 行第 {col} 列，快捷键 Ctrl+G')
    state='未保存' if text else '未落盘'
    selected=[n for n in ns if n['role']=='button' and 'selected' in n.get('states',[]) and visible(n) and re.fullmatch(r'未命名-[0-9]+（(?:未落盘|未保存)）', n.get('name') or '')]
    tab=label+'（'+state+'）'
    fs=[n for n in ns if n['role']=='textfield' and visible(n)]
    facts=rec.setdefault('source',{})[tag]=dict(fields=len(fs),title=ns[0]['name']==expected,
        noPath=single(label+' · '+state,'group'),caret=single(caret,'button'),modern=single('切换到书架布局','button'),
        active=single(tab,'button') and selected==hits(tab,'button'),first=single('未命名-1（未落盘）','button'),
        noModal=not any(n['role'] in ('dialog','alert') or autoid(n)=='rich-editor-document-scroll' for n in ns if visible(n)))
    require(len(fs)==1 and all(facts.values()),'not unique active blank Source')
    f=fs[0]; states=f.get('states',[]);x=f['bounds']
    # The 0.6.0 source sink is placed at the first physical row and spans to the viewport right.
    # Bind it by its own live bounds within this window between the verified tab rail and the status bar.
    top=selected[0]['bounds'];bottom=hits(caret,'button')[0]['bounds'];window=ns[0]['bounds']
    region=dict(x=window['x'],y=top['y']+top['height'],width=window['width'],height=bottom['y']-top['y']-top['height'])
    inside=all(region[k]<=x[k] and x[k]+x[z]<=region[k]+region[z] for k,z in [('x','width'),('y','height')])
    right=window['x']+window['width']-x['x']-x['width']
    facts.update(plain=old and single('选择语言模式（当前：纯文本）','button') and not hits('富文本模式','button'),
          body=inside and region['height']>=360 and x['width']>=window['width']*.45 and 12<=x['height']<=40 and
          x['y']-region['y']<150 and 0<=right<120,
          focused=[n for n in ns if n['role']!='window' and 'focused' in n.get('states',[])]==[f],
          writable='SetValue' in f.get('available_actions',[]) and not set(states)&{'disabled','protected','readonly','read_only'},
          name=(f.get('name') or '')==text,ref=not f.get('identity_unproven') and bool(re.fullmatch(r'@[^:]+:e[0-9]+',f.get('ref_id') or '')) and sum(n.get('ref_id')==f['ref_id'] for n in ns)==1)
    require(all(facts.values()),'unqualified Source')
    facts.update(bounds=x,editorRegion=region,focusedRole=f['role'],caretName=caret,activeTab=tab,inputRef=f['ref_id'])
    return f
def observe(rec,snap,invoke,visible,ad,check,require,root,private,app,wid,autoid,walk,project,folder,doc,guard,file_id,proc,instance,inventory,native,owner,title,point,baseline):
    dest=folder/"QA115-saved.txt"
    expected=dest.name+" — texzi"
    def local():
        require(private.is_dir() and not private.lstat().st_file_attributes&0x400 and private.resolve(strict=True)==private,"scratch alias")
        for child,parent in ((folder,project),(project,private)):
            require(child.is_dir() and child.resolve(strict=True)==child and child.parent==parent and not child.stat().st_file_attributes&0x400,"output directory alias")
        require(set(project.iterdir())=={folder,doc} and set(folder.iterdir())=={guard} and not dest.exists(),"target not fresh")
        require([file_id(doc),file_id(guard)]==rec["originalFiles"],"neighbor changed")
        require(baseline(),"neighbor identity")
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
        require(sum(a['ref']==n['ref_id'] for a in rec['actions'])==1,'ref reuse')
        item["qpc"]=[point()]
        try:reply=ad(action,n["ref_id"],*args)
        except Exception as err:
            item["refused"]=getattr(err,"report",type(err).__name__)
            raise
        item["qpc"].append(point())
        item.update(returned=True,disposition=reply.get("disposition"))
    old=rec["version"]=="public"
    rec["stage"]="initial"
    require(rec["noRecovery"] and title=="未命名-1 — texzi","not a fresh workbench")
    ns=snap("initial")
    initial=source_guard(ns,1,"",old,visible,autoid,require,rec,'initial')
    check()
    value=ad("get",initial["ref_id"],"--property","value")
    check()
    loc=ad("get",initial["ref_id"],"--property","bounds")
    check()
    rec["initialEmptyLive"]=value.get("ref")==initial["ref_id"] and value.get("property")=="value" and value.get("value")=="" and loc.get("live") is True and loc.get("ref")==initial["ref_id"] and loc.get("property")=="bounds" and loc.get("value")==initial["bounds"]
    require(rec["initialEmptyLive"],"first active empty Value or live bounds unknown")
    ns=snap("before-new")
    again=source_guard(ns,1,"",old,visible,autoid,require,rec,"again")
    require(again["bounds"]==initial["bounds"],"field changed")
    new=unique(ns,("新建标签",),("button",),"Click")
    require(local()==folder_id and check()['title']==title,'initial changed')
    rec['stage']='new'
    send(new,'click')
    for i in range(5):
        ns=snap('new-'+str(i))
        if ns[0].get('name')=='未命名-2 — texzi' and any(n.get('role')=='textfield' and 'focused' in n.get('states',[]) for n in ns):break
        time.sleep(.15)
    f=source_guard(ns,2,"",old,visible,autoid,require,rec,'new')
    rec["stage"]="confirm-empty"
    check()
    v=ad("get",f["ref_id"],"--property","value")
    check()
    rec["emptyGet"]=bool(v.get("ref")==f["ref_id"] and v.get("property")=="value" and v.get("value")=="" )
    b=ad("get",f["ref_id"],"--property","bounds")
    check()
    rec["sourceBoundsLive"]=b.get("live") is True and b.get("ref")==f["ref_id"] and b.get("property")=="bounds" and b.get("value")==f["bounds"]
    require(rec["sourceBoundsLive"] and rec["emptyGet"] and local()==folder_id,"live bounds or empty Value not confirmed")
    rec["emptyConfirmed"]=point()
    require(rec['source']['new']['bounds']==rec['source']['initial']['bounds'],"Source row changed unexpectedly")
    rec["stage"]="one-source-insertion"
    send(f,"set-value","~")
    check()
    for i in range(5):
        ns=snap("dirty-"+str(i))
        if ns[0].get("name")=="● 未命名-2 — texzi" and any(n.get("role")=="textfield" and n.get("name")=="~" for n in ns):break
        time.sleep(.16)
    source_guard(ns,2,"~",old,visible,autoid,require,rec,"dirty")
    b0=rec["source"]["new"]["bounds"];b1=rec["source"]["dirty"]["bounds"]
    rec['oneCharMovement']=(b0['y']==b1['y'] and b0['height']==b1['height'] and b1['x']>b0['x'] and b1['x']+b1['width']==b0['x']+b0['width'])
    require(local()==folder_id,"disk mutation before save")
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
        require(False,"auxiliary window blocked save")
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
        rec["lastAbsent"]=point()
        send(save,"click")
        rec["stage"]="read-saved-document"
        rec["diskSamples"]=[]
        for _ in range(20):
            t=point()
            try:
                st=dest.lstat()
                require(not st.st_file_attributes&0x400 and st.st_nlink==1 and dest.is_file() and dest.resolve(strict=True)==dest and st.st_size<=1,'unexpected file')
                flag='one' if dest.read_bytes()==b'~' else 'pending'
            except FileNotFoundError:flag='missing'
            except PermissionError:flag='pending'
            rec["diskSamples"].append(dict(qpc=[t,point()],value=flag))
            rows=inventory()
            require(isinstance(rows,list) and all(r.get("pid")==proc.pid and r.get("process_instance")==instance for r in rows),"changed generation")
            require(all(r["id"] in (known,wid) for r in rows),"unexpected extra window")
            if all(r["id"]!=known for r in rows) and any(r["id"]==wid and r["title"]==expected for r in rows) and flag=="one":break
            time.sleep(.15)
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
        require(rec['cleanGroup'] and rec['sameBody'] and baseline() and rec["diskSamples"][-1]['value']=='one','saved state missing')
        rec["stage"]="saved-and-renamed"
    except Exception as err:
        rec["firstFault"]=dict(stage=rec["stage"],kind=type(err).__name__)
        rec["cleanupPolicy"]="No further picker actions. Only the already bound private process may be retired."
        raise
