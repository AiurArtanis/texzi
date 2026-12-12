"""One right-group heading jump and conditional Spotlight cancellation on an owned synthetic fixture."""
import ctypes, hashlib, json, struct, time
from ctypes import wintypes
from pathlib import Path
import runpy,re
base=runpy.run_path(str(Path(__file__).with_name('qa_v061_scoped_views.py')))
unique,actionable,paired,IDS=[base[k] for k in ('unique','actionable','paired','IDS')]
prop='texzi.editor.outline.'
spot='命令面板（Spotlight）'
command='搜索范围：命令'
entry='转换换行符'
cancel='取消'
convert='转换为 CRLF'
def walk(n):
    yield n
    for ch in n.get('children',[]):yield from walk(ch)
def inside(a,b):
    return all(b[x]<=a[x] and a[x]+a[y]<=b[x]+b[y] for x,y in (('x','width'),('y','height')))
def byname(ns,role,name):
    return [n for n in ns if (n.get('role'),n.get('name'))==(role,name)]
def focus(ns,vis):
    return [n for n in ns if n.get('role')!='window' and vis(n) and 'focused' in n.get('states',[])]
def cards(ns,aid,vis):
    children=ns[0]['children']
    surfaces=[n for n in ns if aid(n)=='texzi.editor.accessory.surface' and vis(n)]
    panes=paired(ns,aid,walk,vis)
    found={}
    for side,key in enumerate(IDS):
        rail=unique(ns,lambda n:aid(n)==prop+('ruler.secondary' if side else 'ruler'))
        actionable(ns,rail,vis,'Click')
        b=panes[key]['viewport'];r=rail['bounds']
        if rail.get('name')!='文档大纲' or rail['role']!='button' or r['x']!=b['x']+b['width'] or r['width']!=40:raise ValueError('rail')
        i,=[i for i,v in enumerate(children) if v is rail]
        if i+1>=len(children) or not any(children[i+1] is n for n in surfaces):continue
        sf=children[i+1];sb=sf['bounds']
        sc=unique(sf['children'],lambda n:aid(n)==prop+'scroll' and vis(n))
        c=sc['bounds']
        if not (inside(c,b) and inside(c,sb) and sb['x']>=b['x'] and sb['x']+sb['width']==r['x']+1 and sb['y']==r['y'] and c['x']+c['width']==r['x'] and sc['role']=='group'):
            raise ValueError('surface containment')
        if 'Scroll' in sc.get('available_actions',[]):actionable(ns,sc,vis,'Scroll')
        found[side]=sc
    if len(found)!=len(surfaces) or len(found)!=sum(aid(n)==prop+'scroll' and vis(n) for n in ns):raise ValueError('unbound card')
    return found
def card(ns,aid,vis):
    c=cards(ns,aid,vis)
    if 1 not in c:raise ValueError('no right card')
    return c[1]
def left(ns,aid,vis):
    c=cards(ns,aid,vis).get(0)
    if c:return dict(bounds=c['bounds'],marks=marks(c,vis))
def marks(n,vis):
    box=n['bounds']
    return {v['name']:v['bounds']['y']-box['y'] for v in walk(n) if v['role']=='button' and vis(v) and
        re.fullmatch('H[123] (QA120 (Alpha|Beta|Gamma)|Chapter [0-9]{2})',v.get('name') or '')}
def stable(p):
    return [{k:p[id][k] for k in ('viewport','document','offset','headings')} for id in IDS]
def ruler(ns,aid,vis):
    n=unique(ns,lambda v:aid(v)==prop+'ruler.secondary')
    if n['role']!='button' or n.get('name')!='文档大纲':raise ValueError('wrong ruler')
    actionable(ns,n,vis,'Click')
    return n
def target(ns,n,vis,source,right):
    candidates=[]
    for v in walk(n):
        label=v.get('name') or ''
        if not (v.get('role')=='button' and vis(v) and re.fullmatch('H1 Chapter [0-9]{2}',label) and inside(v['bounds'],n['bounds'])):continue
        chapter=label[3:]
        if 'selected' in v.get('states',[]) or chapter=='Chapter 03' or '折叠正文 · '+chapter in right['headings']:continue
        if len(byname(walk(n),'button',label))!=1 or sum(vis(vv) for vv in byname(ns,'button',label))!=1:continue
        indicator=('# '+chapter+'\n').encode()
        if source.count(indicator)!=1:continue
        at=source.index(indicator)+2
        if at<=109:continue
        try: actionable(ns,v,vis,'Click')
        except ValueError:continue
        candidates.append((v,dict(label=label,at=at,line=source[:at].count(b'\n')+1,column=3,fold='折叠正文 · '+chapter)))
    if not candidates:raise ValueError('no fully visible, unselected, off-viewport heading')
    return candidates[-1]
def stage(doc,seed,rec):
    base['stage'](doc,seed,rec)
    seed['placement']['bounds']['origin']['x']=4
    assert rec['splitSeed']['sha256']=='f1ff8ec10e13e5053b802605bf0b8e43544a3ee6db3b441b3719c390916c0731'
    assert seed['split']['view']['selection']==[[[109,109]],0]
def filekeys(paths):
    out=[]
    for p in paths:
        with p.open('rb') as stream:
            import os
            st=os.fstat(stream.fileno())
            if not st.st_ino or st.st_nlink!=1 or st.st_file_attributes&1024:raise ValueError('file binding')
            out.append([st.st_dev,st.st_ino,hashlib.sha256(stream.read()).hexdigest()])
    return out
def observe(rec,snap,invoke,ad,check,row,vis,aid,need,root,private,app,hwnd,wid,doc,files):
    u=ctypes.WinDLL('user32',use_last_error=True)
    u.GetClientRect.argtypes=[wintypes.HWND,ctypes.POINTER(wintypes.RECT)]
    u.GetDpiForWindow.argtypes=[wintypes.HWND]
    rect=wintypes.RECT()
    check()
    need(u.GetClientRect(hwnd,ctypes.byref(rect)),'client')
    rec['client']=[rect.right,rect.bottom,u.GetDpiForWindow(hwnd)]
    need(rec['client']==[960,638,96],'client size/DPI')
    source=doc.read_bytes()
    need(hashlib.sha256(source).hexdigest()==rec['splitSeed']['sha256'] and rec['originalKeys']==filekeys(files),'fixture drift')
    used=set()
    def read(tag,pred=lambda ns:True):
        rec['stage']=tag
        for i in range(6):
            ns=snap(tag+'-'+str(i))
            need(not any(n.get('role') in ('dialog','alert') and vis(n) for n in ns),'unexpected modal')
            try:
                if pred(ns):break
            except ValueError:pass
            time.sleep(.18)
        (root/'evidence'/(tag+'-owned-tree.json')).write_text(json.dumps(ns[0],ensure_ascii=False),'utf8')
        check()
        dest=private/(tag+'-owned-window.png')
        need(not dest.exists(),'image reuse')
        reply=ad('screenshot','--app',app.name,'--window-id',wid,str(dest))
        check()
        raw=dest.read_bytes()
        need(raw.startswith(b'\x89PNG\r\n\x1a\n') and struct.unpack('>II',raw[16:24])==(reply['width'],reply['height']),'image scope')
        (root/'evidence'/dest.name).write_bytes(raw)
        return ns
    def send(ns,n,tag,op='click'):
        need(op in ('scroll','click','set-value') and tag not in [x['tag'] for x in rec.get('sends',[])],'unexpected/repeated action')
        ref=actionable(ns,n,vis,{'click':'Click','scroll':'Scroll','set-value':'SetValue'}[op])
        sid=ref.split(':')[0]
        need(sid not in used and not any((v.get('ref_id') or '').split(':')[0]!=sid for v in ns if v.get('ref_id')),'stale/cross snapshot')
        if op=='set-value':need(n.get('name')==spot and focus(ns,vis)==[n],'query not focused')
        if op=='scroll':need(n is card(ns,aid,vis),'wrong scroll')
        if tag=='jump':need(any(t is n for t in walk(card(ns,aid,vis))),'wrong heading scope')
        if op=='click':need(n.get('name') in ('文档大纲',spot,command,entry,cancel,rec.get('target',{}).get('label','FORBIDDEN')),'unexpected click')
        check();used.add(sid)
        rec['stage']='send-'+tag
        note=dict(tag=tag,op=op,ref=ref,attempts=1)
        rec.setdefault('sends',[]).append(note)
        try:
            reply=ad(op,ref,*({'click':[], 'scroll':['--direction','down','--amount','1'],'set-value':[entry]}[op]))
            note['disposition']=reply.get('disposition')
        except Exception as ex:
            note['refusal']=getattr(ex,'report',{})
            if note['refusal'].get('delivery')!='delivered_unverified':raise
        check();time.sleep(.32)
    def pair(ns):return paired(ns,aid,walk,vis)
    def status(ns):return unique(ns,lambda n:n.get('role')=='button' and vis(n) and (n.get('name') or '').startswith('转到行与列，当前第'))['name']
    def inright(ns):
        box=pair(ns)[IDS[1]]['viewport']
        n=card(ns,aid,vis);b=n['bounds']
        return left(ns,aid,vis)==rec['peerCard'] and box['x']<=b['x'] and b['x']+b['width']<=box['x']+box['width']+40 and len(marks(n,vis))>4
    def rfocus(ns):
        f=focus(ns,vis)
        if len(f)!=1 or f[0]['role']!='textfield' or 'SetValue' not in f[0].get('available_actions',[]):return False
        return inside(f[0]['bounds'],pair(ns)[IDS[1]]['viewport']) and bool([n for n in ns if (n.get('name') or '').startswith('组 2 · ') and vis(n)])
    ns=read('before',lambda ns:bool(pair(ns)) and bool(ruler(ns,aid,vis)))
    init=pair(ns);rec['before']=stable(init);rec['peerCard']=left(ns,aid,vis)
    need(not any(aid(n)==prop+'scroll' and vis(n) and n['bounds']['x']>=init[IDS[1]]['viewport']['x'] for n in ns),'right card already open')
    send(ns,ruler(ns,aid,vis),'right-ruler')
    ns=read('card',inright)
    need(inright(ns),'no isolated right card')
    sc=card(ns,aid,vis)
    rec['opened']=stable(pair(ns));rec['beforeScroll']=marks(sc,vis);rec['cursorBefore']=status(ns)
    need(rec['opened']==rec['before'],'body moved at open')
    if 'Scroll' in sc.get('available_actions',[]):
        send(ns,sc,'outline','scroll')
        ns=read('scrolled',lambda ns:inright(ns) and marks(card(ns,aid,vis),vis)!=rec['beforeScroll'])
        need(inright(ns),'card scope lost')
        sc=card(ns,aid,vis)
        later=rec['afterScroll']=marks(sc,vis);before=rec['beforeScroll']
        rec['scrollDelta']={k:later[k]-before[k] for k in sorted(before.keys()&later.keys())}
        rec['scrollConfirmed']=bool(rec['scrollDelta']) and all(v<0 for v in rec['scrollDelta'].values())
        rec['scrolled']=stable(pair(ns))
        need(rec['scrolled']==rec['opened'] and status(ns)==rec['cursorBefore'],'body or caret moved on outline scroll')
    else:rec['scrollConfirmed']=None
    n,goal=target(ns,sc,vis,source,pair(ns)[IDS[1]])
    rec['target']=goal
    expected=f"转到行与列，当前第 {goal['line']} 行第 3 列，快捷键 Ctrl+G"
    need(status(ns)!=expected,'already selected')
    send(ns,n,'jump')
    def reached(ns):
        a=stable(pair(ns))
        return (a[0]==rec['before'][0] and a[1]['offset']!=rec['before'][1]['offset'] and goal['fold'] in a[1]['headings']
            and status(ns)==expected and rfocus(ns) and 1 not in cards(ns,aid,vis) and left(ns,aid,vis)==rec['peerCard'])
    ns=read('jumped',reached)
    rec.update(jumped=stable(pair(ns)),cursorAfter=status(ns),rightFocus=rfocus(ns),peerAfter=left(ns,aid,vis))
    need(reached(ns) and filekeys(files)==rec['originalKeys'],'jump not confirmed')
    rec['jumpVerified']=True
    def one(ns,role,name):return unique(ns,lambda n:n['role']==role and n.get('name')==name)
    def query(ns):
        q=one(ns,'textfield',spot)
        return vis(q) and focus(ns,vis)==[q]
    send(ns,one(ns,'button',spot),'spotlight')
    ns=read('opened',query)
    need(query(ns),'query focus')
    send(ns,one(ns,'button',command),'commands')
    def scope(ns):return query(ns) and 'selected' in one(ns,'button',command).get('states',[])
    ns=read('scope',scope)
    need(scope(ns),'command scope')
    send(ns,one(ns,'textfield',spot),'search','set-value')
    def option(ns):return scope(ns) and vis(one(ns,'option',entry))
    ns=read('filtered',option)
    need(option(ns),'no exact choice')
    send(ns,one(ns,'option',entry),'choice')
    def picker(ns):
        c=one(ns,'button',cancel)
        return not byname(ns,'textfield',spot) and vis(one(ns,'button',convert)) and focus(ns,vis)==[c] and vis(c)
    ns=read('dialog',picker)
    need(picker(ns),'cancel not focused or conversion absent')
    send(ns,one(ns,'button',cancel),'cancel')
    def back(ns):return not byname(ns,'textfield',spot) and not byname(ns,'button',cancel) and not byname(ns,'button',convert) and reached(ns)
    ns=read('returned',back)
    rec.update(afterCancel=stable(pair(ns)),finalStatus=status(ns),finalFocus=rfocus(ns))
    need(back(ns) and rec['afterCancel']==rec['jumped'] and filekeys(files)==rec['originalKeys'],'return not verified')
    rec['stage']='cancelled-at-right-anchor'
