import { host, Keyboard, keyboardFrame, mount, Scroll, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { createRichEditor, Editor, type EditorRef, RichEditor, StarterKit, command, undo, redo } from "nsh/base";
import { patchedSource } from "./preserve";

type FileState = { document: string; text: string; name: string; writable: boolean; message: string };
type PendingWrite = { key: string; name: string; originalDone: boolean; draftDone: boolean };
const richSession = (content: string) => createRichEditor({ extensions: [StarterKit], content, format: "markdown" });

function App() {
  const name = signal("尚未打开文档"), hasFile = signal(false), writable = signal(false);
  const rich = signal(true), dirty = signal(false), busy = signal(false), status = signal("");
  const source = signal("");
  const pending = signal<PendingWrite | null>(null);
  const incomplete = signal(false);
  const imeShown = signal(false);
  let baseSource = "", baseMarkdown = "", savedSource = "";
  let documentId: string | null = null, editRevision = 0;
  const active = signal(richSession(""));
  const documentGeneration = signal(0);
  const surface = () => rich() ? documentGeneration() : -documentGeneration();
  let plain: { editor: EditorRef; surface: number } | undefined;
  let detach: (() => void) | undefined;
  host.on("writeLost", owner => { if (owner === documentId) writable.set(false); });
  host.on("writeIncomplete", owner => {
    if (owner === documentId) { incomplete.set(true); writable.set(false); }
  });
  host.on("imeVisible", (visible) => imeShown.set(visible === true));
  let pendingRequest = 0;
  async function refreshPending() {
    const request = ++pendingRequest;
    try {
      const entry = await host.call<PendingWrite | null>("pendingWrite", {});
      if (request === pendingRequest) pending.set(entry);
    } catch (e) { if (request === pendingRequest) status.set(String(e)); }
  }
  void refreshPending();
  async function exportPending(draft: boolean) {
    const entry = pending();
    if (!entry || busy()) return;
    busy.set(true);
    try {
      const message = await host.call<string | null>(draft ? "exportDraft" : "exportOriginal", { key: entry.key }, { timeout: 0 });
      if (message) status.set(message);
    } catch (e) { status.set(String(e)); }
    finally { await refreshPending(); busy.set(false); }
  }
  const mark = (v: boolean) => {
    if (v !== dirty()) { dirty.set(v); host.post("dirty", v); }
  };
  function mountRich(raw: string, accept?: () => void) {
    const next = richSession(raw);
    let observed = next.getMarkdown();
    const stop = next.on("update", () => {
      if (active() !== next || !rich()) return;
      const markdown = next.getMarkdown();
      if (observed === markdown) return;
      observed = markdown;
      editRevision++;
      mark(markdown !== baseMarkdown || baseSource !== savedSource);
    });
    // Finish parsing and wiring the proposed editor before committing its URI.
    try { accept?.(); } catch (e) { stop(); throw e; }
    detach?.(); detach = stop;
    baseSource = raw; baseMarkdown = observed;
    active.set(next);
    documentGeneration.set(documentGeneration() + 1);
  }
  function current(capturedMarkdown?: string) {
    if (!rich()) return source();
    const session = active();
    const rendered = capturedMarkdown ?? session.getMarkdown();
    if (rendered === baseMarkdown) return baseSource;
    const expected = JSON.stringify(session.getJSON());
    return patchedSource(baseSource, baseMarkdown, rendered,
      proposed => JSON.stringify(richSession(proposed).getJSON()) === expected);
  }
  async function pick(action: "open" | "create") {
    if (busy()) return;
    busy.set(true);
    const started = editRevision;
    let proposal: FileState | null = null;
    try {
      const file = await host.call<FileState | null>(action, { document: documentId, dirty: dirty() }, { timeout: 0 });
      if (!file) return;
      if (!file.document) throw new Error("文件选择结果缺少文档标识。");
      proposal = file;
      if (editRevision !== started) {
        status.set(action === "create" ? "已创建新文件。选择期间编辑的草稿仍在当前文档。" : "选择期间编辑的草稿仍在当前文档。");
        return;
      }
      mountRich(file.text, () => {
        host.post("finishPick", { document: file.document, accepted: true });
        documentId = file.document; proposal = null;
      });
      savedSource = file.text; source.set(file.text); hasFile.set(true);
      name.set(file.name); writable.set(file.writable); incomplete.set(false); mark(false); status.set(file.message);
    } catch (e) { status.set(String(e)); }
    finally {
      try { if (proposal) host.post("finishPick", { document: proposal.document, accepted: false }); }
      finally { busy.set(false); }
    }
  }
  function mode() {
    if (!hasFile() || busy()) return;
    try {
      const raw = current();
      if (rich()) { source.set(raw); rich.set(false); }
      else { mountRich(raw); rich.set(true); }
      mark(raw !== savedSource);
    } catch (e) { status.set(String(e)); }
  }
  async function save(copy: boolean) {
    if (!hasFile() || busy()) return;
    busy.set(true);
    try {
      const capturedMarkdown = rich() ? active().getMarkdown() : undefined;
      const raw = current(capturedMarkdown);
      const asCopy = copy || !writable();
      const result = await host.call<FileState | null>(asCopy ? "saveAs" : "save", { document: documentId, text: raw }, { timeout: 0 });
      if (!result) return;
      if (asCopy) {
        if (!result.document || result.document === documentId) throw new Error("另存回执缺少新文档标识。");
        host.post("finishPick", { document: result.document, accepted: true });
        documentId = result.document;
      } else if (result.document !== documentId) throw new Error("保存回执与当前文档不符。");
      name.set(result.name); writable.set(result.writable); incomplete.set(false); status.set(result.message);
      savedSource = raw;
      // The verified bytes and the rendered Markdown that produced them are one save point.
      // Keep the mounted editor and its undo history, including later input.
      if (capturedMarkdown !== undefined) {
        baseSource = raw; baseMarkdown = capturedMarkdown;
        mark(active().getMarkdown() !== baseMarkdown);
      } else mark(source() !== savedSource);
    } catch (e) { status.set(String(e)); }
    finally { await refreshPending(); busy.set(false); }
  }
  async function tool(id: string) {
    if (!hasFile()) return;
    if (id === "hide") { Keyboard.dismiss(); return; }
    if (busy()) return;
    if (rich()) {
      const c = id === "undo" ? undo() : id === "redo" ? redo() :
        id === "heading" ? command("toggleHeading", { level: 1 }) :
        command(id === "bold" ? "toggleBold" : id === "list" ? "toggleBulletList" : "toggleTaskList");
      active().run(c); return;
    }
    const target = plain;
    if (!target || target.surface !== surface()) return;
    const editor = target.editor;
    if (id === "undo" || id === "redo") { editor.run(id); return; }
    // Reading the selection can span an editor remount.
    const stillActive = () => !busy() && target.surface === surface() && plain?.editor === editor;
    const selections = await editor.selections().catch(error => {
      if (stillActive()) throw error;
      return [];
    });
    const sel = selections.at(-1);
    if (!sel || !stillActive()) return;
    const later = sel.anchor.line > sel.head.line || (sel.anchor.line === sel.head.line && sel.anchor.column > sel.head.column);
    const start = later ? sel.head : sel.anchor, end = later ? sel.anchor : sel.head;
    const token = id === "heading" ? "# " : id === "bold" ? "**" : id === "list" ? "- " : "- [ ] ";
    if (id === "bold" && (start.line !== end.line || start.column !== end.column)) {
      editor.edit([{ range: { start, end: start }, text: token }, { range: { start: end, end }, text: token }]);
    } else editor.edit([{ range: { start, end: start }, text: token }]);
  }
  const button = (title: string, fn: () => void, enabled = true) => (
    <View role="button" accessibilityLabel={title} onPress={enabled ? fn : undefined}
      style={{ paddingHorizontal: 8, minHeight: 40, justifyContent: "center", opacity: enabled ? 1 : 0.5 }}>
      <Text style={{ color: "#303a45" }}>{title}</Text>
    </View>);
  return <View style={{ flex: 1, backgroundColor: "#ffffff", paddingHorizontal: 16, paddingTop: "env(safe-area-inset-top)", paddingBottom: "env(safe-area-inset-bottom)" }}>
    <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
      {button("打开", () => pick("open"))}{button("新建", () => pick("create"))}
      {button(rich() ? "切换到纯文本" : "切换到富文本", mode, hasFile())}
      {button(writable() ? "保存原件" : "另存为新文件", () => save(false), hasFile())}
      {hasFile() && writable() ? button("另存为副本", () => save(true)) : null}
    </View>
    <Text style={{ color: "#40474d" }}>{name()}{dirty() ? " · 未保存" : ""}{incomplete() ? " · 原件写入待核实" : hasFile() ? writable() ? " · 原件直写" : " · 副本模式（不改动原件）" : ""}</Text>
    <Text style={{ color: "#504c41" }}>{status()}</Text>
    {pending() && <View>
      <Text>待处理写入保全 · {pending()!.name} · 原件保存未确认</Text>
      <View style={{ flexDirection: "row", flexWrap: "wrap" }}>
        {button(pending()!.originalDone ? "写入前原件已导出" : "另存写入前原件", () => exportPending(false), !pending()!.originalDone)}
        {button(pending()!.draftDone ? "编辑草稿已导出" : "另存编辑草稿", () => exportPending(true), !pending()!.draftDone)}
      </View>
    </View>}
    {hasFile() ? <Each of={[surface()]}>
      {(generation) => generation() > 0 ?
        <RichEditor editor={active()} accessibilityLabel="富文本正文" classes={{content:"py-2"}} style={{ flex: 1 }} /> :
        <Editor ref={(ref?: EditorRef) => {
          const key = generation();
          if (key === surface()) plain = ref ? { editor: ref, surface: key } : undefined;
        }} accessibilityLabel="纯文本正文" value={source()}
          onChange={({ value }) => {
            if (generation() !== surface() || source() === value) return;
            editRevision++; source.set(value); mark(value !== savedSource);
          }} style={{ flex: 1 }} />}
    </Each> : <View style={{ flex: 1 }} />}
    {(imeShown() || keyboardFrame().height > 0) && hasFile() ?
      <Scroll horizontal keyboardShouldPersistTaps="always" style={{ height: 44, flexShrink: 0 }}>
        <View style={{ flexDirection: "row" }}>
          {button("#", () => tool("heading"))}{button("B", () => tool("bold"))}{button("列表", () => tool("list"))}
          {button("待办", () => tool("task"))}{button("撤销", () => tool("undo"))}
          {button("重做", () => tool("redo"))}{button("收起键盘", () => tool("hide"))}
        </View>
      </Scroll> : null}
  </View>;
}
mount(() => <Window id="main">{App}</Window>);
