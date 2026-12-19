"""Display labels are independent edits. Never follow a URI or access a resource."""
REFS = ('[label][target] [fold][] [shortcut] [peer][target] [second][fold] [third][shortcut]\n\n'
        '[target]: ./qa-neighbor.md\n[fold]: ./qa-neighbor.md\n[shortcut]: ./qa-neighbor.md\n\nQA-tail\n')
EDGE = '，保留 [other](./qa.md "keep")\n\nQA-tail\n'
URL = 'http://example.invalid/path'
EMAIL = 'qa@example.invalid'

def labels():
    cases=[
        ('full', REFS, 'label', '[label][target]', '[laqbel][target]',2),
        ('folded', REFS, 'fold', '[fold][]', '[foqld][fold]',2),
        ('shortcut', REFS, 'shortcut', '[shortcut]', '[shqortcut][shortcut]',2),
        ('email','<'+EMAIL+'>'+EDGE,EMAIL,'<'+EMAIL+'>','[qqa@example.invalid](<mailto:'+EMAIL+'>)',1),
    ]
    for name,addr in [('http',URL),('upper','HTTP'+URL[4:]),('https','https'+URL[4:])]:
        raw='<'+addr+'>'
        cases.append((name,raw+EDGE,addr,raw,'['+addr[:-2]+'qth]('+raw+')',len(addr)-2))
    cases.append(('bare',URL+EDGE,URL,URL,URL[:-2]+'qth',len(URL)-2))
    for name,source,word,spelling,target,offset in cases:
        start=len(source[:source.index(word)+offset].encode())
        yield dict(id='label-'+name,source=source,bom=True,requiresEdit=True,
                   caretByte=start,steps=[dict(text='q',save=True,ownUndo=True)],
                   final=source.replace(spelling,target,1),untouchedSuffix='\n\nQA-tail\n')



def bindings(root):
    """Change a definition in an isolated copy of a *real saved file* and cold import."""
    import json
    for name,ref in [('full','target'),('folded','fold'),('shortcut','shortcut')]:
        for eol in ('LF','CRLF'):
            log=root/'links'/f'label-{name}-0-{eol}-sequence'/'stderr.log'
            events=[json.loads(line[13:]) for line in log.read_text('utf8').splitlines()
                    if line.startswith('QUIET_PARITY ')]
            saved=[e['state']['disk']for e in events if e['stage']=='save-final']
            assert len(saved)==1 and saved[0].startswith('\ufeff')
            raw=saved[0]
            definition=f'[{ref}]: ./qa-neighbor.md'
            assert raw.count(definition)==1
            updated=raw.replace(definition,f'[{ref}]: ./after.md')
            source=updated.removeprefix('\ufeff').replace('\r\n','\n')
            yield dict(id=f'bind-{name}-{eol}',source=source,originalDisk=updated,
                       finalDisk=updated,caretByte=len(source[:source.index('QA-tail')+2].encode()),
                       steps=[],requiresEdit=False)
