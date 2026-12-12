"""One R28 slider at a time. Only SetValue is in this scenario."""
import ctypes as C
from ctypes import wintypes as W
import hashlib,json,re,struct,time
names=("H1 QA120 Alpha","H2 QA120 Beta","H3 QA120 Gamma")
handle="texzi.editor.outline.resize"
ruler="texzi.editor.outline.ruler"
surface="texzi.editor.accessory.surface"
body="rich-editor-document-scroll"
inner="texzi.editor.outline.scroll"
title='QA120-outline.md（已保存）'
anchor='转到行与列，当前第 1 行第 3 列，快捷键 Ctrl+G'

def stage(doc,seed,rec):
    raw=doc.read_bytes()
    assert raw.startswith(b'# QA120 Alpha') and raw.count(b'# Chapter ')==36 and len(raw)==921
    assert len(seed["tabs"])==1 and seed["tabs"][0]["view"]["rich"] and seed["split"] is None
    seed["sidebar"]=False
    seed["placement"]["bounds"]["size"]={"width":502 if rec["case"]=="outline-narrow" else 962,"height":640}
    rec["configuredSide"]="right"
    rec["sourceSHA"]=hashlib.sha256(raw).hexdigest()

def probe(nodes,aid,visible):
    def by_id(k):
        matches=[n for n in nodes if aid(n)==k]
        return matches[0] if len(matches)==1 and visible(matches[0]) else None
    def matches(name,role="button"):
        return [n for n in nodes if n.get("role")==role and n.get("name")==name and visible(n)]
    labels=matches(title)
    v=by_id(body)
    doc=[n for n in (v or {}).get("children",[]) if n["role"]=="button" and visible(n) and n.get('name','').startswith('QA120 Alpha QA120 Beta QA120 Gamma QA body.')]
    markers=matches("折叠正文 · QA120 Alpha")
    texts=matches("富文本模式")
    panes=[by_id(x) for x in (surface,inner,body,ruler,handle)]
    res=dict(rects={k:n['bounds'] if n else None for k,n in zip(('card','inner','body','ruler','handle'),panes)},
        titles={s:[n.get('bounds') for n in matches(s)] for s in names},active=len(labels)==1 and 'selected' in labels[0].get('states',[]),
        handles=sum(aid(n)==handle for n in nodes),caret=len(matches(anchor))==1,
        rich=len(texts)==1 and 'selected' in texts[0].get('states',[]),
        content=hashlib.sha256(doc[0]['name'].encode('utf8')).hexdigest() if len(doc)==1 else None,
        marker=markers[0]['bounds'] if len(markers)==1 else None,
        focus=[dict(role=n['role'],bounds=n['bounds'],id=aid(n)) for n in nodes if 'focused' in n.get('states',[]) and n.get('role')!='window'],
        qualified=not any(n.get('role') in ('dialog','alert') and visible(n) for n in nodes))
    slider=by_id(handle)
    if slider:
        ref=slider.get("ref_id") or ""
        res['slider']=dict(name=slider.get('name'),role=slider.get('role'),actions=slider.get('available_actions'),states=slider.get('states'),ref=ref)
        b=res['rects']['card'];h=slider['bounds']
        if (b and slider.get('role')=='slider' and slider.get('name')=='调整大纲宽度'
            and not slider.get('identity_unproven') and 'SetValue' in (slider.get("available_actions") or [])
            and {n['ref_id'].split(':')[0] for n in nodes if n.get('ref_id')}=={ref.split(':')[0]}
            and sum(n.get("ref_id")==ref for n in nodes)==1 and re.fullmatch(r"@[^:]+:e\d+",ref)
            and h['width']==6 and h['x']==b['x']+1 and h['y']==b['y']+1 and h['height']==b['height']-2):
            res['ref']=ref
    return res

def eligible(state,width,narrow=False):
    if not all(state[k] for k in ('qualified','rich','active','caret','content','marker')):return False
    rect=state['rects']
    if not rect['body']:return False
    if narrow:
        return bool(state['handles']==0 and rect['ruler'] and rect['ruler']['width']==40)
    return bool(state.get('ref') and rect['card']['width']==width and rect['inner'] and rect['inner']['width']==width-2 and
        all(len(vals)==1 for vals in state['titles'].values()))

def observe(rec,snap,invoke,ad,check,row,visible,autoid,require,root,private,app,hwnd,wid):
    narrow=rec['case']=='outline-narrow'
    rect=W.RECT()
    u=C.WinDLL("user32")
    check()
    require(u.GetClientRect(W.HWND(hwnd),C.byref(rect)) and u.GetDpiForWindow(W.HWND(hwnd))==96,"unknown DPI")
    rec['client']=[rect.right,rect.bottom,96]
    require(rect.right==(500 if narrow else 960) and 636<=rect.bottom<=642,'wrong client')
    trail=rec['rangeReads']=[]
    events=rec['rangeActions']=[]
    def read(tag,expected):
        rec['stage']=tag
        for i in range(7):
            ns=snap(tag+'-'+str(i))
            st=probe(ns,autoid,visible)
            st.update(tag=tag,observed=time.monotonic())
            trail.append(st)
            if eligible(st,expected,narrow):break
            time.sleep(.18)
        key=rec['case']+'-'+tag+'-owned-'
        (root/'evidence'/(key+'tree.json')).write_text(json.dumps(ns[0],ensure_ascii=False),'utf8')
        dst=private/(key+'window.png')
        require(not dst.exists(),'capture file already present')
        check()
        pic=ad("screenshot","--app",app.name,"--window-id",wid,str(dst))
        check()
        raw=dst.read_bytes()
        require(raw.startswith(b"\x89PNG\r\n\x1a\n") and struct.unpack('>II',raw[16:24])==(pic['width'],pic['height']),'invalid PNG')
        (root/'evidence'/dst.name).write_bytes(raw)
        st['pngSHA']=hashlib.sha256(raw).hexdigest()
        require(eligible(st,expected,narrow),'missing range or readback boundary')
        return st
    base=read('before',234)
    if narrow:
        rec['stage']='ruler-only-no-handle'
        return
    current=base
    for label,old,value in [('wider',234,242),('restored',242,234)]:
        ns=snap('target-'+label)
        q=probe(ns,autoid,visible)
        require(eligible(q,old) and q['rects']==current['rects'] and q['content']==base['content'] and q['ref'] not in [e['ref'] for e in events],'fresh slider refused')
        require(sum(n.get('name')=='调整大纲宽度' for n in ns)==1 and row().get('is_focused'),'inactive or ambiguous')
        check()
        event=dict(value=value,ref=q['ref'],fromWidth=old,attempts=1)
        events.append(event)
        try:
            reply=ad('set-value',q['ref'],str(value))
        except Exception as exc:
            event['error']=getattr(exc,'report',type(exc).__name__)
            if not isinstance(event['error'],dict) or event['error'].get('delivery')!='delivered_unverified':raise
            reply={'disposition':{'delivery':'delivered_unverified'}}
        check()
        event['disposition']=reply.get('disposition')
        def steps(data):
            if isinstance(data,dict):
                if data.get('disposition'):event['disposition']=data['disposition']
                for s in data.get('steps') or []:
                    yield {k:s.get(k) for k in ('label','mechanism','verified','outcome')}
                for k in ('action','result','action_result'):yield from steps(data.get(k))
        event['native']=list(steps(reply))
        time.sleep(.2)
        current=read(label,value)
        require(current['content']==base['content'],'document changed')
        event['readback']=current['rects']['card']['width']
    rec['stage']='width-roundtrip'
