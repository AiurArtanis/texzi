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
                        MountItem::ViewProps { id, props } => {
                            if let Some(label) = props.accessibility.label {
                                self.labels.insert(id, label.to_string());
                            }
                        }
                        MountItem::Delete { id } => {
                            self.labels.remove(&id);
                            self.created.remove(&id);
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
        let id = self
            .labels
            .iter()
            .find_map(|(&id, name)| {
                (name.contains(label) && core.measure(id).is_some()).then_some(id)
            })
            .expect("mounted tab button");
        assert!(core.component_event(id, EventKind::Press, &EventPayload::None));
        self.pump(core);
    }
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
    core.component_event(
        id,
        EventKind::Scroll,
        &EventPayload::Map(vec![
            ("offset", PayloadValue::Point(offset)),
            ("size", PayloadValue::Size(size)),
        ]),
    )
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
            assert!(visible_scroll_feedback(&mut core, id, offset, size));
        }
        mounts.press(&mut core, SECOND);
        assert_eq!(
            inspect(&mut core, |shell| shell
                .docs
                .with(|docs| docs[0].retained_scroll.get())),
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
        mounts.press(&mut core, SECOND);
        assert_eq!(
            inspect(&mut core, |shell| shell
                .docs
                .with(|docs| docs[0].retained_scroll.get())),
            saved
        );
        mounts.press(&mut core, FIRST);
        let second_mount = scroll_nodes(&mounts.initial_scrolls, rich);
        let layout = EventPayload::Layout(Bounds::new(Point::default(), size));
        for ((old, _), &(current, _)) in first_mount.into_iter().zip(&second_mount) {
            assert_ne!(old, current);
            assert!(!visible_scroll_feedback(
                &mut core,
                old,
                Point::default(),
                size
            ));
            assert!(visible_scroll_feedback(
                &mut core,
                current,
                Point::default(),
                Size::default()
            ));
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
                1
            );
            assert!(visible_scroll_feedback(&mut core, current, offset, size));
            assert!(visible_scroll_feedback(
                &mut core,
                current,
                Point::default(),
                size
            ));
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
        mounts.press(&mut core, SECOND);
        assert_eq!(
            inspect(&mut core, |shell| shell
                .docs
                .with(|docs| docs[0].retained_scroll.get())),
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
        mounts.press(&mut core, SECOND);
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
        mounts.press(&mut core, "编辑组 2：");
        if bookshelf {
            for y in [LEFT, RIGHT] {
                assert!(mounts.initial_scrolls.iter().any(|(_, p)| p.y == px(y)));
            }
        }
        inspect(&mut core, move |shell| {
            assert!(Rc::ptr_eq(&shell.primary().unwrap(), &a));
            assert!(Rc::ptr_eq(&shell.current().unwrap(), &b));
            assert_eq!(a.source.cursor_status().as_deref(), Some("行 3，列 3"));
            assert_eq!(b.source.cursor_status().as_deref(), Some("行 5，列 5"));
            assert!(a.source.is_dirty().unwrap());
            assert!(b.source.is_dirty().unwrap());
            assert_eq!(
                a.source.snapshot().unwrap().revision,
                b.source.snapshot().unwrap().revision
            );
            assert_eq!(session_recovery::scroll_position(&a), Some((0.0, LEFT)));
            assert_eq!(session_recovery::scroll_position(&b), Some((0.0, RIGHT)));
        });
        TEST_SHELL.take();
    }
}
