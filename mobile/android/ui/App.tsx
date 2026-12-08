import { host, Keyboard, keyboardFrame, mount, Scroll, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { createRichEditor, Editor, type EditorRef, RichEditor, StarterKit, command, undo, redo } from "nsh/base";
import { patchedSource } from "./preserve";

type FileState = { text: string; name: string; writable: boolean; message: string };
const richSession = (content: string) => createRichEditor({ extensions: [StarterKit], content, format: "markdown" });

function App() {
  const name = signal("尚未打开文档"), hasFile = signal(false), writable = signal(false);
  const rich = signal(true), dirty = signal(false), busy = signal(false), status = signal("");
  const source = signal("");
  const imeShown = signal(false);
  let baseSource = "", baseMarkdown = "", savedSource = "";
  const active = signal(richSession(""));
  const documentGeneration = signal(0);
  const surface = () => rich() ? documentGeneration() : -documentGeneration();
  let plain: EditorRef | undefined;
  let detach: (() => void) | undefined;
  host.on("writeLost", () => writable.set(false));
  host.on("imeVisible", (visible) => imeShown.set(visible === true));
  const mark = (v: boolean) => {
    if (v !== dirty()) { dirty.set(v); host.post("dirty", v); }
  };
  function mountRich(raw: string) {
    detach?.();
    const next = richSession(raw);
    baseSource = raw;
    baseMarkdown = next.getMarkdown();
    active.set(next);
    documentGeneration.set(documentGeneration() + 1);
    detach = next.on("update", () => {
      if (active() === next) mark(next.getMarkdown() !== baseMarkdown || baseSource !== savedSource);
    });
  }
  function current() {
    if (!rich()) return source();
    const session = active();
    const rendered = session.getMarkdown();
    if (rendered === baseMarkdown) return baseSource;
    const expected = JSON.stringify(session.getJSON());
    return patchedSource(baseSource, baseMarkdown, rendered,
      proposed => JSON.stringify(richSession(proposed).getJSON()) === expected);
  }
  async function pick(action: "open" | "create") {
    if (busy()) return;
    busy.set(true);
    try {
      const file = await host.call<FileState | null>(action, { dirty: dirty() }, { timeout: 0 });
      if (!file) return;
      savedSource = file.text; source.set(file.text); mountRich(file.text); hasFile.set(true);
      name.set(file.name); writable.set(file.writable); mark(false); status.set(file.message);
    } catch (e) { status.set(String(e)); }
    finally { busy.set(false); }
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
      const raw = current();
      const result = await host.call<FileState | null>(copy || !writable() ? "saveAs" : "save", { text: raw }, { timeout: 0 });
      if (!result) return;
      name.set(result.name); writable.set(result.writable); status.set(result.message);
      savedSource = raw;
      // Input can arrive while a provider is writing. Acknowledge only the captured text.
      if (rich() && current() === raw) { baseSource = raw; baseMarkdown = active().getMarkdown(); }
      mark(current() !== savedSource);
    } catch (e) { status.set(String(e)); }
    finally { busy.set(false); }
  }
  async function tool(id: string) {
    if (!hasFile() || busy()) return;
    if (id === "hide") { Keyboard.dismiss(); return; }
    if (rich()) {
      const c = id === "undo" ? undo() : id === "redo" ? redo() :
        id === "heading" ? command("toggleHeading", { level: 1 }) :
        command(id === "bold" ? "toggleBold" : id === "list" ? "toggleBulletList" : "toggleTaskList");
      active().run(c); return;
    }
    if (!plain) return;
    if (id === "undo" || id === "redo") { plain.run(id); return; }
    const sel = (await plain.selections()).at(-1);
    if (!sel) return;
    const later = sel.anchor.line > sel.head.line || (sel.anchor.line === sel.head.line && sel.anchor.column > sel.head.column);
    const start = later ? sel.head : sel.anchor, end = later ? sel.anchor : sel.head;
    const token = id === "heading" ? "# " : id === "bold" ? "**" : id === "list" ? "- " : "- [ ] ";
    if (id === "bold" && (start.line !== end.line || start.column !== end.column)) {
      plain.edit([{ range: { start, end: start }, text: token }, { range: { start: end, end }, text: token }]);
    } else plain.edit([{ range: { start, end: start }, text: token }]);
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
    <Text style={{ color: "#40474d" }}>{name()}{dirty() ? " · 未保存" : ""}{hasFile() ? writable() ? " · 原件直写" : " · 副本模式（不改动原件）" : ""}</Text>
    <Text style={{ color: "#504c41" }}>{status()}</Text>
    {hasFile() ? <Each of={[surface()]}>
      {(generation) => generation() > 0 ?
        <RichEditor editor={active()} accessibilityLabel="富文本正文" classes={{content:"py-2"}} style={{ flex: 1 }} /> :
        <Editor ref={(ref: EditorRef) => { plain = ref; }} accessibilityLabel="纯文本正文" value={source()}
          onChange={({ value }) => {
            if (generation() !== surface()) return;
            source.set(value); mark(value !== savedSource);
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
