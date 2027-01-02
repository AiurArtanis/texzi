//! Production shell and source editor under NSH Core with real Windows file IO.
use super::*;
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
    ROOT_ID,
    element::{Environment, Root},
    keymap::{Keymap, Keystroke},
    platform::Os,
    tailwind::state::FOCUSED,
};
use std::{
    collections::BTreeMap,
    sync::mpsc,
    time::{Duration, Instant},
};
use texzi_document::{Revision, Snapshot, StateToken};

type Hook = Box<dyn FnOnce(&Snapshot) + Send>;
type Configure = Box<dyn FnOnce(&Rc<Shell>)>;

#[derive(Default)]
struct Probe {
    pause: RefCell<Option<Hook>>,
    states: RefCell<Vec<EditorState>>,
    auto_save: Option<(PathBuf, &'static str)>,
    next_file: Option<PathBuf>,
    configure: RefCell<Option<Configure>>,
}

#[derive(Clone)]
struct EditorState {
    bytes: Vec<u8>,
    revision: Revision,
    token: StateToken,
    dirty: bool,
    path: Option<PathBuf>,
    checking: bool,
    notice: String,
    receipt: Option<save_status::SaveReceipt>,
    active: bool,
    rich: bool,
    pending_mode: Option<bool>,
    rich_focused: bool,
    source_cursor: Option<String>,
    selections: Vec<(usize, usize)>,
}

thread_local! {
    static PROBE: RefCell<Option<Rc<Probe>>> = const { RefCell::new(None) };
}

#[component]
fn SaveOverlapFixture() -> impl IntoElement {
    let probe = PROBE.with(|slot| slot.borrow_mut().take().unwrap());
    let shell = Shell::new();
    if let Some((path, mode)) = &probe.auto_save {
        shell.open_canonical_file(path.clone()).unwrap();
        assert!(
            shell
                .settings
                .apply(settings::AUTO_SAVE, None, Some((*mode).into()))
        );
    }
    if let Some(path) = probe.next_file.clone() {
        let next = shell.clone();
        on_key("f6", move |_| {
            next.open_canonical_file(path.clone()).unwrap()
        });
    }
    if let Some(configure) = probe.configure.borrow_mut().take() {
        configure(&shell);
    }
    if let Some(pause) = probe.pause.borrow_mut().take() {
        shell
            .current()
            .unwrap()
            .source
            .before_next_publication(pause);
    }
    let menu = shell.clone();
    on_key("f8", move |_| menu.run("texzi.file.saveAll"));
    let menu = shell.clone();
    on_key("f9", move |_| menu.run("texzi.file.new"));
    let observed = shell.clone();
    on_key("f7", move |_| {
        let split = observed.split.get();
        *probe.states.borrow_mut() = observed.docs.with(|docs| {
            docs.iter()
                .chain(split.iter())
                .map(|doc| {
                    doc.source.inspect(|store, view| {
                        let id = store.view(view).unwrap().doc;
                        let snapshot = store.snapshot(id).unwrap();
                        EditorState {
                            bytes: snapshot.body.to_utf8(),
                            revision: snapshot.revision,
                            token: snapshot.token,
                            dirty: doc.source.is_dirty().unwrap(),
                            path: doc.path.get(),
                            checking: observed.checking_file_locations.get(),
                            notice: observed.notice.get(),
                            receipt: observed.last_save_receipt.get(),
                            active: observed
                                .current()
                                .is_some_and(|active| Rc::ptr_eq(&active, doc)),
                            rich: doc.displayed_rich(),
                            pending_mode: doc.pending_mode.get(),
                            rich_focused: doc.displayed_rich() && doc.gate.session().is_focused(),
                            source_cursor: doc.source.cursor_status(),
                            selections: doc
                                .gate
                                .selection_view()
                                .snapshot()
                                .unwrap()
                                .selections
                                .ranges,
                        }
                    })
                })
                .collect()
        });
    });
    render_shell(shell)
}

#[derive(Default)]
struct Harness {
    keys: Option<Arc<Keymap>>,
    source_input: Option<NodeId>,
    input_count: u32,
    focus: Option<NodeId>,
    labels: BTreeMap<NodeId, String>,
    input_autofocus: BTreeMap<NodeId, bool>,
    commands: Vec<Command>,
}

impl Harness {
    fn display_frame(&mut self, core: &mut Core<ApproxTextEngine>) {
        for task in core.take_main_thread_tasks() {
            task.run();
        }
        if core.wants_frame() {
            core.run_frame(Instant::now());
        }
        self.drain(core);
    }

    fn drain(&mut self, core: &mut Core<ApproxTextEngine>) {
        for _ in 0..4 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::Create {
                            id,
                            kind: nsh_core::ViewKind::Input,
                        } => self.source_input = Some(id),
                        MountItem::Input { id, config } => {
                            self.input_autofocus.insert(id, config.auto_focus);
                        }
                        MountItem::ViewProps { id, props } => {
                            if let Some(label) = props.accessibility.label {
                                self.labels.insert(id, label.to_string());
                            }
                        }
                        MountItem::AccessibilityLabel { id, label } => {
                            if let Some(label) = label {
                                self.labels.insert(id, label.to_string());
                            }
                        }
                        MountItem::Delete { id } => {
                            self.labels.remove(&id);
                            self.input_autofocus.remove(&id);
                        }
                        MountItem::Command {
                            id,
                            command: Command::Focus,
                        } => self.focus = Some(id),
                        MountItem::Command { command, .. } => self.commands.push(command),
                        _ => {}
                    }
                }
            }
        }
    }

    fn key(&mut self, core: &mut Core<ApproxTextEngine>, key: &str) {
        let key = Keystroke::parse_with(key, false).unwrap();
        let binding = self
            .keys
            .as_ref()
            .unwrap()
            .find(key, true, false)
            .fired()
            .unwrap();
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64))
        ));
        self.drain(core);
    }

    fn change_input(&mut self, core: &mut Core<ApproxTextEngine>, text: &str) {
        self.input_count += 1;
        assert!(core.component_event(
            self.source_input.unwrap(),
            EventKind::ChangeText,
            &EventPayload::Text {
                text: text.into(),
                count: self.input_count,
            }
        ));
        self.drain(core);
    }

    fn sample(&mut self, core: &mut Core<ApproxTextEngine>, probe: &Probe) -> EditorState {
        self.samples(core, probe).pop().unwrap()
    }

    fn samples(&mut self, core: &mut Core<ApproxTextEngine>, probe: &Probe) -> Vec<EditorState> {
        self.key(core, "f7");
        probe.states.take()
    }

    fn wait_for_notice(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        probe: &Probe,
        expected: &str,
    ) -> Vec<EditorState> {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            self.drain(core);
            let states = self.samples(core, probe);
            let notice = &states.last().unwrap().notice;
            if notice == expected {
                return states;
            }
            assert!(
                Instant::now() < deadline,
                "expected {expected}; got {notice}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_for_save(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        probe: &Probe,
        path: &Path,
    ) -> Vec<EditorState> {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            self.drain(core);
            let states = self.samples(core, probe);
            let state = states.last().unwrap();
            if state
                .receipt
                .as_ref()
                .is_some_and(|receipt| receipt.saved_path == path)
            {
                return states;
            }
            assert!(
                Instant::now() < deadline,
                "no receipt for {path:?}: {}",
                state.notice
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn picker(&mut self, core: &mut Core<ApproxTextEngine>, title: &str) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            self.drain(core);
            for command in self.commands.drain(..) {
                if let Command::FileRequest { id, request } = command
                    && let nsh_core::file_dialog::FileRequest::SaveDialog(dialog) = *request
                {
                    assert_eq!(dialog.title.as_deref(), Some(title));
                    let types = dialog
                        .filters
                        .iter()
                        .map(|kind| {
                            (
                                kind.name.as_str(),
                                kind.extensions
                                    .iter()
                                    .map(String::as_str)
                                    .collect::<Vec<_>>(),
                            )
                        })
                        .collect::<Vec<_>>();
                    assert_eq!(
                        types,
                        [
                            ("Markdown", vec!["md", "markdown"]),
                            ("纯文本", vec!["txt"]),
                            ("所有文件", vec!["*"]),
                        ]
                    );
                    return id;
                }
            }
            assert!(Instant::now() < deadline, "missing picker: {title}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn open_shell(probe: &Rc<Probe>) -> (tokio::runtime::Runtime, Core<ApproxTextEngine>, Harness) {
    PROBE.with(|slot| *slot.borrow_mut() = Some(probe.clone()));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut core = Core::new(
        ApproxTextEngine,
        Size {
            width: px(960.0),
            height: px(640.0),
        },
    );
    core.set_task_runtime(runtime.handle().clone());
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    environment.file_requests = true;
    core.set_environment(environment);
    core.mount_root(&Root::new::<SaveOverlapFixture>(|| ()));
    let mut harness = Harness::default();
    harness.drain(&mut core);
    if let Some(input) = harness.source_input {
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
    }
    (runtime, core, harness)
}

#[test]
fn selector_cancel_save_all_partial_then_save_as_new_target() {
    let root = std::env::temp_dir().join(format!(
        "texzi-save-all-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let first = root.join("first.txt");
    let second = root.join("second.txt");
    let probe = Rc::new(Probe {
        pause: RefCell::new(None),
        states: RefCell::new(Vec::new()),
        auto_save: None,
        next_file: None,
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    let answer = |core: &mut Core<ApproxTextEngine>, id, paths| {
        assert!(core.component_event(
            ROOT_ID,
            EventKind::FileRequest,
            &EventPayload::file_answer(id, paths),
        ));
    };
    harness.change_input(&mut core, "first");
    harness.key(&mut core, "ctrl+s");
    let canceled = harness.picker(&mut core, "保存新文件");
    harness.focus = None;
    answer(&mut core, canceled, vec![]);
    let canceled_state = harness
        .wait_for_notice(&mut core, &probe, "已取消保存")
        .pop()
        .unwrap();
    assert!(canceled_state.dirty && canceled_state.path.is_none());
    assert_eq!(harness.focus, harness.source_input);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);

    harness.key(&mut core, "f9");
    harness.change_input(&mut core, "second");
    harness.key(&mut core, "f8");
    let request = harness.picker(&mut core, "保存新文件");
    answer(&mut core, request, vec![first.clone()]);
    let request = harness.picker(&mut core, "保存新文件");
    assert_eq!(std::fs::read(&first).unwrap(), b"first");
    harness.focus = None;
    answer(&mut core, request, vec![]);
    let states = harness.wait_for_notice(&mut core, &probe, "已保存 1 个文档，已取消剩余保存");
    assert_eq!(states.len(), 2);
    assert_eq!(states[0].path.as_ref(), Some(&first));
    assert!(!states[0].dirty);
    assert!(states[1].dirty && states[1].path.is_none());
    assert_eq!(states[1].bytes, b"second");
    assert_eq!(harness.focus, harness.source_input);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);

    harness.key(&mut core, "ctrl+shift+s");
    let request = harness.picker(&mut core, "另存为新文件");
    answer(&mut core, request, vec![second.clone()]);
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let state = harness.sample(&mut core, &probe);
        if state.path.as_ref() == Some(&second) {
            assert!(!state.dirty);
            break;
        }
        assert!(Instant::now() < deadline, "Save As: {}", state.notice);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(std::fs::read(&first).unwrap(), b"first");
    assert_eq!(std::fs::read(&second).unwrap(), b"second");
    drop(core);
    std::fs::remove_file(first).unwrap();
    std::fs::remove_file(second).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn save_as_updates_same_document_views_after_inflight_composition() {
    let root = std::env::temp_dir().join(format!("texzi-save-type-split-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let original = root.join("note.markdown");
    let copy = root.join("note-副本.txt");
    let markdown = root.join("returned.markdown");
    let neighbor = root.join("untouched.txt");
    let text = "Alpha\r\n\r\n中文 Beta\nLast line";
    let bytes = [0xff, 0xfe]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect::<Vec<_>>();
    std::fs::write(&original, &bytes).unwrap();
    std::fs::write(&neighbor, b"untouched").unwrap();

    let (started, publication) = mpsc::channel();
    let (publish, resume) = mpsc::channel();
    let source_path = original.canonicalize().unwrap();
    let probe = Rc::new(Probe {
        pause: RefCell::new(Some(Box::new(move |_| {
            started.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(10)).unwrap();
        }))),
        configure: RefCell::new(Some(Box::new(move |shell| {
            let doc = shell
                .open_canonical_with_view(
                    source_path,
                    Some(session_recovery::EditorView::for_pending(false, None)),
                )
                .unwrap();
            shell
                .docs
                .update(|docs| docs.retain(|entry| entry.id == doc.id));
            let second = shell.mount_split(&doc, false).unwrap();
            doc.source.go_to_line_column(1, 3).unwrap();
            second.source.go_to_line_column(3, 4).unwrap();
            doc.gate.to_rich();
            second.gate.to_rich();
            let start_composition = second.clone();
            on_key("f4", move |_| {
                start_composition.gate.selection_view().set_composing(true);
            });
            on_key("f5", move |_| {
                second.gate.selection_view().set_composing(false);
            });
            let mode = shell.clone();
            on_key("f2", move |_| mode.run("texzi.markdown.toggleSource"));
        }))),
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    let before = harness.samples(&mut core, &probe);
    assert_eq!(before.len(), 2);
    assert!(before.iter().all(|view| view.rich));
    assert_ne!(before[0].selections, before[1].selections);

    let choose = |core: &mut Core<ApproxTextEngine>, picker, path: &Path| {
        assert!(core.component_event(
            ROOT_ID,
            EventKind::FileRequest,
            &EventPayload::file_answer(picker, vec![path.to_owned()]),
        ));
    };
    harness.key(&mut core, "ctrl+shift+s");
    let picker = harness.picker(&mut core, "另存为新文件");
    choose(&mut core, picker, &copy);
    let deadline = Instant::now() + Duration::from_secs(8);
    while publication.try_recv().is_err() {
        harness.display_frame(&mut core);
        assert!(Instant::now() < deadline, "save did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    harness.key(&mut core, "f4");
    publish.send(()).unwrap();
    let _ = harness.wait_for_save(&mut core, &probe, &copy);
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        harness.display_frame(&mut core);
        let states = harness.samples(&mut core, &probe);
        assert!(states[1].rich, "pending IME was interrupted by Save As");
        if !states[0].rich {
            break;
        }
        assert!(Instant::now() < deadline, "the other view did not switch");
    }
    harness.key(&mut core, "f5");
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        harness.display_frame(&mut core);
        let after = harness.samples(&mut core, &probe);
        if after
            .iter()
            .all(|view| !view.rich && view.pending_mode.is_none())
        {
            for (view, before) in after.iter().zip(&before) {
                assert_eq!(view.path.as_deref(), Some(copy.as_path()));
                assert_eq!(
                    (&view.selections, view.active),
                    (&before.selections, before.active)
                );
                assert_eq!((view.revision, view.token), (before.revision, before.token));
            }
            break;
        }
        assert!(Instant::now() < deadline, "composed view did not switch");
    }

    harness.key(&mut core, "ctrl+shift+s");
    let picker = harness.picker(&mut core, "另存为新文件");
    choose(&mut core, picker, &markdown);
    let _ = harness.wait_for_save(&mut core, &probe, &markdown);
    harness.key(&mut core, "f2");
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        harness.display_frame(&mut core);
        let states = harness.samples(&mut core, &probe);
        if states.iter().any(|view| view.active && view.rich) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "new Markdown path did not enable rich mode"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    drop(core);
    for path in [original, copy, markdown] {
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(path).unwrap();
    }
    assert_eq!(std::fs::read(&neighbor).unwrap(), b"untouched");
    std::fs::remove_file(neighbor).unwrap();
    std::fs::remove_dir(root).unwrap();
}

enum SaveAsTransition {
    BodyFocused,
    ChromeFocused,
    CloseAndReopen,
}

fn plain_text_save_as_transition(transition: SaveAsTransition) {
    let root = std::env::temp_dir().join(format!(
        "texzi-save-as-transition-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let original = root.join("note.md");
    let copy = root.join("note.txt");
    let bytes = b"# Heading\r\n\r\nBody text\n";
    std::fs::write(&original, bytes).unwrap();
    let source_path = original.canonicalize().unwrap();
    let (started, publication) = mpsc::channel();
    let (publish, resume) = mpsc::channel();
    let probe = Rc::new(Probe {
        pause: RefCell::new(Some(Box::new(move |_| {
            started.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(10)).unwrap();
        }))),
        configure: RefCell::new(Some(Box::new(move |shell| {
            let doc = shell
                .open_canonical_with_view(
                    source_path,
                    Some(session_recovery::EditorView::for_pending(false, None)),
                )
                .unwrap();
            shell
                .docs
                .update(|docs| docs.retain(|entry| entry.id == doc.id));
            doc.source.go_to_line_column(3, 5).unwrap();
            doc.gate.to_rich();
            let close = shell.clone();
            on_key("f4", move |_| close.close_tab(doc.id));
            let reopen = shell.clone();
            on_key("f5", move |_| reopen.run("texzi.tab.reopenClosed"));
        }))),
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    let rich_input = harness.source_input.unwrap();
    assert!(harness.sample(&mut core, &probe).rich_focused);
    harness.key(&mut core, "ctrl+shift+s");
    let picker = harness.picker(&mut core, "另存为新文件");
    assert!(core.component_event(
        ROOT_ID,
        EventKind::FileRequest,
        &EventPayload::file_answer(picker, vec![copy.clone()]),
    ));
    let deadline = Instant::now() + Duration::from_secs(8);
    while publication.try_recv().is_err() {
        harness.display_frame(&mut core);
        assert!(Instant::now() < deadline, "save did not reach publication");
        std::thread::sleep(Duration::from_millis(5));
    }
    harness.display_frame(&mut core);

    if matches!(transition, SaveAsTransition::ChromeFocused) {
        let chrome = harness
            .labels
            .iter()
            .find_map(|(id, label)| label.starts_with("转到行与列，当前第 ").then_some(*id))
            .unwrap();
        assert!(core.component_event(rich_input, EventKind::Blur, &EventPayload::None));
        core.set_states(chrome, nsh_core::tailwind::state::FOCUSED);
        harness.drain(&mut core);
        assert!(!harness.sample(&mut core, &probe).rich_focused);
        harness.focus = Some(chrome);
    }
    let focus_before = harness.focus;
    publish.send(()).unwrap();
    let saved = harness.wait_for_save(&mut core, &probe, &copy);
    assert_eq!(saved[0].path.as_deref(), Some(copy.as_path()));
    assert!(!saved[0].dirty);

    if matches!(transition, SaveAsTransition::CloseAndReopen) {
        assert!(saved[0].rich, "expected the frame-delayed conversion");
        harness.key(&mut core, "f4");
        assert!(
            harness
                .samples(&mut core, &probe)
                .iter()
                .all(|state| state.path.as_deref() != Some(copy.as_path()))
        );
        for _ in 0..3 {
            harness.display_frame(&mut core);
        }
        harness.key(&mut core, "f5");
        // The file is checked on a worker before its tab comes back.
        let deadline = Instant::now() + Duration::from_secs(8);
        while harness
            .samples(&mut core, &probe)
            .iter()
            .all(|state| state.path.as_deref() != Some(copy.as_path()))
        {
            assert!(Instant::now() < deadline, "the tab never came back");
            harness.display_frame(&mut core);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        harness.display_frame(&mut core);
        let state = harness.sample(&mut core, &probe);
        if !state.rich {
            break;
        }
        assert!(Instant::now() < deadline, "plain-text document stayed rich");
        std::thread::sleep(Duration::from_millis(5));
    }
    for _ in 0..3 {
        harness.display_frame(&mut core);
    }
    let source_input = harness.source_input.unwrap();
    assert_ne!(rich_input, source_input);
    match transition {
        SaveAsTransition::BodyFocused => assert_eq!(harness.focus, Some(source_input)),
        SaveAsTransition::ChromeFocused => {
            assert_eq!(harness.focus, focus_before);
            assert!(!harness.input_autofocus[&source_input]);
        }
        SaveAsTransition::CloseAndReopen => {
            let state = harness.sample(&mut core, &probe);
            assert!(state.active);
            assert_eq!(&state.selections, &[(15, 15)]);
            assert_eq!(state.source_cursor.as_deref(), Some("行 3，列 5"));
            assert_eq!(harness.focus, Some(source_input));
        }
    }
    assert_eq!(std::fs::read(&original).unwrap(), bytes);
    assert_eq!(std::fs::read(&copy).unwrap(), bytes);
    drop(core);
    std::fs::remove_file(original).unwrap();
    std::fs::remove_file(copy).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn save_as_retiring_rich_editor_does_not_take_focus_from_status_chrome() {
    plain_text_save_as_transition(SaveAsTransition::ChromeFocused);
}

#[test]
fn save_as_retiring_rich_editor_transfers_its_own_focus() {
    plain_text_save_as_transition(SaveAsTransition::BodyFocused);
}

#[test]
fn save_as_retiring_rich_editor_can_close_before_frame_and_reopen_as_source() {
    plain_text_save_as_transition(SaveAsTransition::CloseAndReopen);
}

#[test]
fn save_as_original_ordinary_path_uses_checked_replacement() {
    let root = std::env::temp_dir().join(format!("texzi-save-as-original-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let via = root.join("via");
    std::fs::create_dir(&via).unwrap();
    let actual = root.join("note.txt");
    std::fs::write(&actual, b"before").unwrap();
    // Different parent spellings must be verified even on volumes where
    // Windows does not generate 8.3 names.
    let original = via.join("..").join("note.txt");
    let canonical = actual.canonicalize().unwrap();
    assert_eq!(original.canonicalize().unwrap(), canonical);
    assert_ne!(original, canonical);
    let probe = Rc::new(Probe {
        auto_save: Some((canonical, "off")),
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    harness.change_input(&mut core, "!");
    harness.key(&mut core, "ctrl+shift+s");
    let picker = harness.picker(&mut core, "另存为新文件");
    assert!(core.component_event(
        ROOT_ID,
        EventKind::FileRequest,
        &EventPayload::file_answer(picker, vec![original.clone()]),
    ));
    let saved = harness
        .wait_for_save(&mut core, &probe, &original)
        .pop()
        .unwrap();
    assert_eq!(saved.path.as_deref(), Some(original.as_path()));
    assert!(!saved.dirty);
    assert_eq!(std::fs::read(&actual).unwrap(), b"!before");
    drop(core);
    std::fs::remove_file(actual).unwrap();
    std::fs::remove_dir(via).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn save_as_existing_target_checks_confirmation_and_disk_outcome() {
    let root = std::env::temp_dir().join(format!(
        "texzi-save-as-confirm-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    for case in ["confirm", "cancel", "read-only", "external"] {
        let directory = root.join(case);
        std::fs::create_dir(&directory).unwrap();
        let original = directory.join("原件 note.txt");
        let target = directory.join("副本 note.txt");
        let displaced = directory.join("old target.txt");
        std::fs::write(&original, b"\xef\xbb\xbfbefore\r\nnext\n").unwrap();
        std::fs::write(&target, b"occupied").unwrap();
        if case == "read-only" {
            let mut permissions = target.metadata().unwrap().permissions();
            permissions.set_readonly(true);
            std::fs::set_permissions(&target, permissions).unwrap();
        }
        let probe = Rc::new(Probe {
            auto_save: Some((original.clone(), "off")),
            ..Probe::default()
        });
        let (_runtime, mut core, mut harness) = open_shell(&probe);
        harness.change_input(&mut core, "!");
        harness.key(&mut core, "ctrl+shift+s");
        let picker = harness.picker(&mut core, "另存为新文件");
        assert!(core.component_event(
            ROOT_ID,
            EventKind::FileRequest,
            &EventPayload::file_answer(picker, vec![target.clone()]),
        ));

        let deadline = Instant::now() + Duration::from_secs(12);
        let confirmation = loop {
            harness.display_frame(&mut core);
            if let Some(dialog) = harness
                .commands
                .drain(..)
                .find_map(|command| match command {
                    Command::Dialog(dialog)
                        if dialog.title.as_deref() == Some("覆盖已有文件？") =>
                    {
                        Some(dialog)
                    }
                    _ => None,
                })
            {
                break dialog;
            }
            assert!(
                Instant::now() < deadline,
                "{case}: no accessible overwrite confirmation with safe initial focus"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(confirmation.cancelable);
        assert!(
            confirmation
                .message
                .as_deref()
                .unwrap()
                .contains(target.to_str().unwrap())
        );
        assert_eq!(confirmation.buttons.len(), 2);
        assert_eq!(confirmation.buttons[0].text, "取消覆盖");
        assert_eq!(
            confirmation.buttons[0].style,
            nsh_core::element::DialogButtonStyle::Cancel
        );
        assert_eq!(confirmation.buttons[1].text, "覆盖文件");
        assert_eq!(
            confirmation.buttons[1].style,
            nsh_core::element::DialogButtonStyle::Destructive
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"occupied");
        if case == "external" {
            std::fs::rename(&target, &displaced).unwrap();
            std::fs::write(&target, b"external replacement").unwrap();
        }
        assert!(core.component_event(
            ROOT_ID,
            EventKind::Dialog,
            &EventPayload::Map(vec![
                ("id", PayloadValue::Number(f64::from(confirmation.id))),
                (
                    "index",
                    PayloadValue::Number(if case == "cancel" { 0.0 } else { 1.0 })
                ),
            ]),
        ));

        if case == "confirm" {
            let completed = harness
                .wait_for_save(&mut core, &probe, &target)
                .pop()
                .unwrap();
            assert_eq!(completed.path.as_deref(), Some(target.as_path()));
            assert!(!completed.dirty);
            assert_eq!(
                std::fs::read(&target).unwrap(),
                b"\xef\xbb\xbf!before\r\nnext\n"
            );
            let runtime = nsh_core::element::Runtime::default();
            let _entered = runtime.enter();
            let reopened = NativeView::open_file(&target).unwrap();
            assert_eq!(
                reopened.snapshot().unwrap().rope.to_string(),
                "!before\nnext\n"
            );
        } else {
            if case != "cancel" {
                // Retry must reuse the original overwrite proof, even after the
                // confirmed path was replaced. A second prompt must still appear.
                for choice in ["重试", "取消"] {
                    let deadline = Instant::now() + Duration::from_secs(12);
                    let dialog = loop {
                        harness.display_frame(&mut core);
                        if let Some(dialog) =
                            harness
                                .commands
                                .drain(..)
                                .find_map(|command| match command {
                                    Command::Dialog(dialog)
                                        if dialog.title.as_deref() == Some("保存失败") =>
                                    {
                                        Some(dialog)
                                    }
                                    _ => None,
                                })
                        {
                            break dialog;
                        }
                        assert!(Instant::now() < deadline, "{case}: no save failure");
                        std::thread::sleep(Duration::from_millis(5));
                    };
                    let index = dialog
                        .buttons
                        .iter()
                        .position(|button| button.text == choice)
                        .unwrap();
                    assert!(core.component_event(
                        ROOT_ID,
                        EventKind::Dialog,
                        &EventPayload::Map(vec![
                            ("id", PayloadValue::Number(dialog.id as f64)),
                            ("index", PayloadValue::Number(index as f64)),
                        ]),
                    ));
                }
            }
            let pending = harness
                .wait_for_notice(&mut core, &probe, "已取消保存")
                .pop()
                .unwrap();
            assert_eq!(pending.path.as_deref(), Some(original.as_path()));
            assert!(pending.dirty && pending.receipt.is_none());
            if case == "external" {
                assert_eq!(std::fs::read(&displaced).unwrap(), b"occupied");
                assert_eq!(std::fs::read(&target).unwrap(), b"external replacement");
            } else {
                assert_eq!(std::fs::read(&target).unwrap(), b"occupied");
            }
        }
        assert_eq!(
            std::fs::read(&original).unwrap(),
            b"\xef\xbb\xbfbefore\r\nnext\n"
        );
        if case == "read-only" {
            let mut permissions = target.metadata().unwrap().permissions();
            permissions.set_readonly(false);
            std::fs::set_permissions(&target, permissions).unwrap();
        }
        drop(core);
    }
}

#[test]
fn source_input_during_real_menu_save_keeps_newer_revision_dirty() {
    let root = std::env::temp_dir().join(format!(
        "texzi-app-save-overlap-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let destination = root.join("overlap.txt");
    let (started_tx, started_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let ui = std::thread::current().id();
    let probe = Rc::new(Probe {
        pause: RefCell::new(Some(Box::new(move |capture: &Snapshot| {
            assert_ne!(ui, std::thread::current().id());
            started_tx.send(capture.clone()).unwrap();
            resume_rx.recv_timeout(Duration::from_secs(15)).unwrap();
        }))),
        states: RefCell::new(Vec::new()),
        auto_save: None,
        next_file: None,
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    harness.change_input(&mut core, "N");
    let n = harness.sample(&mut core, &probe);
    assert_eq!(n.bytes, b"N");
    assert!(n.dirty);
    harness.key(&mut core, "ctrl+s");
    let picker = harness
        .commands
        .drain(..)
        .find_map(|command| match command {
            Command::FileRequest { id, request }
                if matches!(*request, nsh_core::file_dialog::FileRequest::SaveDialog(_)) =>
            {
                Some(id)
            }
            _ => None,
        })
        .unwrap();
    harness.focus = None;
    assert!(core.component_event(
        ROOT_ID,
        EventKind::FileRequest,
        &EventPayload::file_answer(picker, vec![destination.clone()])
    ));
    let deadline = Instant::now() + Duration::from_secs(12);
    let capture = loop {
        harness.drain(&mut core);
        if let Ok(capture) = started_rx.try_recv() {
            break capture;
        }
        assert!(
            Instant::now() < deadline,
            "publication worker did not reach the test barrier"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!((capture.revision, capture.token), (n.revision, n.token));
    assert!(!destination.exists());
    assert_eq!(harness.focus, harness.source_input);
    harness.change_input(&mut core, "N+1");
    let newer = harness.sample(&mut core, &probe);
    assert_eq!(newer.bytes, b"N+1");
    assert!(newer.dirty && newer.path.is_none());
    assert_eq!(newer.revision.0, n.revision.0 + 1);
    assert_ne!(newer.token, n.token);
    resume_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    let accepted = loop {
        let state = harness.sample(&mut core, &probe);
        if state.path.as_ref() == Some(&destination) {
            break state;
        }
        assert!(
            Instant::now() < deadline,
            "save receipt was not accepted: {}",
            state.notice
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(std::fs::read(&destination).unwrap(), b"N");
    assert_eq!(accepted.bytes, b"N+1");
    assert_eq!(
        (accepted.revision, accepted.token),
        (newer.revision, newer.token)
    );
    assert!(accepted.dirty);
    let receipt = accepted.receipt.unwrap();
    assert_eq!(receipt.saved_path, destination);
    assert_eq!(receipt.saved_revision, Some(n.revision.0));
    assert!(receipt.newer_edits_at_completion);
    eprintln!(
        "save overlap: captured={:?}, newer={:?}, accepted={:?}, disk=N, dirty={}",
        n.revision, newer.revision, accepted.revision, accepted.dirty
    );
    drop(core);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn earlier_named_save_does_not_replace_the_active_same_name_documents_state() {
    let root = std::env::temp_dir().join(format!("texzi-same-name-save-{}", std::process::id()));
    let first = root.join("east").join("notes.txt");
    let second = root.join("west").join("notes.txt");
    for (path, bytes) in [(&first, b"A"), (&second, b"B")] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    let (started_tx, started_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let probe = Rc::new(Probe {
        pause: RefCell::new(Some(Box::new(move |capture| {
            started_tx.send(capture.revision).unwrap();
            resume_rx.recv_timeout(Duration::from_secs(15)).unwrap();
        }))),
        states: RefCell::new(Vec::new()),
        auto_save: Some((first.clone(), "off")),
        next_file: Some(second.clone()),
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    harness.key(&mut core, "f6");
    harness.key(&mut core, "ctrl+pageup");
    assert!(
        harness
            .samples(&mut core, &probe)
            .iter()
            .any(|state| { state.active && state.path.as_ref() == Some(&first) })
    );
    harness.change_input(&mut core, "1");
    harness.key(&mut core, "ctrl+s");
    let deadline = Instant::now() + Duration::from_secs(10);
    let revision = loop {
        harness.drain(&mut core);
        if let Ok(revision) = started_rx.try_recv() {
            break revision;
        }
        assert!(Instant::now() < deadline, "save did not reach publication");
        std::thread::sleep(Duration::from_millis(5));
    };
    harness.change_input(&mut core, "2");
    harness.key(&mut core, "ctrl+pagedown");
    let states = harness.samples(&mut core, &probe);
    assert!(
        states
            .iter()
            .any(|state| { state.active && state.path.as_ref() == Some(&second) && !state.dirty })
    );
    resume_tx.send(()).unwrap();
    let states = harness.wait_for_save(&mut core, &probe, &first);
    let a = states
        .iter()
        .find(|state| state.path.as_ref() == Some(&first))
        .unwrap();
    let b = states
        .iter()
        .find(|state| state.path.as_ref() == Some(&second))
        .unwrap();
    assert!(!a.active && a.dirty && a.revision.0 > revision.0);
    assert!(b.active && !b.dirty);
    let receipt = b.receipt.as_ref().unwrap();
    assert_eq!(receipt.saved_path, first);
    assert_eq!(receipt.saved_revision, Some(revision.0));
    assert!(receipt.newer_edits_at_completion);
    assert_eq!(std::fs::read(&first).unwrap(), b"1A");
    assert_eq!(std::fs::read(&second).unwrap(), b"B");
    drop(core);
    for path in [first, second] {
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(path.parent().unwrap()).unwrap();
    }
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn named_auto_save_uses_the_configured_trigger_and_protects_external_changes() {
    for mode in ["afterDelay", "onFocusChange"] {
        let root =
            std::env::temp_dir().join(format!("texzi-auto-save-{}-{mode}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("named.txt");
        std::fs::write(&path, "original").unwrap();
        let probe = Rc::new(Probe {
            pause: RefCell::new(None),
            states: RefCell::new(Vec::new()),
            auto_save: Some((path.clone(), mode)),
            next_file: None,
            ..Probe::default()
        });
        let (_runtime, mut core, mut harness) = open_shell(&probe);
        harness.change_input(&mut core, "!");
        let local = harness.sample(&mut core, &probe).bytes;
        assert_eq!(local, b"!original");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
        let blur = |core: &mut Core<ApproxTextEngine>, harness: &mut Harness| {
            if mode == "onFocusChange" {
                core.component_event(
                    harness.source_input.unwrap(),
                    EventKind::Blur,
                    &EventPayload::None,
                );
                harness.drain(core);
            }
        };
        blur(&mut core, &mut harness);
        let saved = harness
            .wait_for_save(&mut core, &probe, &path)
            .pop()
            .unwrap();
        assert!(!saved.dirty);
        assert_eq!(std::fs::read(&path).unwrap(), local);

        std::fs::write(&path, "external").unwrap();
        core.component_event(
            harness.source_input.unwrap(),
            EventKind::Focus,
            &EventPayload::None,
        );
        harness.change_input(&mut core, "?");
        blur(&mut core, &mut harness);
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            harness.drain(&mut core);
            let actual = harness.sample(&mut core, &probe);
            if actual.notice.starts_with("已暂停 named.txt 的自动保存") {
                assert!(actual.dirty);
                break;
            }
            assert!(Instant::now() < deadline, "{}", actual.notice);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}

#[test]
fn leaving_a_document_by_keyboard_saves_when_the_editor_is_unmounted() {
    let directory =
        std::env::temp_dir().join(format!("texzi-autosave-tab-blur-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let first = directory.join("other.txt");
    let second = directory.join("named.txt");
    std::fs::write(&first, "other").unwrap();
    std::fs::write(&second, "before").unwrap();
    let probe = Rc::new(Probe {
        pause: RefCell::new(None),
        states: RefCell::new(Vec::new()),
        auto_save: Some((first.clone(), "onFocusChange")),
        next_file: Some(second.clone()),
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    harness.key(&mut core, "f6");
    assert!(core.component_event(
        harness.source_input.unwrap(),
        EventKind::Focus,
        &EventPayload::None
    ));
    harness.change_input(&mut core, "!");
    assert_eq!(harness.sample(&mut core, &probe).bytes, b"!before");
    assert_eq!(std::fs::read(&second).unwrap(), b"before");

    // The real tab-navigation route replaces the mounted editor. No native Blur is injected.
    harness.key(&mut core, "ctrl+pageup");
    let saved = harness
        .wait_for_save(&mut core, &probe, &second)
        .pop()
        .unwrap();
    assert!(!saved.dirty);
    assert_eq!(std::fs::read(&second).unwrap(), b"!before");
    assert_eq!(std::fs::read(&first).unwrap(), b"other");
    std::fs::remove_file(first).unwrap();
    std::fs::remove_file(second).unwrap();
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn mode_controls_keep_focus_autosave_for_a_real_document_leave() {
    let directory =
        std::env::temp_dir().join(format!("texzi-mode-autosave-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("notes.md");
    let neighbor = directory.join("neighbor.txt");
    std::fs::write(&path, b"original\r\n").unwrap();
    std::fs::write(&neighbor, b"neighbor\n").unwrap();
    let probe = Rc::new(Probe {
        auto_save: Some((path.clone(), "onFocusChange")),
        next_file: Some(neighbor.clone()),
        configure: RefCell::new(Some(Box::new(|shell| {
            shell.current().unwrap().gate.to_source();
        }))),
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    let source = harness.source_input.unwrap();
    core.set_states(source, FOCUSED);
    harness.drain(&mut core);
    harness.change_input(&mut core, "!");
    let edited = harness.sample(&mut core, &probe).bytes;
    assert_eq!(edited, b"!original\r\n");

    let label_id = |harness: &Harness, label: &str| {
        harness
            .labels
            .iter()
            .find(|(_, value)| value.as_str() == label)
            .map(|(&id, _)| id)
            .unwrap()
    };
    let settle = |core: &mut Core<ApproxTextEngine>, harness: &mut Harness, step: &str| {
        let until = Instant::now() + Duration::from_millis(220);
        while Instant::now() < until {
            harness.display_frame(core);
            std::thread::sleep(Duration::from_millis(4));
        }
        assert_eq!(std::fs::read(&path).unwrap(), b"original\r\n", "{step}");
        let state = harness.sample(core, &probe);
        assert!(state.dirty && state.receipt.is_none(), "{step}");
    };
    let transfer_focus = |core: &mut Core<ApproxTextEngine>, from, to| {
        core.set_states(from, 0);
        core.component_event(from, EventKind::Blur, &EventPayload::None);
        core.set_states(to, FOCUSED);
        core.component_event(to, EventKind::Focus, &EventPayload::None);
    };
    let language = label_id(&harness, "选择语言模式（当前：Markdown · 纯文本）");
    transfer_focus(&mut core, source, language);
    settle(&mut core, &mut harness, "held language button");
    assert!(core.component_event(language, EventKind::Press, &EventPayload::None));
    settle(&mut core, &mut harness, "opened language panel");
    let search = label_id(&harness, "筛选语言模式");
    transfer_focus(&mut core, language, search);
    settle(&mut core, &mut harness, "language search focus");
    let cancel = label_id(&harness, "取消语言选择");
    assert!(core.component_event(cancel, EventKind::Press, &EventPayload::None));
    transfer_focus(&mut core, search, source);
    settle(&mut core, &mut harness, "cancelled language selection");

    let mode = label_id(&harness, "切换到富文本");
    transfer_focus(&mut core, source, mode);
    settle(&mut core, &mut harness, "held mode button");
    assert!(core.component_event(mode, EventKind::Press, &EventPayload::None));
    settle(&mut core, &mut harness, "switched editor mode");
    assert!(harness.sample(&mut core, &probe).rich);

    harness.key(&mut core, "f6");
    let states = harness.wait_for_save(&mut core, &probe, &path);
    assert!(states.last().unwrap().active);
    assert_eq!(std::fs::read(&path).unwrap(), edited);
    assert_eq!(std::fs::read(&neighbor).unwrap(), b"neighbor\n");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(neighbor).unwrap();
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn a_mode_button_in_the_other_group_preserves_real_focus_autosave() {
    let root =
        std::env::temp_dir().join(format!("texzi-mode-autosave-group-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let first = root.join("left.md");
    let second = root.join("right.md");
    std::fs::write(&first, b"left\r\n").unwrap();
    std::fs::write(&second, b"right\n").unwrap();
    let right_file = second.clone();
    let probe = Rc::new(Probe {
        auto_save: Some((first.clone(), "onFocusChange")),
        configure: RefCell::new(Some(Box::new(move |shell| {
            let left = shell.current().unwrap();
            left.gate.to_source();
            let old = left.source.snapshot().unwrap();
            left.source
                .edit(
                    old.revision,
                    old.view_epoch,
                    vec![(0..0, "!".into())],
                    old.selections,
                    nsh_base::editor::ExternalEditKind::Typing,
                )
                .unwrap();
            shell.open_canonical_file(right_file).unwrap();
            let right = shell.current().unwrap();
            right.gate.to_source();
            shell.mount_split(&right, false).unwrap();
            shell.activate_primary(left.id);
        }))),
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    let id = |harness: &Harness, wanted: &str| {
        harness
            .labels
            .iter()
            .find(|(_, name)| name.as_str() == wanted)
            .map(|(&id, _)| id)
            .unwrap()
    };
    let language = id(&harness, "选择语言模式（当前：Markdown · 纯文本）");
    assert!(core.component_event(language, EventKind::Press, &EventPayload::None));
    harness.display_frame(&mut core);
    let search = id(&harness, "筛选语言模式");
    core.set_states(search, FOCUSED);
    core.component_event(search, EventKind::Focus, &EventPayload::None);
    harness.display_frame(&mut core);
    assert_eq!(std::fs::read(&first).unwrap(), b"left\r\n");
    let modes: Vec<_> = harness
        .labels
        .iter()
        .filter(|(_, name)| name.as_str() == "切换到富文本")
        .filter_map(|(&id, _)| core.measure(id).map(|m| (id, m.page.x.0)))
        .collect();
    assert_eq!(modes.len(), 2);
    let right_mode = modes.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0;
    core.set_states(search, 0);
    core.component_event(search, EventKind::Blur, &EventPayload::None);
    core.set_states(right_mode, FOCUSED);
    core.component_event(right_mode, EventKind::Focus, &EventPayload::None);
    harness.display_frame(&mut core);
    assert!(core.component_event(right_mode, EventKind::Press, &EventPayload::None));
    let windows = harness.wait_for_save(&mut core, &probe, &first);
    assert_eq!(
        windows
            .iter()
            .find(|window| window.active)
            .unwrap()
            .path
            .as_ref(),
        Some(&second)
    );
    assert_eq!(std::fs::read(&first).unwrap(), b"!left\r\n");
    assert_eq!(std::fs::read(&second).unwrap(), b"right\n");
    std::fs::remove_file(first).unwrap();
    std::fs::remove_file(second).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn delayed_auto_save_survives_other_tabs_and_an_edit_during_publication() {
    let root = std::env::temp_dir().join(format!("texzi-auto-save-overlap-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let first = root.join("first.txt");
    let second = root.join("second.txt");
    std::fs::write(&first, "A").unwrap();
    std::fs::write(&second, "B").unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let probe = Rc::new(Probe {
        pause: RefCell::new(Some(Box::new(move |capture: &Snapshot| {
            started_tx.send(capture.body.to_utf8()).unwrap();
            resume_rx.recv_timeout(Duration::from_secs(12)).unwrap();
        }))),
        states: RefCell::new(Vec::new()),
        auto_save: Some((first.clone(), "afterDelay")),
        next_file: Some(second.clone()),
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    harness.change_input(&mut core, "1");
    let first_revision = harness.sample(&mut core, &probe).bytes;
    assert_eq!(first_revision, b"1A");
    harness.key(&mut core, "f6");
    core.component_event(
        harness.source_input.unwrap(),
        EventKind::Focus,
        &EventPayload::None,
    );
    harness.change_input(&mut core, "2");
    let second_revision = harness.sample(&mut core, &probe).bytes;
    assert_eq!(second_revision, b"2B");
    let deadline = Instant::now() + Duration::from_secs(9);
    loop {
        harness.drain(&mut core);
        if let Ok(bytes) = started_rx.try_recv() {
            assert_eq!(bytes, first_revision);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the second edit must not cancel A's timer"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    harness.key(&mut core, "ctrl+pageup");
    core.component_event(
        harness.source_input.unwrap(),
        EventKind::Focus,
        &EventPayload::None,
    );
    harness.change_input(&mut core, "3");
    let new_first_revision = harness
        .samples(&mut core, &probe)
        .into_iter()
        .find(|state| state.path.as_ref() == Some(&first))
        .unwrap()
        .bytes;
    assert_ne!(first_revision, new_first_revision);
    assert_eq!(std::fs::read(&first).unwrap(), b"A");
    resume_tx.send(()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(9);
    loop {
        harness.drain(&mut core);
        let states = harness.samples(&mut core, &probe);
        let a = states
            .iter()
            .find(|state| state.path.as_ref() == Some(&first))
            .unwrap();
        let b = states
            .iter()
            .find(|state| state.path.as_ref() == Some(&second))
            .unwrap();
        if !a.dirty && !b.dirty {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "pending automatic saves must complete and catch up"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(std::fs::read(&first).unwrap(), new_first_revision);
    assert_eq!(std::fs::read(&second).unwrap(), second_revision);
    std::fs::remove_file(first).unwrap();
    std::fs::remove_file(second).unwrap();
    std::fs::remove_dir(root).unwrap();
}

pub(super) fn replace_with_backup(
    path: &std::path::Path,
    new: &std::path::Path,
    backup: &std::path::Path,
) {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &std::path::Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (path, new, backup) = (wide(path), wide(new), wide(backup));
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::ReplaceFileW(
            path.as_ptr(),
            new.as_ptr(),
            backup.as_ptr(),
            0,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
}

#[test]
fn atomic_backup_manual_save() {
    atomic_backup_dirty("off");
}

#[test]
fn atomic_backup_delayed_save() {
    atomic_backup_dirty("afterDelay");
}

fn atomic_backup_dirty(mode: &'static str) {
    let root = std::env::temp_dir().join(format!("atomic-backup-{}-{mode}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("named.txt");
    let backup = root.join("named.txt.bak-atomic");
    let incoming = root.join("incoming.txt");
    std::fs::write(&path, b"original").unwrap();
    std::fs::write(&incoming, b"external").unwrap();
    let path = path.canonicalize().unwrap();
    let probe = Rc::new(Probe {
        auto_save: Some((path.clone(), mode)),
        configure: RefCell::new(Some(Box::new(|shell| {
            let watcher = shell.clone();
            on_key("f5", move |_| watcher.check_open_file_locations());
        }))),
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    harness.change_input(&mut core, "!");
    replace_with_backup(&path, &incoming, &backup);
    harness.key(&mut core, "f5");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        harness.display_frame(&mut core);
        let state = harness.sample(&mut core, &probe);
        if !state.checking {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(4));
    }
    if mode == "off" {
        harness.key(&mut core, "ctrl+s");
    }
    let mut cancelled = false;
    loop {
        harness.display_frame(&mut core);
        let state = harness.sample(&mut core, &probe);
        if state.notice.starts_with("已暂停 named.txt 的自动保存")
            || state.notice == "已取消保存"
            || !state.dirty
        {
            let saved = std::fs::read(&backup).unwrap();
            eprintln!(
                "path={:?} dirty={} backup={saved:?} notice={}",
                state.path, state.dirty, state.notice
            );
            assert_eq!(saved, b"original");
            assert_eq!(state.path.as_ref(), Some(&path));
            assert!(state.dirty);
            assert_eq!(state.bytes, b"!original");
            assert_eq!(cancelled, mode == "off");
            break;
        }
        if let Some(d) = harness.commands.drain(..).find_map(|c| {
            if let Command::Dialog(d) = c {
                Some(d)
            } else {
                None
            }
        }) {
            assert_eq!(mode, "off");
            assert!(!cancelled);
            assert!(d.buttons.iter().any(|b| b.text.contains("比较")));
            let i = d.buttons.iter().position(|b| b.text == "取消").unwrap();
            assert!(core.component_event(
                ROOT_ID,
                EventKind::Dialog,
                &EventPayload::Map(vec![
                    ("id", PayloadValue::Number(d.id as f64)),
                    ("index", PayloadValue::Number(i as f64))
                ])
            ));
            cancelled = true;
        }
        assert!(Instant::now() < deadline, "{}", state.notice);
        std::thread::sleep(Duration::from_millis(4));
    }
    drop(core);
    assert_eq!(std::fs::read(&path).unwrap(), b"external");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(backup).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn save_failure_uses_paragraphs() {
    let text = crate::i18n::format("dialog.incomplete", &[("message", &"draft")]);
    assert!(text.starts_with("draft\n"), "{text:?}");
}

#[test]
fn external_conflict_requires_comparison_and_a_separate_destructive_confirmation() {
    for direct in [false, true] {
        for (choice, confirm, stale) in [
            ("重载磁盘版本", true, false),
            ("重载磁盘版本", true, true),
            ("覆盖磁盘版本", true, false),
            ("覆盖磁盘版本", true, true),
            ("覆盖磁盘版本", false, false),
        ] {
            let root = std::env::temp_dir().join(format!(
                "external-choice-{}-{choice}-{confirm}-{stale}",
                std::process::id()
            ));
            std::fs::create_dir(&root).unwrap();
            let path = root.join("note.txt");
            std::fs::write(&path, b"base\nsame\nlocalTail").unwrap();
            // TEMP may contain an 8.3 alias. Compare the entire displayed
            // path against the long name the document actually opened.
            let opened = path.canonicalize().unwrap();
            let expected_path = display_path(&opened);
            let probe = Rc::new(Probe {
                auto_save: Some((opened, "off")),
                ..Probe::default()
            });
            let (_runtime, mut core, mut harness) = open_shell(&probe);
            harness.change_input(&mut core, "X");
            std::fs::write(&path, b"disk\nsame\notherTail").unwrap();
            harness.key(&mut core, "ctrl+s");
            let deadline = Instant::now() + Duration::from_secs(10);
            let answers = [
                "比较磁盘版本",
                "下一处",
                "上一处",
                choice,
                if confirm { choice } else { "取消" },
            ];
            let start = if direct { 3 } else { 0 };
            for (step, answer) in answers.into_iter().enumerate().skip(start) {
                let dialog = loop {
                    harness.display_frame(&mut core);
                    if let Some(dialog) = harness.commands.drain(..).find_map(|c| {
                        if let Command::Dialog(d) = c {
                            Some(d)
                        } else {
                            None
                        }
                    }) {
                        break dialog;
                    }
                    assert!(Instant::now() < deadline, "{choice} step {step}");
                    std::thread::sleep(Duration::from_millis(4));
                };
                let draft = harness.sample(&mut core, &probe);
                assert!(draft.dirty);
                assert_eq!(draft.bytes, b"Xbase\nsame\nlocalTail");
                assert_eq!(std::fs::read(&path).unwrap(), b"disk\nsame\notherTail");
                if step == start {
                    assert!(dialog.cancelable);
                    let lines: Vec<_> = dialog.message.as_deref().unwrap().lines().collect();
                    assert_eq!(lines.len(), 3);
                    assert_eq!(lines[1], expected_path);
                    assert_eq!(
                        dialog.buttons.iter().map(|b| &*b.text).collect::<Vec<_>>(),
                        ["比较磁盘版本", "重载磁盘版本", "覆盖磁盘版本", "取消"]
                    );
                    assert!(matches!(
                        dialog.buttons[3].style,
                        nsh_core::element::DialogButtonStyle::Cancel
                    ));
                }
                if !direct && (1..=3).contains(&step) {
                    assert_eq!(dialog.title.as_deref(), Some("比较磁盘版本 · note"));
                }
                if step == 2 {
                    let message = dialog.message.as_ref().unwrap();
                    assert!(
                        message.contains("localTail") && message.contains("otherTail"),
                        "{message}"
                    );
                }
                if !direct && (step == 1 || step == 3) {
                    let message = dialog.message.as_ref().unwrap();
                    assert!(
                        message.contains("Xbase") && message.contains("disk"),
                        "{message}"
                    );
                }
                if stale && step == 4 {
                    std::fs::write(&path, b"next\nsame\nthirdTail").unwrap();
                }
                let index = dialog
                    .buttons
                    .iter()
                    .position(|button| button.text == answer)
                    .unwrap();
                assert!(core.component_event(
                    ROOT_ID,
                    EventKind::Dialog,
                    &EventPayload::Map(vec![
                        ("id", PayloadValue::Number(dialog.id as f64)),
                        ("index", PayloadValue::Number(index as f64))
                    ])
                ));
            }
            loop {
                harness.display_frame(&mut core);
                // F7 snapshots the state before its own drain can deliver a new
                // dialog. Compare only dialogs already committed at that point.
                let shown = harness.commands.iter().find_map(|cmd| match cmd {
                    Command::Dialog(d) => Some(d.title.clone()),
                    _ => None,
                });
                let state = harness.sample(&mut core, &probe);
                if stale {
                    assert!(state.dirty);
                    assert_eq!(state.bytes, b"Xbase\nsame\nlocalTail");
                    assert_eq!(std::fs::read(&path).unwrap(), b"next\nsame\nthirdTail");
                    if let Some(shown) = shown {
                        let title = if choice == "重载磁盘版本" {
                            "保存失败"
                        } else {
                            "磁盘上的文件已被其他程序修改"
                        };
                        assert_eq!(shown.as_deref(), Some(title));
                        assert!(!state.notice.contains("正在保存"));
                        break;
                    }
                } else if !confirm || !state.dirty {
                    assert_eq!(state.dirty, !confirm);
                    let reload = choice == "重载磁盘版本";
                    assert!(!state.notice.contains("正在保存"), "{}", state.notice);
                    assert_eq!(
                        state.bytes,
                        if reload {
                            b"disk\nsame\notherTail".as_slice()
                        } else {
                            b"Xbase\nsame\nlocalTail"
                        }
                    );
                    assert_eq!(
                        std::fs::read(&path).unwrap(),
                        if reload || !confirm {
                            b"disk\nsame\notherTail".as_slice()
                        } else {
                            b"Xbase\nsame\nlocalTail"
                        }
                    );
                    break;
                }
                assert!(Instant::now() < deadline, "{choice} never finished");
                std::thread::sleep(Duration::from_millis(4));
            }
            drop(core);
            std::fs::remove_file(path).unwrap();
            std::fs::remove_dir(root).unwrap();
        }
    }
}
#[test]
fn sidebar_draft_delay_skips_pending_save() {
    draft_revision("afterDelay");
}
#[test]
fn sidebar_draft_focus_skips_pending_save() {
    draft_revision("onFocusChange");
}

fn draft_revision(mode: &'static str) {
    let root = std::env::temp_dir().join(format!("texzi-draft-auto-{}-{mode}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.canonicalize().unwrap().join("named.txt");
    std::fs::write(&path, "original").unwrap();
    let probe = Rc::new(Probe {
        auto_save: Some((path.clone(), mode)),
        configure: RefCell::new(Some(Box::new(|shell| {
            let s = shell.clone();
            let undo = Cell::new(false);
            on_key("f4", move |_| {
                if !undo.replace(!undo.get()) {
                    s.replace_named_test_draft();
                    return;
                }
                let d = s.current().unwrap();
                let snapshot = d.source.snapshot().unwrap();
                d.source
                    .history(snapshot.revision, snapshot.view_epoch, true)
                    .unwrap();
            });
        }))),
        ..Probe::default()
    });
    let (_runtime, mut core, mut harness) = open_shell(&probe);
    let input = harness.source_input.unwrap();
    let event = |core: &mut Core<ApproxTextEngine>, h: &mut Harness, kind| {
        core.component_event(input, kind, &EventPayload::None);
        h.drain(core);
    };
    harness.change_input(&mut core, "!");
    event(&mut core, &mut harness, EventKind::Blur);
    harness.key(&mut core, "f4");
    let deadline = Instant::now() + Duration::from_secs(3);
    while harness.sample(&mut core, &probe).bytes != b"!draft" {
        assert!(Instant::now() < deadline, "draft did not apply");
        std::thread::sleep(Duration::from_millis(4));
    }
    event(&mut core, &mut harness, EventKind::Focus);
    event(&mut core, &mut harness, EventKind::Blur);
    let until = Instant::now() + Duration::from_millis(1300);
    while Instant::now() < until {
        harness.drain(&mut core);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
    assert!(harness.sample(&mut core, &probe).dirty);
    harness.key(&mut core, "f4");
    assert_eq!(harness.sample(&mut core, &probe).bytes, b"!original");
    harness.key(&mut core, "f4");
    let deadline = Instant::now() + Duration::from_secs(3);
    while harness.sample(&mut core, &probe).bytes != b"!draft" {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(4));
    }
    if mode == "afterDelay" {
        harness.key(&mut core, "ctrl+s");
    } else {
        harness.source_input = Some(input);
        event(&mut core, &mut harness, EventKind::Focus);
        harness.change_input(&mut core, "?");
        event(&mut core, &mut harness, EventKind::Blur);
    }
    let saved = harness
        .wait_for_save(&mut core, &probe, &path)
        .pop()
        .unwrap();
    assert!(!saved.dirty);
    assert_eq!(std::fs::read(&path).unwrap(), saved.bytes);
    if mode == "afterDelay" {
        assert_eq!(saved.bytes, b"!draft");
    } else {
        assert!(saved.bytes.contains(&b'?'));
    }
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(root).unwrap();
}
