//! Real outline presses; only Windows scroll receipts are supplied by the harness.
use super::*;

const PRIMARY: &str = "rich-editor-document-scroll";
const SECONDARY: &str = "rich-editor-document-scroll.secondary";
const RIGHT_RULER: &str = "texzi.editor.outline.ruler.secondary";
const OUTLINE: &str = "texzi.editor.outline.scroll";

thread_local! {
    static SPLIT_TEXT: Cell<Option<String>> = const { Cell::new(None) };
    static DISTANT: Cell<bool> = const { Cell::new(false) };
    static WORKBENCH: Cell<Option<(Rc<Shell>, Rc<Document>)>> = const { Cell::new(None) };
}

#[component]
fn NavigationMotionFixture() -> impl IntoElement {
    let shell = Shell::new();
    assert!(
        shell
            .settings
            .apply(settings::MINIMAP, None, Some("right".into()))
    );
    let distant = DISTANT.get();
    let chapters = if distant { 42 } else { 20 };
    let paragraphs = if distant { 10 } else { 2 };
    let mut source = String::new();
    for chapter in 1..=chapters {
        source.push_str(&format!("# Chapter {chapter:02}\n\n"));
        for paragraph in 1..=paragraphs {
            source.push_str(&format!(
                "Body for chapter {chapter:02}, paragraph {paragraph}.\n\n"
            ));
        }
    }
    let source = SPLIT_TEXT.take().unwrap_or(source);
    let left = shell.add_with_mode(
        NativeView::fixture(&source),
        Some("outline-motion.md".into()),
        Some(true),
    );
    if distant {
        let right = shell.mount_split(&left, false).unwrap();
        right.gate.to_rich();
        assert!(right.displayed_rich());
    }
    WORKBENCH.set(Some((shell.clone(), left)));
    // Match the workbench: changing the split axis remounts the groups.
    view()
        .size_full()
        .child(dynamic(move || super::super::super::groups(shell.clone())))
}

fn mount(
    reduced: bool,
    distant: bool,
) -> (Core<ApproxTextEngine>, Mounted, Rc<Shell>, Rc<Document>) {
    DISTANT.set(distant);
    let size = size(px(1100.0), px(420.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_task_runtime(tokio::runtime::Handle::current());
    core.set_environment(Environment {
        os: nsh_core::platform::Os::Windows,
        window: size,
        reduce_motion: reduced,
        ..Default::default()
    });
    core.mount_root(&Root::of::<NavigationMotionFixture>());
    let mut mounted = Mounted::default();
    mounted.settle(&mut core);
    let (shell, left) = WORKBENCH.take().unwrap();
    DISTANT.set(false);
    if distant {
        let right_ruler = mounted.anchor(RIGHT_RULER);
        mounted.press_node(&mut core, right_ruler);
    }
    mounted.wait_for_label(&mut core, "H1 Chapter 01");
    (core, mounted, shell, left)
}

fn visible_row(core: &mut Core<ApproxTextEngine>, mounted: &mut Mounted, chapter: u32) -> NodeId {
    let label = format!("H1 Chapter {chapter:02}");
    let list = mounted.anchor(OUTLINE);
    let window = core.measure(list).unwrap();
    let height = window.frame.size.height.0;
    let limit = (mounted.scrolls[&list].height.0 - height).max(0.0);
    let step = (height - 28.0).max(28.0);
    let count = (limit / step).ceil() as usize;
    for index in 0..=count {
        let y = (index as f32 * step).min(limit);
        core.set_scroll_offset(list, point(px(0.0), px(y)), 0);
        mounted.settle(core);
        if let Some(row) = mounted.labels.iter().find_map(|(&id, name)| {
            (name == &label).then_some(id).filter(|&id| {
                core.measure(id).is_some_and(|m| {
                    m.page.y >= window.page.y
                        && m.page.y + m.frame.size.height
                            <= window.page.y + window.frame.size.height
                })
            })
        }) {
            return row;
        }
    }
    panic!("no visible outline row {label}");
}

#[derive(Debug, PartialEq)]
struct Editor {
    revision: u64,
    text: String,
    ranges: Vec<(usize, usize)>,
    primary: usize,
    scroll: f32,
}

fn editor(core: &mut Core<ApproxTextEngine>, doc: &Rc<Document>) -> Editor {
    let doc = doc.clone();
    inspect(core, move || {
        let snapshot = doc.gate.selection_view().snapshot().unwrap();
        let scroll = doc
            .rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .scroll_top();
        Editor {
            revision: snapshot.revision,
            text: snapshot.rope.to_string(),
            ranges: snapshot.selections.ranges,
            primary: snapshot.selections.primary,
            scroll,
        }
    })
}

fn assert_heading(state: &Editor, previous: &Editor, chapter: u32) {
    let source_byte = previous
        .text
        .find(&format!("# Chapter {chapter:02}\n"))
        .unwrap()
        + 2;
    assert_eq!(
        (state.revision, state.text.as_str()),
        (previous.revision, previous.text.as_str())
    );
    assert_eq!(state.ranges, [(source_byte, source_byte)]);
    assert_eq!(state.primary, 0);
}

const SETTLED: &str = "texziOutlineScrollSettled";
const CANCELLED: &str = "texziOutlineScrollCancelled";

fn assert_far_heading(mounted: &Mounted, prose: NodeId, from: usize) {
    assert_eq!(mounted.anchor(PRIMARY), prose);
    let [leaf] = &mounted.measures[from..] else {
        panic!(
            "expected one heading materialization: {:?}",
            mounted.measures
        );
    };
    let events: Vec<_> = mounted
        .text_events
        .iter()
        .filter_map(|(id, stage)| (id == leaf).then_some(*stage))
        .collect();
    let title = mounted.text_mounts.get(leaf).map(String::as_str);
    eprintln!(
        "Chapter 17 leaf={leaf:?} title={title:?} events={events:?} scroll={:?}",
        mounted.outline_requests
    );
    assert_eq!(title, Some("Chapter 17"));
    // A default Scroll is a separate Windows Pane, which stops the
    // surrounding control from collecting this heading into its name.
    let scope = mounted.parents[leaf];
    assert_ne!(scope, prose);
    let access = &mounted.scroll_access[&scope];
    assert_eq!(access.accessible, Some(false), "measurement pane {scope:?}");
    assert!(!access.hidden, "keep the heading text accessible");
    for event in ["create", "measure", "text", "layout"] {
        assert!(events.contains(&event), "missing {event}");
    }
}

fn movement(
    mounted: &mut Mounted,
    node: NodeId,
    operation: &str,
    leg: u32,
    animated: bool,
) -> (u64, f32) {
    assert!(
        mounted.scroll_requests.iter().all(|&(id, _, _)| id != node),
        "unexpected ordinary scroll: {:?}",
        mounted.scroll_requests
    );
    let commands = std::mem::take(&mut mounted.outline_requests);
    eprintln!("outline commands {commands:?}");
    let [(target, args)] = commands.as_slice() else {
        panic!("expected one {operation} command")
    };
    assert_eq!(*target, node);
    assert_eq!(args.as_array().unwrap().len(), 5);
    assert_eq!(args[0], operation);
    let id = args[1].as_u64().unwrap();
    assert!((1..(1 << 53)).contains(&id));
    assert_eq!(args[2], leg);
    let y = args[3].as_f64().unwrap() as f32;
    assert!(y.is_finite());
    assert_eq!(args[4], animated);
    (id, y)
}

fn release(mounted: &mut Mounted, node: NodeId, id: u64) {
    assert_eq!(
        mounted.outline_requests.remove(0),
        (node, serde_json::json!(["cancel", id]))
    );
}

fn feedback(
    core: &mut Core<ApproxTextEngine>,
    node: NodeId,
    name: &str,
    id: u64,
    leg: u32,
    y: f32,
) {
    assert!(core.component_event(
        node,
        EventKind::NativeEvent,
        &EventPayload::Native {
            name: name.into(),
            data: serde_json::json!([id, leg, y])
        }
    ));
}

#[test]
fn outline_navigation_retargets_with_motion_and_reduced_motion_is_immediate() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();

    for reduced in [false, true] {
        let (mut core, mut mounted, shell, doc) = mount(reduced, false);
        let before = editor(&mut core, &doc);
        let prose = mounted.anchor(PRIMARY);
        let first = visible_row(&mut core, &mut mounted, 17);
        mounted.scroll_requests.clear();
        mounted.text_mounts.clear();
        mounted.press_node(&mut core, first);
        assert_far_heading(&mounted, prose, 0);
        let first_state = editor(&mut core, &doc);
        assert_heading(&first_state, &before, 17);
        let (old, first_y) = movement(&mut mounted, prose, "start", 0, !reduced);
        assert!(first_y > before.scroll + 100.0);
        assert_eq!(first_state.scroll, before.scroll);

        // Reselect before the platform completes the first animation.
        let second = visible_row(&mut core, &mut mounted, 9);
        mounted.press_node(&mut core, second);
        let second_state = editor(&mut core, &doc);
        assert_heading(&second_state, &before, 9);
        assert_eq!(second_state.scroll, before.scroll);
        release(&mut mounted, prose, old);
        let (id, y) = movement(&mut mounted, prose, "start", 0, !reduced);
        assert!(id > old && y > before.scroll + 50.0 && first_y - y > 100.0);
        feedback(&mut core, prose, SETTLED, old, 0, first_y);
        feedback(&mut core, prose, CANCELLED, old, 0, first_y);
        mounted.settle(&mut core);
        assert_eq!(editor(&mut core, &doc), second_state);
        assert!(mounted.outline_requests.is_empty());

        let actual = if reduced { y } else { y - 40.0 };
        mounted.scroll_prose(&mut core, prose, px(actual));
        feedback(&mut core, prose, SETTLED, id, 0, actual);
        mounted.settle(&mut core);
        assert_eq!(editor(&mut core, &doc).scroll, actual);
        if !reduced {
            let (same, corrected) = movement(&mut mounted, prose, "retarget", 1, true);
            assert_eq!(same, id);
            assert!((corrected - y).abs() <= 1.0);
            feedback(&mut core, prose, CANCELLED, id, 2, actual);
            feedback(&mut core, prose, SETTLED, id, 0, first_y);
            mounted.settle(&mut core);
            assert_eq!(editor(&mut core, &doc).scroll, actual);
            feedback(&mut core, prose, SETTLED, id, 1, corrected);
            mounted.settle(&mut core);
            assert_eq!(editor(&mut core, &doc).scroll, corrected);
        }
        let top = inspect(&mut core, {
            let doc = doc.clone();
            move || {
                doc.rich_reference
                    .api::<RichEditorApi>()
                    .unwrap()
                    .viewport_caret_top()
            }
        });
        assert!((top.unwrap() - 18.0).abs() <= 1.0, "heading inset {top:?}");
        release(&mut mounted, prose, id);
        assert!(mounted.outline_requests.is_empty());
        if !reduced {
            let row = visible_row(&mut core, &mut mounted, 13);
            mounted.press_node(&mut core, row);
            let (next, destination) = movement(&mut mounted, prose, "start", 0, true);
            assert!(next > id);
            let stopped = destination - 40.0;
            mounted.scroll_prose(&mut core, prose, px(stopped));
            feedback(&mut core, prose, SETTLED, next, 0, stopped);
            mounted.settle(&mut core);
            assert_eq!(movement(&mut mounted, prose, "retarget", 1, true).0, next);
            // Cancellation was queued before Windows accepted the correction.
            feedback(&mut core, prose, CANCELLED, next, 0, stopped);
            feedback(&mut core, prose, SETTLED, next, 1, destination);
            mounted.settle(&mut core);
            assert_eq!(editor(&mut core, &doc).scroll, stopped);
            assert!(mounted.outline_requests.is_empty());
        }
        assert!(inspect(&mut core, move || {
            shell
                .current()
                .is_some_and(|current| Rc::ptr_eq(&current, &doc))
        }));
    }
}

#[test]
fn distant_outline_navigation_does_not_teleport_the_virtualized_target_or_move_the_peer() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let (mut core, mut mounted, shell, left) = mount(false, true);
    let right = inspect(&mut core, {
        let shell = shell.clone();
        move || shell.visible_split().unwrap()
    });
    assert_eq!(left.id, right.id);
    let left_before = editor(&mut core, &left);
    let right_before = editor(&mut core, &right);
    assert!(right_before.text.matches("\n\n").count() > 300);
    let target = visible_row(&mut core, &mut mounted, 41);
    let left_view = mounted.anchor(PRIMARY);
    let right_view = mounted.anchor(SECONDARY);
    mounted.scroll_requests.clear();
    mounted.press_node(&mut core, target);

    let left_after = editor(&mut core, &left);
    let right_after = editor(&mut core, &right);
    assert_eq!(left_after, left_before);
    assert_heading(&right_after, &right_before, 41);
    assert!(inspect(&mut core, {
        let shell = shell.clone();
        let right = right.clone();
        move || {
            shell.second_active.get()
                && shell
                    .current()
                    .is_some_and(|current| Rc::ptr_eq(&current, &right))
        }
    }));
    assert_eq!(right_after.scroll, right_before.scroll);
    assert!(
        mounted
            .scroll_requests
            .iter()
            .all(|&(id, _, _)| id != left_view)
    );
    let (id, y) = movement(&mut mounted, right_view, "start", 0, true);
    assert!(y > right_before.scroll + 1000.0);

    // A wheel gesture can revoke the correction lease after leg 0 settled.
    feedback(&mut core, right_view, SETTLED, id, 0, y - 50.0);
    feedback(&mut core, right_view, CANCELLED, id, 0, y - 50.0);
    mounted.scroll_prose(&mut core, right_view, px(200.0));
    feedback(&mut core, right_view, SETTLED, id, 0, y);
    mounted.settle(&mut core);
    assert_eq!(editor(&mut core, &right).scroll, 200.0);
    assert!(mounted.outline_requests.is_empty());
    assert_eq!(editor(&mut core, &left), left_before);

    // A new request in the same pane must also stop on a group change.
    let ruler = mounted.anchor(RIGHT_RULER);
    mounted.press_node(&mut core, ruler);
    mounted.wait_for_label(&mut core, "H1 Chapter 01");
    let next = visible_row(&mut core, &mut mounted, 38);
    mounted.press_node(&mut core, next);
    let (next_id, next_y) = movement(&mut mounted, right_view, "start", 0, true);
    assert!(next_id > id);
    let pending = editor(&mut core, &right);
    assert_heading(&pending, &right_before, 38);
    inspect(&mut core, move || shell.focus_group(1));
    mounted.settle(&mut core);
    release(&mut mounted, right_view, next_id);
    feedback(&mut core, right_view, SETTLED, next_id, 0, next_y);
    mounted.settle(&mut core);
    assert_eq!(editor(&mut core, &right), pending);
    assert_eq!(editor(&mut core, &left), left_before);
    assert!(mounted.outline_requests.is_empty());
}

#[test]
fn typewriter_leaves_the_outline_landing_to_the_heading_then_centers_the_next_caret() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let (mut core, mut mounted, shell, doc) = mount(false, false);
    let prose = mounted.anchor(PRIMARY);
    let inputs: Vec<_> = mounted
        .inputs
        .iter()
        .copied()
        .filter(|&id| core.measure(id).is_some())
        .collect();
    let &[input] = inputs.as_slice() else {
        panic!("one rich editor sink: {inputs:?}")
    };
    core.set_states(input, nsh_core::tailwind::state::FOCUSED);
    assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
    mounted.settle(&mut core);
    inspect(&mut core, {
        let doc = doc.clone();
        move || {
            assert_eq!(doc.editing_focus.get(), Some(true));
            shell.toggle_writing_mode(writing_modes::Mode::Typewriter);
            assert!(shell.writing_mode_active(writing_modes::Mode::Typewriter));
        }
    });
    mounted.settle(&mut core);
    let before = editor(&mut core, &doc);
    let row = visible_row(&mut core, &mut mounted, 9);
    mounted.scroll_requests.clear();
    mounted.press_node(&mut core, row);
    let after = editor(&mut core, &doc);
    assert_heading(&after, &before, 9);
    let (id, y) = movement(&mut mounted, prose, "start", 0, true);
    assert_eq!(after.scroll, before.scroll);
    mounted.scroll_prose(&mut core, prose, px(y));
    feedback(&mut core, prose, SETTLED, id, 0, y);
    mounted.settle(&mut core);
    release(&mut mounted, prose, id);
    let caret_top = |core: &mut Core<ApproxTextEngine>| {
        let doc = doc.clone();
        inspect(core, move || {
            doc.rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .viewport_caret_top()
                .unwrap()
        })
    };
    assert!((caret_top(&mut core) - 18.0).abs() <= 1.0);
    // Moving one character in the same visible heading needs no ordinary
    // reveal. Only the next typewriter request should move the viewport.
    inspect(&mut core, {
        let doc = doc.clone();
        move || {
            assert_eq!(doc.editing_focus.get(), Some(true));
            let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
            let next = api.selection_state().selection().head() as u32 + 1;
            api.set_selection(next, next);
        }
    });
    mounted.settle(&mut core);
    let moved = editor(&mut core, &doc);
    assert_eq!(
        moved.ranges,
        [(after.ranges[0].0 + 1, after.ranges[0].0 + 1)]
    );
    assert!(mounted.outline_requests.is_empty());
    assert!(
        mounted
            .scroll_requests
            .iter()
            .any(|&(target, top, animated)| target == prose && !animated && top.0 < y - 50.0)
    );
    assert!(caret_top(&mut core) > 80.0);
}

#[test]
fn missing_outline_receipt_releases_only_the_silent_leg_without_revealing() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    // Let the real 90 ms outline debounce and background extraction finish.
    // Only the navigation lease, not initial loading, uses a manual clock.
    let (mut core, mut mounted, _shell, doc) = mount(false, false);
    let clock = nsh_core::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let prose = mounted.anchor(PRIMARY);
    let first = visible_row(&mut core, &mut mounted, 9);
    mounted.scroll_requests.clear();
    mounted.press_node(&mut core, first);
    let (old, _) = movement(&mut mounted, prose, "start", 0, true);
    clock.advance_to(clock.now() + Duration::from_secs(2));
    let next = visible_row(&mut core, &mut mounted, 17);
    let start = mounted.measures.len();
    let before = editor(&mut core, &doc);
    mounted.press_node(&mut core, next);
    let selected = editor(&mut core, &doc);
    assert_heading(&selected, &before, 17);
    assert_eq!(selected.scroll, before.scroll);
    assert_far_heading(&mounted, prose, start);
    release(&mut mounted, prose, old);
    let (id, y) = movement(&mut mounted, prose, "start", 0, true);
    let pending = editor(&mut core, &doc);
    clock.advance_to(clock.now() + Duration::from_secs(2));
    mounted.settle(&mut core);
    assert!(mounted.outline_requests.is_empty());
    clock.advance_to(clock.now() + Duration::from_secs(2));
    mounted.settle(&mut core);
    release(&mut mounted, prose, id);
    feedback(&mut core, prose, SETTLED, id, 0, y);
    mounted.settle(&mut core);
    assert_eq!(editor(&mut core, &doc), pending);
    assert!(mounted.outline_requests.is_empty());
    assert!(
        mounted
            .scroll_requests
            .iter()
            .all(|&(node, _, _)| node != prose)
    );
}

#[test]
fn split_right_from_visible_outline_heading_keeps_both_views_at_the_heading() {
    split_at_heading(false, SplitOrigin::Heading);
}

#[test]
fn split_down_from_visible_outline_heading_keeps_both_views_at_the_heading() {
    split_at_heading(true, SplitOrigin::Heading);
}

#[test]
fn split_right_prefers_the_reading_position_to_an_offscreen_selection() {
    split_at_heading(false, SplitOrigin::Scrolled);
}

#[test]
fn split_from_source_preserves_the_existing_view_and_seeds_the_other() {
    split_at_heading(false, SplitOrigin::Source);
    split_at_heading(true, SplitOrigin::Source);
}

#[test]
fn split_right_keeps_a_visible_source_heading_after_rewrap() {
    split_at_heading(false, SplitOrigin::Wrapped);
}

#[test]
fn split_rewrap_yields_to_scrolling_the_retained_pane_before_the_frame() {
    split_at_heading(false, SplitOrigin::ManualScroll);
}

#[test]
fn split_rewrap_does_not_revive_after_an_observed_scroll_round_trip() {
    split_at_heading(false, SplitOrigin::RoundTrip);
}

#[test]
fn closing_the_split_before_rewrap_retires_the_caret_request() {
    split_at_heading(false, SplitOrigin::Closed);
}

#[test]
fn split_yields_to_a_new_selection_before_the_second_view_lays_out() {
    split_at_heading(false, SplitOrigin::InterveningSelection);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SplitOrigin {
    Heading,
    Scrolled,
    Source,
    Wrapped,
    ManualScroll,
    RoundTrip,
    Closed,
    InterveningSelection,
}

fn split_at_heading(down: bool, origin: SplitOrigin) {
    let scrolled = origin == SplitOrigin::Scrolled;
    let wrapped = matches!(
        origin,
        SplitOrigin::Wrapped
            | SplitOrigin::ManualScroll
            | SplitOrigin::RoundTrip
            | SplitOrigin::Closed
    );
    let from_source = origin == SplitOrigin::Source || wrapped;
    let interrupted = origin == SplitOrigin::InterveningSelection;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let mut source = String::from("# Chapter 01\n\n");
    for n in 1..=150 {
        if n == 75 {
            source.push_str("## Target\n\n");
        } else if wrapped && (65..75).contains(&n) {
            source.push_str(&format!("Paragraph {n:03} {}\n\n", "long words ".repeat(7)));
        } else {
            source.push_str(&format!("Paragraph {n:03}\n\n"));
        }
    }
    let byte = source.find("Target").unwrap();
    SPLIT_TEXT.set(Some(source.clone()));
    let (mut core, mut mounted, shell, left) = mount(true, false);
    let prose = mounted.anchor(PRIMARY);
    mounted.wait_for_label(&mut core, "H2 Target");
    let row = *mounted
        .labels
        .iter()
        .find(|(_, v)| v.as_str() == "H2 Target")
        .unwrap()
        .0;
    mounted.press_node(&mut core, row);
    let (id, y) = movement(&mut mounted, prose, "start", 0, false);
    mounted.scroll_prose(&mut core, prose, px(y));
    feedback(&mut core, prose, SETTLED, id, 0, y);
    mounted.settle(&mut core);
    let before = editor(&mut core, &left);
    assert_eq!(before.ranges, [(byte, byte)]);
    assert!(inspect(&mut core, {
        let doc = left.clone();
        move || doc.viewport_caret_top().is_some()
    }));
    if from_source {
        let d = left.clone();
        inspect(&mut core, move || {
            if wrapped {
                d.wrap.set(Some(true));
            }
            d.gate.to_source()
        });
        mounted.settle(&mut core);
        let d = left.clone();
        inspect(&mut core, move || {
            d.reference
                .api::<EditorApi>()
                .unwrap()
                .reveal_primary_caret(Some(if down || wrapped { 270. } else { 18. }))
        });
        mounted.settle(&mut core);
    }
    if scrolled {
        mounted.scroll_prose(&mut core, prose, px(y - 750.));
    }
    let old_top = inspect(&mut core, {
        let doc = left.clone();
        move || doc.viewport_caret_top()
    });
    assert_eq!(old_top.is_none(), scrolled);
    let expected = if scrolled {
        106 // Paragraph 053 in this fixture, one-based line 107.
    } else {
        150
    };
    let groups = shell.clone();
    let right = inspect(&mut core, move || {
        shell.split_editor(down);
        let right = shell.visible_split().unwrap();
        assert!(shell.second_active.get());
        assert!(Rc::ptr_eq(&shell.current().unwrap(), &right));
        if interrupted {
            assert!(right.reading.waiting(&right).is_some());
            right.source.go_to_line_column(1, 1).unwrap();
        }
        right
    });
    if matches!(
        origin,
        SplitOrigin::ManualScroll | SplitOrigin::RoundTrip | SplitOrigin::Closed
    ) {
        core.run_component_tasks();
        let d = left.clone();
        let previous = inspect(&mut core, move || {
            assert!(d.reading.waiting(&d).is_some());
            let api = d.reference.api::<EditorApi>().unwrap();
            let previous = api.scroll_offset();
            if origin == SplitOrigin::Closed {
                groups.leave_second_group();
            } else {
                api.set_scroll_offset(point(px(0.), px(0.)));
            }
            previous
        });
        if origin == SplitOrigin::RoundTrip {
            // Two separate reactive turns before the layout frame.
            let d = left.clone();
            inspect(&mut core, move || {
                let api = d.reference.api::<EditorApi>().unwrap();
                assert!(previous.y.0 > 0.);
                assert_eq!(api.observe_reading_top(), Some(0.));
                assert!(d.reading.waiting(&d).is_none());
                api.set_scroll_offset(previous);
            });
            let d = left.clone();
            inspect(&mut core, move || {
                let api = d.reference.api::<EditorApi>().unwrap();
                assert_eq!(api.observe_reading_top(), Some(previous.y.0));
                assert!(
                    d.reading.waiting(&d).is_none(),
                    "scrolling back must not revive the request"
                );
            });
        }
    }
    mounted.settle(&mut core);
    if origin == SplitOrigin::Closed {
        inspect(&mut core, move || {
            assert!(left.reading.waiting(&left).is_none());
            assert_eq!(left.viewport_caret_top(), old_top);
        });
        return;
    }
    let (first, second) = inspect(&mut core, {
        let left = left.clone();
        let right = right.clone();
        move || (left.body.node().unwrap(), right.body.node().unwrap())
    });
    let a = core.measure(first).unwrap();
    let b = core.measure(second).unwrap();
    if down {
        assert!(b.page.y >= a.page.y + a.frame.size.height);
    } else {
        assert!(b.page.x >= a.page.x + a.frame.size.width);
    }
    let sample = |core: &mut Core<ApproxTextEngine>, doc: &Rc<Document>| {
        let changed = interrupted && Rc::ptr_eq(doc, &right);
        let d = doc.clone();
        let snap = inspect(core, move || {
            assert!(!d.displayed_rich());
            assert!(d.reading.waiting(&d).is_none());
            assert_eq!(
                d.source
                    .inspect(|store, id| store.history_depth(store.view(id).unwrap().doc).unwrap()),
                (0, 0)
            );
            assert!(!d.source.is_dirty().unwrap());
            let snap = d.source.snapshot().unwrap();
            let api = d.reference.api::<EditorApi>().unwrap();
            (
                snap.revision,
                snap.rope.to_string(),
                snap.selections.ranges,
                api.visible_range().start.line,
                api.viewport_caret_top(),
                api.scroll_offset().y.0,
            )
        });
        assert_eq!(snap.0, before.revision);
        assert_eq!(snap.1, source);
        if changed {
            assert_eq!(snap.2, [(0, 0)]);
        } else {
            assert_eq!(snap.2, before.ranges);
        }
        (snap.3, snap.4, snap.5)
    };
    let l = sample(&mut core, &left);
    let r = sample(&mut core, &right);
    eprintln!(
        "split down={down} origin={origin:?} before={old_top:?} expected={expected} left={l:?} right={r:?}"
    );
    if origin == SplitOrigin::RoundTrip {
        assert_eq!(l.0, 138);
        assert!(l.1.is_none());
        assert_eq!(r.1, old_top);
        return;
    }
    if origin == SplitOrigin::ManualScroll {
        assert_eq!(l, (0, None, 0.));
        assert_eq!(r.1, old_top);
        return;
    }
    if interrupted {
        assert_eq!(r.0, 0);
        assert!(l.1.is_some());
        return;
    }
    for (line, caret, offset) in [l, r] {
        assert!(offset > 0.);
        if scrolled {
            assert_eq!(line, expected);
            assert!(caret.is_none());
        } else if wrapped {
            assert!(old_top.unwrap() >= 250.);
            assert_eq!(caret, old_top, "the heading moved after wrapping");
            assert_eq!(line, 142, "the narrower viewport must wrap preceding rows");
        } else if from_source && down {
            assert!(caret.unwrap() < old_top.unwrap());
        } else {
            assert!((caret.unwrap() - old_top.unwrap()).abs() <= 1.);
        }
    }
    let d = right.clone();
    inspect(&mut core, move || {
        d.reference
            .api::<EditorApi>()
            .unwrap()
            .set_scroll_offset(point(px(0.), px(0.)))
    });
    mounted.settle(&mut core);
    assert_eq!(sample(&mut core, &left), l);
    assert_eq!(sample(&mut core, &right).0, 0);
}

/// Gives each pane the view it was asked for. A core without a window keeps
/// such a request queued, because it waits for a native presentation.
fn settle_views(core: &mut Core<ApproxTextEngine>, mounted: &mut Mounted, shell: &Rc<Shell>) {
    mounted.settle(core);
    let shell = shell.clone();
    inspect(core, move || {
        let panes = [shell.primary(), shell.visible_split()];
        for doc in panes.into_iter().flatten() {
            let Some(rich) = doc.pending_mode.get() else {
                continue;
            };
            if rich {
                doc.gate.to_rich();
            } else {
                doc.gate.to_source();
            }
            assert_eq!(doc.displayed_rich(), rich, "{}", doc.gate.status.get());
            doc.pending_mode.set(None);
        }
    });
    mounted.settle(core);
}

#[test]
fn side_by_side_adds_the_other_view_and_closes_into_the_active_one() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let mut text = String::from("# Chapter 01\n\n");
    for n in 1..=150 {
        text.push_str(&match n {
            75 => "## Target\n\n".to_owned(),
            _ => format!("Paragraph {n:03}\n\n"),
        });
    }
    let target = text.find("Target").unwrap();
    for (rich, in_second) in [(true, false), (true, true), (false, false), (false, true)] {
        let case = format!("rich={rich} second={in_second}");
        SPLIT_TEXT.set(Some(text.clone()));
        let (mut core, mut mounted, shell, left) = mount(true, false);
        let d = left.clone();
        inspect(&mut core, move || {
            if !rich {
                d.gate.to_source();
            }
            assert_eq!(d.displayed_rich(), rich);
        });
        mounted.settle(&mut core);
        let run = |core: &mut Core<ApproxTextEngine>| {
            let shell = shell.clone();
            inspect(core, move || {
                assert_eq!(shell.blocked(side_by_side::COMMAND), None);
                shell.run(side_by_side::COMMAND);
            });
        };
        run(&mut core);
        settle_views(&mut core, &mut mounted, &shell);

        // The pane at hand keeps its view and the caret, the new one has the
        // other view. Nothing is written.
        let s = shell.clone();
        let right = inspect(&mut core, move || {
            let right = s.visible_split().unwrap();
            assert!(s.side_by_side() && !s.second_active.get() && !s.split_down.get());
            assert_eq!(s.primary().unwrap().displayed_rich(), rich);
            assert_eq!(right.displayed_rich(), !rich);
            assert!(!right.source.is_dirty().unwrap());
            assert_eq!(right.source.snapshot().unwrap().revision, 0);
            right
        });

        // An edit in one view is one undo step for both.
        let (from, other) = if in_second {
            (right.clone(), left.clone())
        } else {
            (left.clone(), right.clone())
        };
        let s = shell.clone();
        let edited = text.replacen("Target", "TargetX", 1);
        let expected = edited.clone();
        inspect(&mut core, move || {
            s.focus_group(if in_second { 2 } else { 1 });
            let view = from.gate.selection_view();
            let snap = view.snapshot().unwrap();
            let at = target + "Target".len();
            let caret = ExternalSelections {
                primary: 0,
                ranges: vec![(at + 1, at + 1)],
            };
            view.edit_scoped(
                snap.revision,
                snap.view_epoch,
                vec![(at..at, "X".into())],
                caret,
                texzi_document::InputKind::Typing,
            )
            .unwrap();
            assert_eq!(other.source.text().unwrap(), expected);
        });
        settle_views(&mut core, &mut mounted, &shell);

        // Closing keeps the view that has the caret, at its place.
        run(&mut core);
        settle_views(&mut core, &mut mounted, &shell);
        let (s, d) = (shell.clone(), left.clone());
        let before = text.clone();
        inspect(&mut core, move || {
            assert!(
                s.visible_split().is_none() && !s.second_active.get(),
                "{case}"
            );
            assert_eq!(d.displayed_rich(), rich != in_second, "{case}");
            let snap = d.gate.selection_view().snapshot().unwrap();
            assert_eq!(snap.rope.to_string(), edited, "{case}");
            let at = target + "TargetX".len();
            assert_eq!(snap.selections.ranges, [(at, at)], "{case}");
            assert_eq!(d.gate.status.get(), "", "{case}");
            let snap = d.source.snapshot().unwrap();
            d.source
                .history(snap.revision, snap.view_epoch, true)
                .unwrap();
            assert_eq!(d.source.text().unwrap(), before, "{case}");
            assert!(!d.source.is_dirty().unwrap(), "{case}");
        });
    }
}

#[test]
fn side_by_side_stacks_below_600_dip_and_leaves_other_splits_alone() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let (mut core, mut mounted, shell, left) = mount(true, false);
    let resize = |core: &mut Core<ApproxTextEngine>, mounted: &mut Mounted, width: f32| {
        let window = size(px(width), px(420.0));
        core.set_viewport(window);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window,
            reduce_motion: true,
            ..Default::default()
        });
        mounted.settle(core);
    };
    let toggle = |core: &mut Core<ApproxTextEngine>| {
        let shell = shell.clone();
        inspect(core, move || shell.run(side_by_side::COMMAND));
    };
    let stacked = |core: &mut Core<ApproxTextEngine>| {
        let (shell, left) = (shell.clone(), left.clone());
        let (first, second, down) = inspect(core, move || {
            let right = shell.visible_split().unwrap();
            assert!(left.displayed_rich() != right.displayed_rich());
            (
                left.body.node().unwrap(),
                right.body.node().unwrap(),
                shell.split_down.get(),
            )
        });
        let (a, b) = (core.measure(first).unwrap(), core.measure(second).unwrap());
        if down {
            assert!(b.page.y >= a.page.y + a.frame.size.height);
        } else {
            assert!(b.page.x >= a.page.x + a.frame.size.width);
        }
        down
    };
    toggle(&mut core);
    settle_views(&mut core, &mut mounted, &shell);
    for (width, down) in [
        (1100.0, false),
        (599.0, true),
        (600.0, false),
        (335.0, true),
    ] {
        resize(&mut core, &mut mounted, width);
        settle_views(&mut core, &mut mounted, &shell);
        assert_eq!(stacked(&mut core), down, "{width} DIP");
    }
    toggle(&mut core);
    settle_views(&mut core, &mut mounted, &shell);
    // Opened in the narrow window it is stacked at once.
    toggle(&mut core);
    settle_views(&mut core, &mut mounted, &shell);
    assert!(stacked(&mut core));
    toggle(&mut core);
    settle_views(&mut core, &mut mounted, &shell);

    // A split to the right stays one, whatever the width.
    let s = shell.clone();
    inspect(&mut core, move || s.run("texzi.group.splitRight"));
    mounted.settle(&mut core);
    let s = shell.clone();
    inspect(&mut core, move || {
        assert!(!s.split_down.get() && !s.side_by_side());
        assert_eq!(s.blocked(side_by_side::COMMAND), None);
    });
    // The command gives such a split the view it lacks, and closes it next.
    toggle(&mut core);
    settle_views(&mut core, &mut mounted, &shell);
    let s = shell.clone();
    assert!(inspect(&mut core, move || s.side_by_side() && !s.split_down.get()));
    toggle(&mut core);
    settle_views(&mut core, &mut mounted, &shell);
    let s = shell.clone();
    inspect(&mut core, move || {
        assert!(s.visible_split().is_none());
        assert_eq!(left.source.snapshot().unwrap().revision, 0);
    });
}
