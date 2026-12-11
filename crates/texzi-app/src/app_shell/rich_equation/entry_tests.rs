use super::*;
use crate::{editor_owner::NativeView, rich_owner::EquationEditor};
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, Op,
    element::{Environment, JsEvent, Root, RustCall, RustOp, ToJs},
    platform::Os,
};
use std::{cell::RefCell, collections::BTreeMap, time::Instant};

const SOURCE: &str = concat!(
    "First display:\r\n\r\n$$\r\ns = v \\times t\r\n$$\r\n\r\n",
    "A deliberately long neighboring line of ordinary text must wrap in a narrow split pane.\n\n",
    "$$\ns = v \\times t\n$$\n\nGuard.\n",
);
const LATEX: &str = r"s = v \times t";
const EDITOR_FOCUS_SCOPE: &str = "texzi.rich.focus-scope";

struct Workbench {
    left: Rc<Document>,
    right: Rc<Document>,
    read_only: Signal<bool>,
}

thread_local! {
    static WORKBENCH: RefCell<Option<Workbench>> = const { RefCell::new(None) };
}

#[component]
fn EquationEntryWorkbench() -> impl IntoElement {
    render_equation_workbench(SOURCE)
}

const FORMULA_TARGET: &str = "Formula target";

#[component]
fn EquationRevisionWorkbench() -> impl IntoElement {
    let source = format!(
        "{FORMULA_TARGET}\n\nInline $a$.\n\n{}",
        "Viewport filler.\n\n".repeat(80)
    );
    render_equation_workbench(&source)
}

fn render_equation_workbench(source: &str) -> impl IntoElement + use<> {
    let shell = Shell::new();
    let left = shell.add_with_mode(
        NativeView::fixture(source),
        Some(r"C:\texzi-test\equation-action.md".into()),
        Some(true),
    );
    let right = shell.mount_split(&left, false).unwrap();
    right.gate.to_rich();
    assert!(right.displayed_rich());
    shell.second_active.set(false);
    WORKBENCH.with(|workbench| {
        workbench.replace(Some(Workbench {
            left,
            right,
            read_only: shell.handoff_pending,
        }))
    });
    let switch = shell.clone();
    view()
        .size_full()
        .child(
            nsh_base::button()
                .accessibility_label("测试切换到右组")
                .on_press(move |_: &()| switch.focus_group(2)),
        )
        .child(super::super::groups(shell))
}

type Controls = BTreeMap<NodeId, (String, AccessibilityRole)>;

fn settle(core: &mut Core<ApproxTextEngine>, controls: &mut Controls) {
    for _ in 0..12 {
        core.run_component_tasks();
        core.run_frame(Instant::now());
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::ViewProps { id, props } => {
                        let name = props.accessibility.label.as_deref().or_else(|| {
                            props
                                .test_id
                                .as_deref()
                                .filter(|id| *id == EDITOR_FOCUS_SCOPE)
                        });
                        if let Some(name) = name {
                            controls.insert(id, (name.to_owned(), props.accessibility.role));
                        } else {
                            controls.remove(&id);
                        }
                    }
                    MountItem::Delete { id } => {
                        controls.remove(&id);
                    }
                    _ => {}
                }
            }
        }
        let mut events = Vec::new();
        core.take_events(&mut events);
        for event in events {
            match event {
                JsEvent::Event(id, kind @ (EventKind::Layout | EventKind::TextLayout), payload) => {
                    core.component_event(id, kind, &payload);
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

fn button_ids(core: &Core<ApproxTextEngine>, controls: &Controls, label: &str) -> Vec<NodeId> {
    let mut buttons = controls
        .iter()
        .filter_map(|(&id, (name, role))| {
            (name == label && *role == AccessibilityRole::Button).then_some(id)
        })
        .collect::<Vec<_>>();
    buttons.sort_by(|&a, &b| {
        core.measure(a)
            .unwrap()
            .page
            .y
            .0
            .total_cmp(&core.measure(b).unwrap().page.y.0)
    });
    buttons
}

fn press(core: &mut Core<ApproxTextEngine>, controls: &mut Controls, id: NodeId) {
    assert!(core.component_event(id, EventKind::Press, &EventPayload::None));
    settle(core, controls);
}

fn inspect_editor<T: 'static>(
    core: &mut Core<ApproxTextEngine>,
    doc: &Rc<Document>,
    read: impl Fn(&Document) -> T + 'static,
) -> T {
    let doc = doc.clone();
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    core.apply(Op::Rust(RustOp {
        call: 1,
        run: RustCall::Op(Box::new(move |_| {
            output.replace(Some(read(&doc)));
            Ok(Box::new(()) as Box<dyn ToJs>)
        })),
    }))
    .unwrap();
    result.take().expect("mounted editor inspection")
}

fn open_formula(core: &mut Core<ApproxTextEngine>, doc: &Rc<Document>) -> Option<EquationEditor> {
    inspect_editor(core, doc, |doc| doc.gate.equation_editor())
}

#[test]
fn display_entry_tracks_editor_revision_and_visible_range() {
    let size = Size::new(px(1100.0), px(630.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<EquationRevisionWorkbench>(|| ()));
    let mut controls = Controls::new();
    settle(&mut core, &mut controls);
    let Workbench { left, right, .. } =
        WORKBENCH.with(|workbench| workbench.take().expect("mounted editor panes"));
    let session = left.gate.session();
    let entries =
        |core: &Core<ApproxTextEngine>, controls: &Controls| button_ids(core, controls, "编辑公式");
    let display_equations = |core: &mut Core<ApproxTextEngine>| {
        inspect_editor(core, &left, |doc| {
            let mut kinds = Vec::new();
            doc.gate
                .session()
                .state()
                .doc()
                .descendants(&mut |node, _, _, _| {
                    if node.ty().name() == "quietEquation" {
                        kinds.push(node.attrs()["display"].as_bool().unwrap());
                    }
                    true
                });
            assert!(
                kinds.contains(&false),
                "fixture retains its inline equation"
            );
            kinds.into_iter().filter(|&display| display).count()
        })
    };
    assert_eq!(display_equations(&mut core), 0);
    assert!(entries(&core, &controls).is_empty());

    inspect_editor(&mut core, &left, |doc| {
        let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
        api.set_selection(1, 1 + FORMULA_TARGET.len() as u32);
        for input in ["$", "$", "y", "$", "$"] {
            api.insert_text(input.to_owned());
        }
    });
    settle(&mut core, &mut controls);
    assert_eq!(display_equations(&mut core), 1);
    let right_selection = right.gate.session().state().selection().to_json();
    let visible = entries(&core, &controls);
    assert_eq!(visible.len(), 1);
    press(&mut core, &mut controls, visible[0]);
    let form = open_formula(&mut core, &left).expect("mounted display entry opens");
    assert!(form.block);
    assert_eq!(form.latex, "y");
    let done = button_ids(&core, &controls, "完成公式编辑");
    assert_eq!(done.len(), 1);
    press(&mut core, &mut controls, done[0]);

    for (top, expected) in [(1200.0, 0), (0.0, 1)] {
        inspect_editor(&mut core, &left, move |doc| {
            doc.rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .set_scroll_top(top);
        });
        settle(&mut core, &mut controls);
        let actual = inspect_editor(&mut core, &left, |doc| {
            doc.rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .scroll_top()
        });
        assert_eq!(actual, top);
        assert_eq!(
            entries(&core, &controls).len(),
            expected,
            "scroll top {top}"
        );
    }

    // The panes share a document. Check independence while the document is
    // unchanged; edits and history can remap the sibling's selection.
    assert_eq!(
        right.gate.session().state().selection().to_json(),
        right_selection
    );
    inspect_editor(&mut core, &left, |doc| doc.gate.shell_history(true)).unwrap();
    settle(&mut core, &mut controls);
    assert_eq!(display_equations(&mut core), 0);
    assert!(entries(&core, &controls).is_empty());
    assert!(left.gate.session() == session);

    inspect_editor(&mut core, &left, |doc| doc.gate.to_source());
    settle(&mut core, &mut controls);
    assert!(!inspect_editor(&mut core, &left, Document::displayed_rich));
    inspect_editor(&mut core, &left, |doc| doc.gate.to_rich());
    settle(&mut core, &mut controls);
    assert!(inspect_editor(&mut core, &left, Document::displayed_rich));
    assert!(left.gate.session() != session);
    assert_eq!(display_equations(&mut core), 0);
    assert!(entries(&core, &controls).is_empty());
}

fn box_at(x: f32, y: f32, width: f32, height: f32) -> Bounds<Points> {
    Bounds::new(Point::new(px(x), px(y)), Size::new(px(width), px(height)))
}

#[test]
fn formula_panel_uses_the_content_column_and_flips_inside_its_own_pane() {
    let wide = Size::new(px(900.0), px(560.0));
    assert_eq!(
        card_frame(wide, box_at(65.0, 180.0, 90.0, 24.0), 81.0),
        box_at(65.0, 208.0, 448.0, 81.0)
    );
    assert_eq!(
        card_frame(wide, box_at(65.0, 510.0, 90.0, 24.0), 81.0),
        box_at(65.0, 425.0, 448.0, 81.0)
    );
    let narrow = Size::new(px(154.0), px(190.0));
    assert_eq!(
        card_frame(narrow, box_at(36.0, 150.0, 75.0, 24.0), 81.0),
        box_at(4.0, 65.0, 148.0, 81.0)
    );
}

#[test]
fn formula_entry_keeps_the_content_column_in_wide_and_narrow_panes() {
    assert_eq!(
        entry_frame(px(450.0), box_at(65.0, 90.0, 78.0, 24.0)),
        box_at(65.0, 114.0, 76.0, 20.0)
    );
    assert_eq!(
        entry_frame(px(156.0), box_at(16.0, 90.0, 78.0, 24.0)),
        box_at(16.0, 114.0, 76.0, 20.0)
    );
    assert_eq!(
        entry_frame(px(82.0), box_at(16.0, 90.0, 78.0, 24.0)),
        box_at(16.0, 114.0, 66.0, 20.0)
    );
}

#[test]
fn short_formula_card_bounds_its_actual_header_and_input() {
    let viewport = Size::new(px(242.0), px(58.0));
    let metrics = form_metrics(viewport.height.0, 52.0);
    assert_eq!(form_metrics(560.0, 34.0).height(), 81.0);
    assert_eq!(metrics.height(), 51.0);
    assert_eq!(metrics.input, 20.0);

    let frame = card_frame(viewport, box_at(16.0, 18.0, 78.0, 24.0), metrics.height());
    let input_bottom =
        frame.origin.y.0 + metrics.padding + metrics.header + metrics.gap + metrics.input;
    assert!(frame.origin.y.0 >= PANE_INSET);
    assert!(input_bottom <= viewport.height.0 - PANE_INSET - metrics.padding);
}

fn mounted_pane(
    core: &Core<ApproxTextEngine>,
    controls: &Controls,
    point: Point<Points>,
) -> Bounds<Points> {
    let panes = controls
        .iter()
        .filter(|(_, (name, _))| name == EDITOR_FOCUS_SCOPE)
        .map(|(&id, _)| {
            let view = core.measure(id).expect("laid-out editor pane");
            Bounds::new(view.page, view.frame.size)
        })
        .collect::<Vec<_>>();
    assert_eq!(panes.len(), 2, "{panes:?}");
    let matching = panes
        .iter()
        .copied()
        .filter(|pane| {
            pane.origin.x <= point.x
                && point.x < pane.origin.x + pane.size.width
                && pane.origin.y <= point.y
                && point.y < pane.origin.y + pane.size.height
        })
        .collect::<Vec<_>>();
    assert_eq!(matching.len(), 1, "formula at {point:?}; panes {panes:?}");
    matching[0]
}

fn check_mounted_panel(
    core: &mut Core<ApproxTextEngine>,
    controls: &Controls,
    doc: &Rc<Document>,
    pos: usize,
) {
    let anchor = inspect_editor(core, doc, move |doc| {
        doc.gate
            .session()
            .page_coords_at_pos(pos)
            .expect("formula caret")
    });
    let paper = mounted_pane(core, controls, anchor.origin);
    let card_ids = controls
        .iter()
        .filter(|(_, (name, _))| name == "公式编辑")
        .map(|(&id, _)| id)
        .collect::<Vec<_>>();
    assert_eq!(card_ids.len(), 1);
    let card = core.measure(card_ids[0]).unwrap();
    let card_right = card.page.x + card.frame.size.width;
    let card_bottom = card.page.y + card.frame.size.height;
    assert!(card.frame.size.width.0 > 0.0 && card.frame.size.height.0 > 0.0);
    assert!(card.page.x >= paper.origin.x && card_right <= paper.origin.x + paper.size.width);
    assert!(card.page.y >= paper.origin.y && card_bottom <= paper.origin.y + paper.size.height);
    assert!(
        (card.page.x - anchor.origin.x).0.abs() <= 3.0,
        "card left {:?}, formula start {:?}, pane {:?}",
        card.page,
        anchor.origin,
        paper
    );
}

#[test]
fn visible_equation_buttons_open_the_matching_atom_in_each_edit_group() {
    let size = Size::new(px(1100.0), px(630.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<EquationEntryWorkbench>(|| ()));
    let mut controls = Controls::new();
    settle(&mut core, &mut controls);
    let Workbench { left, right, .. } =
        WORKBENCH.with(|workbench| workbench.take().expect("mounted editor panes"));
    let positions = |doc: &Document| {
        let state = doc.gate.session().state();
        let mut positions = Vec::new();
        state.doc().descendants(&mut |node, pos, _, _| {
            if node.ty().name() == "quietEquation" {
                positions.push(pos);
            }
            true
        });
        assert_eq!(positions.len(), 2);
        positions
    };
    let left_positions = positions(&left);
    let right_positions = positions(&right);
    let initial_right = right.gate.session().state().selection().to_json();

    let visible = inspect_editor(&mut core, &left, |doc| {
        doc.rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .visible_document_range()
    })
    .expect("left rich viewport has real measured text");
    for (choice, expected) in left_positions.into_iter().enumerate() {
        let buttons = button_ids(&core, &controls, "编辑公式");
        assert_eq!(
            buttons.len(),
            2,
            "left viewport {visible:?}; labels {controls:?}"
        );
        press(&mut core, &mut controls, buttons[choice]);
        let form = open_formula(&mut core, &left).expect("left formula opens");
        check_mounted_panel(&mut core, &controls, &left, expected);
        assert_eq!(form.latex, LATEX);
        assert_eq!(left.gate.session().state().selection().from(), expected);
        assert_eq!(
            right.gate.session().state().selection().to_json(),
            initial_right
        );
        let done = button_ids(&core, &controls, "完成公式编辑");
        assert_eq!(done.len(), 1);
        press(&mut core, &mut controls, done[0]);
    }

    let switch = button_ids(&core, &controls, "测试切换到右组");
    assert_eq!(switch.len(), 1);
    press(&mut core, &mut controls, switch[0]);
    let left_before = left.gate.session().state().selection().to_json();
    let buttons = button_ids(&core, &controls, "编辑公式");
    assert_eq!(buttons.len(), 2);
    press(&mut core, &mut controls, buttons[1]);
    let form = open_formula(&mut core, &right).expect("right formula opens");
    check_mounted_panel(&mut core, &controls, &right, right_positions[1]);
    assert_eq!(form.latex, LATEX);
    assert_eq!(
        right.gate.session().state().selection().from(),
        right_positions[1]
    );
    assert_eq!(
        left.gate.session().state().selection().to_json(),
        left_before
    );
    for doc in [&left, &right] {
        assert_eq!(
            inspect_editor(&mut core, doc, |doc| doc
                .source
                .current_body()
                .unwrap()
                .to_utf8()),
            SOURCE.as_bytes()
        );
    }
    assert!(open_formula(&mut core, &left).is_none());
}

#[test]
fn compact_formula_entry_keeps_the_measured_neighbor_clear() {
    let size = Size::new(px(335.0), px(240.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<EquationEntryWorkbench>(|| ()));
    let mut controls = Controls::new();
    settle(&mut core, &mut controls);
    let Workbench {
        left, read_only, ..
    } = WORKBENCH.with(|workbench| workbench.take().expect("mounted narrow groups"));
    let (pos, start, end, following) = inspect_editor(&mut core, &left, |doc| {
        let session = doc.gate.session();
        let state = session.state();
        let mut first = None;
        state.doc().descendants(&mut |node, pos, _, _| {
            if node.ty().name() == "quietEquation" && first.is_none() {
                first = Some(pos);
            }
            true
        });
        let formula = first.unwrap();
        (
            formula,
            session.page_coords_at_pos(formula).unwrap(),
            session.page_coords_at_pos(formula + 1).unwrap(),
            session.page_coords_at_pos(formula + 3).unwrap(),
        )
    });
    let pane = mounted_pane(&core, &controls, start.origin);
    assert!(pane.size.width.0 < 180.0, "{pane:?}");
    let entry = button_ids(&core, &controls, "编辑公式")[0];
    let button = core.measure(entry).unwrap();
    let gap = (following.origin.y - end.origin.y - end.size.height).0;
    assert!(
        (button.page.x - start.origin.x).0.abs() <= 1.0,
        "{button:?}"
    );
    assert!(button.page.y >= end.origin.y + end.size.height - px(1.0));
    assert!(
        button.page.y + button.frame.size.height <= following.origin.y + px(1.0),
        "entry {button:?}, next text {following:?}"
    );

    press(&mut core, &mut controls, entry);
    assert_eq!(open_formula(&mut core, &left).unwrap().latex, LATEX);
    let find = |label: &str| {
        let (&id, _) = controls
            .iter()
            .find(|(_, (name, _))| name == label)
            .unwrap();
        let measured = core.measure(id).unwrap();
        Bounds::new(measured.page, measured.frame.size)
    };
    let card = find("公式编辑");
    let input = find("编辑 LaTeX 公式");
    assert!(card.origin.x >= pane.origin.x && card.origin.y >= pane.origin.y);
    assert!(card.origin.x + card.size.width <= pane.origin.x + pane.size.width);
    assert!(card.origin.y + card.size.height <= pane.origin.y + pane.size.height);
    assert!(input.size.height.0 > 0.0);
    assert!(input.origin.y + input.size.height < card.origin.y + card.size.height);
    assert!(
        input.origin.x >= card.origin.x
            && input.origin.x + input.size.width <= card.origin.x + card.size.width
    );

    let done = button_ids(&core, &controls, "完成公式编辑")[0];
    press(&mut core, &mut controls, done);
    inspect_editor(&mut core, &left, move |_| read_only.set(true));
    settle(&mut core, &mut controls);
    assert!(button_ids(&core, &controls, "编辑公式").is_empty());
    let read_only_gap = inspect_editor(&mut core, &left, move |doc| {
        let session = doc.gate.session();
        let end = session.page_coords_at_pos(pos + 1).unwrap();
        let following = session.page_coords_at_pos(pos + 3).unwrap();
        (following.origin.y - end.origin.y - end.size.height).0
    });
    assert!((gap - read_only_gap - DISPLAY_EQUATION_ACTION_HEIGHT).abs() <= 1.0);

    assert_eq!(
        inspect_editor(&mut core, &left, |doc| doc
            .source
            .current_body()
            .unwrap()
            .to_utf8()),
        SOURCE.as_bytes()
    );
}
