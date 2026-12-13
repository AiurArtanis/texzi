//! Real outline presses; only Windows scroll receipts are supplied by the harness.
use super::*;

const PRIMARY: &str = "rich-editor-document-scroll";
const SECONDARY: &str = "rich-editor-document-scroll.secondary";
const RIGHT_RULER: &str = "texzi.editor.outline.ruler.secondary";
const OUTLINE: &str = "texzi.editor.outline.scroll";

thread_local! {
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
    super::super::super::groups(shell)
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
