"""Independent byte oracles: splice a known interior, never round-trip through the product."""
from random import Random

SEED = 149160854
CONTEXTS = {
    'MD01-paragraph': '左◇右',
    'MD01-hard': '前  \n左◇右\n续',
    'MD02-closed': '### 左◇右 ###',
    'MD02-setext': '左◇右 \n===',
    'MD03-strong': '邻 __左◇右__ *后*',
    'MD03-nested': '邻 **strong _左◇右_ end**',
    'MD03-del': '~~左◇右~~',
    'MD04-span': '用 ``a`左◇右`` 末',
    'MD05-ordered': '09) 左◇右\n10) 原样',
    'MD05-nested': '- P\n  + 左◇右\n  + N',
    'MD06-task': '+ [X] 左◇右\n+ [ ] 后',
    'MD07-container': '> - 左◇右\n> - 后',
    'MD07-quote': '> > 左◇右',
    'MD08-link': '[左◇右](./a.md "同名")',
    'MD08-ref': '[左◇右][R]\n\n[R]: ./a.md "title"',
    'MD09-code': '~~~Rust   info\n左◇右\n~~~',
    'MD09-open': '```Rust\n左◇右',
    'MD09-indent': '    左◇右',
    'MD10-cell': '| X | Y |\n| :--- | ---: |\n| 左◇右 | 原 |',
    'MD13-tags': '<mark>左◇右</mark>',
    'MD16-note': '左◇右[^r]\n\n[^r]: 尾',
    'X04-entity': r'\* &amp; 左◇右 &#x1F600;',
    'Q01-folded': '> [!note]- Original\n> 左◇右',
    'Q02-label': '[[doc|左◇右]]',
    'Q06-id': '左◇右 ^original',
    'mixed-neighbors': '![图](./a.png)\n\n左◇右\n\n$$x$$\n\n---',
}
# Two neighboring paragraphs contain the original spelling and must never change.
TAIL = '\n\n尾 __Keep__ &amp; 字  \n原样\n'
PREFIX = '## 同名 ###\n\n'
TARGET = 'a\u0301👩‍💻汉'
CANDIDATES = ('甲', 'e\u0301', '👨‍👩‍👧', '💡', '안', '𠮷', 'फ', 'β')

def samples():
    rng = Random(SEED)
    for name, pattern in CONTEXTS.items():
        tail = '' if name == 'MD09-open' else TAIL
        left, right = (PREFIX + pattern + tail).split('◇')
        for mode in ('forward', 'backward', 'compose', 'paste', 'burst'):
            start = left + TARGET + right
            case = dict(id=f'{name}-{mode}', source=start,
                        caretByte=len(left.encode()), endByte=len((left+TARGET).encode()),
                        reverseSelection=mode in ('backward','compose','burst'),
                        requiresEdit=True, bom=True, untouchedSuffix=tail)
            steps = []
            tokens = ['替' if mode == 'forward' else '𠮷']
            if mode == 'compose':
                tokens = ['中文']
                steps = [dict(composing=True, value='zhongwen', unpublished=True),
                         dict(sink='zhongwen', unpublished=True),
                         dict(sink='中文', unpublished=True)]
            elif mode == 'burst':
                tokens = rng.sample(CANDIDATES, 4)
            for i, token in enumerate(tokens):
                if mode == 'compose':
                    edit = dict(composing=False, value='')
                elif mode == 'paste':
                    edit = dict(matrixPaste={'text':token})
                else:
                    edit = dict(text=token)
                final = left + ''.join(tokens[:i+1]) + right
                if name == 'MD13-tags':
                    final = start
                    steps.append(dict(**edit, raw=start, statusContains='原样块', preserveEditorState=True))
                    case['requiresEdit'] = False
                else:
                    # Preserve the original runner input for cross-version comparison.
                    # The independent reader checks *all* undo spans against byte oracles,
                    # including every multi-scalar grapheme and the following visible unit.
                    steps.append(dict(**edit, raw=final, save=True, ownUndo=len(token) == 1 or mode == 'compose'))
            case['steps'] = steps
            if mode == 'burst':
                def disk(raw):
                    return '\ufeff' + raw.replace('\n', '\r\n', 2)
                case['originalDisk'] = disk(start)
                case['finalDisk'] = disk(final)
            else:
                case['final'] = final
            yield case

if __name__ == '__main__':
    import json
    print(json.dumps(list(samples()),ensure_ascii=False,indent=2))
