"""Post-R31 Save focus offline predicates only. No GUI, process, file or desktop operations.

The caller owns generation/desktop checks before and after every AD command.
Consume a complete 1.3.1 snapshot (wire 2.6 data), never a cached ref or label.
"""
from copy import deepcopy
from hashlib import sha256
from pathlib import PureWindowsPath
import re


A = 'active-87.md'
NEIGHBOR = 'neighbor.md'
SEED = b'# Start87\n\nRECOVERY87ACTIVE\n'
GOLD = b'# Start87\n\n**RECOVERY87ACTIVE**\n'
GUARD = b'QA87 GUARD 271828\n'
ARMS = {'single-small': (), 'single-rich': ('inactive-02.md', 'inactive-03.md', 'inactive-04.md')}
BACKGROUND = {
    'inactive-02.md': (524288, '88519df8371efaecff50e96f5c3b34db7e960913b98f9f7214c21ce859b7b595'),
    'inactive-03.md': (1048576, '1bce60e5d6b868d04db1c1317c81d436c935d0e72a5d3bc7b7c2f9f21e2a847a'),
    'inactive-04.md': (2097152, 'dae3f559854bcf806e9a0ed56456f1950b6973c7eff87a7a5877cdc985bb334a'),
}


def need(ok, why):
    if not ok:
        raise ValueError(why)


def with_selection(record, arm, fixtures):
    """Copy the original seed's 900000010.json in memory, before its final serialization."""
    rec = deepcopy(record)
    names = (A, *ARMS[arm])
    need(rec['version'] == rec['active'] == 1 and rec['split'] is rec['folder'] is None
         and not rec['sidebar'] and rec['placement'] is None, 'wrong workspace')
    root = PureWindowsPath(fixtures)
    need(root.is_absolute() and root.name == 'fixtures' and '..' not in root.parts, 'wrong root')
    for i, (tab, name) in enumerate(zip(rec['tabs'], names, strict=True), 1):
        raw = str(root / name).encode('utf-16le')
        need(tab['id'] == i and tab['draft'] is tab['blank'] is None
             and tab['view'] == {'rich': True, 'zoom_percent': 100}
             and tab['path'] == [int.from_bytes(raw[j:j+2], 'little') for j in range(0, len(raw), 2)],
             'wrong tab')
    rec['tabs'][0]['view']['selection'] = [[[11, 27]], 0]
    return rec


def walk(n):
    yield n
    for child in n.get('children', []):
        yield from walk(child)


def visible(n):
    b = n.get('bounds') or {}
    return b.get('width', 0) > 0 and b.get('height', 0) > 0 and 'offscreen' not in n.get('states', [])


def one(it, label):
    matches = list(it)
    need(len(matches) == 1, label)
    return matches[0]


def named(tree, role, name):
    return one((n for n in walk(tree) if n.get('role') == role and n.get('name') == name
                and visible(n)), name)


def surface(tree, key):
    return one((n for n in walk(tree) if n.get('native_id') == {'kind': 'automation_id', 'value': key}
                and visible(n)), key)


def checked_ref(tree, n, sid, capability):
    ref = n.get('ref_id') or ''
    need(isinstance(sid, str) and sid and re.fullmatch('@' + re.escape(sid) + r':e[0-9]+', ref)
         and sum(m.get('ref_id') == ref for m in walk(tree)) == 1
         and not n.get('identity_unproven') and visible(n) and 'disabled' not in n.get('states', [])
         and capability in n.get('available_actions', []), 'stale or ineligible reference')
    return ref


def toolbar(tree, sid):
    bar = surface(tree, 'texzi.rich.sticky-toolbar')
    mode = named(bar, 'button', '富文本模式')
    need('selected' in mode.get('states', []), 'not Rich')
    named(bar, 'button', '切换到纯文本')
    bold = named(tree, 'button', '粗体')
    need(bold is named(bar, 'button', '粗体') and bold['bounds']['width'] == bold['bounds']['height'] == 29,
         'wrong toolbar or geometry')
    return checked_ref(tree, bold, sid, 'Click'), 'selected' in bold.get('states', [])


def editor(tree):
    scroll = surface(tree, 'rich-editor-document-scroll')
    body = document87(scroll)
    field = one((n for n in walk(tree) if n['role'] == 'textfield' and 'focused' in n.get('states', [])),
                'editor focus')
    need(visible(field) and not field.get('identity_unproven') and 'SetValue' in field.get('available_actions', [])
         and not {'disabled', 'readonly', 'read_only', 'protected'}.intersection(field['states']), 'blocked field')
    f = field['bounds']
    v = scroll['bounds']
    need(all(v[k] <= f[k] and f[k]+f[size] <= v[k]+v[size] for k,size in [('x','width'),('y','height')]),
         'focus outside document viewport')
    return body['bounds'], f


def menu_item(tree, sid, stage):
    root = named(tree, 'menubutton', '菜单')
    if stage == 'menu':
        need('expanded' not in root.get('states', []), 'menu already open')
        return checked_ref(tree, root, sid, 'Click')
    need('expanded' in root.get('states', []), 'menu not open')
    need(stage in ('file', 'save'), 'unknown menu phase')
    file = named(tree, 'menuitem', '文件')
    if stage == 'file':
        need('expanded' not in file.get('states', []), 'already expanded')
        return checked_ref(tree, file, sid, 'Expand')
    need('expanded' in file.get('states', []), 'file menu not open')
    return checked_ref(tree, named(tree, 'menuitem', '保存'), sid, 'Click')


def qualified(data, app, wid, phase, folder, search):
    """Expected order: before, edited, file, save, saved. No action is sent here."""
    need(phase in ('before', 'edited', 'file', 'save', 'saved'), 'wrong phase')
    tree, sid = data['tree'], data['snapshot_id']
    dirty = phase in ('edited', 'file', 'save')
    title = ('● ' if dirty else '') + A + (' — fixtures' if folder else '') + ' — texzi'
    need(data['complete'] is True and data['app'].casefold() == app.casefold()
         and data['window']['id'] == wid and tree['role'] == 'window' and tree['name'] == title
         and not any(n['role'] in ('dialog', 'alert') and visible(n) for n in walk(tree)), 'scope or title')
    tab = A + ('（未保存）' if dirty else '（已保存）')
    selected_tabs = [n for n in walk(tree) if n.get('role') == 'button' and visible(n)
                     and 'selected' in n.get('states', [])
                     and (n.get('name') or '').endswith(('（未保存）', '（已保存）', '（未落盘）'))]
    need(one(selected_tabs, 'active tab count') is named(tree, 'button', tab), 'inactive tab')
    if phase in ('file', 'save'):
        return {'phase': phase, 'ref': menu_item(tree, sid, phase)}
    named(tree, 'button', '命令面板（Spotlight）')
    ref, selected = toolbar(tree, sid)
    need(selected == (phase != 'before'), 'unexpected bold state')
    col = 17 if phase == 'before' else 19
    status = f'转到行与列，当前第 3 行第 {col} 列，已选中 16 个字符，快捷键 Ctrl+G'
    positions = [n.get('name') for n in walk(tree) if n['role'] == 'button' and visible(n)
                 and (n.get('name') or '').startswith(('转到行/列（当前：','转到行与列，当前第 '))]
    need(positions == [status], 'wrong selection or cursor')
    if search:
        document87(surface(tree,'rich-editor-document-scroll'))
        return {'phase':'search'}
    body, field = editor(tree)
    need(only_focus(tree)['role']=='textfield' and not application_popup(tree), 'focus outside Rich or menu open')
    need(not any(n.get('native_id',{}).get('value')=='rich-editor-document-scroll.secondary' for n in walk(tree) if n.get('native_id')), 'second editor')
    return {'phase': phase, 'ref': ref if phase == 'before' else
            menu_item(tree, sid, 'menu') if phase == 'edited' else None,
            'bold': selected, 'status': status, 'body': body, 'field': field}


def files(arm, samples, saved):
    """Caller supplies exact bytes from same-handle reads and independently verifies NTFS identities."""
    need(type(saved) is bool and set(samples) == {A, NEIGHBOR, *ARMS[arm]}, 'wrong file set')
    need(samples[A] == (GOLD if saved else SEED) and samples[NEIGHBOR] == GUARD, 'active or neighbor changed')
    for name in ARMS[arm]:
        raw = samples[name]
        need((len(raw), sha256(raw).hexdigest()) == BACKGROUND[name], 'inactive changed')
    return {name: (len(raw), sha256(raw).hexdigest()) for name,raw in samples.items()}


def window_ms(origin, first, hz, *, negative=None, causal=None):
    """Bound a transition. A negative is usable only for a known monotone condition."""
    def valid(v):
        return len(v) == 2 and all(type(i) is int for i in v) and 0 <= v[0] <= v[1]
    need(type(hz) is int and hz > 0 and valid(origin) and valid(first) and first[0] >= origin[1], 'clock')
    start = origin[0]
    if causal is not None:
        need(type(causal) is int and origin[1] <= causal <= first[0], 'causal order')
        start = causal
    if negative is not None:
        need(valid(negative) and negative[1] <= first[0], 'observation order')
        start = max(start, negative[0])
    return [round(max(0, start-origin[1])*1000/hz, 4), round((first[1]-origin[0])*1000/hz, 4)]


def document87(scroll, facts=None):
    """Return the document node or fail closed. A diagnostic dict never grants a click."""
    def visible(n):
        b = n.get('bounds') or {}
        return (b.get('width', 0) > 0 and b.get('height', 0) > 0
                and 'offscreen' not in n.get('states', []))

    def single(items, reason):
        found = list(items)
        if len(found) != 1 or found[0].get('identity_unproven'):
            raise ValueError(reason)
        return found[0]

    if (scroll.get('native_id') != {'kind': 'automation_id', 'value': 'rich-editor-document-scroll'}
            or scroll.get('identity_unproven') or not visible(scroll)):
        raise ValueError('document viewport')
    body = single((n for n in scroll.get('children', [])
                   if n.get('role') == 'button' and visible(n)), 'document owner')
    text = body.get('name') or ''
    plain = 'Start87 RECOVERY87ACTIVE'
    rows = '富文第 1 行，源码第 1 行 富文第 2 行，源码第 3 行'
    names = {plain: 'plain', plain + ' ' + rows: 'numbered'}
    form = names.get(text)
    if facts is not None:
        raw = text.encode('utf-8')
        facts.update(form=form, nameBytes=len(raw), nameSHA256=sha256(raw).hexdigest(),
                     viewport=scroll['bounds'], body=body['bounds'])
    if not form:
        raise ValueError('document text or row mapping')
    pending = list(scroll.get('children', []))
    while pending:
        n = pending.pop()
        if n is not body and n.get('role') == 'button' and visible(n) and n.get('name') in names:
            raise ValueError('duplicate document')
        pending.extend(n.get('children', []))
    fold = single((n for n in body.get('children', []) if visible(n) and
                   n.get('native_id') == {'kind': 'automation_id', 'value': 'rich-editor-leading-fold'}),
                  'heading marker')
    if fold.get('role') != 'button' or fold.get('name') != '折叠正文 · Start87':
        raise ValueError('wrong or closed heading')
    for axis, size in [('x', 'width'), ('y', 'height')]:
        pos = fold['bounds'][axis] + fold['bounds'][size] / 2
        if not all(b[axis] <= pos < b[axis] + b[size] for b in (scroll['bounds'], body['bounds'])):
            raise ValueError('heading outside document viewport')
    if facts is not None:
        facts.update(fold=fold['bounds'], openStart87=True)
    return body

def only_focus(tree):
    return one((n for n in walk(tree) if n['role']!='window' and 'focused' in n.get('states',[])),'no unique focus')

def strict_action(tree,node,sid):
    need(one((n for n in walk(tree) if n.get('role')==node['role'] and n.get('name')==node['name']),'duplicate action') is node,'wrong action')
    return checked_ref(tree,node,sid,'Click')

def sidebar(tree):
    btn=named(tree,'button','在文件夹中搜索')
    query=named(tree,'textfield','文件夹搜索文字')
    need(visible(named(tree,'button','关闭文件夹搜索')) and 'selected' in btn.get('states',[]),'folder search not active')
    need(not {'disabled','readonly','read_only','protected'}.intersection(query.get('states',[])) and
         not query.get('identity_unproven'),'disabled folder search')
    need(query['bounds']['x']+query['bounds']['width']<=surface(tree,'rich-editor-document-scroll')['bounds']['x'],'query outside sidebar')
    return query

def saved_check(row,edited):
    need(not row['dirty'] and row['hasBody'] and row['focusedFields']==1,'saved focus missing')
    need(row['menu']==[['菜单','menubutton',[]]] or
         (len(row['menu'])==1 and row['menu'][0][:2]==['菜单','menubutton'] and
          'expanded' not in row['menu'][0][2]),'menu not dismissed')
    need(row['status']==[edited['status']]==['转到行与列，当前第 3 行第 19 列，已选中 16 个字符，快捷键 Ctrl+G'],'wrong saved cursor')
    need(row['document']['openStart87'] and row['document']['body']==edited['body'],'not the original document')

def reading(data,app,wid,phase,folder,edited=None):
    need(phase in ('start','search','before','edited','file','save','saved'),'unknown phase')
    need(folder or phase not in ('start','search'),'unexpected sidebar action')
    tree=data['tree'];sid=data['snapshot_id']
    checkphase='before' if phase in ('start','search') else phase
    got=qualified(data,app,wid,checkphase,folder,phase=='search')
    if phase=='start':
        trigger=named(tree,'button','在文件夹中搜索')
        need('selected' not in trigger.get('states',[]) and not any(v.get('name')=='文件夹搜索文字' and visible(v) for v in walk(tree)),'already open')
        return dict(phase=phase,ref=strict_action(tree,trigger,sid),body=got['body'],field=got['field'])
    if folder and phase in ('search','before','edited','saved'):
        q=sidebar(tree)
        if phase=='search':
            need(only_focus(tree) is q,'folder query not exclusively focused')
            active=named(tree,'button',A+'（已保存）')
            need('selected' in active['states'],'not current tab')
            return dict(phase=phase,ref=strict_action(tree,active,sid),sidebar=q['bounds'])
        need(only_focus(tree) is not q,'focus in folder query')
        got['sidebar']=q['bounds']
    if phase=='saved':
        need(edited and all(got.get(k)==edited.get(k) for k in ('field','body','status','bold','sidebar')),
             'different document, selection, caret or sidebar')
        need(not application_popup(tree),'menu still open')
        need('expanded' not in named(tree,'menubutton','菜单').get('states',[]),'menu still expanded')
        got['caret']=got['field']
    return got

def application_popup(tree):
    # The native title bar owns its passive System item even with all app menus closed.
    ignore=set()
    def aid(value):return {'kind':'automation_id','value':value}
    for bar in tree.get('children',[]):
        if bar.get('role')!='group' or bar.get('native_id')!=aid('TitleBar'):continue
        for sys in bar.get('children',[]):
            if sys.get('role')!='menu' or sys.get('native_id')!=aid('SystemMenuBar') or sys.get('name')!='System':continue
            options=sys.get('children',[])
            if len(options)!=1:continue
            item=options[0]
            if item.get('name')=='System' and item.get('role')=='menuitem' and item.get('states')==['haspopup'] and not item.get('children'):
                ignore.update((id(item),id(sys)))
    return any(visible(n) and id(n) not in ignore and n.get('role') in ('menu','menuitem','menuitemradio','radiomenuitem','dialog') for n in walk(tree))
