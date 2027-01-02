use super::*;
use crate::app_shell::text_tools;
use nsh_core::{MouseButton, MouseEvent};

const COMMAND: &str = "texzi.text.reverse";
const BRANCH: &str = "texzi.spotlight.branch";

fn open(h: &mut Harness) {
    h.query(COMMAND);
    assert!(
        !h.press("right").consumed(),
        "the search caret keeps this key"
    );
    assert!(h.press("down").consumed());
    assert!(h.press("right").consumed());
    assert!(h.frame_regions.contains_key(BRANCH));
}

#[test]
fn toolbox_command_page_pins_in_place_and_returns_to_the_same_result() {
    let mut h = Harness::new();
    let input = h.input.unwrap();
    open(&mut h);
    let row = *h.active_descendants.get(&input).unwrap();
    for pinned in [true, false] {
        h.press("up");
        h.press("enter");
        assert!(h.frame_regions.contains_key(BRANCH));
        h.with_shell(move |s| {
            assert_eq!(s.settings.toolbox_pins().contains(&COMMAND), pinned);
        });
        h.press("down");
    }
    for back in ["left", "escape"] {
        assert!(h.press(back).consumed());
        assert!(!h.frame_regions.contains_key(BRANCH));
        assert_eq!(h.state().query, COMMAND);
        assert_eq!(h.active_descendants.get(&input), Some(&row));
        assert!(h.press("right").consumed());
    }
}

#[test]
fn toolbox_command_page_records_a_shortcut_and_never_leaves_it_listening() {
    let mut h = Harness::new();
    open(&mut h);
    h.press("down");
    h.press("enter");
    h.with_shell(|s| assert_eq!(s.settings_view.recording(), Some(COMMAND)));
    assert!(h.press("ctrl+alt+j").consumed());
    h.with_shell(|s| {
        assert_eq!(s.settings_view.recording(), None);
        assert_eq!(
            s.settings.shortcut_hint(COMMAND).as_deref(),
            Some("Ctrl+Alt+J")
        );
    });
    assert!(h.frame_regions.contains_key(BRANCH));
    h.press("enter");
    h.with_shell(|s| {
        assert!(s.settings_view.recording().is_some());
        s.close_panel();
    });
    h.with_shell(|s| assert_eq!(s.settings_view.recording(), None));
}

#[test]
fn toolbox_command_page_runs_the_command_that_enter_runs_on_the_result() {
    let mut h = Harness::new();
    open(&mut h);
    assert!(h.press("enter").consumed());
    assert_eq!(h.state().panel, "text-transform");
}

#[test]
fn a_caret_move_or_click_in_the_query_gives_right_back_to_the_text() {
    let mut h = Harness::new();
    h.query(COMMAND);
    let at = Point::new(px(4.0), px(4.0));
    let released = MouseEvent::released(at, at, Default::default(), MouseButton::Left);
    for payload in [
        (EventKind::SelectionChange, selection(0)),
        (EventKind::MouseUp, EventPayload::Mouse(released)),
    ] {
        assert!(h.press("down").consumed());
        let (kind, payload) = payload;
        if kind == EventKind::MouseUp {
            let bar = h.parents[&h.input.unwrap()];
            assert!(h.core.component_event(bar, kind, &payload));
            h.settle();
        } else {
            h.input_event(kind, payload);
        }
        assert!(!h.press("right").consumed(), "{kind:?}");
        assert!(!h.frame_regions.contains_key(BRANCH), "{kind:?}");
    }
    // Coming back from the page with the keyboard is not a caret move, and
    // neither is an event from the hidden field while the page is open.
    assert!(h.press("down").consumed());
    assert!(h.press("right").consumed());
    h.input_event(EventKind::SelectionChange, selection(1));
    assert!(h.press("left").consumed());
    assert!(h.press("right").consumed());
    assert!(h.frame_regions.contains_key(BRANCH));
}

fn selection(at: u32) -> EventPayload {
    EventPayload::Map(vec![
        ("start", PayloadValue::Number(at.into())),
        ("end", PayloadValue::Number(at.into())),
    ])
}

#[test]
fn typing_in_the_palette_reads_the_document_context_once() {
    let mut h = Harness::new();
    h.query("texzi.text");
    let reads = text_tools::CONTEXT_READS.get();
    for query in ["texzi.text.s", "paixu", "texzi.markdown", "zhuan"] {
        h.query(query);
    }
    assert_eq!(text_tools::CONTEXT_READS.get(), reads);
}
