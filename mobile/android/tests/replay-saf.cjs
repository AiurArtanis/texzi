// Execute the release App as-is. Android provider scheduling and NSH document
// notifications are explicit boundaries; file reads/writes are real host I/O.
const assert = require('node:assert/strict'), fs = require('node:fs'), path = require('node:path'),
      vm = require('node:vm');
const {createHash} = require('node:crypto');
const [js, arm, dir, seedPath] = process.argv.slice(2);
const bundle = fs.readFileSync(js, 'utf8'),
      bytes = seedPath ? fs.readFileSync(seedPath) : Buffer.from('\uFEFF# 试稿\r\n\r\n保留 &amp; B\r\n');
const sha = b => createHash('sha256').update(b).digest('hex').toUpperCase();
const normal = b => b.toString('utf8').replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n');
const aText = normal(bytes), edit1 = aText.replace('试稿', '试稿制'),
      edit2 = aText.replace('试稿', '试稿制新');
const bText = '# 第二份\n', bBytes = Buffer.from(bText), reports = [];
assert.equal(sha(bytes), '6E832441D2CAD06D5D5CF770C6CA1AE90403225F24FB583B0541F7B55A21EB2A');
assert.notEqual(edit1, aText);
fs.mkdirSync(dir);
function signal(v) {
  const get = () => v;
  get.set = next => {
    v = next
  };
  return get
}
function defer() {
  let resolve, reject;
  const promise = new Promise((a, b) => {
    resolve = a;
    reject = b
  });
  return {
    promise, resolve, reject
  }
}
async function appFor(id, mode) {
  const root = path.join(dir, id);
  fs.mkdirSync(root);
  const fileA = path.join(root, 'A.md'), fileB = path.join(root, 'B.md');
  fs.writeFileSync(fileA, bytes);
  const trace = [], events = new Map(), undos = [], redos = [];
  let mounted, sequence = 0, owner = null, proposal = null, selection, writing, pending = null;
  let freezeParse = false, tagged = false;
  const requests = [];
  const log = (event, detail = {}) => trace.push({event, ...detail});
  const present = (f, t) => ({
    document: t,
    text: normal(fs.readFileSync(f)),
    name: path.basename(f),
    writable: true,
    message: 'verified'
  });
  function offer(file) {
    const doc = {file, id: String(++sequence)};
    if (tagged)
      proposal = doc;
    else
      owner = doc;
    return present(file, doc.id)
  }
  function makeEditor({content}) {
    if (freezeParse && content === bText) throw Error('controlled rich parse refusal');
    let value = content;
    const subs = new Set(), u = [], r = [];
    const notify = () => subs.forEach(fn => fn());
    return {
      getMarkdown: () => value,
      getJSON: () => ({value}),
      on(k, fn) {
        subs.add(fn);
        return () => subs.delete(fn)
      },
      input(next) {
        if (next !== value) {
          u.push(value);
          r.length = 0;
          value = next;
          notify()
        }
      },
      run(c) {
        const [from, to] = c === 'undo' ? [u, r] : [r, u];
        if (from.length) {
          to.push(value);
          value = from.pop();
          notify()
        }
      }
    };
  }
  const host = {
    on(k, fn) {
      events.set(k, fn)
    },
    post(k, v) {
      log('post', {k, v});
      if (k === 'finishPick' && proposal?.id === v.document) {
        if (v.accepted) owner = proposal;
        proposal = null
      }
    },
    call(k, v) {
      requests.push([k, v]);
      log('call', {k, v});
      if (k === 'pendingWrite') return Promise.resolve(pending);
      if (k === 'exportOriginal' || k === 'exportDraft') {
        pending = null;
        return Promise.resolve('exported independently')
      }
      if (k === 'open' && !owner) tagged = Object.hasOwn(v, 'document');
      if (tagged && (v.document ?? null) !== (owner?.id ?? null))
        return Promise.reject(Error('mismatched document'));
      if (k === 'open' || k === 'create') {
        selection = {...defer(), k};
        return selection.promise
      }
      if (k === 'save' || k === 'saveAs') {
        writing = {...defer(), k, text: v.text, source: owner};
        return writing.promise
      }
      throw Error(k);
    }
  };
  const rt = {
    element: kind => ({kind, props: {}, children: []}),
    text: s => s,
    setup() {},
    append(n, c) {
      n.children.push(c)
    },
    insert(n, c) {
      n.children.push(c)
    },
    prop(n, k, v) {
      n.props[k] = v
    },
    bindProp(n, k, fn) {
      Object.defineProperty(n.props, k, {get: fn})
    },
    each(keys, fn) {
      return keys().map(key => fn(() => key))
    },
    component(kind, props) {
      return kind === 'Window' ? props.children() : {kind, props, children: []}
    }
  };
  const api = {
    'nsh:rt': rt,
    nsh: {
      signal,
      host,
      Keyboard: {dismiss() {}},
      keyboardFrame: () => ({height: 0}),
      mount(fn) {
        mounted = fn()
      }
    },
    'nsh/desktop': {Window: 'Window'},
    'nsh/base': {
      Editor: 'Editor',
      RichEditor: 'RichEditor',
      StarterKit: {},
      command: s => s,
      undo: () => 'undo',
      redo: () => 'redo',
      createRichEditor: makeEditor
    }
  };
  const context = vm.createContext({}), mod = new vm.SourceTextModule(bundle, {context});
  await mod.link(k => new vm.SyntheticModule(Object.keys(api[k]), function() {
    for (const [n, v] of Object.entries(api[k])) this.setExport(n, v)
  }, {context}));
  await mod.evaluate();
  function walk(n, out = []) {
    if (typeof n === 'function') return walk(n(), out);
    if (Array.isArray(n)) {
      n.forEach(c => walk(c, out));
      return out
    }
    if (n == null || n === false) return out;
    out.push(n);
    if (typeof n === 'object') walk(n.children, out);
    return out
  }
  const nodes = () => walk(mounted),
        editor = () => nodes().find(n => ['Editor', 'RichEditor'].includes(n.kind));
  const press = label => {
    const hits = nodes().filter(n => n.props?.accessibilityLabel === label && n.props?.role === 'button');
    assert.equal(hits.length, 1, label);
    log('press', {label});
    return hits[0].props.onPress()
  };
  function state() {
    const n = nodes(), e = editor();
    return {
      name: n.find(x => x === 'A.md' || x === 'B.md'), native: owner ? path.basename(owner.file) : null,
          dirty: n.includes(' · 未保存'),
          text: e?.kind === 'Editor' ? e.props.value : e?.props.editor.getMarkdown(),
          writable: n.includes(' · 原件直写'), incomplete: n.includes(' · 原件写入待核实')
    }
  }
  const snap = k => {
    const s = state();
    log(k, s);
    return s
  };
  function input(v) {
    const n = editor();
    if (n.kind === 'Editor') {
      undos.push(n.props.value);
      redos.length = 0;
      n.props.onChange({value: v})
    } else
      n.props.editor.input(v);
    log('input', {v})
  }
  function oldCallback() {
    const e = editor();
    if (e.kind === 'Editor') {
      const change = e.props.onChange;
      return value => change({value})
    }
    const old = e.props.editor;
    return value => old.input(value)
  }
  function replySelection(kind) {
    const q = selection;
    assert(q);
    selection = null;
    if (kind === 'cancel')
      q.resolve(null);
    else if (kind === 'error')
      q.reject(Error('provider read failed'));
    else
      q.resolve(offer(kind === 'A' ? fileA : fileB));
    log('pickerResult', {kind})
  }
  const start = press('打开');
  replySelection('A');
  await start;
  if (mode === 'plain') {
    await press('切换到纯文本');
    const e = editor();
    e.props.ref({
      run(c) {
        const [from, to] = c === 'undo' ? [undos, redos] : [redos, undos];
        if (from.length) {
          to.push(e.props.value);
          e.props.onChange({value: from.pop()})
        }
      }
    })
  }
  events.get('imeVisible')(true);
  function beginPick(k, result) {
    const p = press(k === 'open' ? '打开' : '新建');
    if (result !== 'cancel' && result !== 'error')
      fs.writeFileSync(fileB, k === 'create' ? Buffer.alloc(0) : bBytes);
    assert(selection);
    log('chooser waiting', {k, confirmedDiscard: requests.at(-1)[1].dirty});
    return p
  }
  function finishWrite(result = 'ok') {
    const w = writing;
    assert(w);
    writing = null;
    if (result === 'cancel') {
      w.resolve(null);
      return
    }
    if (result === 'error') {
      w.reject(Error('provider refused before write'));
      return
    }
    const file = w.k === 'saveAs' ? fileB : w.source.file;
    const preserved = fs.readFileSync(w.source.file);
    const data = Buffer.from(
        (preserved[0] === 239 ? '\uFEFF' : '') +
        (preserved.includes(Buffer.from('\r\n')) ? w.text.replaceAll('\n', '\r\n') : w.text));
    fs.writeFileSync(file, data);
    assert.deepEqual(fs.readFileSync(file), data);
    const out = w.k === 'saveAs' ? offer(file) : present(file, w.source.id);
    w.resolve(out);
    log('write/readback', {name: path.basename(file), sha256: sha(data), length: data.length});
  }
  const disk = () => Object.fromEntries(
      [fileA, fileB].filter(x => fs.existsSync(x)).map(x => [path.basename(x), {
                                                         bytes: fs.statSync(x).size,
                                                         sha256: sha(fs.readFileSync(x)),
                                                         body: fs.readFileSync(x).toString('utf8')
                                                       }]));
  return {
    press,
    state,
    snap,
    input,
    oldCallback,
    beginPick,
    replySelection,
    finishWrite,
    disk,
    trace,
    requests,
    parseFault: () => {freezeParse = true},
    hostEvent: (k, v) => events.get(k)(v),
    currentToken: () => owner?.id,
    enableRecovery: async () => {
      pending = {key: 'test', name: 'A.md', originalDone: false, draftDone: false};
      const p = press('另存为副本');
      finishWrite('cancel');
      await p
    }
  };
}
const expectedBytes = t => sha(Buffer.from('\uFEFF' + t.replaceAll('\n', '\r\n')));
async function run(id, mode, action) {
  const app = await appFor(id, mode);
  const checks = [];
  const test = (k, actual, expected) => {
    checks.push({k, actual, expected, pass: JSON.stringify(actual) === JSON.stringify(expected)})
  };
  await action(app, test);
  reports.push({id, mode, checks, files: app.disk(), trace: app.trace});
}
(async () => {
  for (const mode of ['rich', 'plain']) {
    for (const kind of ['open', 'create']) {
      for (const pre of [false, true])
        for (const late of [false, true]) {
          await run(
              mode + '-' + kind + '-' + (pre ? 'dirty' : 'clean') + '-' + (late ? 'late' : 'quiet'), mode,
              async (a, ck) => {
                if (pre) a.input(edit1);
                const old = a.oldCallback(), p = a.beginPick(kind, 'B'), sent = a.requests.at(-1);
                ck('discard advice uses starting dirty', sent[1].dirty, pre);
                const draft = pre ? edit2 : edit1;
                if (late) a.input(draft);
                a.snap('before result');
                a.replySelection('B');
                await p;
                const s = a.snap('after result');
                if (late) {
                  ck('both owners keep A', [s.name, s.native], ['A.md', 'A.md']);
                  ck('draft survives', [s.text, s.dirty], [draft, true]);
                  if (s.name === 'A.md') {
                    const wr = a.press('保存原件');
                    a.finishWrite();
                    await wr;
                  }
                  ck('next save writes accepted A', a.disk()['A.md'].sha256, expectedBytes(draft));
                  ck('B untouched', a.disk()['B.md'].sha256,
                     sha(kind === 'create' ? Buffer.alloc(0) : bBytes));
                } else {
                  const expected = kind === 'create' ? '' : bText;
                  ck('both owners select B', [s.name, s.native, s.dirty, s.text],
                     ['B.md', 'B.md', false, expected]);
                  old(edit2);
                  ck('old callback ignored', a.snap('old callback').text, expected);
                  ck('A preserved', a.disk()['A.md'].sha256, sha(bytes));
                }
              });
        }
      for (const result of ['cancel', 'error'])
        await run(mode + '-' + kind + '-' + result, mode, async (a, ck) => {
          a.input(edit1);
          const p = a.beginPick(kind, result);
          a.input(edit2);
          a.replySelection(result);
          await p;
          const s = a.snap(result);
          ck('selection failure preserves draft', [s.name, s.native, s.dirty, s.text],
             ['A.md', 'A.md', true, edit2]);
          const wr = a.press('保存原件');
          a.finishWrite();
          await wr;
          ck('original can still save', a.disk()['A.md'].sha256, expectedBytes(edit2));
        });
    }
    await run(mode + '-parse-fault', mode, async (a, ck) => {
      a.input(edit1);
      a.parseFault();
      const p = a.beginPick('open', 'B');
      a.replySelection('B');
      await p;
      const s = a.snap('after parser error');
      ck('parse failure retains both owners', [s.name, s.native, s.text, s.dirty],
         ['A.md', 'A.md', edit1, true]);
      if (s.native === 'A.md') {
        const p = a.press('保存原件');
        a.finishWrite();
        await p
      }
      ck('A saves after parser failure', a.disk()['A.md'].sha256, expectedBytes(edit1));
    });
    for (const copy of [false, true])
      for (const result of ['ok', 'error', ...(copy ? ['cancel'] : [])])
        for (const late of [false, true]) {
          await run(
              mode + '-' + (copy ? 'copy' : 'save') + '-' + result + '-' + (late ? 'late' : 'quiet'), mode,
              async (a, ck) => {
                a.input(edit1);
                const p = a.press(copy ? '另存为副本' : '保存原件');
                if (late) a.input(edit2);
                a.finishWrite(result);
                await p;
                const s = a.snap('after write');
                const verified = result === 'ok', dst = verified && copy ? 'B.md' : 'A.md';
                ck('owner after save', [s.name, s.native], [dst, dst]);
                ck('latest draft and indicator', [s.text, s.dirty],
                   [late ? edit2 : edit1, late || !verified]);
                ck('A write', a.disk()['A.md'].sha256, expectedBytes(verified && !copy ? edit1 : aText));
                if (verified && copy)
                  ck('B captured snapshot', a.disk()['B.md'].sha256, expectedBytes(edit1));
                await a.press('撤销');
                const u = a.snap('one undo');
                ck('undo actual text', u.text, late ? edit1 : aText);
                ck('undo against verified snapshot', u.dirty, late ? !verified : verified);
                await a.press('重做');
                const r = a.snap('one redo');
                ck('redo actual text and dirty', [r.text, r.dirty],
                   [late ? edit2 : edit1, late || !verified]);
                if (verified && copy && late) {
                  const next = a.press('保存原件');
                  a.finishWrite();
                  await next;
                  ck('later edits persist to the copy', a.disk()['B.md'].sha256, expectedBytes(edit2));
                  ck('source of copy unchanged', a.disk()['A.md'].sha256, sha(bytes))
                }
              });
        }
    await run(mode + '-old-write-event', mode, async (a, ck) => {
      const old = a.currentToken(), p = a.beginPick('open', 'B');
      a.replySelection('B');
      await p;
      a.hostEvent('writeIncomplete', old);
      const s = a.snap('old write failure');
      ck('old write failure leaves B usable', [s.writable, s.incomplete], [true, false]);
      a.hostEvent('writeLost', a.currentToken());
      ck('current write failure moves to save as', a.state().writable, false);
    });
    await run(mode + '-export', mode, async (a, ck) => {
      a.input(edit1);
      await a.enableRecovery();
      await a.press('另存写入前原件');
      const s = a.snap('after recovery export');
      ck('recovery export keeps current document and draft', [s.name, s.native, s.text, s.dirty],
         ['A.md', 'A.md', edit1, true]);
      ck('active file not overwritten', a.disk()['A.md'].sha256, sha(bytes));
    });
  }
  const failures = reports.flatMap(r => r.checks.filter(c => !c.pass).map(c => r.id + '/' + c.k));
  const report = {
    arm,
    bundleSHA256: sha(fs.readFileSync(js)),
    cases: reports.length,
    checks: reports.reduce((n, r) => n + r.checks.length, 0),
    failures,
    reports
  };
  fs.writeFileSync(path.join(dir, 'results.json'), JSON.stringify(report, null, 2));
  console.log(
      JSON.stringify({arm, cases: report.cases, checks: report.checks, failed: failures.length, failures}));
  const known = [];
  if (arm === 'baseline')
    for (const mode of ['rich', 'plain']) {
      for (const kind of ['open', 'create'])
        for (const pre of ['clean', 'dirty'])
          for (const check of ['both owners keep A', 'draft survives', 'next save writes accepted A'])
            known.push(mode + '-' + kind + '-' + pre + '-late/' + check);
      known.push(
          mode + '-parse-fault/parse failure retains both owners',
          mode + '-parse-fault/A saves after parser failure',
          mode + '-old-write-event/old write failure leaves B usable');
    }
  if (arm === 'baseline' || arm === 'pick')
    known.push(
        'rich-save-ok-late/undo against verified snapshot',
        'rich-copy-ok-late/undo against verified snapshot');
  assert(['baseline', 'pick', 'save'].includes(arm));
  assert.deepEqual(
      [...failures].sort(), known.sort(), 'unexpected behavior against the fixed regression oracle');
})().catch(e => {
  console.error(e);
  process.exitCode = 1
});
