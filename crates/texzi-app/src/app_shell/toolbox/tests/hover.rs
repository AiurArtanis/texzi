use super::*;
use nsh_core::{
    MouseEvent, ROOT_ID,
    platform::{Idiom, InputModality},
    time::{Clock, now},
};

struct Fixture {
    hit_root: ElementRef,
    width: Signal<f32>,
    doc: Rc<Document>,
}

thread_local! {
    static FIXTURE: RefCell<Option<Fixture>> = const { RefCell::new(None) };
}

#[component]
fn ToolboxHoverWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture(concat!(
            "Ordinary prose.\n\n| Header |\n| --- |\n| Body |\n\n",
            "Second table.\n\n| A | B | C |\n| --- | --- | --- |\n",
            "| A1 | B1 | C1 |\n| A2 | B2 | C2 |\n",
        )),
        Some(r"C:\texzi-test\tooltip.md".into()),
        Some(true),
    );
    shell.toolbox_open.set(true);
    let width = signal(158.0);
    let hit_root = element_ref();
    FIXTURE.with(|slot| {
        slot.replace(Some(Fixture {
            hit_root,
            width,
            doc,
        }))
    });
    view().size_full().child(
        view()
            .element_ref(&hit_root)
            .size_full()
            .flex_row()
            .child(
                view()
                    .w(move || px(width.get()))
                    .flex_shrink_0()
                    .child(panel(shell.clone())),
            )
            .child(
                view()
                    .min_w(px(0.0))
                    .flex_1()
                    .child(super::super::super::groups(shell)),
            ),
    )
}

struct HoverWorkbench {
    core: Core<ApproxTextEngine>,
    labels: Labels,
    clock: Clock,
    fixture: Fixture,
    root_id: NodeId,
    pointer_events: Vec<(NodeId, EventKind)>,
}

impl HoverWorkbench {
    fn new(clock: Clock, runtime: tokio::runtime::Handle) -> Self {
        let client = size(px(1200.0), px(780.0));
        let mut core = Core::new(ApproxTextEngine, client);
        core.set_environment(Environment {
            os: Os::Windows,
            idiom: Idiom::Desktop,
            window: client,
            ..Default::default()
        });
        core.set_input_modality(InputModality::Pointer);
        core.set_task_runtime(runtime);
        core.mount_root(
            &Root::of::<ToolboxHoverWorkbench>().tokens(crate::origami::initial_tokens()),
        );
        let mut labels = Labels::default();
        settle_events(&mut core, &mut labels, now, |_, _| {});
        let fixture = FIXTURE.with(|slot| slot.take().expect("mounted toolbox workbench"));
        let root_ref = fixture.hit_root;
        let root_id = inspect(&mut core, move || root_ref.node().unwrap());
        assert_ne!(root_id, ROOT_ID);
        Self {
            core,
            labels,
            clock,
            fixture,
            root_id,
            pointer_events: Vec::new(),
        }
    }

    fn settle(&mut self) {
        settle_events(&mut self.core, &mut self.labels, now, |id, event| {
            if matches!(
                event,
                EventKind::MouseEnter
                    | EventKind::MouseLeave
                    | EventKind::Show
                    | EventKind::Dismiss
            ) {
                self.pointer_events.push((id, event));
            }
        });
    }

    fn advance(&mut self, milliseconds: u64) {
        self.clock
            .advance_to(now() + Duration::from_millis(milliseconds));
        self.settle();
    }

    fn hover(&mut self, at: Option<Point<Points>>) {
        let root = self.fixture.hit_root;
        run(&mut self.core, move || {
            root.hover_at(at.map(|page_position| {
                let mut mouse = MouseEvent::default();
                mouse.page_position = page_position;
                mouse
            }));
        });
        self.settle();
    }

    /// The framework reparents the attached tooltip to the native root.
    /// Ignore text still in the workbench or below a detached overlay.
    fn tooltip_text(&self) -> Vec<String> {
        self.labels
            .visible_text
            .iter()
            .filter_map(|(&node, value)| {
                let mut current = node;
                while let Some(&parent) = self.labels.parents.get(&current) {
                    if current == self.root_id {
                        return None;
                    }
                    if parent == ROOT_ID {
                        return self.core.measure(current).map(|_| value.clone());
                    }
                    current = parent;
                }
                None
            })
            .collect()
    }
}

#[test]
fn mounted_toolbox_tile_hover_covers_enabled_and_disabled_button_edges() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut workbench = HoverWorkbench::new(clock, runtime.handle().clone());

    let cases = [
        ("全选", "全选 (Ctrl+A)", None, Some("Ctrl+A")),
        (
            "剪切",
            "剪切 (Ctrl+X)",
            Some("请先在正文选择文字"),
            Some("Ctrl+X · 请先在正文选择文字"),
        ),
        (
            "删除当前列",
            "删除当前列",
            Some("只有一列。可在更多操作中删除整个表格。"),
            Some("只有一列。可在更多操作中删除整个表格。"),
        ),
    ];
    let mut missing = Vec::new();
    for (label, title, reason, hint) in cases {
        if label == "删除当前列" {
            set_cell(&mut workbench.core, &workbench.fixture.doc, 1, 0, 0);
            workbench.settle();
        }
        let button = workbench.labels.one(label);
        let state = workbench.labels.button_state(button);
        assert_eq!(state.disabled, reason.is_some(), "{label}");
        assert_eq!(state.hint.as_deref(), hint, "{label}");
        let geometry = workbench.core.measure(button).unwrap();
        assert_eq!(geometry.frame.size, size(px(32.0), px(32.0)), "{label}");
        assert!(
            !workbench.labels.renders(label),
            "{label} should be an icon"
        );
        let y = geometry.page.y + px(16.0);
        let expected: Vec<_> = std::iter::once(title).chain(reason).collect();
        for (site, offset) in [
            ("center", 16.0),
            ("left-inner-0.5", 0.5),
            ("right-inner-2", 30.0),
        ] {
            workbench.advance(350);
            workbench.pointer_events.clear();
            workbench.hover(Some(point(geometry.page.x + px(offset), y)));
            workbench.advance(499);
            assert!(
                workbench.tooltip_text().is_empty(),
                "early tooltip for {label} {site}"
            );
            workbench.advance(1);
            let actual = workbench.tooltip_text();
            let entered = workbench.pointer_events.clone();
            workbench.pointer_events.clear();
            workbench.hover(None);
            let left = workbench.pointer_events.clone();
            assert!(
                workbench.tooltip_text().is_empty(),
                "stale tooltip for {label} {site}"
            );
            eprintln!(
                "{label} id={button} {site} at=({},{}) text={actual:?} enter={entered:?} leave={left:?}",
                geometry.page.x.0 + offset,
                y.0
            );
            if actual
                .iter()
                .map(String::as_str)
                .ne(expected.iter().copied())
            {
                missing.push((label, site, actual));
            } else {
                assert!(
                    entered
                        .iter()
                        .any(|(_, event)| *event == EventKind::MouseEnter)
                );
                assert!(entered.iter().any(|(_, event)| *event == EventKind::Show));
                assert!(
                    left.iter()
                        .any(|(_, event)| *event == EventKind::MouseLeave)
                );
                assert!(left.iter().any(|(_, event)| *event == EventKind::Dismiss));
            }
        }
    }

    for (width, keycap) in [(190.0, false), (226.0, true)] {
        let sidebar = workbench.fixture.width;
        run(&mut workbench.core, move || sidebar.set(width));
        workbench.settle();
        assert!(workbench.labels.renders("全选"));
        assert_eq!(workbench.labels.renders("Ctrl+A"), keycap);
        let button = workbench
            .core
            .measure(workbench.labels.one("全选"))
            .unwrap();
        workbench.hover(Some(point(
            button.page.x + button.frame.size.width / 2.0,
            button.page.y + px(16.0),
        )));
        workbench.advance(550);
        assert!(
            workbench.tooltip_text().is_empty(),
            "non-icon {width} DIP tooltip"
        );
        workbench.hover(None);
    }
    assert!(missing.is_empty(), "missing tooltip at: {missing:?}");
}

#[test]
fn mounted_table_insert_tiles_explain_composition_and_restore_the_same_buttons() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut w = HoverWorkbench::new(clock, runtime.handle().clone());
    let doc = w.fixture.doc.clone();
    set_cell(&mut w.core, &doc, 3, 1, 1);
    w.settle();
    w.labels.one("表格操作 [R2 · C2]");
    let original = bytes(&doc);
    let selection = rich_selection(&mut w.core, &doc);
    let buttons = ["后插一行", "后插一列"].map(|name| (name, w.labels.one(name)));
    let mut observed = Vec::new();
    let mut expected = Vec::new();

    for composing in [false, true, false] {
        let active = doc.clone();
        run(&mut w.core, move || {
            active.gate.selection_view().set_composing(composing)
        });
        w.settle();
        for (name, button) in buttons {
            assert_eq!(w.labels.one(name), button);
            let state = w.labels.button_state(button);
            // This accessibility hint supplies the Windows button's UIA HelpText.
            let disabled = state.disabled;
            let help_text = state.hint.clone();
            let geometry = w.core.measure(button).unwrap();
            let at = point(geometry.page.x + px(16.0), geometry.page.y + px(16.0));
            w.advance(350);
            w.hover(Some(at));
            w.advance(500);
            observed.push((name, disabled, help_text, w.tooltip_text()));
            w.hover(None);
            assert!(w.tooltip_text().is_empty());

            let why = composing.then(|| "请先完成或取消中文组合".to_owned());
            let tooltip: Vec<_> = std::iter::once(name.to_owned())
                .chain(why.clone())
                .collect();
            expected.push((name, composing, why, tooltip));
        }
        assert_eq!(bytes(&doc), original);
        assert_eq!(history(&doc), (0, 0));
        assert!(!doc.source.is_dirty().unwrap());
        assert_eq!(rich_selection(&mut w.core, &doc), selection);
    }
    assert_eq!(observed, expected);
}
