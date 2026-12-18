//! #154. Route desktop gestures through the same mounted, focused content
//! node and actual DirectWrite text geometry as ordinary pointer selection.
use super::*;
use nsh_core::{MouseButton, MouseEvent, keymap::Modifiers};

fn click(w: &mut Mounted, pos: usize, extend: bool) {
    let id = *w.content.iter().find(|&&id| w.left(id)).unwrap();
    let origin = w.core.measure(id).unwrap().page;
    let r = w.sessions()[0].coords_at_pos(pos).unwrap();
    let at = point(r.origin.x + px(0.2), r.origin.y + r.size.height * 0.5);
    let modifiers = Modifiers {
        alt: true,
        shift: extend,
        ..Default::default()
    };
    let press = || PressEvent {
        position: at,
        page_position: origin + at,
        clicks: 1,
        modifiers,
        ..Default::default()
    };
    w.event(id, EventKind::PressDown, EventPayload::Press(press()));
    w.event(
        id,
        EventKind::MouseUp,
        EventPayload::Mouse(MouseEvent::released(
            at,
            origin + at,
            modifiers,
            MouseButton::Left,
        )),
    );
    w.event(id, EventKind::PressUp, EventPayload::Press(press()));
}
fn state(w: &mut Mounted) -> (u64, Vec<(usize, usize)>, (usize, usize)) {
    w.action(|(s, g)| {
        let snap = g[0].selection_view().snapshot().unwrap();
        let history =
            s.inspect(|store, v| store.history_depth(store.view(v).unwrap().doc).unwrap());
        eprintln!(
            "multi revision={} ranges={:?} primary={} history={history:?} source={:?} status={:?}",
            snap.revision,
            snap.selections.ranges,
            snap.selections.primary,
            snap.rope.to_string(),
            g[0].status.get_untracked()
        );
        (snap.revision, snap.selections.ranges, history)
    })
}
fn boxes(w: &Mounted, kind: &str) -> usize {
    w.multi_boxes
        .iter()
        .filter(|(id, test)| {
            test.as_str() == kind
                && w.left(**id)
                && w.core
                    .measure(**id)
                    .is_some_and(|m| m.frame.size.width > px(0.) && m.frame.size.height > px(0.))
        })
        .count()
}

#[test]
fn alt_click_in_one_paragraph_types_once_at_each_caret_then_escape_clears() {
    let original = "ab cd\r\n\r\nTail __Keep__ &amp;  \r\n";
    with_doc(original, |w| {
        let a = w.position("ab") + 1;
        let b = w.position("cd") + 1;
        w.place(a, a);
        click(w, b, false);
        assert_eq!(state(w), (0, vec![(1, 1), (4, 4)], (0, 0)));
        assert_eq!(boxes(w, "rich-editor-multi-caret"), 2);
        w.type_q();
        assert_eq!(state(w), (1, vec![(2, 2), (6, 6)], (1, 0)));
        let final_bytes = b"aQb cQd\r\n\r\nTail __Keep__ &amp;  \r\n";
        assert_eq!(w.save(), final_bytes);
        w.undo();
        assert_eq!(state(w).1, [(1, 1), (4, 4)]);
        assert_eq!(w.save(), original.as_bytes());
        w.action(|(_, g)| g[0].shell_history(false).unwrap());
        assert_eq!(w.save(), final_bytes);
        assert_eq!(state(w).1, [(2, 2), (6, 6)]);
        w.key("escape");
        assert_eq!(state(w).1, [(6, 6)]);
        assert_eq!(boxes(w, "rich-editor-multi-caret"), 0);
        assert_eq!(state(w).2, (1, 0));
    });
}

#[test]
fn heading_paragraph_and_list_replace_preserve_bom_mixed_endings_and_selection_direction() {
    let original = "\u{feff}## Alpha ###\r\n\r\nbody __Keep__\n\n+  entry\r\n+  next\n";
    with_doc(original, |w| {
        let a = w.position("Alpha");
        let b = w.position("body");
        let c = w.position("entry");
        w.place(a + 3, a + 1);
        click(w, b + 1, false);
        click(w, b + 3, true);
        click(w, c + 4, false);
        click(w, c + 1, true);
        let old = state(w);
        assert_eq!(old.1.len(), 3);
        assert!(old.1[0].0 > old.1[0].1 && old.1[2].0 > old.1[2].1);
        assert_eq!(boxes(w, "rich-editor-extra-selection"), 2);
        w.type_q();
        let edited = "\u{feff}## AQha ###\r\n\r\nbQy __Keep__\n\n+  eQy\r\n+  next\n";
        assert_eq!(w.save(), edited.as_bytes());
        let typed = state(w);
        assert_eq!(typed.0, old.0 + 1);
        assert_eq!(typed.2, (1, 0));
        w.undo();
        assert_eq!(state(w).1, old.1);
        assert_eq!(w.save(), original.as_bytes());
        w.action(|(_, g)| g[0].shell_history(false).unwrap());
        assert_eq!(w.save(), edited.as_bytes());
        let ranges = typed.1;
        w.action(move |(_, g)| {
            g[0].to_source();
            assert!(!g[0].rich_mode.get());
            assert_eq!(
                g[0].selection_view().snapshot().unwrap().selections.ranges,
                ranges
            );
            g[0].to_rich();
            assert!(g[0].rich_mode.get());
            assert_eq!(g[0].session().state().selection().ranges().len(), 3);
        });
    });
}

#[test]
fn a_combined_grapheme_replaces_both_ranges_in_one_revision() {
    let original = "ab cd\r\n\r\nTail __Keep__ &amp;\r\n";
    with_doc(original, |w| {
        let a = w.position("ab");
        let b = w.position("cd");
        w.place(a + 1, a);
        click(w, b, false);
        click(w, b + 1, true);
        let initial = state(w);
        assert_eq!(initial.1, [(1, 0), (3, 4)]);
        let text = "👨‍👩‍👧";
        w.event(
            w.left_sink(),
            EventKind::ChangeText,
            EventPayload::Text {
                text: text.to_owned(),
                count: 1,
            },
        );
        let after = state(w);
        assert_eq!(after.0, initial.0 + 1);
        assert_eq!(after.2, (1, 0));
        let edited = format!("{text}b {text}d\r\n\r\nTail __Keep__ &amp;\r\n");
        assert_eq!(w.save(), edited.as_bytes());
        w.undo();
        assert_eq!(state(w).1, initial.1);
        assert_eq!(w.save(), original.as_bytes());
        w.action(|(_, g)| g[0].shell_history(false).unwrap());
        assert_eq!(w.save(), edited.as_bytes());
    });
}

#[test]
fn backward_and_forward_delete_whole_graphemes_once() {
    for key in ["delete", "backspace"] {
        let original = "ab😀cd\n\nx中y\n";
        with_doc(original, |w| {
            let a = w.position("😀") + if key == "delete" { 0 } else { 2 };
            let b = w.position("中") + if key == "delete" { 0 } else { 1 };
            w.place(a, a);
            click(w, b, false);
            click(w, b, false);
            assert_eq!(state(w).1.len(), 2);
            w.key(key);
            assert_eq!(w.save(), b"abcd\n\nxy\n");
            assert_eq!(state(w).2, (1, 0));
            w.undo();
            assert_eq!(w.save(), original.as_bytes());
        });
    }
}

#[test]
fn overlapping_ranges_merge_once_and_adjacent_selection_is_retained() {
    with_doc("abcdefg xz\n", |w| {
        let a = w.position("abcdefg");
        w.place(a + 1, a + 4);
        click(w, a + 9, false);
        click(w, a + 6, false);
        click(w, a + 3, true);
        assert_eq!(state(w).1, [(6, 1), (9, 9)]);
        w.type_q();
        assert_eq!(w.save(), b"aQg xQz\n");
        assert_eq!(state(w).2, (1, 0));
    });
}

#[test]
fn language_switch_does_not_let_one_caret_delete_while_another_is_at_a_block_edge() {
    use crate::i18n::Language;
    with_doc("abc\n\ndef\n", |w| {
        let a = w.position("abc") + 1;
        w.place(a, a);
        let b = w.position("def");
        click(w, b, false);
        let old = state(w);
        assert_eq!(old, (0, vec![(1, 1), (5, 5)], (0, 0)));
        for (language, expected) in [
            (
                Language::English,
                "Cannot map this change to the source. Original unchanged.",
            ),
            (
                Language::Chinese,
                "多光标中有位置不能安全编辑，所有位置均未写入",
            ),
        ] {
            w.action(move |_| nsh_core::prelude::global::<Language>().set(language));
            w.key("backspace");
            assert_eq!(state(w), old);
            w.action(move |(_, g)| assert_eq!(g[0].status.get_untracked(), expected));
        }
        assert_eq!(w.save(), b"abc\n\ndef\n");
    });
}

#[test]
fn unsafe_member_and_block_edge_cannot_commit_a_subset() {
    let original = "abc\n\ndef\n\nGHI\n";
    for event in ["backspace", "text"] {
        with_doc(original, |w| {
            let a = w.position("abc") + 1;
            let b = w.position("def");
            let c = w.position("GHI");
            w.place(a, a);
            click(w, b, false);
            if event == "text" {
                click(w, c + 1, true);
            }
            let old = state(w);
            assert_eq!(old.1.len(), 2);
            if event == "text" {
                w.type_q();
            } else {
                w.key("backspace");
            }
            assert_eq!(state(w), old);
            assert_eq!(w.save(), original.as_bytes());
        });
    }
}

#[test]
fn adjacent_ranges_delete_as_one_text_run_and_backwards_primary_survives_undo() {
    let original = "abCDxyEF\n\nTail __Keep__\n";
    for key in ["delete", "backspace"] {
        with_doc(original, |w| {
            let a = w.position("abCDxyEF");
            w.place(a + 2, a + 4);
            click(w, a + 6, false);
            click(w, a + 4, true);
            let old = state(w);
            assert_eq!(old, (0, vec![(2, 4), (6, 4)], (0, 0)));
            w.key(key);
            assert_eq!(state(w), (1, vec![(2, 2)], (1, 0)));
            assert_eq!(w.save(), b"abEF\n\nTail __Keep__\n");
            w.undo();
            assert_eq!(state(w).1, old.1);
            assert_eq!(w.save(), original.as_bytes());
            w.key("escape");
            assert_eq!(state(w).1, [(6, 4)]);
            assert_eq!(state(w).2, (0, 1));
        });
    }
}

#[test]
fn text_and_caret_can_type_again_and_keep_each_action_separate() {
    let original = "正文甲\n\n09)  entry\n10)  __Keep__  \n";
    with_doc(original, |w| {
        let a = w.position("正文甲");
        let b = w.position("entry");
        w.place(a + 2, a + 1);
        click(w, b + 2, false);
        let old = state(w);
        assert_eq!(old.1.len(), 2);
        w.type_q();
        let once = "正Q甲\n\n09)  enQtry\n10)  __Keep__  \n";
        assert_eq!(w.save(), once.as_bytes());
        let after = state(w);
        w.event(
            w.left_sink(),
            EventKind::ChangeText,
            EventPayload::Text {
                text: "Q中".to_string(),
                count: 2,
            },
        );
        assert_eq!(state(w).2, (2, 0));
        assert_eq!(
            w.save(),
            "正Q中甲\n\n09)  enQ中try\n10)  __Keep__  \n".as_bytes()
        );
        w.undo();
        assert_eq!(state(w).1, after.1);
        assert_eq!(w.save(), once.as_bytes());
        w.undo();
        assert_eq!(state(w).1, old.1);
        assert_eq!(w.save(), original.as_bytes());
    });
}

#[test]
fn supported_position_next_to_a_fence_does_not_grant_a_partial_edit() {
    let original = "abc\n\n```rs\ncode\n```\n\nTail\n";
    with_doc(original, |w| {
        let a = w.position("abc") + 1;
        let b = w.position("code") + 1;
        w.place(a, a);
        click(w, b, false);
        let old = state(w);
        assert_eq!(old.1.len(), 2);
        w.type_q();
        assert_eq!(state(w), old);
        assert_eq!(w.save(), original.as_bytes());
    });
}

#[test]
fn valid_single_range_command_cannot_bypass_a_live_batch() {
    with_doc("ab cd\n", |w| {
        let a = w.position("ab") + 1;
        let b = w.position("cd") + 1;
        w.place(a, a);
        click(w, b, false);
        let old = state(w);
        assert_eq!(old.1.len(), 2);
        w.action(move |(_, g)| {
            let session = g[0].session();
            let state = session.state();
            let mut tr = state.tr();
            tr.insert_text("solo", Some(b), Some(b));
            assert!(tr.doc_changed());
            let _ = session.dispatch(tr);
        });
        assert_eq!(state(w), old);
        assert_eq!(w.save(), b"ab cd\n");
    });
}

#[test]
fn peer_insertion_rebases_all_carets_before_applying_the_next_batch() {
    with_doc("word\n\nab cd\n", |w| {
        let a = w.position("ab") + 1;
        let b = w.position("cd") + 1;
        w.place(a, a);
        click(w, b, false);
        assert_eq!(state(w), (0, vec![(7, 7), (10, 10)], (0, 0)));
        w.action(|(_, g)| {
            use nsh_base::rich_editor::state::TransactionOrigin;
            let session = g[1].session();
            let state = session.state();
            let mut selection = state.tr();
            selection.set_selection(TextSelection::create(state.doc(), 3, None));
            session.dispatch(selection).unwrap();
            let mut tr = session.state().tr();
            tr.insert_text("X", None, None);
            tr.set_origin(TransactionOrigin::Input);
            session.dispatch(tr).unwrap();
            assert_eq!(g[1].status.get_untracked(), "");
        });
        assert_eq!(state(w), (1, vec![(8, 8), (11, 11)], (1, 0)));
        assert_eq!(w.sessions()[0].state().selection().ranges().len(), 2);
        w.type_q();
        assert_eq!(state(w), (2, vec![(9, 9), (13, 13)], (2, 0)));
        assert_eq!(w.save(), b"woXrd\n\naQb cQd\n");
        w.undo();
        assert_eq!(state(w).1, [(8, 8), (11, 11)]);
        assert_eq!(w.save(), b"woXrd\n\nab cd\n");
    });
}
