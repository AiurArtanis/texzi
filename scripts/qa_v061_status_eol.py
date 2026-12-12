"""R29 read-only guard and explicit title/command flow. Never click a covered status item."""
import hashlib,json,re,struct,time,ctypes as C
from ctypes import wintypes as W
spot='命令面板（Spotlight）'
cmd='搜索范围：命令'
eol='转换换行符（当前：LF）'
language='选择语言模式（当前：Markdown · 富文本）'
cursor='转到行与列，当前第 1 行第 3 列，快捷键 Ctrl+G'
entry='转换换行符'
tab='QA120-outline.md（已保存）'
bodyid='rich-editor-document-scroll'
hidden=(eol,cursor,language,'新建标签','切换到书架布局',tab,'关闭此标签','浏览：QA120-outline.md','向右拆分编辑组')
shelf=(eol,cursor,language,'打开的文件','浏览：QA120-outline.md','向右拆分编辑组','选择拆分方向')
top=(('button',spot),('menubutton','菜单'),('menubutton','工作区菜单'),('button','切换侧边栏'),('button','Minimize'),('button','Maximize'),('button','Close'))
allowed={('button',spot):'click',('button',cmd):'click',('textfield',spot):'set-value',('option',entry):'click'}
def stage(doc,seed,rec):
    b=doc.read_bytes()
    assert len(b)==921 and hashlib.sha256(b).hexdigest()=='f1ff8ec10e13e5053b802605bf0b8e43544a3ee6db3b441b3719c390916c0731'
    assert seed['tabs'][0]['view']['rich'] and seed['split'] is None
    seed['sidebar']=False
    seed['placement']['bounds']['size']={'width':422 if rec['case']=='status-compact' else 962,'height':640}
    rec['sourceSHA']=hashlib.sha256(b).hexdigest()
def select(ns,sid,key,used,vis):
    matches=[n for n in ns if (n['role'],n.get('name'))==key]
    if len(matches)!=1:return None
    n=matches[0];ref=n.get('ref_id') or ''
    if not vis(n) or n.get('identity_unproven') or ref in used:return None
    if sum(i.get('ref_id')==ref for i in ns)!=1 or not re.fullmatch('@'+re.escape(sid)+r':e\d+',ref):return None
    if key[0]=='textfield' and 'focused' not in n.get('states',[]):return None
    return ref if ('SetValue' if key[0]=='textfield' else 'Click') in n.get('available_actions',[]) else None
def observe_state(ns,sid,vis,aid,compact=False):
    labels=shelf if compact else hidden
    menu=('浏览：QA120-outline.md','打开的文件','选择拆分方向') if compact else ('浏览：QA120-outline.md','向右拆分编辑组')
    def named(role,name):
        return [n for n in ns if n['role']==role and n.get('name')==name]
    def selected(name):
        return any(vis(n) and 'selected' in n.get('states',[]) for n in named('button',name))
    def ref(label):
        return select(ns,sid,('menubutton' if label in menu else 'button',label),set(),vis)
    focus=[n for n in ns if n.get('role')!='window' and 'focused' in n.get('states',[]) and vis(n)]
    q=named('textfield',spot)
    v=[n for n in ns if aid(n)==bodyid]
    doc=[i for n in v if vis(n) for i in n.get('children',[]) if i.get('role')=='button' and vis(i) and (i.get('name') or '').startswith('QA120 Alpha QA120 Beta QA120 Gamma QA body.')]
    def sink():
        if len(v)!=1 or not vis(v[0]) or len(focus)!=1 or focus[0]['role']!='textfield' or not 'SetValue' in focus[0].get('available_actions',[]):return False
        f=focus[0]['bounds'];b=v[0]['bounds']
        return all(b[k]<=f[k]+f[t]/2<b[k]+b[t] for k,t in (('x','width'),('y','height')))
    def covered(n):
        label=n.get('name') or ''
        return label in hidden+shelf+('切换到现代布局','显示中间目录') or label.startswith(('转换换行符（当前：','转到行与列，当前第','选择语言模式（当前：','浏览：'))
    present=[n.get('name') for n in ns if covered(n)]
    return dict(editorFocus=sink(),topMissing=[k[1] for k in top if not select(ns,sid,k,set(),vis)],
        present=present,missing=[x for x in labels if not ref(x)],eolRef=ref(eol),rich=selected('富文本模式'),
        tab=selected(tab),activeMarker=bool(ref('浏览：QA120-outline.md')) if compact else selected(tab),modePresent=bool(named('button','富文本模式')),focusedQuery=len(q)==1 and focus==q,
        query=len(q),viewport=len(v),commandScope=selected(cmd),choice=len(named('option',entry)),
        focusRole=focus[0]['role'] if len(focus)==1 else None,focusRect=focus[0]['bounds'] if len(focus)==1 else None,
        cancelFocused=len(focus)==1 and focus==named('button','取消'),conversion=bool(named('button','转换为 CRLF')),
        body=hashlib.sha256(doc[0]['name'].encode()).hexdigest() if len(doc)==1 else None,
        unexpected=any(n['role'] in ('dialog','alert') and vis(n) for n in ns))
def isolated(s):
    return s['focusedQuery'] and not (s['present'] or s['topMissing'] or s['modePresent'] or s['viewport'] or s['unexpected'] or s['conversion'])
def restored(s):
    return (s['body'] and s['rich'] and s['activeMarker'] and s['editorFocus'] and not
        (s['unexpected'] or s['missing'] or s['topMissing'] or s['query'] or s['conversion']))
def observe(rec,snap,ad,check,row,vis,need,root,private,app,hwnd,wid,doc,peer,aid):
    compact=rec['case']=='status-compact'
    prefix='compact-' if compact else 'status-'
    width=420 if compact else 960
    def disk():
        result=[]
        for p in (doc,peer):
            need(p.resolve(strict=True)==p and p.is_relative_to(private) and not p.lstat().st_file_attributes&0x400,'untrusted path')
            result.append([p.stat().st_ino,hashlib.sha256(p.read_bytes()).hexdigest()])
        return result
    rec['initialIds']=disk()
    u=C.WinDLL('user32');rc=W.RECT()
    def guard():
        check()
        need(row()['is_focused'] and disk()==rec['initialIds'] and u.GetClientRect(W.HWND(hwnd),C.byref(rc)) and u.GetDpiForWindow(W.HWND(hwnd))==96 and (rc.right,rc.bottom)==(width,638),'different window or file')
    guard();rec['client']=[width,638,96];used=set()
    def read(tag):
        rec['stage']=tag;guard()
        ns=snap(tag);sid=rec['reads'][-1]['snapshot']
        guard()
        state=observe_state(ns,sid,vis,aid,compact)
        state.update(tag=tag,snapshot=sid)
        rec.setdefault('frames',[]).append(state)
        (root/'evidence'/(prefix+tag+'-owned-tree.json')).write_text(json.dumps(ns[0],ensure_ascii=False),'utf8')
        return ns,sid,state
    def photo(tag):
        guard()
        path=private/(prefix+tag+'-owned-window.png')
        need(not path.exists(),'stale image')
        f=ad("screenshot","--app",app.name,"--window-id",wid,str(path))
        guard()
        b=path.read_bytes()
        need(b.startswith(b'\x89PNG\r\n\x1a\n') and struct.unpack('>II',b[16:24])==(f['width'],f['height']),'invalid image')
        (root/'evidence'/path.name).write_bytes(b)
    def send(frame,key):
        ns,sid,s=frame
        ref=select(ns,sid,key,used,vis)
        need(key in allowed and ref and not s['unexpected'],'blocked target')
        guard();used.add(ref)
        a=dict(ref=ref,snapshot=sid,key=key,attempts=1)
        rec.setdefault('actions',[]).append(a)
        op=allowed[key]
        try:res=ad(op,ref,*([entry] if op=='set-value' else []))
        except Exception as exc:
            error=a['error']=getattr(exc,'report',type(exc).__name__)
            if not isinstance(error,dict) or error.get('delivery')!='delivered_unverified':raise
        else:a['disposition']=res.get('disposition')
        guard();time.sleep(.28)
    try:
        for i in range(6):
            before=read('before'+str(i))
            if restored(before[2]):break
            time.sleep(.15)
        photo('before');need(restored(before[2]),'initial document missing')
        send(before,('button',spot))
        opened=read('opened');photo('opened')
        need(isolated(opened[2]),'covered control remains or query lost')
        send(opened,('button',spot))
        for i in range(4):
            closed=read('closed'+str(i))
            if restored(closed[2]) and closed[2]['body']==before[2]['body']:break
            time.sleep(.14)
        photo('closed')
        need(restored(closed[2]) and closed[2]['body']==before[2]['body'] and closed[2]['eolRef']!=before[2]['eolRef'],'document or status not restored')
        rec['isolatedAndReturned']=True
        if compact:
            rec['stage']='compact-isolated-returned'
            return
        send(closed,('button',spot))
        q=read('again')
        need(isolated(q[2]),'query not isolated')
        send(q,('button',cmd))
        s=read('scope')
        need(isolated(s[2]) and s[2]['commandScope'],'commands not active')
        if s[2]['choice']==0:
            send(s,('textfield',spot))
            s=read('search')
        need(s[2]['choice']==1 and isolated(s[2]) and s[2]['commandScope'],'command not unique')
        send(s,('option',entry))
        result=read('result');photo('result')
        need(not result[2]['query'] and result[2]['conversion'] and result[2]['cancelFocused'] and result[2]['rich'],'no line ending picker focus')
        rec['stage']='isolated-returned-command-opened'
    finally:
        rec['finalIds']=disk()
