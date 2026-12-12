"""Single command-panel invocation in the left editor. No status action."""
import hashlib,json,time,re,ctypes as C
from ctypes import wintypes as W
L='Left anchor\n左侧哨兵\nTail\n'
R='# 右稿\n甲\U0001F469\u200d\U0001F4BBe\u0301\n\n右边哨兵\nEND\n'
BOM=b'\xef\xbb\xbf'
caption='转到行与列'
label='目标行号或行:列'
accept='转到指定行列'
start='转到行与列，当前第 1 行第 2 列，快捷键 Ctrl+G'
goal='转到行与列，当前第 2 行第 3 列，快捷键 Ctrl+G'
def stage(doc,seed,rec,wide):
    left=doc.with_name('QA23-left.md')
    assert not left.exists() and doc.name=='QA23-right.md'
    left.write_bytes(L.encode());doc.write_bytes(BOM+R.encode())
    lines=R.encode().splitlines(True)
    assert lines[2]==b'\n' and len(lines[0])+3==12 and sum(map(len,lines[:3]))==28 and lines[3].startswith('右边哨兵'.encode())
    assert hashlib.sha256(doc.read_bytes()).hexdigest()=='91679f07a2cfcd6253f0a082f6a82842c58f389969ca45f7a4b2c30be0f9923c'
    assert hashlib.sha256(left.read_bytes()).hexdigest()=='92e29324d624d7b47e0477214005abfe1c224e854e710f995486195114c1a20b'
    def record(n,p,b):
        return dict(seed['tabs'][0],id=n,path=wide(p),view=dict(rich=False,wrap=False,tabs=None,selection=[[[b,b]],0],scroll=[0.,0.]))
    a=record(21,left,1);b=record(22,doc,12)
    seed.update(active=21,tabs=[a,b],sidebar=False,split={'id':22,'active':False,'down':False,'view':b['view']})
    seed['placement']['bounds']['size']={'width':560,'height':640}
    rec['seed']={'left':a['view'],'right':b['view'],'targetByte':18,'targetDiskByte':18}
    assert L.encode().index('哨'.encode())==18
    return left
def files(paths):
    docs=[]
    for p,data in zip(paths,(BOM+R.encode(),L.encode(),b'# QA Neighbor\n'),strict=True):
        assert p.resolve(strict=True)==p and not p.lstat().st_file_attributes & 0x400 and p.read_bytes()==data
        st=p.stat()
        docs.append([st.st_dev,st.st_ino,hashlib.sha256(data).hexdigest(),len(data)])
    assert len({tuple(x[:2]) for x in docs})==3 and all(x[1] for x in docs)
    return docs
def only(ns,role,name):
    hits=[n for n in ns if n['role']==role and n.get('name')==name]
    if len(hits)==1:return hits[0]
spot='命令面板（Spotlight）'
scope='搜索范围：命令'
cmd='转到行/列'
def pick(ns,sid,name,vis,role=None):
    role=role or ('textfield' if name==label else 'button')
    act='SetValue' if role=='textfield' else 'Click'
    n=only(ns,role,name)
    if not n or not vis(n) or n.get('identity_unproven') or act not in n.get('available_actions',[]):return
    ref=n.get('ref_id','')
    if not re.fullmatch('@'+re.escape(sid)+r':e\d+',ref) or sum(i.get('ref_id')==ref for i in ns)!=1:return
    return ref
def dialog(ns,sid,vis,walk):
    ds=[x for x in ns if x['role']=='dialog']
    if len(ds)!=1 or not vis(ds[0]) or ds[0].get('name')!=caption:return
    inside=list(walk(ds[0]));field=only(ns,'textfield',label)
    if not field or not pick(ns,sid,label,vis) or not pick(ns,sid,accept,vis):return
    if not all(any(x is n for x in inside) for n in (field,only(ns,'button',accept))):return
    if [n for n in ns if n['role']!='window' and 'focused' in n.get('states',[])]!=[field]:return
    return field
def source(ns,sid,vis,pos):
    if any(n['role'] in ('dialog','alert') for n in ns) or not pick(ns,sid,pos,vis):return
    sep=only(ns,'slider','左右编辑组分隔线');a=only(ns,'textfield',L);b=only(ns,'textfield',R)
    if not all(n and vis(n) for n in (sep,a,b)):return
    if [n for n in ns if n['role']!='window' and 'focused' in n.get('states',[])]!=[a]:return
    if sum(n.get('name')=='纯文本模式' and vis(n) and 'selected' in n.get('states',[]) for n in ns)!=2:return
    l=a['bounds'];r=b['bounds'];s=sep['bounds']
    if not l['x']<s['x']<r['x']:return
    for name in ('QA23-left.md','QA23-right.md'):
        leaf=only(ns,'menubutton','浏览：'+name)
        if not leaf or not vis(leaf):return
    saved=[n for n in ns if n['role']=='group' and (n.get('name') or '').startswith('组 1 · ') and (n.get('name') or '').endswith('QA23-left.md · 已保存') and vis(n)]
    if len(saved)!=1:return
    return dict(left=l,right=r,divider=s,status=pos)
def panel(ns,sid,vis,scoped=False):
    q=only(ns,'textfield',spot)
    if not q or not pick(ns,sid,spot,vis,'textfield') or [n for n in ns if n['role']!='window' and 'focused' in n.get('states',[])]!=[q]:return False
    if any(n['role'] in ('dialog','alert') for n in ns) or not pick(ns,sid,scope,vis):return False
    return not scoped or 'selected' in only(ns,'button',scope).get('states',[])
def observe(rec,snap,ad,check,row,vis,need,root,private,app,hwnd,wid,paths,walk):
    u=C.WinDLL('user32');rc=W.RECT()
    fresh=set();events=rec['actions']=[]
    def guard():
        check()
        need(row()['is_focused'] and files(paths)==rec['firstIDs'] and u.GetClientRect(W.HWND(hwnd),C.byref(rc)) and u.GetDpiForWindow(W.HWND(hwnd))==96,'identity change')
        rec['client']=[rc.right,rc.bottom,96]
    def read(tag,condition):
        rec['stage']=tag
        for i in range(6):
            key=tag+str(i);guard();ns=snap(key);guard()
            sid=rec['reads'][-1]['snapshot']
            (root/'evidence'/('line-'+key+'-owned-tree.json')).write_text(json.dumps(ns[0],ensure_ascii=False),'utf8')
            if condition(ns,sid):break
            time.sleep(.19)
        guard();dest=private/('line-'+tag+'-owned-window.png')
        need(not dest.exists(),'stale image')
        ad('screenshot','--app',app.name,'--window-id',wid,str(dest))
        guard()
        (root/'evidence'/dest.name).write_bytes(dest.read_bytes())
        need(condition(ns,sid),'uncertain '+tag)
        return ns,sid
    plan=[('button',spot),('button',scope),('option',cmd),('textfield',label),('button',accept)]
    def send(ns,sid,name,role='button'):
        ref=pick(ns,sid,name,vis,role)
        need((role,name)==plan[len(events)] and ref and sid not in fresh,'no unique fresh action')
        guard();fresh.add(sid)
        e={'ref':ref,'snapshot':sid,'name':name,'attempts':1};events.append(e)
        e['role']=role
        if role=='textfield':e['literal']={spot:cmd,label:'2:3'}[name]
        try:resp=ad('set-value',ref,e['literal']) if role=='textfield' else ad('click',ref)
        except Exception as exc:
            err=e['error']=getattr(exc,'report',{})
            if not isinstance(err,dict) or err.get('delivery')!='delivered_unverified':raise
        else:e['disposition']=resp.get('disposition')
        guard();time.sleep(.27)
    ns,sid=read('initial',lambda ns,sid:source(ns,sid,vis,start))
    rec['initial']=source(ns,sid,vis,start)
    send(ns,sid,spot)
    ns,sid=read('opened',lambda ns,sid:panel(ns,sid,vis))
    send(ns,sid,scope)
    ns,sid=read('scope',lambda ns,sid:panel(ns,sid,vis,True))
    need(sum(n['role']=='option' and n.get('name')==cmd for n in ns)<=1,'ambiguous command')
    if not pick(ns,sid,cmd,vis,'option'):
        plan.insert(2,('textfield',spot))
        send(ns,sid,spot,'textfield')
        ns,sid=read('choice',lambda ns,sid:panel(ns,sid,vis,True) and pick(ns,sid,cmd,vis,'option'))
    send(ns,sid,cmd,'option')
    ns,sid=read('dialog',lambda ns,sid:not only(ns,'textfield',spot) and dialog(ns,sid,vis,walk))
    send(ns,sid,label,'textfield')
    def literal(ns,sid):
        q=dialog(ns,sid,vis,walk)
        return q and q.get('value')=='2:3'
    ns,sid=read('literal',literal)
    rec['readback']=dialog(ns,sid,vis,walk)['value']
    send(ns,sid,accept)
    ns,sid=read('submitted',lambda ns,sid:source(ns,sid,vis,goal))
    rec['final']=source(ns,sid,vis,goal)
    need(all(rec['initial'][k]==rec['final'][k] for k in ('right','divider')),'right changed')
    rec['stage']='left-via-command-panel'
