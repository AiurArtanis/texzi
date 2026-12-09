use super::*;
use crate::app_shell::reading_column_tests::{inspect, settle_layout};
use nsh_base::editor::{EditorPosition, EditorSelection};
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
    ROOT_ID,
    element::{Environment, Root},
    keymap::Keystroke,
};
use std::collections::HashSet;

const SOURCE: &str = "Anchor text in the current paragraph.\r\n\r\nA second paragraph.\n";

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
        let mut settle = |core: &mut Core<ApproxTextEngine>| {
            settle_layout(core, |item| match item {
                MountItem::ViewProps { id, props }
                    if props.test_id.as_deref()
                        == Some("texzi.writing.spotlight-active-paragraph") =>
                {
                    bands.insert(id);
                }
                MountItem::Text { id, text, .. } => {
                    if text.text.contains("Anchor text") {
                        paragraphs.insert(id);
                    } else {
                        paragraphs.remove(&id);
                    }
                }
                MountItem::Delete { id } => {
                    bands.remove(&id);
                    paragraphs.remove(&id);
                }
                _ => {}
            });
            (
                bands.iter().copied().collect::<Vec<NodeId>>(),
                paragraphs.iter().copied().collect::<Vec<NodeId>>(),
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
            let (bands, paragraphs) = settle(&mut core);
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
