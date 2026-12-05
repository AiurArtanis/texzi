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
    "Second display:\n\n$$\ns = v \\times t\n$$\n\nGuard.\n",
);
const LATEX: &str = r"s = v \times t";

thread_local! {
    static GROUPS: RefCell<Option<(Rc<Document>, Rc<Document>)>> = const { RefCell::new(None) };
}

#[component]
fn EquationEntryWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let left = shell.add_with_mode(
        NativeView::fixture(SOURCE),
        Some(r"C:\texzi-test\equation-action.md".into()),
        Some(true),
    );
    let right = shell.mount_split(&left, false).unwrap();
    right.gate.to_rich();
    assert!(right.displayed_rich());
    shell.second_active.set(false);
    GROUPS.with(|groups| groups.replace(Some((left.clone(), right.clone()))));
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
                        if let Some(label) = props.accessibility.label {
                            controls.insert(id, (label.to_string(), props.accessibility.role));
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
    let (left, right) = GROUPS.with(|groups| groups.take().expect("mounted editor panes"));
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
