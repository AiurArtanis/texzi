"""Supplemental catalog replay. No GUI or Cargo. Arguments mirror run.py."""
import argparse
from collections import defaultdict
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from run import check, digest, dump

NAMES = {
    'MD07-rule': 'rule', 'MD11-image': 'relative_image', 'MD12-image': 'remote_image',
    'MD14-inline': 'inline_math', 'MD14-block': 'block_math',
    'MD14-display-single': 'display_math', 'MD14-formula-neighbor': 'adjacent_math',
    'MD16-meta': 'metadata',
}
PREFIX = 'syntax_matrix_tests::qa_objects::'
PHASES = ['save', 'undo', 'redo']
IMAGES = {'MD11-image': ('./qa-pixel.png', 'QA title'),
          'MD12-image': ('https://example.invalid/qa.png', None)}
MATH = {'MD14-inline': ('x+y', 'x+z'), 'MD14-block': ('QA + xy', 'QA + xz'),
        'MD14-display-single': ('x', 'z'), 'MD14-formula-neighbor': ('x', 'z')}


def specs():
    data = json.loads((HERE / 'catalog.json').read_bytes())
    assert data['variants'] == ['LF', 'CRLF']
    result = {}
    for row in data['syntax']:
        key = row['id']
        if key not in NAMES:
            continue
        left, old, right = re.fullmatch(r'([^¦⟦⟧]*)¦⟦([^¦⟦⟧]+)⟧([^¦⟦⟧]*)', row['seed']).groups()
        a, b = len(left.encode()), len((left + old).encode())
        routes = ['forward', 'reverse']
        if key in IMAGES:
            routes.append('image')
        if key in MATH:
            routes.append('equation')
        for eol in ['\n', '\r\n']:
            original = (left + old + right).replace('\n', eol)
            literal = (left + 'z' + right).replace('\n', eol)
            assert original != literal
            for route in routes:
                token = key, route, eol
                assert token not in result, token
                result[token] = dict(source=original, literal=literal, span=[a, b])
    assert len(result) == 44 and {k for k, _, _ in result} == set(NAMES)
    return result


def verify_model(key, model, undo):
    assert model['type'] == 'doc'
    content = model['content']
    assert content[-1]['content'] == [{'type': 'text', 'text': 'QA-tail'}]
    first = content[0]
    if key in IMAGES:
        url, title = IMAGES[key]
        image, = first['content']
        assert image['type'] == 'image'
        assert [image['attrs'][k] for k in ('src', 'title', 'alt')] == [
            url, title, 'altext' if undo else 'alz']
    elif key in MATH:
        formulas = [n['attrs'] for n in first['content'] if n['type'] == 'quietEquation']
        pair = key == 'MD14-formula-neighbor'
        assert len(formulas) == (2 if pair else 1)
        assert formulas[0]['latex'] == MATH[key][0 if undo else 1]
        assert formulas[0]['display'] == (key in ('MD14-block', 'MD14-display-single'))
        if pair:
            assert formulas[1] == {'display': False, 'latex': 'q', 'source': '$$q$$'}
    elif key == 'MD16-meta':
        assert first['type'] == 'yamlFrontmatter'
        assert first['attrs']['raw'] == '---\nqa: ' + ('beta' if undo else 'bez') + '\n---'
        assert content[1]['content'] == [{'type': 'text', 'text': 'QA-body'}]
    else:
        assert key == 'MD07-rule' and first['content'][0]['text'] == 'QA-before'
        if undo:
            assert content[1]['type'] == 'horizontalRule'
        else:
            assert content[1]['type'] == 'paragraph' and content[1]['content'][0]['text'] == 'z'


def verify_route(token, spec, rows):
    key, route, eol = token
    a, b = spec['span']
    assert [r['phase'] for r in rows] == PHASES
    for i, row in enumerate(rows):
        undo = i == 1
        assert (row['id'], row['route'], row['eol']) == token
        assert row['range'] == spec['span']
        assert row['source'] == spec['source'] and row['literal'] == spec['literal']
        if undo:
            assert row['disk'] == spec['source']
        assert row['history'] == ([0, 1] if undo else [1, 0])
        assert row['revision'] == i + 1
        if route in ('forward', 'reverse'):
            anchor = [a, b] if route == 'forward' else [b, a]
            assert row['selection'] == [anchor if undo else [a + 1, a + 1]]
        verify_model(key, row['reopened'], undo)
    assert rows[0]['reopened'] == rows[2]['reopened'] != rows[1]['reopened']
    assert rows[0]['disk'] == rows[2]['disk']
    return {'id': key, 'route': route, 'eol': 'LF' if eol == '\n' else 'CRLF',
            'literal': rows[0]['disk'] == spec['literal'], 'stages': rows}

def verify(stdout, stderr, status, names):
    # Preserve partial results from catch_unwind, never count an aborted route.
    records = defaultdict(list)
    for line in stderr.splitlines():
        if line.startswith('QA_OBJECT '):
            r = json.loads(line[len('QA_OBJECT '):])
            records[r['id'], r['route'], r['eol']].append(r)
    desired = specs()
    assert records.keys() <= desired.keys()
    routes, failed = [], []
    for token, expected in desired.items():
        try:
            result = verify_route(token, expected, records[token])
        except (AssertionError, KeyError, ValueError, TypeError, IndexError) as err:
            failed.append(dict(token=token, error=repr(err), stages=records[token]))
            continue
        routes.append(result)
    # Object forms and direct source edits must give identical cold models.
    models = defaultdict(list)
    for row in routes:
        models[row['id'], row['eol']].append(row['stages'][0]['reopened'])
    for v in models.values():
        assert all(model == v[0] for model in v)
    changed = [[row['id'], row['route'], row['eol']] for row in routes if not row['literal']]
    complete = all(stdout.splitlines().count(f'test {name} ... ok') == 1 for name in names)
    if status == 0:
        assert complete and '8 passed; 0 failed; 0 ignored;' in stdout
    assert re.findall(r'^running (\d+) tests$', stdout, re.M) == ['8']
    assert len(re.findall('^QA_ROUTE ', stderr, re.M)) == len(desired)
    code = 2 if failed and not status else 1 if status or changed else 0
    return dict(exit=code, rawExit=status, completed=len(routes), literal=len(routes) - len(changed),
                byteMismatches=changed, incomplete=failed, routes=routes)


def report(out, result, sha):
    from html import escape
    rows = []
    for r in result['routes']:
        stages = r['stages']
        cells = [r['id'], r['route'], r['eol'], str(stages[0]['range']),
                 '逐字一致' if r['literal'] else '未选字节改变']
        for raw in [stages[0]['source'], stages[0]['literal'], *(s['disk'] for s in stages)]:
            cells.append(json.dumps(raw, ensure_ascii=False))
        rows.append('<tr>' + ''.join('<td>' + escape(s) + '</td>' for s in cells) + '</tr>')
    for r in result['incomplete']:
        rows.append('<tr><td colspan="10">未完成 ' + escape(repr(r['token'])) + '</td></tr>')
    html = f"""<!doctype html><html lang="zh"><meta charset="utf-8">
<title>原稿原位 · 源码与对象</title>
<style>body{{font:15px/1.5 system-ui;margin:2em}}table{{border-collapse:collapse;width:100%}}
th,td{{border:1px solid #bccad4;padding:.45rem;text-align:left;vertical-align:top}}
th{{background:#ecf5f7;position:sticky;top:0}}td:nth-child(n+6){{font:13px/1.5 monospace;overflow-wrap:anywhere}}</style>
<h1>源码原位与对象编辑</h1>
<p>独立退出码 {result['exit']} · 完整 {result['completed']}/44 · 未选字节和撤重逐字一致 {result['literal']}/44</p>
<p>同一原稿，正选、反选在切回源码后替换为 z。图片取消草稿后重开修改 alt。
公式点击后先未输入即关闭，再次打开修改。每次保存后新建文档模型核查。原调查中未定位的动作仍未送达。</p>
<p>范围按 LF 归一后的 UTF-8 字节，右端不含。物理行尾按 JSON 转义显示。</p>
<code>{sha}</code> · <a href="verified.json">阶段记录与重开模型</a> ·
<a href="stdout.log">具名</a> · <a href="stderr.log">原始数据</a>
<table><thead><tr><th>原稿<th>入口<th>行尾<th>范围<th>结论<th>原文<th>仅换选区的预期<th>保存<th>撤销保存<th>重做保存</tr></thead>
<tbody>{''.join(rows)}</tbody></table></html>"""
    (out / 'index.html').write_text(html, 'utf8')


def main():
    if not __debug__:
        raise RuntimeError('Run without -O')
    ap = argparse.ArgumentParser()
    ap.add_argument('--exe', type=Path, required=True)
    ap.add_argument('--out', type=Path, required=True)
    ap.add_argument('--scratch', type=Path)
    ap.add_argument('--sha', help='expected libtest SHA-256')
    a = ap.parse_args()
    src, out = a.exe.absolute(), a.out.absolute()
    scratch = (a.scratch or out / 'scratch').absolute()
    for p in (src, out, scratch):
        check(p)
    assert not scratch.exists() and not out.exists() and not out.is_relative_to(scratch)
    sha = digest(src)
    if a.sha:
        assert sha == a.sha.lower()
    specs()
    out.mkdir(parents=True)
    scratch.mkdir(parents=True)
    exe = scratch / 'objects.exe'
    shutil.copyfile(src, exe)
    assert digest(exe) == sha
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith('TEXZI_')}
    for key in ('TEMP', 'TMP', 'TMPDIR', 'LOCALAPPDATA', 'APPDATA', 'USERPROFILE', 'XDG_CONFIG_HOME'):
        (scratch / key).mkdir()
        env[key] = str(scratch / key)
    listing = subprocess.check_output([exe, '--list', PREFIX], env=env, cwd=scratch, timeout=60)
    (out / 'list.log').write_bytes(listing)
    names = sorted(PREFIX + name for name in NAMES.values())
    assert sorted(x for x in listing.decode().splitlines() if x.startswith(PREFIX)) == [
        name + ': test' for name in names]
    args = [str(exe), '--test-threads=1', '--nocapture', '--exact', *names]
    before = dict(source=str(src), sha=sha, size=src.stat().st_size, args=args,
                  catalog=digest(HERE / 'catalog.json'), script=digest(Path(__file__)))
    dump(out / 'start.json', before)
    stdout, stderr = out / 'stdout.log', out / 'stderr.log'
    with stdout.open('xb') as so, stderr.open('xb') as se:
        proc = subprocess.run(args, env=env, cwd=scratch, stdout=so, stderr=se, timeout=180)
    after = dict(original=digest(src), copy=digest(exe), stdout=digest(stdout), stderr=digest(stderr),
                 rawExit=proc.returncode)
    dump(out / 'finished.json', after)
    assert after['original'] == after['copy'] == sha
    result = verify(stdout.read_text('utf8'), stderr.read_text('utf8'), proc.returncode, names)
    dump(out / 'verified.json', dict(before=before, after=after, **result))
    report(out, result, sha)
    print({k: v for k, v in result.items() if k not in ('routes', 'incomplete')})
    print('incomplete', len(result['incomplete']), 'sha256', digest(out / 'verified.json'))
    return result['exit']


if __name__ == '__main__':
    try:
        sys.exit(main())
    except Exception:
        import traceback
        traceback.print_exc()
        sys.exit(2)
