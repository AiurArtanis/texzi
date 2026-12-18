"""Original priority seeds, real mounted commands or explicitly labeled event equivalents."""
import json
from pathlib import Path

def priority():
    catalog = json.loads(Path(__file__).with_name('catalog.json').read_bytes())
    seeds={x['id'][3:]:x['seed'] for x in catalog['priority']}
    def fixture(name,steps,*,variant='',selection=False,reverse=False,**kwargs):
        raw=seeds[name]
        left,right=raw.split('¦')
        start=len(left.encode())
        end=start+(len(right[1:right.index('⟧')].encode()) if selection else 0)
        source=left+right.replace('⟦','').replace('⟧','')
        return dict(id='P0-'+name+variant,source=source,caretByte=start,endByte=end,
                    reverseSelection=reverse,steps=steps,requiresEdit=True,**kwargs)

    for key,dest in [('home',1),('end',36)]:
        for mode,anchor in [('caret',18),('forward',18),('reverse',22)]:
            case=fixture('DOC-BOUNDARY-SELECTION',
                         [dict(key='ctrl+shift+'+key,selection=[anchor,dest],unpublished=True)],
                         variant='-'+mode+'-'+key,selection=mode!='caret',reverse=mode=='reverse')
            case.update(requiresEdit=False,final=case['source'])
            yield case
    for enabled in [False,True]:
        case=fixture('INPUT-CJK-SPACING',[dict(text=t)for t in ('i','Phone','拍了3张')],
                     variant='-'+str(int(enabled)),autoCjkSpacing=enabled)
        case['final']=case['source'].replace('用','用 iPhone 拍了 3 张' if enabled else '用iPhone拍了3张',1)
        yield case
    yield fixture('CROSS-LINK-BACKSPACE',[dict(key='backspace',ownUndo=True)],
                  selection=True,reverse=True,final='**a**d')
    yield fixture('EMPTY-PARAGRAPH-CONTROL',[dict(key='enter',path='doc/paragraph',
                  textContent='',ownUndo=True)],final='QA-start\n\n\n\nQA-tail\n')
    yield fixture('FENCE-MULTILINE-BACKSPACE',[
        dict(key='enter',path='doc/codeBlock',textContent='\n',ownUndo=True),
        dict(key='backspace',path='doc/codeBlock',textContent='',ownUndo=True),
        dict(key='backspace',path='doc/paragraph',textContent='',ownUndo=True),
        dict(text='q',path='doc/paragraph',textContent='q')],final='q\n\nQA-tail\n')
    yield fixture('LITERAL-URL-SPACE',[dict(text=' ')],final='A &amp;amp; https://example.com  next')
    yield fixture('OL-ADJACENT-SPACE',[dict(text=' ',path='doc/orderedList/listItem/paragraph')],
                  final='1. old\n\n2. next')
    yield fixture('SLASH-NO-MATCH',[dict(text='/'),dict(text='unrelatedword'),dict(slash=dict(count=0)),
                  dict(key='enter',path='doc/paragraph',textContent='tail',offset=0,ownUndo=True),
                  dict(slash=dict(closed=True)),dict(text='Q',textContent='Qtail')],
                  final='A /unrelatedword\n\nQtail\n\nEND')
    yield fixture('SLASH-TABLE-DEFAULT',[dict(text='/'),dict(text='table'),dict(key='enter'),
                  dict(slash=dict(kind='table',request=False,query='table'),path='doc/table/tableRow/tableCell/paragraph')],
                  untouchedSuffix='QA-tail\n')
    yield fixture('SLASH-TABLE-SIZE',[dict(text='/'),dict(text='biaoge'),dict(key='right'),
                  dict(slash=dict(kind='table',request=True),path='doc/table/tableRow/tableCell/paragraph')],
                  untouchedSuffix='QA-tail\n')
    yield fixture('FOOTNOTE-LITERAL',[dict(text=t) for t in '[^qa]'],
                  final='QA [^qa]tail\n\n[^qa]: beta definition\n')
    yield fixture('CALLOUT-LITERAL',[dict(text=c) for c in '> [!tip]+ QA title'],
                  untouchedSuffix='QA-tail\n')
