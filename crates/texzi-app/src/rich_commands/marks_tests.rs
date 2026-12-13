use super::*;
use crate::{
    editor_owner::NativeView, rich_controls::ResourceControls, rich_owner::ModeGate,
    rich_projection::ResourceKind,
};
use nsh_base::{
    editor::ExternalDocument,
    rich_editor::{state::TextSelection, view::rich_editor},
};
use nsh_core::{
    ApproxTextEngine, Core as UiCore, EventKind, EventPayload, MountItem, PayloadValue, ROOT_ID,
    Size, ViewKind,
    element::{Environment, Root},
    geometry::px,
    keymap::{Keymap, Keystroke},
    platform::Os,
    prelude::*,
};
use std::{
    cell::RefCell,
    fs,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

type Action = Box<dyn FnOnce(Rc<NativeView>, Rc<ModeGate>)>;
thread_local! {
static FILE:RefCell<PathBuf>=RefCell::default();
static ACTION:RefCell<Option<Action>>=RefCell::new(None);
}
#[component]
fn MarkWorkbench() -> impl IntoElement {
    let source = FILE.with(|f| NativeView::open_file(&f.borrow()).unwrap());
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    view().child(rich_editor().editor(gate.session())).child(
        view().label("format fixture").on_press(move |_: &()| {
            let f = ACTION.with(|a| a.take()).unwrap();
            f(source.clone(), gate.clone())
        }),
    )
}

struct Workbench {
    ui: UiCore<ApproxTextEngine>,
    sink: u32,
    action: u32,
    keys: Arc<Keymap>,
    io: Rc<tokio::runtime::Runtime>,
    file: PathBuf,
}
impl Workbench {
    fn open(raw: &str) -> Self {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("texzi-format-{}-{id}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("format.md");
        fs::write(&file, raw).unwrap();
        FILE.with(|f| *f.borrow_mut() = file.clone());
        let io = Rc::new(
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap(),
        );
        let guard = io.enter();
        let mut ui = UiCore::new(ApproxTextEngine, Size::new(px(800.), px(600.)));
        let mut env = Environment::default();
        env.os = Os::Windows;
        ui.set_environment(env);
        ui.set_task_runtime(io.handle().clone());
        ui.mount_root(&Root::new::<MarkWorkbench>(|| ()));
        let (mut sink, mut action, mut keys) = (None, None, None);
        for _ in 0..5 {
            ui.run_component_tasks();
            if let Some(b) = ui.commit() {
                for i in b.items {
                    match i {
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => sink = Some(id),
                        MountItem::ViewProps { id, props }
                            if props.accessibility.label.as_deref() == Some("format fixture") =>
                        {
                            action = Some(id)
                        }
                        _ => (),
                    }
                }
            }
        }
        assert!(ui.component_event(sink.unwrap(), EventKind::Focus, &EventPayload::None));
        for _ in 0..5 {
            ui.run_component_tasks();
            if let Some(b) = ui.commit() {
                for i in b.items {
                    if let MountItem::Keymap(m) = i {
                        keys = Some(m);
                    }
                }
            }
        }
        drop(guard);
        Self {
            ui,
            sink: sink.unwrap(),
            action: action.unwrap(),
            keys: keys.unwrap(),
            io,
            file,
        }
    }
    fn run<T: 'static>(
        &mut self,
        f: impl FnOnce(Rc<NativeView>, Rc<ModeGate>) -> T + 'static,
    ) -> T {
        let out = Rc::new(RefCell::new(None));
        let slot = out.clone();
        ACTION.with(|a| {
            *a.borrow_mut() = Some(Box::new(move |s, g| *slot.borrow_mut() = Some(f(s, g))))
        });
        assert!(
            self.ui
                .component_event(self.action, EventKind::Press, &EventPayload::None)
        );
        out.take().unwrap()
    }
    fn select(&mut self, left: &'static str, right: &'static str, reverse: bool) {
        self.run(move |s, g| {
            let sess = g.session();
            let state = sess.state();
            let p =
                Projection::parse(state.schema(), s.snapshot().unwrap().rope.to_string()).unwrap();
            let mut a = p.rich_position(p.source.find(left).unwrap()).unwrap();
            let mut h = p
                .rich_position(p.source.find(right).unwrap() + right.len())
                .unwrap();
            if reverse {
                std::mem::swap(&mut a, &mut h);
            }
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), a, Some(h)));
            sess.dispatch(tr).unwrap();
            assert!(g.status.get().is_empty(), "{}", g.status.get());
        });
    }
    fn key(&mut self, name: &str) {
        let stroke = Keystroke::parse_with(name, false).unwrap();
        let cmd = self.keys.find(stroke, true, false).fired().unwrap();
        assert!(self.ui.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(cmd as f64))
        ));
        self.ui.run_component_tasks();
        let _ = self.ui.commit();
        self.run(|_, g| assert!(g.status.get().is_empty(), "{}", g.status.get()));
    }
    fn composition(&mut self, on: bool) {
        assert!(self.ui.component_event(
            self.sink,
            EventKind::CompositionChange,
            &EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(on)),
                ("text", PayloadValue::Str(if on { "ni" } else { "" }.into())),
            ]),
        ));
        self.run(move |_, g| assert_eq!(g.session().composing(), on));
    }
    fn command(&mut self, id: &'static str) -> Result<super::super::Outcome, String> {
        self.run(move |s, g| super::super::run(&g, &s, id, true))
    }
    fn save(&mut self, stage: &str, expected: &str) {
        let io = self.io.clone();
        let file = self.file.clone();
        self.run(move |s, _| io.block_on(s.save_file(file, true, false)).unwrap());
        let disk = fs::read_to_string(&self.file).unwrap();
        eprintln!(
            "QUIET_MARK {}",
            serde_json::json!({"stage":stage,"disk":disk})
        );
        assert_eq!(disk, expected);
        let file = self.file.clone();
        self.run(move |s, _| {
            let copy = NativeView::open_file(&file).unwrap();
            assert_eq!(s.snapshot().unwrap().rope, copy.snapshot().unwrap().rope);
        });
    }
    fn undo(&mut self, undo: bool) {
        self.run(move |_, g| g.shell_history(undo).unwrap())
    }
}
impl Drop for Workbench {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
        if let Some(dir) = self.file.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}

#[test]
fn two_paragraphs_via_focused_keymap_and_command_keep_reference_bytes_and_one_undo() {
    let raw = "\u{feff}pre alpha &amp; [label][r] end\r\n\r\nbegin beta post\n\n[r]: <target.txt> 'Keep'\n";
    for (id, key, d) in [
        ("texzi.markdown.bold", "ctrl+b", "**"),
        ("texzi.markdown.italic", "ctrl+i", "*"),
        ("texzi.markdown.strikethrough", "ctrl+shift+s", "~~"),
    ] {
        let expected = raw
            .replace(
                "alpha &amp; [label][r] end",
                &format!("{d}alpha &amp; [label][r] end{d}"),
            )
            .replace("begin beta", &format!("{d}begin beta{d}"));
        let mut f = Workbench::open(raw);
        f.select("alpha", "beta", true);
        f.key(key);
        f.save(key, &expected);
        f.run(|s, g| {
            let sel = g.session().state().selection().clone();
            assert!(sel.anchor() > sel.head());
            assert_eq!(
                s.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap()),
                (1, 0)
            );
        });
        f.undo(true);
        f.save("undo", raw);
        f.undo(false);
        f.save("redo", &expected);
        f.command(id).unwrap();
        f.save("all-on-toggle-off", raw);
    }
}

#[test]
fn partial_marks_add_everywhere_before_removing_and_code_and_raw_blocks_stay_byte_exact() {
    let raw = "pre **aa**bb post\n\n~~~rust\r\nCODE\r\n~~~\n\n<raw>html</raw>\n\nlast end\n";
    let mut f = Workbench::open(raw);
    f.select("aa", "bb", false);
    f.key("ctrl+b");
    let partial = raw.replace("**aa**bb", "**aa**__bb__");
    f.save("mixed-one", &partial);
    f.undo(true);
    f.select("aa", "last", true);
    f.command("texzi.markdown.bold").unwrap();
    let all = raw
        .replace("**aa**bb post", "**aa**__bb post__")
        .replace("last end", "**last** end");
    f.save("mixed-multiple", &all);
    f.undo(true);
    f.save("undo", raw);
}

#[test]
fn inline_code_and_table_cells_use_independent_ranges_and_reject_lossy_code_over_link() {
    let raw = "one tail\r\n\r\n| col |\r\n| --- |\r\n| cell |\n\nnext last\n";
    let mut f = Workbench::open(raw);
    f.select("one", "last", false);
    f.key("ctrl+e");
    let after = raw
        .replace("one tail", "`one tail`")
        .replace("| col |", "| `col` |")
        .replace("| cell |", "| `cell` |")
        .replace("next last", "`next last`");
    f.save("code-including-table", &after);
    f.undo(true);
    f.save("undo", raw);
    let raw = "pre [linked](target) end\n\nlast\n";
    let mut f = Workbench::open(raw);
    f.select("linked", "last", false);
    assert!(f.command("texzi.markdown.inlineCode").is_err());
    f.save("unsupported-source", raw);
}

#[test]
fn reversed_link_form_targets_first_blocks_suffix_and_ime_commands_do_not_mutate() {
    let raw = "pre alpha end\r\n\r\nbegin beta post\n";
    let mut f = Workbench::open(raw);
    f.select("alpha", "beta", true);
    f.composition(true);
    f.key("ctrl+b");
    assert!(f.command("texzi.markdown.bold").is_err());
    f.composition(false);
    f.save("cancel-preedit-before-link", raw);
    f.run(|s, g| {
        assert_eq!(
            s.inspect(|store, view| store.history_depth(store.view(view).unwrap().doc).unwrap()),
            (0, 0)
        );
        let controls = ResourceControls::new(g, s);
        controls.begin(ResourceKind::Link).unwrap();
        assert_eq!(controls.text.get(), "alpha end");
        controls.url.set("target.txt".into());
        controls.apply().unwrap();
    });
    f.save(
        "link-first-block",
        "pre [alpha end](<target.txt>)\r\n\r\nbegin beta post\n",
    );
    f.undo(true);
    f.save("undo", raw);
}

#[test]
fn skipped_mark_scan_has_no_reference_or_removal_evidence_in_gfm() {
    let raw = concat!(
        "正文 &#91;x] &#42;&#42;word&#42;&#42; &#95; &#126; &#96; <strong>word</strong>\n\n",
        "https://example.test/path\n",
    );
    let ast = MarkdownFormat::default()
        .keep_bare_web_urls_as_text()
        .parse_mdast(raw, &markdown::ParseOptions::gfm())
        .unwrap();
    let mut refs = References::default();
    refs.visit(&ast, raw);
    assert!(refs.uses.is_empty() && refs.definitions.is_empty());
    for (kind, markers) in [
        ("bold", b"*_".as_slice()),
        ("italic", b"*_"),
        ("strike", b"~"),
        ("code", b"`"),
    ] {
        assert!(mark_source_ast(raw, markers).unwrap().is_none());
        let mut removable = Vec::new();
        super::tokens(&ast, kind, &(0..raw.len()), raw, &mut removable);
        assert!(removable.is_empty(), "{kind}");
    }
}

#[test]
fn mark_scan_keeps_distant_references_and_original_delimiters() {
    let raw = "alpha\n\n[other][r] ![pic][r]\n\n[r]: target.txt 'Keep'\n";
    let ast = mark_source_ast(raw, b"*_").unwrap().unwrap();
    let mut refs = References::default();
    refs.visit(&ast, raw);
    assert_eq!(refs.uses.len(), 2);
    assert_eq!(
        refs.definitions.get("r").copied(),
        Some("[r]: target.txt 'Keep'")
    );
    for (kind, markers, raw) in [
        ("bold", b"*_".as_slice(), "__alpha__"),
        ("italic", b"*_", "*alpha*"),
        ("strike", b"~", "~~alpha~~"),
        ("code", b"`", "``alpha``"),
    ] {
        let ast = mark_source_ast(raw, markers).unwrap().unwrap();
        let mut removable = Vec::new();
        super::tokens(&ast, kind, &(0..raw.len()), raw, &mut removable);
        let pad = (raw.len() - 5) / 2;
        assert_eq!(removable, [0..pad, pad + 5..raw.len()], "{kind}");
    }
}

#[test]
fn selected_commands_keep_reversed_anchors_bare_url_and_one_undo() {
    let raw = "alpha\n\nhttps://example.test/path\n";
    let check = |f: &mut Workbench, pad: usize, history: (usize, usize)| {
        f.run(move |_, gate| {
            let native = gate.selection_view();
            let snapshot = native.snapshot().unwrap();
            assert_eq!(snapshot.selections.ranges, [(pad + 5, pad)]);
            let state = gate.session().state();
            assert_eq!(
                (state.selection().anchor(), state.selection().head()),
                (6, 1)
            );
            native.inspect(|s, id| {
                assert_eq!(s.history_depth(s.view(id).unwrap().doc).unwrap(), history)
            });
        });
    };
    for (command, mark) in [
        ("texzi.markdown.bold", "**"),
        ("texzi.markdown.italic", "*"),
        ("texzi.markdown.strikethrough", "~~"),
        ("texzi.markdown.inlineCode", "`"),
    ] {
        let mut f = Workbench::open(raw);
        f.select("alpha", "alpha", true);
        check(&mut f, 0, (0, 0));
        f.command(command).unwrap();
        check(&mut f, mark.len(), (1, 0));
        f.save(
            command,
            &raw.replacen("alpha", &format!("{mark}alpha{mark}"), 1),
        );
        f.undo(true);
        check(&mut f, 0, (0, 1));
        f.save("undo", raw);
    }

    let authored = raw.replace("alpha", "__alpha__");
    let mut f = Workbench::open(&authored);
    f.select("alpha", "alpha", true);
    check(&mut f, 2, (0, 0));
    f.command("texzi.markdown.bold").unwrap();
    check(&mut f, 0, (1, 0));
    f.save("remove authored strong", raw);
    f.undo(true);
    check(&mut f, 2, (0, 1));
    f.save("undo restores underscores", &authored);
}

#[derive(Clone, Copy)]
enum AppliedChange {
    None,
    Reverse,
    AppendSelection,
}

fn check_applied_preview(change: AppliedChange) {
    let mut f = Workbench::open("alpha beta\n");
    f.select("alpha", "alpha", true);
    f.run(move |source, gate| {
        let session = gate.session();
        let state = session.state();
        let snapshot = source.snapshot().unwrap();
        let old = Projection::parse(state.schema(), snapshot.rope.to_string()).unwrap();
        let mut tr = transaction(&state, "bold").unwrap();
        let checked = super::super::preflight(&old, &tr).unwrap();
        let original = checked.doc.clone();
        let _ticket = gate
            .prepare_bold_preview(&state, &old, &mut tr, checked)
            .unwrap();
        let (next, mut applied) = state.apply_transaction(tr).unwrap();
        assert_eq!(applied.len(), 1);
        assert_eq!(
            (
                applied[0].selection().anchor(),
                applied[0].selection().head()
            ),
            (6, 1)
        );
        match change {
            AppliedChange::None => {}
            AppliedChange::Reverse => {
                applied[0].set_selection(TextSelection::create(next.doc(), 1, Some(6)));
                assert_eq!(
                    (
                        applied[0].selection().anchor(),
                        applied[0].selection().head()
                    ),
                    (1, 6)
                );
            }
            AppliedChange::AppendSelection => {
                // Model a plugin's selection-only append on the post-mark document.
                let mut extra = next.tr();
                extra.set_selection(TextSelection::create(next.doc(), 6, Some(6)));
                assert!(!extra.doc_changed());
                assert!(extra.doc().ptr_eq(next.doc()));
                applied.push(extra);
            }
        }
        assert_eq!(session.state().revision(), state.revision());
        assert_eq!(session.state().selection(), state.selection());
        assert!(applied[0].doc().ptr_eq(next.doc()));
        gate.with_visible_projection(snapshot.revision, |p| {
            let (edits, verified) = p
                .transaction_edits_with_projection(next.doc(), &applied)
                .unwrap();
            let result = verified.unwrap();
            // Fresh parses have equal contents but a distinct root allocation.
            assert_eq!(
                result.doc.ptr_eq(&original),
                matches!(change, AppliedChange::None)
            );
            assert_eq!(&result.doc, next.doc());
            assert_eq!(result.source, "**alpha** beta\n");
            let mut raw = p.source.clone();
            for (range, text) in edits.iter().rev() {
                raw.replace_range(range.clone(), text);
            }
            assert_eq!(raw, result.source);
        })
        .unwrap();
    });
}

#[test]
fn bold_preview_reparses_when_only_applied_direction_changes() {
    check_applied_preview(AppliedChange::None);
    check_applied_preview(AppliedChange::Reverse);
}

#[test]
fn bold_preview_reparses_with_appended_selection_only_transaction() {
    check_applied_preview(AppliedChange::None);
    check_applied_preview(AppliedChange::AppendSelection);
}

#[test]
fn bold_preview_belongs_only_to_the_original_synchronous_dispatch() {
    use crate::rich_owner::mark_preview::take;
    let mut f = Workbench::open("alpha beta\n");
    f.select("alpha", "alpha", true);
    f.run(|source, gate| {
        let session = gate.session();
        let state = session.state();
        let snapshot = source.snapshot().unwrap();
        let old = Projection::parse(state.schema(), snapshot.rope.to_string()).unwrap();
        let prepare = || {
            let mut tr = transaction(&state, "bold").unwrap();
            let result = super::super::preflight(&old, &tr).unwrap();
            let preview = gate
                .prepare_bold_preview(&state, &old, &mut tr, result)
                .unwrap();
            (tr, preview)
        };
        let raw = "**alpha** beta\n";
        let use_on_live = |tr: &Transaction, bytes: &str| {
            gate.with_visible_projection(snapshot.revision, |p| {
                take(p, tr.doc(), std::slice::from_ref(tr), bytes).is_some()
            })
            .unwrap()
        };
        let (tr, ticket) = prepare();
        drop(ticket);
        assert!(!use_on_live(&tr, raw));
        let (tr, _ticket) = prepare();
        assert!(!use_on_live(&tr, "__alpha__ beta\n"));
        let (tr, _ticket) = prepare();
        assert!(take(&old, tr.doc(), std::slice::from_ref(&tr), raw).is_none());
        let (tr, _ticket) = prepare();
        assert!(use_on_live(&tr, raw));
        assert!(!use_on_live(&tr, raw));
        let (tr, _ticket) = prepare();
        let mut change = state.tr();
        change.set_selection(TextSelection::create(state.doc(), 1, Some(6)));
        session.dispatch(change).unwrap();
        assert!(!use_on_live(&tr, raw));
    });
    f.command("texzi.markdown.bold").unwrap();
    f.save("fresh", "**alpha** beta\n");
    f.undo(true);
    f.save("undo", "alpha beta\n");
}
