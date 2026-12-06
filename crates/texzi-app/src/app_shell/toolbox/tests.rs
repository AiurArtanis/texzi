use super::*;
use crate::{editor_owner::NativeView, table_controls::cell_position};
use nsh_base::rich_editor::state::{KeyEvent as RichKeyEvent, TextSelection};
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, Op,
    element::{Environment, JsEvent, Root, RustCall, RustOp, ToJs},
    platform::Os,
};
use std::{collections::BTreeMap, time::Instant};

const LEFT: &str = concat!(
    "First paragraph.\r\n\r\n",
    "| A | B | C |\r\n| :--- | ---: | --- |\r\n",
    "| A1 | B1 | C1 |\r\n| A2 | B2 | C2 |\r\n\r\n",
    "Between tables.\n\n",
    "| X | Y |\n| --- | --- |\n| X1 | Y1 |\n\nLast paragraph.\n",
);
const RIGHT: &str = "Only the right pane's paragraph.\n";

thread_local! {
    static PANES: RefCell<Option<(Rc<Shell>, Rc<Document>, Rc<Document>)>> =
        const { RefCell::new(None) };
}

#[component]
fn ToolWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let right = shell.add_with_mode(
        NativeView::fixture(RIGHT),
        Some(r"C:\texzi-test\right.md".into()),
        Some(true),
    );
    let left = shell.add_with_mode(
        NativeView::fixture(LEFT),
        Some(r"C:\texzi-test\left.md".into()),
        Some(true),
    );
    let right = shell.mount_split(&right, false).unwrap();
    right.gate.to_rich();
    shell.toolbox_open.set(true);
    PANES.with(|panes| panes.replace(Some((shell.clone(), left, right))));
    view()
        .size_full()
        .flex_row()
        .child(view().w(px(226.0)).child(panel(shell.clone())))
        .child(
            view()
                .min_w(px(0.0))
                .flex_1()
                .child(super::super::groups(shell)),
        )
}

#[derive(Default)]
struct Labels(BTreeMap<NodeId, String>);

impl Labels {
    fn one(&self, label: &str) -> NodeId {
        let matches: Vec<_> = self.0.iter().filter(|(_, value)| *value == label).collect();
        assert_eq!(matches.len(), 1, "{label}: {:?}", self.0);
        *matches[0].0
    }

    fn lacks(&self, label: &str) -> bool {
        !self.0.values().any(|value| value == label)
    }
}

fn settle(core: &mut Core<ApproxTextEngine>, labels: &mut Labels) {
    for _ in 0..12 {
        core.run_component_tasks();
        core.run_frame(Instant::now());
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::ViewProps { id, props } => {
                        if let Some(label) = props
                            .accessibility
                            .label
                            .as_deref()
                            .or(props.test_id.as_deref())
                        {
                            labels.0.insert(id, label.to_owned());
                        } else {
                            labels.0.remove(&id);
                        }
                    }
                    MountItem::Delete { id } => {
                        labels.0.remove(&id);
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

fn run(core: &mut Core<ApproxTextEngine>, action: impl FnOnce() + 'static) {
    core.apply(Op::Rust(RustOp {
        call: 1,
        run: RustCall::Op(Box::new(move |_| {
            action();
            Ok(Box::new(()) as Box<dyn ToJs>)
        })),
    }))
    .unwrap();
}

fn set_cell(
    core: &mut Core<ApproxTextEngine>,
    doc: &Rc<Document>,
    block: usize,
    row: usize,
    column: usize,
) {
    let doc = doc.clone();
    run(core, move || {
        let session = doc.gate.session();
        let state = session.state();
        let position = cell_position(state.doc(), block, row, column).unwrap();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), position, None));
        session.dispatch(tr).unwrap();
    });
}

fn bytes(doc: &Document) -> Vec<u8> {
    doc.source.inspect(|store, id| {
        store
            .snapshot(store.view(id).unwrap().doc)
            .unwrap()
            .body
            .to_utf8()
    })
}

#[test]
fn mounted_toolbox_and_ring_follow_active_cell_and_keep_the_other_group_unchanged() {
    let size = Size::new(px(1280.0), px(720.0));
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
    core.mount_root(&Root::new::<ToolWorkbench>(|| ()));
    let mut labels = Labels::default();
    settle(&mut core, &mut labels);
    let (shell, left, right) = PANES.with(|panes| panes.take().unwrap());
    assert!(labels.lacks("后插一行"));
    assert!(labels.lacks("texzi.table-tools.active-cell"));

    set_cell(&mut core, &left, 1, 1, 1);
    settle(&mut core, &mut labels);
    labels.one("表格操作 [R2 · C2]");
    let ring = core
        .measure(labels.one("texzi.table-tools.active-cell"))
        .unwrap();

    let keyboard_target = left.clone();
    run(&mut core, move || {
        let session = keyboard_target.gate.session();
        let state = session.state();
        let event = RichKeyEvent::new("Enter");
        assert!(state.plugins().iter().any(|plugin| {
            plugin.handle_key_down(&state, &event, &mut |tr| session.dispatch(tr).unwrap())
        }));
    });
    settle(&mut core, &mut labels);
    labels.one("表格操作 [R3 · C2]");
    let moved = core
        .measure(labels.one("texzi.table-tools.active-cell"))
        .unwrap();
    assert!(moved.page.y > ring.page.y);
    assert_eq!(moved.page.x, ring.page.x);

    set_cell(&mut core, &left, 3, 0, 0);
    settle(&mut core, &mut labels);
    labels.one("表格操作 [R1 · C1]");
    assert_ne!(
        core.measure(labels.one("texzi.table-tools.active-cell"))
            .unwrap()
            .page,
        moved.page,
    );

    let group = shell.clone();
    run(&mut core, move || group.focus_group(2));
    settle(&mut core, &mut labels);
    assert!(labels.lacks("后插一行"));
    assert!(labels.lacks("texzi.table-tools.active-cell"));

    run(&mut core, move || shell.focus_group(1));
    settle(&mut core, &mut labels);
    labels.one("表格操作 [R1 · C1]");
    let append = labels.one("后插一行");
    assert!(core.component_event(append, EventKind::Press, &EventPayload::None));
    settle(&mut core, &mut labels);
    // The new source line uses the document's dominant CRLF. The
    // existing table and neighboring LF lines must remain byte-identical.
    let expected = LEFT.replacen("| X1 | Y1 |", "|  |  |\r\n| X1 | Y1 |", 1);
    assert_eq!(bytes(&left), expected.as_bytes());
    assert_eq!(bytes(&right), RIGHT.as_bytes());

    let undo_target = left.clone();
    run(&mut core, move || {
        undo_target.gate.shell_history(true).unwrap()
    });
    assert_eq!(bytes(&left), LEFT.as_bytes());
    assert_eq!(bytes(&right), RIGHT.as_bytes());
}

#[test]
fn mounted_toolbar_applies_two_formats_to_the_same_right_group_selection_and_opens_both_link_forms()
{
    let size = Size::new(px(1280.0), px(720.0));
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
    core.mount_root(&Root::new::<ToolWorkbench>(|| ()));
    let mut labels = Labels::default();
    settle(&mut core, &mut labels);
    let (shell, left, right) = PANES.with(|panes| panes.take().unwrap());

    let right_button = |core: &Core<ApproxTextEngine>, labels: &Labels, label: &str| {
        let buttons: Vec<_> = labels
            .0
            .iter()
            .filter(|(_, value)| *value == label)
            .collect();
        assert_eq!(buttons.len(), 2, "{label}: {:?}", labels.0);
        *buttons
            .into_iter()
            .max_by(|(a, _), (b, _)| {
                core.measure(**a)
                    .unwrap()
                    .page
                    .x
                    .0
                    .total_cmp(&core.measure(**b).unwrap().page.x.0)
            })
            .unwrap()
            .0
    };
    let select = |core: &mut Core<ApproxTextEngine>, head| {
        let doc = right.clone();
        run(core, move || {
            let session = doc.gate.session();
            let state = session.state();
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), 5, Some(head)));
            session.dispatch(tr).unwrap();
        });
    };

    select(&mut core, 1);
    settle(&mut core, &mut labels);
    for label in ["粗体", "斜体"] {
        let button = right_button(&core, &labels, label);
        assert!(core.component_event(button, EventKind::PressDown, &EventPayload::None));
        assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
        settle(&mut core, &mut labels);
        let state = right.gate.session().state();
        assert_eq!(
            (state.selection().anchor(), state.selection().head()),
            (5, 1)
        );
        assert_eq!(bytes(&left), LEFT.as_bytes());
    }

    let state = right.gate.session().state();
    let marks = state.doc().child(0).child(0).marks();
    assert!(marks.iter().any(|mark| mark.ty().name() == "bold"));
    assert!(marks.iter().any(|mark| mark.ty().name() == "italic"));
    for (expected, active_marks) in [
        (RIGHT.replacen("Only", "**Only**", 1), 1),
        (RIGHT.to_owned(), 0),
    ] {
        let editing = right.clone();
        run(&mut core, move || editing.gate.shell_history(true).unwrap());
        let state = right.gate.session().state();
        assert_eq!(state.doc().child(0).child(0).marks().len(), active_marks);
        assert_eq!(bytes(&right), expected.as_bytes());
    }

    for head in [1, 5] {
        select(&mut core, head);
        settle(&mut core, &mut labels);
        let link = right_button(&core, &labels, "插入或编辑链接");
        assert!(core.component_event(link, EventKind::Press, &EventPayload::None));
        let current = shell.clone();
        let editing = right.clone();
        run(&mut core, move || {
            assert!(current.second_active.get());
            assert!(editing.controls.resources.open.get());
            editing.controls.resources.cancel();
        });
        assert_eq!(bytes(&right), RIGHT.as_bytes());
    }
}
