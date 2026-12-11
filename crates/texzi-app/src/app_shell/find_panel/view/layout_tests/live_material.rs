use super::*;
use crate::app_shell::reading_column_tests::inspect;
use crate::origami::live_material_tests::{
    drain_material, install_material_poll, with_material_clock,
};
use nsh_core::{Color, Outline, ViewStyle, tailwind::state::FOCUSED};

const QUERY: &str = "Needle";

thread_local! {
    pub(super) static SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
}

#[component]
pub(super) fn MaterialFind() -> impl IntoElement {
    let root = element_ref();
    install_material_poll(root);
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture("Needle and needle"),
        Some("find-material.md".into()),
        Some(false),
    );
    doc.gate.source_mounted();
    SHELL.with(|slot| slot.replace(Some(shell.clone())));
    view()
        .size_full()
        .element_ref(&root)
        .child(overlay(shell, doc, computed(|| px(0.0))))
}

#[derive(Default)]
struct FindNodes {
    input: Option<NodeId>,
    filter: Option<NodeId>,
    parents: HashMap<NodeId, NodeId>,
    styles: HashMap<NodeId, Box<ViewStyle>>,
    values: HashMap<NodeId, String>,
    input_ink: HashMap<NodeId, Color>,
    selected: bool,
    pinned: Option<[NodeId; 3]>,
    detached: bool,
}

impl FindNodes {
    fn pump(&mut self, core: &mut Core<ApproxTextEngine>) {
        drain_material(core, |item| match item {
            MountItem::Input { id, config } if config.placeholder == "查找文字" => {
                assert!(config.auto_focus);
                self.input = Some(id);
                self.input_ink.insert(id, config.style.color);
            }
            MountItem::InputValue { id, text, .. } => {
                self.values.insert(id, text);
            }
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some("区分大小写") =>
            {
                self.filter = Some(id);
                self.selected = props.accessibility.state.selected;
            }
            MountItem::Insert { child, parent, .. } => {
                self.parents.insert(child, parent);
            }
            MountItem::ViewStyle { id, style } => {
                self.styles.insert(id, style);
            }
            MountItem::Remove { id } | MountItem::Delete { id } => {
                self.detached |= self.pinned.is_some_and(|ids| ids.contains(&id));
                self.parents.remove(&id);
                self.styles.remove(&id);
                self.values.remove(&id);
                self.input_ink.remove(&id);
            }
            _ => {}
        });
    }

    fn ids(&self) -> [NodeId; 3] {
        let input = self.input.expect("mounted Find query");
        [
            input,
            self.parents[&input],
            self.filter.expect("case button"),
        ]
    }

    fn paint(&self) -> FindPaint {
        let [input, housing, filter] = self.ids();
        FindPaint {
            query_ink: self.input_ink[&input],
            field: self.styles[&housing].background_color,
            ring: self.styles[&housing].outline,
            filter_fill: self.styles[&filter].background_color,
            filter_edge: self.styles[&filter].borders.uniform(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct FindPaint {
    query_ink: Color,
    field: Color,
    ring: Outline,
    filter_fill: Color,
    filter_edge: Option<(Points, Color)>,
}

#[test]
fn focused_find_query_and_selected_case_follow_the_system_material_poll() {
    with_material_clock(|clock| {
        let env = clock.environment(900.0, 600.0);
        let mut core = Core::new(ApproxTextEngine, env.window);
        core.set_environment(env);
        core.mount_root(&Root::of::<MaterialFind>().tokens(crate::origami::initial_tokens()));
        let mut nodes = FindNodes::default();
        nodes.pump(&mut core);
        let shell = SHELL.with(|slot| slot.take().unwrap());
        let action = shell.clone();
        inspect(&mut core, move || {
            action.owner.run(|| action.run("texzi.find.open"))
        });
        nodes.pump(&mut core);
        let ids @ [input, _, _] = nodes.ids();
        nodes.pinned = Some(ids);
        assert!(!nodes.selected);

        // Deliver the focus event reported by a native input. Alt+C uses this
        // command without moving focus. A literal query needs no external worker.
        core.set_states(input, FOCUSED);
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
        inspect(&mut core, move || {
            shell.owner.run(|| shell.run("texzi.find.toggleCase"))
        });
        assert!(core.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: QUERY.into(),
                count: 1,
            },
        ));
        nodes.pump(&mut core);
        let initial = nodes.paint();
        let (reads, publications) = clock.counts();
        let mut stages = Vec::new();
        for (ms, high_contrast) in [
            (0, true),
            (999, true),
            (1000, true),
            (2000, false),
            (3000, false),
        ] {
            clock.advance(ms, high_contrast);
            nodes.pump(&mut core);
            let (read, publish) = clock.counts();
            let counts = (read - reads, publish - publications);
            let value = nodes.values.get(&input).cloned();
            let paint = nodes.paint();
            eprintln!(
                "FIND_MATERIAL t={ms} ids={:?} detached={} value={value:?} selected={} counts={counts:?} {paint:?}",
                nodes.ids(),
                nodes.detached,
                nodes.selected
            );
            stages.push((
                counts,
                nodes.ids(),
                nodes.detached,
                value,
                nodes.selected,
                paint,
            ));
        }
        for (stage, expected) in stages.iter().zip([(0, 0), (0, 0), (1, 1), (2, 2), (3, 2)]) {
            let (counts, live_ids, detached, value, selected, paint) = stage;
            assert_eq!(*counts, expected);
            assert_eq!(*live_ids, ids);
            assert!(!*detached);
            assert_eq!(value.as_deref(), Some(QUERY));
            assert!(*selected);
            assert_eq!((paint.ring.width, paint.ring.offset), (px(2.0), px(-3.0)));
        }
        for index in [0, 1, 3, 4] {
            assert_eq!(stages[index].5, initial);
        }
        let high = stages[2].5;
        let highlight = Color(0xff9359ff);
        let system_text = Color(0xeff1ecff);
        assert_eq!(high.field, Color(0x193553ff));
        assert_eq!(high.filter_edge, Some((px(1.5), system_text)));
        assert_eq!((high.ring.color, high.filter_fill), (highlight, highlight));
        assert_ne!(high.ring.color, initial.ring.color);
        assert_ne!(high.filter_edge, initial.filter_edge);
        assert_eq!(
            high.query_ink, system_text,
            "Find query text in high contrast"
        );
    });
}
