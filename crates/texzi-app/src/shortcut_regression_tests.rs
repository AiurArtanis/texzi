//! Headless NSH Core/keymap coverage of the production shell shortcut helper.
//! The Input's focus event and the platform's `editing` flag are supplied here;
//! this does not exercise Win32 key delivery, native menus or a visible dialog.
use super::{SHELL_SHORTCUTS, bind_shell_shortcuts};
use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use nsh_base::{
    editor::{ExternalDocument, ExternalEditKind, ExternalSelections},
    rich_editor::{
        state::{EditorState, GapCursor, KeyEvent, PluginSpec, Transaction},
        view::EditorSession,
    },
};
use nsh_core::{
    ApproxTextEngine, Command, Core, EventKind, EventPayload, MountBatch, MountItem, NodeId, Op,
    PayloadValue, ROOT_ID, Size, ViewKind,
    desktop::DesktopCommand,
    element::{
        Component, Environment, NoEvent, Root, RustCall, RustOp, Scope, ToJs, catch_error, input,
        view,
    },
    file_dialog::{FileRequest, OpenDialog, OpenDialogKind},
    geometry::px,
    keymap::{KeyMatch, Keymap, Keystroke},
    platform::Os,
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    marker::PhantomData,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

struct Probe {
    install_shell: bool,
    calls: RefCell<Vec<String>>,
    focus_events: Cell<usize>,
    input_changes: Cell<usize>,
    input_text: RefCell<String>,
    answers: Cell<usize>,
    zen: Cell<bool>,
    source: RefCell<Option<Rc<NativeView>>>,
    rich_session: RefCell<Option<EditorSession>>,
}

#[component]
fn SavePickerFixture() -> impl IntoElement {
    let launch = super::Launch::prepare(crate::workspace::StartupMode::RestoreAll)
        .unwrap()
        .unwrap();
    super::view_shell(&launch)
}

const RETAINED_EDITOR_ERROR: &str = "Retained editor fixture failed: ";

thread_local! {
    static SHORT_COPY_SAMPLE: Cell<bool> = const { Cell::new(false) };
    static SWITCH_WRAP: Cell<Option<bool>> = const { Cell::new(None) };
    static TAB_RECTANGLE: Cell<Option<TabCase>> = const { Cell::new(None) };
    static SEAM_RECTANGLE: Cell<bool> = const { Cell::new(false) };
    static WRAPPED_RECTANGLE: Cell<bool> = const { Cell::new(false) };
    static RECTANGLE_EDITOR: Cell<Option<ComponentRef<nsh_base::editor::Editor>>> = const { Cell::new(None) };
    static RECTANGLE_SOURCE: RefCell<Option<Rc<NativeView>>> = const { RefCell::new(None) };
}

const SELECTION_INK: nsh_core::Color = nsh_core::Color(0x13abcdff);
const CARET_INK: nsh_core::Color = nsh_core::Color(0xab13cdff);

#[component]
fn SourceRectangleFixture() -> impl IntoElement {
    let text = format!(
        "a\t中bcdef\nx\naz中bcdef\n{}",
        format!("{}\n", "wide line ".repeat(20)).repeat(48)
    );
    let wrapped = WRAPPED_RECTANGLE.take();
    let seam = SEAM_RECTANGLE.take();
    let tab = TAB_RECTANGLE.take();
    let switching = SWITCH_WRAP.take().is_some();
    let text = if switching {
        provide_context(nsh_base::editor::EditorTextAdvance(|_, text| {
            px(10. * text.chars().count() as f32)
        }));
        "abcdefghij\n".repeat(48)
    } else if let Some(case) = tab {
        provide_context(nsh_base::editor::EditorTextAdvance(|_, text| {
            px(tab_run_width(text))
        }));
        match case {
            TabCase::Edges => "\t\n中甲\t\n😀\t乙",
            _ => "中\t甲乙\n中  甲乙",
        }
        .to_owned()
    } else if SHORT_COPY_SAMPLE.take() {
        "ab\ncd".to_owned()
    } else if seam {
        provide_context(nsh_base::editor::EditorTextAdvance(|_, text| {
            if text == "👩‍💻" {
                px(32.)
            } else {
                px(10. * text.chars().count() as f32)
            }
        }));
        "\ti👩‍💻\nabcdef".to_owned()
    } else if wrapped {
        format!("a\t中{}\ntail", "abcdef".repeat(10))
    } else {
        text
    };
    let reference = component_ref::<nsh_base::editor::Editor>();
    RECTANGLE_EDITOR.set(Some(reference));
    let source = NativeView::fixture(&text);
    RECTANGLE_SOURCE.with(|slot| *slot.borrow_mut() = Some(source.clone()));
    provide_context(source.buffer());
    let mut styles = nsh_base::editor::EditorStyles::default();
    if seam || tab.is_some() {
        // Identify only the editor's painted carets without setting any geometry.
        styles.caret = Some(
            nsh_core::element::Style::default()
                .with(
                    nsh_core::StyleKey::BackgroundColor,
                    nsh_core::PropertyValue::Color(Some(CARET_INK)),
                )
                .into(),
        );
        styles.selection = Some(
            nsh_core::element::Style::default()
                .with(
                    nsh_core::StyleKey::BackgroundColor,
                    nsh_core::PropertyValue::Color(Some(SELECTION_INK)),
                )
                .into(),
        );
    }
    let switch = switching.then(|| {
        let shell = super::Shell::new();
        shell.add(source.clone(), None);
        let doc = shell.current().unwrap();
        doc.gate.source_mounted();
        doc.wrap.set(Some(false));
        let owner = Owner::current();
        let keys = shell.clone();
        bind_shell_shortcuts(Rc::new(move |id| owner.run(|| keys.run(id))));
        (shell, doc)
    });
    let mut marks = Vec::new();
    if tab == Some(TabCase::Wide) {
        use nsh_base::editor::{EditorDecoration, EditorPosition, EditorRange};
        let mut mark = EditorDecoration::default();
        mark.range = EditorRange::new(EditorPosition::new(0, 1), EditorPosition::new(0, 2));
        // Non-current Find class (find_panel::view::highlight_class(false)), no outline.
        mark.class =
            Some("bg-(--apricot-soft) underline decoration-(--apricot) decoration-1".into());
        marks.push(mark);
    }
    nsh_base::editor::editor()
        .preserve_small_han_strokes(tab == Some(TabCase::Wide))
        .decorations(marks)
        .styles(styles)
        .middle_button_rectangle(true)
        .soft_wrap(move || {
            switch
                .as_ref()
                .map_or(wrapped, |(shell, doc)| shell.source_wrap(doc))
        })
        .component_ref(&reference)
        .font_family(Some(SharedString::from("monospace")))
        .font_size(px(16.0))
        .line_height(px(if seam || tab.is_some() { 20. } else { 24.0 }))
        .line_numbers(false)
        .folding(false)
        .size_full()
}

#[test]
fn mounted_source_rectangle_tracks_store_epochs_and_scrolls_both_axes_until_release() {
    rectangle_gesture(None, None);
}

#[test]
fn new_middle_drag_uses_new_anchor_after_alt_z_replaces_rows() {
    SWITCH_WRAP.set(Some(false));
    rectangle_gesture(None, None);
}

#[test]
fn new_middle_drag_scrolls_after_alt_z_replaces_scrolling_rows() {
    SWITCH_WRAP.set(Some(true));
    rectangle_gesture(None, None);
}

#[test]
fn wrapped_rectangle_includes_the_last_glyph_in_both_directions() {
    rectangle_gesture(Some(false), None);
    rectangle_gesture(Some(true), None);
}

#[test]
fn ordinary_selection_still_merges_duplicate_carets_and_rectangles_merge_overlaps() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let source = NativeView::fixture("abcdef");
    let before = source.snapshot().unwrap();
    let ordinary = source
        .select(
            before.revision,
            before.view_epoch,
            ExternalSelections {
                ranges: vec![(2, 2), (2, 2), (3, 5)],
                primary: 1,
            },
        )
        .unwrap();
    assert_eq!(ordinary.selections.ranges, [(2, 2), (3, 5)]);
    assert_eq!(ordinary.selections.primary, 0);
    let rect = source
        .select_rectangle(
            ordinary.revision,
            ordinary.view_epoch,
            ExternalSelections {
                ranges: vec![(1, 4), (5, 2)],
                primary: 1,
            },
            true,
        )
        .unwrap();
    assert_eq!(rect.selections.ranges, [(5, 1)]);
}

type RectangleAction = (&'static str, &'static str, &'static str);
const RECTANGLE_ACTIONS: &[RectangleAction] = &[
    ("delete", "", ""),
    ("type", "X", "X"),
    ("paste", "AB", "C"),
    ("ctrl+x", "", ""),
    ("single-paste", "X", "X"),
    ("equal-lines", "AA", "C"),
    ("combining", "A\u{301}", "C"),
    ("api", "X", "X"),
    ("ime", "中", "中"),
];

#[test]
fn wrapped_rectangle_preserves_visual_rows_at_a_shared_source_boundary() {
    for reverse in [false, true] {
        for right in [55.5, 65.] {
            for action in RECTANGLE_ACTIONS {
                rectangle_gesture(Some(reverse), Some((right, std::slice::from_ref(action))));
            }
        }
    }
}

#[test]
fn wrapped_rectangle_keeps_the_live_input_value_across_edits_undo_and_composition() {
    for reverse in [false, true] {
        for right in [55.5, 65.] {
            rectangle_gesture(Some(reverse), Some((right, RECTANGLE_ACTIONS)));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum TabCase {
    Narrow(bool),
    Wide,
    Edges,
}

fn tab_run_width(text: &str) -> f32 {
    text.chars()
        .map(|ch| match ch {
            '中' => 17.,
            '😀' => 17.25,
            '甲' | '乙' => 20.,
            _ => 10.,
        })
        .sum()
}

#[test]
fn rectangle_tab_hit_matches_mounted_text_forward() {
    TAB_RECTANGLE.set(Some(TabCase::Narrow(false)));
    rectangle_session(None, None, None, None);
}

#[test]
fn rectangle_tab_hit_matches_mounted_text_backward() {
    TAB_RECTANGLE.set(Some(TabCase::Narrow(true)));
    rectangle_session(None, None, None, None);
}

#[test]
fn rectangle_wide_enough_for_both_tab_and_spaces_copies_both_glyphs() {
    TAB_RECTANGLE.set(Some(TabCase::Wide));
    rectangle_session(None, None, None, None);
}

#[test]
fn rectangle_tab_only_trailing_and_fractional_spacers_preserve_text() {
    TAB_RECTANGLE.set(Some(TabCase::Edges));
    rectangle_session(None, None, None, None);
}

fn rectangle_gesture(wrap_reverse: Option<bool>, seam: Option<(f32, &[RectangleAction])>) {
    rectangle_session(wrap_reverse, seam, None, None);
}

type CaretFrames = Vec<Vec<(f32, f32)>>;

#[test]
fn wrapped_rectangle_paints_each_row_before_and_after_undo() {
    let mut failures = vec![];
    for reverse in [false, true] {
        for right in [55.5, 65.] {
            let mut frames = vec![];
            rectangle_session(
                Some(reverse),
                Some((right, &RECTANGLE_ACTIONS[..1])),
                Some(&mut frames),
                None,
            );
            let expected = vec![
                (50., 0.),
                (if !reverse && right == 65. { 72. } else { 40. }, 20.),
                (if reverse { 50. } else { 60. }, 40.),
            ];
            eprintln!("reverse={reverse} right={right} selected/undo/ordinary={frames:?}");
            assert_eq!(frames.len(), 3);
            assert_eq!(frames[2], [(40., 0.), (40., 20.), (60., 40.)]);
            if frames[0] != expected || frames[1] != expected {
                failures.push((reverse, right, frames));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn source_selection_cut_waits_for_the_clipboard_result() {
    rectangle_session(None, None, None, Some(CutCase::Selection));
}

#[test]
fn source_line_cut_waits_for_the_clipboard_result() {
    rectangle_session(None, None, None, Some(CutCase::Line));
}

#[test]
fn late_line_cut_receipt_does_not_reclassify_a_newer_linear_copy() {
    rectangle_session(None, None, None, Some(CutCase::CopyAfterCut));
}

#[test]
fn failed_line_copy_keeps_the_previous_linear_paste() {
    rectangle_session(None, None, None, Some(CutCase::FailedCopy));
}

#[test]
fn superseded_cut_cannot_delete_when_the_latest_cut_fails() {
    rectangle_session(None, None, None, Some(CutCase::TwoCuts));
}

#[derive(Clone, Copy, PartialEq)]
enum CutCase {
    Selection,
    Line,
    CopyAfterCut,
    FailedCopy,
    TwoCuts,
}

fn rectangle_session(
    wrap_reverse: Option<bool>,
    seam: Option<(f32, &[RectangleAction])>,
    mut observed: Option<&mut CaretFrames>,
    cut_case: Option<CutCase>,
) {
    use nsh_core::{
        element::JsEvent,
        time::{Clock, now},
    };
    use std::time::{Duration, SystemTime};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let short = matches!(
        cut_case,
        Some(CutCase::TwoCuts | CutCase::CopyAfterCut | CutCase::FailedCopy)
    );
    let switching = SWITCH_WRAP.get();
    let tab_case = TAB_RECTANGLE.get();
    SHORT_COPY_SAMPLE.set(short);
    SEAM_RECTANGLE.set(seam.is_some());
    let viewport = Size::new(px(if seam.is_some() { 84. } else { 240. }), px(120.0));
    let mut core = Core::new(ApproxTextEngine, viewport);
    core.set_task_runtime(runtime.handle().clone());
    core.set_environment(Environment {
        clipboard_write_result: cut_case.is_some() || seam.is_some() || tab_case.is_some(),
        os: Os::Windows,
        window: viewport,
        ..Default::default()
    });
    WRAPPED_RECTANGLE.set(wrap_reverse.is_some());
    if tab_case == Some(TabCase::Wide) {
        let mut palette = nsh_core::element::Tokens::default();
        palette.set_color("apricot-soft", AdaptiveColor::rgb(0x00ff00, 0x00ff00));
        palette.set_color("apricot", AdaptiveColor::rgb(0xff0000, 0xff0000));
        core.set_tokens(palette);
    }
    core.mount_root(&Root::new::<SourceRectangleFixture>(|| ()));

    let removed = RefCell::new(BTreeSet::new());
    let document_rows = RefCell::new(BTreeSet::new());
    let mut rows = None;
    let mut input = None;
    let mut keys = None;
    // The native input keeps its committed value across commands until
    // a non-stale controlled update for that same sink replaces it.
    let value = RefCell::new(String::new());
    let changes = Cell::new(0u32);
    let labels = RefCell::new(std::collections::BTreeMap::new());
    let runs = RefCell::new(std::collections::BTreeMap::new());
    let carets = RefCell::new(BTreeSet::new());
    let fills = RefCell::new(BTreeSet::new());
    let mut settle = |core: &mut Core<ApproxTextEngine>| {
        let mut scrolls = Vec::new();
        let mut clipboard = Vec::new();
        for _ in 0..8 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Text { id, text, .. } if tab_case.is_some() => {
                            runs.borrow_mut().insert(id, text);
                        }
                        MountItem::AccessibilityLabel { id, label } if tab_case.is_some() => {
                            labels.borrow_mut().insert(id, label);
                        }
                        MountItem::ViewProps { id, props } if tab_case.is_some() => {
                            if props.native_id.as_deref().is_some_and(|name| {
                                name.starts_with(nsh_base::editor::DOCUMENT_ROW_NATIVE_PREFIX)
                            }) {
                                document_rows.borrow_mut().insert(id);
                            }
                            if props.test_id.as_deref() == Some("texzi.source.rectangle-selection")
                            {
                                rows = Some(id);
                            }
                            labels.borrow_mut().insert(id, props.accessibility.label);
                        }
                        MountItem::ViewStyle { id, style }
                            if style.background_color == CARET_INK =>
                        {
                            carets.borrow_mut().insert(id);
                        }
                        MountItem::ViewStyle { id, style }
                            if style.background_color == SELECTION_INK =>
                        {
                            fills.borrow_mut().insert(id);
                        }
                        MountItem::Remove { id } | MountItem::Delete { id } => {
                            removed.borrow_mut().insert(id);
                            runs.borrow_mut().remove(&id);
                            labels.borrow_mut().remove(&id);
                            fills.borrow_mut().remove(&id);
                            carets.borrow_mut().remove(&id);
                        }
                        MountItem::ViewProps { id, props }
                            if props.test_id.as_deref()
                                == Some("texzi.source.rectangle-selection") =>
                        {
                            rows = Some(id);
                        }
                        MountItem::Input { id, config }
                            if config.multiline && config.caret_hidden =>
                        {
                            input = Some(id);
                        }
                        MountItem::InputValue { id, text, count }
                            if input == Some(id) && count >= changes.get() =>
                        {
                            value.replace(text.to_string());
                        }
                        MountItem::Keymap(map) => keys = Some(map),
                        MountItem::Command {
                            command: Command::ScrollTo { x, y, .. },
                            ..
                        } => {
                            scrolls.push((x, y));
                        }
                        MountItem::Command {
                            command: Command::SetClipboard(text),
                            ..
                        } => clipboard.push(text),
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
        (rows, scrolls, input, keys.clone(), clipboard)
    };
    let (rows, _, input, ..) = settle(&mut core);
    let rows = rows.expect("the mounted source rows receive rectangle gestures");
    let input = input.expect("the mounted source editor owns a keyboard sink");
    let origin = core.measure(rows).unwrap().page;
    let source = RECTANGLE_SOURCE.with(|slot| slot.borrow_mut().take().unwrap());
    let before = source.snapshot().unwrap();
    let native = |core: &mut Core<ApproxTextEngine>, name: &str, x: f32, y: f32| {
        assert!(core.component_event(
            rows,
            EventKind::NativeEvent,
            &EventPayload::Native {
                name: name.into(),
                data: serde_json::json!([x, y, origin.x.0 + x, origin.y.0 + y]),
            }
        ));
    };
    let press = |core: &mut Core<ApproxTextEngine>, keys: &Keymap, name: &str| {
        let stroke = Keystroke::parse_with(name, false).unwrap();
        let binding = keys.find(stroke, true, false).fired().unwrap();
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64)),
        ));
    };
    let reference = RECTANGLE_EDITOR.take().unwrap();
    let answer = |core: &mut Core<ApproxTextEngine>, written| {
        core.component_event(
            ROOT_ID,
            EventKind::ClipboardWrite,
            &EventPayload::Map(vec![("written", PayloadValue::Bool(written))]),
        );
    };
    if let Some(scrolling) = switching {
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
        settle(&mut core);
        native(&mut core, "texziRectangleBegin", 1., 1.);
        native(
            &mut core,
            "texziRectangleMove",
            21.,
            if scrolling { 145. } else { 25. },
        );
        let offset = |core: &mut Core<ApproxTextEngine>| {
            let reference = reference.clone();
            super::reading_column_tests::inspect(core, move || {
                reference
                    .api::<nsh_base::editor::EditorApi>()
                    .unwrap()
                    .scroll_offset()
                    .y
                    .0
            })
        };
        let keys = settle(&mut core).3.unwrap();
        if scrolling {
            clock.advance_to(now() + Duration::from_millis(16));
            let first = settle(&mut core).1;
            let y = offset(&mut core);
            eprintln!("old scroll={first:?} editor_y={y}");
            assert!(y > 0. && first.iter().any(|(_, dy)| dy.0 == y));
        }
        let old = source.snapshot().unwrap();
        assert!(old.rectangular);
        assert_eq!(old.selections.ranges[0], (0, 2));
        // Win32 drops the detached native drag without sending the old rows an End.
        press(&mut core, &keys, "alt+z");
        let next = settle(&mut core).0.unwrap();
        let page = core.measure(next).unwrap().page;
        let switched = source.snapshot().unwrap();
        eprintln!(
            "rows={rows:?}->{next:?} page={origin:?}->{page:?} removed={} before={:?} after={:?}",
            removed.borrow().contains(&rows),
            old.selections,
            switched.selections
        );
        assert_ne!(rows, next);
        assert!(removed.borrow().contains(&rows));
        assert_eq!(old.selections, switched.selections);
        assert!(switched.rectangular);
        assert_eq!(switched.rope, before.rope);
        let baseline = offset(&mut core);
        clock.advance_to(now() + Duration::from_millis(16));
        let idle = settle(&mut core).1;
        eprintln!("replacement baseline={baseline} idle={idle:?}");
        assert!(idle.is_empty());
        assert_eq!(offset(&mut core), baseline);
        let send = |core: &mut Core<ApproxTextEngine>, name: &str, x: f32, y: f32| {
            let current = offset(core);
            assert!(core.component_event(
                next,
                EventKind::NativeEvent,
                &EventPayload::Native {
                    name: name.into(),
                    data: serde_json::json!([x, y + current, page.x.0 + x, origin.y.0 + y]),
                }
            ));
        };
        send(&mut core, "texziRectangleBegin", 31., 25.);
        // An interior Move stops autoscroll. In the scrolling arm go
        // straight to the edge so it cannot mask a stale timer handle.
        if !scrolling {
            send(&mut core, "texziRectangleMove", 61., 49.);
            settle(&mut core);
        }
        let fresh = source.snapshot().unwrap();
        send(&mut core, "texziRectangleMove", 61., 145.);
        settle(&mut core);
        clock.advance_to(now() + Duration::from_millis(16));
        let scrolls = settle(&mut core).1;
        let advanced = offset(&mut core);
        send(&mut core, "texziRectangleEnd", 61., 145.);
        settle(&mut core);
        let released = source.snapshot().unwrap();
        clock.advance_to(now() + Duration::from_millis(16));
        let stopped = settle(&mut core).1;
        eprintln!(
            "new gesture={:?} scrolls={scrolls:?} end={:?} stopped={stopped:?}",
            fresh.selections, released.selections
        );
        assert_eq!(released.revision, before.revision);
        assert_eq!(released.rope, before.rope);
        assert_eq!(released.selections, source.snapshot().unwrap().selections);
        assert!(stopped.is_empty());
        if !scrolling {
            assert!(fresh.rectangular);
            assert_eq!(fresh.selections.ranges, [(14, 17), (25, 28)]);
            assert_eq!(fresh.selections.primary, 1);
        }
        assert!(advanced > baseline && scrolls.iter().any(|(_, y)| y.0 == advanced));
        assert_eq!(offset(&mut core), advanced);
        assert_eq!(released.selections.ranges[0].0 % 11, 3);
        if !scrolling {
            // A capture loss on the live node has its own cancellation path.
            send(&mut core, "texziRectangleBegin", 11., 1.);
            send(&mut core, "texziRectangleMove", 41., 145.);
            settle(&mut core);
            let cancelled = source.snapshot().unwrap();
            assert_ne!(cancelled.selections, released.selections);
            assert!(core.component_event(
                next,
                EventKind::NativeEvent,
                &EventPayload::Native {
                    name: "texziRectangleCancel".into(),
                    data: serde_json::Value::Null,
                }
            ));
            settle(&mut core);
            clock.advance_to(now() + Duration::from_millis(16));
            assert!(settle(&mut core).1.is_empty());
            assert_eq!(source.snapshot().unwrap().selections, cancelled.selections);
        }
        return;
    }
    if let Some(case) = tab_case {
        // Observe the actual inline attachments. The displayed character
        // advances come from the fixture, independent of the hit geometry.
        let mut drawn = Vec::new();
        for (&id, run) in runs.borrow().iter() {
            let text = run.visible_text().into_owned();
            if text.is_empty() {
                continue;
            }
            let page = core.measure(id).unwrap().page;
            let attachments: Vec<_> = run
                .attachments
                .iter()
                .map(|a| (a.index, a.width.0, a.height.0))
                .collect();
            if case == TabCase::Wide && !attachments.is_empty() {
                assert!(document_rows.borrow().contains(&id));
                let span = run
                    .spans
                    .iter()
                    .find(|s| s.start == 1 && s.end == 2)
                    .unwrap();
                eprintln!("tab-only span={span:?}");
                assert_eq!(
                    span.style.background.unwrap().color,
                    nsh_core::Color(0x00ff00ff)
                );
                assert!(span.style.decoration.underline);
                assert_eq!(
                    span.style.decoration_color,
                    Some(nsh_core::Color(0xff0000ff))
                );
                assert_eq!(span.style.decoration_thickness, Some(px(1.0)));
                assert!(run.background_at(0).is_none() && run.background_at(2).is_none());
            }
            let name = labels
                .borrow()
                .get(&id)
                .and_then(|label| label.as_deref())
                .unwrap_or(&text)
                .to_owned();
            drawn.push((
                page.y.0 - origin.y.0,
                page.x.0 - origin.x.0,
                run.text.clone(),
                attachments,
                name,
            ));
        }
        drawn.sort_by(|a, b| a.0.total_cmp(&b.0));
        eprintln!("origin={origin:?} rows={drawn:?}");
        if case == TabCase::Edges {
            assert_eq!(drawn.len(), 3);
            assert_eq!(drawn[0].2, "    ");
            assert!(drawn[0].3.is_empty());
            assert_eq!(drawn[1].3, [(2, 3., 0.)]);
            assert_eq!(drawn[1].4, "中甲 ");
            assert_eq!(drawn[2].3, [(2, 22.75, 0.)]);
            assert_eq!(drawn[2].4, "😀  乙");
            assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
            let keys = settle(&mut core).3.unwrap();
            press(&mut core, &keys, "ctrl+a");
            let keys = settle(&mut core).3.unwrap();
            press(&mut core, &keys, "ctrl+c");
            let copied = settle(&mut core).4;
            answer(&mut core, true);
            settle(&mut core);
            assert_eq!(copied, ["\t\n中甲\t\n😀\t乙"]);
            assert_eq!(source.snapshot().unwrap().rope, before.rope);
            return;
        }
        assert_eq!(drawn.len(), 2);
        assert_eq!((drawn[0].0, drawn[1].0), (0., 20.));
        assert_eq!(drawn[0].2, "中\u{fffc}甲乙");
        assert_eq!(drawn[0].3, [(1, 23., 0.)]);
        assert_eq!(drawn[0].4, "中  甲乙");
        assert_eq!(drawn[1].2, "中  甲乙");
        assert!(drawn[1].3.is_empty());
        let tab_x = drawn[0].1 + tab_run_width("中") + drawn[0].3[0].1;
        let spaces_x = drawn[1].1 + tab_run_width("中  ");
        assert_eq!((tab_x, spaces_x), (40., 37.));
        let reverse = case == TabCase::Narrow(true);
        let (mut a, mut b) = (
            (37.5, 1.),
            (if case == TabCase::Wide { 51. } else { 48.5 }, 21.),
        );
        if reverse {
            std::mem::swap(&mut a, &mut b);
        }
        native(&mut core, "texziRectangleBegin", a.0, a.1);
        native(&mut core, "texziRectangleMove", b.0, b.1);
        native(&mut core, "texziRectangleEnd", b.0, b.1);
        let selected = source.snapshot().unwrap();
        assert!(selected.rectangular);
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
        let keys = settle(&mut core).3.unwrap();
        let mut painted = fills
            .borrow()
            .iter()
            .map(|&id| {
                let m = core.measure(id).unwrap();
                (
                    m.page.y.0 - origin.y.0,
                    m.page.x.0 - origin.x.0,
                    m.frame.size.width.0,
                )
            })
            .collect::<Vec<_>>();
        painted.sort_by(|a, b| a.0.total_cmp(&b.0));
        press(&mut core, &keys, "ctrl+c");
        let copied = settle(&mut core).4;
        answer(&mut core, true);
        let keys = settle(&mut core).3.unwrap();
        press(&mut core, &keys, "delete");
        let keys = settle(&mut core).3.unwrap();
        let deleted = source.snapshot().unwrap();
        let history = || source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap());
        let depth = history();
        press(&mut core, &keys, "ctrl+z");
        settle(&mut core);
        let restored = source.snapshot().unwrap();
        eprintln!(
            "drag={a:?}->{b:?} ranges={:?} fills={painted:?} clipboard={copied:?} delete={:?} depth={depth:?} undo={:?} ranges={:?} history={:?}",
            selected.selections,
            deleted.rope.to_string(),
            restored.rope.to_string(),
            restored.selections,
            history()
        );
        assert_eq!((depth, history()), ((1, 0), (0, 1)));
        assert_eq!(restored.rope, before.rope);
        assert!(restored.rectangular);
        assert_eq!(restored.selections, selected.selections);
        if case == TabCase::Wide {
            assert_eq!(selected.selections.ranges, [(4, 7), (16, 19)]);
            assert_eq!(copied, ["甲\n甲"]);
            assert_eq!(deleted.rope.to_string(), "中\t乙\n中  乙");
            assert_eq!(painted, [(0., tab_x, 20.), (20., spaces_x, 20.)]);
        } else {
            let ranges = if reverse {
                [(4, 4), (19, 16)]
            } else {
                [(4, 4), (16, 19)]
            };
            assert_eq!(selected.selections.ranges, ranges);
            assert_eq!(copied, ["\n甲"]);
            assert_eq!(deleted.rope.to_string(), "中\t甲乙\n中  乙");
            assert_eq!(painted, [(20., spaces_x, 20.)]);
        }
        return;
    }
    if let Some(case) = cut_case {
        let line = case == CutCase::Line;
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
        let mut keys = settle(&mut core).3.unwrap();
        if short {
            let payload = "ab\n";
            if case == CutCase::TwoCuts {
                // Two identical cuts race with no intervening selection change.
                // The first write succeeds but has been superseded.
                for _ in 0..2 {
                    press(&mut core, &keys, "ctrl+x");
                    let (_, _, _, map, clips) = settle(&mut core);
                    keys = map.unwrap();
                    assert_eq!(clips, [payload]);
                }
                for written in [true, false] {
                    answer(&mut core, written);
                    settle(&mut core);
                    let current = source.snapshot().unwrap();
                    assert_eq!(current.revision, before.revision);
                    assert_eq!(current.selections.ranges, [(0, 0)]);
                }
                return;
            }
            let pending_cut = case == CutCase::CopyAfterCut;
            if pending_cut {
                press(&mut core, &keys, "ctrl+x");
                let (_, _, _, map, clips) = settle(&mut core);
                assert_eq!(clips, [payload]);
                keys = map.unwrap();
            }
            for _ in 0..3 {
                press(&mut core, &keys, "shift+right");
                keys = settle(&mut core).3.unwrap();
            }
            assert_eq!(source.snapshot().unwrap().selections.ranges, [(0, 3)]);
            press(&mut core, &keys, "ctrl+c");
            assert_eq!(settle(&mut core).4, [payload]);
            for _ in 0..=usize::from(pending_cut) {
                answer(&mut core, true);
                keys = settle(&mut core).3.unwrap();
                let current = source.snapshot().unwrap();
                assert_eq!(current.revision, before.revision);
                assert_eq!(current.selections.ranges, [(0, 3)]);
            }
            if case == CutCase::FailedCopy {
                // A failed line copy cannot turn the confirmed linear copy
                // into a line-wise paste, even though their bytes match.
                press(&mut core, &keys, "left");
                keys = settle(&mut core).3.unwrap();
                assert_eq!(source.snapshot().unwrap().selections.ranges, [(0, 0)]);
                press(&mut core, &keys, "ctrl+c");
                assert_eq!(settle(&mut core).4, [payload]);
                answer(&mut core, false);
                keys = settle(&mut core).3.unwrap();
            }
            let movements = if pending_cut { 2 } else { 4 };
            for _ in 0..movements {
                press(&mut core, &keys, "right");
                keys = settle(&mut core).3.unwrap();
            }
            assert_eq!(source.snapshot().unwrap().selections.ranges, [(4, 4)]);
            assert!(core.component_event(
                input,
                EventKind::Paste,
                &EventPayload::Paste(Box::new(nsh_core::PasteEvent::new(payload)))
            ));
            settle(&mut core);
            assert_eq!(source.snapshot().unwrap().rope.to_string(), "ab\ncab\nd");
            return;
        }
        if !line {
            press(&mut core, &keys, "shift+right");
            keys = settle(&mut core).3.unwrap();
        }
        let original = source.snapshot().unwrap();
        let range = if line { (0, 0) } else { (0, 1) };
        assert_eq!(original.selections.ranges, [range]);
        let payload = if line { "a\t中bcdef\n" } else { "a" };
        let history = || source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap());
        for (written, stale) in [(false, false), (true, true), (true, false)] {
            let before = source.snapshot().unwrap();
            assert_eq!(history(), (0, 0));
            press(&mut core, &keys, "ctrl+x");
            let (_, _, _, map, clips) = settle(&mut core);
            assert_eq!(clips, [payload]);
            keys = map.unwrap();
            let pending = source.snapshot().unwrap();
            let pending_history = history();
            if stale {
                press(&mut core, &keys, "right");
                settle(&mut core);
                assert_ne!(source.snapshot().unwrap().selections, before.selections);
            }
            answer(&mut core, written);
            let (_, _, _, map, clips) = settle(&mut core);
            assert!(clips.is_empty());
            keys = map.unwrap();
            let after = source.snapshot().unwrap();
            eprintln!(
                "line={line} written={written} stale={stale} revision={}/{}/{} pending={pending_history:?} after={:?}",
                before.revision,
                pending.revision,
                after.revision,
                history()
            );
            assert_eq!(
                (pending.revision, pending_history),
                (before.revision, (0, 0))
            );
            assert_eq!(pending.selections, before.selections);
            assert_eq!(pending.rope, before.rope);
            if !written || stale {
                assert_eq!(after.revision, before.revision);
                assert_eq!(after.rope, before.rope);
                assert_eq!(history(), (0, 0));
                if stale {
                    press(&mut core, &keys, "home");
                    keys = settle(&mut core).3.unwrap();
                    if !line {
                        press(&mut core, &keys, "shift+right");
                        keys = settle(&mut core).3.unwrap();
                    }
                    assert_eq!(source.snapshot().unwrap().selections.ranges, [range]);
                }
            } else {
                assert_eq!(after.revision, before.revision + 1);
                assert_eq!(history(), (1, 0));
                assert_eq!(
                    after.rope.to_string(),
                    &before.rope.to_string()[payload.len()..]
                );
                press(&mut core, &keys, "ctrl+z");
                keys = settle(&mut core).3.unwrap();
                assert_eq!(source.snapshot().unwrap().rope, original.rope);
                assert_eq!(history(), (0, 1));
            }
        }
        return;
    }
    if let Some((right, actions)) = seam {
        let reverse = wrap_reverse.unwrap();
        let frame = core.measure(rows).unwrap().frame;
        assert_eq!(frame.size.width, px(80.));
        super::reading_column_tests::inspect(&mut core, move || {
            use nsh_base::editor::{EditorApi, EditorPosition, EditorRange};
            let api = reference.api::<EditorApi>().unwrap();
            let bounds = api.range_bounds(EditorRange::new(
                EditorPosition::new(0, 0),
                EditorPosition::new(1, 6),
            ));
            assert_eq!(
                bounds
                    .iter()
                    .map(|b| b.page_bounds.size.width.0)
                    .collect::<Vec<_>>(),
                [50., 72., 60.]
            );
        });
        let (mut a, mut b) = ((46., 1.), (right, 41.));
        if reverse {
            std::mem::swap(&mut a, &mut b);
        }
        native(&mut core, "texziRectangleBegin", a.0, a.1);
        native(&mut core, "texziRectangleMove", b.0, b.1);
        native(&mut core, "texziRectangleEnd", b.0, b.1);
        let selected = source.snapshot().unwrap();
        assert!(selected.rectangular);
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
        let keys = settle(&mut core).3.unwrap();
        press(&mut core, &keys, "ctrl+c");
        let copied = settle(&mut core).4;
        // Clipboard results are FIFO. Consume Copy before the first Cut.
        answer(&mut core, true);
        settle(&mut core);
        let expected_fills: &[(f32, f32, f32)] = if right == 65. {
            &[(20., 40., 32.), (40., 50., 10.)]
        } else {
            &[(40., 50., 10.)]
        };
        let measure = |core: &Core<ApproxTextEngine>, expected: &[(f32, f32, f32)]| {
            let base = core.measure(rows).unwrap().page;
            let mut painted = fills
                .borrow()
                .iter()
                .map(|&id| {
                    let frame = core.measure(id).unwrap();
                    (
                        frame.page.y.0 - base.y.0,
                        frame.page.x.0 - base.x.0,
                        frame.frame.size.width.0,
                    )
                })
                .collect::<Vec<_>>();
            painted.sort_by(|a, b| a.0.total_cmp(&b.0));
            eprintln!("selection (y,x,width)={painted:?}");
            assert_eq!(painted, expected);
            let mut positions = carets
                .borrow()
                .iter()
                .map(|&id| {
                    let frame = core.measure(id).unwrap();
                    assert_eq!(frame.frame.size, Size::new(px(2.), px(20.)));
                    (frame.page.x.0 - base.x.0 + 1., frame.page.y.0 - base.y.0)
                })
                .collect::<Vec<_>>();
            positions.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
            positions
        };
        if let Some(out) = observed.as_mut() {
            out.push(measure(&core, expected_fills));
        }
        let wide = right > 60.;
        let range = |a, b| if reverse { (b, a) } else { (a, b) };
        let ranges = vec![(2, 2), range(2, if wide { 13 } else { 2 }), range(19, 20)];
        let expected = if wide { "\n👩‍💻\nf" } else { "\n\nf" };
        assert_eq!(selected.selections.ranges, ranges);
        assert_eq!(selected.selections.primary, if reverse { 0 } else { 2 });
        assert_eq!(copied, [expected]);
        let kept = if wide { "" } else { "👩‍💻" };
        let change = |core: &mut Core<ApproxTextEngine>, insert: &str| {
            let count = changes.get() + 1;
            changes.set(count);
            let text = format!("{}{insert}", value.borrow());
            value.replace(text.clone());
            core.input_changed(input, &text, count);
            eprintln!("ChangeText count={count} value={text:?}");
            assert!(core.component_event(
                input,
                EventKind::ChangeText,
                &EventPayload::Text { text, count }
            ));
        };
        let history = || source.inspect(|s, v| s.history_depth(s.view(v).unwrap().doc).unwrap());
        let mut keys = keys;
        for &(action, piece, last) in actions {
            let case = format!("right={right}, reverse={reverse}, action={action}");
            let initial = source.snapshot().unwrap();
            let prior = initial.revision;
            let initial_count = changes.get();
            assert_eq!(history().0, 0, "{case}");
            assert_eq!(initial.selections, selected.selections, "{case}");
            eprintln!(
                "{case} before rev={prior} epoch={} ranges={:?} history={:?} copy={copied:?} sink={:?}",
                initial.view_epoch,
                initial.selections,
                history(),
                value.borrow()
            );
            match action {
                "delete" => press(&mut core, &keys, action),
                "ctrl+x" => {
                    let prior_history = history();
                    let unchanged = || {
                        let current = source.snapshot().unwrap();
                        assert_eq!(current.rope, initial.rope, "{case}");
                        assert_eq!(current.revision, prior, "{case}");
                        assert_eq!(current.view_epoch, initial.view_epoch, "{case}");
                        assert_eq!(current.selections, initial.selections, "{case}");
                        assert!(current.rectangular);
                        assert_eq!(current.wrap_ends, initial.wrap_ends);
                        assert_eq!(history(), prior_history, "{case}");
                    };
                    for written in [false, true] {
                        press(&mut core, &keys, action);
                        let (_, _, _, map, clipboard) = settle(&mut core);
                        keys = map.unwrap();
                        assert_eq!(clipboard, [expected]);
                        unchanged();
                        answer(&mut core, written);
                        if !written {
                            keys = settle(&mut core).3.unwrap();
                            unchanged();
                        }
                    }
                }
                "type" => change(&mut core, "X"),
                "api" => super::reading_column_tests::inspect(&mut core, move || {
                    reference
                        .api::<nsh_base::editor::EditorApi>()
                        .unwrap()
                        .insert("X".into());
                }),
                "ime" => {
                    let composition = |composing, text: &str| {
                        EventPayload::Map(vec![
                            ("composing", PayloadValue::Bool(composing)),
                            ("text", PayloadValue::Str(text.into())),
                        ])
                    };
                    assert!(core.component_event(
                        input,
                        EventKind::CompositionChange,
                        &composition(true, "zhi")
                    ));
                    // Preedit is a composition event, not a committed input change.
                    settle(&mut core);
                    let during = source.snapshot().unwrap();
                    assert_eq!(during.revision, prior);
                    assert_eq!(during.rope, before.rope);
                    assert_eq!(during.selections, selected.selections);
                    change(&mut core, "中");
                    assert!(core.component_event(
                        input,
                        EventKind::CompositionChange,
                        &composition(false, "")
                    ));
                }
                _ => {
                    let payload = match action {
                        "paste" => "A\nB\nC",
                        "equal-lines" => "A\nA\nC",
                        "combining" => "A\n\u{301}\nC",
                        _ => "X",
                    };
                    assert!(core.component_event(
                        input,
                        EventKind::Paste,
                        &EventPayload::Paste(Box::new(nsh_core::PasteEvent::new(payload)))
                    ));
                }
            }
            let (_, _, _, map, clipboard) = settle(&mut core);
            if action == "ctrl+x" {
                assert!(clipboard.is_empty());
            }
            keys = map.unwrap();
            let after = source.snapshot().unwrap();
            let wanted = format!("\ti{piece}{kept}\nabcde{last}");
            let shape_ok = if matches!(action, "paste" | "equal-lines" | "combining") {
                let end = 2 + piece.len();
                let tail = wanted.len();
                after.selections.ranges == [(end, end), (tail, tail)]
                    && after.selections.primary == if reverse { 0 } else { 1 }
            } else {
                true
            };
            eprintln!(
                "{case} after rev={} epoch={} ranges={:?} history={:?} text={:?} clipboard={clipboard:?}",
                after.revision,
                after.view_epoch,
                after.selections,
                history(),
                after.rope.to_string()
            );
            assert_eq!(history(), (1, 0), "{case}");
            assert_eq!(
                changes.get() - initial_count,
                u32::from(matches!(action, "type" | "ime")),
                "{case}"
            );
            assert_eq!(after.rope.to_string(), wanted, "{case}");
            assert!(shape_ok, "{case}: {:?}", after.selections);
            assert_eq!(after.revision, prior + 1, "{case}");
            assert!(!after.rectangular, "{case}");
            press(&mut core, &keys, "ctrl+z");
            keys = settle(&mut core).3.unwrap();
            let restored = source.snapshot().unwrap();
            eprintln!(
                "{case} undo rev={} epoch={} ranges={:?} history={:?} text={:?} sink={:?}",
                restored.revision,
                restored.view_epoch,
                restored.selections,
                history(),
                restored.rope.to_string(),
                value.borrow()
            );
            assert_eq!(restored.revision, after.revision + 1, "{case}");
            assert_eq!(restored.rope, before.rope, "{case}");
            assert!(restored.rectangular, "{case}");
            assert_eq!(restored.selections, selected.selections, "{case}");
            assert_eq!(history(), (0, 1), "{case}");
            if let Some(out) = observed.as_mut() {
                out.push(measure(&core, expected_fills));
            }
        }
        press(&mut core, &keys, "escape");
        settle(&mut core);
        let escaped = source.snapshot().unwrap();
        assert!(!escaped.rectangular);
        assert_eq!(escaped.selections.ranges.len(), 1);
        if let Some(out) = observed {
            super::reading_column_tests::inspect(&mut core, move || {
                use nsh_base::editor::{EditorApi, EditorPosition, EditorSelection};
                reference.api::<EditorApi>().unwrap().set_selections(
                    [(0, 1), (0, 2), (1, 6)]
                        .into_iter()
                        .map(|(line, col)| EditorSelection::caret(EditorPosition::new(line, col)))
                        .collect(),
                );
            });
            settle(&mut core);
            let ordinary = source.snapshot().unwrap();
            assert!(!ordinary.rectangular);
            assert_eq!(ordinary.selections.ranges, [(1, 1), (2, 2), (20, 20)]);
            out.push(measure(&core, &[]));
            let peer = {
                let source = source.clone();
                super::reading_column_tests::inspect(&mut core, move || {
                    source.sibling_source().unwrap()
                })
            };
            // A linear selection still covers the continuation indentation.
            super::reading_column_tests::inspect(&mut core, move || {
                use nsh_base::editor::{EditorApi, EditorPosition, EditorSelection};
                reference
                    .api::<EditorApi>()
                    .unwrap()
                    .set_selections(vec![EditorSelection::new(
                        EditorPosition::new(0, 0),
                        EditorPosition::new(0, 7),
                    )]);
            });
            settle(&mut core);
            assert!(!source.snapshot().unwrap().rectangular);
            assert_eq!(
                measure(&core, &[(0., 0., 60.), (20., 0., 72.)]),
                [(72., 20.)]
            );
            // Identical bytes and primary, but opposite sides of one wrap.
            // Also exercise a nonempty row whose far endpoint is the seam.
            for (y, left, end, start, point) in [
                (1., 46., 55.5, 2, (50., 0.)),
                (21., 46., 50., 2, (40., 20.)),
                (1., 0., 55.5, 0, (if reverse { 0. } else { 50. }, 0.)),
            ] {
                let prior = source.snapshot().unwrap();
                let other = peer.snapshot().unwrap();
                let depth = history();
                let (from, to) = if reverse { (end, left) } else { (left, end) };
                native(&mut core, "texziRectangleBegin", from, y);
                native(&mut core, "texziRectangleMove", to, y);
                native(&mut core, "texziRectangleEnd", to, y);
                settle(&mut core);
                let selected = source.snapshot().unwrap();
                assert_eq!(selected.revision, prior.revision);
                assert_eq!(history(), depth);
                let other_after = peer.snapshot().unwrap();
                assert_eq!(other_after.view_epoch, other.view_epoch);
                assert_eq!(other_after.selections, other.selections);
                assert_eq!(other_after.wrap_ends, other.wrap_ends);
                if y == 21. {
                    assert_eq!(selected.selections, prior.selections);
                    assert_eq!(prior.wrap_ends, [true]);
                    assert_eq!(selected.view_epoch, prior.view_epoch + 1);
                }
                let check = |core: &Core<ApproxTextEngine>| {
                    let snapshot = source.snapshot().unwrap();
                    assert!(snapshot.rectangular);
                    assert_eq!(snapshot.rope, before.rope);
                    assert_eq!(snapshot.selections.ranges, [range(start, 2)]);
                    assert_eq!(snapshot.wrap_ends, [y == 1.]);
                    let painted = measure(core, if start == 0 { &[(0., 0., 50.)] } else { &[] });
                    let sink = core.measure(input).unwrap().page;
                    let base = core.measure(rows).unwrap().page;
                    let anchor = (sink.x.0 - base.x.0, sink.y.0 - base.y.0);
                    eprintln!(
                        "single y={y} range={:?} painted={painted:?} input={anchor:?}",
                        snapshot.selections.ranges
                    );
                    assert_eq!(painted, [point]);
                    assert_eq!(anchor, point);
                };
                check(&core);
                change(&mut core, "X");
                let keys = settle(&mut core).3.unwrap();
                assert_eq!(history(), (1, 0));
                press(&mut core, &keys, "ctrl+z");
                settle(&mut core);
                assert_eq!(history(), (0, 1));
                check(&core);
            }
            // The selected last line now wraps after d. No extra cell at the seam.
            native(&mut core, "texziRectangleBegin", 0., 41.);
            native(&mut core, "texziRectangleMove", 62., 41.);
            native(&mut core, "texziRectangleEnd", 62., 41.);
            settle(&mut core);
            assert_eq!(measure(&core, &[(40., 0., 60.)]), [(60., 40.)]);
            core.set_viewport(Size::new(px(49.), px(120.)));
            settle(&mut core);
            assert_eq!(core.measure(rows).unwrap().frame.size.width, px(45.));
            let resized = source.snapshot().unwrap();
            assert!(resized.rectangular);
            assert_eq!(resized.selections.ranges, [(14, 20)]);
            assert_eq!(
                measure(&core, &[(40., 0., 40.), (60., 0., 20.)]),
                [(20., 60.)]
            );
        }
        return;
    }
    if let Some(reverse) = wrap_reverse {
        use nsh_base::editor::{EditorApi, EditorPosition, EditorRange};
        let (end, x) = super::reading_column_tests::inspect(&mut core, move || {
            let api = reference.api::<EditorApi>().unwrap();
            let start = EditorPosition::new(0, 0);
            let span = |col| api.range_bounds(EditorRange::new(start, EditorPosition::new(0, col)));
            let end = (1..63)
                .find(|&col| span(col).len() > 1)
                .expect("actual wrap")
                - 1;
            let first = span(end);
            assert_eq!(first.len(), 1);
            (
                end as usize,
                first[0].page_bounds.origin.x.0 + first[0].page_bounds.size.width.0 - origin.x.0
                    + 1.0,
            )
        });
        let raw = before.rope.to_string();
        let byte = raw.char_indices().nth(end).unwrap().0;
        let (from, to) = if reverse { (x, 0.0) } else { (0.0, x) };
        native(&mut core, "texziRectangleBegin", from, 12.0);
        native(&mut core, "texziRectangleMove", to, 12.0);
        native(&mut core, "texziRectangleEnd", to, 12.0);
        let sel = source.snapshot().unwrap();
        assert!(sel.rectangular);
        assert_eq!(
            sel.selections.ranges,
            vec![if reverse { (byte, 0) } else { (0, byte) }]
        );
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
        let keys = settle(&mut core).3.unwrap();
        press(&mut core, &keys, "ctrl+c");
        assert_eq!(settle(&mut core).4, [raw[..byte].to_string()]);
        press(&mut core, &keys, "delete");
        let keys = settle(&mut core).3.unwrap();
        assert_eq!(source.snapshot().unwrap().rope.to_string(), raw[byte..]);
        press(&mut core, &keys, "ctrl+z");
        settle(&mut core);
        let restored = source.snapshot().unwrap();
        assert_eq!(restored.rope, before.rope);
        assert_eq!(restored.selections, sel.selections);
        return;
    }
    native(&mut core, "texziRectangleBegin", 50.0, 60.0);
    native(&mut core, "texziRectangleMove", 18.0, 37.0);
    let first = source.snapshot().unwrap();
    assert!(first.view_epoch > before.view_epoch);
    native(&mut core, "texziRectangleEnd", 18.0, 13.0);
    let selected = source.snapshot().unwrap();
    assert!(selected.view_epoch > first.view_epoch);
    assert_eq!(selected.revision, before.revision);
    assert_eq!(selected.selections.primary, 0);
    assert_eq!(selected.selections.ranges.len(), 3);
    assert_eq!(selected.selections.ranges[1], (12, 12));
    for &(anchor, head) in [selected.selections.ranges[0], selected.selections.ranges[2]].iter() {
        assert!(anchor > head, "the input was dragged to the left");
    }
    assert!(selected.rectangular);

    // Route the three-row selection through the mounted editor's keymap and
    // its real external Store, without attaching a system clipboard.
    assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
    let mut shortened = before.rope.to_string();
    let mut copied = Vec::new();
    for &(anchor, head) in &selected.selections.ranges {
        let range = anchor.min(head)..anchor.max(head);
        copied.push(before.rope.byte_slice(range).to_string());
    }
    assert!(copied[1].is_empty());
    for &(anchor, head) in selected.selections.ranges.iter().rev() {
        shortened.replace_range(anchor.min(head)..anchor.max(head), "");
    }
    assert!(shortened.contains("\nx\n"));

    let keys = settle(&mut core).3.expect("focused editor keymap");
    press(&mut core, &keys, "delete");
    let keys = settle(&mut core).3.unwrap();
    let deleted = source.snapshot().unwrap();
    assert_eq!(deleted.rope.to_string(), shortened);
    assert!(!deleted.rectangular);
    press(&mut core, &keys, "ctrl+z");
    let keys = settle(&mut core).3.unwrap();
    let restored = source.snapshot().unwrap();
    assert_eq!(restored.rope, before.rope);
    assert_eq!(restored.selections, selected.selections);
    assert!(restored.rectangular);
    press(&mut core, &keys, "ctrl+c");
    assert_eq!(settle(&mut core).4, [copied.join("\n")]);
    press(&mut core, &keys, "delete");
    let keys = settle(&mut core).3.unwrap();
    assert_eq!(source.snapshot().unwrap().rope.to_string(), shortened);
    press(&mut core, &keys, "ctrl+z");
    let keys = settle(&mut core).3.unwrap();
    press(&mut core, &keys, "escape");
    settle(&mut core);
    let escaped = source.snapshot().unwrap();
    assert_eq!(escaped.rope, before.rope);
    assert_eq!(escaped.selections.ranges.len(), 1);
    assert!(!escaped.rectangular);

    native(&mut core, "texziRectangleBegin", 18.0, 13.0);
    native(&mut core, "texziRectangleMove", 270.0, 145.0);
    settle(&mut core);
    clock.advance_to(now() + Duration::from_millis(16));
    let (_, scrolls, ..) = settle(&mut core);
    assert!(scrolls.iter().any(|(x, _)| x.0 > 0.0), "{scrolls:?}");
    assert!(scrolls.iter().any(|(_, y)| y.0 > 0.0), "{scrolls:?}");
    native(&mut core, "texziRectangleEnd", 270.0, 145.0);
    settle(&mut core);
    let released = source.snapshot().unwrap();
    clock.advance_to(now() + Duration::from_millis(16));
    assert!(settle(&mut core).1.is_empty());
    assert_eq!(source.snapshot().unwrap().selections, released.selections);
    assert_eq!(released.revision, escaped.revision);
}

struct GuardedEditorFixture<C>(PhantomData<C>);

impl<C: Component<Props = ()>> Component for GuardedEditorFixture<C> {
    type Props = ();
    type Event = NoEvent;

    fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
        view().size_full().child(catch_error(
            || C::element(()),
            |error, _| text(format!("{RETAINED_EDITOR_ERROR}{error}")),
        ))
    }
}

fn commit_editor_fixture(
    core: &mut Core<ApproxTextEngine>,
    inputs: &mut BTreeSet<NodeId>,
) -> Option<MountBatch> {
    core.run_component_tasks();
    let batch = core.commit()?;
    for item in &batch.items {
        match item {
            MountItem::Text { text, .. } => {
                let visible = text.visible_text();
                assert!(!visible.starts_with(RETAINED_EDITOR_ERROR), "{visible}");
            }
            // This is the mounted source editor's keyboard sink, not its
            // surrounding paper, labels, or status bar.
            MountItem::Input { id, config } if config.multiline && config.caret_hidden => {
                inputs.insert(*id);
            }
            MountItem::Delete { id } => {
                inputs.remove(id);
            }
            _ => {}
        }
    }
    Some(batch)
}

#[component]
fn SettingsRoutingFixture() -> impl IntoElement {
    let shell = super::Shell::new();
    let original = NativeView::fixture("abc");
    let original_path = std::path::PathBuf::from(r"C:\texzi-test\existing.txt");
    shell.add(original.clone(), Some(original_path.clone()));
    let original_id = shell.active.get();
    let before = original.snapshot().unwrap();
    original
        .edit(
            before.revision,
            before.view_epoch,
            vec![(3..3, "!".into())],
            ExternalSelections {
                ranges: vec![(1, 3)],
                primary: 0,
            },
            ExternalEditKind::Typing,
        )
        .unwrap();
    let after = original.snapshot().unwrap();
    shell.split_editor(false);
    shell.show_settings();
    shell.run("texzi.group.joinAll");
    shell.run("texzi.find.open");
    assert!(shell.split.get().is_some());
    assert!(shell.second_active.get());
    assert!(shell.panel.get().is_empty());
    shell.dismiss_settings(true);
    assert!(shell.second_active.get());
    shell.show_settings();
    shell.open_canonical_file(original_path).unwrap();
    assert!(!shell.settings_active());
    assert_eq!(shell.current().unwrap().id, original_id);
    assert!(original.is_dirty().unwrap());
    let returned = original.snapshot().unwrap();
    assert_eq!(returned.revision, after.revision);
    assert_eq!(returned.selections, after.selections);
    shell.show_settings();
    shell.focus_group(2);
    assert!(!shell.settings_active());
    assert!(shell.second_active.get());
    shell.show_settings();
    shell.run("texzi.tab.previous");
    assert_eq!(shell.current().unwrap().id, original_id);
    shell.close_tab(1);
    shell.show_settings();
    shell.run("texzi.tab.reopenClosed");
    assert_eq!(shell.current().unwrap().id, 1);
    assert!(
        shell
            .settings
            .apply(super::settings::MARKDOWN_VIEW, None, Some("source".into()))
    );
    shell.add(
        NativeView::fixture("# Source"),
        Some(r"C:\texzi-test\source.md".into()),
    );
    let source = shell.current().unwrap();
    assert!(!source.displayed_rich());
    let mid_sized_markdown = std::path::Path::new("notes.md");
    assert!(!shell.initial_markdown_rich(Some(mid_sized_markdown), super::LARGE_BYTES, None));
    assert!(shell.initial_markdown_rich(Some(mid_sized_markdown), super::LARGE_BYTES, Some(true)));
    assert!(!shell.initial_markdown_rich(
        Some(mid_sized_markdown),
        super::large_file::SOURCE_ONLY_BYTES + 1,
        Some(true)
    ));
    assert!(
        shell
            .settings
            .apply(super::settings::MARKDOWN_VIEW, None, Some("wysiwyg".into()))
    );
    assert!(!source.displayed_rich());
    assert!(!shell.initial_markdown_rich(
        Some(mid_sized_markdown),
        super::LARGE_BYTES,
        Some(false)
    ));
    shell.add(
        NativeView::fixture("# Rich"),
        Some(r"C:\texzi-test\rich.md".into()),
    );
    assert!(shell.current().unwrap().displayed_rich());

    shell.add(
        NativeView::fixture("let n = 4;"),
        Some(r"C:\texzi-test\example.rs".into()),
    );
    let code = shell.current().unwrap();
    assert!(!shell.source_wrap(&code));
    assert!(shell.source_wrap(&source));
    assert!(
        shell
            .settings
            .apply(super::settings::WRAP_CODE, None, Some("on".into()))
    );
    assert!(shell.source_wrap(&code));
    code.wrap.set(Some(false));
    assert!(!shell.source_wrap(&code));
    assert_eq!(shell.tab_size(&code), 4);
    code.tab_size.set(Some(8));
    assert_eq!(shell.tab_size(&code), 8);
    assert_eq!(shell.tab_size(&source), 4);
    code.tab_size.set(None);
    assert_eq!(shell.tab_size(&code), 4);
    super::render_shell(shell)
}

#[test]
fn document_navigation_leaves_settings_without_mutating_retained_editors() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let mut core = Core::new(
        ApproxTextEngine,
        Size {
            width: px(800.0),
            height: px(600.0),
        },
    );
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    core.set_environment(environment);
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<GuardedEditorFixture<SettingsRoutingFixture>>(
        || (),
    ));
    let mut inputs = BTreeSet::new();
    let mut bodies = std::collections::BTreeMap::new();
    for _ in 0..4 {
        if let Some(batch) = commit_editor_fixture(&mut core, &mut inputs) {
            for item in batch.items {
                if let MountItem::ViewProps { id, props } = item {
                    if let Some(value) = props.accessibility.value.and_then(|value| value.text) {
                        bodies.insert(id, value);
                    } else {
                        bodies.remove(&id);
                    }
                }
            }
        }
    }
    let mounted_bodies: Vec<_> = inputs.iter().filter_map(|id| bodies.get(id)).collect();
    assert_eq!(
        mounted_bodies
            .iter()
            .filter(|body| body.as_ref() == "let n = 4;")
            .count(),
        1,
        "the active Rust source editor must expose its text, got {mounted_bodies:?}"
    );
}

thread_local! {
    static SPLIT_NOTICE_SHELL: RefCell<Option<Rc<super::Shell>>> = const { RefCell::new(None) };
}

#[component]
fn SplitNoticeFixture() -> impl IntoElement {
    let shell = super::Shell::new();
    let source = NativeView::fixture("one\ntwo\n");
    let path = std::path::PathBuf::from(r"C:\texzi-test\split-notice.txt");
    let doc = shell.add_with_mode(source.clone(), Some(path.clone()), Some(false));
    shell.record_save(&doc, &path, Some(0), false);
    assert!(
        source
            .convert_line_endings(texzi_document::Eol::CrLf)
            .unwrap()
    );
    SPLIT_NOTICE_SHELL.set(Some(shell));
    view()
}

#[test]
fn same_document_split_notice_ends_with_its_group_without_disturbing_saved_state() {
    const LATER_NOTICE: &str = "另一项操作未能保存";
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.0), px(600.0)));
    core.set_environment(Environment {
        os: Os::Windows,
        ..Default::default()
    });
    core.mount_root(&Root::new::<SplitNoticeFixture>(|| ()));
    core.run_component_tasks();
    let _ = core.commit();
    let shell = SPLIT_NOTICE_SHELL.take().unwrap();

    fn step<R: 'static>(
        core: &mut Core<ApproxTextEngine>,
        shell: &Rc<super::Shell>,
        action: impl FnOnce(&Rc<super::Shell>) -> R + 'static,
    ) -> R {
        let shell = shell.clone();
        let action = RefCell::new(Some(action));
        let result = Rc::new(RefCell::new(None));
        let output = result.clone();
        core.apply(Op::Rust(RustOp {
            call: 81_038,
            run: RustCall::Op(Box::new(move |_| {
                *output.borrow_mut() = Some(action.borrow_mut().take().unwrap()(&shell));
                Ok(Box::new(()) as Box<dyn ToJs>)
            })),
        }))
        .unwrap();
        core.run_component_tasks();
        let _ = core.commit();
        result.take().expect("split fixture action completed")
    }

    for route in 0..4 {
        let split_notice = step(&mut core, &shell, move |shell| {
            let first = shell.primary().unwrap();
            first.source.go_to_line_column(1, 2).unwrap();
            shell.split_editor(false);
            let split_notice = super::workbench_status(shell).0;
            let second = shell.split.get().unwrap();
            second.source.go_to_line_column(2, 2).unwrap();
            match route {
                0 => shell.split.set(None),
                1 => shell.leave_second_group(),
                2 => shell.close_tab(first.id),
                _ => {
                    shell.leave_second_group();
                    shell.notice.set(LATER_NOTICE.into());
                }
            }
            split_notice
        });
        assert!(split_notice.starts_with("同一文档已拆分"));
        let (single, doc_id, primary, position, receipt, status, notice) =
            step(&mut core, &shell, |shell| {
                let current = shell.current().unwrap();
                (
                    shell.split.get().is_none(),
                    current.id,
                    super::save_status::state_label(&current),
                    current.source.cursor_status(),
                    shell.last_save_receipt.get().unwrap(),
                    super::workbench_status(shell).0,
                    shell.notice.get(),
                )
            });
        assert!(single);
        assert_eq!(primary, "未保存");
        assert_eq!(
            position.as_deref(),
            Some(if route == 2 {
                "行 2，列 2"
            } else {
                "行 1，列 2"
            })
        );
        assert_eq!(receipt.doc_id, doc_id);
        assert_eq!(receipt.saved_revision, Some(0));
        assert_eq!(
            receipt.saved_path,
            std::path::Path::new(r"C:\texzi-test\split-notice.txt")
        );
        let expected_notice = if route == 3 { LATER_NOTICE } else { "" };
        assert_eq!(status, expected_notice);
        assert_eq!(notice, expected_notice);
    }
}

#[component]
fn LargeImportStatusFixture() -> impl IntoElement {
    use texzi_document::{
        Eol,
        files::{Encoding, Format},
    };

    let shell = super::Shell::new();
    assert_eq!(
        shell.compact_menu(),
        nsh_core::element::window().width.0 < crate::origami::metric("compactBelow")
    );
    // Only the recorded disk baseline needs to cross A13's boundary. Keep the
    // live text small so the fixture exercises status and group routing only.
    let source = NativeView::recover_file(
        Arc::from("# Large fixture\n"),
        Format {
            encoding: Encoding::Utf8,
            bom: false,
        },
        Eol::Lf,
        Some(Arc::from(vec![
            b'x';
            super::large_file::SOURCE_ONLY_BYTES as usize
                + 1
        ])),
        None,
    )
    .unwrap();
    let large = shell.add_with_mode(source, Some(r"C:\texzi-test\large.md".into()), Some(false));
    large.import_complete.set(true);
    shell.request_mode(large.clone(), true);
    assert!(!large.displayed_rich());
    assert!(large.pending_mode.get().is_none());
    assert!(shell.notice.get().is_empty());

    let assert_large = || {
        let current = shell.current().unwrap();
        assert_eq!(current.id, large.id);
        assert!(current.import_complete.get());
        assert!(current.source_wrap_limited());
        assert_eq!(current.source_syntax(), "plaintext");
        let (feedback, _) = super::workbench_status(&shell);
        if shell.compact_menu() {
            assert!(feedback.contains(super::LARGE_SOURCE_NO_HIGHLIGHT));
            assert!(feedback.contains(super::LARGE_SOURCE_NO_WRAP));
        } else {
            assert!(feedback.contains(super::LARGE_IMPORT_COMPLETE));
        }
    };
    assert_large();
    shell.mount_split(&large, false).unwrap();
    shell.focus_group(2);
    assert_large();
    shell.focus_group(1);
    assert_large();

    let small = shell.add_with_mode(
        NativeView::fixture("# Small fixture\n"),
        Some(r"C:\texzi-test\small.md".into()),
        Some(false),
    );
    let assert_small = || {
        let current = shell.current().unwrap();
        assert_eq!(current.id, small.id);
        assert!(!current.source_wrap_limited());
        assert_eq!(current.source_syntax(), "markdown");
        let (feedback, _) = super::workbench_status(&shell);
        assert!(!feedback.contains("大文件"));
        assert!(!feedback.contains("语法高亮"));
    };
    assert_small();
    shell.focus_group(2);
    assert_large();
    shell.focus_group(1);
    assert_small();
    shell.activate_primary(large.id);
    assert_large();
    shell.notice.set("保存失败 · 目标只读".into());
    shell.activate_primary(small.id);
    assert_small();
    assert!(
        super::workbench_status(&shell)
            .0
            .contains("保存失败 · 目标只读")
    );
    super::render_shell(shell)
}

#[test]
fn large_import_status_follows_the_active_document_in_wide_and_compact_groups() {
    use nsh_core::{
        desktop::{WindowMode, WindowPlacement, WindowState},
        geometry::{Bounds, point},
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    for width in [880.0, 333.0] {
        let size = Size {
            width: px(width),
            height: px(600.0),
        };
        let bounds = Bounds {
            origin: point(px(0.0), px(0.0)),
            size,
        };
        let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        window.focused = true;
        window.visible = true;
        let mut environment = Environment::default();
        environment.os = Os::Windows;
        environment.window = size;
        environment.window_state = Some(window);
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(environment);
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<GuardedEditorFixture<LargeImportStatusFixture>>(|| ()));
        let mut inputs = BTreeSet::new();
        for _ in 0..4 {
            commit_editor_fixture(&mut core, &mut inputs);
        }
        assert_eq!(
            inputs.len(),
            2,
            "both source editors must mount at {width} DIP"
        );
    }
}

#[test]
fn compact_title_keeps_the_quick_search_input_below_the_system_controls() {
    use super::spotlight::{CARD_ID, SCRIM_ID};
    use nsh_core::{
        desktop::{WindowMode, WindowPlacement, WindowState},
        geometry::{Bounds, point},
    };
    let size = Size {
        width: px(321.0),
        height: px(600.0),
    };
    let bounds = Bounds {
        origin: point(px(0.0), px(0.0)),
        size,
    };
    let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
    window.focused = true;
    window.visible = true;
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    environment.window = size;
    environment.title_bar.top = px(38.0);
    environment.title_bar.right = px(138.0);
    environment.window_state = Some(window);
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(environment);
    core.mount_root(&Root::new::<SavePickerFixture>(|| ()));
    let title_menu = Cell::new(None);
    let workspace_menu = Cell::new(None);
    let sidebar = Cell::new(None);
    let card = Cell::new(None);
    let scrim = Cell::new(None);
    let search_nodes = |core: &mut Core<ApproxTextEngine>| {
        let mut nodes = Vec::new();
        for _ in 0..5 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::ViewProps { id, props } = item {
                        match props.test_id.as_deref() {
                            Some(CARD_ID) => card.set(Some(id)),
                            Some(SCRIM_ID) => scrim.set(Some(id)),
                            _ => {}
                        }
                        match props.accessibility.label.as_deref() {
                            Some(super::SPOTLIGHT_LABEL) if !nodes.contains(&id) => nodes.push(id),
                            Some("菜单") => title_menu.set(Some(id)),
                            Some("工作区菜单") => workspace_menu.set(Some(id)),
                            Some("展开侧边栏") => sidebar.set(Some(id)),
                            _ => {}
                        }
                    }
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    nsh_core::element::JsEvent::LayoutListener {
                        host,
                        id,
                        listener,
                        frame,
                    } => {
                        core.component_layout(host, id, &listener, frame);
                    }
                    nsh_core::element::JsEvent::Event(id, EventKind::Layout, payload) => {
                        core.component_event(id, EventKind::Layout, &payload);
                    }
                    _ => {}
                }
            }
        }
        nodes
    };
    let nodes = search_nodes(&mut core);
    assert_eq!(nodes.len(), 1);
    let trigger = nodes[0];
    let button = core.measure(trigger).unwrap();
    let workspace = core.measure(workspace_menu.get().unwrap()).unwrap();
    let sidebar = core.measure(sidebar.get().unwrap()).unwrap();
    assert_eq!(button.frame.size.width, px(30.0));
    assert_eq!(button.frame.size.height, px(30.0));
    assert_eq!(workspace.page.x + workspace.frame.size.width, button.page.x);
    assert_eq!(button.page.x + button.frame.size.width, sidebar.page.x);
    assert!(button.page.x.0 + button.frame.size.width.0 < 321.0 - 138.0);
    assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
    let nodes = search_nodes(&mut core);
    let (input_id, input) = nodes
        .into_iter()
        .filter_map(|id| core.measure(id).map(|rect| (id, rect)))
        .find(|(_, measure)| measure.page.y.0 >= 38.0)
        .expect("quick input below the title");
    let card_box = core.measure(card.get().unwrap()).unwrap();
    assert_eq!(card_box.page.x, px(14.0));
    assert_eq!(card_box.frame.size.width, px(293.0));
    assert!(input.frame.size.width.0 >= card_box.frame.size.width.0 - 40.0);
    assert!(input.page.x.0 > card_box.page.x.0);
    assert!(input.page.x.0 + input.frame.size.width.0 < 321.0 - 14.0);
    assert!(core.presses_on_native(input_id, input.page).is_empty());

    let at_trigger = point(button.page.x + px(3.0), button.page.y + px(3.0));
    assert!(core.presses_on_native(trigger, at_trigger).is_empty());
    search_nodes(&mut core);
    assert!(
        core.measure(input_id).is_some(),
        "trigger waits for release"
    );
    assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
    search_nodes(&mut core);
    assert!(core.measure(input_id).is_none(), "trigger closes once");

    assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
    let reopened = search_nodes(&mut core)
        .into_iter()
        .find(|&id| id != trigger)
        .expect("the trigger reopens Spotlight");
    let scrim_id = scrim.get().unwrap();
    let scrim_box = core.measure(scrim_id).unwrap();
    assert_eq!(scrim_box.page, point(px(0.0), px(0.0)));
    assert_eq!(scrim_box.frame.size, size);
    assert!(core.component_event(scrim_id, EventKind::Press, &EventPayload::None));
    search_nodes(&mut core);
    assert!(
        core.measure(reopened).is_none(),
        "pressing the scrim closed Spotlight"
    );

    assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
    let input = search_nodes(&mut core)
        .into_iter()
        .find(|&id| id != trigger)
        .expect("Spotlight reopens before a title-menu press");
    let menu = title_menu.get().unwrap();
    let frame = core.measure(menu).unwrap();
    let at_menu = point(frame.page.x + px(3.0), frame.page.y + px(3.0));
    assert!(core.presses_on_native(menu, at_menu).is_empty());
    search_nodes(&mut core);
    assert!(core.measure(input).is_some());
    assert!(core.component_event(menu, EventKind::Press, &EventPayload::None));
    search_nodes(&mut core);
    assert!(core.measure(input).is_none());
}

thread_local! {
    static SPOTLIGHT_TEST_FOLDER: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
}

#[component]
fn SpotlightSettingsFixture() -> impl IntoElement {
    let shell = super::Shell::new();
    if let Some(root) = SPOTLIGHT_TEST_FOLDER.with(|slot| slot.borrow_mut().take()) {
        shell.open_folder(&root);
    }
    shell.add_with_mode(
        NativeView::fixture("原始正文"),
        Some(r"C:\texzi-test\主题记录.txt".into()),
        Some(false),
    );
    super::render_shell(shell)
}

#[test]
fn spotlight_search_keeps_result_domains_distinct_and_opens_the_actual_setting() {
    use std::{
        fs, thread,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let workspace = std::env::temp_dir().join(format!("texzi-spotlight-{nonce}"));
    fs::create_dir(&workspace).unwrap();
    fs::create_dir(workspace.join("nested")).unwrap();
    let unopened = "nested/spotlight-disk-only-0625.txt";
    let disk_body = "SPOTLIGHT-WORKSPACE-BODY-0625";
    fs::write(workspace.join(unopened), disk_body).unwrap();
    SPOTLIGHT_TEST_FOLDER.with(|slot| *slot.borrow_mut() = Some(workspace.clone()));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let size = Size::new(px(800.0), px(640.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_task_runtime(runtime.handle().clone());
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    environment.window = size;
    core.set_environment(environment);
    core.mount_root(&Root::new::<SpotlightSettingsFixture>(|| ()));

    let mut labels = std::collections::BTreeMap::new();
    let mut drain = |core: &mut Core<ApproxTextEngine>| {
        for _ in 0..6 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props } => {
                            if let Some(label) = props.accessibility.label {
                                labels.insert(id, label.to_string());
                            }
                        }
                        MountItem::AccessibilityLabel { id, label } => {
                            if let Some(label) = label {
                                labels.insert(id, label.to_string());
                            } else {
                                labels.remove(&id);
                            }
                        }
                        MountItem::Text { id, text, .. } => {
                            labels.insert(id, text.visible_text().into_owned());
                        }
                        _ => {}
                    }
                }
            }
        }
        labels.retain(|id, _| core.measure(*id).is_some());
        labels.clone()
    };
    let labelled = |labels: &std::collections::BTreeMap<NodeId, String>, text: &str| {
        labels
            .iter()
            .find_map(|(id, label)| (label == text).then_some(*id))
    };
    let trigger = labelled(&drain(&mut core), super::SPOTLIGHT_LABEL).unwrap();
    assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
    let input = drain(&mut core)
        .into_iter()
        .find_map(|(id, label)| (id != trigger && label == super::SPOTLIGHT_LABEL).then_some(id))
        .unwrap();
    assert_ne!(trigger, input);
    assert!(core.component_event(
        input,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "主题".into(),
            count: 1,
        }
    ));
    let results = drain(&mut core);
    assert!(labelled(&results, "主题记录.txt").is_some(), "{results:?}");
    assert!(labelled(&results, "浅色主题").is_some(), "{results:?}");
    let setting = labelled(&results, "主题 · appearance.theme").expect("supported theme setting");
    assert!(core.component_event(setting, EventKind::Press, &EventPayload::None));
    let settings = drain(&mut core);
    assert!(labelled(&settings, "搜索设置").is_some());
    assert!(labelled(&settings, "主题").is_some());
    assert!(labelled(&settings, "跟随系统").is_some());
    assert!(labelled(&settings, "柔光缎带").is_none());
    assert!(labelled(&settings, "重置字体大小").is_none());
    assert!(labelled(&settings, "1 项匹配").is_some());
    let search = labelled(&settings, "搜索设置").unwrap();
    assert!(core.component_event(
        search,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "无任何匹配值".into(),
            count: 1,
        }
    ));
    let no_match = drain(&mut core);
    assert!(labelled(&no_match, "0 项匹配").is_some(), "{no_match:?}");

    let trigger = labelled(&no_match, super::SPOTLIGHT_LABEL).unwrap();
    assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
    let input = drain(&mut core)
        .into_iter()
        .find_map(|(id, label)| (id != trigger && label == super::SPOTLIGHT_LABEL).then_some(id))
        .unwrap();
    assert!(core.component_event(
        input,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "spotlight-disk-only-0625".into(),
            count: 1,
        }
    ));
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = loop {
        let results = drain(&mut core);
        if let Some(result) = labelled(&results, unopened) {
            assert!(labelled(&results, "1 项结果").is_some(), "{results:?}");
            assert!(labelled(&results, "Tab / Shift+Tab 切换范围").is_some());
            assert!(!results.values().any(|label| label.starts_with("扫描结束")));
            break result;
        }
        assert!(Instant::now() < deadline, "{results:?}");
        thread::sleep(Duration::from_millis(10));
    };
    assert!(core.component_event(result, EventKind::Press, &EventPayload::None));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let editor = drain(&mut core);
        if labelled(&editor, disk_body).is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "{editor:?}");
        thread::sleep(Duration::from_millis(10));
    }
    drop(core);
    fs::remove_file(workspace.join(unopened)).unwrap();
    fs::remove_dir(workspace.join("nested")).unwrap();
    fs::remove_dir(workspace).unwrap();
}

#[component]
fn DualMarkdownGlassFixture() -> impl IntoElement {
    let shell = super::Shell::new();
    shell.add_with_mode(
        NativeView::fixture("# Second group"),
        Some(r"C:\texzi-test\second.md".into()),
        Some(true),
    );
    shell.split_editor(false);
    shell.split.get().unwrap().gate.to_rich();
    shell.add_with_mode(
        NativeView::fixture("# First group"),
        Some(r"C:\texzi-test\first.md".into()),
        Some(true),
    );
    let first = shell.primary().unwrap();
    let second = shell.split.get().unwrap();
    assert_ne!(first.id, second.id);
    assert!(first.displayed_rich() && second.displayed_rich());
    assert!(shell.mode_glass_allowed());
    shell.open_spotlight(super::QuickScope::All);
    assert!(!shell.mode_glass_allowed());
    shell.close_panel();
    assert!(shell.mode_glass_allowed());
    shell.run("texzi.find.open");
    assert!(super::find_panel::is_open(&shell.panel.get()));
    assert!(!shell.mode_glass_allowed());
    shell.close_panel();
    assert!(shell.mode_glass_allowed());
    super::render_shell(shell)
}

#[test]
fn spotlight_and_find_have_material_priority_over_both_mounted_mode_buttons() {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(960.0), px(640.0)));
    core.set_environment(Environment {
        os: Os::Windows,
        ..Default::default()
    });
    core.mount_root(&Root::new::<DualMarkdownGlassFixture>(|| ()));
    let mut ids = std::collections::BTreeSet::new();
    for _ in 0..5 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                if let MountItem::ViewProps { id, props } = item
                    && props.accessibility.label.as_deref() == Some("切换到纯文本")
                {
                    ids.insert(id);
                }
            }
        }
    }
    let mut bounds: Vec<_> = ids.into_iter().filter_map(|id| core.measure(id)).collect();
    bounds.sort_by(|a, b| a.page.x.0.total_cmp(&b.page.x.0));
    assert_eq!(bounds.len(), 2);
    assert!(bounds[0].page.x + bounds[0].frame.size.width < bounds[1].page.x);
}

#[component]
fn ZenReadingColumnFixture() -> impl IntoElement {
    let shell = super::Shell::new();
    shell.add_with_mode(
        NativeView::fixture(""),
        Some("zen-column.md".into()),
        Some(false),
    );
    let toggle = shell.clone();
    let escape = shell.clone();
    view()
        .size_full()
        .child(
            nsh_base::button()
                .test_id("test.toggle-zen")
                .on_press(move |_: &()| toggle.run("texzi.view.toggleZen")),
        )
        .child(
            nsh_base::button()
                .test_id("test.zen-escape")
                .on_press(move |_: &()| escape.handle_escape()),
        )
        .child(super::render_shell(shell))
}

#[test]
fn zen_measured_column_reuses_the_editor_and_fits_a_narrow_window() {
    use nsh_core::{
        desktop::{WindowMode, WindowPlacement, WindowState},
        geometry::{Bounds, point},
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    for width in [1316.0, 333.0] {
        let size = Size::new(px(width), px(600.0));
        let bounds = Bounds {
            origin: point(px(0.0), px(0.0)),
            size,
        };
        let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        window.focused = true;
        let mut environment = Environment::default();
        environment.os = Os::Windows;
        environment.window = size;
        environment.title_bar.right = px(138.0);
        environment.window_state = Some(window);
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(environment);
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<GuardedEditorFixture<ZenReadingColumnFixture>>(
            || (),
        ));
        let trigger = Cell::new(None);
        let escape = Cell::new(None);
        let column = Cell::new(None);
        let pump = |core: &mut Core<ApproxTextEngine>,
                    modes: &mut Vec<NodeId>,
                    inputs: &mut BTreeSet<NodeId>| {
            let mut count = None;
            for _ in 0..4 {
                if let Some(batch) = commit_editor_fixture(core, inputs) {
                    for item in batch.items {
                        match item {
                            MountItem::ViewProps { id, props } => match props.test_id.as_deref() {
                                Some("test.toggle-zen") => trigger.set(Some(id)),
                                Some("test.zen-escape") => escape.set(Some(id)),
                                Some("texzi.editor.reading-column") => column.set(Some(id)),
                                Some("texzi.editor.mode-toggle") if !modes.contains(&id) => {
                                    modes.push(id);
                                }
                                _ => {}
                            },
                            MountItem::Text { id, text, .. } if text.visible_text() == "0 字" => {
                                count = Some(id);
                            }
                            _ => {}
                        }
                    }
                }
            }
            modes.retain(|id| core.measure(*id).is_some());
            count
        };
        let mut modes = Vec::new();
        let mut inputs = BTreeSet::new();
        let count = pump(&mut core, &mut modes, &mut inputs);
        assert!(count.is_none());
        assert_eq!(inputs.len(), 1, "the source editor must mount");
        let input = *inputs.first().unwrap();
        let (trigger, escape, column) = (
            trigger.get().unwrap(),
            escape.get().unwrap(),
            column.get().unwrap(),
        );
        assert_eq!(modes.len(), 1);
        let normal = core.measure(modes[0]).unwrap();
        let before = core.measure(column).unwrap().frame.size.width.0;
        assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
        let count = pump(&mut core, &mut modes, &mut inputs);
        assert_eq!(
            inputs,
            BTreeSet::from([input]),
            "Zen must retain the editor"
        );
        assert_eq!(modes.len(), 1);
        let footer_mode = core.measure(modes[0]).unwrap();
        let count = core.measure(count.unwrap()).unwrap();
        assert!(footer_mode.page.y.0 > 550.0);
        assert!(count.page.x + count.frame.size.width <= footer_mode.page.x);
        assert!(footer_mode.page.x.0 + footer_mode.frame.size.width.0 <= width);
        assert!(count.page.y >= footer_mode.page.y);
        assert!(
            count.page.y + count.frame.size.height
                <= footer_mode.page.y + footer_mode.frame.size.height
        );

        let reading = core.measure(column).unwrap();
        assert!(reading.frame.size.width.0 <= width);
        if width > 1000.0 {
            assert!(reading.frame.size.width.0 + 100.0 < before);
            let center = reading.page.x.0 + reading.frame.size.width.0 / 2.0;
            assert!((center - width / 2.0).abs() < 3.0);
        } else {
            assert!(reading.frame.size.width.0 > width - 24.0);
        }
        assert!(core.component_event(escape, EventKind::Press, &EventPayload::None));
        pump(&mut core, &mut modes, &mut inputs);
        assert_eq!(
            inputs,
            BTreeSet::from([input]),
            "exit must retain the editor"
        );
        assert_eq!(modes.len(), 1);
        assert_eq!(core.measure(modes[0]).unwrap().page, normal.page);
        assert_eq!(core.measure(column).unwrap().frame.size.width.0, before);
    }
}

#[test]
fn activity_settings_opens_one_closable_tab_at_the_bottom() {
    let mut core = Core::new(
        ApproxTextEngine,
        Size {
            width: px(800.0),
            height: px(600.0),
        },
    );
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    core.set_environment(environment);
    core.mount_root(&Root::new::<SavePickerFixture>(|| ()));
    let controls = |core: &mut Core<ApproxTextEngine>| {
        let mut found = Vec::new();
        for _ in 0..4 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    if let MountItem::ViewProps { id, props } = item
                        && let Some(label) = props.accessibility.label.clone()
                    {
                        found.push((id, label));
                    }
                }
            }
        }
        found
    };
    let initial = controls(&mut core);
    let gear = initial
        .iter()
        .find(|(_, label)| label.as_ref() == "设置")
        .unwrap()
        .0;
    let frame = core.measure(gear).unwrap();
    assert!(frame.page.x.0 + frame.frame.size.width.0 <= 42.0);
    assert!(frame.page.y.0 > 500.0);
    assert!(frame.page.y.0 + frame.frame.size.height.0 <= 600.0 - 26.0);
    assert_eq!(
        core.tokens().color("paper"),
        Some(AdaptiveColor::rgb(0xfcfcfe, 0x151923))
    );
    assert!(core.component_event(gear, EventKind::Press, &EventPayload::None));
    let opened = controls(&mut core);
    let label = opened
        .iter()
        .filter(|(_, label)| label.as_ref() == "设置标签")
        .collect::<Vec<_>>();
    assert_eq!(label.len(), 1);
    let tab = label[0].0;
    let close = opened
        .iter()
        .find(|(_, label)| label.as_ref() == "关闭设置标签")
        .unwrap()
        .0;
    assert!(core.component_event(gear, EventKind::Press, &EventPayload::None));
    assert!(
        controls(&mut core)
            .iter()
            .all(|(_, label)| label.as_ref() != "设置标签")
    );
    assert!(core.measure(tab).is_some());
    assert!(core.component_event(close, EventKind::Press, &EventPayload::None));
    controls(&mut core);
    assert!(core.measure(tab).is_none());
}

#[component]
fn FolderSearchSidebarFixture() -> impl IntoElement {
    use std::path::PathBuf;

    let shell = super::Shell::new();
    shell.add_with_mode(NativeView::fixture("左栏测试"), None, Some(false));
    let root = PathBuf::from(r"C:\texzi-test\folder-scope");
    shell.root.set(Some(root.clone()));
    shell.search_query.set("hit".into());
    shell
        .search_origin
        .set(Some((root.clone(), "hit".into(), Default::default())));
    shell.hits.set(vec![super::SearchHit {
        path: root.join(r"nested\note.txt"),
        line: 7,
        column: 1,
        text: "hit text".into(),
        matched: 0..3,
        source_match: 0..3,
        adjacent: Some(("before".into(), "after".into())),
        stamp: None,
    }]);
    shell.run("texzi.find.inFolder");
    let modify = shell.search_query;
    view()
        .size_full()
        .child(
            nsh_base::button()
                .test_id("test.change-folder-query")
                .on_press(move |_: &()| modify.set("new query".into())),
        )
        .child(super::render_shell(shell))
}

#[test]
fn folder_search_shows_relative_results_in_the_sidebar_and_hides_a_stale_query() {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(880.0), px(640.0)));
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    core.set_environment(environment);
    core.mount_root(&Root::new::<FolderSearchSidebarFixture>(|| ()));
    let mut input = None;
    let mut result = None;
    let mut body = None;
    let mut modify = None;
    for _ in 0..4 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                if let MountItem::ViewProps { id, props } = item {
                    match props.test_id.as_deref() {
                        Some("test.change-folder-query") => modify = Some(id),
                        Some("texzi.editor.reading-column") => body = Some(id),
                        _ => {}
                    }
                    match props.accessibility.label.as_deref() {
                        Some("文件夹搜索文字") => input = Some(id),
                        Some(r"nested\note.txt 第 7 行第 1 列，hit text") => result = Some(id),
                        _ => {}
                    }
                }
            }
        }
    }
    let input = core.measure(input.unwrap()).unwrap();
    let body = core.measure(body.unwrap()).unwrap();
    assert!(input.page.x.0 + input.frame.size.width.0 < body.page.x.0);
    let result = result.unwrap();
    assert!(core.measure(result).is_some());
    assert!(core.component_event(result, EventKind::Press, &EventPayload::None));
    let mut preview = false;
    for _ in 0..4 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                if let MountItem::ViewProps { props, .. } = item {
                    preview |= props.test_id.as_deref() == Some("texzi.search.preview");
                }
            }
        }
    }
    assert!(
        preview,
        "first press previews rather than opening a synthetic path"
    );
    assert!(core.component_event(modify.unwrap(), EventKind::Press, &EventPayload::None));
    for _ in 0..4 {
        core.run_component_tasks();
        core.commit();
    }
    assert!(core.measure(result).is_none());
}

#[test]
fn saving_new_files_opens_native_picker_and_can_cancel_without_blocking_save_as() {
    let mut core = Core::new(
        ApproxTextEngine,
        Size {
            width: px(960.0),
            height: px(640.0),
        },
    );
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    environment.file_requests = true;
    core.set_environment(environment);
    core.mount_root(&Root::new::<SavePickerFixture>(|| ()));
    let drain = |core: &mut Core<ApproxTextEngine>| {
        let mut keymap = None;
        let mut commands = Vec::new();
        for _ in 0..4 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Keymap(keys) => keymap = Some(keys),
                        MountItem::Command { command, .. } => commands.push(command),
                        _ => {}
                    }
                }
            }
        }
        (keymap, commands)
    };
    let keys = drain(&mut core).0.expect("Shell registers save shortcuts");
    let open_picker = |core: &mut Core<ApproxTextEngine>, key, title| {
        let stroke = Keystroke::parse_with(key, false).unwrap();
        let binding = keys.find(stroke, true, false).fired().unwrap();
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64)),
        ));
        let (_, commands) = drain(core);
        assert!(!commands.iter().any(|cmd| matches!(cmd, Command::Dialog(_))));
        let (id, actual_title) = commands
            .into_iter()
            .find_map(|cmd| match cmd {
                Command::FileRequest { id, request } => match *request {
                    FileRequest::SaveDialog(dialog) => Some((id, dialog.title)),
                    _ => None,
                },
                _ => None,
            })
            .expect("save opens the native picker");
        assert_eq!(actual_title.as_deref(), Some(title));
        id
    };
    let cancel_picker = |core: &mut Core<ApproxTextEngine>, id| {
        assert!(core.component_event(
            ROOT_ID,
            EventKind::FileRequest,
            &EventPayload::file_answer(id, Vec::new()),
        ));
        drain(core);
    };
    let save = open_picker(&mut core, "ctrl+s", "保存新文件");
    cancel_picker(&mut core, save);
    let save_as = open_picker(&mut core, "ctrl+shift+s", "另存为新文件");
    cancel_picker(&mut core, save_as);
}

impl Probe {
    fn new(install_shell: bool) -> Rc<Self> {
        Rc::new(Self {
            install_shell,
            calls: RefCell::new(Vec::new()),
            focus_events: Cell::new(0),
            input_changes: Cell::new(0),
            input_text: RefCell::new("保留输入框正文".into()),
            answers: Cell::new(0),
            zen: Cell::new(false),
            source: RefCell::new(None),
            rich_session: RefCell::new(None),
        })
    }

    fn observe_zen(self: &Rc<Self>, shell: Rc<super::Shell>) {
        // These fixtures mount only the focused editor, without the Spotlight
        // overlay. Enter Zen by the real command and exercise Escape routing.
        let enter = shell.clone();
        on_key_with(
            "f8",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                over_focused: true,
                ..Default::default()
            },
            move |_| enter.run("texzi.view.toggleZen"),
        );
        let probe = self.clone();
        effect(move || {
            probe.zen.set(shell.zen.get());
        });
    }

    fn run(self: &Rc<Self>, id: &str) {
        self.calls.borrow_mut().push(id.into());
        let dialog = match id {
            "texzi.file.open" => OpenDialog::files().multiple(true),
            "texzi.folder.open" => OpenDialog::folders(),
            _ => return,
        };
        // Core emits a FileRequest mount command. No platform backend consumes
        // it in this fixture, so no OS dialog or filesystem access occurs.
        let answer = pick_paths(dialog);
        let probe = self.clone();
        spawn(async move {
            assert_eq!(answer.await.unwrap(), None);
            probe.answers.set(probe.answers.get() + 1);
        });
    }
}

thread_local! {
    static PROBE: RefCell<Option<Rc<Probe>>> = const { RefCell::new(None) };
}

#[component]
fn ShortcutFixture() -> impl IntoElement {
    let probe = PROBE.with(|p| p.borrow().as_ref().unwrap().clone());
    bind_fixture_shortcuts(probe.clone());
    let focused = probe.clone();
    let changed = probe.clone();
    view().child(
        input()
            .value("保留输入框正文".to_owned())
            .auto_focus(true)
            .on_focus(move |_: &()| focused.focus_events.set(focused.focus_events.get() + 1))
            .on_change(move |value: &str| {
                changed.input_changes.set(changed.input_changes.get() + 1);
                *changed.input_text.borrow_mut() = value.into();
            }),
    )
}

#[component]
fn FocusedSourceShortcutFixture() -> impl IntoElement {
    let probe = PROBE.with(|p| p.borrow().as_ref().unwrap().clone());
    bind_fixture_shortcuts(probe.clone());
    provide_context(NativeView::fixture("first\nsecond").buffer());
    nsh_base::editor::editor()
        .auto_focus(true)
        .on_focus(move |_: &()| probe.focus_events.set(probe.focus_events.get() + 1))
}

#[component]
fn FocusedZenFixture() -> impl IntoElement {
    let probe = PROBE.with(|p| p.borrow().as_ref().unwrap().clone());
    let shell = super::Shell::new();
    let source = NativeView::fixture("first\nsecond");
    shell.add(source.clone(), None);
    let doc = shell.current().unwrap();
    doc.gate.source_mounted();
    provide_context(source.buffer());
    *probe.source.borrow_mut() = Some(source);
    probe.observe_zen(shell);
    nsh_base::editor::editor()
        .component_ref(&doc.reference)
        .auto_focus(true)
        .on_focus(move |_: &()| probe.focus_events.set(probe.focus_events.get() + 1))
}

#[component]
fn FocusedRichZenFixture() -> impl IntoElement {
    let probe = PROBE.with(|p| p.borrow().as_ref().unwrap().clone());
    let shell = super::Shell::new();
    shell.add(NativeView::fixture("***\n\nEditable rich text."), None);
    let doc = shell.current().unwrap();
    doc.gate.to_rich();
    assert!(doc.gate.rich_mode.get(), "{}", doc.gate.status.get());
    let session = doc.gate.session();
    *probe.rich_session.borrow_mut() = Some(session.clone());
    probe.observe_zen(shell.clone());
    let document = doc.id;
    view()
        .relative()
        .size_full()
        .child(
            nsh_base::rich_editor::view::rich_editor()
                .editor(session)
                .component_ref(&doc.rich_reference)
                .application_shortcuts(crate::native_menu::application_shortcuts())
                .auto_focus(true)
                .on_focus(move |_: &()| probe.focus_events.set(probe.focus_events.get() + 1))
                .on_unhandled_escape({
                    let shell = shell.clone();
                    move |_: &()| shell.handle_rich_escape(document, false)
                })
                .size_full(),
        )
        .child(super::format_button(shell, doc, false))
}

fn bind_fixture_shortcuts(probe: Rc<Probe>) {
    let owner = Owner::current();
    if probe.install_shell {
        let run = probe.clone();
        bind_shell_shortcuts(Rc::new(move |id| owner.run(|| run.run(id))));
    }
}

struct Harness {
    core: Core<ApproxTextEngine>,
    probe: Rc<Probe>,
    keys: Option<Arc<Keymap>>,
    input: Option<NodeId>,
    requests: Vec<(u32, OpenDialogKind, bool)>,
    format_button: Option<NodeId>,
    popup_requests: usize,
}

impl Drop for Harness {
    fn drop(&mut self) {
        // Release test-owned documents during ordinary stack cleanup. Leaving
        // a Gate in RICH_PROBE until TLS destruction outlives the RichOwner
        // registry it uses in Drop. Never hold a RefMut while releasing it.
        let rich = RICH_PROBE.with(|slot| slot.borrow_mut().take());
        let plain = PROBE.with(|slot| slot.borrow_mut().take());
        drop(rich);
        drop(plain);
    }
}

impl Harness {
    fn new(install_shell: bool) -> Self {
        Self::with_root(install_shell, Root::new::<ShortcutFixture>(|| ()))
    }

    fn with_root(install_shell: bool, root: Root) -> Self {
        let probe = Probe::new(install_shell);
        PROBE.with(|p| *p.borrow_mut() = Some(probe.clone()));
        let mut core = Core::new(
            ApproxTextEngine,
            Size {
                width: px(800.0),
                height: px(600.0),
            },
        );
        let mut environment = Environment::default();
        environment.os = Os::Windows;
        environment.file_requests = true;
        core.set_environment(environment);
        core.mount_root(&root);
        let mut fixture = Self {
            core,
            probe,
            keys: None,
            input: None,
            requests: Vec::new(),
            format_button: None,
            popup_requests: 0,
        };
        fixture.flush();
        let input = fixture.input.expect("a real NSH Input was mounted");
        assert!(
            fixture
                .core
                .component_event(input, EventKind::Focus, &EventPayload::None)
        );
        fixture.flush();
        assert_eq!(fixture.probe.focus_events.get(), 1);
        fixture
    }

    fn focus_window(&mut self) {
        use nsh_core::{
            desktop::{WindowMode, WindowPlacement, WindowState},
            geometry::{Bounds, point},
        };

        let bounds = Bounds {
            origin: point(px(0.0), px(0.0)),
            size: Size {
                width: px(800.0),
                height: px(600.0),
            },
        };
        let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        window.focused = true;
        window.visible = true;
        let mut environment = Environment::default();
        environment.os = Os::Windows;
        environment.file_requests = true;
        environment.window_state = Some(window);
        self.core.set_environment(environment);
        self.flush();
    }

    fn flush(&mut self) {
        for _ in 0..4 {
            self.core.run_component_tasks();
            if let Some(batch) = self.core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Keymap(keys) => self.keys = Some(keys),
                        MountItem::Create {
                            id,
                            kind: ViewKind::Input,
                        } => self.input = Some(id),
                        MountItem::ViewProps { id, props }
                            if props.accessibility.label.as_deref() == Some("格式命令") =>
                        {
                            self.format_button = Some(id)
                        }
                        MountItem::Command {
                            command: Command::Desktop(command),
                            ..
                        } if matches!(*command, DesktopCommand::PopupMenu { .. }) => {
                            self.popup_requests += 1;
                        }
                        MountItem::Command {
                            command: Command::FileRequest { id, request },
                            ..
                        } => {
                            let FileRequest::OpenDialog(dialog) = *request else {
                                panic!("shortcut fixture must only emit an OpenDialog request");
                            };
                            self.requests.push((id, dialog.kind, dialog.multiple));
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn display_frame(&mut self) {
        self.core.run_frame(std::time::Instant::now());
        self.flush();
    }

    fn matched(&self, text: &str, repeat: bool) -> KeyMatch {
        let stroke = Keystroke::parse_with(text, false).unwrap();
        self.keys
            .as_ref()
            .expect("Core emitted its actual registered keymap")
            .find(stroke, true, repeat)
    }

    fn press(&mut self, text: &str, repeat: bool) -> KeyMatch {
        let matched = self.matched(text, repeat);
        if let Some(binding) = matched.fired() {
            assert!(self.core.component_event(
                ROOT_ID,
                EventKind::KeyCommand,
                &EventPayload::Value(PayloadValue::Number(binding as f64)),
            ));
            self.flush();
        }
        matched
    }

    fn cancel_request(&mut self, id: u32) {
        assert!(self.core.component_event(
            ROOT_ID,
            EventKind::FileRequest,
            &EventPayload::file_answer(id, Vec::new()),
        ));
        self.flush();
    }
}

#[test]
fn actual_shell_ctrl_o_fires_once_in_input_and_held_repeat_emits_no_second_open_request() {
    assert_eq!(
        SHELL_SHORTCUTS
            .iter()
            .filter(|(key, id)| *key == "mod+o" && *id == "texzi.file.open")
            .count(),
        1,
    );
    let mut fixture = Harness::new(true);
    let matched = fixture.press("ctrl+o", false);
    assert!(matches!(matched, KeyMatch::Fire(_)));
    assert!(
        matched.consumed(),
        "the platform must stop native-menu fallback"
    );
    assert_eq!(fixture.probe.calls.borrow().as_slice(), ["texzi.file.open"]);
    assert_eq!(fixture.requests.len(), 1);
    let (request, kind, multiple) = fixture.requests[0];
    assert_eq!(kind, OpenDialogKind::Files);
    assert!(multiple);

    assert_eq!(fixture.press("ctrl+o", true), KeyMatch::Held);
    assert_eq!(fixture.probe.calls.borrow().len(), 1);
    assert_eq!(
        fixture.requests.len(),
        1,
        "a held key did not issue another request"
    );
    assert_eq!(fixture.probe.input_changes.get(), 0);
    fixture.cancel_request(request);
    assert_eq!(fixture.probe.answers.get(), 1);
}

#[test]
fn real_source_f3_and_shift_f3_route_once_to_shell_during_the_initial_shortcut_window() {
    let focused_editor = |install_shell| {
        Harness::with_root(
            install_shell,
            Root::new::<FocusedSourceShortcutFixture>(|| ()),
        )
    };
    {
        let mut editor_only = focused_editor(false);
        for key in ["f3", "shift+f3"] {
            // The focused Editor installs its own repeatable find commands.
            assert!(matches!(editor_only.press(key, false), KeyMatch::Fire(_)));
            assert!(matches!(editor_only.press(key, true), KeyMatch::Fire(_)));
        }
        assert!(editor_only.probe.calls.borrow().is_empty());
    }

    let mut fixture = focused_editor(true);
    for key in ["f3", "shift+f3"] {
        assert!(matches!(fixture.press(key, false), KeyMatch::Fire(_)));
        assert_eq!(fixture.press(key, true), KeyMatch::Held);
    }
    assert_eq!(
        fixture.probe.calls.borrow().as_slice(),
        ["texzi.find.next", "texzi.find.previous"]
    );

    assert!(fixture.press("ctrl+k", false).consumed());
    assert!(fixture.press("f3", false).consumed());
    assert!(fixture.press("shift+f3", false).consumed());
    assert_eq!(
        fixture.probe.calls.borrow().as_slice(),
        [
            "texzi.find.next",
            "texzi.find.previous",
            "texzi.navigation.spotlight",
            "texzi.find.next",
            "texzi.find.previous",
        ]
    );
}

#[test]
fn without_a_shell_binding_ctrl_o_stays_available_for_native_dispatch() {
    let mut fixture = Harness::new(false);
    assert!(fixture.input.is_some(), "the text input is mounted");
    for repeat in [false, true] {
        let matched = if fixture.keys.is_some() {
            fixture.press("ctrl+o", repeat)
        } else {
            KeyMatch::None
        };
        assert_eq!(matched, KeyMatch::None);
        assert!(
            !matched.consumed(),
            "the text input leaves native menu handling available"
        );
    }
    assert!(fixture.probe.calls.borrow().is_empty());
    assert!(fixture.requests.is_empty());
    assert_eq!(fixture.probe.input_changes.get(), 0);
}

#[test]
fn single_stroke_folder_and_file_open_remain_distinct_after_unified_search() {
    let mut fixture = Harness::new(true);
    let file = fixture.matched("ctrl+o", false);
    let folder = fixture.matched("ctrl+shift+o", false);
    assert!(matches!(file, KeyMatch::Fire(_)));
    assert!(matches!(folder, KeyMatch::Fire(_)));
    assert_ne!(folder, file);
    assert!(fixture.press("ctrl+k", false).consumed());
    assert_eq!(fixture.press("ctrl+k", true), KeyMatch::Held);
    assert_eq!(fixture.matched("ctrl+o", false), file);
    assert_eq!(fixture.press("ctrl+shift+o", false), folder);
    assert_eq!(fixture.press("ctrl+shift+o", true), KeyMatch::Held);
    assert_eq!(fixture.requests.len(), 1);
    let folder_request = fixture.requests[0];
    assert_eq!(folder_request.1, OpenDialogKind::Folders);
    assert!(!folder_request.2);
    fixture.cancel_request(folder_request.0);

    assert_eq!(fixture.press("ctrl+o", false), file);
    assert_eq!(
        fixture.probe.calls.borrow().as_slice(),
        [
            "texzi.navigation.spotlight",
            "texzi.folder.open",
            "texzi.file.open"
        ],
    );
    assert_eq!(fixture.requests.len(), 2);
    let file_request = fixture.requests[1];
    assert_eq!(file_request.1, OpenDialogKind::Files);
    assert!(file_request.2);
}

struct RichDocument {
    source: Rc<NativeView>,
    rich: Rc<NativeView>,
    gate: Rc<ModeGate>,
}

struct RichProbe {
    reserve_application_keys: bool,
    document: RefCell<Option<Rc<RichDocument>>>,
}

thread_local! {
    static RICH_PROBE: RefCell<Option<Rc<RichProbe>>> = const { RefCell::new(None) };
}

#[component]
fn RichShortcutFixture() -> impl IntoElement {
    let probe = PROBE.with(|p| p.borrow().as_ref().unwrap().clone());
    let rich_probe = RICH_PROBE.with(|p| p.borrow().as_ref().unwrap().clone());
    bind_fixture_shortcuts(probe.clone());
    let source = NativeView::fixture("正文 &amp; \\*保留\\*\r\n\r\n<keep>literal</keep>\r\n");
    let rich = source.sibling().unwrap();
    let gate = ModeGate::new(source.clone(), rich.clone());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let session = gate.session();
    *rich_probe.document.borrow_mut() = Some(Rc::new(RichDocument { source, rich, gate }));
    let shortcuts = if rich_probe.reserve_application_keys {
        crate::native_menu::application_shortcuts()
    } else {
        Vec::new()
    };
    view().size_full().child(
        nsh_base::rich_editor::view::rich_editor()
            .editor(session)
            .application_shortcuts(shortcuts)
            .on_focus(move |_: &()| probe.focus_events.set(probe.focus_events.get() + 1))
            .size_full(),
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RichAudit {
    source: String,
    rich: String,
    doc: serde_json::Value,
    selection: serde_json::Value,
    stored_marks: Vec<serde_json::Value>,
    status: String,
}

fn view_audit(view: &NativeView) -> String {
    let native = view.snapshot().unwrap();
    view.inspect(|store, id| {
        let document = store.view(id).unwrap().doc;
        let snapshot = store.snapshot(document).unwrap();
        format!(
            "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
            document,
            snapshot.revision,
            snapshot.token,
            snapshot.body.to_utf8(),
            snapshot.body.profile,
            snapshot.body.eols(),
            snapshot.body.origins(),
            store.history_depth(document).unwrap(),
            store.dirty(document).unwrap(),
            native.selections,
        )
    })
}

impl Harness {
    fn rich(reserve_application_keys: bool) -> (Self, Rc<RichDocument>, KeyMatch) {
        let probe = Probe::new(true);
        PROBE.with(|p| *p.borrow_mut() = Some(probe.clone()));
        let rich_probe = Rc::new(RichProbe {
            reserve_application_keys,
            document: RefCell::new(None),
        });
        RICH_PROBE.with(|p| *p.borrow_mut() = Some(rich_probe.clone()));
        let mut core = Core::new(
            ApproxTextEngine,
            Size {
                width: px(800.0),
                height: px(600.0),
            },
        );
        let mut environment = Environment::default();
        environment.os = Os::Windows;
        environment.file_requests = true;
        core.set_environment(environment);
        core.mount_root(&Root::new::<RichShortcutFixture>(|| ()));
        let mut fixture = Self {
            core,
            probe,
            keys: None,
            input: None,
            requests: Vec::new(),
            format_button: None,
            popup_requests: 0,
        };
        fixture.flush();
        let root_open = fixture.matched("ctrl+o", false);
        assert!(matches!(root_open, KeyMatch::Fire(_)));
        let document = rich_probe.document.borrow().as_ref().unwrap().clone();
        fixture.rich_focus(true);
        assert_eq!(fixture.probe.focus_events.get(), 1);
        (fixture, document, root_open)
    }

    fn rich_focus(&mut self, focused: bool) {
        let sink = self
            .input
            .expect("the real RichEditor sink Input was mounted");
        assert!(self.core.component_event(
            sink,
            if focused {
                EventKind::Focus
            } else {
                EventKind::Blur
            },
            &EventPayload::None,
        ));
        self.flush();
    }

    fn inspect<T: 'static>(&mut self, read: impl FnOnce() -> T + 'static) -> T {
        let result = Rc::new(RefCell::new(None));
        let output = result.clone();
        let read = RefCell::new(Some(read));
        self.core
            .apply(Op::Rust(RustOp {
                call: 81_000,
                run: RustCall::Op(Box::new(move |_| {
                    *output.borrow_mut() = Some(read.borrow_mut().take().unwrap()());
                    Ok(Box::new(()) as Box<dyn ToJs>)
                })),
            }))
            .unwrap();
        self.flush();
        let value = result.borrow_mut().take().unwrap();
        value
    }

    fn rich_audit(&mut self, document: &Rc<RichDocument>) -> RichAudit {
        let document = document.clone();
        self.inspect(move || {
            let state = document.gate.session().state();
            RichAudit {
                source: view_audit(&document.source),
                rich: view_audit(&document.rich),
                doc: state.doc().to_json(),
                selection: state.selection().to_json(),
                stored_marks: state
                    .stored_marks()
                    .unwrap_or_default()
                    .iter()
                    .map(|mark| mark.to_json())
                    .collect(),
                status: document.gate.status.get(),
            }
        })
    }
}

#[test]
fn real_rich_without_reserved_keys_masks_root_ctrl_o_and_blur_removes_the_mask() {
    let (mut fixture, document, root_open) = Harness::rich(false);
    let before = fixture.rich_audit(&document);
    let rich_open = fixture.matched("ctrl+o", false);
    assert!(matches!(rich_open, KeyMatch::Fire(_)));
    assert_ne!(
        rich_open, root_open,
        "the actual focused Rich view registered a newer key"
    );
    assert_eq!(fixture.press("ctrl+o", false), rich_open);
    assert!(fixture.probe.calls.borrow().is_empty());
    assert!(fixture.requests.is_empty());
    assert_eq!(fixture.rich_audit(&document), before);

    fixture.rich_focus(false);
    assert_eq!(fixture.matched("ctrl+o", false), root_open);
    assert_eq!(fixture.press("ctrl+o", false), root_open);
    assert_eq!(fixture.probe.calls.borrow().as_slice(), ["texzi.file.open"]);
    assert_eq!(fixture.requests.len(), 1);
    fixture.cancel_request(fixture.requests[0].0);
    assert_eq!(fixture.probe.answers.get(), 1);
    assert_eq!(fixture.rich_audit(&document), before);
}

#[test]
fn real_rich_reserved_file_and_folder_open_survive_refocus_without_document_writes() {
    let (mut fixture, document, root_open) = Harness::rich(true);
    let before = fixture.rich_audit(&document);
    // The host list uses normalized application shortcuts while the view's
    // Windows table uses ctrl+o.
    assert_eq!(fixture.matched("ctrl+o", false), root_open);
    assert_eq!(fixture.press("ctrl+o", false), root_open);
    assert_eq!(fixture.press("ctrl+o", true), KeyMatch::Held);
    assert_eq!(fixture.requests.len(), 1);
    assert_eq!(fixture.requests[0].1, OpenDialogKind::Files);
    fixture.cancel_request(fixture.requests[0].0);
    assert_eq!(fixture.rich_audit(&document), before);

    assert!(matches!(fixture.press("ctrl+k", false), KeyMatch::Fire(_)));
    assert_eq!(fixture.matched("ctrl+o", false), root_open);
    assert!(matches!(
        fixture.press("ctrl+shift+o", false),
        KeyMatch::Fire(_)
    ));
    assert_eq!(fixture.requests.len(), 2);
    assert_eq!(fixture.requests[1].1, OpenDialogKind::Folders);
    fixture.cancel_request(fixture.requests[1].0);
    assert_eq!(fixture.rich_audit(&document), before);

    fixture.rich_focus(false);
    assert_eq!(fixture.matched("ctrl+o", false), root_open);
    fixture.rich_focus(true);
    assert_eq!(fixture.matched("ctrl+o", false), root_open);
    assert_eq!(fixture.press("ctrl+o", false), root_open);
    assert_eq!(fixture.requests.len(), 3);
    assert_eq!(fixture.requests[2].1, OpenDialogKind::Files);
    fixture.cancel_request(fixture.requests[2].0);
    assert_eq!(
        fixture.probe.calls.borrow().as_slice(),
        [
            "texzi.file.open",
            "texzi.navigation.spotlight",
            "texzi.folder.open",
            "texzi.file.open",
        ],
    );
    assert_eq!(fixture.probe.answers.get(), 3);
    assert_eq!(fixture.rich_audit(&document), before);
}

#[test]
fn real_rich_ctrl_b_still_toggles_stored_bold_marks_without_source_or_history_writes() {
    let (mut fixture, document, root_open) = Harness::rich(true);
    let before = fixture.rich_audit(&document);
    assert!(before.stored_marks.is_empty());
    let bold = fixture.matched("ctrl+b", false);
    assert!(
        matches!(bold, KeyMatch::Fire(_)),
        "Ctrl+B must reach the real Rich keymap"
    );
    assert_ne!(bold, root_open);
    assert_eq!(fixture.press("ctrl+b", false), bold);
    let marked = fixture.rich_audit(&document);
    assert!(
        marked
            .stored_marks
            .iter()
            .any(|mark| mark["type"] == "bold")
    );
    assert_eq!(marked.source, before.source);
    assert_eq!(marked.rich, before.rich);
    assert_eq!(marked.doc, before.doc);
    assert_eq!(marked.selection, before.selection);
    assert_eq!(marked.status, before.status);
    assert!(fixture.probe.calls.borrow().is_empty());
    assert!(fixture.requests.is_empty());

    assert_eq!(fixture.press("ctrl+b", false), bold);
    assert_eq!(fixture.rich_audit(&document), before);
}

#[test]
fn zen_source_single_escape_exits_after_selection_and_ime_have_priority() {
    let mut fixture = Harness::with_root(false, Root::new::<FocusedZenFixture>(|| ()));
    fixture.focus_window();

    // Keep the core's matching in text-focus mode throughout, as on Win32
    // before its fallback can blur the input. The old Auto binding misses it.
    assert_eq!(fixture.matched("escape", false), KeyMatch::None);
    assert!(fixture.press("f8", false).consumed());
    assert!(fixture.probe.zen.get());
    assert!(fixture.press("escape", false).consumed());
    assert!(!fixture.probe.zen.get());
    assert_eq!(fixture.matched("escape", false), KeyMatch::None);
    fixture.display_frame();

    let source = fixture.probe.source.borrow().as_ref().unwrap().clone();
    let selections = || source.snapshot().unwrap().selections.ranges;
    for (key, expected) in [
        ("ctrl+a", vec![(0, 12)]),
        ("ctrl+alt+down", vec![(0, 0), (6, 6)]),
    ] {
        assert!(fixture.press("ctrl+home", false).consumed());
        assert!(fixture.press(key, false).consumed());
        assert_eq!(selections(), expected);
        let collapse = fixture.matched("escape", false);
        assert!(matches!(collapse, KeyMatch::Fire(_)));
        assert!(fixture.press("f8", false).consumed());
        assert_eq!(fixture.press("escape", false), collapse);
        assert!(fixture.probe.zen.get());
        assert!(matches!(selections().as_slice(), [(a, h)] if a == h));
        assert_eq!(fixture.press("escape", true), KeyMatch::Held);
        assert!(fixture.probe.zen.get());
        assert!(fixture.press("escape", false).consumed());
        assert!(!fixture.probe.zen.get());
        fixture.display_frame();
    }

    assert!(fixture.press("f8", false).consumed());
    for composing in [true, false] {
        assert!(fixture.core.component_event(
            fixture.input.unwrap(),
            EventKind::CompositionChange,
            &EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(composing)),
                (
                    "text",
                    PayloadValue::Str(if composing {
                        "ni".into()
                    } else {
                        String::new()
                    })
                ),
            ]),
        ));
        fixture.flush();
        if composing {
            assert!(!fixture.press("escape", false).consumed());
            assert!(fixture.probe.zen.get());
        }
    }
    assert!(fixture.press("escape", false).consumed());
    assert!(!fixture.probe.zen.get());
    fixture.display_frame();

    assert!(fixture.press("f8", false).consumed());
    assert!(fixture.press("ctrl+f", false).consumed());
    assert_eq!(fixture.press("escape", false), KeyMatch::None);
    assert!(fixture.probe.zen.get());
}

struct EscapePlugin(Arc<AtomicBool>);

impl PluginSpec for EscapePlugin {
    fn handle_key_down(
        &self,
        _: &EditorState,
        event: &KeyEvent,
        _: &mut dyn FnMut(Transaction),
    ) -> bool {
        event.key == "Escape" && self.0.load(Ordering::Relaxed)
    }
}

#[test]
fn zen_rich_single_escape_defers_to_selection_plugin_panel_and_ime() {
    let mut fixture = Harness::with_root(false, Root::new::<FocusedRichZenFixture>(|| ()));
    fixture.focus_window();
    let session = fixture
        .probe
        .rich_session
        .borrow()
        .as_ref()
        .unwrap()
        .clone();
    let state = session.state();
    let mut plugins = state.plugins().to_vec();
    let plugin_active = Arc::new(AtomicBool::new(false));
    plugins.push(Arc::new(EscapePlugin(plugin_active.clone())));
    session.update_state(state.reconfigure(plugins).unwrap());
    fixture.flush();

    let escape = fixture.press("escape", false);
    assert!(matches!(escape, KeyMatch::Fire(_)));
    assert!(fixture.press("f8", false).consumed());
    assert!(fixture.probe.zen.get());

    assert!(fixture.press("ctrl+a", false).consumed());
    assert!(!session.state().selection().empty());
    assert_eq!(fixture.press("escape", false), escape);
    assert!(session.state().selection().cursor().is_some());
    assert!(fixture.probe.zen.get());

    plugin_active.store(true, Ordering::Relaxed);
    assert_eq!(fixture.press("escape", false), escape);
    assert!(fixture.probe.zen.get());
    plugin_active.store(false, Ordering::Relaxed);

    assert!(fixture.press("ctrl+f", false).consumed());
    assert_eq!(fixture.press("escape", false), escape);
    assert!(fixture.probe.zen.get());

    let before_composition = session.state();
    for composing in [true, false] {
        assert!(fixture.core.component_event(
            fixture.input.unwrap(),
            EventKind::CompositionChange,
            &EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(composing)),
                (
                    "text",
                    PayloadValue::Str(if composing {
                        "中".into()
                    } else {
                        String::new()
                    })
                ),
            ]),
        ));
        fixture.flush();
        assert_eq!(session.composing(), composing);
        if composing {
            assert_eq!(fixture.press("escape", false), escape);
            assert!(fixture.probe.zen.get());
        }
    }
    let after_composition = session.state();
    assert_eq!(after_composition.revision(), before_composition.revision());
    assert!(
        after_composition
            .selection()
            .eq(before_composition.selection())
    );

    assert_eq!(fixture.press("escape", false), escape);
    assert!(!fixture.probe.zen.get());

    let state = session.state();
    let before_rule = state.doc().resolve(0).unwrap();
    assert!(GapCursor::valid(&before_rule));
    let mut transaction = state.tr();
    transaction.set_selection(GapCursor::create(before_rule));
    session.update_state(state.apply(transaction).unwrap());
    fixture.flush();
    fixture.display_frame();
    assert!(session.state().selection().is_gap_cursor());
    assert!(fixture.press("f8", false).consumed());
    assert_eq!(fixture.press("escape", false), escape);
    assert!(!fixture.probe.zen.get());
    assert!(session.state().selection().is_gap_cursor());
}

#[test]
fn native_format_popup_closes_before_the_next_escape_exits_zen() {
    let mut fixture = Harness::with_root(false, Root::new::<FocusedRichZenFixture>(|| ()));
    fixture.focus_window();
    assert!(fixture.press("f8", false).consumed());
    let escape = fixture.matched("escape", false);

    assert!(fixture.core.component_event(
        fixture.format_button.expect("mounted format button"),
        EventKind::Press,
        &EventPayload::None,
    ));
    fixture.flush();
    assert_eq!(fixture.popup_requests, 1);
    assert!(fixture.probe.zen.get());

    // Win32 sends only the close notification. Core settles the popup and
    // returns false so that a JS observer could still see the notification.
    assert!(!fixture.core.component_event(
        ROOT_ID,
        EventKind::Menu,
        &EventPayload::Map(vec![
            ("id", PayloadValue::Number(0.0)),
            ("closed", PayloadValue::Bool(true)),
        ]),
    ));
    fixture.flush();
    assert!(fixture.probe.zen.get());
    assert_eq!(fixture.press("escape", false), escape);
    assert!(!fixture.probe.zen.get());
}

#[test]
fn editor_focus_dispatches_each_new_shell_key_once_without_arming_search() {
    let (mut fixture, document, root_open) = Harness::rich(true);
    let before = fixture.rich_audit(&document);
    assert!(fixture.press("ctrl+k", false).consumed());
    for bare in ["z", "f", "s"] {
        assert!(!fixture.press(bare, false).consumed(), "{bare}");
    }
    for key in ["ctrl+[", "ctrl+shift+\\"] {
        assert!(
            matches!(fixture.press(key, false), KeyMatch::Fire(_)),
            "{key}"
        );
        assert_eq!(fixture.press(key, true), KeyMatch::Held, "{key}");
    }
    assert_eq!(
        fixture.probe.calls.borrow().as_slice(),
        [
            "texzi.navigation.spotlight",
            "texzi.sidebar.toggle",
            "texzi.group.splitDown",
        ],
    );
    assert_eq!(fixture.matched("ctrl+o", false), root_open);
    assert_eq!(fixture.rich_audit(&document), before);
}

#[test]
fn spotlight_uses_single_strokes_and_preserves_query_focus_and_composition() {
    let size = Size::new(px(960.0), px(640.0));
    let mut core = Core::new(ApproxTextEngine, size);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    environment.window = size;
    core.set_environment(environment);
    core.mount_root(&Root::new::<SpotlightSettingsFixture>(|| ()));

    let mut keys = None;
    let mut labels = std::collections::BTreeMap::new();
    let picker_requests = Cell::new(0);

    let mut drain = |core: &mut Core<ApproxTextEngine>| {
        for _ in 0..5 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::Keymap(map) => keys = Some(map),
                        MountItem::Command {
                            command: Command::FileRequest { .. },
                            ..
                        } => {
                            picker_requests.set(picker_requests.get() + 1);
                        }
                        MountItem::ViewProps { id, props } => {
                            if let Some(label) = props.accessibility.label {
                                labels.insert(id, label.to_string());
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        labels.retain(|id, _| core.measure(*id).is_some());
        (keys.clone().unwrap(), labels.clone())
    };
    let lookup = |keys: &Keymap, name: &str| {
        keys.find(Keystroke::parse_with(name, false).unwrap(), true, false)
    };
    let key = |core: &mut Core<ApproxTextEngine>, keys: &Keymap, name: &str| {
        let binding = lookup(keys, name).fired().expect(name);
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(binding as f64)),
        ));
    };
    let (keys, labels) = drain(&mut core);
    let anchor = labels
        .iter()
        .find(|(_, name)| *name == super::SPOTLIGHT_LABEL)
        .map(|(id, _)| *id)
        .unwrap();
    let open_file = lookup(&keys, "ctrl+o");
    let folder_open = lookup(&keys, "ctrl+shift+o");
    assert!(folder_open.consumed());
    assert_ne!(open_file, folder_open);
    for removed in ["ctrl+p", "ctrl+shift+p", "ctrl+h", "f1"] {
        assert!(!lookup(&keys, removed).consumed(), "{removed}");
    }
    key(&mut core, &keys, "ctrl+k");
    let (keys, labels) = drain(&mut core);
    let input = labels
        .iter()
        .find(|(id, name)| **id != anchor && *name == super::SPOTLIGHT_LABEL)
        .map(|(id, _)| *id)
        .expect("Ctrl+K mounts Spotlight");
    assert_eq!(lookup(&keys, "ctrl+o"), open_file);
    assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
    let (keys, _) = drain(&mut core);
    assert_eq!(
        lookup(&keys, "ctrl+o"),
        open_file,
        "input focus does not arm a chord"
    );
    assert_eq!(lookup(&keys, "ctrl+shift+o"), folder_open);
    for bare in ["z", "f", "s"] {
        assert!(!lookup(&keys, bare).consumed());
    }
    assert!(core.component_event(
        input,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "keep this query until Escape".into(),
            count: 1,
        },
    ));
    let (keys, _) = drain(&mut core);
    key(&mut core, &keys, "escape");
    let (keys, _) = drain(&mut core);
    assert!(
        core.measure(input).is_none(),
        "the first Escape closes Spotlight"
    );

    key(&mut core, &keys, "ctrl+,");
    let (keys, labels) = drain(&mut core);
    assert!(labels.values().any(|label| label == "搜索设置"));
    assert!(labels.values().any(|label| label == "跟随系统"));
    assert!(labels.values().any(|label| label == "柔光缎带"));
    assert!(
        labels
            .values()
            .any(|label| label == super::settings_view::APPEARANCE_RESET_LABEL)
    );

    let composition = |core: &mut Core<ApproxTextEngine>, input, active| {
        assert!(core.component_event(
            input,
            EventKind::CompositionChange,
            &EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(active)),
                (
                    "text",
                    PayloadValue::Str(if active { "ni".into() } else { String::new() })
                ),
            ]),
        ));
    };
    key(&mut core, &keys, "ctrl+w");
    let (keys, _) = drain(&mut core);
    assert!(!lookup(&keys, "ctrl+h").consumed());
    key(&mut core, &keys, "ctrl+f");
    let (_, labels) = drain(&mut core);
    let expand = labels
        .iter()
        .find_map(|(&id, name)| (name == "显示或收起替换").then_some(id))
        .expect("the single find entry exposes the replacement toggle");
    assert!(!labels.values().any(|label| label == "替换为"));
    assert!(core.component_event(expand, EventKind::Press, &EventPayload::None));
    let (mut keys, labels) = drain(&mut core);
    for label in ["查找文字", "替换为"] {
        let field = labels
            .iter()
            .find(|(_, name)| *name == label)
            .map(|(id, _)| *id)
            .unwrap();
        composition(&mut core, field, true);
        (keys, _) = drain(&mut core);
        for shortcut in ["ctrl+k", "ctrl+,"] {
            key(&mut core, &keys, shortcut);
            let (current_keys, current_labels) = drain(&mut core);
            keys = current_keys;
            assert!(
                current_labels.contains_key(&field),
                "{label} survived {shortcut}"
            );
            assert!(!current_labels.values().any(|name| name == "搜索设置"));
        }
        composition(&mut core, field, false);
        (keys, _) = drain(&mut core);
    }

    key(&mut core, &keys, "ctrl+k");
    let (_, labels) = drain(&mut core);
    let spotlight = labels
        .iter()
        .find(|(id, name)| **id != anchor && *name == super::SPOTLIGHT_LABEL)
        .map(|(id, _)| *id)
        .expect("Ctrl+K mounts the unified search");
    assert!(core.component_event(
        spotlight,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: ">".into(),
            count: 1
        },
    ));
    let (_, labels) = drain(&mut core);
    assert_eq!(
        labels.get(&spotlight).map(String::as_str),
        Some(super::SPOTLIGHT_LABEL)
    );
    let command = spotlight;
    assert!(core.component_event(command, EventKind::Focus, &EventPayload::None));
    composition(&mut core, command, true);
    let (keys, _) = drain(&mut core);
    assert!(
        !lookup(&keys, "enter").consumed(),
        "unscoped command preedit owns Enter"
    );
    assert!(core.measure(command).is_some());
    composition(&mut core, command, false);
    for (count, keyword) in [(2, "源码"), (3, "所见即所得"), (4, "纯文本"), (5, "富文本")]
    {
        assert!(core.component_event(
            command,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: keyword.into(),
                count,
            },
        ));
        let (_, labels) = drain(&mut core);
        let matching = labels
            .values()
            .filter(|label| label.starts_with("切换富文本／纯文本"))
            .count();
        assert_eq!(matching, 1, "{keyword} finds the same command");
    }
    assert!(core.component_event(
        command,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "外观主题设置".into(),
            count: 6,
        },
    ));
    let (keys, _) = drain(&mut core);
    key(&mut core, &keys, "enter");
    let (_, labels) = drain(&mut core);
    assert!(labels.values().any(|label| label == "跟随系统"));
    assert!(
        labels
            .values()
            .any(|label| label == super::settings_view::APPEARANCE_RESET_LABEL)
    );
    let search = labels
        .iter()
        .find(|(_, name)| *name == "搜索设置")
        .map(|(id, _)| *id)
        .unwrap();
    assert!(core.component_event(search, EventKind::Focus, &EventPayload::None));
    composition(&mut core, search, true);
    let (mut keys, _) = drain(&mut core);
    for shortcut in ["ctrl+k", "ctrl+,", "ctrl+shift+o", "ctrl+["] {
        key(&mut core, &keys, shortcut);
        let (current_keys, labels) = drain(&mut core);
        keys = current_keys;
        assert!(
            labels.contains_key(&search),
            "{shortcut} retains the Settings input"
        );
        assert!(
            labels
                .iter()
                .all(|(id, label)| *id == anchor || label != super::SPOTLIGHT_LABEL),
            "{shortcut} does not replace the Settings composition with Spotlight"
        );
        assert_eq!(
            picker_requests.get(),
            0,
            "{shortcut} does not open a picker"
        );
    }
    composition(&mut core, search, false);
    let (keys, _) = drain(&mut core);
    key(&mut core, &keys, "ctrl+k");
    let (_, labels) = drain(&mut core);
    assert!(
        labels
            .iter()
            .any(|(id, label)| *id != anchor && label == super::SPOTLIGHT_LABEL)
    );
}

#[component]
fn SelectedJavaFixture() -> impl IntoElement {
    use nsh_base::editor::{EditorDecoration, EditorPosition, EditorRange};
    let reference = component_ref::<nsh_base::editor::Editor>();
    RECTANGLE_EDITOR.set(Some(reference));
    let source = NativeView::fixture("int value = 42;");
    provide_context(source.buffer());
    RECTANGLE_SOURCE.with(|slot| *slot.borrow_mut() = Some(source));
    let mut hit = EditorDecoration::default();
    hit.range = EditorRange::new(EditorPosition::new(0, 12), EditorPosition::new(0, 14));
    hit.class = Some(super::code_hit_class(false).into());
    nsh_base::editor::editor()
        .component_ref(&reference)
        .highlight_language(Some(SharedString::from("java")))
        .styles(|| super::source_selection_style("java"))
        .decorations(vec![hit])
        .line_numbers(false)
        .size_full()
}

#[test]
fn selected_java_source_uses_mounted_opaque_fill_and_token_ink() {
    use crate::origami::{PaletteId, palette_tokens};
    use nsh_base::editor::{EditorApi, EditorPosition, EditorSelection};
    use std::time::{Duration, Instant};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    for dark in [false, true] {
        let size = Size::new(px(540.), px(140.));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            dark,
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.set_class_environment(nsh_core::tailwind::ClassEnvironment {
            dark,
            ..Default::default()
        });
        core.set_tokens(palette_tokens(PaletteId::MistWhite).clone());
        core.mount_root(&Root::new::<SelectedJavaFixture>(|| ()));
        core.run_component_tasks();
        let mut initial = core.commit();
        let reference = RECTANGLE_EDITOR.take().unwrap();
        let mut ink = None;
        let mut hit = None;
        for id in [PaletteId::MistWhite, PaletteId::SoftRibbon] {
            let palette = palette_tokens(id);
            let expected = |key: &str| -> nsh_core::Color {
                let color = palette.color(key).unwrap();
                if dark {
                    color.dark.into()
                } else {
                    color.light.into()
                }
            };
            core.set_tokens(palette.clone());
            super::reading_column_tests::inspect(&mut core, move || {
                assert!(
                    super::source_selection_style("plaintext")
                        .selection
                        .is_none()
                );
                reference
                    .api::<EditorApi>()
                    .unwrap()
                    .set_selections(vec![EditorSelection::new(
                        EditorPosition::new(0, 0),
                        EditorPosition::new(0, if id == PaletteId::MistWhite { 3 } else { 4 }),
                    )]);
            });
            let mut fill = false;
            let limit = Instant::now() + Duration::from_secs(5);
            loop {
                core.run_frame(Instant::now());
                core.run_component_tasks();
                if let Some(batch) = initial.take().or_else(|| core.commit()) {
                    for item in batch.items {
                        match item {
                            MountItem::ViewStyle { style, .. }
                                if style.background_color == expected("selected-bg") =>
                            {
                                fill = true
                            }
                            MountItem::Text { text, .. } if text.text == "int value = 42;" => {
                                ink = text.span_at(0).map(|s| s.style.color);
                                hit = text.span_at(12).map(|s| {
                                    (s.style.color, s.style.background.map(|bg| bg.color))
                                });
                            }
                            _ => {}
                        }
                    }
                }
                if fill
                    && ink == Some(expected("editor-syntax-built-in"))
                    && hit
                        == Some((
                            expected("editor-syntax-number"),
                            Some(expected("active-hit-bg")),
                        ))
                {
                    break;
                }
                assert!(
                    Instant::now() < limit,
                    "{id:?} dark={dark} selected={fill} int={ink:?} 42={hit:?}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let mut contrast = palette_tokens(PaletteId::SoftRibbon).clone();
        contrast.set_number("workbench-high-contrast", 1.);
        core.set_tokens(contrast);
        super::reading_column_tests::inspect(&mut core, || {
            assert!(super::source_selection_style("java").selection.is_none())
        });
        RECTANGLE_SOURCE.with(|slot| drop(slot.take()));
    }
}
