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
fn equation_draft_waits_for_completion_or_ctrl_enter_and_escape_keeps_source_and_history() {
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
    let focused = nsh_core::tailwind::state::FOCUSED;
    let original = "等式 $x$ 保留";
    let body = || document.source.snapshot().unwrap().rope.to_string();
    let history = || {
        document
            .source
            .inspect(|store, view| store.history_depth(store.view(view).unwrap().doc).unwrap())
    };
    let key = |core: &mut Core<ApproxTextEngine>, from: NodeId, name: &str| {
        let stroke = nsh_core::keymap::Keystroke::parse_with(
            if name == "Enter" {
                "ctrl+enter"
            } else {
                "escape"
            },
            false,
        )
        .unwrap();
        assert!(core.key_captured(from, Some(&stroke)));
        let mut event = KeyEvent::default();
        event.key = name.to_owned().into();
        event.default_prevented = true;
        event.modifiers.ctrl = name == "Enter";
        let mut path = Vec::new();
        core.key_path(from, &mut path);
        let mut handled = false;
        for node in path {
            if core.listens(node, EventKind::KeyDown) {
                handled |= core.component_event(
                    node,
                    EventKind::KeyDown,
                    &EventPayload::Key(event.clone()),
                );
            }
        }
        assert!(handled);
    };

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
        assert_eq!(body(), original);
        assert_eq!(history(), (0, 0));
    }
    key(&mut core, input, "Escape");
    controls.settle(&mut core);
    assert!(!controls.labels.values().any(|name| name == LABEL));
    assert_eq!(session.state().selection().head(), equation + 1);
    assert_eq!(body(), original);
    assert_eq!(history(), (0, 0));

    document.gate.open_equation_at(equation).unwrap();
    controls.settle(&mut core);
    let input = controls.id(LABEL);
    let done = controls.id("完成公式编辑");
    core.set_states(input, focused);
    controls.settle(&mut core);
    assert!(core.component_event(
        input,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "cancel after tab".into(),
            count: 1
        },
    ));
    core.set_states(done, focused);
    core.set_states(input, 0);
    controls.settle(&mut core);
    assert_eq!(controls.id(LABEL), input);
    core.set_states(controls.first_input.expect("editor input"), focused);
    core.set_states(done, 0);
    controls.settle(&mut core);
    assert!(!controls.labels.values().any(|name| name == LABEL));
    assert_eq!(body(), original);
    assert_eq!(history(), (0, 0));

    for complete_with_key in [false, true] {
        document.gate.open_equation_at(equation).unwrap();
        controls.settle(&mut core);
        let input = controls.id(LABEL);
        assert!(core.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "s₀".into(),
                count: 1
            },
        ));
        controls.settle(&mut core);
        assert_eq!(body(), original);
        if complete_with_key {
            key(&mut core, input, "Enter");
        } else {
            assert!(core.component_event(
                controls.id("完成公式编辑"),
                EventKind::Press,
                &EventPayload::None,
            ));
        }
        controls.settle(&mut core);
        assert!(!controls.labels.values().any(|name| name == LABEL));
        assert_eq!(body(), "等式 $s₀$ 保留");
        assert_eq!(history(), (1, 0));
        assert_eq!(session.state().selection().head(), equation + 1);
        document.gate.shell_history(true).unwrap();
        controls.settle(&mut core);
        assert_eq!(body(), original);
        assert_eq!(history(), (0, 1));
    }
}
