"""Edit intent is one *extended grapheme*, not necessarily one code point."""
TOKENS={'accent':'e\u0301','family':'👨‍👩‍👧','flag':'🇨🇳','skin':'👍🏽','variation':'✈️','han':'𠮷'}
LEFT='左'
RIGHT='右\n\n末 __保留__ &amp;\n'

def boundaries():
    for kind,unit in TOKENS.items():
        for mode in ('text','insert','reverse','sink','ime','paste','backspace','delete','coalesced','separate'):
            before = unit if mode in ('backspace','delete') else ('' if mode=='insert' else 'x')
            after = '' if mode in ('backspace','delete') else unit+('Q' if mode in ('coalesced','separate') else '')
            source=LEFT+before+RIGHT
            final=LEFT+after+RIGHT
            start=len(LEFT.encode())
            end=start+len(before.encode())
            steps=[]
            if mode in ('backspace','delete'):
                if mode=='backspace':
                    start=end
                else:
                    end=start
                edit=dict(key=mode)
            elif mode=='ime':
                steps=[dict(composing=True,value='abc',unpublished=True),
                       dict(sink='abc',unpublished=True),dict(sink=unit,unpublished=True)]
                edit=dict(composing=False,value='')
            elif mode=='paste':
                edit=dict(matrixPaste=dict(text=unit))
            elif mode=='sink':
                edit=dict(sink=unit)
            elif mode=='separate':
                steps=[dict(text=unit,ownUndo=True,raw=LEFT+unit+RIGHT,save=True)]
                edit=dict(text='Q')
            else:
                edit=dict(text=after)
            steps.append(dict(**edit,ownUndo=mode!='coalesced',raw=final))
            yield dict(id=f'unit-{kind}-{mode}',source=source,caretByte=start,endByte=end,
                       reverseSelection=mode=='reverse',steps=steps,requiresEdit=True,
                       final=final,untouchedSuffix=RIGHT,bom=True)
    for separate in [False,True]:
        value='替𠮷'
        steps=[dict(text=c) for c in value] if separate else [dict(text=value)]
        yield dict(id='two-visible-'+('separate' if separate else 'coalesced'),
                   source=LEFT+'x'+RIGHT,caretByte=3,endByte=4,steps=steps,bom=True,
                   requiresEdit=True,final=LEFT+value+RIGHT)
