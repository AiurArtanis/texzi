use super::{Document, NativeView, Shell, editor};
use crate::rich_projection::Projection;
use nsh_base::{editor::ExternalDocument, rich_editor::state::TextSelection};
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue, Size,
    ViewKind,
    element::{Environment, Root},
    platform::Os,
    prelude::*,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Instant};

thread_local! {
    static DOCUMENT: RefCell<Option<Rc<Document>>> = RefCell::new(None);
}

fn workbench(source: &str, initialize: impl FnOnce(&Document)) -> AnyElement {
    let shell = Shell::new();
    let document = shell.add_with_mode(
        NativeView::fixture(source),
        Some(r"C:\texzi-test\rich-form.md".into()),
        Some(true),
    );
    assert!(document.displayed_rich());
    initialize(&document);
    // Native focus normally reaches this scope through the window provider.
    document.editing_focus.set(Some(true));
    DOCUMENT.with(|slot| {
        slot.replace(Some(document.clone()));
    });
    view()
        .size_full()
        .child(editor(shell, document, false))
        .into_element()
}

#[component]
fn SlashWorkbench() -> impl IntoElement {
    workbench("\n\n保留的邻段", |document| {
        let session = document.gate.session();
        let state = session.state();
        let projection = Projection::parse(
            state.schema(),
            document.source.snapshot().unwrap().rope.to_string(),
        )
        .unwrap();
        let start = projection
            .rich_position(0)
            .expect("the leading empty block");
        let mut selection = state.tr();
        selection.set_selection(TextSelection::create(state.doc(), start, None));
        session.dispatch(selection).unwrap();
    })
}

#[component]
fn EquationWorkbench() -> impl IntoElement {
    workbench("等式 $x$ 保留", |document| {
        let state = document.gate.session().state();
        let mut position = None;
        state.doc().descendants(&mut |node, at, _, _| {
            if node.ty().name() == "quietEquation" {
                assert!(position.replace(at).is_none());
            }
            true
        });
        document.gate.open_equation_at(position.unwrap()).unwrap();
    })
}

#[derive(Default)]
struct Controls {
    first_input: Option<NodeId>,
    labels: HashMap<NodeId, String>,
}

impl Controls {
    fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
        for _ in 0..8 {
            core.run_component_tasks();
            core.run_frame(Instant::now());
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => {
                            self.first_input.get_or_insert(id);
                        }
                        MountItem::ViewProps { id, props } => {
                            if let Some(label) = props.accessibility.label {
                                self.labels.insert(id, label.to_string());
                            }
                        }
                        MountItem::Delete { id } => {
                            self.labels.remove(&id);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn id(&self, label: &str) -> NodeId {
        let matches = self
            .labels
            .iter()
            .filter(|(_, name)| name.as_str() == label);
        let ids = matches.map(|(id, _)| *id).collect::<Vec<_>>();
        assert_eq!(ids.len(), 1, "expected one mounted {label}");
        ids[0]
    }
}

#[test]
fn slash_table_option_confirms_through_its_same_document_size_form() {
    let size = Size::new(px(900.0), px(600.0));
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
    core.mount_root(&Root::new::<SlashWorkbench>(|| ()));
    let mut controls = Controls::default();
    controls.settle(&mut core);
    let document = DOCUMENT.with(|slot| slot.take().expect("mounted document"));
    let session = document.gate.session();
    let editor = controls.first_input.expect("rich editor input");
    assert!(core.component_event(editor, EventKind::Focus, &EventPayload::None));

    for value in ["/", "/table"] {
        assert!(core.component_event(
            editor,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: value.into(),
                count: 1
            },
        ));
        controls.settle(&mut core);
    }
    let option = controls.id("表格");
    assert!(core.component_event(option, EventKind::Press, &EventPayload::None));
    controls.settle(&mut core);
    let rows = controls.id("行数");
    let columns = controls.id("列数");
    for (field, count) in [(rows, "2"), (columns, "4")] {
        assert!(core.component_event(
            field,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: count.into(),
                count: 1
            },
        ));
    }
    assert!(core.component_event(controls.id("插入"), EventKind::Press, &EventPayload::None));
    controls.settle(&mut core);

    let state = session.state();
    let table = state
        .doc()
        .content()
        .children()
        .iter()
        .find(|node| node.ty().name() == "table")
        .expect("inserted table");
    assert_eq!(table.child_count(), 2);
    assert_eq!(table.child(0).child_count(), 4);
    let source = document.source.snapshot().unwrap().rope.to_string();
    assert!(
        source.contains("|") && source.ends_with("保留的邻段"),
        "{source}"
    );
    assert!(!source.contains("/table"), "{source}");
}

#[test]
fn equation_field_keeps_its_mount_during_updates_and_returns_after_the_object() {
    const LABEL: &str = "编辑 LaTeX 公式";
    let size = Size::new(px(900.0), px(600.0));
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
    core.mount_root(&Root::new::<EquationWorkbench>(|| ()));
    let mut controls = Controls::default();
    controls.settle(&mut core);
    let document = DOCUMENT.with(|slot| slot.take().expect("mounted document"));
    let session = document.gate.session();
    let equation = session.state().selection().from();
    let input = controls.id(LABEL);

    for (count, value) in [(1, "x+1"), (2, "x+2")] {
        assert!(core.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: value.into(),
                count
            },
        ));
        controls.settle(&mut core);
        assert_eq!(
            controls.id(LABEL),
            input,
            "input remounted on the same formula"
        );
        assert_eq!(
            document.source.snapshot().unwrap().rope.to_string(),
            format!("等式 ${value}$ 保留"),
        );
    }
    assert!(core.component_event(
        input,
        EventKind::KeyPress,
        &EventPayload::Map(vec![("key", PayloadValue::Str("Escape".into()))]),
    ));
    controls.settle(&mut core);
    assert!(!controls.labels.values().any(|name| name == LABEL));
    assert_eq!(session.state().selection().head(), equation + 1);
}
