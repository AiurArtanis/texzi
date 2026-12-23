use super::*;
use crate::app_shell::reading_column_tests::{inspect, settle_layout};
use nsh_base::editor::{EditorPosition, EditorSelection};
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
    ROOT_ID,
    element::{Environment, Root},
    keymap::Keystroke,
};
use std::collections::{HashMap, HashSet};

const SOURCE: &str = "Anchor text in the current paragraph.\r\n\r\nA second paragraph.\n";

#[test]
fn rich_spotlight_keeps_the_active_paragraph_after_ctrl_a() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let source = concat!(
        "First paragraph.\r\n\r\n",
        "Second anchor paragraph contains enough words to wrap in a narrow pane, ",
        "while still keeping both neighboring paragraphs visible for Spotlight.\n\n",
        "Third paragraph remains visible.\n\nFourth paragraph.\n",
    );
    CASE.set(Case {
        rich: true,
        bookshelf: false,
    });
    SOURCE_OVERRIDE.set(Some(source.to_owned()));
    let wide = Size::new(px(1600.0), px(640.0));
    let narrow = Size::new(px(780.0), px(640.0));
    let environment = |window| Environment {
        os: nsh_core::platform::Os::Windows,
        window,
        reduce_motion: true,
        ..Default::default()
    };
    let mut core = Core::new(ApproxTextEngine, wide);
    core.set_environment(environment(wide));
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<SpotlightColumnWorkbench>(|| ()));

    let mut bands = HashSet::new();
    let mut contexts = HashSet::new();
    let mut paragraphs = HashSet::new();
    let mut inputs = HashSet::new();
    let mut parents = HashMap::new();
    let keys = RefCell::new(None);
    let mut settle = |core: &mut Core<ApproxTextEngine>| {
        settle_layout(core, |item| match item {
            MountItem::Keymap(map) => *keys.borrow_mut() = Some(map),
            MountItem::Insert { child, parent, .. } => {
                parents.insert(child, parent);
            }
            MountItem::Remove { id } => {
                parents.remove(&id);
            }
            MountItem::Delete { id } => {
                parents.remove(&id);
                bands.remove(&id);
                contexts.remove(&id);
                paragraphs.remove(&id);
                inputs.remove(&id);
            }
            MountItem::Input { id, config } if config.multiline => {
                inputs.insert(id);
            }
            MountItem::Text { id, text, .. } => {
                if text.text.starts_with("Second anchor paragraph") {
                    paragraphs.insert(id);
                } else {
                    paragraphs.remove(&id);
                }
            }
            MountItem::ViewProps { id, props } => match props.test_id.as_deref() {
                Some("texzi.writing.spotlight-active-paragraph") => {
                    bands.insert(id);
                }
                Some("texzi.writing.spotlight-context") => {
                    contexts.insert(id);
                }
                _ => {}
            },
            _ => {}
        });
        let measured = |nodes: &HashSet<NodeId>| {
            nodes
                .iter()
                .filter_map(|&id| core.measure(id))
                .collect::<Vec<_>>()
        };
        let veils = parents
            .iter()
            .filter(|(_, parent)| contexts.contains(*parent))
            .filter_map(|(&id, _)| core.measure(id))
            .filter(|bounds| bounds.frame.size.height > px(0.0))
            .collect::<Vec<_>>();
        (
            measured(&bands),
            veils,
            measured(&paragraphs),
            inputs.clone(),
        )
    };

    settle(&mut core);
    let (shell, left, right) = MOUNTED.with(|slot| slot.take().unwrap());
    let (right_anchor, block_start, block_end) = inspect(&mut core, {
        let right = right.clone();
        move || {
            let api = right.rich_reference.api::<RichEditorApi>().unwrap();
            let state = api.selection_state();
            let start = state.doc().child(0).node_size() + 1;
            let end = start + state.doc().child(1).content().size();
            let position = start + 1;
            api.set_selection(position as u32, position as u32);
            (position, start, end)
        }
    });
    let right_start = |core: &mut Core<ApproxTextEngine>| {
        let right = right.clone();
        let body = inspect(core, move || right.body.node().unwrap());
        core.measure(body).unwrap().page.x
    };
    let pane_start = right_start(&mut core);
    let (_, _, _, inputs) = settle(&mut core);
    let input = inputs
        .into_iter()
        .find(|&id| {
            core.measure(id)
                .is_some_and(|frame| frame.page.x >= pane_start)
        })
        .expect("the mounted rich input in the right pane");
    assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));

    let mut measure = |core: &mut Core<ApproxTextEngine>, stage: &str| {
        let (bands, veils, paragraphs, _) = settle(core);
        let pane_start = right_start(core);
        let [band] = bands.as_slice() else {
            panic!("{stage}: only the active pane must draw a Spotlight band, got {bands:?}");
        };
        assert!(band.page.x >= pane_start, "{stage}: {band:?}");
        let paragraph = paragraphs
            .iter()
            .find(|paragraph| paragraph.page.x >= pane_start)
            .expect("the right pane paints the second paragraph");
        assert_eq!(veils.len(), 2, "{stage}: {veils:?}");
        let top = band.page.y;
        let bottom = top + band.frame.size.height;
        assert!(
            (top - paragraph.page.y).0.abs() <= 1.0,
            "{stage}: {band:?}, {paragraph:?}"
        );
        assert!(
            (band.frame.size.height - paragraph.frame.size.height)
                .0
                .abs()
                <= 1.0,
            "{stage}: {band:?}, {paragraph:?}"
        );
        assert!(
            veils
                .iter()
                .any(|veil| { (veil.page.y + veil.frame.size.height - top).0.abs() <= 1.0 }),
            "{stage}: the upper veil ends at the active paragraph"
        );
        assert!(
            veils
                .iter()
                .any(|veil| (veil.page.y - bottom).0.abs() <= 1.0),
            "{stage}: the lower veil starts after the active paragraph"
        );
        (top, band.frame.size.height)
    };
    let before = measure(&mut core, "before Ctrl+A");
    let selection = |core: &mut Core<ApproxTextEngine>| {
        let right = right.clone();
        inspect(core, move || {
            let api = right.rich_reference.api::<RichEditorApi>().unwrap();
            let state = api.selection_state();
            let selection = state.selection();
            (
                selection.is_all(),
                selection.anchor(),
                selection.head(),
                state.doc().content().size(),
                api.scroll_top(),
            )
        })
    };
    let (all, anchor, head, _, scroll_before) = selection(&mut core);
    assert_eq!((all, anchor, head), (false, right_anchor, right_anchor));
    let registered_command = || {
        keys.borrow()
            .as_ref()
            .unwrap()
            .find(Keystroke::parse_with("ctrl+a", false).unwrap(), true, false)
            .fired()
            .expect("the focused rich editor registered Ctrl+A")
    };
    let command = registered_command();
    let select_all = |core: &mut Core<ApproxTextEngine>| {
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(command as f64)),
        ));
    };
    select_all(&mut core);
    let (all, anchor, head, _, _) = selection(&mut core);
    assert_eq!((all, anchor, head), (false, block_start, block_end));
    assert!(inspect(&mut core, {
        let right = right.clone();
        let shell = shell.clone();
        move || {
            let api = right.rich_reference.api::<RichEditorApi>().unwrap();
            shell.second_active.get() && api.selection_state().selection().as_text().is_some()
        }
    }));
    assert_eq!(measure(&mut core, "after block Ctrl+A"), before);

    // Quiet's next Select All stop expands the selected block to the document.
    // The editor stays focused and receives the same registered command.
    assert_eq!(registered_command(), command);
    select_all(&mut core);
    let (all, anchor, head, end, _) = selection(&mut core);
    assert_eq!((all, anchor, head), (true, 0, end));
    assert_eq!(measure(&mut core, "after document Ctrl+A"), before);
    assert_eq!(selection(&mut core).4, scroll_before);

    core.set_viewport(narrow);
    core.set_environment(environment(narrow));
    let (reflowed_top, reflowed) = measure(&mut core, "narrow after Ctrl+A");
    assert!(reflowed > before.1 + px(10.0), "{before:?} -> {reflowed:?}");
    let (all, anchor, head, end, _) = selection(&mut core);
    assert_eq!((all, anchor, head), (true, 0, end));

    inspect(&mut core, {
        let right = right.clone();
        move || {
            let api = right.rich_reference.api::<RichEditorApi>().unwrap();
            let state = api.selection_state();
            let third = state.doc().child(0).node_size() + state.doc().child(1).node_size() + 2;
            api.set_selection(third as u32, third as u32);
        }
    });
    let (moved, _, _, _) = settle(&mut core);
    let [moved] = moved.as_slice() else {
        panic!("expected one active band after leaving all-selection");
    };
    assert!(moved.page.y >= reflowed_top + reflowed - px(1.0));
    inspect(&mut core, move || shell.focus_group(1));
    let (other, _, _, _) = settle(&mut core);
    let [other] = other.as_slice() else {
        panic!("expected one active band in the left pane");
    };
    assert!(other.page.x < right_start(&mut core));
    assert_eq!(
        inspect(&mut core, move || {
            [left, right].map(|doc| doc.source.current_body().unwrap().to_utf8())
        }),
        [source.as_bytes(), source.as_bytes()]
    );
    drop(core);
    runtime.block_on(tokio::task::yield_now());
}

#[derive(Clone, Copy)]
struct Case {
    rich: bool,
    bookshelf: bool,
}

thread_local! {
    static CASE: Cell<Case> = const { Cell::new(Case { rich: false, bookshelf: true }) };
    static SOURCE_OVERRIDE: RefCell<Option<String>> = const { RefCell::new(None) };
    static MOUNTED: RefCell<Option<(Rc<Shell>, Rc<Document>, Rc<Document>)>> =
        const { RefCell::new(None) };
}

#[component]
fn SpotlightColumnWorkbench() -> impl IntoElement {
    let case = CASE.get();
    let source = SOURCE_OVERRIDE.take().unwrap_or_else(|| SOURCE.to_owned());
    let shell = Shell::new();
    let layout = if case.bookshelf {
        "bookshelf"
    } else {
        "modern"
    };
    assert!(
        shell
            .settings
            .apply(settings::WORKBENCH_LAYOUT, None, Some(layout.into()))
    );
    assert!(
        shell
            .settings
            .apply(settings::LINE_NUMBERS, None, Some(true.into()))
    );
    let left = shell.add_with_mode(
        NativeView::fixture(&source),
        Some("spotlight-column.md".into()),
        Some(case.rich),
    );
    let right = shell.mount_split(&left, case.bookshelf).unwrap();
    if case.rich {
        right.gate.to_rich();
    } else {
        right.gate.to_source();
    }
    shell.focus_group(2);
    shell.toggle_writing_mode(Mode::Spotlight);
    MOUNTED.with(|slot| slot.replace(Some((shell.clone(), left, right))));
    render_shell(shell)
}

#[test]
fn source_spotlight_clips_a_long_paragraph_at_the_scrolled_viewport() {
    use std::fmt::Write as _;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    const FIRST: u32 = 2;
    const LAST: u32 = FIRST + 139;
    let mut source = "Previous paragraph.\r\n\r\n".to_owned();
    for line in FIRST..=LAST {
        writeln!(source, "Continuous source line {line}.").unwrap();
    }
    source.push_str("\u{2003}\r\n");
    for line in 0..62 {
        writeln!(source, "Next paragraph line {line}.").unwrap();
    }
    CASE.set(Case {
        rich: false,
        bookshelf: false,
    });
    SOURCE_OVERRIDE.set(Some(source.clone()));
    let size = Size::new(px(1000.0), px(700.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: nsh_core::platform::Os::Windows,
        window: size,
        reduce_motion: true,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<SpotlightColumnWorkbench>(|| ()));
    let mut bands = HashSet::new();
    let keys = RefCell::new(None);
    let focus = Cell::new(None);
    let mut settle = |core: &mut Core<ApproxTextEngine>| {
        settle_layout(core, |item| match item {
            MountItem::Keymap(map) => *keys.borrow_mut() = Some(map),
            MountItem::Command {
                id,
                command: Command::Focus,
            } => focus.set(Some(id)),
            MountItem::ViewProps { id, props }
                if props.test_id.as_deref() == Some("texzi.writing.spotlight-active-paragraph") =>
            {
                bands.insert(id);
            }
            MountItem::Delete { id } => {
                bands.remove(&id);
            }
            _ => {}
        });
        bands
            .iter()
            .filter_map(|&id| core.measure(id))
            .collect::<Vec<_>>()
    };
    settle(&mut core);
    let (_, left, right) = MOUNTED.with(|slot| slot.take().expect("mounted Spotlight fixture"));
    let caret = EditorSelection::caret(EditorPosition::new(FIRST, 3));
    let backward = EditorSelection::new(caret.anchor, EditorPosition::new(0, 0));
    let left_selection = inspect(&mut core, {
        let left = left.clone();
        move || left.reference.api::<EditorApi>().unwrap().selections()
    });
    focus.set(None);
    inspect(&mut core, {
        let right = right.clone();
        move || right.reference.api::<EditorApi>().unwrap().focus()
    });
    settle(&mut core);
    let sink = focus
        .get()
        .expect("the active source editor requests focus");
    assert!(core.component_event(sink, EventKind::Focus, &EventPayload::None));
    settle(&mut core);

    let mut samples = Vec::new();
    for (name, selection, scroll_to, center) in [
        ("start", caret, FIRST, false),
        ("middle", caret, 70, false),
        ("preedit middle", caret, 70, false),
        ("backward middle", backward, 70, false),
        ("end", caret, LAST, true),
        ("past separator", caret, LAST + 25, true),
    ] {
        if matches!(name, "preedit middle" | "backward middle") {
            let composing = name == "preedit middle";
            assert!(core.component_event(
                sink,
                EventKind::CompositionChange,
                &EventPayload::Map(vec![
                    ("composing", PayloadValue::Bool(composing)),
                    (
                        "text",
                        PayloadValue::Str(if composing { "pinyin" } else { "" }.into())
                    ),
                ]),
            ));
            assert_eq!(
                inspect(&mut core, {
                    let right = right.clone();
                    move || right.gate.busy()
                }),
                composing
            );
        }
        if selection == backward {
            let command = keys
                .borrow()
                .as_ref()
                .unwrap()
                .find(
                    Keystroke::parse_with("ctrl+shift+home", false).unwrap(),
                    true,
                    false,
                )
                .fired()
                .expect("the focused source editor registered Ctrl+Shift+Home");
            assert!(core.component_event(
                ROOT_ID,
                EventKind::KeyCommand,
                &EventPayload::Value(PayloadValue::Number(command as f64)),
            ));
        }
        inspect(&mut core, {
            let right = right.clone();
            move || {
                let api = right.reference.api::<EditorApi>().unwrap();
                if selection == caret && api.selections() != [caret] {
                    batch(|| api.set_selections(vec![caret]));
                }
                if center {
                    api.reveal_position(EditorPosition::new(scroll_to, 0), true);
                } else {
                    api.scroll_to_line(scroll_to);
                }
            }
        });
        let painted = settle(&mut core);
        let (visible, raw, selected, body) = inspect(&mut core, {
            let right = right.clone();
            move || {
                let api = right.reference.api::<EditorApi>().unwrap();
                (
                    api.visible_range(),
                    api.paragraph_viewport().unwrap(),
                    api.selections(),
                    right.body.node().unwrap(),
                )
            }
        });
        let body = core.measure(body).unwrap();
        let painted: Vec<_> = painted
            .into_iter()
            .map(|band| {
                assert!(
                    band.page.x >= body.page.x && band.page.x < body.page.x + body.frame.size.width
                );
                ((band.page.y - body.page.y).0, band.frame.size.height.0)
            })
            .collect();
        assert_eq!(selected, [selection]);
        eprintln!(
            "{name}: visible={}..{}, raw={raw:?}, drawn={painted:?}",
            visible.start.line, visible.end.line
        );
        samples.push((visible, raw, painted));
    }

    assert_eq!(
        inspect(&mut core, move || {
            assert_eq!(
                left.reference.api::<EditorApi>().unwrap().selections(),
                left_selection
            );
            [left, right].map(|doc| doc.source.current_body().unwrap().to_utf8())
        }),
        [source.as_bytes(), source.as_bytes()]
    );
    let [
        (start, _, first),
        (middle, (_, _, height), center),
        (preedit, _, preedit_center),
        (backward, _, selected_center),
        (end, (_, _, end_height), last),
        (past, _, none),
    ] = samples.as_slice()
    else {
        unreachable!()
    };
    assert!(start.start.line < FIRST && start.end.line < LAST);
    assert!(middle.start.line > FIRST + 30 && middle.end.line < LAST);
    assert_eq!(preedit, middle);
    assert_eq!(backward, middle);
    assert!(end.start.line < LAST && end.end.line > LAST + 1);
    assert!(past.start.line > LAST + 1);
    assert!(matches!(first.as_slice(), [(top, _)] if *top > 0.0));
    assert!(
        none.is_empty(),
        "the next paragraph must not inherit the band"
    );
    assert!(
        matches!(center.as_slice(), [(top, band_height)]
        if top.abs() <= 1.0 && (band_height - height).abs() <= 1.0),
        "the paragraph still fills the viewport well past its anchor"
    );
    assert_eq!(
        preedit_center, center,
        "the same visible band survives source preedit"
    );
    assert_eq!(
        selected_center, center,
        "the backward selection uses its original anchor"
    );
    assert!(
        matches!(last.as_slice(), [(top, band_height)]
        if top.abs() <= 1.0 && *band_height > 0.0 && *band_height < end_height - 1.0),
        "the band ends at the paragraph before the next visible paragraph"
    );
}

#[test]
fn source_spotlight_reprojects_after_edits_in_a_large_visible_paragraph() {
    use std::time::Instant;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let source = "Editable phrase for real source layout.\n".repeat(40_000);
    CASE.set(Case {
        rich: false,
        bookshelf: false,
    });
    SOURCE_OVERRIDE.set(Some(source.clone()));
    let size = Size::new(px(1000.0), px(700.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: nsh_core::platform::Os::Windows,
        window: size,
        reduce_motion: true,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<SpotlightColumnWorkbench>(|| ()));
    settle_layout(&mut core, |_| {});
    let (_, _, right) = MOUNTED.with(|slot| slot.take().unwrap());
    let mut samples = Vec::new();
    for _ in 0..5 {
        samples.push(inspect(&mut core, {
            let right = right.clone();
            move || {
                let api = right.reference.api::<EditorApi>().unwrap();
                batch(|| {
                    api.insert("q".into());
                    let start = Instant::now();
                    let (top, bottom, height) = api.paragraph_viewport().unwrap();
                    let elapsed = start.elapsed();
                    assert_eq!(
                        clip_anchor((top, bottom, height), false),
                        Some((0.0, height, height))
                    );
                    elapsed.as_nanos()
                })
            }
        }));
        settle_layout(&mut core, |_| {});
    }
    let initial = inspect(&mut core, {
        let right = right.clone();
        move || right.reference.api::<EditorApi>().unwrap().visible_range()
    });
    assert_eq!(initial.start.line, 0);
    let just_offscreen = initial.end.line + 2;
    let mut scroll_samples = Vec::new();
    for line in [just_offscreen, just_offscreen + 8, 200, 39_950, 39_956] {
        scroll_samples.push(inspect(&mut core, {
            let right = right.clone();
            move || {
                let api = right.reference.api::<EditorApi>().unwrap();
                batch(|| {
                    api.scroll_to_line(line);
                    let visible = api.visible_range();
                    let start = Instant::now();
                    let (top, bottom, height) = api.paragraph_viewport().unwrap();
                    let elapsed = start.elapsed();
                    assert_eq!(
                        clip_anchor((top, bottom, height), false),
                        Some((0.0, height, height))
                    );
                    assert_eq!(
                        api.selections(),
                        [EditorSelection::caret(EditorPosition::new(0, 5))]
                    );
                    assert!(api.viewport_caret_top().is_none());
                    (visible.start.line, elapsed.as_nanos())
                })
            }
        }));
        settle_layout(&mut core, |_| {});
    }
    eprintln!(
        "same revision scroll from initial viewport ending at line {} (first visible line, geometry ns): {scroll_samples:?}",
        initial.end.line
    );
    assert!(
        (1..=5).contains(&scroll_samples[0].0),
        "the first scroll just clears the caret's row"
    );
    assert!(scroll_samples.windows(2).all(|pair| pair[0].0 < pair[1].0));
    let reverse_samples = inspect(&mut core, {
        let right = right.clone();
        move || {
            let api = right.reference.api::<EditorApi>().unwrap();
            let anchor = EditorSelection::caret(EditorPosition::new(39_998, 5));
            batch(|| api.set_selections(vec![anchor]));
            [51, 44].map(|line| {
                batch(|| {
                    api.scroll_to_line(line);
                    let visible = api.visible_range();
                    let start = Instant::now();
                    let (top, bottom, height) = api.paragraph_viewport().unwrap();
                    let elapsed = start.elapsed();
                    assert_eq!(
                        clip_anchor((top, bottom, height), false),
                        Some((0.0, height, height))
                    );
                    assert_eq!(api.selections(), [anchor]);
                    assert!(visible.end.line < anchor.anchor.line);
                    (visible.start.line, elapsed.as_nanos())
                })
            })
        }
    });
    assert!(reverse_samples[1].0 < reverse_samples[0].0);
    eprintln!(
        "opposite-direction far jump and continued scroll (first visible line, geometry ns): {reverse_samples:?}"
    );
    let expected = format!("qqqqq{source}");
    let actual = inspect(&mut core, move || {
        right.source.current_body().unwrap().to_utf8()
    });
    assert_eq!(actual, expected.as_bytes());
    eprintln!(
        "40,000 source lines, {} bytes after five edits, geometry samples (ns): {samples:?}",
        actual.len()
    );
}

#[test]
fn spotlight_horizontal_band_stays_with_the_visible_reading_column() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let wide = Size::new(px(1600.0), px(900.0));
    let narrow = Size::new(px(420.0), px(660.0));
    let environment = |window| Environment {
        os: nsh_core::platform::Os::Windows,
        window,
        reduce_motion: true,
        ..Default::default()
    };
    let mut measurements = Vec::new();
    for case in [
        Case {
            rich: false,
            bookshelf: true,
        },
        Case {
            rich: true,
            bookshelf: false,
        },
    ] {
        CASE.set(case);
        let mut core = Core::new(ApproxTextEngine, wide);
        core.set_environment(environment(wide));
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<SpotlightColumnWorkbench>(|| ()));
        let mut bands = HashSet::new();
        let mut paragraphs = HashSet::new();
        let mut markers = HashSet::new();
        let mut settle = |core: &mut Core<ApproxTextEngine>| {
            settle_layout(core, |item| match item {
                MountItem::ViewProps { id, props }
                    if props.test_id.as_deref()
                        == Some("texzi.writing.spotlight-active-paragraph") =>
                {
                    bands.insert(id);
                }
                MountItem::ViewProps { id, props }
                    if props.test_id.as_deref()
                        == Some("texzi.writing.spotlight-number-marker") =>
                {
                    markers.insert(id);
                }
                MountItem::Text { id, text, .. } => {
                    if text.text.contains("Anchor text") {
                        paragraphs.insert(id);
                    } else {
                        paragraphs.remove(&id);
                    }
                }
                MountItem::Delete { id } => {
                    markers.remove(&id);
                    bands.remove(&id);
                    paragraphs.remove(&id);
                }
                _ => {}
            });
            (
                bands.iter().copied().collect::<Vec<NodeId>>(),
                paragraphs.iter().copied().collect::<Vec<NodeId>>(),
                markers
                    .iter()
                    .filter_map(|&id| core.measure(id))
                    .collect::<Vec<_>>(),
            )
        };
        let _ = settle(&mut core);
        let (shell, left, right) =
            MOUNTED.with(|slot| slot.take().expect("mounted Spotlight fixture"));
        for (label, zen, size) in [
            ("ordinary", false, wide),
            ("wide zen", true, wide),
            ("narrow zen", true, narrow),
            ("restored", false, wide),
        ] {
            core.set_viewport(size);
            core.set_environment(environment(size));
            inspect(&mut core, {
                let shell = shell.clone();
                move || shell.zen.set(zen)
            });
            let (bands, paragraphs, markers) = settle(&mut core);
            let active_body = inspect(&mut core, {
                let right = right.clone();
                move || right.body.node().expect("the active editor body")
            });
            let body = core
                .measure(active_body)
                .expect("laid-out active editor body");
            let bands: Vec<_> = bands.iter().filter_map(|&id| core.measure(id)).collect();
            assert_eq!(bands.len(), 1, "only the current pane draws a band");
            let band = bands[0];
            assert_eq!(
                markers.len(),
                1,
                "{label}: one continuous marker, including wrapped text"
            );
            let mark = markers[0];
            let slot = if case.rich {
                inspect(&mut core, {
                    let right = right.clone();
                    move || {
                        right
                            .rich_reference
                            .api::<RichEditorApi>()
                            .unwrap()
                            .paragraph_number_slot()
                            .unwrap()
                    }
                })
            } else {
                0.0
            };
            assert_eq!(mark.frame.size.width, px(3.0));
            assert!(
                (mark.page.x - body.page.x - px(slot + 3.0)).0.abs() <= 1.0,
                "{label}: {mark:?} in {body:?}"
            );
            assert!(mark.page.x + mark.frame.size.width <= band.page.x);
            let paragraph = paragraphs
                .iter()
                .filter_map(|&id| core.measure(id))
                .find(|text| {
                    text.page.x >= body.page.x
                        && text.page.x < body.page.x + body.frame.size.width
                        && text.page.y >= body.page.y
                        && text.page.y < body.page.y + body.frame.size.height
                })
                .expect("painted paragraph in the current editor body");
            let right_edge = band.page.x + band.frame.size.width;
            let body_right = body.page.x + body.frame.size.width;
            eprintln!(
                "{} {label}: body={:?}..{body_right:?} band={:?}..{right_edge:?} paragraph={:?}",
                if case.rich { "rich" } else { "source" },
                body.page.x,
                band.page.x,
                paragraph.page.x
            );
            measurements.push((case.rich, label, body, band, paragraph));
            if label == "restored" {
                let set_mode = |core: &mut Core<ApproxTextEngine>, on| {
                    inspect(core, {
                        let shell = shell.clone();
                        move || shell.writing_modes.spotlight.set(on)
                    })
                };
                set_mode(&mut core, false);
                let (_, off, marks) = settle(&mut core);
                assert!(marks.is_empty());
                assert!(
                    off.iter()
                        .filter_map(|&id| core.measure(id))
                        .any(|p| p.page.x == paragraph.page.x),
                    "toggling Spotlight must not move the first glyph"
                );
                set_mode(&mut core, true);
                inspect(&mut core, {
                    let shell = shell.clone();
                    move || {
                        assert!(shell.settings.apply(
                            settings::LINE_NUMBERS,
                            None,
                            Some(false.into())
                        ))
                    }
                });
                let (bands, _, marks) = settle(&mut core);
                assert!(marks.is_empty(), "no fallback stripe on the body");
                assert_eq!(
                    bands.len(),
                    1,
                    "the active paragraph still bounds both veils"
                );
            }
        }
        assert_eq!(
            inspect(&mut core, move || {
                [left, right].map(|doc| doc.source.current_body().unwrap().to_utf8())
            }),
            [SOURCE.as_bytes(), SOURCE.as_bytes()]
        );
    }
    for (rich, stage, body, band, paragraph) in measurements {
        let (start, end) = (band.page.x, band.page.x + band.frame.size.width);
        let body_end = body.page.x + body.frame.size.width;
        let paragraph_offset = (paragraph.page.x - start).0;
        assert!(
            start >= body.page.x
                && end <= body_end + px(1.0)
                && (-1.0..=6.0).contains(&paragraph_offset),
            "{rich} {stage}: Spotlight must stay alongside the paragraph within its editor column"
        );
    }
}

#[test]
fn spotlight_does_not_borrow_a_quote_number_for_its_unmarked_continuation() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    CASE.set(Case {
        rich: true,
        bookshelf: false,
    });
    SOURCE_OVERRIDE.set(Some(
        "> Anchor text\n>\n> Continuation\n\nAfter.\n".to_owned(),
    ));
    let size = Size::new(px(1160.), px(630.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: nsh_core::platform::Os::Windows,
        window: size,
        reduce_motion: true,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<SpotlightColumnWorkbench>(|| ()));
    let mut marks = HashSet::new();
    let mut bands = HashSet::new();
    let mut settle = |core: &mut Core<ApproxTextEngine>| {
        settle_layout(core, |item| match item {
            MountItem::ViewProps { id, props } => match props.test_id.as_deref() {
                Some("texzi.writing.spotlight-number-marker") => {
                    marks.insert(id);
                }
                Some("texzi.writing.spotlight-active-paragraph") => {
                    bands.insert(id);
                }
                _ => {}
            },
            MountItem::Delete { id } => {
                marks.remove(&id);
                bands.remove(&id);
            }
            _ => {}
        });
        (
            marks.iter().filter_map(|&id| core.measure(id)).count(),
            bands.iter().filter_map(|&id| core.measure(id)).count(),
        )
    };
    let _ = settle(&mut core);
    let (_shell, _left, right) = MOUNTED.with(|slot| slot.take().unwrap());
    for (second, expected) in [(false, 1), (true, 0), (false, 1)] {
        inspect(&mut core, {
            let right = right.clone();
            move || {
                let api = right.rich_reference.api::<RichEditorApi>().unwrap();
                let state = api.selection_state();
                let quote = state.doc().child(0);
                assert_eq!(quote.child_count(), 2);
                let pos = if second {
                    quote.child(0).node_size() as u32 + 2
                } else {
                    2
                };
                api.set_selection(pos, pos);
            }
        });
        assert_eq!(settle(&mut core), (expected, 1));
    }
}
