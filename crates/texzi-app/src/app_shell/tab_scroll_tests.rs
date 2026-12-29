use super::*;
use nsh_base::editor::{ExternalDocument, ExternalEditKind};
use nsh_core::{
    ApproxTextEngine, Command, Core, MountItem, NodeId, Op, PayloadValue, ViewKind,
    element::{Environment, JsEvent, Root, RustCall, RustOp, ToJs},
    platform::Os,
};
use std::collections::{BTreeMap, BTreeSet};

thread_local! {
    static TEST_SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
    static TEST_RICH: Cell<bool> = const { Cell::new(false) };
    static TEST_SPLIT: Cell<Option<bool>> = const { Cell::new(None) };
}

const FIRST: &str = "scroll-a.md";
const SECOND: &str = "scroll-b.md";
const SAVED_Y: f32 = 782.0;
const SAVED_X: f32 = 79.0;

#[component]
fn TabScrollWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let split = TEST_SPLIT.get();
    shell.settings.apply(
        settings::WORKBENCH_LAYOUT,
        None,
        Some(
            if split == Some(true) {
                "bookshelf"
            } else {
                "modern"
            }
            .into(),
        ),
    );
    let body = format!("{}\n\n", "word ".repeat(120)).repeat(100);
    let first = shell.add_with_mode(
        NativeView::fixture(&body),
        Some(FIRST.into()),
        Some(TEST_RICH.get()),
    );
    first.wrap.set(Some(false));
    shell.add_with_mode(
        NativeView::fixture(&body),
        Some(SECOND.into()),
        Some(TEST_RICH.get()),
    );
    shell.activate_primary(first.id);
    if split.is_some() {
        shell.mount_split(&first, false).unwrap();
    }
    TEST_SHELL.set(Some(shell.clone()));
    render_shell(shell)
}

#[derive(Default)]
struct Mounts {
    parents: BTreeMap<NodeId, NodeId>,
    keys: Option<std::sync::Arc<nsh_core::keymap::Keymap>>,
    ids: BTreeMap<NodeId, String>,
    apply_initial: bool,
    labels: BTreeMap<NodeId, String>,
    created: BTreeSet<NodeId>,
    initial_scrolls: Vec<(NodeId, Point<Points>)>,
    scrolls: Vec<(NodeId, Point<Points>)>,
}

impl Mounts {
    fn pump(&mut self, core: &mut Core<ApproxTextEngine>) {
        self.initial_scrolls.clear();
        self.scrolls.clear();
        for _ in 0..8 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Insert { child, parent, .. } => {
                            self.parents.insert(child, parent);
                        }
                        MountItem::Remove { id } => {
                            self.parents.remove(&id);
                        }
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::ViewProps { id, props } => {
                            if let Some(name) = props.test_id {
                                self.ids.insert(id, name.to_string());
                            }
                            if let Some(label) = props.accessibility.label {
                                self.labels.insert(id, label.to_string());
                            }
                        }
                        MountItem::AccessibilityLabel { id, label } => {
                            if let Some(label) = label {
                                self.labels.insert(id, label.to_string());
                            } else {
                                self.labels.remove(&id);
                            }
                        }
                        MountItem::Delete { id } => {
                            self.labels.remove(&id);
                            self.parents.remove(&id);
                            self.created.remove(&id);
                            self.ids.remove(&id);
                        }
                        MountItem::Create {
                            id,
                            kind: ViewKind::Scroll,
                        } => {
                            self.created.insert(id);
                        }
                        MountItem::Command {
                            id,
                            command:
                                Command::ScrollTo {
                                    x,
                                    y,
                                    animated: false,
                                },
                        } => {
                            if self.created.contains(&id) {
                                self.initial_scrolls.push((id, point(x, y)));
                                // Mirror the native scroll before async row measurements run.
                                if self.apply_initial {
                                    core.set_scroll_offset(id, point(x, y), u32::MAX);
                                }
                            }
                            self.scrolls.push((id, point(x, y)));
                        }
                        _ => {}
                    }
                }
                self.created.clear();
            }
            for task in core.take_main_thread_tasks() {
                task.run();
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout | EventKind::TextLayout),
                        data,
                    ) => {
                        core.component_event(id, kind, &data);
                    }
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => {
                        core.component_layout(host, id, &listener, frame);
                    }
                    _ => {}
                }
            }
        }
    }

    fn press(&mut self, core: &mut Core<ApproxTextEngine>, label: &str) {
        let mut matches = self
            .labels
            .iter()
            .filter_map(|(&id, name)| (name == label && core.measure(id).is_some()).then_some(id));
        let id = matches
            .next()
            .unwrap_or_else(|| panic!("missing mounted tab button {label}"));
        assert!(
            matches.next().is_none(),
            "duplicate mounted tab button {label}"
        );
        assert!(core.component_event(id, EventKind::Press, &EventPayload::None));
        self.pump(core);
    }

    fn press_document(&mut self, core: &mut Core<ApproxTextEngine>, name: &'static str) {
        let label = inspect(core, move |shell| {
            save_status::tab_accessibility_label(&shell, &fixture_document(&shell, name))
        });
        self.press(core, &label);
    }
}

fn fixture_document(shell: &Shell, name: &str) -> Rc<Document> {
    shell.docs.with(|docs| {
        docs.iter()
            .find(|doc| {
                doc.path
                    .with(|path| path.as_deref() == Some(Path::new(name)))
            })
            .unwrap_or_else(|| panic!("missing fixture document {name}"))
            .clone()
    })
}

fn inspect<R: 'static>(
    core: &mut Core<ApproxTextEngine>,
    action: impl FnOnce(Rc<Shell>) -> R + 'static,
) -> R {
    let result = Rc::new(RefCell::new(None));
    let write = result.clone();
    let action = RefCell::new(Some(action));
    core.apply(Op::Rust(RustOp {
        call: 81_042,
        run: RustCall::Op(Box::new(move |_| {
            let shell = TEST_SHELL.with(|shell| shell.borrow().as_ref().unwrap().clone());
            *write.borrow_mut() = Some(action.borrow_mut().take().unwrap()(shell));
            Ok(Box::new(()) as Box<dyn ToJs>)
        })),
    }))
    .unwrap();
    result.take().unwrap()
}

fn visible_scroll_feedback(
    core: &mut Core<ApproxTextEngine>,
    id: NodeId,
    offset: Point<Points>,
    size: Size<Points>,
) -> bool {
    core.set_scroll_offset(id, offset, u32::MAX);
    core.component_event(
        id,
        EventKind::Scroll,
        &EventPayload::Map(vec![
            ("offset", PayloadValue::Point(offset)),
            ("size", PayloadValue::Size(size)),
        ]),
    )
}

pub(super) fn acknowledge_scroll(
    core: &mut Core<ApproxTextEngine>,
    id: NodeId,
    offset: Point<Points>,
) {
    let (_, content, viewport, _) = core.scroll_listener(id).expect("mounted scroll listener");
    assert!(viewport.width > px(0.0) && viewport.height > px(0.0));
    assert!(offset.x <= (content.width - viewport.width).max(px(0.0)));
    assert!(offset.y <= (content.height - viewport.height).max(px(0.0)));
    assert!(visible_scroll_feedback(core, id, offset, viewport));
}

fn scroll_nodes(scrolls: &[(NodeId, Point<Points>)], rich: bool) -> Vec<(NodeId, Point<Points>)> {
    let at = |offset| {
        scrolls
            .iter()
            .copied()
            .find(|(_, p)| *p == offset)
            .unwrap_or_else(|| panic!("missing {offset:?} in {scrolls:?}"))
    };
    let mut nodes = vec![at(point(px(0.0), px(SAVED_Y)))];
    if !rich {
        nodes.push(at(point(px(SAVED_X), px(0.0))));
    }
    nodes
}

#[test]
fn tab_scroll_mounts_in_place_and_survives_switching_again_before_feedback() {
    for rich in [false, true] {
        TEST_RICH.set(rich);
        TEST_SPLIT.set(None);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let size = Size::new(px(800.0), px(560.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<TabScrollWorkbench>(|| ()));
        let mut mounts = Mounts::default();
        mounts.pump(&mut core);
        let saved = Some((rich, if rich { 0.0 } else { SAVED_X }, SAVED_Y));
        inspect(&mut core, move |shell| {
            let first = shell.current().unwrap();
            first.source.go_to_line_column(1, 1).unwrap();
            if rich {
                first
                    .rich_reference
                    .api::<RichEditorApi>()
                    .unwrap()
                    .set_scroll_top(SAVED_Y);
            } else {
                first
                    .reference
                    .api::<EditorApi>()
                    .unwrap()
                    .set_scroll_offset(point(px(SAVED_X), px(SAVED_Y)));
            }
        });
        mounts.pump(&mut core);
        for (id, offset) in scroll_nodes(&mounts.scrolls, rich) {
            acknowledge_scroll(&mut core, id, offset);
        }
        mounts.press_document(&mut core, SECOND);
        assert_eq!(
            inspect(&mut core, |shell| fixture_document(&shell, FIRST)
                .retained_scroll
                .get()),
            saved
        );
        inspect(&mut core, |shell| shell.run("texzi.tab.previous"));
        mounts.pump(&mut core);
        let first_mount = scroll_nodes(&mounts.initial_scrolls, rich);
        for &(id, _) in &first_mount {
            assert!(visible_scroll_feedback(
                &mut core,
                id,
                Point::default(),
                Size::default()
            ));
        }
        mounts.press_document(&mut core, SECOND);
        assert_eq!(
            inspect(&mut core, |shell| fixture_document(&shell, FIRST)
                .retained_scroll
                .get()),
            saved
        );
        mounts.press_document(&mut core, FIRST);
        let second_mount = scroll_nodes(&mounts.initial_scrolls, rich);
        for ((old, _), &(current, _)) in first_mount.into_iter().zip(&second_mount) {
            assert_ne!(old, current);
            let frame = core.measure(current).unwrap().frame;
            assert!(!visible_scroll_feedback(
                &mut core,
                old,
                Point::default(),
                frame.size
            ));
            assert!(visible_scroll_feedback(
                &mut core,
                current,
                Point::default(),
                Size::default()
            ));
            let layout = EventPayload::Layout(frame);
            assert!(core.component_event(current, EventKind::Layout, &layout));
            assert!(core.component_event(current, EventKind::Layout, &layout));
        }
        mounts.pump(&mut core);
        for &(current, offset) in &second_mount {
            assert_eq!(
                mounts
                    .scrolls
                    .iter()
                    .filter(|&&(id, p)| id == current && p == offset)
                    .count(),
                1,
                "rich={rich}, node={current}, offset={offset:?}, commands={:?}",
                mounts.scrolls
            );
            acknowledge_scroll(&mut core, current, offset);
            acknowledge_scroll(&mut core, current, Point::default());
            let layout = EventPayload::Layout(core.measure(current).unwrap().frame);
            assert!(core.component_event(current, EventKind::Layout, &layout));
        }
        mounts.pump(&mut core);
        assert!(
            second_mount
                .iter()
                .all(|pair| !mounts.scrolls.contains(pair))
        );
        assert_eq!(
            inspect(&mut core, |shell| shell
                .current()
                .unwrap()
                .source
                .cursor_status())
            .as_deref(),
            Some("行 1，列 1")
        );
        mounts.press_document(&mut core, SECOND);
        assert_eq!(
            inspect(&mut core, |shell| fixture_document(&shell, FIRST)
                .retained_scroll
                .get()),
            Some((rich, 0.0, 0.0))
        );
        TEST_SHELL.take();
    }
}

#[test]
fn shared_text_panes_keep_independent_carets_and_scroll_in_both_layouts() {
    const LEFT: f32 = 381.0;
    const RIGHT: f32 = 735.0;
    for bookshelf in [false, true] {
        TEST_RICH.set(false);
        TEST_SPLIT.set(Some(bookshelf));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let size = Size::new(px(1000.0), px(560.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<TabScrollWorkbench>(|| ()));
        let mut mounts = Mounts::default();
        mounts.pump(&mut core);
        let (a, b) = inspect(&mut core, |shell| {
            let a = shell.primary().unwrap();
            let b = shell.visible_split().unwrap();
            assert_eq!(a.id, b.id);
            assert!(!Rc::ptr_eq(&a.source, &b.source));
            let before = a.source.snapshot().unwrap();
            a.source
                .edit(
                    before.revision,
                    before.view_epoch,
                    vec![(0..0, "edited ".into())],
                    ExternalSelections {
                        ranges: vec![(7, 7)],
                        primary: 0,
                    },
                    ExternalEditKind::Typing,
                )
                .unwrap();
            a.source.go_to_line_column(3, 3).unwrap();
            b.source.go_to_line_column(5, 5).unwrap();
            (a, b)
        });
        mounts.pump(&mut core);
        let old_right = inspect(&mut core, {
            let (a, b) = (a.clone(), b.clone());
            move |_| {
                for (doc, y) in [(a, LEFT), (b.clone(), RIGHT)] {
                    doc.reference
                        .api::<EditorApi>()
                        .unwrap()
                        .set_scroll_offset(point(px(0.0), px(y)));
                }
                b.body.node().unwrap()
            }
        });
        mounts.pump(&mut core);
        for y in [LEFT, RIGHT] {
            let offset = point(px(0.0), px(y));
            let node = mounts
                .scrolls
                .iter()
                .find_map(|(id, current)| (*current == offset).then_some(*id))
                .unwrap_or_else(|| panic!("no mounted scroll command at {y}"));
            acknowledge_scroll(&mut core, node, offset);
        }
        let before_switch = inspect(&mut core, {
            let (a, b) = (a.clone(), b.clone());
            move |_| {
                (
                    session_recovery::scroll_position(&a),
                    session_recovery::scroll_position(&b),
                )
            }
        });
        assert_eq!(before_switch, (Some((0.0, LEFT)), Some((0.0, RIGHT))));
        mounts.press_document(&mut core, SECOND);
        if bookshelf {
            assert!(inspect(&mut core, |shell| shell.visible_split().is_none()));
        } else {
            assert_eq!(
                inspect(&mut core, |shell| shell
                    .visible_split()
                    .unwrap()
                    .body
                    .node()),
                Some(old_right)
            );
        }
        let label = inspect(&mut core, {
            let b = b.clone();
            move |_| save_status::split_tab_accessibility_label(&b, 2)
        });
        mounts.press(&mut core, &label);
        if bookshelf {
            for y in [LEFT, RIGHT] {
                assert!(mounts.initial_scrolls.iter().any(|(_, p)| p.y == px(y)));
            }
        }
        let (primary, current, second) = inspect(&mut core, |shell| {
            (
                shell.primary(),
                shell.current(),
                fixture_document(&shell, SECOND),
            )
        });
        // The modern second group changes focus while keeping the new left
        // tab. In the bookshelf, the same action restores the suspended pair.
        let left = if bookshelf { &a } else { &second };
        assert!(primary.is_some_and(|doc| Rc::ptr_eq(&doc, left)));
        assert!(current.is_some_and(|doc| Rc::ptr_eq(&doc, &b)));
        let (
            left_cursor,
            right_cursor,
            left_dirty,
            right_dirty,
            same_revision,
            left_scroll,
            right_scroll,
        ) = inspect(&mut core, move |_| {
            (
                a.source.cursor_status(),
                b.source.cursor_status(),
                a.source.is_dirty().unwrap(),
                b.source.is_dirty().unwrap(),
                a.source.snapshot().unwrap().revision == b.source.snapshot().unwrap().revision,
                if bookshelf {
                    session_recovery::scroll_position(&a)
                } else {
                    a.retained_scroll.get().map(|(rich, x, y)| {
                        assert!(!rich);
                        (x, y)
                    })
                },
                session_recovery::scroll_position(&b),
            )
        });
        assert_eq!(left_cursor.as_deref(), Some("行 3，列 3"));
        assert_eq!(right_cursor.as_deref(), Some("行 5，列 5"));
        assert!(left_dirty && right_dirty && same_revision);
        assert_eq!(left_scroll, Some((0.0, LEFT)), "bookshelf={bookshelf}");
        assert_eq!(right_scroll, Some((0.0, RIGHT)), "bookshelf={bookshelf}");
        TEST_SHELL.take();
    }
}

mod position;

#[test]
fn existing_receiver_preserves_source_viewport_after_first_layout() {
    use session_recovery::EditorHandoff;
    TEST_RICH.set(false);
    TEST_SPLIT.set(None);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let size = Size::new(px(654.), px(578.));
    // The native scroll may land before or after the first row measurement.
    // Exercise both orders with two independently mounted workbenches.
    let mount = |apply_initial| {
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<TabScrollWorkbench>(|| ()));
        let mut m = Mounts {
            apply_initial,
            ..Default::default()
        };
        m.pump(&mut core);
        (core, m)
    };
    for (y, line, immediate) in [
        (0., 12, false),
        (162., 18, false),
        (324., 26, false),
        (324., 26, true),
    ] {
        let (mut from, mut a) = mount(true);
        let body = (1..=44)
            .map(|i| match i {
                26 => "左🧭甲右乙".to_string(),
                27 => "末尾不改".to_string(),
                _ => i.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        inspect(&mut from, move |s| {
            let source = NativeView::recover_file(
                body.into(),
                settings::new_document_format("utf-8", "LF").0,
                texzi_document::Eol::Lf,
                None,
                None,
            )
            .unwrap();
            let d = s.add_with_mode(source, None, Some(false));
            d.wrap.set(Some(false));
            s.activate_primary(d.id);
        });
        a.pump(&mut from);
        inspect(&mut from, move |s| {
            s.current()
                .unwrap()
                .source
                .go_to_line_column(line, if line == 26 { 4 } else { 1 })
                .unwrap()
        });
        a.pump(&mut from);
        inspect(&mut from, move |s| {
            s.current()
                .unwrap()
                .reference
                .api::<EditorApi>()
                .unwrap()
                .set_scroll_offset(point(px(0.), px(y)))
        });
        a.pump(&mut from);
        for &(id, p) in &a.scrolls {
            if y > 0. && p.y == px(y) {
                acknowledge_scroll(&mut from, id, p);
            }
        }
        a.pump(&mut from);
        let sample = |s: Rc<Shell>| {
            let d = s.current().unwrap();
            let api = d.reference.api::<EditorApi>().unwrap();
            (
                api.scroll_offset().y,
                api.visible_range().start,
                api.viewport_caret_top(),
                d.gate.recovery_selection().unwrap(),
            )
        };
        let before = inspect(&mut from, sample);
        assert_eq!(before.0, px(y));
        assert!(before.2.is_some());
        let (state, body) = inspect(&mut from, |s| {
            EditorHandoff::capture(&s.current().unwrap()).unwrap()
        });
        let (mut to, mut b) = mount(immediate);
        let state = inspect(&mut to, move |s| {
            s.handoff_pending.set(true);
            let doc = state.attach(&s, None, None, body).unwrap();
            s.docs.update(|all| all.push(doc.clone()));
            s.activate_primary(doc.id);
            state
        });
        b.pump(&mut to);
        for &(id, p) in &b.initial_scrolls {
            if y > 0. && p.y == px(y) {
                acknowledge_scroll(&mut to, id, p);
            }
        }
        b.pump(&mut to);
        assert_eq!(inspect(&mut to, sample), before);
        inspect(&mut to, move |s| {
            state.view.restore_reading_anchor(&s.current().unwrap())
        });
        b.pump(&mut to);
        assert_eq!(inspect(&mut to, sample), before);
        inspect(&mut to, |s| {
            s.handoff_pending.set(false);
            s.restore_editor_focus();
        });
        b.pump(&mut to);
        assert_eq!(inspect(&mut to, sample), before);
    }
}

#[test]
fn reading_recovery_middle_waits_for_layout_and_deleted_paragraph_is_scoped() {
    use workspace_motion::PortableReadingAnchor as Anchor;
    TEST_RICH.set(false);
    TEST_SPLIT.set(None);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let size = Size::new(px(800.), px(560.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<TabScrollWorkbench>(|| ()));
    let mut mounts = Mounts {
        apply_initial: true,
        ..Default::default()
    };
    mounts.pump(&mut core);
    let body = (0..200)
        .map(|i| format!("段落{i} 中间🙂"))
        .collect::<Vec<_>>()
        .join("\n");
    let anchor = Anchor::Source {
        line: 100,
        column: 0,
        offset: 0.,
    };
    let (saved, selection) = inspect(&mut core, {
        let body = body.clone();
        let anchor = anchor.clone();
        move |s| {
            let d = s.add_with_mode(NativeView::fixture(&body), None, Some(false));
            s.activate_primary(d.id);
            let saved = reading::Saved::capture(&d, &anchor).unwrap();
            let selection = d.gate.recovery_selection().unwrap();
            d.reading.queue(&d, anchor, Some(saved.clone()));
            assert!(d.reference.api::<EditorApi>().is_none());
            assert!(!reading::resume(&s, &d));
            assert_ne!(reading::hint(&s), crate::i18n::text("reading.approximate"));
            (saved, selection)
        }
    });
    mounts.pump(&mut core);
    for &(id, offset) in &mounts.scrolls {
        if offset.y > px(0.) {
            acknowledge_scroll(&mut core, id, offset);
        }
    }
    mounts.pump(&mut core);
    inspect(&mut core, move |s| {
        let d = s.current().unwrap();
        let api = d.reference.api::<EditorApi>().unwrap();
        assert!(
            api.viewport_row_top(nsh_base::editor::EditorPosition::new(100, 0))
                .unwrap()
                .abs()
                < 1.
        );
        assert_eq!(
            d.gate.recovery_selection().unwrap().ranges,
            selection.ranges
        );
        assert!(!d.needs_close_confirmation());
        assert!(d.reading.waiting(&d).is_none());
        // A column is relative to one logical line, never an offset into its successor.
        let bad = s.add_with_mode(NativeView::fixture("a\nbc"), None, Some(false));
        s.activate_primary(bad.id);
        bad.reading.queue(
            &bad,
            Anchor::Source {
                line: 0,
                column: 3,
                offset: 0.,
            },
            None,
        );
        assert!(!reading::resume(&s, &bad));
        assert!(bad.reading.waiting(&bad).is_none());
        assert_eq!(reading::hint(&s), crate::i18n::text("reading.approximate"));
        bad.reading.queue(
            &bad,
            Anchor::Source {
                line: 0,
                column: 1,
                offset: 0.,
            },
            None,
        );
        assert!(!reading::resume(&s, &bad));
        assert!(bad.reading.waiting(&bad).is_some());
        assert_ne!(reading::hint(&s), crate::i18n::text("reading.approximate"));
        bad.source.go_to_line_column(2, 1).unwrap();
        assert!(!reading::resume(&s, &bad));
        assert!(bad.reading.waiting(&bad).is_none());
        let rich = s.add_with_mode(
            NativeView::fixture("# abc\n"),
            Some("range.md".into()),
            Some(true),
        );
        s.activate_primary(rich.id);
        assert!(rich.displayed_rich());
        rich.reading.queue(
            &rich,
            Anchor::Rich {
                position: usize::MAX,
                downstream: None,
                offset: 0.,
            },
            None,
        );
        assert!(!reading::resume(&s, &rich));
        assert!(rich.reading.waiting(&rich).is_none());
        assert_eq!(reading::hint(&s), crate::i18n::text("reading.approximate"));
        let changed = body.replace("段落100 中间🙂\n", "");
        let next = s.add_with_mode(NativeView::fixture(&changed), None, Some(false));
        next.reading.queue(&next, anchor, Some(saved));
        s.activate_primary(next.id);
    });
    mounts.pump(&mut core);
    inspect(&mut core, |s| {
        assert_eq!(reading::hint(&s), crate::i18n::text("reading.approximate"));
        assert!(!s.current().unwrap().needs_close_confirmation());
        assert_eq!(
            s.notifications.reading_body(),
            crate::i18n::text("reading.approximate")
        );
        assert_ne!(
            workbench_status(&s).0,
            crate::i18n::text("reading.approximate")
        );
        s.activate_primary(fixture_document(&s, FIRST).id);
        assert_ne!(reading::hint(&s), crate::i18n::text("reading.approximate"));
    });
    mounts.pump(&mut core);
    inspect(&mut core, |s| {
        assert!(s.reading_notice.get().is_none());
        assert!(
            s.notifications.reading_body().is_empty(),
            "the inactive hint must leave the actual queue"
        );
    });
    TEST_SHELL.set(None);
}

#[test]
fn rich_scroll_before_deferred_restore_wins_over_the_old_anchor() {
    TEST_RICH.set(true);
    TEST_SPLIT.set(None);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let size = Size::new(px(800.), px(560.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<TabScrollWorkbench>(|| ()));
    let mut mounts = Mounts::default();
    mounts.pump(&mut core);
    inspect(&mut core, |shell| {
        let d = shell.current().unwrap();
        let api = d.rich_reference.api::<RichEditorApi>().unwrap();
        let anchor = workspace_motion::PortableReadingAnchor::capture_for_recovery(&d).unwrap();
        d.reading.queue(&d, anchor, None);
        api.set_scroll_top(120.);
    });
    // The layout effect observed this offset. No next_frame task has been pumped.
    inspect(&mut core, |shell| {
        let d = shell.current().unwrap();
        let api = d.rich_reference.api::<RichEditorApi>().unwrap();
        assert_eq!(api.scroll_top(), 120.);
        assert!(d.reading.waiting(&d).is_some());
        api.set_scroll_top(240.);
        assert!(!reading::resume(&shell, &d));
        assert_eq!(api.scroll_top(), 240.);
        assert!(d.reading.waiting(&d).is_none());
    });
    // Separate observed changes before the deferred frame, ending at the
    // original position. Equality of the two endpoints is not sufficient.
    inspect(&mut core, |shell| {
        let d = shell.current().unwrap();
        let api = d.rich_reference.api::<RichEditorApi>().unwrap();
        let anchor = workspace_motion::PortableReadingAnchor::capture_for_recovery(&d).unwrap();
        d.reading.queue(&d, anchor, None);
        api.set_scroll_top(120.);
    });
    inspect(&mut core, |shell| {
        let d = shell.current().unwrap();
        assert!(d.reading.waiting(&d).is_some());
        d.rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .set_scroll_top(240.);
    });
    inspect(&mut core, |shell| {
        let d = shell.current().unwrap();
        let api = d.rich_reference.api::<RichEditorApi>().unwrap();
        assert_eq!(api.scroll_top(), 240.);
        assert!(d.reading.waiting(&d).is_none());
        api.set_scroll_top(120.);
    });
    inspect(&mut core, |shell| {
        let d = shell.current().unwrap();
        assert!(!reading::resume(&shell, &d));
        assert_eq!(
            d.rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .scroll_top(),
            120.
        );
    });
    mounts.pump(&mut core);
    TEST_SHELL.set(None);
    TEST_RICH.set(false);
}

thread_local! {
    static RECOVERY_ROWS: Cell<usize> = const { Cell::new(150) };
}

#[component]
fn RichRecoveryWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    if RECOVERY_ROWS.get() == 0 {
        let old = shell.add_with_mode(NativeView::fixture("first"), Some(FIRST.into()), Some(true));
        let d = shell.add_with_mode(
            NativeView::fixture("# Heading\n\nrestored paragraph\n"),
            Some(SECOND.into()),
            Some(true),
        );
        shell.activate_primary(old.id);
        d.reading.queue(
            &d,
            workspace_motion::PortableReadingAnchor::Rich {
                position: 1,
                downstream: None,
                offset: 3.,
            },
            None,
        );
        shell.activate_primary(d.id);
        TEST_SHELL.set(Some(shell.clone()));
        return render_shell(shell);
    }
    let body = (0..RECOVERY_ROWS.get())
        .map(|i| format!("Anchor {i:03} 资料位置核对🧭"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let anchor = workspace_motion::PortableReadingAnchor::Rich {
        position: if RECOVERY_ROWS.get() == 420 {
            21 * 350 + 1
        } else {
            1576
        },
        downstream: Some(true),
        offset: 0.,
    };
    let old = shell.add_with_mode(NativeView::fixture(&body), Some(FIRST.into()), Some(true));
    let saved = reading::Saved::capture(&old, &anchor).unwrap();
    let d = shell.add_with_mode(
        NativeView::fixture(&format!("追加一段\n\n{body}")),
        Some(SECOND.into()),
        Some(true),
    );
    d.reading.queue(&d, anchor, Some(saved));
    TEST_SHELL.set(Some(shell.clone()));
    render_shell(shell)
}

#[test]
fn projected_rich_paragraph_reaches_the_viewport_with_selection_at_start() {
    check_projection(150);
}

#[test]
fn projected_rich_paragraph_in_a_windowed_document() {
    check_projection(420);
}

#[test]
fn legacy_atom_on_a_heading_is_not_a_late_layout() {
    check_projection(0);
}

fn check_projection(rows: usize) {
    RECOVERY_ROWS.set(rows);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let size = Size::new(px(960.), px(640.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<RichRecoveryWorkbench>(|| ()));
    let mut mounts = Mounts::default();
    mounts.pump(&mut core);
    let selection = inspect(&mut core, |s| {
        s.current()
            .unwrap()
            .gate
            .recovery_selection()
            .unwrap()
            .ranges
    });
    for _ in 0..8 {
        core.run_frame(std::time::Instant::now());
        mounts.pump(&mut core);
        for &(id, p) in &mounts.scrolls {
            if p.y.0 > 0. {
                acknowledge_scroll(&mut core, id, p);
            }
        }
    }
    inspect(&mut core, move |shell| {
        let d = shell.current().unwrap();
        assert_eq!(d.gate.recovery_selection().unwrap().ranges, selection);
        let api = d.rich_reference.api::<RichEditorApi>().unwrap();
        assert!(
            d.reading.waiting(&d).is_none(),
            "pending at {}, projected {:?}, visible {:?}",
            api.scroll_top(),
            d.reading.waiting(&d).and_then(|(a, _)| {
                if let workspace_motion::PortableReadingAnchor::Rich { position, .. } = a {
                    Some(position)
                } else {
                    None
                }
            }),
            api.reading_anchor().map(|a| a.position())
        );
        if rows == 0 {
            assert_eq!(
                reading::hint(&shell),
                crate::i18n::text("reading.approximate")
            );
            return;
        }
        assert_eq!(
            api.reading_anchor().unwrap().position(),
            if rows == 420 { 21 * 350 + 7 } else { 1582 }
        );
    });
    TEST_SHELL.set(None);
}
