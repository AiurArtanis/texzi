//! Windows control-drag, explicit Add Below, and the keyboard gap cursor.
//! No desktop or OS input. Responder events target the measured editor content.
use super::*;
use nsh_core::keymap::Modifiers;
use nsh_core::{MouseButton, PointerType, PressEvent, TouchEvent, TouchPhase, TouchPoint};

fn ctrl_drag(w: &mut Mounted, from: usize, to: usize) {
    let session = w.sessions()[0].clone();
    let content = *w.content.iter().find(|&&id| w.left(id)).unwrap();
    let origin = w.core.measure(content).unwrap().page;
    let at = |pos| {
        let r = session.coords_at_pos(pos).unwrap();
        Point::new(r.origin.x + px(0.2), r.origin.y + r.size.height * 0.5)
    };
    let start = at(from);
    let end = at(to);
    let mods = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let press = |p| PressEvent {
        position: p,
        page_position: origin + p,
        clicks: 1,
        modifiers: mods,
        ..Default::default()
    };
    let mut path = vec![content];
    while let Some(parent) = w.parents.get(path.last().unwrap()) {
        path.push(*parent);
    }
    let touch = |w: &mut Mounted, phase, p, t| {
        let point = TouchPoint {
            id: 1,
            target: content,
            path: path.clone(),
            page: origin + p,
            location: p,
            changed: true,
            tilt_x: 0.,
            tilt_y: 0.,
            pointer_type: PointerType::Mouse,
            pressure: TouchPoint::default_pressure(phase, true),
        };
        w.core.component_event(
            ROOT_ID,
            EventKind::Touch,
            &EventPayload::Touch(Box::new(TouchEvent {
                phase,
                timestamp: t,
                points: vec![point],
                activated: None,
                modifiers: mods,
            })),
        );
        w.settle();
    };
    w.event(
        content,
        EventKind::PressDown,
        EventPayload::Press(press(start)),
    );
    touch(w, TouchPhase::Start, start, 1.);
    touch(w, TouchPhase::Move, end, 30.);
    touch(w, TouchPhase::End, end, 50.);
    let release = MouseEvent::released(end, origin + end, mods, MouseButton::Left);
    w.event(content, EventKind::MouseUp, EventPayload::Mouse(release));
    w.event(content, EventKind::PressUp, EventPayload::Press(press(end)));
}

fn head(w: &mut Mounted) -> (usize, usize) {
    let state = w.sessions()[0].state();
    (state.selection().anchor(), state.selection().head())
}

fn history(w: &mut Mounted, original: &[u8], edited: &[u8]) {
    w.undo();
    assert_eq!(
        w.save(),
        original,
        "one undo must restore the original file"
    );
    w.action(|(_, g)| g[0].shell_history(false).unwrap());
    assert_eq!(w.save(), edited, "one redo must restore the edit");
}

#[test]
fn control_drag_snaps_to_both_paragraphs_and_persists_replacement() {
    let original = "LEFT\r\n\r\nalpha\r\n\r\nbravo\r\n\r\nRIGHT &amp;";
    for reverse in [false, true] {
        with_grips(original, |w| {
            let first = w.position("alpha");
            let last = w.position("bravo") + 5;
            let (a, b) = if reverse {
                (last - 2, first + 2)
            } else {
                (first + 2, last - 2)
            };
            ctrl_drag(w, a, b);
            let sel = head(w);
            eprintln!(
                "CTRL_DRAG reverse={reverse} requested={a}..{b} actual={sel:?} whole={first}..{last}"
            );
            assert_eq!(
                sel,
                if reverse {
                    (last, first)
                } else {
                    (first, last)
                }
            );
            assert!(!w.action(|(n, _)| n.is_dirty().unwrap()));
            w.type_q();
            let edited = b"LEFT\r\n\r\nQ\r\n\r\nRIGHT &amp;";
            let saved = w.save();
            let st = w.action(|(_, g)| g[0].status.get_untracked().to_string());
            assert_eq!(saved, edited, "{st}");
            history(w, original.as_bytes(), edited);
            assert_eq!(
                head(w),
                (first + 1, first + 1),
                "redo caret after replacement"
            );
            // ChangeText carries the full native field and its next serial number.
            w.event(
                w.left_sink(),
                EventKind::ChangeText,
                EventPayload::Text {
                    text: "QZ".into(),
                    count: 2,
                },
            );
            assert_eq!(w.save(), b"LEFT\r\n\r\nQZ\r\n\r\nRIGHT &amp;");
        })
    }
}

#[test]
fn add_below_menu_keeps_inserted_caret_through_redo_and_followup() {
    use crate::rich_owner::{RichBlockAction as A, SlashKind};
    let original = "head &amp;\r\n\r\ntail";
    with_grips(original, |w| {
        let target = open_menu(w, "拖动段落 · head &");
        run(w, target, A::AddBelow(SlashKind::Text)).unwrap();
        let state = w.sessions()[0].state();
        assert_eq!(state.selection().resolved_head().index(0), 1);
        assert_eq!(
            state.selection().resolved_head().parent().text_content(),
            ""
        );
        let blank = b"head &amp;\r\n\r\n\r\n\r\ntail";
        assert_eq!(w.save(), blank);
        history(w, original.as_bytes(), blank);
        w.type_q();
        assert_eq!(w.save(), b"head &amp;\r\n\r\nQ\r\n\r\ntail");
    })
}

#[test]
fn keyboard_at_valid_gap_enters_one_paragraph_restores_and_can_type() {
    let original = "---\r\n\r\n***\r\n\r\nTAIL &amp;";
    with_grips(original, |w| {
        let s = w.sessions()[0].clone();
        assert_eq!(s.state().doc().child(0).ty().name(), "horizontalRule");
        assert_eq!(s.state().doc().child(1).ty().name(), "horizontalRule");
        for _ in 0..4 {
            let st = s.state();
            if st.selection().is_gap_cursor() && st.selection().head() == 1 {
                break;
            }
            w.key("right");
        }
        let st = s.state();
        assert!(
            st.selection().is_gap_cursor() && st.selection().head() == 1,
            "gap cursor at 1 needed: {:?}",
            st.selection()
        );
        w.key("enter");
        let state = s.state();
        let sel = state.selection();
        let status = w.action(|(_, g)| g[0].status.get_untracked().to_string());
        let saved = w.save();
        eprintln!(
            "GAP_ENTER children={} caret={} index={} source={:?} status={status}",
            state.doc().child_count(),
            sel.head(),
            sel.resolved_head().index(0),
            String::from_utf8_lossy(&saved)
        );
        assert_eq!(state.doc().child_count(), 4, "{status}");
        assert!(sel.empty() && sel.resolved_head().index(0) == 1);
        assert_eq!(sel.resolved_head().parent().ty().name(), "paragraph");
        let blank = b"---\r\n\r\n\r\n\r\n***\r\n\r\nTAIL &amp;";
        assert_eq!(saved, blank);
        history(w, original.as_bytes(), blank);
        w.type_q();
        assert_eq!(w.save(), b"---\r\n\r\nQ\r\n\r\n***\r\n\r\nTAIL &amp;");
    })
}

#[test]
fn repeated_ctrl_end_reuses_the_existing_blank_after_text_or_table() {
    for original in ["Head &amp;\r\n\r\n", "| A |\r\n| --- |\r\n| Z |\r\n\r\n"] {
        with_grips(original, |w| {
            let s = w.sessions()[0].clone();
            let opened = s.state();
            let count = opened.doc().child_count();
            assert_eq!(count, 2);
            assert_eq!(opened.doc().last_child().unwrap().ty().name(), "paragraph");
            assert_eq!(opened.doc().last_child().unwrap().content().size(), 0);
            let expected = opened.doc().content().size() - 1;
            for _ in 0..2 {
                w.key("ctrl+end");
                assert_eq!(head(w), (expected, expected));
                assert_eq!(s.state().doc().child_count(), count);
                assert!(!w.action(|(n, _)| n.is_dirty().unwrap()));
            }
            w.type_q();
            let after = format!("{original}Q");
            assert_eq!(w.save(), after.as_bytes());
            assert_eq!(s.state().doc().child_count(), count);
            history(w, original.as_bytes(), after.as_bytes());
            assert_eq!(head(w), (expected + 1, expected + 1));
            w.event(
                w.left_sink(),
                EventKind::ChangeText,
                EventPayload::Text {
                    text: "QZ".into(),
                    count: 2,
                },
            );
            assert_eq!(w.save(), format!("{original}QZ").as_bytes());
            eprintln!(
                "REUSE_EOF first_kind={} count={count} caret={expected} dirty_before_type=false",
                opened.doc().child(0).ty().name()
            );
        });
    }
}
