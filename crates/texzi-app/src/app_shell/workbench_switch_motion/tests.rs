use super::*;
use crate::app_shell::reading_column_tests::{inspect, settle_layout};
use nsh_core::{
    ApproxTextEngine, Core, MountItem, NodeId,
    animation::{AnimationId, AnimationOp, AnimationProp, Animator, Driver},
    element::{Environment, Root},
    platform::Os,
};
use std::collections::BTreeMap;

thread_local! {
    static BOOKSHELF: Cell<bool> = const { Cell::new(false) };
    static SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
}

const FIRST: &str = "switch-a.txt";
const SECOND: &str = "switch-b.txt";
const MARKER: &str = "texzi.activity.selection";
const ACCENT: &str = "texzi.tab.selection";
const CONTENT: &str = "texzi.document.settle";

#[component]
fn SwitchWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let startup = shell.primary().expect("the starter tab").id;
    let layout = if BOOKSHELF.get() {
        "bookshelf"
    } else {
        "modern"
    };
    assert!(
        shell
            .settings
            .apply(settings::WORKBENCH_LAYOUT, None, Some(layout.into()))
    );
    let first = shell.add_with_mode(
        NativeView::fixture("first"),
        Some(FIRST.into()),
        Some(false),
    );
    shell.add_with_mode(
        NativeView::fixture("second"),
        Some(SECOND.into()),
        Some(false),
    );
    shell.remove_tab(startup, CloseHistory::Forget);
    shell.activate_primary(first.id);
    SHELL.set(Some(shell.clone()));
    render_shell(shell)
}

#[derive(Default)]
struct MountedMotion {
    focus: Vec<NodeId>,
    nodes: BTreeMap<NodeId, String>,
    labels: BTreeMap<NodeId, String>,
    bindings: BTreeMap<NodeId, Vec<(AnimationProp, NodeId)>>,
    animator: Animator,
    starts: Vec<(NodeId, f32, f32, Easing, AnimationId)>,
}

impl MountedMotion {
    fn collect(&mut self, core: &mut Core<ApproxTextEngine>) {
        self.focus.clear();
        self.starts.clear();
        settle_layout(core, |item| self.observe(item));
    }

    fn observe(&mut self, item: MountItem) {
        self.animator.apply(&item);
        match item {
            MountItem::Command {
                id,
                command: nsh_core::Command::Focus,
            } => self.focus.push(id),
            MountItem::ViewProps { id, props } => {
                if let Some(name) = props.test_id {
                    self.nodes.insert(id, name.to_string());
                }
                if props.accessibility.role == AccessibilityRole::Button
                    && let Some(label) = props.accessibility.label
                {
                    self.labels.insert(id, label.to_string());
                }
            }
            MountItem::AnimationBindings { id, bindings } => {
                self.bindings.insert(id, bindings);
            }
            MountItem::Animation(AnimationOp::Start {
                node,
                driver:
                    Driver::Timing {
                        duration_ms,
                        to,
                        easing,
                        ..
                    },
                animation,
            }) => self.starts.push((node, duration_ms, to, easing, animation)),
            MountItem::Delete { id } => {
                self.nodes.remove(&id);
                self.labels.remove(&id);
                self.bindings.remove(&id);
            }
            _ => {}
        }
    }

    fn ids(&self, name: &str) -> Vec<NodeId> {
        self.nodes
            .iter()
            .filter_map(|(&id, value)| (value == name).then_some(id))
            .collect()
    }

    fn clock(&self, name: &str, property: AnimationProp) -> NodeId {
        let ids = self.ids(name);
        assert_eq!(ids.len(), 1, "{name}: {ids:?}");
        self.bindings[&ids[0]]
            .iter()
            .find_map(|&(kind, node)| (kind == property).then_some(node))
            .unwrap()
    }

    /// Runs the display for `ms` at 60 Hz, observing `node` after each frame.
    fn run(
        &mut self,
        core: &mut Core<ApproxTextEngine>,
        ms: u64,
        node: NodeId,
        mut seen: impl FnMut(f32),
    ) {
        let start = nsh_core::time::Instant::now();
        for at in (16..=ms).step_by(16) {
            core.run_component_tasks();
            core.run_frame(start + std::time::Duration::from_millis(at));
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                batch.items.into_iter().for_each(|item| self.observe(item));
            }
            seen(self.animator.value(node));
        }
    }

    fn press(&mut self, core: &mut Core<ApproxTextEngine>, label: &str) {
        let ids: Vec<_> = self
            .labels
            .iter()
            .filter_map(|(&id, name)| {
                (name.starts_with(label) && core.measure(id).is_some()).then_some(id)
            })
            .collect();
        assert_eq!(ids.len(), 1, "{label}: {ids:?}");
        assert!(core.component_event(ids[0], EventKind::Press, &EventPayload::None));
        self.collect(core);
    }
}

fn mount_switch(
    runtime: &tokio::runtime::Runtime,
    reduced: bool,
) -> (Core<ApproxTextEngine>, MountedMotion, Rc<Shell>) {
    let size = Size::new(px(960.0), px(640.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        reduce_motion: reduced,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<SwitchWorkbench>(|| ()).tokens(crate::origami::initial_tokens()));
    let mut mounted = MountedMotion::default();
    mounted.collect(&mut core);
    let shell = SHELL.take().unwrap();
    (core, mounted, shell)
}

#[test]
fn switching_back_before_the_body_fades_in_keeps_only_the_latest_editor_bound() {
    for bookshelf in [false, true] {
        for reduced in [false, true] {
            BOOKSHELF.set(bookshelf);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();
            let _entered = runtime.enter();
            let (mut core, mut mounted, shell) = mount_switch(&runtime, reduced);
            let first = inspect(&mut core, {
                let s = shell.clone();
                move || s.current().unwrap()
            });
            // Finish the initial mount. The next two real tab presses are 32 ms apart.
            for frame in 0..=7 {
                mounted.animator.tick_frame(frame as f64 * 0.016);
            }
            let mut previous = None;
            for (label, original, mark, start, frames) in [
                (SECOND, "second", "B", 1.0, 2),
                (FIRST, "first", "A", 1.032, 12),
            ] {
                mounted.press(&mut core, label);
                let wrapper = mounted.ids(CONTENT)[0];
                let clock = mounted.clock(CONTENT, AnimationProp::Opacity);
                let old = previous.replace(wrapper);
                // Core can reconcile A into B's wrapper. The live binding and
                // the editor it owns must change, not necessarily the view id.
                if let Some(id) = old.filter(|&id| id != wrapper) {
                    assert!(core.measure(id).is_none());
                }
                let starts = mounted
                    .starts
                    .iter()
                    .filter(|&&(node, _, _, _, _)| node == clock)
                    .collect::<Vec<_>>();
                eprintln!(
                    "tab={label} wrapper={wrapper} previous={old:?} clock={clock} starts={starts:?}"
                );
                assert_eq!(starts.len(), usize::from(!reduced));
                // Edit the current mounted editor before the first opacity tick.
                let (doc, caret, scroll) = inspect(&mut core, {
                    let s = shell.clone();
                    let first = first.clone();
                    move || {
                        let doc = s.current().unwrap();
                        assert_eq!(doc.name(), label);
                        assert_eq!(Rc::ptr_eq(&first, &doc), label == FIRST);
                        let api = doc.reference.api::<EditorApi>().unwrap();
                        api.insert(mark.into());
                        let after = doc.source.snapshot().unwrap();
                        assert_eq!(after.rope.to_string(), format!("{mark}{original}"));
                        assert_eq!(after.selections.ranges, [(1, 1)]);
                        (doc, api.selections(), api.scroll_offset())
                    }
                });
                mounted.collect(&mut core);
                let mut samples = Vec::new();
                for frame in 0..=frames {
                    mounted.animator.tick_frame(start + frame as f64 * 0.016);
                    let mut values = Vec::new();
                    mounted.animator.write(
                        |id| (id == wrapper || Some(id) == old).then_some(id),
                        |id, v, _| values.push((id, v.opacity)),
                    );
                    let opacity = mounted.animator.value(clock);
                    assert_eq!(values, [(wrapper, Some(opacity))]);
                    if reduced || frame >= 6 {
                        assert_eq!(opacity, 1.0);
                    } else if frame == 0 {
                        assert_eq!(opacity, 0.96);
                    } else {
                        assert!(opacity >= samples[frame - 1] && opacity <= 1.0);
                        if frame <= 2 {
                            assert!(opacity > samples[frame - 1] && opacity < 1.0);
                        }
                    }
                    samples.push(opacity);
                }
                eprintln!(
                    "bookshelf={bookshelf} reduced={reduced} {label} wrapper={wrapper} clock={clock} opacity={samples:?}"
                );
                mounted.collect(&mut core);
                assert_eq!(mounted.clock(CONTENT, AnimationProp::Opacity), clock);
                inspect(&mut core, {
                    let s = shell.clone();
                    move || {
                        assert!(Rc::ptr_eq(&doc, &s.current().unwrap()));
                        let api = doc.reference.api::<EditorApi>().unwrap();
                        assert_eq!(api.selections(), caret);
                        assert_eq!(api.scroll_offset(), scroll);
                    }
                });
            }
            inspect(&mut core, move || {
                assert!(Rc::ptr_eq(&first, &shell.current().unwrap()));
                assert_eq!(first.source.snapshot().unwrap().rope.to_string(), "Afirst");
                let peer = shell
                    .docs
                    .with(|docs| docs.iter().find(|d| d.name() == SECOND).unwrap().clone());
                assert_eq!(peer.source.snapshot().unwrap().rope.to_string(), "Bsecond");
                let current = first.body.node().expect("mounted A editor");
                assert_ne!(peer.body.node(), Some(current));
            });
        }
    }
}

#[test]
fn workbench_switch_motion_retargets_one_rail_and_leaves_the_new_tab_editable() {
    for bookshelf in [false, true] {
        for reduced in [false, true] {
            BOOKSHELF.set(bookshelf);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();
            let _entered = runtime.enter();
            let (mut core, mut mounted, shell) = mount_switch(&runtime, reduced);
            let rail = mounted.clock(MARKER, AnimationProp::Transform(0));
            let axis = AnimationProp::Transform(0);
            let accent = mounted.clock(ACCENT, axis);
            mounted.run(&mut core, 480, accent, |_| {});
            let first_tab = mounted.animator.value(accent);
            let source = inspect(&mut core, {
                let shell = shell.clone();
                move || shell.current().unwrap().body.node().unwrap()
            });
            let bounds = core.measure(source).unwrap();
            mounted.press(&mut core, SECOND);
            assert_eq!(
                mounted.clock(ACCENT, axis),
                accent,
                "one accent moves from tab to tab"
            );
            let left = mounted.animator.value(accent);
            let mut most = left;
            mounted.run(&mut core, 480, accent, |at| most = most.max(at));
            let second_tab = mounted.animator.value(accent);
            assert!(second_tab > first_tab, "{first_tab} to {second_tab}");
            if reduced {
                assert_eq!((left, most), (second_tab, second_tab));
            } else {
                assert!(left < second_tab, "{left} is there already");
                assert!(most <= second_tab + 4.0, "{most} passes {second_tab}");
            }
            let paper = mounted.clock(CONTENT, AnimationProp::Opacity);
            assert_eq!(
                mounted
                    .starts
                    .iter()
                    .any(|&(node, ms, to, easing, _)| (node, ms, to, easing)
                        == (paper, CONTENT_MS, 1.0, SETTLE)),
                !reduced
            );
            let next = inspect(&mut core, {
                let shell = shell.clone();
                move || {
                    let doc = shell.current().unwrap();
                    assert_eq!(doc.name(), SECOND);
                    doc.reference
                        .api::<EditorApi>()
                        .unwrap()
                        .insert("live ".into());
                    assert!(
                        doc.source
                            .snapshot()
                            .unwrap()
                            .rope
                            .to_string()
                            .contains("live ")
                    );
                    doc.body.node().unwrap()
                }
            });
            let next_bounds = core.measure(next).unwrap();
            assert_eq!(bounds.frame.size, next_bounds.frame.size);
            assert_eq!(bounds.page, next_bounds.page);

            let files = mounted.animator.value(rail);
            assert!(inspect(&mut core, {
                let shell = shell.clone();
                move || active_activity(&shell) == Some(Activity::Files)
            }));
            let mut toolbox = None;
            for (button, activity, ms) in [
                ("文字工具箱", Activity::Toolbox, 480),
                ("资源管理器", Activity::Files, 48),
                // Back before the last trip is over.
                ("文字工具箱", Activity::Toolbox, 480),
                ("资源管理器", Activity::Files, 480),
            ] {
                mounted.press(&mut core, button);
                assert!(
                    inspect(&mut core, {
                        let shell = shell.clone();
                        move || active_activity(&shell) == Some(activity)
                    }),
                    "{button} did not become the selected activity"
                );
                assert_eq!(mounted.clock(MARKER, axis), rail);
                let left = mounted.animator.value(rail);
                let mut range = (left, left);
                mounted.run(&mut core, ms, rail, |at| {
                    range = (range.0.min(at), range.1.max(at));
                });
                let now = mounted.animator.value(rail);
                if ms < 480 {
                    let toolbox: f32 = toolbox.unwrap();
                    assert!(
                        reduced || files < now && now < toolbox,
                        "{now} is under way"
                    );
                    continue;
                }
                let end = if activity == Activity::Files {
                    files
                } else {
                    *toolbox.get_or_insert(now)
                };
                assert_eq!(now, end, "{button} is reached in time");
                if reduced {
                    assert_eq!(range, (end, end), "no trip");
                } else if activity == Activity::Files {
                    assert!(range.0 >= files - 4.0 && left > files, "{range:?}");
                } else {
                    assert!(range.1 <= end + 4.0 && left < end, "{range:?}");
                }
                assert_eq!(
                    inspect(&mut core, {
                        let shell = shell.clone();
                        move || shell.current().unwrap().body.node()
                    }),
                    Some(next)
                );
            }
            mounted.press(&mut core, "资源管理器");
            assert!(inspect(&mut core, {
                let shell = shell.clone();
                move || active_activity(&shell).is_none()
            }));
            mounted.press(&mut core, "文字工具箱");
            assert_eq!(mounted.clock(MARKER, AnimationProp::Transform(0)), rail);
        }
    }
}

#[component]
fn ReselectWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let startup = shell.primary().unwrap().id;
    let layout = if BOOKSHELF.get() {
        "bookshelf"
    } else {
        "modern"
    };
    assert!(
        shell
            .settings
            .apply(settings::WORKBENCH_LAYOUT, None, Some(layout.into()))
    );
    shell.add_with_mode(NativeView::fixture("peer"), Some("B.md".into()), Some(true));
    shell.add_with_mode(
        NativeView::fixture(&"A paragraph.\n\n".repeat(100)),
        Some("A.md".into()),
        Some(true),
    );
    shell.remove_tab(startup, CloseHistory::Forget);
    SHELL.set(Some(shell.clone()));
    render_shell(shell)
}

fn reselect_rich(bookshelf: bool) {
    use nsh_core::tailwind::state::FOCUSED;
    BOOKSHELF.set(bookshelf);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let window = Size::new(px(960.0), px(640.0));
    let mut core = Core::new(ApproxTextEngine, window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(
        &Root::new::<ReselectWorkbench>(|| ()).tokens(crate::origami::initial_tokens()),
    );
    let mut mounted = MountedMotion::default();
    mounted.collect(&mut core);
    let shell = SHELL.take().unwrap();
    let doc = inspect(&mut core, {
        let shell = shell.clone();
        move || {
            let doc = shell.current().unwrap();
            assert_eq!(doc.name(), "A.md");
            let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
            api.set_selection(211, 211);
            api.focus();
            doc
        }
    });
    mounted.collect(&mut core);
    let sink = *mounted.focus.last().expect("Rich requested focus");
    core.set_states(sink, FOCUSED);
    assert!(core.component_event(sink, EventKind::Focus, &EventPayload::None));
    mounted.collect(&mut core);
    inspect(&mut core, {
        let doc = doc.clone();
        move || {
            doc.rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .set_scroll_top(480.0)
        }
    });
    mounted.collect(&mut core);
    let snapshot = |core: &mut Core<ApproxTextEngine>, focused: bool| {
        let doc = doc.clone();
        let shell = shell.clone();
        inspect(core, move || {
            assert!(Rc::ptr_eq(&shell.current().unwrap(), &doc));
            assert_eq!(doc.gate.visible_session().unwrap().is_focused(), focused);
            let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
            let body = doc.source.snapshot().unwrap();
            assert!(api.scroll_top() > 0.0);
            (
                doc.body.node().unwrap(),
                body.revision,
                body.rope.to_string(),
                api.selection().head,
                api.scroll_top(),
            )
        })
    };
    let before = snapshot(&mut core, true);
    let tab = mounted
        .labels
        .iter()
        .find_map(|(&id, name)| name.starts_with("A.md（").then_some(id))
        .unwrap();
    core.set_states(sink, 0);
    assert!(core.component_event(sink, EventKind::Blur, &EventPayload::None));
    core.set_states(tab, FOCUSED);
    core.component_event(tab, EventKind::Focus, &EventPayload::None);
    mounted.collect(&mut core);
    assert_eq!(snapshot(&mut core, false), before);
    assert!(core.component_event(tab, EventKind::Press, &EventPayload::None));
    mounted.collect(&mut core);
    assert_eq!(
        mounted.focus.last(),
        Some(&sink),
        "reselecting the active tab must request its own editor"
    );
    core.set_states(tab, 0);
    core.set_states(sink, FOCUSED);
    assert!(core.component_event(sink, EventKind::Focus, &EventPayload::None));
    mounted.collect(&mut core);
    assert_eq!(snapshot(&mut core, true), before);
}

#[test]
fn modern_reselect_returns_focus_to_the_same_rich_view() {
    reselect_rich(false);
}

#[test]
fn bookshelf_reselect_returns_focus_to_the_same_rich_view() {
    reselect_rich(true);
}
