"""A private read after a single status invocation. No confirmation or input."""
import hashlib,ctypes as C,struct,json,re,time
from ctypes import wintypes as W
from pathlib import Path
spot="命令面板（Spotlight）"
eol="转换换行符（当前：LF）"
anchor="转到行与列，当前第 1 行第 3 列，快捷键 Ctrl+G"
def select(ns,sid,name,used,vis):
    matches=[n for n in ns if n['role']=='button' and n.get('name')==name]
    if len(matches)!=1 or name not in (spot,eol):return None
    n=matches[0];ref=n.get('ref_id') or ''
    if not vis(n) or n.get('identity_unproven') or ref in used or 'Click' not in n.get('available_actions',[]):return None
    if sum(i.get('ref_id')==ref for i in ns)!=1 or not re.fullmatch('@'+re.escape(sid)+r':e\d+',ref):return None
    return ref
def stage(doc,seed,rec):
    raw=doc.read_bytes()
    assert len(raw)==921 and b'\r' not in raw and seed['tabs'][0]['view']['rich'] and seed['split'] is None
    seed['sidebar']=False
    seed['placement']['bounds']['size']={'width':962,'height':640}
    rec['sourceSHA']=hashlib.sha256(raw).hexdigest()
def probe(ns,vis,aid):
    def find(role,name):return [n for n in ns if n.get('role')==role and n.get('name')==name and vis(n)]
    def active(s):return len(find('button',s))==1 and 'selected' in find('button',s)[0].get('states',[])
    focus=[n for n in ns if n.get('role')!='window' and 'focused' in n.get('states',[]) and vis(n)]
    fields=find('textfield',spot)
    return dict(rich=active('富文本模式'),tab=active('QA120-outline.md（已保存）'),origin=len(find('button',anchor))==1,
        query=len(fields),queryFocused=len(fields)==1 and fields==focus,
        eolCount=len(find('button',eol)),cancelFocused=len(focus)==1 and focus==find('button','取消'),
        choices=[n.get('name') for n in ns if n.get('name') in ('转换为 CRLF','转换为 LF','转换换行符','取消')],
        focus=[dict(role=n['role'],label=n.get('name') if n.get('name') in (spot,'取消','转换为 LF','转换为 CRLF',eol) else None,rect=n.get('bounds')) for n in focus],
        knownBody=any(aid(n)=='rich-editor-document-scroll' and vis(n) and any((i.get('name') or '').startswith('QA120 Alpha QA120 Beta QA120 Gamma QA body.') for i in n.get('children',[])) for n in ns),
        unexpected=any(n['role'] in ('dialog','alert') and vis(n) for n in ns))
def observe(rec,snap,ad,check,row,vis,need,root,private,app,hwnd,wid,doc,peer,aid):
    def disk():
        result=[]
        for p in (doc,peer):
            need(p.resolve(strict=True)==p and p.is_relative_to(private) and not p.lstat().st_file_attributes&0x400,'different file')
            result.append([p.stat().st_ino,hashlib.sha256(p.read_bytes()).hexdigest()])
        return result
    rec['initialIds']=disk()
    u=C.WinDLL('user32');rc=W.RECT()
    def guard():
        check()
        need(row()['is_focused'] and disk()==rec['initialIds'] and u.GetClientRect(W.HWND(hwnd),C.byref(rc)) and u.GetDpiForWindow(W.HWND(hwnd))==96 and (rc.right,rc.bottom)==(960,638),'unexpected foreground, disk or size')
    guard();rec['client']=[960,638,96]
    used=set()
    def read(tag):
        rec['stage']=tag;guard()
        ns=snap(tag);sid=rec['reads'][-1]['snapshot']
        guard()
        state=probe(ns,vis,aid)
        state.update(tag=tag,snapshot=sid)
        rec.setdefault('frames',[]).append(state)
        (root/'evidence'/('eol-'+tag+'-owned-tree.json')).write_text(json.dumps(ns[0],ensure_ascii=False),'utf8')
        return ns,sid,state
    def photo(tag):
        guard()
        path=private/('eol-'+tag+'-owned-window.png')
        need(not path.exists(),'stale image')
        f=ad("screenshot","--app",app.name,"--window-id",wid,str(path))
        guard()
        b=path.read_bytes()
        need(b.startswith(b'\x89PNG\r\n\x1a\n') and struct.unpack('>II',b[16:24])==(f['width'],f['height']),'invalid image')
        (root/'evidence'/path.name).write_bytes(b)
    def send(frame,name):
        ns,sid,state=frame
        ref=select(ns,sid,name,used,vis)
        need(ref and not state['unexpected'] and state['origin'],'cannot bind invocation')
        guard();used.add(ref)
        a=dict(ref=ref,snapshot=sid,name=name,attempts=1)
        rec.setdefault('actions',[]).append(a)
        try:res=ad('click',ref)
        except Exception as exc:
            a['error']=getattr(exc,'report',type(exc).__name__)
            if not isinstance(a['error'],dict):raise
        else:a['disposition']=res.get('disposition')
        guard()
    def original(s):
        return s['rich'] and s['tab'] and s['knownBody'] and s['origin'] and not s['query'] and len(s['focus'])==1 and s['focus'][0]['role']=='textfield'
    for i in range(5):
        f=read('before'+str(i))
        if original(f[2]):break
        time.sleep(.16)
    need(original(f[2]),'unconfirmed Rich owner')
    photo('before')
    send(f,spot);time.sleep(.3)
    q=read('open')
    photo('open')
    need(q[2]['queryFocused'] and not q[2]['choices'],'query not alone')
    if not select(q[0],q[1],eol,used,vis):
        rec['stage']='not-addressable';return
    send(q,eol)
    time.sleep(.3)
    read('after')
    time.sleep(.35)
    final=read('settled')
    photo('settled')
    rec['finalIds']=disk()
    rec['stage']='observed'
