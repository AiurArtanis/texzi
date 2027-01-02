//! Two mounted RichEditors share one real Store and retain their own geometry.
//! All native-looking events go through Core. No desktop window or IME is used.
use crate::{editor_owner::NativeView, rich_owner::ModeGate, rich_projection::Projection};
use nsh_base::{
    editor::ExternalDocument,
    rich_editor::{
        state::TextSelection,
        view::{EditorSession, RichEditorBlockMenu, rich_editor},
    },
};
use nsh_core::{
    Command, Core, EventKind, EventPayload, MountItem, PayloadValue, PressEvent, ROOT_ID, Size,
    ViewKind,
    element::{Environment, JsEvent, Root},
    geometry::{point, px},
    keymap::{Keymap, Keystroke},
    platform::Os,
    prelude::*,
};
use nsh_platform_windows::DWriteTextEngine;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

mod composing;
mod drag_readonly;
mod multi_input;
mod table_group_move;
mod wiki_picture_tests;
mod wiki_transfer;

/// The line that shows where a dragged row or column goes.
const DROP_INK: nsh_core::Color = nsh_core::Color(0x13abcdff);

type Sources = (Rc<NativeView>, [Rc<ModeGate>; 2]);
type Action = Box<dyn FnOnce(&Sources)>;
thread_local! {
    static WORKBENCH_COLUMN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LEADING_FOLD_GUTTER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static GRIPS:std::cell::Cell<bool> = const {std::cell::Cell::new(false)};
    static MENUS:RefCell<Vec<RichEditorBlockMenu>>=const {RefCell::new(Vec::new())};
    static PATH:RefCell<PathBuf>=RefCell::default();
    static ACTION:RefCell<Option<Action>>=RefCell::default();
}

#[component]
fn FoldWorkbench() -> impl IntoElement {
    let native = PATH.with(|path| NativeView::open_file(&path.borrow()).unwrap());
    let fixtures = wiki_picture_tests::paths();
    let right = fixtures.as_ref().map_or_else(
        || native.sibling_source().unwrap(),
        |(_, other)| NativeView::open_file(other).unwrap(),
    );
    let gate = |view: &Rc<NativeView>, path: Option<&PathBuf>| match path {
        Some(path) => ModeGate::new_with_document_path(
            view.clone(),
            view.sibling().unwrap(),
            signal(Some(path.clone())),
        ),
        None => ModeGate::new(view.clone(), view.sibling().unwrap()),
    };
    let a = gate(&native, fixtures.as_ref().map(|pair| &pair.0));
    let b = gate(&right, fixtures.as_ref().map(|pair| &pair.1));
    a.to_rich();
    b.to_rich();
    if let Some((left, right)) = fixtures {
        crate::rich_images::install(&a.session(), Some(left));
        crate::rich_images::install(&b.session(), Some(right));
    }
    let pane = |g: &Rc<ModeGate>, label: &'static str| {
        let mut styles = nsh_base::rich_editor::view::RichEditorStyles::default();
        let height = nsh_core::StyleKey::Height;
        styles.root = Some(
            nsh_core::element::Style::from_decls([nsh_core::StyleDecl::Set(
                height,
                height.number_value(500.).unwrap(),
            )])
            .into(),
        );
        let ink = nsh_core::PropertyValue::Color(Some(DROP_INK));
        let ink =
            nsh_core::element::Style::default().with(nsh_core::StyleKey::BackgroundColor, ink);
        styles.table_drop_indicator = Some(ink.into());
        view().label(label).flex_1().min_w(px(0.)).child(
            rich_editor()
                .classes(|| {
                    if WORKBENCH_COLUMN.get() {
                        crate::app::rich_classes_with_inset(
                            crate::origami::font_size("richBody"),
                            "",
                            false,
                        )
                    } else {
                        Default::default()
                    }
                })
                .content_padding(|| {
                    WORKBENCH_COLUMN.get().then(|| nsh_core::EdgeInsets {
                        left: px(16.),
                        right: px(16.),
                        top: px(16.),
                        bottom: px(32.),
                    })
                })
                .outline_folding(true)
                .leading_block_gutter(
                    label == "fold-left" && LEADING_FOLD_GUTTER.with(std::cell::Cell::get),
                )
                .source_line_count(14)
                .block_drag_handles(GRIPS.with(std::cell::Cell::get))
                .on_block_menu_request(|request: &RichEditorBlockMenu| {
                    MENUS.with_borrow_mut(|entries| entries.push(*request))
                })
                .styles(styles)
                .editor(g.session()),
        )
    };
    let row = view()
        .size_full()
        .flex_row()
        .child(pane(&a, "fold-left"))
        .child(pane(&b, "fold-right"));
    let docs = (native, [a, b]);
    row.child(view().label("fold harness").on_press(move |_: &()| {
        let op = ACTION.with(|slot| slot.take().unwrap());
        op(&docs);
    }))
}

struct Mounted {
    file: PathBuf,
    receipt: Option<PathBuf>,
    saves: usize,
    rt: Rc<tokio::runtime::Runtime>,
    core: Core<DWriteTextEngine>,
    labels: BTreeMap<u32, String>,
    cursors: BTreeMap<u32, Cursor>,
    focus_requests: Vec<u32>,
    live_text: BTreeSet<u32>,
    peak_text: usize,
    multi_boxes: BTreeMap<u32, String>,
    drop_lines: BTreeSet<u32>,
    parents: BTreeMap<u32, u32>,
    inputs: Vec<u32>,
    content: BTreeSet<u32>,
    last_clip: Option<(String, String)>,
    keys: Option<Arc<Keymap>>,
}
impl Drop for Mounted {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
    }
}
impl Mounted {
    fn start(disk: &str, rt: Rc<tokio::runtime::Runtime>) -> Self {
        let file = if let Some((file, _)) = wiki_picture_tests::paths() {
            fs::write(&file, disk).unwrap();
            file
        } else {
            use std::{
                io::Write,
                sync::atomic::{AtomicU64, Ordering},
            };
            // Multiple mounted fixtures can observe the same Windows clock tick.
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let file = std::env::temp_dir().join(format!(
                    "texzi-fold-{}-{}.md",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed),
                ));
                match fs::File::create_new(&file) {
                    Ok(mut output) => {
                        output.write_all(disk.as_bytes()).unwrap();
                        break file;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("cannot create fold fixture: {error}"),
                }
            }
        };
        let receipt = std::env::var_os("TEXZI_OUTLINE_RECEIPTS").map(|root| {
            let thread = std::thread::current();
            let case = thread.name().unwrap().rsplit("::").next().unwrap();
            let dir = PathBuf::from(root).join(case);
            fs::create_dir_all(&dir).unwrap();
            let dir = if GRIPS.with(std::cell::Cell::get)
                || thread
                    .name()
                    .is_some_and(|id| id.contains("::multi_input::"))
            {
                (1..)
                    .map(|i| dir.join(format!("sample-{i:02}")))
                    .find(|path| match fs::create_dir(path) {
                        Ok(()) => true,
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
                        Err(e) => panic!("cannot preserve fixture: {e}"),
                    })
                    .unwrap()
            } else {
                dir
            };
            fs::copy(&file, dir.join("00-opening.md")).unwrap();
            dir
        });
        PATH.with(|p| *p.borrow_mut() = file.clone());
        let mut core = Core::new(DWriteTextEngine::default(), Size::new(px(1000.), px(600.)));
        let mut env = Environment::default();
        env.os = Os::Windows;
        env.clipboard_write_result = true;
        core.set_environment(env);
        core.set_task_runtime(rt.handle().clone());
        let root = Root::new::<FoldWorkbench>(|| ());
        if WORKBENCH_COLUMN.get() {
            core.mount_root(&root.tokens(crate::origami::initial_tokens()));
        } else {
            core.mount_root(&root);
        }
        let mut this = Self {
            file,
            receipt,
            saves: 0,
            rt,
            core,
            labels: Default::default(),
            cursors: Default::default(),
            focus_requests: Vec::new(),
            live_text: Default::default(),
            peak_text: 0,
            multi_boxes: Default::default(),
            drop_lines: Default::default(),
            parents: Default::default(),
            inputs: vec![],
            content: BTreeSet::new(),
            last_clip: None,
            keys: None,
        };
        this.settle();
        assert_eq!(this.inputs.len(), 2);
        let sink = this.left_sink();
        this.event(sink, EventKind::Focus, EventPayload::None);
        this
    }
    fn settle(&mut self) {
        for _ in 0..12 {
            self.core.run_component_tasks();
            if let Some(batch) = self.core.commit() {
                let mut pictures = Vec::new();
                for item in batch.items {
                    match item {
                        MountItem::Image {
                            id,
                            source: Some(source),
                            ..
                        } if wiki_picture_tests::paths().is_some() => {
                            pictures.push((id, source));
                        }
                        MountItem::ViewProps { id, props } => {
                            self.multi_boxes.remove(&id);
                            if let Some(test) = props.test_id.as_deref()
                                && matches!(
                                    test,
                                    "rich-editor-multi-caret" | "rich-editor-extra-selection"
                                )
                            {
                                self.multi_boxes.insert(id, test.to_string());
                            }
                            if let Some(label) = props.accessibility.label {
                                self.labels.insert(id, label.to_string());
                            } else {
                                self.labels.remove(&id);
                            }
                        }
                        MountItem::AccessibilityLabel { id, label } => {
                            if let Some(label) = label {
                                self.labels.insert(id, label.to_string());
                            } else {
                                self.labels.remove(&id);
                            }
                        }
                        MountItem::Events { id, events } => {
                            if events.contains(EventKind::MouseMove)
                                && events.contains(EventKind::TextDrop)
                            {
                                self.content.insert(id);
                            } else {
                                self.content.remove(&id);
                            }
                        }
                        MountItem::Insert { parent, child, .. } => {
                            self.parents.insert(child, parent);
                        }
                        MountItem::Remove { id } => {
                            self.parents.remove(&id);
                            self.drop_lines.remove(&id);
                        }
                        MountItem::Delete { id } => {
                            self.parents.remove(&id);
                            self.labels.remove(&id);
                            self.cursors.remove(&id);
                            self.live_text.remove(&id);
                            self.multi_boxes.remove(&id);
                            self.drop_lines.remove(&id);
                            self.content.remove(&id);
                        }
                        MountItem::Create {
                            id,
                            kind: ViewKind::Text,
                        } => {
                            self.live_text.insert(id);
                            self.peak_text = self.peak_text.max(self.live_text.len());
                        }
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => self.inputs.push(id),
                        MountItem::Command {
                            command: nsh_core::Command::SetClipboardItem(item),
                            ..
                        } => self.last_clip = Some((item.text, item.html.unwrap_or_default())),
                        MountItem::ViewStyle { id, style } => {
                            self.cursors.insert(id, style.cursor);
                            if style.background_color == DROP_INK {
                                self.drop_lines.insert(id);
                            }
                        }
                        MountItem::Command {
                            id,
                            command: Command::Focus,
                        } => {
                            self.focus_requests.push(id);
                        }
                        MountItem::Keymap(map) => self.keys = Some(map),
                        _ => (),
                    }
                }
                for (id, source) in pictures {
                    wiki_picture_tests::deliver(&mut self.core, id, &source);
                }
            }
            let mut events = Vec::new();
            self.core.take_events(&mut events);
            for ev in events {
                match ev {
                    JsEvent::Event(id, kind @ (EventKind::Layout | EventKind::TextLayout), p) => {
                        self.core.component_event(id, kind, &p);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => self.core.component_layout(host, id, &listener, frame),
                    _ => (),
                }
            }
        }
    }
    fn event(&mut self, id: u32, kind: EventKind, p: EventPayload) {
        assert!(self.core.component_event(id, kind, &p), "{kind:?} on {id}");
        self.settle();
    }
    fn named(&self, label: &str) -> Vec<u32> {
        self.labels
            .iter()
            .filter(|(_, s)| s.as_str() == label)
            .map(|(id, _)| *id)
            .collect()
    }
    fn left(&self, mut id: u32) -> bool {
        while let Some(&p) = self.parents.get(&id) {
            if self.labels.get(&p).is_some_and(|s| s == "fold-left") {
                return true;
            }
            id = p;
        }
        false
    }
    fn left_sink(&self) -> u32 {
        *self
            .inputs
            .iter()
            .find(|id| self.left(**id))
            .expect("input below left pane")
    }
    fn click(&mut self, label: &str) {
        let id = self
            .named(label)
            .into_iter()
            .find(|id| label == "fold harness" || self.left(*id))
            .unwrap_or_else(|| panic!("missing {label}, controls {:?}", self.labels));
        self.event(id, EventKind::Press, EventPayload::None);
    }
    fn action<T: 'static>(&mut self, run: impl FnOnce(&Sources) -> T + 'static) -> T {
        let cell = Rc::new(RefCell::new(None));
        let result = cell.clone();
        ACTION.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(move |docs| *result.borrow_mut() = Some(run(docs))))
        });
        self.click("fold harness");
        cell.take().unwrap()
    }
    fn key(&mut self, key: &str) {
        let stroke = Keystroke::parse_with(key, false).unwrap();
        let command = self
            .keys
            .as_ref()
            .unwrap()
            .find(stroke, true, false)
            .fired()
            .unwrap();
        self.event(
            ROOT_ID,
            EventKind::KeyCommand,
            EventPayload::Value(PayloadValue::Number(command as f64)),
        );
    }
    /// What Windows says after a copy or a cut.
    fn clipboard_answers(&mut self, written: bool) {
        let answer = vec![("written", PayloadValue::Bool(written))];
        self.event(
            ROOT_ID,
            EventKind::ClipboardWrite,
            EventPayload::Map(answer),
        );
    }
    /// Selects a part of the source in the first view.
    fn select_source(&mut self, live: bool, from: usize, to: usize) {
        self.action(move |(_, gates)| {
            gates[0].set_live_source(live);
            let owner = gates[0].active.borrow().as_ref().unwrap().clone();
            owner.engage();
            // The caret first, so that the source there shows.
            for anchor in [to, from] {
                let current = owner.current().unwrap();
                let caret = texzi_markdown::edit::Caret { anchor, head: to };
                owner.select_source(&current, caret).unwrap();
                owner.settle();
            }
        });
    }
    fn place(&mut self, a: usize, h: usize) {
        self.action(move |(_, g)| {
            let session = g[0].session();
            let state = session.state();
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), a, Some(h)))
                .scroll_into_view();
            session.dispatch(tr).unwrap();
            assert_eq!(g[0].status.get_untracked(), "");
        });
    }
    fn position(&mut self, word: &str) -> usize {
        let word = word.to_string();
        self.action(move |(s, g)| {
            let raw = s.snapshot().unwrap().rope.to_string();
            let offset = raw.find(&word).unwrap();
            Projection::parse(g[0].session().state().schema(), raw)
                .unwrap()
                .rich_position(offset)
                .unwrap()
        })
    }
    fn save(&mut self) -> Vec<u8> {
        let rt = self.rt.clone();
        let path = self.file.clone();
        self.action(move |(native, gates)| {
            rt.block_on(native.save_file(path.clone(), true, false))
                .unwrap();
            let reopened = NativeView::open_file(&path).unwrap();
            let source = reopened.snapshot().unwrap().rope.to_string();
            let state = gates[0].session().state();
            assert_eq!(
                &Projection::parse(state.schema(), source).unwrap().doc,
                state.doc()
            );
        });
        let bytes = fs::read(&self.file).unwrap();
        self.saves += 1;
        if let Some(dir) = &self.receipt {
            fs::write(dir.join(format!("{:02}-saved.md", self.saves)), &bytes).unwrap();
        }
        bytes
    }
    fn geometry(&mut self, pos: usize) -> [bool; 2] {
        self.action(move |(_, g)| {
            std::array::from_fn(|i| g[i].session().coords_at_pos(pos).is_some())
        })
    }
    fn sessions(&mut self) -> [EditorSession; 2] {
        self.action(|(_, g)| [g[0].session(), g[1].session()])
    }
    fn type_q(&mut self) {
        self.event(
            self.left_sink(),
            EventKind::ChangeText,
            EventPayload::Text {
                text: "Q".to_owned(),
                count: 1,
            },
        );
    }
    fn undo(&mut self) {
        self.action(|(_, g)| g[0].shell_history(true).unwrap());
    }
}

fn with_doc(disk: &str, go: impl FnOnce(&mut Mounted)) {
    let rt = Rc::new(
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap(),
    );
    let _entered = rt.enter();
    go(&mut Mounted::start(disk, rt.clone()));
}

const SOURCE: &str = "\u{feff}# One\r\n\r\nprivate &amp; words\r\n\r\n## Child\r\n\r\ninner\r\n\r\n# Two\r\n\r\nlast\r\n";

const POINTER_FOLD_SOURCE: &str = "# Heading\n\nsection body\n\n# Next\n\n- parent\n  - nested body\n- [ ] task\n  - task detail\n";

fn with_leading_fold_pointer(go: impl FnOnce(&mut Mounted)) {
    LEADING_FOLD_GUTTER.with(|gutter| gutter.set(true));
    with_doc(POINTER_FOLD_SOURCE, go);
    LEADING_FOLD_GUTTER.with(|gutter| gutter.set(false));
}

fn pointer_fold_control(w: &Mounted, label: &str, left: bool) -> u32 {
    let buttons: Vec<_> = w
        .named(label)
        .into_iter()
        .filter(|&id| w.left(id) == left)
        .collect();
    let [button] = buttons.as_slice() else {
        panic!("expected one {label} button for left={left}, got {buttons:?}");
    };
    *button
}

#[test]
fn outline_fold_pointer_is_scoped_to_each_fold_control() {
    with_leading_fold_pointer(|w| {
        let mut mounted = Vec::new();
        for left in [true, false] {
            let contents: Vec<_> = w
                .content
                .iter()
                .copied()
                .filter(|&id| w.left(id) == left)
                .collect();
            let [body] = contents.as_slice() else {
                panic!("expected visible rich text in each pane")
            };
            assert_eq!(w.cursors.get(body), Some(&Cursor::Text));
            for label in ["折叠正文 · Heading", "折叠正文 · parent", "折叠正文 · task"]
            {
                let button = pointer_fold_control(w, label, left);
                let rect = w.core.measure(button).expect("fold button laid out");
                assert_eq!(rect.frame.size, Size::new(px(20.0), px(20.0)));
                mounted.push((
                    left,
                    label,
                    w.cursors.get(&button).copied().unwrap_or(Cursor::Auto),
                ));
            }
        }
        assert!(
            mounted
                .iter()
                .all(|&(_, _, cursor)| cursor == Cursor::Pointer),
            "expected hand over each full 20 DIP fold control, got {mounted:?}",
        );
    });
}

#[test]
fn outline_fold_pointer_uses_edges_without_moving_another_panes_editor_focus() {
    with_leading_fold_pointer(|w| {
        let sessions = w.sessions();
        let hidden = w.position("section body") + 1;
        let caret = w.position("Next") + 2;
        w.place(caret, caret);
        assert!(sessions[0].is_focused());
        assert!(!sessions[1].is_focused());
        w.focus_requests.clear();

        for (label, edge, visible) in [
            ("折叠正文 · Heading", 0.5, false),
            ("展开正文 · Heading", 19.5, true),
        ] {
            let button = pointer_fold_control(w, label, false);
            let measured = w.core.measure(button).unwrap();
            let event = PressEvent {
                position: point(px(edge), px(10.0)),
                page_position: point(measured.page.x + px(edge), measured.page.y + px(10.0)),
                clicks: 1,
                ..Default::default()
            };
            for kind in [EventKind::PressDown, EventKind::PressUp, EventKind::Press] {
                if w.core.listens(button, kind) {
                    assert!(
                        w.core
                            .component_event(button, kind, &EventPayload::Press(event))
                    );
                }
            }
            w.settle();
            assert_eq!(w.geometry(hidden), [true, visible]);
            assert_eq!(sessions[0].state().selection().head(), caret);
        }
        assert!(
            w.focus_requests.is_empty(),
            "clicking a fold in the other pane asked to move focus: {:?}",
            w.focus_requests,
        );

        // Win32 sends a positionless Press for either keyboard or UIA activation.
        for (label, visible) in [("折叠正文 · Heading", false), ("展开正文 · Heading", true)]
        {
            let button = pointer_fold_control(w, label, false);
            w.event(button, EventKind::Press, EventPayload::None);
            assert_eq!(w.geometry(hidden), [true, visible]);
            assert_eq!(sessions[0].state().selection().head(), caret);
        }
        assert!(sessions[0].is_focused());
        assert!(!sessions[1].is_focused());
        assert!(
            w.focus_requests.is_empty(),
            "positionless fold activation asked to focus the other editor: {:?}",
            w.focus_requests,
        );
        assert_eq!(w.save(), POINTER_FOLD_SOURCE.as_bytes());
    });
}

#[test]
fn outline_fold_heading_navigation_reveal_is_per_view_and_never_dirty() {
    with_doc(SOURCE, |w| {
        let mark = w.position("private") + 1;
        let first = w.position("One") + 3;
        let next = w.position("Two");
        let sessions = w.sessions();
        let revision = w.action(|(s, _)| s.snapshot().unwrap().revision);
        w.place(mark, mark);
        assert_eq!(w.geometry(mark), [true, true]);
        w.click("折叠正文 · One");
        assert_eq!(
            w.geometry(mark),
            [false, true],
            "a sibling view still lays out the hidden text"
        );
        assert_eq!(sessions[0].state().selection().head(), first);
        assert_eq!(w.named("折叠正文 · Child").len(), 1);
        w.key("right");
        assert_eq!(
            sessions[0].state().selection().head(),
            next,
            "movement skips the folded section"
        );
        w.key("shift+left");
        assert_eq!(
            (
                sessions[0].state().selection().anchor(),
                sessions[0].state().selection().head()
            ),
            (next, first)
        );
        w.place(mark, mark);
        assert_eq!(w.geometry(mark), [true, true]);
        assert_eq!(sessions[0].state().selection().head(), mark);
        assert_eq!(
            w.action(|(s, _)| (s.snapshot().unwrap().revision, s.is_dirty().unwrap())),
            (revision, false)
        );
        assert_eq!(w.save(), SOURCE.as_bytes());
    });
}

#[test]
fn outline_fold_nested_list_and_external_selection_reveal_precise_ancestors() {
    let source = "- parent\n  - child\n    - deep\n- sibling\n\nend\n";
    with_doc(source, |w| {
        let deep = w.position("deep") + 2;
        w.click("折叠正文 · child");
        assert_eq!(w.geometry(deep), [false, true]);
        w.click("折叠正文 · parent");
        w.click("展开正文 · parent");
        assert_eq!(
            w.geometry(deep),
            [false, true],
            "restoring an outer fold keeps its nested fold"
        );
        w.place(deep, deep);
        assert_eq!(w.geometry(deep), [true, true]);
        assert_eq!(w.save(), source.as_bytes());
    });
}

#[test]
fn outline_fold_enter_after_entire_heading_section_and_undo_back_to_disk() {
    with_doc(SOURCE, |w| {
        let at = w.position("One") + 3;
        w.place(at, at);
        w.click("折叠正文 · One");
        w.key("enter");
        let state = w.sessions()[0].state();
        assert_eq!(
            state.selection().resolved_head().parent().ty().name(),
            "heading"
        );
        assert_eq!(
            state.selection().resolved_head().parent().attrs()["level"],
            1
        );
        assert_eq!(state.selection().resolved_head().index(0), 4);
        let bytes = w.save();
        let disk = String::from_utf8(bytes).unwrap();
        assert!(
            disk.starts_with(SOURCE.split("# Two").next().unwrap()),
            "{disk:?}"
        );
        assert!(disk.ends_with("# Two\r\n\r\nlast\r\n"), "{disk:?}");
        assert!(
            disk.contains("inner\r\n\r\n# "),
            "new H1 follows hidden descendants: {disk:?}"
        );
        w.undo();
        assert_eq!(w.save(), SOURCE.as_bytes());
    });
}

#[test]
fn outline_fold_visible_cross_section_edit_keeps_hidden_bytes_and_history() {
    with_doc(SOURCE, |w| {
        let start = w.position("One") + 2;
        let end = w.position("Two") + 1;
        w.click("折叠正文 · One");
        w.place(start, end);
        w.type_q();
        let owner_status = w.action(|(_, g)| g[0].status.get_untracked());
        let disk = String::from_utf8(w.save()).unwrap();
        let expected = SOURCE
            .replace("# One", "# OnQwo")
            .replace("# Two\r\n\r\n", "");
        assert_eq!(
            disk, expected,
            "visible text changes once and hidden source survives; owner status {owner_status:?}"
        );
        w.undo();
        assert_eq!(w.save(), SOURCE.as_bytes());
    });
}

#[test]
fn outline_fold_long_document_reveals_target_with_bounded_mounts() {
    const N: usize = 640;
    let mut document = String::from("# Header\n\n");
    for i in 0..N {
        document.push_str(&format!("Sample-{i:03}\n\n"));
    }
    document.push_str("# After\n\ntail\n");
    with_doc(&document, |w| {
        let last = w.position("Sample-639") + 3;
        let sessions = w.sessions();

        let before = w.peak_text;
        eprintln!(
            "640-row two-pane initial mount: {before} text nodes, remote geometry {:?}",
            w.geometry(last)
        );
        w.click("折叠正文 · Header");
        assert_eq!(w.geometry(last), [false, false]);
        w.place(last, last);
        assert_eq!(
            w.geometry(last),
            [true, false],
            "only the addressed view visits the remote body"
        );
        assert_eq!(sessions[0].state().selection().head(), last);
        assert!(
            w.peak_text < 400,
            "two real panes mounted {} text nodes across {N} body rows",
            w.peak_text
        );
        println!(
            "outline-fold two panes, {N} paragraphs; initial peak {before}, through distant reveal peak {}",
            w.peak_text
        );
        assert_eq!(w.save(), document.as_bytes());
    });
}

#[test]
fn outline_fold_unprovable_cross_nested_range_expands_without_write() {
    let raw = "- parent\n  - hidden &amp; entity\n- visible\n\nend\n";
    with_doc(raw, |w| {
        let a = w.position("parent") + 2;
        let b = w.position("visible") + 2;
        let hidden = w.position("hidden") + 1;
        w.click("折叠正文 · parent");
        assert_eq!(w.geometry(hidden), [false, true]);
        w.place(a, b);
        w.type_q();
        assert_eq!(
            w.geometry(hidden),
            [true, true],
            "a complex edit reveals all affected folds"
        );
        assert_eq!(
            w.named("已展开选区中的折叠正文，请确认选区后重新编辑。")
                .len(),
            1
        );
        assert!(!w.action(|(s, _)| s.is_dirty().unwrap()));
        assert_eq!(w.save(), raw.as_bytes());
    });
}

#[test]
fn outline_fold_controls_follow_alert_table_and_ordinary_quote_scopes() {
    let raw = "> [!TIP] Safety\n>\n> ## Alert heading\n>\n> inside\n\n> 💡 note\n>\n> ## Emoji heading\n\n> ordinary quote\n>\n> ## Quoted heading\n>\n> included\n\n| col |\n| --- |\n| # Cell heading |\n";
    with_doc(raw, |w| {
        assert!(w.named("折叠正文 · Alert heading").is_empty());
        assert!(w.named("折叠正文 · Emoji heading").is_empty());
        assert!(w.named("折叠正文 · Cell heading").is_empty());
        assert_eq!(w.named("折叠正文 · Quoted heading").len(), 2);
        w.click("折叠正文 · Quoted heading");
        let pos = w.position("included") + 1;
        assert_eq!(w.geometry(pos), [false, true]);
        assert_eq!(w.save(), raw.as_bytes());
    });
}

#[test]
fn outline_fold_typing_in_the_heading_keeps_hidden_descendants_and_maps_the_caret() {
    with_doc(SOURCE, |w| {
        let start = w.position("One") + 1;
        let hidden = w.position("private") + 1;
        w.place(start, start);
        w.click("折叠正文 · One");
        w.type_q();
        let disk = w.save();
        let controls: Vec<_> = w
            .labels
            .values()
            .filter(|s| s.starts_with("展开正文") || s.starts_with("折叠正文"))
            .cloned()
            .collect();
        assert_eq!(
            disk,
            SOURCE.replace("One", "OQne").as_bytes(),
            "post-click typing; controls {controls:?}"
        );
        let geometry = w.geometry(hidden + 1);
        assert_eq!(
            w.named("展开正文 · OQne").len(),
            1,
            "geometry {geometry:?}; controls {controls:?}"
        );
        assert_eq!(w.geometry(hidden + 1), [false, true]);
        w.undo();
        assert_eq!(w.save(), SOURCE.as_bytes());
    });
}

#[test]
fn outline_fold_reversed_selection_transfers_original_entity_and_keeps_hidden_definition() {
    let raw = "# First\r\n\r\nunselected &amp; _name_\n\n[old]: <https://invalid.local/a>\r\n\r\n# T&amp;wo\r\n\r\nEND\n";
    with_doc(raw, |w| {
        let start = w.position("First") + 3;
        let end = w.position("T&amp;wo") + 1;
        w.click("折叠正文 · First");
        w.place(end, start);
        w.type_q();
        let expected = raw
            .replace("# First", "# FirQ&amp;wo")
            .replace("# T&amp;wo\r\n\r\n", "");
        assert_eq!(w.save(), expected.as_bytes());
        w.undo();
        assert_eq!(w.save(), raw.as_bytes());
    });
}

#[test]
fn outline_fold_progressive_select_all_preserves_whole_document_ownership() {
    with_doc(SOURCE, |w| {
        let sessions = w.sessions();
        let first = w.position("One");
        let hidden = w.position("private") + 1;
        w.place(first + 1, first + 1);
        w.click("折叠正文 · One");
        w.key("ctrl+a");
        let sel = sessions[0].state().selection().clone();
        assert_eq!((sel.from(), sel.to()), (first, first + 3));
        w.key("ctrl+a");
        assert!(sessions[0].state().selection().is_all());
        assert_eq!(w.geometry(hidden), [false, true]);
        w.type_q();
        assert_eq!(w.geometry(hidden), [true, true]);
        assert_eq!(w.save(), SOURCE.as_bytes());
    });
}

#[test]
fn outline_fold_tells_emoji_callouts_from_regular_quotes() {
    let cases = [
        ("✅", "Check", false),
        ("🌙", "Moon", false),
        ("ordinary", "Ordinary", true),
        ("[!A-]", "Malformed", true),
    ];
    let mut raw = String::new();
    for (prefix, title, _) in cases {
        raw.push_str(&format!("> {prefix} Note\n>\n> ## {title}\n>\n> body\n\n"));
    }
    raw.push_str("# End\n");
    with_doc(&raw, |w| {
        for (prefix, title, foldable) in cases {
            let count = w.named(&format!("折叠正文 · {title}")).len();
            assert_eq!(
                count,
                if foldable { 2 } else { 0 },
                "{prefix} {title}: foldable={foldable}"
            );
        }
        assert_eq!(w.named("折叠正文 · End").len(), 2);
        assert_eq!(w.save(), raw.as_bytes());
    });
}

#[test]
fn h2_bullet_space_keeps_wrapped_tail_on_one_physical_source_line() {
    let long = "例文".repeat(55);
    let start = format!("\u{feff}## 示例标题\r\n\r\n- Next {long} End\r\n- More\r\n");
    let edited = start.replacen("\r\n", "\r\n\r\n\r\n- \r\n", 1);
    with_doc(&start, |w| {
        let first = w.position("示例标题") + 4;
        w.place(first, first);
        w.key("enter");
        w.key("enter");
        for text in ["-", "- "] {
            w.event(
                w.left_sink(),
                EventKind::ChangeText,
                EventPayload::Text {
                    text: text.into(),
                    count: 1,
                },
            );
        }
        let a = w.position("Next");
        let b = w.position("End");
        let session = w.sessions()[0].clone();
        let top = session.coords_at_pos(a).unwrap();
        let bottom = session.coords_at_pos(b).unwrap();
        assert!(bottom.origin.y > top.origin.y);
        let marks = w.action(|(_, g)| {
            g[0].source_line_marks()
                .1
                .into_iter()
                .map(|m| (m.position, m.line))
                .collect::<Vec<_>>()
        });
        eprintln!("160 DirectWrite start={top:?} end={bottom:?} blocks={marks:?}");
        // The first coordinate is the NSH node offset (not the painted
        // ordinal). Both ends of the wrapped line belong to the same item.
        let next = u32::try_from(a - 2).unwrap();
        let more = u32::try_from(w.position("More") - 2).unwrap();
        assert_eq!(marks, [(0, 1), (6, 2), (9, 4), (next, 6), (more, 7)]);
        assert!((next..more).contains(&u32::try_from(b).unwrap()));
        assert_eq!(w.save(), edited.as_bytes());
    });
}

#[test]
fn wrapped_paragraph_has_one_physical_marker_in_both_panes() {
    let long = "wrap ".repeat(45);
    let raw = format!("AB\ncontinued\n\n{long}last\nline 5\nline 6\n\nTail");
    with_doc(&raw, |w| {
        let start = w.position("wrap");
        let end = w.position("last");
        for session in w.sessions() {
            let first = session.coords_at_pos(start).unwrap();
            let last = session.coords_at_pos(end).unwrap();
            assert!(last.origin.y > first.origin.y, "{first:?} {last:?}");
        }
        let marks = w.action(|(_, g)| {
            g.iter()
                .map(|gate| {
                    gate.source_line_marks()
                        .1
                        .into_iter()
                        .map(|m| m.line)
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(marks, [vec![1, 4, 8], vec![1, 4, 8]]);
        assert_eq!(w.save(), raw.as_bytes());
    });
}

/// N01. A paragraph of many lines has the signs of its line ends around the caret.
/// They come along with a click when that is done. While the button is down
/// nothing moves below the pointer.
#[test]
fn the_signs_of_a_long_paragraph_follow_a_click_when_it_is_done() {
    let raw = ["words"; 600].join("\n");
    with_doc(&raw, |w| {
        w.action(|(_, gates)| gates[0].set_live_source(true));
        w.place(3, 3);
        let sink = w.left_sink();
        w.event(sink, EventKind::Focus, EventPayload::None);
        w.key("right");
        let session = w.sessions()[0].clone();
        // Where a line ends, behind its sign if it has one.
        let end = |line: usize| session.coords_at_pos(line * 6 + 6).unwrap();
        let signs = || [0, 500].map(|line| end(line).origin.x);
        let [sign, bare] = signs();
        assert!(sign.0 > bare.0 + 5., "{sign:?} {bare:?}");
        let (content, line) = (*w.content.iter().find(|&&id| w.left(id)).unwrap(), end(500));
        let at = Point::new(px(bare.0 - 2.), line.origin.y + line.size.height * 0.5);
        let press = PressEvent {
            position: at,
            page_position: at,
            clicks: 1,
            ..Default::default()
        };
        w.event(content, EventKind::PressDown, EventPayload::Press(press));
        assert_eq!(session.state().selection().head(), 500 * 6 + 6);
        assert_eq!(signs(), [sign, bare]);
        session.end_drag();
        w.settle();
        assert_eq!(signs(), [bare, sign]);
        assert_eq!(session.state().selection().head(), 500 * 6 + 6);
    });
}

/// N04. What is cut goes when the clipboard has it, and only from where it was
/// selected. Until then, and if another program holds the clipboard, the text
/// stays and nothing happens to the selection.
#[test]
fn a_cut_deletes_nothing_until_the_clipboard_has_it() {
    const TEXT: &str = "甲 **乙丙** 丁 [戊](http://x.y) 己\n\n- 庚\n- 辛\n\n| a | b |\n|---|---|\n| c | d |\n\n末段";
    let at = |text: &str| TEXT.find(text).unwrap();
    for (what, from, to, left) in [
        ("a word", at("丁"), at("丁") + 3, TEXT.replace(" 丁 ", "  ")),
        ("marked", at("乙"), at("丙"), TEXT.replace("乙", "")),
        // Only the source at the caret can express these.
        (
            "an address",
            at("http"),
            at(") 己"),
            TEXT.replace("http://x.y", ""),
        ),
        ("a marker", at("**"), at("乙"), TEXT.replacen("**", "", 1)),
        (
            "in a cell",
            at("c |"),
            at("c |") + 1,
            TEXT.replace("| c |", "|  |"),
        ),
        (
            "blocks",
            at("丁"),
            at("末") + 3,
            TEXT.replace(&TEXT[at("丁")..at("段")], ""),
        ),
        ("a list", at("- 庚"), at("辛") + 3, String::new()),
    ] {
        for live in [true, false] {
            if !live && matches!(what, "an address" | "a marker") {
                continue;
            }
            with_doc(TEXT, |w| {
                // The text, the selection and what the view says.
                let look = |w: &mut Mounted| {
                    w.action(|(source, gates)| {
                        let rich = gates[0].selection_view().snapshot().unwrap();
                        let text = source.snapshot().unwrap().rope.to_string();
                        (text, rich.selections, gates[0].status.get_untracked())
                    })
                };
                w.select_source(live, from, to);
                let before = look(w);
                assert_eq!(before.1.ranges, [(from, to)], "{what} {live}");
                w.key("ctrl+x");
                assert_eq!(look(w), before, "{what} {live}");
                w.clipboard_answers(false);
                let now = look(w);
                assert_eq!((now.0, now.1), (before.0.clone(), before.1.clone()));
                assert!(now.2.contains("剪贴板没有接收"), "{what} {}", now.2);
                // An answer that comes too late is for a selection of the past.
                w.key("ctrl+x");
                w.place(1, 1);
                w.clipboard_answers(true);
                assert_eq!(look(w).0, TEXT, "{what} {live}");
                // Of two cuts the last one counts, and it deletes once.
                w.select_source(live, from, to);
                w.key("ctrl+x");
                w.key("ctrl+x");
                w.clipboard_answers(true);
                assert_eq!(look(w).0, TEXT, "{what} {live}");
                w.clipboard_answers(true);
                let after = look(w);
                if !left.is_empty() {
                    assert_eq!(after.0, left, "{what} {live}");
                }
                assert_ne!(after.0, TEXT, "{what} {live}");
                assert_eq!(after.2, "", "{what} {live}");
                w.clipboard_answers(true);
                assert_eq!(look(w).0, after.0);
                w.undo();
                assert_eq!(look(w).0, TEXT, "{what} {live}: one step");
            });
        }
    }
}

/// N04. What only the shown source has is cut in another way than the rest. The
/// clipboard can take one of them and refuse the next, which then stays.
#[test]
fn a_cut_never_goes_by_the_answer_to_another_one() {
    const TEXT: &str = "甲 丁 [戊](http://x.y) 己";
    let at = |text: &str| TEXT.find(text).unwrap();
    let (word, address) = ((at("丁"), at(" [")), (at("http"), at(") 己")));
    for (first, second) in [(word, address), (address, word)] {
        for (written, left) in [
            (false, TEXT.to_owned()),
            (true, {
                let mut left = TEXT.to_owned();
                left.replace_range(second.0..second.1, "");
                left
            }),
        ] {
            with_doc(TEXT, |w| {
                let text = |w: &mut Mounted| {
                    w.action(|(source, _)| source.snapshot().unwrap().rope.to_string())
                };
                for (from, to) in [first, second] {
                    w.select_source(true, from, to);
                    w.key("ctrl+x");
                }
                w.clipboard_answers(true);
                assert_eq!(text(w), TEXT, "{first:?}, {second:?}");
                w.clipboard_answers(written);
                assert_eq!(text(w), left, "{first:?}, {second:?}");
            });
        }
    }
}

/// Edits of the source go past the view that has the folds. What is folded must
/// neither vanish with them nor change unseen.
#[test]
fn an_edit_of_the_source_never_takes_folded_text_along() {
    let section = "# One\n\nprivate words\n\n# Two\n\n- item text\n- more\n\nend\n";
    let branch = "- parent\n  - private words\n- sibling\n\nend\n";
    for (raw, fold, from, to) in [
        // From the heading over its folded text into a list below.
        (section, "One", ("One", 2), ("item", 2)),
        (branch, "parent", ("parent", 2), ("end", 1)),
        // One key beside the folded text.
        (section, "One", ("One", 3), ("One", 3)),
        (section, "One", ("Two", 0), ("Two", 0)),
        (branch, "parent", ("parent", 6), ("parent", 6)),
        (branch, "parent", ("sibling", 0), ("sibling", 0)),
    ] {
        for live in [false, true] {
            for act in ["type", "delete", "backspace", "enter", "ctrl+x"] {
                with_doc(raw, |w| {
                    w.action(move |(_, gates)| {
                        for gate in gates {
                            gate.set_live_source(live);
                        }
                    });
                    let (a, b) = (w.position(from.0) + from.1, w.position(to.0) + to.1);
                    let hidden = w.position("private") + 1;
                    w.click(&format!("折叠正文 · {fold}"));
                    assert_eq!(w.geometry(hidden), [false, true]);
                    w.place(a, b);
                    match act {
                        "type" => w.type_q(),
                        key => w.key(key),
                    }
                    if act == "ctrl+x" {
                        w.clipboard_answers(true);
                    }
                    let place = w.position("private") + 1;
                    let shown = w.geometry(place)[0];
                    let disk = String::from_utf8(w.save()).unwrap();
                    let what = format!("{act} live={live} at {from:?} {to:?}: {disk:?}");
                    assert!(disk.contains("private words"), "{what}");
                    let line = disk.lines().find(|line| line.contains("private")).unwrap();
                    assert!(
                        shown || matches!(line, "private words" | "  - private words"),
                        "{what}"
                    );
                });
            }
        }
    }
}
