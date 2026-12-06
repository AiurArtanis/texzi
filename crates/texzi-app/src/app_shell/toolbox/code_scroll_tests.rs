use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use nsh_base::rich_editor::{
    state::TextSelection,
    view::{EditorSession, rich_editor},
};
use nsh_core::{
    Command, Core, EventKind, EventPayload, MountItem, NodeId, Op,
    element::{Environment, JsEvent, Root, RustCall, RustOp, ToJs},
    platform::Os,
    prelude::*,
};
use nsh_platform_windows::DWriteTextEngine;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc, time::Instant};

const PIECE: &str = "let long_identifier = 42;    ";
const REPEATS: usize = 18;
const SHORT: &str = "small\nother";

fn long_raw() -> String {
    format!(
        "~~~rust\r\n{}\r\nnext authored row\r\n~~~\r\n",
        PIECE.repeat(REPEATS)
    )
}

fn short_raw() -> String {
    format!("~~~\n{SHORT}\n~~~\n")
}

fn bytes(source: &NativeView) -> Vec<u8> {
    source.inspect(|store, id| {
        store
            .snapshot(store.view(id).unwrap().doc)
            .unwrap()
            .body
            .to_utf8()
    })
}

thread_local! {
    static EDITORS: RefCell<Vec<(Rc<NativeView>, Rc<ModeGate>)>> = const { RefCell::new(Vec::new()) };
}

#[component]
fn CodeViewportFixture() -> impl IntoElement {
    view()
        .flex_row()
        .size_full()
        .children([long_raw(), short_raw()].into_iter().map(|body| {
            let source = NativeView::fixture(&body);
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            gate.to_rich();
            assert!(gate.rich_mode.get());
            EDITORS.with(|editors| editors.borrow_mut().push((source, gate.clone())));
            rich_editor()
                .editor(gate.session())
                .classes(crate::app::rich_classes())
                .code_block_horizontal_scroll(true)
                .flex_1()
                .min_w(px(0.0))
        }))
}

#[derive(Default)]
struct Mounted {
    scrolls: Vec<NodeId>,
    sizes: BTreeMap<NodeId, Size<Points>>,
    requests: Vec<(NodeId, Points)>,
}

impl Mounted {
    fn settle(&mut self, core: &mut Core<DWriteTextEngine>) {
        for _ in 0..12 {
            core.run_component_tasks();
            core.run_frame(Instant::now());
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props }
                            if props.test_id.as_deref() == Some("rich-editor-code-scroll")
                                && !self.scrolls.contains(&id) =>
                        {
                            self.scrolls.push(id);
                        }
                        MountItem::ScrollContent { id, size } => {
                            self.sizes.insert(id, size);
                        }
                        MountItem::Command {
                            id,
                            command: Command::ScrollTo { x, .. },
                        } => self.requests.push((id, x)),
                        _ => {}
                    }
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout | EventKind::TextLayout),
                        payload,
                    ) => {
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
}

fn inspect<T: 'static>(
    core: &mut Core<DWriteTextEngine>,
    gate: &Rc<ModeGate>,
    read: impl FnOnce(&EditorSession) -> T + 'static,
) -> T {
    let result = std::rc::Rc::new(RefCell::new(None));
    let output = result.clone();
    let gate = gate.clone();
    core.apply(Op::Rust(RustOp {
        call: 1,
        run: RustCall::Op(Box::new(move |_| {
            output.replace(Some(read(&gate.session())));
            Ok(Box::new(()) as Box<dyn ToJs>)
        })),
    }))
    .unwrap();
    result.take().unwrap()
}

#[test]
fn a_long_code_line_scrolls_locally_without_rewrapping_its_authored_rows() {
    let size = Size::new(px(540.0), px(330.0));
    // The approximate engine measures hard lines but exposes one caret row.
    let mut core = Core::new(DWriteTextEngine::default(), size);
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
    core.mount_root(&Root::new::<CodeViewportFixture>(|| ()));
    let mut mounted = Mounted::default();
    mounted.settle(&mut core);
    let editors = EDITORS.with(|editors| editors.take());
    assert_eq!(editors.len(), 2);
    assert_eq!(mounted.scrolls.len(), 2);
    mounted.scrolls.sort_by(|&a, &b| {
        core.measure(a)
            .unwrap()
            .page
            .x
            .0
            .total_cmp(&core.measure(b).unwrap().page.x.0)
    });
    let (left_source, left) = &editors[0];
    let (right_source, right) = &editors[1];
    let scrolling = mounted.scrolls[0];
    let short = mounted.scrolls[1];
    let clip_width = core.measure(scrolling).unwrap().frame.size.width;
    assert!(mounted.sizes[&scrolling].width > clip_width * 2.0);
    assert!(mounted.sizes[&short].width <= core.measure(short).unwrap().frame.size.width + px(1.0));

    let last = 1 + PIECE.len() * REPEATS;
    let (first, end, second, original) = inspect(&mut core, left, move |editor| {
        (
            editor.coords_at_pos(1).unwrap(),
            editor.coords_at_pos(last).unwrap(),
            editor.coords_at_pos(last + 2).unwrap(),
            editor.state().doc().text_content(),
        )
    });
    assert_eq!(
        original,
        format!("{}\nnext authored row", PIECE.repeat(REPEATS))
    );
    assert_eq!(first.origin.y, end.origin.y, "{first:?} -> {end:?}");
    assert!(second.origin.y > end.origin.y, "{end:?} -> {second:?}");
    let right_before = inspect(&mut core, right, |editor| editor.coords_at_pos(1).unwrap());

    mounted.requests.clear();
    inspect(&mut core, left, move |editor| {
        let state = editor.state();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), last, None));
        tr.scroll_into_view();
        editor.dispatch(tr).unwrap();
    });
    mounted.settle(&mut core);
    let offset = mounted
        .requests
        .iter()
        .find_map(|&(id, x)| (id == scrolling && x > px(0.0)).then_some(x))
        .expect("moving to end requests horizontal scrolling in this code block");
    assert!(!mounted.requests.iter().any(|&(id, _)| id == short));
    assert!(core.component_event(
        scrolling,
        EventKind::Scroll,
        &EventPayload::Scroll(point(offset, px(0.0)))
    ));
    mounted.settle(&mut core);

    let (revealed, hit, after) = inspect(&mut core, left, move |editor| {
        let end = editor.coords_at_pos(last).unwrap();
        let hit = editor.pos_at_coords(point(
            end.origin.x - px(0.5),
            end.origin.y + end.size.height * 0.5,
        ));
        (end, hit, editor.state().doc().text_content())
    });
    assert!((end.origin.x.0 - revealed.origin.x.0 - offset.0).abs() <= 1.0);
    assert!(hit.is_some_and(|pos| pos.abs_diff(last) <= 1));
    assert_eq!(after, original);
    let (right_after, right_text) = inspect(&mut core, right, |editor| {
        (
            editor.coords_at_pos(1).unwrap(),
            editor.state().doc().text_content(),
        )
    });
    assert_eq!(right_after, right_before);
    assert_eq!(right_text, SHORT);
    assert_eq!(bytes(left_source), long_raw().as_bytes());
    assert_eq!(bytes(right_source), short_raw().as_bytes());
}
