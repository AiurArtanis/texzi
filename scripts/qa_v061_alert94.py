"""A single private modern workspace. No clipboard, focus, system, key or pointer action."""
import hashlib,json,re,subprocess,time,os,ctypes as C
from ctypes import wintypes as W
from pathlib import Path
spot="命令面板（Spotlight）"
close="关闭文件夹"
err="错误：部分启动目标未打开或定位"
info="信息：已关闭文件夹"
reopen="重新打开文件夹"
cmd="搜索范围：命令"
right="向右拆分编辑组"
merge="合并为单一编辑组"
dismiss="关闭通知：部分启动目标未打开或定位"
scope={('button',x):'click' for x in (spot,'展开详情','收起详情',dismiss,reopen,cmd)}
scope.update({('option',close):'click',('option',merge):'click',('textfield',spot):'set-value',('menubutton',right):'expand'})
for role in ('menuitem','menuitemradio','radiomenuitem'):scope[role,right]='click'
def target(ns,role,name,sid,used,vis):
    how=scope[role,name]
    found=[n for n in ns if n.get('role')==role and n.get('name')==name]
    if len(found)!=1:return None
    node=found[0];ref=node.get('ref_id') or ''
    if not vis(node) or node.get('identity_unproven') or ref in used:return None
    if sum(n.get('ref_id')==ref for n in ns)!=1 or not re.fullmatch('@'+re.escape(sid)+r':e\d+',ref):return None
    if role=='textfield' and 'focused' not in node.get('states',[]):return None
    return ref if {'click':'Click','set-value':'SetValue','expand':'Expand'}[how] in node.get('available_actions',[]) else None

def run(rec,private,app,env,desk,session,ad,inventory,need,walk,vis,aid):
    rec['stage']='clear-start'
    root=private.parent/'evidence'
    def exact(p):return p.is_absolute() and p.resolve(strict=True)==p and not (p.lstat().st_file_attributes&0x400)
    need(all(exact(x) for x in [private,*private.parents]),'private state ancestry')
    for k in ('USERPROFILE','LOCALAPPDATA','APPDATA','XDG_CONFIG_HOME'):
        p=Path(env[k])
        need(exact(p) and p.is_relative_to(private) and not list(p.iterdir()),'profile not empty')
    folder=private/'QA94';folder.mkdir()
    doc=folder/'QA94.txt';guard=folder/'peer94.txt'
    paths=[folder/f'MISS{i}.txt' for i in range(1,5)]
    raw=b'QA94 TOP\nALPHA94\nBRAVO94\n';data={doc:raw,guard:b'QA94 GUARD\n'}
    for p,b in data.items():
        with p.open('xb') as fh:fh.write(b)
    def disk():
        need(exact(folder) and set(folder.iterdir())==set(data),'unexpected folder contents')
        for m in paths:
            need(m.parent==folder and not os.path.lexists(m),'unexpected startup target')
        out={}
        for p,b in data.items():
            need(exact(p) and p.is_file(),'unexpected file identity')
            with p.open('rb') as f:
                st=os.fstat(f.fileno())
                need(st.st_nlink==1 and st.st_ino and f.read(len(b)+1)==b,'changed bytes')
                out[p.name]=[len(b),hashlib.sha256(b).hexdigest(),st.st_dev,st.st_ino]
        return out
    rec['original']=disk();rec['missing']=[m.name for m in paths]
    rec['stage']='launch'
    need(inventory()==[] and session==desk.check(),'session or image in use')
    proc=subprocess.Popen([str(app),'--workspace',str(folder),str(doc),*map(str,paths)],cwd=app.parent,env=env,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    withRoot='QA94.txt — QA94 — texzi';alone='QA94.txt — texzi'
    allowed={withRoot};bound=False;used=set()
    try:
        tick=desk.generation(proc);token=f"windows-proc-v1:{tick//10**7}:{tick%10**7}"
        def owner():
            rows=inventory()
            need(isinstance(rows,list) and len(rows)<=1 and proc.poll() is None and desk.generation(proc)==tick and desk.check()==session==desk.session_id(proc.pid),'different owner')
            if not rows:return None
            r=rows[0]
            need(r.get('pid')==proc.pid and r.get('process_instance')==token and re.fullmatch('w-[1-9][0-9]*',r['id']),'unknown instance')
            pid=W.DWORD()
            tid=desk.owner(int(r['id'][2:]),C.byref(pid))
            need(tid and pid.value==proc.pid and desk.object_name(desk.desktop(tid)).lower()=='default','changed desktop')
            return r
        rec['stage']='bind'
        deadline=time.monotonic()+24
        while time.monotonic()<deadline:
            r=owner()
            if r and r['title']==withRoot and r['visible'] and not r['minimized']:break
            time.sleep(.15)
        else:need(False,'missing primary')
        wid=r['id'];rec['identity']=dict(pid=proc.pid,creationFiletime=tick,instance=token,window=wid,session=session)
        user=C.WinDLL('user32')
        def check():
            r=owner()
            need(r and r['id']==wid and r['visible'] and not r['minimized'] and r['title'] in allowed,'changed or absent owned window')
            return r
        check();bound=True
        def size():
            rc=W.RECT()
            need(user.GetClientRect(W.HWND(int(wid[2:])),C.byref(rc)),'no client')
            return [rc.right,rc.bottom,user.GetDpiForWindow(W.HWND(int(wid[2:])))]
        rec['originalSize']=size()
        rec['stage']='narrow'
        r=check()
        need(r['is_focused'] and rec['originalSize'][2]==96 and rec['originalSize'][0]>560,'unexpected native geometry')
        res=ad('resize-window','--window-id',wid,'--width','560','--height',str(round(r['bounds']['height'])))
        check();time.sleep(.32)
        rec['resize']={'disposition':res.get('disposition'),'client':size()}
        need(540<=size()[0]<=560 and size()[1]>=600,'changed size')
        def nodes(role,name,visible=True):return [n for n in ns if n.get('role')==role and n.get('name')==name and (not visible or vis(n))]
        def cards():return [n for n in ns if aid(n)=='texzi.notifications.card']
        def openq():return len(nodes('textfield',spot))==1 and 'focused' in nodes('textfield',spot)[0].get('states',[])
        def action(role,name):return target(ns,role,name,sid,used,vis)
        def groups():return [n['name'] for n in ns if vis(n) and n.get('role')=='button' and re.match(r'^编辑组 [12]：',n.get('name',''))]
        def clean_doc():
            return len(nodes('button',doc.name+'（已保存）'))==1 and 'selected' in nodes('button',doc.name+'（已保存）')[0].get('states',[]) and not nodes('textfield',spot) and any(n.get('name')==raw.decode() and n.get('role')=='textfield' and vis(n) for n in ns)
        def assert_paths():
            es=[n for n in cards() if n.get('name')==err and vis(n)]
            if len(es)!=1:return False
            texts=[n.get('description','') or '' for n in es]+[n.get('name','') or '' for n in walk(es[0])]
            return any(len(t.splitlines())==4 and all(line.startswith(str(m)+'：') for line,m in zip(t.splitlines(),paths)) for t in texts)
        sid=None;ns=[]
        def read(tag):
            nonlocal sid,ns
            rec['stage']=tag
            r=check();t=time.monotonic()
            data=ad('snapshot','--window-id',wid,'--include-bounds','--max-depth','48')
            end=time.monotonic();post=check()
            need(data['complete'] and data['app'].casefold()==app.name.casefold() and data['window']['id']==wid and data['tree']['name'] in allowed and data['tree']['name']==post['title'],'invalid window snapshot')
            ns=list(walk(data['tree']));sid=data['snapshot_id']
            need(not any(n.get('role') in ('dialog','alert') and vis(n) and aid(n)!='texzi.notifications.card' for n in ns),'modal present')
            sample=dict(tag=tag,when=[t,end],snapshot=sid,root=post['title']==withRoot,client=size(),windowFocused=post.get('is_focused'),groups=groups(),document=clean_doc(),query=openq(),paths=assert_paths(),
                cards=[dict(name=n.get('name'),bounds=n['bounds']) for n in cards()],
                status=[n['name'] for n in ns if vis(n) and n.get('name','').startswith('转到行与列，当前第')],
                body=[dict(role=n['role'],bounds=n['bounds'],states=n.get('states',[]),exact=n.get('name')==raw.decode()) for n in ns if vis(n) and n.get('role')=='textfield'],
                names=[n['name'] for n in ns if vis(n) and (n.get('role'),n.get('name')) in scope])
            rec.setdefault('frames',[]).append(sample)
            return sample
        def keep(tag,photo=True):
            check()
            name='alert-'+tag+'-owned-'
            (root/(name+'tree.json')).write_text(json.dumps(ns[0],ensure_ascii=False),'utf8')
            if photo:
                path=private/(name+'window.png')
                need(not path.exists(),'preexisting image')
                x=ad('screenshot','--app',app.name,'--window-id',wid,str(path));check()
                need(x.get('format')=='png' and exact(path),'invalid image')
                (root/path.name).write_bytes(path.read_bytes())
        def deliver(role,name,value=None):
            ref=action(role,name)
            need(ref and check()['is_focused'] and rec['original']==disk(),'unsafe target '+name)
            how=scope[role,name]
            need(value is None if how!='set-value' else value in (merge,close),'unexpected input')
            used.add(ref)
            event=dict(name=name,role=role,ref=ref,snapshot=sid,op=how,text=value,begin=time.monotonic(),attempts=1)
            rec.setdefault('actions',[]).append(event)
            try: reply=ad(how,ref,*([value] if value else []))
            except Exception as e:
                event['error']=getattr(e,'report',type(e).__name__);raise
            event.update(end=time.monotonic(),disposition=reply.get('disposition'))
            check()
            return event
        def panel(tag):
            deliver('button',spot)
            f=read(tag)
            need(openq() and not cards(),'query or hidden notifications missing')
            return f
        def command(label,tag):
            panel(tag+'-open');keep(tag+'-open',False)
            need(action('button',cmd),'missing command scope')
            deliver('button',cmd);read(tag+'-commands')
            need(len(nodes('button',cmd))==1 and 'selected' in nodes('button',cmd)[0].get('states',[]) and openq(),'inactive commands')
            if not action('option',label):
                deliver('textfield',spot,label)
                time.sleep(.22);read(tag+'-search')
            keep(tag+'-result',False)
            need(openq() and action('option',label),'unconfirmed command')
            if label==close:allowed.add(alone)
            return deliver('option',label)
        for i in range(5):
            f=read('initial'+str(i))
            if f['paths'] and f['document'] and action('button','展开详情'):break
            time.sleep(.13)
        keep('initial')
        need(f['root'] and f['document'] and f['paths'] and len(cards())==1,'startup identities')
        deliver('button','展开详情');time.sleep(.2);f=read('expanded');keep('expanded')
        need(f['paths'] and action('button','收起详情'),'missing details')
        deliver('button','收起详情');time.sleep(.2);f=read('collapsed');keep('collapsed')
        need(f['paths'] and f['document'] and action('button','展开详情'),'not collapsed')
        rec['errorDetails']=True
        event=command(close,'close')
        f=read('info');keep('info',False)
        need(not f['root'] and f['paths'] and f['document'] and {n.get('name') for n in cards()}=={err,info} and action('button',reopen),'missing info')
        allowed.remove(withRoot)
        rec['infoBefore']=True
        if time.monotonic()-event['begin']<3.5:
            start=panel('paused');keep('paused',False)
            time.sleep(4.75);end=read('still-open');keep('still-open',False)
            need(end['query'] and not end['cards'],'panel state changed')
            deliver('button',spot)
            f=read('resumed');keep('resumed',False)
            rec['pause']=dict(openLower=end['when'][0]-start['when'][1],fromCommandUpper=start['when'][1]-event['begin'],returned=bool(action('button',reopen)),error=f['paths'])
        need(f['document'] and f['paths'] and not f['root'] and action('button',reopen),'reopen not observed')
        allowed.add(withRoot)
        deliver('button',reopen)
        time.sleep(.2);f=read('reopened');keep('reopened')
        need(f['root'] and f['document'] and f['paths'] and len(cards())==1 and not nodes('button',reopen),'workspace not restored')
        allowed.remove(alone)
        rec['reopened']=disk()
        deliver('button',dismiss)
        time.sleep(.2);f=read('dismissed');keep('dismissed')
        need(f['root'] and f['document'] and not cards() and not nodes('button',dismiss),'error remained')
        rec['independentDismiss']=True
        if action('menubutton',right) and not groups() and all(nodes('menubutton',right)[0]['bounds'][k]==24 for k in ('width','height')):
            deliver('menubutton',right);read('menu');keep('menu',False)
            options=[n for n in ns if n.get('name')==right and n.get('role') in ('menuitem','menuitemradio','radiomenuitem') and vis(n)]
            need(len(options)==1 and not groups(),'ambiguous direction')
            deliver(options[0]['role'],right)
            time.sleep(.25);f=read('right');keep('right')
            need(len(groups())==2,'no second group')
            rec['right']=True
            command(merge,'merge')
            time.sleep(.25);f=read('merged');keep('merged')
            rec['merge']=not groups() and f['document'] and f['root']
        rec['stage']='end'
    finally:
        if bound and proc.poll() is None:
            try:
                check();ad('close-app',app.name);proc.wait(12)
            except Exception as e:rec['closeError']=type(e).__name__
        if proc.poll() is None:proc.terminate();proc.wait(8)
        rec.update(naturalExit=proc.returncode==0 and 'closeError' not in rec,exit=proc.returncode,empty=inventory()==[],final=disk())
    need(rec['naturalExit'] and rec['empty'] and rec['final']==rec['original'],'unexpected cleanup')
