use super::*;
use crate::origami::live_material_tests::{
    drain_material, install_material_watch, with_material_clock,
};
use nsh_core::{Borders, Color, ViewProps};

#[component]
fn MaterialSpotlightWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    for name in [FIRST, SECOND] {
        shell.add_with_mode(
            NativeView::fixture("material probe"),
            Some(PathBuf::from("C:/texzi-test").join(name)),
            Some(false),
        );
    }
    install_material_watch(shell.draft_dialog_host);
    render_shell(shell)
}

#[derive(Default)]
struct SearchBar {
    input: Option<NodeId>,
    props: HashMap<NodeId, Box<ViewProps>>,
    parents: HashMap<NodeId, NodeId>,
    borders: HashMap<NodeId, Borders>,
    values: HashMap<NodeId, String>,
    query_ink: Option<Color>,
    focus: Option<NodeId>,
    pinned: Option<(NodeId, NodeId)>,
    keymap: Option<Arc<Keymap>>,
}

impl SearchBar {
    fn observe(&mut self, item: MountItem) {
        match item {
            MountItem::Input { id, config } if config.placeholder == "搜索文件、命令或设置…" =>
            {
                assert!(config.auto_focus);
                self.input = Some(id);
                self.query_ink = Some(config.style.color);
            }
            MountItem::ViewProps { id, props } => {
                self.props.insert(id, props);
            }
            MountItem::AccessibilityLabel { id, label } => {
                if let Some(props) = self.props.get_mut(&id) {
                    props.accessibility.label = label;
                }
            }
            MountItem::InputValue { id, text, .. } => {
                self.values.insert(id, text);
            }
            MountItem::Insert { parent, child, .. } => {
                self.parents.insert(child, parent);
            }
            MountItem::ViewStyle { id, style } => {
                self.borders.insert(id, style.borders);
            }
            MountItem::Command {
                id,
                command: Command::Focus,
            } => self.focus = Some(id),
            MountItem::Keymap(keys) => self.keymap = Some(keys),
            MountItem::Remove { id } | MountItem::Delete { id } => {
                assert!(
                    !self
                        .pinned
                        .is_some_and(|(input, bar)| id == input || id == bar),
                    "Spotlight detached the query or its focused border during a preference change"
                );
                self.parents.remove(&id);
                if self.input == Some(id) {
                    self.input = None;
                }
            }
            _ => {}
        }
    }

    fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
        for _ in 0..3 {
            drain_material(core, |item| self.observe(item));
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => {
                        core.component_layout(host, id, &listener, frame);
                    }
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout | EventKind::ViewableItemsChange),
                        payload,
                    ) => {
                        core.component_event(id, kind, &payload);
                    }
                    _ => {}
                }
            }
        }
    }

    fn button(&self, core: &Core<ApproxTextEngine>, label: &str) -> NodeId {
        let mut buttons = self.props.iter().filter_map(|(&id, props)| {
            (props.accessibility.role == AccessibilityRole::Button
                && props.accessibility.label.as_deref() == Some(label)
                && core.measure(id).is_some_and(|m| m.frame.size.width.0 > 0.0))
            .then_some(id)
        });
        let id = buttons
            .next()
            .unwrap_or_else(|| panic!("missing visible {label}"));
        assert!(buttons.next().is_none(), "ambiguous visible {label}");
        id
    }
}

#[test]
fn focused_spotlight_query_repaints_without_losing_its_file_selection() {
    with_material_clock(|clock| {
        let environment = clock.environment(960.0, 640.0);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let mut core = Core::new(ApproxTextEngine, environment.window);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(environment);
        core.mount_root(
            &Root::of::<MaterialSpotlightWorkbench>().tokens(crate::origami::initial_tokens()),
        );
        let mut bar = SearchBar::default();
        bar.settle(&mut core);

        let title = bar.button(&core, SPOTLIGHT_LABEL);
        assert!(core.component_event(title, EventKind::Press, &EventPayload::None));
        bar.settle(&mut core);
        let input = bar.input.expect("Spotlight query");
        let parent = bar.parents[&input];
        let files = bar.button(&core, "搜索范围：文件");
        let idle = bar.borders[&parent];
        assert_eq!(idle.widths.top, px(2.0));
        assert!(idle.colors[0].is_transparent());
        bar.focus = None;
        assert!(core.component_event(files, EventKind::Press, &EventPayload::None));
        bar.settle(&mut core);
        assert_eq!(
            bar.focus,
            Some(input),
            "the scope button requests the native query"
        );
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
        assert!(core.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: QUERY.into(),
                count: 1,
            }
        ));
        bar.settle(&mut core);
        let down = bar
            .keymap
            .as_ref()
            .expect("mounted keyboard shortcuts")
            .find(Keystroke::parse_with("down", false).unwrap(), true, false)
            .fired()
            .expect("Down in the focused query");
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(down as f64))
        ));
        bar.settle(&mut core);
        bar.pinned = Some((input, parent));
        let active = bar.props[&input]
            .accessibility
            .active_descendant
            .expect("active result row");
        let result = &bar.props[&active].accessibility;
        assert_eq!(result.role, AccessibilityRole::Option);
        let label = result
            .label
            .as_deref()
            .expect("active file name")
            .to_owned();
        assert!(label == FIRST || label == SECOND);
        let normal = bar.borders[&parent].colors[0];
        let initial_ink = bar.query_ink.expect("mounted query foreground");
        assert!(
            !normal.is_transparent(),
            "QueryFocus must paint the top edge"
        );
        let before = clock.counts();
        let mut phases = Vec::new();
        let mut inks = Vec::new();
        for (ms, high_contrast) in [
            (0, true),
            (999, true),
            (1000, true),
            (2000, false),
            (3000, false),
        ] {
            clock.advance(ms, high_contrast);
            bar.settle(&mut core);
            let counts = clock.counts();
            let edge = bar.borders[&parent];
            eprintln!(
                "Spotlight {ms}ms input={input} parent={parent} focus={:?} top={:?}/{:?} ink={:?} query={:?} files_selected={} active={:?}/{label} reads={} published={}",
                bar.focus,
                edge.widths.top,
                edge.colors[0],
                bar.query_ink,
                bar.values.get(&input),
                bar.props[&files].accessibility.state.selected,
                bar.props[&input].accessibility.active_descendant,
                counts.0 - before.0,
                counts.1 - before.1
            );
            phases.push((counts.0 - before.0, counts.1 - before.1, edge.colors[0]));
            inks.push(bar.query_ink.expect("mounted query foreground"));
            assert_eq!(bar.input, Some(input));
            assert_eq!(bar.parents[&input], parent);
            assert_eq!(bar.values.get(&input).map(String::as_str), Some(QUERY));
            assert_eq!(bar.focus, Some(input));
            for node in [input, parent, files, active] {
                let bounds = core
                    .measure(node)
                    .expect("queried control is still mounted");
                assert!(bounds.frame.size.width.0 > 0.0 && bounds.frame.size.height.0 > 0.0);
            }
            assert_eq!(
                bar.props[&input].accessibility.active_descendant,
                Some(active)
            );
            assert_eq!(
                bar.props[&active].accessibility.label.as_deref(),
                Some(label.as_str())
            );
            assert!(bar.props[&files].accessibility.state.selected);
            assert_eq!(edge.widths.top, px(2.0));
        }
        let highlight = Color(0xff9359ff);
        assert_ne!(normal, highlight);
        assert_eq!(
            phases,
            [
                (0, 0, normal),
                (0, 0, normal),
                (1, 1, highlight),
                (2, 2, normal),
                (3, 2, normal)
            ]
        );
        assert_eq!(
            inks,
            [
                initial_ink,
                initial_ink,
                Color(0xeff1ecff),
                initial_ink,
                initial_ink
            ],
            "Spotlight query text in high contrast"
        );
    });
}
