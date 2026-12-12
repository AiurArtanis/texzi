"""Offline selector contract for a 960 DIP owned Source document."""
import re
spot="命令面板（Spotlight）"
cmd="搜索范围：命令"
right="向右拆分编辑组"
merge="合并为单一编辑组"
scope={('button',spot):'click',('button',cmd):'click',('option',merge):'click',('textfield',spot):'set-value',('menubutton',right):'expand'}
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

def layout(ns,doc,raw,vis):
    def items(role,name):
        return [n for n in ns if n.get('name')==name and n.get('role')==role and vis(n)]
    def boxes(role,name):
        return sorted([n['bounds'] for n in items(role,name)],key=lambda b:b['x'])
    value=raw.decode('utf-8')
    body=boxes('button',' '.join(value.split()))
    fields=sorted(items('textfield',value),key=lambda n:n['bounds']['x'])
    active=[i+1 for i,n in enumerate(fields) if 'focused' in n.get('states',())]
    focus=[n for n in ns if n.get('role')!='window' and 'focused' in n.get('states',()) and vis(n)]
    field=[n['bounds'] for n in fields]
    rail=boxes('slider','左右编辑组分隔线')
    anchored=len(items('button','转到行与列，当前第 1 行第 1 列，快捷键 Ctrl+G'))==1
    same=(len(body)==len(field) and all(f['x']==b['x'] and f['width']==b['width'] and b['y']<=f['y']<b['y']+b['height'] for f,b in zip(field,body)))
    noModal=all(n.get('role')!='dialog' or not vis(n) for n in ns) and not items('textfield',spot)
    one=not rail and len(body)==1 and same and anchored and noModal and len(items('group',str(doc)+' · 已保存'))==1
    two=(len(rail)==1 and len(body)==2 and same and anchored and noModal
        and body[0]['x']+body[0]['width']<=rail[0]['x'] and rail[0]['x']+rail[0]['width']<=body[1]['x']
        and len(items('group','组 2 · '+str(doc)+' · 已保存'))==1)
    return dict(regular=one,split=two,anchored=anchored,body=body,fields=field,focus=active,uniqueFocus=len(focus)==1 and len(active)==1,rail=rail)

def act(read,keep,deliver,action,guard,need,rec):
    # The caller verifies PID/FILETIME, session, HWND, complete tree, 96 DPI, expected title & bytes around each observation.
    # guard returns the last full observed layout and its refs. No stale-ref fallback.
    import time
    def frame(tag,criterion):
        for i in range(6):
            read(tag+str(i))
            state,ns,vis=guard()
            if criterion(state):break
            time.sleep(.15)
        keep(tag)
        need(criterion(state),'unconfirmed '+tag)
        rec[tag]=state
        return state,ns
    def focused(s,n):return s['uniqueFocus'] and s['focus']==[n]
    def steady(s):return s['regular'] and focused(s,1)
    base,_=frame('single',steady)
    need(base['body'][0]['width']>=600 and action('menubutton',right),'not a wide, unique split target')
    deliver('menubutton',right)
    read('directions');keep('directions',False)
    state,ns,vis=guard()
    choices=[n for n in ns if n.get('name')==right and n.get('role') in ('menuitem','radiomenuitem','menuitemradio')]
    need(not state['rail'] and len(choices)==1 and action(choices[0]['role'],right),'missing exact direction')
    deliver(choices[0]['role'],right)
    time.sleep(.3)
    frame('right',lambda s:s['split'] and focused(s,2))
    deliver('button',spot)
    read('command-open')
    def query():
        state,ns,vis=guard()
        q=[n for n in ns if n.get('role')=='textfield' and n.get('name')==spot]
        return len(q)==1 and vis(q[0]) and 'focused' in q[0].get('states',[])
    need(query() and action('button',cmd),'scope required')
    deliver('button',cmd)
    read('commands')
    def in_commands():
        state,ns,vis=guard()
        b=[n for n in ns if n.get('role')=='button' and n.get('name')==cmd]
        return query() and len(b)==1 and vis(b[0]) and 'selected' in b[0].get('states',[])
    need(in_commands(),'inactive scope')
    if not action('option',merge):
        need(action('textfield',spot),'no query target')
        deliver('textfield',spot,merge)
        time.sleep(.2)
        read('results')
    keep('result',False)
    need(in_commands() and action('option',merge),'missing exact command')
    deliver('option',merge)
    time.sleep(.32)
    final,_=frame('merged',steady)
    need(base['body']==final['body'] and base['fields']==final['fields'],'merged geometry differs')

import hashlib,ctypes as C,struct,json
from ctypes import wintypes as W
raw=b'QA51 TOP\nALPHA51\nBRAVO51\n'
def stage(doc,seed,rec):
    assert doc.name=='QA51.txt' and len(seed['tabs'])==1 and seed['split'] is None
    doc.write_bytes(raw)
    seed['sidebar']=False
    seed['tabs'][0]['view']['rich']=False
    seed['placement']['bounds']['size']={'width':962,'height':640}
    rec['configuredSide']='right'
    rec['sourceSHA']=hashlib.sha256(raw).hexdigest()

def observe(rec,snap,ad,check,row,vis,need,root,private,app,hwnd,wid,doc,peer):
    folder=doc.parent
    paths=(doc,peer)
    def disk():
        for f in (folder,peer.parent,*paths):
            need(f.resolve(strict=True)==f and not f.lstat().st_file_attributes&0x400 and f.is_relative_to(private),'outside fixture')
        need(doc.read_bytes()==raw and set(folder.rglob('*'))=={doc,peer.parent,peer},'contents changed')
        return [[f.stat().st_dev,f.stat().st_ino,f.stat().st_size,hashlib.sha256(f.read_bytes()).hexdigest()] for f in paths]
    rec['fileIdentities']=disk()
    u=C.WinDLL("user32")
    rc=W.RECT()
    def checked():
        check()
        need(u.GetClientRect(W.HWND(hwnd),C.byref(rc)) and u.GetDpiForWindow(W.HWND(hwnd))==96 and (rc.right,rc.bottom)==(960,638),'size changed')
        need(disk()==rec['fileIdentities'] and row()['is_focused'],'inactive window or changed files')
    checked()
    rec['client']=[rc.right,rc.bottom,96]
    ns=[];sid=None;used=set()
    def read(tag):
        nonlocal ns,sid
        rec['stage']=tag
        checked()
        ns=snap(tag)
        sid=rec['reads'][-1]['snapshot']
        checked()
        need(not any(n['role'] in ('dialog','alert') and vis(n) for n in ns),'unexpected dialog')
        rec.setdefault('layouts',[]).append(dict(tag=tag,view=layout(ns,doc,raw,vis)))
    def guard():return layout(ns,doc,raw,vis),ns,vis
    def keep(tag,photo=True):
        checked()
        key='groups-'+tag+'-owned-'
        (root/'evidence'/(key+'tree.json')).write_text(json.dumps(ns[0],ensure_ascii=False),'utf8')
        if not photo:return
        path=private/(key+'window.png')
        need(not path.exists(),'stale image')
        frame=ad("screenshot","--app",app.name,"--window-id",wid,str(path))
        checked()
        img=path.read_bytes()
        need(img.startswith(b'\x89PNG\r\n\x1a\n') and struct.unpack('>II',img[16:24])==(frame['width'],frame['height']),'invalid frame')
        (root/'evidence'/path.name).write_bytes(img)
    def action(role,name):return target(ns,role,name,sid,used,vis)
    def deliver(role,name,value=None):
        key=(role,name)
        ref=action(role,name)
        need(ref and (value==merge if scope[key]=='set-value' else value is None),'ambiguous or missing action')
        used.add(ref)
        checked()
        row0=dict(role=role,name=name,ref=ref,snapshot=sid,command=scope[key],value=value,attempts=1)
        rec.setdefault('actions',[]).append(row0)
        try:reply=ad(scope[key],ref,*([value] if value is not None else []))
        except Exception as e:
            row0['error']=getattr(e,'report',type(e).__name__)
            if not isinstance(row0['error'],dict) or row0['error'].get('delivery')!='delivered_unverified':raise
        else:row0['disposition']=reply.get('disposition')
        checked()
    act(read,keep,deliver,action,guard,need,rec)
    rec['fileIdentitiesAfter']=disk()
    rec['stage']='single-right-single'
