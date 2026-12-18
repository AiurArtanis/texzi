use super::{Document, NativeView, Shell, editor};
use crate::rich_projection::Projection;
use nsh_base::{editor::ExternalDocument, rich_editor::state::TextSelection};
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue, ROOT_ID,
    Size, ViewKind,
    element::{Environment, Root},
    keymap::{Keymap, Keystroke},
    platform::Os,
    prelude::*,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc, time::Instant};

mod qa_slash;
mod slash_icons;

thread_local! {
    static DOCUMENT: RefCell<Option<Rc<Document>>> = RefCell::new(None);
}

fn workbench(source: &str, initialize: impl FnOnce(&Document)) -> (Rc<Document>, AnyElement) {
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
    let workbench = view()
        .size_full()
        .child(editor(shell, document.clone(), false))
        .into_element();
    (document, workbench)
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
    .1
}

#[component]
fn EquationWorkbench() -> impl IntoElement {
    let (document, body) = workbench("等式 $x$ 保留", |document| {
        let state = document.gate.session().state();
        let mut position = None;
        state.doc().descendants(&mut |node, at, _, _| {
            if node.ty().name() == "quietEquation" {
                assert!(position.replace(at).is_none());
            }
            true
        });
        document.gate.open_equation_at(position.unwrap()).unwrap();
    });
    let equation = document.gate.session().state().selection().from();
    let reopen = document.gate.clone();
    let undo = document.gate.clone();
    view()
        .child(body)
        .child(nsh_base::button().accessibility_label("公式之外"))
        .child(
            nsh_base::button()
                .accessibility_label("重新编辑测试公式")
                .on_press(move |_: &()| reopen.open_equation_at(equation).unwrap()),
        )
        .child(
            nsh_base::button()
                .accessibility_label("撤销测试公式")
                .on_press(move |_: &()| undo.shell_history(true).unwrap()),
        )
}

#[derive(Default)]
struct Controls {
    first_input: Option<NodeId>,
    labels: HashMap<NodeId, String>,
    keymap: Option<Arc<Keymap>>,
}

impl Controls {
    fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
        self.drain(core, true);
    }

    fn drain(&mut self, core: &mut Core<ApproxTextEngine>, display_frame: bool) {
        for _ in 0..8 {
            core.run_component_tasks();
            if display_frame {
                core.run_frame(Instant::now());
            }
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
                        MountItem::Keymap(keys) => self.keymap = Some(keys),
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

    fn input_binding(&self, stroke: &str) -> Option<u32> {
        self.keymap
            .as_ref()?
            .find(Keystroke::parse_with(stroke, false).unwrap(), true, false)
            .fired()
    }

    fn press(&mut self, core: &mut Core<ApproxTextEngine>, label: &str) {
        assert!(core.component_event(self.id(label), EventKind::Press, &EventPayload::None));
        self.settle(core);
    }

    fn formula_submit_binding(&self) -> Option<u32> {
        let shortcut = Keystroke::parse_with("ctrl+enter", false).unwrap();
        let mut matches = self.keymap.as_ref()?.bindings().iter().filter(|binding| {
            binding.keystroke == shortcut
                && binding.in_text
                && binding.over_focused
                && !binding.for_focus
        });
        let binding = matches.next()?.id;
        assert!(
            matches.next().is_none(),
            "multiple mounted formula shortcuts"
        );
        Some(binding)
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
    assert_eq!(controls.formula_submit_binding(), None);
    core.set_states(input, focused);
    controls.settle(&mut core);
    let first_submit = controls
        .formula_submit_binding()
        .expect("focused formula shortcut");
    assert_eq!(controls.input_binding("ctrl+enter"), Some(first_submit));
    assert_ne!(controls.input_binding("enter"), Some(first_submit));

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
    for composing in [true, false] {
        assert!(core.component_event(
            input,
            EventKind::CompositionChange,
            &EventPayload::Map(vec![("composing", PayloadValue::Bool(composing))]),
        ));
        controls.settle(&mut core);
        let formula_command = controls.formula_submit_binding();
        assert_eq!(formula_command.is_some(), !composing);
        if let Some(command) = formula_command {
            assert_eq!(controls.input_binding("ctrl+enter"), Some(command));
        }
        assert!(core.component_event(
            input,
            EventKind::KeyPress,
            &EventPayload::Map(vec![("key", PayloadValue::Str("Escape".into()))]),
        ));
        controls.settle(&mut core);
        assert_eq!(
            controls.labels.values().any(|name| name == LABEL),
            composing
        );
    }
    controls.settle(&mut core);
    assert!(!controls.labels.values().any(|name| name == LABEL));
    assert_eq!(session.state().selection().head(), equation + 1);
    assert_eq!(body(), original);
    assert_eq!(history(), (0, 0));

    controls.press(&mut core, "重新编辑测试公式");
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
    core.set_states(input, 0);
    controls.drain(&mut core, false);
    assert_eq!(controls.id(LABEL), input);
    core.set_states(done, focused);
    controls.settle(&mut core);
    assert_eq!(controls.id(LABEL), input);
    let focused_submit = controls
        .formula_submit_binding()
        .expect("completion button is inside the formula");
    assert_eq!(controls.input_binding("ctrl+enter"), Some(focused_submit));
    let outside = controls.id("公式之外");
    core.set_states(done, 0);
    core.set_states(outside, focused);
    controls.drain(&mut core, false);
    assert_eq!(controls.formula_submit_binding(), None);
    controls.settle(&mut core);
    assert!(!controls.labels.values().any(|name| name == LABEL));
    assert_eq!(body(), original);
    assert_eq!(history(), (0, 0));

    for complete_with_key in [false, true] {
        controls.press(&mut core, "重新编辑测试公式");
        let input = controls.id(LABEL);
        core.set_states(input, focused);
        core.set_states(outside, 0);
        controls.settle(&mut core);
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
            let command = controls
                .formula_submit_binding()
                .expect("focused formula shortcut");
            assert_eq!(controls.input_binding("ctrl+enter"), Some(command));
            assert!(core.component_event(
                ROOT_ID,
                EventKind::KeyCommand,
                &EventPayload::Value(PayloadValue::Number(f64::from(command))),
            ));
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
        controls.press(&mut core, "撤销测试公式");
        assert_eq!(body(), original);
        assert_eq!(history(), (0, 1));
    }
}
