//! Keep the Markdown Store and its focused input live across virtual page changes.
use super::*;
use std::{cell::RefCell, rc::Rc};

const ROWS: usize = 640;
const SOURCE_CARET: usize = "row-1 a".len();

fn markdown() -> String {
    std::iter::once("row-1 anchor".to_owned())
        .chain((2..ROWS).map(|row| format!("row-{row}")))
        .chain(std::iter::once(format!("row-{ROWS} __keep__")))
        .collect::<Vec<_>>()
        .join("\n\n")
}

thread_local! {
    static OWNER: RefCell<Option<(Rc<NativeView>, Rc<ModeGate>)>> = const { RefCell::new(None) };
}

#[component]
fn MarkdownCompositionFixture() -> impl IntoElement {
    let source = NativeView::fixture(&markdown());
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    let snapshot = source.snapshot().unwrap();
    source
        .select(
            snapshot.revision,
            snapshot.view_epoch,
            nsh_base::editor::ExternalSelections {
                primary: 0,
                ranges: vec![(SOURCE_CARET, SOURCE_CARET)],
            },
        )
        .unwrap();
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let session = gate.session();
    OWNER.with(|slot| slot.replace(Some((source, gate))));
    nsh_base::rich_editor::view::rich_editor()
        .editor(session)
        .classes(crate::app::rich_classes())
        .size_full()
}

fn scroll_to_fraction(core: &mut Core<ApproxTextEngine>, mounted: &mut Mounted, fraction: f32) {
    let outer = mounted.scroll.unwrap();
    let receiver = mounted.receiver.unwrap();
    mounted.event(core, "thumbTarget", json!([1, fraction]));
    mounted.flush(core);
    for fence in core.take_main_thread_tasks() {
        fence.run();
    }
    mounted.flush(core);
    let [(node, 1, ticket, applied_fraction)] = mounted.requests[..] else {
        panic!("expected one mounted page request: {:?}", mounted.requests);
    };
    assert_eq!((node, applied_fraction), (receiver, fraction));
    mounted.requests.clear();
    let max = (mounted.content[&outer].height - mounted.frames[&outer].size.height).0;
    assert!(max > mounted.frames[&outer].size.height.0);
    let y = fraction * max;
    core.set_scroll_offset(outer, Point::new(px(0.0), px(y)), 0);
    mounted.event(core, "thumbApplied", json!([1, ticket, y]));
    mounted.flush(core);
}

fn composing(core: &mut Core<ApproxTextEngine>, input: NodeId, active: bool, text: &str) {
    assert!(core.component_event(
        input,
        EventKind::CompositionChange,
        &EventPayload::Map(vec![
            ("composing", PayloadValue::Bool(active)),
            ("text", PayloadValue::Str(text.into())),
        ]),
    ));
}

fn composition_round_trip(commit: bool) {
    let size = Size::new(px(800.0), px(600.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.mount_root(&Root::new::<MarkdownCompositionFixture>(|| ()));
    let mut mounted = Mounted::default();
    mounted.flush(&mut core);
    let (source, gate) = OWNER.with(|slot| slot.take().unwrap());
    let session = gate.session();
    assert_eq!(session.state().doc().child_count(), ROWS);
    let original = markdown();
    let revision = source.snapshot().unwrap().revision;
    let input = mounted.input.unwrap();
    let receiver = mounted.receiver.unwrap();
    mounted.scroll = Some(mounted.parents[&receiver]);
    assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
    mounted.flush(&mut core);
    let assert_state = |core: &Core<ApproxTextEngine>, mounted: &Mounted, active, committed| {
        assert_eq!(mounted.input, Some(input));
        assert!(
            core.measure(input).is_some(),
            "the original input is mounted"
        );
        assert!(session.is_focused());
        assert_eq!(session.composing(), active);
        let snapshot = source.snapshot().unwrap();
        let mut expected = original.clone();
        if committed {
            expected.insert_str(SOURCE_CARET, "你");
        }
        assert_eq!(snapshot.rope.to_string(), expected);
        assert_eq!(snapshot.revision, revision + u64::from(committed));
        let depth = source
            .inspect(|store, view| store.history_depth(store.view(view).unwrap().doc).unwrap());
        assert_eq!(depth, (usize::from(committed), 0));
        let state = session.state();
        let caret = SOURCE_CARET + 1 + usize::from(committed);
        assert_eq!(
            (state.selection().anchor(), state.selection().head()),
            (caret, caret)
        );
    };
    assert!(mounted.contains(1) && !mounted.contains(ROWS));
    assert_state(&core, &mounted, false, false);
    composing(&mut core, input, true, "ni");
    mounted.flush(&mut core);
    assert_state(&core, &mounted, true, false);

    mounted.event(&mut core, "thumbBegin", json!([1]));
    scroll_to_fraction(&mut core, &mut mounted, 1.0);
    assert!(!mounted.contains(1) && mounted.contains(ROWS));
    assert_state(&core, &mounted, true, false);
    composing(&mut core, input, true, "ni3");
    mounted.flush(&mut core);
    assert!(!mounted.contains(1) && mounted.contains(ROWS));
    assert_state(&core, &mounted, true, false);
    scroll_to_fraction(&mut core, &mut mounted, 0.0);
    assert!(mounted.contains(1) && !mounted.contains(ROWS));
    assert_state(&core, &mounted, true, false);

    if commit {
        // Windows reports committed text before its composition-end notification.
        assert!(core.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                count: 1,
                text: "你".into(),
            },
        ));
        mounted.flush(&mut core);
        assert_state(&core, &mounted, true, false);
    }
    composing(&mut core, input, false, "");
    mounted.flush(&mut core);
    assert_state(&core, &mounted, false, commit);
}

#[test]
fn markdown_virtual_scroll_keeps_the_composing_input_and_commits_once() {
    composition_round_trip(true);
}

#[test]
fn markdown_virtual_scroll_keeps_the_composing_input_and_cancel_preserves_source() {
    composition_round_trip(false);
}
