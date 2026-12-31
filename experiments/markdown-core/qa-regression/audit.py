"""Read raw captures independently. 0 passed, 1 defect/drift, 2 incomplete, 3 historical limitations."""
from pathlib import Path
import argparse
import hashlib
import json
import re
import sys
import traceback
from collections import Counter
from itertools import product
HERE = Path(__file__).resolve().parent
sys.path.insert(0,str(HERE))
from links import bindings
from scope import NAMES, SEEDS, GENERATORS, all_groups
from report import render
from boundary import TOKENS, RIGHT

def read(p):
    return json.loads(p.read_bytes())

def sha(data):
    return hashlib.sha256(data).hexdigest()

def need(ok, *why):
    if not ok:
        raise ValueError(str(why))

def line_json(p):
    return [json.loads(s) for s in p.read_text('utf8').splitlines()]

def expected(corpus):
    seq=isinstance(corpus,list)
    cases=corpus if seq else corpus['syntax']
    ids=[x['id'] for x in cases]
    need(len(ids)==len(set(ids))>0,'repeated case ID',ids)
    for x in cases:
        branches=['sequence'] if seq else [a for a in corpus['branches'] if a!='pointer-edit']
        endings=(['mixed'] if 'originalDisk'in x else ['LF','CRLF']) if seq else corpus['variants']
        for level,eol,action in product(x.get('expandCounts',[0]),endings,branches):
            if action=='select-replace' and '⟦' not in x['seed']:
                continue
            yield x,level,eol,action

# #307: retain the historical replacement receipts in reference.json. These
# four expectations differ only in the save-final and redo-1 disk hashes and
# sizes (alpha | betaQ or alphaQ | beta). Last-cell Tab remains pinned there.
CELL_END = {'SCOPE-CELL-TAB': ('beta',35), 'SCOPE-CELL-BACKTAB': ('alpha',27)}
APPEND_PROOF = {
    'SCOPE-CELL-TAB-0-LF-sequence': 'ac673a890d427a3863616ecf456abe0ce683c347b3aeff2c133e720519e63bc5',
    'SCOPE-CELL-TAB-0-CRLF-sequence': '5770f7c485150c9480d445f3757f7460451687393635d0ea378542394427a633',
    'SCOPE-CELL-BACKTAB-0-LF-sequence': '5c69ab3314a21ee02b93a8d6ac3ea03be03d7ca8769a9fec5b6a8cacd532d624',
    'SCOPE-CELL-BACKTAB-0-CRLF-sequence': 'fb5589a2325e53430a4a15aacbe39d08db2ff2a110c00296e886e00d2e97ae4f',
}

def new_oracle(case, action):
    """Previously refused inputs. Keep link destination, code prefix and quote/task bytes exact."""
    if case=='MD08-auto':
        label={'type':'paqth','uppercase':'paQth','ime':'pa中文th','select-replace':'paq',
               'move-edit':'pqath','backspace':'pth','delete':'pah'}.get(action)
        if label:
            return f'[https://example.invalid/{label}](<https://example.invalid/path>)，https://example.invalid/other。\n\nQA-tail\n'
    if case=='MD09-indent' and action=='enter':
        return '    be\n    ta\n\tother\n\nQA-tail\n'
    if case=='X02-QUOTE-LIST' and action=='select-replace':
        return '> 1. QA beq\n> keep\n\nQA-tail\n'
    if case=='X02-QUOTE-LIST' and action in ('enter','shift-enter'):
        separator='\n> 2. ' if action=='enter' else '\\\n>    '
        return '> 1. QA be'+separator+'ta\n>    - [ ] next\n> keep\n\nQA-tail\n'

def capture(p,r,x,g):
    k=r['receipt']
    folder=p/k
    need(folder.resolve().is_relative_to(p.resolve()),k)
    test='quiet_input_tests::syntax_matrix::'+('sequence' if r['action']=='sequence' else 'replay')
    stdout=(folder/'stdout.log').read_text('utf8')
    err=(folder/'stderr.log').read_text('utf8')
    need(r['exit'] in [0,101],k,'crash/timeout')
    label='FAILED' if r['exit'] else 'ok'
    need(stdout.count('running 1 test\n')==1 and stdout.count('test '+test+' ... '+label+'\n')==1
         and ('0 passed; 1 failed;' if r['exit'] else '1 passed; 0 failed;') in stdout,k,'libtest')
    events=[json.loads(s[13:]) for s in err.splitlines() if s.startswith('QUIET_PARITY ')]
    states={event['stage']:event['state']for event in events}
    need(len(events)==len(states)==r['stages'],k,'stage count')
    ident=x['id']+('' if r['action']=='sequence' else '-'+r['action'])
    if g!='cases':
        need(all(e['id']==ident and e['eol']==r['eol'] for e in events),k,'id/eol')
    checks={}
    for stage,s in states.items():
        if 'disk' in s:
            raw=s['disk'].encode()
            checks[stage]=dict(bytes=len(raw),sha256=sha(raw))
    need(checks==r['checkpoints'],k,'disk')
    out=r['outcome']
    if g=='seams' and r['exit']==101 and 'save-final' not in states:
        need(list(states)==['open','step-1'] and '/step-1/' in err and 'expected one independent undo record' in err,k,'first key')
        return dict(group=g,case=x['id'],action=x['steps'][0]['key'],level=r['level'],eol=r['eol'],
                    exit=101,receipt=k,outcome='first-key-refused',errors=['publication refused'],
                    before=states['open']['raw'],after=states['step-1']['raw'],checks=0,stages=2,
                    changed=states['open']['raw']!=states['step-1']['raw'],status=[states['step-1']['status']])
    if r['exit']==101 and 'save-final' not in states and 'expected one independent undo record' in err:
        # Since 0.8.0 every blank begins an undo step (#149, #330). A locked case that types one
        # and asks for a single step ends there. Its text is kept, and the report lists it.
        typed=x['steps'][len(states)-2].get('text','') if r['action']=='sequence' else ''
        need(list(states)==['open']+[f'step-{i}' for i in range(1,len(states))] and ' ' in typed.strip(),k,'undo step')
        last=states[f'step-{len(states)-1}']
        return dict(group=g,case=x['id'],action=r['action'],level=r['level'],eol=r['eol'],
                    exit=101,receipt=k,outcome='undo-split',errors=['one undo step for each word'],
                    before=states['open']['raw'],after=last['raw'],checks=0,stages=len(states),
                    changed=states['open']['raw']!=last['raw'],status=[last['status']])
    if out=='source-position-unmapped':
        need(not events and ('exact source caret' in err or 'exact selection end' in err),k,'unmapped')
    elif g=='cases':
        need(set(checks)=={'open','save-edit','save-first-undo','save-restored'} and
             checks['open']==checks['save-restored'],k,'legacy history')
    else:
        need('open' in states and 'save-final' in checks,k,'missing stage')
    orig=None
    start=states.get('open',{})
    finish=states.get('save-final',states.get('save-edit',{}))
    notes=[s['status'] for s in states.values() if s.get('status')]
    failures=[]
    def verify(ok,reason):
        if not ok:
            failures.append(reason)
    if g!='cases' and events:
        n=len(x['steps']) if r['action']=='sequence' else {'move-edit':2,'ime':4}.get(r['action'],1)
        depth=finish['undos']
        stages=['open']
        for i in range(n):
            name=f'step-{i+1}'
            stages.append(name)
            if r['action']=='sequence' and x['steps'][i].get('save'):
                stages.append(name+'-save')
        stages+=['save-final']+[f'undo-{j}'for j in reversed(range(depth))]+[f'redo-{j+1}'for j in range(depth)]
        need(list(states)==stages,k,'order',list(states),stages)
        raw=start['raw']
        def encode(content):
            return ('\ufeff' if x.get('bom') else '')+content.replace('\n','\r\n' if r['eol']=='CRLF' else '\n')
        orig=x.get('originalDisk',encode(raw))
        if g=='hierarchy-table' and x['id'] in CELL_END:
            label,pos=CELL_END[x['id']]
            moved=states['step-1']
            verify(moved['selection']==[pos,pos] and moved['textContent']==label
                   and moved['raw']==raw and moved['model']==start['model']
                   and moved['revision']==start['revision'] and not moved['dirty']
                   and not moved['undos'],'Tab must move only to the cell end')
            verify(depth==1 and not notes and finish['disk']==encode(x['source'].replace(label,label+'Q'))
                   and finish['selection']==[pos+1,pos+1],'typing must append to the target cell')
            if depth==1:
                verify(states['undo-0']['selection']==[pos,pos]
                       and states['redo-1']['selection']==finish['selection'],'cell caret history')
        if depth:
            restored=states['undo-0']
            verify(restored['disk']==orig and restored['model']==start['model'],'undo')
            verify(states[f'redo-{depth}']['disk']==finish['disk'],'redo')
            for count in range(1,depth+1):
                before=finish if count==depth else states[f'undo-{count}']
                after=states[f'redo-{count}']
                verify(before['disk']==after['disk'] and before['model']==after['model'],'intermediate')
        for stage in checks:
            s=states[stage]
            verify(s['dirty'] is False, 'dirty')
            verify(s['disk'].removeprefix('\ufeff').replace('\r\n','\n').replace('\r','\n')==s['raw'],'disk/store')
            verify(s['model']==s['reopened'] or (x.get('expectTypedNote') and
                   x['expectTypedNote'] in s['raw'] and not r['exit']),'model/reopened')
        if out in ('owner-refused-unchanged','protected-unchanged','no-edit-observed') or x.get('requiresEdit') is False:
            verify(finish['disk']==orig and not depth and start['revision']==finish['revision'],'unchanged')
            if out in ('owner-refused-unchanged','protected-unchanged'):
                verify(bool(notes),'missing refusal')
        if g=='bindings':
            verify(finish['disk']==x['originalDisk'] and not depth,'unrequested edit')
            i=['full','folded','shortcut'].index(x['id'].split('-')[1])
            targets=['./qa-neighbor.md']*6
            targets[i]=targets[i+3]='./after.md'
            texts=['label','fold','shortcut','peer','second','third']
            texts[i]=['laqbel','foqld','shqortcut'][i]
            for m in [start['model'],finish['model'],finish['reopened']]:
                links=[(leaf.get('text'),mark['attrs']['href'])
                       for leaf in m['content'][0]['content'] for mark in leaf.get('marks',[])
                       if mark['type']=='link']
                verify(links==list(zip(texts,targets)),'binding lost on definition change')
        if g=='links':
            verify(start['raw']==x['source'],'source spelling')
            verify(finish['disk']==encode(x['final']) and depth==1,'edited link bytes and history')
            def inline(state):
                return [(leaf.get('text'),[mark['attrs']['href'] for mark in leaf.get('marks',[])
                                            if mark['type']=='link'])
                        for leaf in state['model']['content'][0]['content']]
            before,after=inline(start),inline(finish)
            verify(before and after and [href for _,href in before]==[href for _,href in after],
                   'link targets changed')
            key=x['id'].removeprefix('label-')
            if key in ('full','folded','shortcut'):
                names=['label','fold','shortcut','peer','second','third']
                def links(content):
                    return [(t,l) for t,l in content if l]
                original=[(t,['./qa-neighbor.md']) for t in names]
                verify(links(before)==original,'reference fixture')
                i=['full','folded','shortcut'].index(key)
                names[i]=['laqbel','foqld','shqortcut'][i]
                verify(links(after)==[(t,['./qa-neighbor.md']) for t in names],'visible reference labels')
            else:
                targets={'email':'mailto:qa@example.invalid','http':'http://example.invalid/path',
                         'https':'https://example.invalid/path','upper':'HTTP://example.invalid/path'}
                if key=='bare':
                    verify(before[0][1]==after[0][1]==[] and
                           after[0][0].startswith('http://example.invalid/paqth'),'bare text')
                else:
                    label=targets[key].removeprefix('mailto:')
                    i=1 if key=='email' else len(label)-2
                    verify(before[0]==(label,[targets[key]]) and
                           after[0]==(label[:i]+'q'+label[i:],[targets[key]]),'visible link and destination')
            if depth:
                verify(states['undo-0']['selection']==start['selection'],'restore anchor')
            verify(states['step-1-save']['disk']==finish['disk'],'second save')
        if g=='commands':
            verify(finish['disk']==encode(x['final']),'command bytes')
            if x['id']=='MD09-unclosed-ctrl':
                verify('不能保真' in states['step-3']['status'] and
                       states['step-3']['raw']==states['step-2']['raw'],'unclosed exit guard')
        if g=='seams':
            verify(depth==1 and raw==x['source'].replace('|','') and finish['disk']==encode(x['final']),'seam')
        if g=='priority' and x['id'].startswith('P0-DOC-BOUNDARY'):
            verify(not depth and raw==finish['raw'] and start['revision']==finish['revision'],'navigation changed content')
            verify(states['step-1']['selection']==x['steps'][0]['selection'],'selection endpoint')
        if g in ('cross','units'):
            verify(start['raw']==x['source'],'wrong initial')
            a,b=start['selection']
            verify((a!=b)==(x['endByte']!=x['caretByte']) and (a>b)==x.get('reverseSelection',False),'direction')
            verify(finish['disk']==(x['finalDisk'] if 'originalDisk' in x else encode(x['final'])),'literal bytes')
            if x['requiresEdit']:
                verify(depth>0 and states['undo-0']['selection']==start['selection'],'selection restoration')
            if g=='units':
                token=TOKENS.get(x['id'].split('-')[1],'替')
                prefix='左'+token
                mode=x['id'].split('-')[-1]
                if mode in ('coalesced','separate'):
                    expected_middle=prefix+RIGHT
                    verify(depth==2,'two visible characters')
                    for stage in ('undo-1','redo-1'):
                        verify(stage in states and states[stage]['disk']==encode(expected_middle),'first grapheme boundary')
                else:
                    verify(depth==1,'one grapheme split')
            if g=='cross' and x['requiresEdit']:
                # Each step is one grapheme (or a complete paste/IME commit).
                expected_raw=[start['raw']]+[step['raw']for step in x['steps'] if 'raw' in step]
                verify(depth==len(expected_raw)-1,'grapheme split')
                for j,goal in enumerate(expected_raw):
                    expected_disk=('\ufeff'+goal.replace('\n','\r\n',2)
                                   if r['eol']=='mixed' else encode(goal))
                    for label in (f'undo-{j}' if j<depth else 'save-final',
                                  f'redo-{j}' if j else 'open'):
                        if label=='open':
                            verify(orig==expected_disk,'initial bytes')
                        else:
                            verify(label in states and states[label]['disk']==expected_disk,'partial grapheme')
            for j,step in enumerate(x['steps'],1):
                s=states[f'step-{j}']
                if step.get('unpublished'):
                    verify(s['raw']==raw and s['revision']==start['revision'],'preedit')
                if 'raw' in step:
                    verify(s['raw']==step['raw'],'splice')
                if step.get('save'):
                    actual=states[f'step-{j}-save']['disk']
                    goal=encode(step['raw']) if r['eol']!='mixed' else '\ufeff'+step['raw'].replace('\n','\r\n',2)
                    verify(actual==goal,'save-step')
    if g=='syntax-actions' and new_oracle(x['id'],r['action']) is not None:
        goal=new_oracle(x['id'],r['action'])
        if out=='mismatch' and x['id']=='MD08-auto':
            # Generic replay expects a byte splice in the URI. Rich editing must
            # change only the visible label and preserve the complete destination.
            label=goal[1:goal.index('](')]
            literal='<'+label+'>，https://example.invalid/other。\n\nQA-tail\n'
            assertion=ident+'/'+r['eol']+': final disk expected '+json.dumps(
                literal,ensure_ascii=False)
            reasons=[line for line in err.splitlines() if line.startswith(ident+'/')]
            verify(reasons==[assertion] and r['exit']==101 and not notes,'unrelated autolink error')
        if out in ('edit-history-reopen','exact','mismatch'):
            before_edit=states['step-1'] if r['action']=='move-edit' else start
            verify(finish['disk']==encode(goal) and depth==1 and
                   states['undo-0']['selection']==before_edit['selection'],'edited surface')
            if r['action']=='move-edit':
                verify(start['selection']==[27,27] and before_edit['selection']==[26,26],'left before edit')
            if x['id']=='MD08-auto':
                leaf=finish['model']['content'][0]['content'][0]
                verify(leaf['marks'][0]['attrs']['href']=='https://example.invalid/path' and
                       leaf['text']==goal[1:goal.index('](')],'link label or destination')
    return dict(group=g,case=x['id'],action=r['action'],level=r['level'],eol=r['eol'],exit=r['exit'],
                receipt=k,outcome=out,errors=sorted(set(failures)),status=notes[:1],
                diskBefore=start.get('disk',orig),
                diskAfter=finish.get('disk'),
                before=start.get('raw',start.get('disk')),after=finish.get('raw',finish.get('disk')),
                changed=(finish.get('raw')!=start.get('raw') if 'raw'in start else
                         finish.get('disk')!=start.get('disk') if start else None),
                checks=len(checks),history=finish.get('undos'),stages=len(events),
                first=next((z for z in err.splitlines() if z.startswith(ident+'/')),'')[:450])

def audit(roots,out,groups):
    catalog=read(HERE/'catalog.json')
    for group,key,n in [('priority','id',29),('syntaxBranches','branch',20),('syntax','id',61)]:
        need(len(catalog[group])==len({x[key] for x in catalog[group]})==n,group,'inventory')
    need(sum(len(x.get('expandCounts',[0])) for x in catalog['syntax'])==68,'expansion')
    hist=read(HERE/'seeds/syntax-actions.json')
    for x in hist['syntax']:
        if x['id'] in ('MD10-atom','MD10-atom-cross'):
            need(x.pop('protectPairedTagOnDelete') is True,'missing tag guard')
    need(hist['syntax']==catalog['syntax'] and hist['priority']==catalog['priority'][:27] and
         hist['syntaxBranches']==catalog['syntaxBranches'] and hist['branches']==catalog['branches'],
         'historical coverage drift')
    data=read(HERE/'baseline.json')
    ref=read(HERE/'reference.json')
    need(set(data)==set(ref) and len(data)==16 and len(set(groups))==len(groups)>0,'scope')
    seen=set()
    hashes=set()
    records=[]
    unique_names=set()
    out.mkdir(parents=True,exist_ok=False)
    for root in roots:
        meta=read(root/'finished.json')
        need(meta.pop('complete') and meta==read(root/'before.json'),'completion')
        hashes.add(meta['sha'])
        need(sha((root/'run-matrix.py').read_bytes())==meta['runner'],'capture tool')
        progress=line_json(root/'progress.ndjson')
        need([item['group'] for item in progress]==[g for g in meta['groups'] if g not in NAMES],'progress')
        for g in meta['groups']:
            need(g not in seen and g in groups,'group',g)
            seen.add(g)
            p=root/g
            if g in NAMES:
                names=read(p/'exact.json')
                need(names==(HERE/('names.txt' if g=='named' else g+'.txt')).read_text('utf8').splitlines() and len(names)==len(set(names))==NAMES[g],'component list')
                listed=(root/'list.log').read_text('utf8').splitlines()
                need(all(listed.count(key+': test')==1 for key in names),g,'not listed')
                need(unique_names.isdisjoint(names),g,'overlapping names')
                unique_names.update(names)
                for i in range(0,len(names),48):
                    batch=p/str(i)
                    receipt=read(batch/'result.json')
                    text=(batch/'stdout.log').read_text('utf8')
                    blocks=re.split(r'^test (\S+) \.\.\. ',text.partition('test result: ')[0].partition('\nfailures:')[0],flags=re.M)
                    values=[]
                    for name, block in zip(blocks[1::2],blocks[2::2],strict=True):
                        label=block.strip().splitlines()[-1]
                        need(label in ('ok','FAILED'),name,label)
                        values.append((name,label))
                    heading=f'running {len(values)} test'+('s' if len(values)!=1 else '')
                    need(text.count('test result: ')==1 and text.splitlines().count(heading)==1,'summary',i)
                    need(receipt['names']==names[i:i+48] and [x for x,_ in values]==receipt['names'],'named',i)
                    need(receipt['exit']==(101 if 'FAILED' in dict(values).values() else 0),'exit',i)
                    ok=sum(label=='ok' for _,label in values)
                    need(f'{ok} passed; {len(values)-ok} failed; 0 ignored;' in text,g,'test count')
                    for key,result in values:
                        stages=0
                        if result=='ok' and g=='tables':
                            label='enter 3x3' if 'default' in key else 'right 2x4'
                            lines=(batch/'stderr.log').read_text('utf8').splitlines()
                            states=[s.split(' disk=',1) for s in lines if s.startswith('QA_TABLE '+label+' ')]
                            need([s[0] for s in states]==[f'QA_TABLE {label} stage={j}' for j in range(5)],key,'stages')
                            disks=[json.loads(s[1]) for s in states]
                            trigger='/table' if 'default' in key else '/biaoge'
                            need(disks[0]==disks[4] and disks[1]==disks[3]=='\n\nQA-tail\n' and
                                 disks[2]==trigger+disks[1] and disks[0].endswith(disks[1]) and
                                 '|' in disks[0] and trigger not in disks[0],key,'two undo levels')
                            stages=len(states)
                        records.append(dict(group=g,case=key,action='component',outcome=result,
                                            errors=[] if result=='ok'else [result],checks=stages,stages=stages,
                                            path=str(batch/'stdout.log')))
                continue
            sm=read(p/'summary.json')
            raw=(p/'cases.json').read_bytes()
            name='replay' if g=='syntax-actions' else 'sequence'
            need(sm['test']=='quiet_input_tests::syntax_matrix::'+name and
                 sm['excludedActions']==(['pointer-edit'] if g=='syntax-actions' else []),g,'running wrong target')
            need(sm['binarySha256']==meta['sha'] and sha(raw)==sm['casesSha256'],g,'binary/seed')
            if g=='bindings':
                need('links' in seen and json.loads(raw)==list(bindings(root)),'derived source')
            elif g in GENERATORS:
                need(json.loads(raw)==list(GENERATORS[g]()),'generated input')
            elif g in SEEDS:
                need(sha(raw)==sha((HERE/'seeds'/(g+'.json')).read_bytes()),'eof-probe')
            else:
                need(sha(raw)==data[g]['sha']==sha((HERE/'seeds'/(g+'.json')).read_bytes()),g,'seed')
            rows=line_json(p/'rows.ndjson')
            subset=next(slot for slot in progress if slot['group']==g)
            need(Counter(r['outcome']for r in rows)==sm['outcomes']==subset['counts'],g,'summary')
            need(subset['exit']==int(bool(set(sm['outcomes'])-{'exact','edit-history-reopen','protected-unchanged'})),g,'collector exit')
            ids=set()
            for r,(x,level,eol,action) in zip(rows,expected(json.loads(raw)),strict=True):
                name=f"{x['id']}-{level}-{eol}-{action}"
                need(name==r['receipt'] and name not in ids and
                     [r[a] for a in ('case','level','eol','action')]==[x['id'],level,eol,action],g,name)
                ids.add(name)
                item=capture(p,r,x,g)
                item['path']=str(p/name/'stderr.log')
                if action=='sequence':
                    item['keys']=x.get('key') or ' → '.join(str(step.get('key') or next(iter(step),'?')) for step in x.get('steps',[]) if isinstance(step,dict))
                if g in data:
                    old,proof=ref[g][name]
                    if g=='hierarchy-table' and x['id'] in CELL_END:
                        proof=APPEND_PROOF[name]
                    item['baseline']=old
                    fixed=(g=='syntax-actions' and new_oracle(x['id'],action) is not None)
                    if fixed and 'routes' in groups:
                        if (old!='owner-refused-unchanged' or not item['changed']
                            or (r['exit'] and not (x['id']=='MD08-auto' and r['outcome']=='mismatch'))):
                            item['errors'].append('expected supported edit')
                        else:
                            item['transition']='formerly refused'
                    elif sha(json.dumps(r,sort_keys=True).encode())!=proof:
                        if fixed and item['changed'] and (not r['exit'] or (x['id']=='MD08-auto' and r['outcome']=='mismatch')):
                            item['transition']='formerly refused'
                        else:
                            item['errors'].append('baseline drift')
                elif g=='eof-probe' and r['outcome']=='source-position-unmapped':
                    item['errors'].append('unmapped code body at EOF')
                elif r['exit']!=0:
                    item['errors'].append('unexpected exit')
                elif g=='bindings':
                    item['outcome']='definition-readback'
                elif g=='priority' and x['requiresEdit'] is False:
                    item['outcome']='selection-only'
                elif x['requiresEdit'] is False:
                    item['outcome']='protected-unchanged'
                records.append(item)
            need(len(ids)==data[g]['rows']==len(ref[g]) if g in data else len(ids)==SEEDS[g],g,'expected rows')
    need(set(groups)==seen and len(hashes)==1,'missing groups or mixed executables')
    drift=[r for r in records if r['errors']]
    gaps=[r for r in records if r.get('exit') and not r['errors']]
    status=1 if drift else 3 if gaps else 0
    counts={}
    for g in groups:
        subset=[r for r in records if r['group']==g]
        counts[g]=dict(rows=len(subset),stages=sum(r['stages'] for r in subset),
                       checks=sum(r['checks'] for r in subset),
                       outcomes=Counter(r['outcome'] for r in subset),
                       errors=sum(bool(r['errors']) for r in subset))
    summary=dict(code=status,sha=hashes.pop(),groups=sorted(seen),rows=len(records),
                 not_mapped=sum(r['outcome']=='source-position-unmapped' for r in records),
                 unchanged_refusals=sum(r['outcome']=='owner-refused-unchanged' for r in records),
                 legacy_observations=sum(not r.get('transition') for r in gaps),
                 original_mismatches=sum(r.get('baseline')=='mismatch' and r['group'] in ('qa-literal','syntax-actions') for r in records),
                 recovered=sum(bool(x.get('transition')) and not x['errors'] for x in records),
                 checks=sum(x['checks']for x in records),stages=sum(x['stages'] for x in records),
                 outcomes=Counter(x['outcome']for x in records),issues=len(drift),historical=len(gaps),accepted_literal_differences=sum(bool(r.get('transition')) for r in gaps))
    for name,obj in [('counts',counts),('records',records),('issues',drift),('summary',summary)]:
        (out/(name+'.json')).write_text(json.dumps(obj,ensure_ascii=False,indent=1),'utf8')
    render(out,records,summary)
    print(summary)
    return status

if __name__=='__main__':
    ap=argparse.ArgumentParser()
    ap.add_argument('roots',type=Path,nargs='+')
    ap.add_argument('--out',type=Path,required=True)
    ap.add_argument('--expect',nargs='+')
    a=ap.parse_args()
    try:
        need(__debug__,'do not use -O')
        sys.exit(audit(a.roots,a.out,a.expect or all_groups(read(HERE/'baseline.json'))))
    except Exception:
        traceback.print_exc()
        sys.exit(2)
