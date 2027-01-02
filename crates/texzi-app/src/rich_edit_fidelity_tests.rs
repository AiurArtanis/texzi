//! Runs the mounted Windows keymap and input sink against the real Store.
#[path = "rich_edit_fidelity_tests/divider_paint.rs"]
mod divider_paint;
#[path = "rich_edit_fidelity_tests/mapped_edits.rs"]
mod mapped_edits;
#[path = "rich_edit_fidelity_tests/source_states.rs"]
mod source_states;

use super::*;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, PasteEvent, PayloadValue,
    PressEvent, ROOT_ID, ViewKind,
    element::{Environment, JsEvent, Root},
    keymap::Keystroke,
    platform::Os,
};
use std::{cell::RefCell, fs, path::PathBuf, sync::Arc, time::SystemTime};

type OwnerAction = Box<dyn FnOnce(&NativeView, &NativeView, &ModeGate)>;
thread_local! {
    static FILE: RefCell<PathBuf> = RefCell::default();
    static ACTION: RefCell<Option<OwnerAction>> = RefCell::default();
}

#[component]
fn Workbench() -> impl IntoElement {
    let source = FILE.with(|file| NativeView::open_file(&file.borrow()).unwrap());
    let rich = source.sibling().unwrap();
    let gate = ModeGate::new(source.clone(), rich.clone());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let active = gate.clone();
    let rich_mode = gate.rich_mode;
    let editor = view().size_full().child(when(
        move || rich_mode.get(),
        move || {
            nsh_base::rich_editor::view::rich_editor()
                .editor(active.session())
                .classes(crate::app::rich_classes())
                .size_full()
        },
    ));
    on_key("f7", move |_| {
        ACTION.with(|action| action.take().unwrap()(&source, &rich, &gate));
    });
    editor
}

struct Workpad {
    core: Core<ApproxTextEngine>,
    path: PathBuf,
    input: Option<NodeId>,
    content: Option<NodeId>,
    mouse_up: bool,
    press_up: bool,
    keys: Option<Arc<nsh_core::keymap::Keymap>>,
    sink: String,
    count: u32,
    fills: Option<std::collections::HashMap<NodeId, nsh_core::Color>>,
}

#[derive(Debug, PartialEq, Eq)]
struct Sample {
    raw: String,
    blocks: Vec<(String, String)>,
    guard: String,
    selection: (usize, usize),
    source_selection: Vec<(usize, usize)>,
    revision: u64,
    dirty: bool,
    history: (usize, usize),
}

impl Workpad {
    fn new(raw: &str) -> Self {
        Self::with_palette(raw, None)
    }

    fn with_palette(raw: &str, palette: Option<(crate::origami::PaletteId, bool)>) -> Self {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("texzi-fidelity-{}-{stamp}.md", std::process::id()));
        fs::write(&path, raw.as_bytes()).unwrap();
        FILE.with(|file| file.replace(path.clone()));
        let size = Size::new(px(640.), px(450.));
        let mut core = Core::new(ApproxTextEngine, size);
        let mut env = Environment::default();
        env.os = Os::Windows;
        env.window = size;
        if let Some((id, dark)) = palette {
            env.dark = dark;
            core.set_class_environment(nsh_core::tailwind::ClassEnvironment {
                dark,
                ..Default::default()
            });
            core.set_tokens(crate::origami::palette_tokens(id).clone());
        }
        core.set_environment(env);
        core.mount_root(&Root::new::<Workbench>(|| ()));
        let mut pad = Self {
            core,
            path,
            input: None,
            content: None,
            mouse_up: false,
            press_up: false,
            keys: None,
            sink: String::new(),
            count: 0,
            fills: palette.map(|_| Default::default()),
        };
        pad.drain();
        assert!(pad.core.component_event(
            pad.input.unwrap(),
            EventKind::Focus,
            &EventPayload::None
        ));
        pad.drain();
        pad
    }

    fn drain(&mut self) {
        for _ in 0..8 {
            self.core.run_component_tasks();
            if let Some(batch) = self.core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewStyle { id, style } => {
                            if let Some(fills) = &mut self.fills {
                                fills.insert(id, style.background_color);
                            }
                        }
                        MountItem::Delete { id } => {
                            if let Some(fills) = &mut self.fills {
                                fills.remove(&id);
                            }
                        }
                        MountItem::Keymap(map) => self.keys = Some(map),
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => self.input = Some(id),
                        MountItem::InputValue { id, text, .. } if self.input == Some(id) => {
                            self.sink = text.to_string()
                        }
                        MountItem::Events { id, events }
                            if events.contains(EventKind::PressDown)
                                && events.contains(EventKind::TextDrop) =>
                        {
                            self.content = Some(id);
                            self.mouse_up = events.contains(EventKind::MouseUp);
                            self.press_up = events.contains(EventKind::PressUp);
                        }
                        _ => {}
                    }
                }
            }
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(id, kind, p) => {
                        self.core.component_event(id, kind, &p);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => self.core.component_layout(host, id, &listener, frame),
                    _ => {}
                }
            }
        }
    }

    fn key(&mut self, name: &str) {
        let stroke = Keystroke::parse_with(name, false).unwrap();
        let cmd = self
            .keys
            .as_ref()
            .unwrap()
            .find(stroke, true, false)
            .fired()
            .unwrap();
        assert!(self.core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(cmd as f64))
        ));
        self.drain();
    }

    fn owner<T: 'static>(
        &mut self,
        callback: impl FnOnce(&NativeView, &NativeView, &ModeGate) -> T + 'static,
    ) -> T {
        let result = Rc::new(RefCell::new(None));
        let out = result.clone();
        ACTION.with(|slot| {
            slot.replace(Some(Box::new(move |s, r, g| {
                *out.borrow_mut() = Some(callback(s, r, g));
            })))
        });
        self.key("f7");
        result.take().unwrap()
    }

    fn sample(&mut self, event: &str) -> Sample {
        let actual = self.owner(|s, r, g| {
            let state = g.session().state();
            let body = exact(s);
            Sample {
                raw: String::from_utf8(body.bytes).unwrap(),
                blocks: state
                    .doc()
                    .content()
                    .iter()
                    .map(|b| (b.ty().name().to_owned(), b.text_content()))
                    .collect(),
                guard: g.status.get(),
                selection: (state.selection().anchor(), state.selection().head()),
                source_selection: r.snapshot().unwrap().selections.ranges,
                revision: s.snapshot().unwrap().revision,
                dirty: body.dirty,
                history: depth(s),
            }
        });
        eprintln!("{event} {actual:?}");
        actual
    }

    fn select(&mut self, anchor: usize, head: usize) {
        self.owner(move |_, _, g| {
            let state = g.session().state();
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), anchor, Some(head)));
            g.session().dispatch(tr).unwrap();
            assert!(g.status.get().is_empty(), "{}", g.status.get());
        });
    }

    fn save_and_reopen(&mut self) -> Vec<u8> {
        let path = self.path.clone();
        self.owner(move |s, _, _| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(s.save_file(path.clone(), true, false))
                .unwrap();
            let disk = fs::read(&path).unwrap();
            let reopened = NativeView::open_file(&path).unwrap();
            let encoded = reopened.inspect(|store, view| {
                let doc = store.view(view).unwrap().doc;
                let snapshot = store.snapshot(doc).unwrap();
                let format = snapshot.body.profile.file_format.unwrap();
                texzi_document::files::encode_body(&snapshot.body, format).unwrap()
            });
            assert_eq!(encoded, disk);
            assert!(!exact(s).dirty);
            disk
        })
    }

    fn cycle_views(&mut self) {
        let before = self.sample("before view switch");
        self.owner(|_, _, g| {
            g.to_source();
            assert!(!g.rich_mode.get() && g.status.get().is_empty());
        });
        self.owner(|_, _, g| {
            g.to_rich();
            assert!(g.rich_mode.get() && g.status.get().is_empty());
        });
        self.sink.clear();
        assert!(self.core.component_event(
            self.input.unwrap(),
            EventKind::Focus,
            &EventPayload::None
        ));
        self.drain();
        assert_eq!(self.sample("after view switch"), before);
    }

    fn type_chars(&mut self, text: &str) {
        for c in text.chars() {
            self.sink.push(c);
            self.count += 1;
            assert!(self.core.component_event(
                self.input.unwrap(),
                EventKind::ChangeText,
                &EventPayload::Text {
                    text: self.sink.clone(),
                    count: self.count
                }
            ));
            self.drain();
            assert!(self.sample(&format!("type {c:?}")).guard.is_empty());
        }
    }

    fn paste_plain(&mut self, text: &str) {
        let id = crate::quiet_input_tests::clipboard::read_plain(
            &mut self.core,
            self.keys.as_ref().unwrap(),
        );
        assert!(self.core.component_event(
            ROOT_ID,
            EventKind::Clipboard,
            &EventPayload::Map(vec![
                ("id", PayloadValue::Number(id as f64)),
                ("has", PayloadValue::Bool(true)),
                ("text", PayloadValue::Str(text.to_owned())),
            ])
        ));
        self.drain();
    }
    fn paste(&mut self, text: &str) {
        assert!(self.core.component_event(
            self.input.unwrap(),
            EventKind::Paste,
            &EventPayload::Paste(Box::new(PasteEvent::new(text)))
        ));
        self.drain();
    }

    fn commit_ime(&mut self, preedit: &str, word: &str) {
        let before = self.sample("before composition");
        let original_sink = self.sink.clone();
        self.composition(true, preedit);
        self.count += 1;
        let held = EventPayload::Text {
            text: format!("{original_sink}{preedit}"),
            count: self.count,
        };
        assert!(
            self.core
                .component_event(self.input.unwrap(), EventKind::ChangeText, &held)
        );
        self.drain();
        let composing = self.sample("preedit");
        assert_eq!(composing, before);
        self.count += 1;
        let commit = EventPayload::Text {
            text: format!("{original_sink}{word}"),
            count: self.count,
        };
        assert!(
            self.core
                .component_event(self.input.unwrap(), EventKind::ChangeText, &commit)
        );
        self.drain();
        self.composition(false, "");
    }

    fn composition(&mut self, active: bool, text: &str) {
        let event = EventPayload::Map(vec![
            ("composing", PayloadValue::Bool(active)),
            ("text", PayloadValue::Str(text.to_owned())),
        ]);
        assert!(self.core.component_event(
            self.input.unwrap(),
            EventKind::CompositionChange,
            &event
        ));
        self.drain();
    }

    fn click(&mut self, pos: usize, count: u32) {
        let (at, page) = self.owner(move |_, _, g| {
            let session = g.session();
            let center = |b: Bounds<Points>| {
                Point::new(b.origin.x + px(0.2), b.origin.y + b.size.height * 0.5)
            };
            (
                center(session.coords_at_pos(pos).unwrap()),
                center(session.page_coords_at_pos(pos).unwrap()),
            )
        });
        let event = PressEvent {
            position: at,
            page_position: page,
            clicks: count,
            ..Default::default()
        };
        let content = self.content.expect("mounted rich content listener");
        assert!(self.core.component_event(
            content,
            EventKind::PressDown,
            &EventPayload::Press(event)
        ));
        self.drain();
        if self.mouse_up {
            let release = nsh_core::MouseEvent::released(
                at,
                page,
                Default::default(),
                nsh_core::MouseButton::Left,
            );
            assert!(self.core.component_event(
                content,
                EventKind::MouseUp,
                &EventPayload::Mouse(release)
            ));
            self.drain();
        }
        if self.press_up {
            assert!(self.core.component_event(
                content,
                EventKind::PressUp,
                &EventPayload::Press(event)
            ));
            self.drain();
        }
    }
}

impl Drop for Workpad {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[test]
fn h01_typed_adjacent_heading_backspace() {
    let mut pad = Workpad::new("");
    pad.type_chars("# H1标题");
    pad.key("enter");
    pad.sample("enter");
    pad.type_chars("## H2标题");
    pad.key("home");
    let before = pad.sample("home");
    assert_eq!(before.selection, (7, 7));
    assert_eq!(before.source_selection, [(15, 15)]);
    assert_eq!(before.raw, "# H1标题\r\n\r\n## H2标题");
    let on_disk = pad.save_and_reopen();
    assert_eq!(on_disk, before.raw.as_bytes());
    pad.key("backspace");
    let after = pad.sample("backspace");
    assert!(after.guard.is_empty(), "{}", after.guard);
    assert_eq!(after.raw, "# H1标题H2标题");
    assert_eq!(after.selection, (5, 5));
    assert_eq!(after.source_selection, [(10, 10)]);
    assert_eq!(after.history.0, before.history.0 + 1);
    let mut reopened = Workpad::new(std::str::from_utf8(&on_disk).unwrap());
    reopened.cycle_views();
    reopened.click(7, 1);
    reopened.key("backspace");
    assert_eq!(reopened.sample("reopened/click/backspace").raw, after.raw);
}

#[test]
fn e01_typed_heading_contains_literal_space() {
    let mut pad = Workpad::new("");
    pad.type_chars("## H2 标题");
    let typed = pad.sample("end");
    pad.cycle_views();
    assert_eq!(pad.save_and_reopen(), "## H2 标题".as_bytes());
    assert_eq!(typed.raw, "## H2 标题");
}

#[test]
fn h01_join_preserves_author_entity_and_neighbor() {
    let raw = "# H1标题 ###\r\n\r\n## H2&#32;标题\r\n\r\n余 &amp; \\*留\\*\r\n";
    let mut pad = Workpad::new(raw);
    pad.click(7, 1);
    let before = pad.sample("second heading start");
    assert_eq!(before.selection, (7, 7));
    pad.key("backspace");
    let joined = pad.sample("join with authored entity");
    assert!(joined.guard.is_empty(), "{}", joined.guard);
    assert_eq!(
        joined.raw,
        "# H1标题H2&#32;标题 ###\r\n\r\n余 &amp; \\*留\\*\r\n"
    );
    assert_eq!(joined.selection, (5, 5));
    pad.owner(|_, _, g| g.shell_history(true).unwrap());
    let undo = pad.sample("undo join");
    assert_eq!(undo.raw, raw);
    assert_eq!(undo.source_selection, before.source_selection);
}

#[test]
fn e02_typing_only_disambiguates_spaces_written_by_this_editor() {
    let mut pad = Workpad::new("## 作者&#32;\n\nA &amp; B &#32; C &nbsp; D\n");
    pad.select(4, 4);
    pad.type_chars("新  文\u{3000}A\u{a0}B");
    let middle = pad.sample("double ASCII, ideographic and NBSP");
    assert_eq!(
        middle.raw,
        "## 作者&#32;新  文\u{3000}A\u{a0}B\n\nA &amp; B &#32; C &nbsp; D\n"
    );
    let before = pad.save_and_reopen();
    pad.paste(" 尾\t字");
    assert_eq!(
        pad.sample("plain paste").raw,
        "## 作者&#32;新  文\u{3000}A\u{a0}B 尾\t字\n\nA &amp; B &#32; C &nbsp; D\n"
    );
    pad.owner(|_, _, g| g.shell_history(true).unwrap());
    assert_eq!(pad.save_and_reopen(), before);
    pad.owner(|_, _, g| g.shell_history(false).unwrap());
    assert_eq!(
        pad.save_and_reopen(),
        "## 作者&#32;新  文\u{3000}A\u{a0}B 尾\t字\n\nA &amp; B &#32; C &nbsp; D\n".as_bytes()
    );
}

#[test]
fn heading_space_ime_commits_once_and_restores_exact_history() {
    let mut pad = Workpad::new("## H2");
    pad.key("end");
    pad.type_chars(" ");
    let leading = pad.sample("pending trailing space");
    assert_eq!(leading.blocks, [("heading".to_owned(), "H2 ".to_owned())]);
    pad.commit_ime("biao", "标题");
    let result = pad.sample("committed");
    assert_eq!(result.raw, "## H2 标题");
    assert_eq!(result.revision, leading.revision + 1);
    assert_eq!(result.history, (leading.history.0 + 1, 0));
    pad.owner(|_, _, g| g.shell_history(true).unwrap());
    let undo = pad.sample("undo commit");
    assert_eq!(undo.raw, leading.raw);
    assert_eq!(undo.source_selection, leading.source_selection);
    pad.owner(|_, _, g| g.shell_history(false).unwrap());
    assert_eq!(pad.save_and_reopen(), result.raw.as_bytes());
}

#[test]
fn e02_undo_then_branch_preserves_only_the_generated_space() {
    for authored in [true, false] {
        let original = if authored { "## H2&#32;" } else { "## H2" };
        let mut pad = Workpad::new(original);
        pad.key("end");
        if !authored {
            pad.type_chars(" ");
        }
        let before = pad.sample("before first IME commit");
        assert_eq!(before.raw, "## H2&#32;");
        pad.commit_ime("biaoti", "标题");
        pad.owner(|_, _, gate| gate.shell_history(true).unwrap());
        let undone = pad.sample("undo before different input");
        assert_eq!(undone.raw, before.raw);
        assert_eq!(undone.source_selection, before.source_selection);
        assert_eq!(undone.history.1, 1);
        pad.commit_ime("xin", "新");
        let branch = pad.sample("new branch");
        let expected = if authored {
            "## H2&#32;新"
        } else {
            "## H2 新"
        };
        assert_eq!(branch.raw, expected);
        assert_eq!(branch.history, (before.history.0 + 1, 0));
        assert_eq!(pad.save_and_reopen(), expected.as_bytes());
    }
}

#[test]
fn e02_transient_space_survives_view_switch_but_reopen_preserves_disk_spelling() {
    let mut pad = Workpad::new("## H2");
    pad.key("end");
    pad.type_chars(" ");
    let bytes = pad.save_and_reopen();
    assert_eq!(bytes, b"## H2&#32;");
    pad.cycle_views();
    pad.type_chars("新");
    assert_eq!(pad.save_and_reopen(), "## H2 新".as_bytes());
    let mut reopened = Workpad::new(std::str::from_utf8(&bytes).unwrap());
    reopened.key("end");
    reopened.type_chars("新");
    assert_eq!(reopened.save_and_reopen(), "## H2&#32;新".as_bytes());
}

#[test]
fn e02_live_sibling_refresh_uses_the_same_document_space() {
    let mut pad = Workpad::new("## H2");
    let sibling = pad.owner(|source, _, _| {
        let source = source.sibling_source().unwrap();
        let rich = source.sibling().unwrap();
        let gate = ModeGate::new(source, rich);
        gate.to_rich();
        assert!(gate.rich_mode.get());
        gate
    });
    pad.key("end");
    pad.type_chars(" ");
    pad.owner(move |_, _, _| {
        let session = sibling.session();
        let state = session.state();
        assert_eq!(state.doc().child(0).text_content(), "H2 ");
        let end = 1 + state.doc().child(0).content().size();
        let mut select = state.tr();
        select.set_selection(TextSelection::create(state.doc(), end, Some(end)));
        session.dispatch(select).unwrap();
        let mut type_word = session.state().tr();
        type_word.insert_text("新", None, None);
        session.dispatch(type_word).unwrap();
        assert!(sibling.status.get().is_empty());
    });
    assert_eq!(pad.save_and_reopen(), "## H2 新".as_bytes());
}

#[test]
fn e02_source_retyping_the_same_spelling_does_not_reclaim_a_generated_token() {
    let mut pad = Workpad::new("## H2");
    pad.key("end");
    pad.type_chars(" ");
    pad.owner(|native, _, _| {
        // Both source edits precede the next rich refresh; the rich projection
        // will see identical final bytes paired with a different Store token.
        for text in ["## author", "## H2&#32;"] {
            let s = native.snapshot().unwrap();
            native
                .edit(
                    s.revision,
                    s.view_epoch,
                    vec![(0..s.rope.len_bytes(), text.into())],
                    nsh_base::editor::ExternalSelections {
                        primary: 0,
                        ranges: vec![(text.len(), text.len())],
                    },
                    nsh_base::editor::ExternalEditKind::Other,
                )
                .unwrap();
        }
        native.notify();
    });
    pad.key("end");
    pad.type_chars("新");
    assert_eq!(pad.save_and_reopen(), "## H2&#32;新".as_bytes());
}

#[test]
fn e02_paste_with_interior_and_trailing_ascii_spaces() {
    // #60: the blank is in the source as it is, and the caret is behind it. The
    // workbench shows it there. The rendered heading ends with its last letter.
    for (live, text, caret) in [(true, "H2 甲 乙 ", 8), (false, "H2 甲 乙", 7)] {
        let mut pad = Workpad::new("## H2");
        pad.owner(move |_, _, gate| gate.set_live_source(live));
        pad.key("end");
        pad.paste(" 甲 乙 ");
        let shown = pad.sample("pasted heading with pending tail");
        assert_eq!(shown.raw, "## H2 甲 乙 ");
        assert_eq!(shown.blocks, [("heading".to_owned(), text.to_owned())]);
        assert_eq!(shown.selection, (caret, caret));
        assert_eq!(shown.source_selection, [(14, 14)]);
        assert_eq!(shown.history, (1, 0));
        pad.type_chars("新");
        let shown = pad.sample("text behind the tail");
        assert_eq!(shown.blocks[0].1, "H2 甲 乙 新");
        assert_eq!(pad.save_and_reopen(), "## H2 甲 乙 新".as_bytes());
    }
}

#[test]
fn e02_replacing_a_heading_selection_then_continuing() {
    let mut pad = Workpad::new("## H2旧");
    pad.select(3, 4);
    pad.paste(" ");
    pad.type_chars("新");
    assert_eq!(pad.save_and_reopen(), "## H2 新".as_bytes());
}

#[test]
fn heading_paste_keeps_internal_spaces_and_leading_space_semantics() {
    let mut pad = Workpad::new("");
    pad.paste("## H2 标题");
    let rich = pad.sample("ordinary Markdown paste");
    assert!(rich.guard.is_empty());
    assert_eq!(rich.blocks, [("heading".to_owned(), "H2 标题".to_owned())]);
    assert_eq!(pad.save_and_reopen(), "## H2 标题".as_bytes());
    let mut pad = Workpad::new("");
    pad.paste_plain("## H2 标题");
    let pasted = pad.sample("whole string as explicit plain text");
    assert!(pasted.guard.is_empty());
    assert_eq!(
        pasted.blocks,
        [("paragraph".to_owned(), "## H2 标题".to_owned())]
    );
    assert_eq!(pad.save_and_reopen(), r"\#\# H2 标题".as_bytes());
    let mut pad = Workpad::new("");
    pad.type_chars("## ");
    pad.paste("H2 标题");
    assert_eq!(pad.save_and_reopen(), "## H2 标题".as_bytes());
    pad.select(1, 1);
    pad.type_chars(" ");
    let edge = pad.sample("leading visible space");
    assert_eq!(edge.blocks, [("heading".to_owned(), " H2 标题".to_owned())]);
    pad.type_chars("前");
    let still_needed = pad.sample("retained leading space");
    assert_eq!(
        still_needed.blocks,
        [("heading".to_owned(), " 前H2 标题".to_owned())]
    );
    assert_eq!(pad.save_and_reopen(), still_needed.raw.as_bytes());
}

#[test]
fn i01_code_clicks_are_selection_only_then_replace() {
    let raw = "` 代码块 `";
    let mut pad = Workpad::new(raw);
    let initial = pad.sample("opened");
    for clicks in [1, 2, 3, 1, 2] {
        pad.click(2, clicks);
        let s = pad.sample(&format!("click {clicks}"));
        assert_eq!(s.raw, raw);
        assert_eq!(
            (s.revision, s.history, s.dirty),
            (initial.revision, initial.history, false)
        );
        assert!(s.guard.is_empty(), "{}", s.guard);
        if clicks == 2 {
            assert_eq!(s.selection, (2, 3));
            assert_eq!(s.source_selection, [(5, 8)]);
        } else if clicks == 3 {
            assert_eq!(s.selection, (1, 4));
            assert_eq!(s.source_selection, [(2, 11)]);
        }
    }
    pad.paste("新");
    let edited = pad.sample("replace");
    assert!(edited.guard.is_empty() && edited.dirty);
    assert_eq!(edited.raw, "` 代新块 `");
    assert_eq!(edited.history, (1, 0));
    pad.owner(|_, _, g| g.shell_history(true).unwrap());
    let undone = pad.sample("undo");
    assert_eq!(undone.raw, raw);
    assert!(!undone.dirty);
    assert_eq!(pad.save_and_reopen(), raw.as_bytes());
    pad.click(2, 3);
    pad.key("delete");
    let deleted = pad.sample("delete triple-click selection");
    assert!(deleted.guard.is_empty() && deleted.dirty);
    assert_eq!(deleted.raw, "");
    assert_eq!(deleted.history, (1, 0));
    pad.owner(|_, _, g| g.shell_history(true).unwrap());
    assert_eq!(pad.save_and_reopen(), raw.as_bytes());
}

#[test]
fn h03_heading_seam_preserves_eol_eof_entities_and_both_key_directions() {
    for (eol, gap, key, suffix) in [
        ("\n", "\n", "backspace", ""),
        ("\r\n", "\r\n", "delete", "\r\n"),
        ("\n", "\n\n", "delete", "\n\n邻 \\*x\\*"),
        ("\r\n", "\r\n\r\n", "backspace", "\r\n邻 &amp;\r\n"),
    ] {
        let raw = format!("\u{feff}### A&amp;{gap}###### B&#32;C{suffix}");
        let mut pad = Workpad::new(&raw);
        let pos = if key == "backspace" { 5 } else { 3 };
        pad.select(pos, pos);
        pad.key(key);
        let joined = pad.sample("seam");
        assert!(joined.guard.is_empty(), "{eol:?} {key} {}", joined.guard);
        let expected = format!("\u{feff}### A&amp;B&#32;C{suffix}");
        assert_eq!(pad.save_and_reopen(), expected.as_bytes());
        assert_eq!(joined.selection, (3, 3));
        pad.owner(|_, _, g| g.shell_history(true).unwrap());
        assert_eq!(pad.save_and_reopen(), raw.as_bytes());
    }
}
