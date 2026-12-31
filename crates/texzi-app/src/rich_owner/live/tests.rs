//! What a view remembers about its display, while the text below it changes.
use super::*;
use crate::editor_owner::NativeView;
use std::rc::Rc;

fn caret(at: usize) -> ExternalSelections {
    ExternalSelections {
        primary: 0,
        ranges: vec![(at, at)],
    }
}

/// A live rich view with its caret at `at`, and a second view on the same text.
fn beside(raw: &str, at: usize, test: impl FnOnce(&Rc<NativeView>, &ModeGate, &RichOwner)) {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let source = NativeView::fixture(raw);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.set_live_source(true);
    let now = source.snapshot().unwrap();
    source
        .select(now.revision, now.view_epoch, caret(at))
        .unwrap();
    gate.to_rich();
    assert!(gate.rich_mode.get_untracked(), "{}", gate.status.get());
    let owner = gate.active.borrow().as_ref().unwrap().clone();
    test(&source, &gate, &owner);
}

/// A change in the other view, which the rich one follows.
fn elsewhere(source: &NativeView, owner: &RichOwner, range: Range<usize>, text: &str) {
    let now = source.snapshot().unwrap();
    source
        .edit_scoped(
            now.revision,
            now.view_epoch,
            vec![(range.clone(), text.into())],
            caret(range.start + text.len()),
            InputKind::Structural,
        )
        .unwrap();
    owner.refresh_external().unwrap();
    owner.settle();
}

fn shown(gate: &ModeGate) -> String {
    let state = gate.session().state();
    let head = state.selection().resolved_head();
    head.parent().text_content()
}

fn press(owner: &RichOwner, key: &str) -> bool {
    let taken = owner.input(InputEvent::Key(&KeyEvent::new(key)));
    owner.input(InputEvent::Done);
    taken
}

/// C09. A paragraph without any markup shows a bar and its line ends all the
/// same, so Escape leaves it like every other block.
#[test]
fn escape_leaves_a_block_without_markup_as_well() {
    for (raw, at) in [
        ("A\nB", 1),
        ("甲乙", 3),
        ("- a\n\n  b\n  c", 7),
        ("```\ncode\n```", 6),
        ("|a|b|\n|-|-|\n|c|d|", 2),
        ("# T", 3),
    ] {
        beside(raw, at, |_, gate, owner| {
            let open = || owner.projection.borrow().focused().is_some();
            owner.engage();
            assert!(open(), "{raw:?}");
            let before = owner.current().unwrap();
            assert!(press(owner, "Escape"), "{raw:?}");
            assert!(!open(), "{raw:?}");
            // Nothing is left to do here: the next one is for somebody else.
            assert!(!press(owner, "Escape"), "{raw:?}");
            let after = owner.current().unwrap();
            assert_eq!(after.revision, before.revision);
            assert_eq!(after.selections, before.selections);
            assert!(gate.status.get().is_empty());
            // The next input shows it again.
            press(owner, "ArrowLeft");
            assert!(open(), "{raw:?}");
        });
    }
}

/// C01. The row was opened at byte 5. With 乙 above it, that byte is inside of
/// a character, and the row begins at byte 8.
#[test]
fn a_row_open_as_source_moves_along_with_text_that_changes_above_it() {
    let table = "|ab|c|\n|-|-|\n|d|e|";
    let raw = format!("甲\n\n{table}");
    beside(&raw, 7, |source, gate, owner| {
        gate.edit_row_source().unwrap();
        assert_eq!(shown(gate), "|ab|c|\n|-|-|");
        elsewhere(source, owner, 3..3, "乙");
        assert_eq!(shown(gate), "|ab|c|\n|-|-|", "{}", gate.status.get());
        assert_eq!(owner.current().unwrap().selections, caret(10));
        // Less than there was at the start.
        elsewhere(source, owner, 0..6, "é");
        assert_eq!(shown(gate), "|ab|c|\n|-|-|", "{}", gate.status.get());
        assert_eq!(owner.current().unwrap().selections, caret(6));
        assert_eq!(
            source.snapshot().unwrap().rope.to_string(),
            format!("é\n\n{table}")
        );
    });
}

/// C01. Where every row is as long as the next one, the old byte is the start
/// of another row. It is the row itself that stays open, or none.
#[test]
fn a_row_open_as_source_is_never_exchanged_for_another_one() {
    let raw = "甲\n\n|a|b|\n|-|-|\n|c|d|\n|e|f|\n\n末";
    let row = raw.find("|e|f|").unwrap();
    beside(raw, row + 1, |source, gate, owner| {
        gate.edit_row_source().unwrap();
        assert_eq!(shown(gate), "|e|f|");
        elsewhere(source, owner, row..row, "|x|y|\n");
        assert_eq!(shown(gate), "|e|f|", "{}", gate.status.get());
        elsewhere(source, owner, row..row + 6, "");
        assert_eq!(shown(gate), "|e|f|", "{}", gate.status.get());
        assert!(owner.in_row());
        // It goes, and the one behind it is not opened in its place.
        elsewhere(source, owner, row - 6..row + 5, "|c|字|");
        assert!(!owner.in_row());
        assert_eq!(owner.projection.borrow().opened, Opened::Nothing);
    });
    for (text, other) in [("字", "字"), ("|a|b|\n|-|-|", "|a|b|\n|-|-|"), ("", "")] {
        beside(raw, row + 1, |source, gate, owner| {
            gate.edit_row_source().unwrap();
            elsewhere(source, owner, 0..raw.len(), text);
            assert!(!owner.in_row(), "{text:?}");
            assert_eq!(source.snapshot().unwrap().rope.to_string(), other);
        });
    }
}

/// C01. An image that was opened by hand is held in the same way.
#[test]
fn an_image_open_as_source_moves_along_with_the_text_above_it() {
    let raw = "甲\n\n![a](b.png)\n\n末";
    let at = raw.find('!').unwrap();
    beside(raw, 0, |source, gate, owner| {
        owner.engage();
        let state = gate.session().state();
        let pos = owner.projection.borrow().rich_position(at).unwrap();
        let mut tr = state.tr();
        tr.set_selection(NodeSelection::create(state.doc(), pos));
        gate.session().dispatch(tr).unwrap();
        assert!(owner.open_image(), "{}", gate.status.get());
        assert_eq!(shown(gate), "![a](b.png)");
        elsewhere(source, owner, 3..3, "乙");
        assert_eq!(shown(gate), "![a](b.png)", "{}", gate.status.get());
        elsewhere(source, owner, 0..6, "é");
        assert_eq!(shown(gate), "![a](b.png)", "{}", gate.status.get());
        // Without it nothing is open any more, once the caret is elsewhere.
        elsewhere(source, owner, 4..4 + "![a](b.png)".len(), "字");
        owner
            .select_source(&owner.current().unwrap(), Caret::at(0))
            .unwrap();
        owner.settle();
        assert_eq!(owner.projection.borrow().opened, Opened::Nothing);
    });
}

const SEEDS: u64 = 40;

/// The lines that are open as source because the user asked for them.
fn opened(owner: &RichOwner) -> Option<(Range<usize>, String)> {
    let p = owner.projection.borrow();
    let focus = p.focused()?;
    let open = match (p.opened, &focus.place) {
        (Opened::Row(at), Place::Row { lines }) => {
            // It is a row of a table in this very text.
            let row = p.table_row_at(at).map(|(_, lines)| lines);
            assert_eq!(row.as_ref(), Some(lines), "{:?}", p.source);
            // The line of the alignments can come and go below it.
            lines[0].clone()
        }
        (Opened::Image(at), place) => {
            assert!(place.extent().contains(&at), "{at} {place:?}");
            // The user can write something else there. More lines can join it.
            let image = p.source[at..].starts_with("![");
            image.then(|| at..line_end(&p.source, at))?
        }
        _ => return None,
    };
    let line = line_start(&p.source, open.start)..open.end;
    let text = p.source[line.clone()].to_owned();
    Some((line, text))
}

/// C01. Whatever the other view, undo and redo change around it, what is open is
/// still the row or image that was opened, or it is closed.
#[test]
fn what_is_open_as_source_is_itself_after_any_change_or_closed() {
    const TEXT: &str = "甲乙\n\n|表|é|\n|-|-|\n|丙|丁|\n|戊😀|己|\n\n![图](b.png)\n\n> |庚|辛|\n> |-|-|\n> |壬|癸|\n\n末";
    const WORDS: [&str; 10] = [
        "",
        "字",
        "é",
        "😀",
        "x",
        "|",
        "\\",
        "\n",
        "\n|字|é|\n",
        "|丙|丁|\n",
    ];
    let (mut kept, mut closed) = (0, 0);
    for seed in 1..=SEEDS {
        beside(TEXT, 0, |source, gate, owner| {
            let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut pick = |of: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % of as u64) as usize
            };
            let text = || source.snapshot().unwrap().rope.to_string();
            for step in 0..30 {
                let (old, open) = (text(), opened(owner));
                let mut places: Vec<_> = old.char_indices().map(|(at, _)| at).collect();
                places.push(old.len());
                let at = pick(places.len());
                let around = match pick(12) {
                    0 | 1 => {
                        let current = owner.current().unwrap();
                        let _ = owner.select_source(&current, Caret::at(places[at]));
                        owner.settle();
                        let _ = gate.edit_row_source();
                        false
                    }
                    2 => {
                        owner.plain();
                        let state = gate.session().state();
                        let image = old.find("![").and_then(|at| {
                            let at = owner.projection.borrow().rich_position(at)?;
                            let node = state.doc().node_at(at)?;
                            (node.ty().name() == "image").then_some(at)
                        });
                        if let Some(at) = image {
                            let mut tr = state.tr();
                            tr.set_selection(NodeSelection::create(state.doc(), at));
                            gate.session().dispatch(tr).unwrap();
                            assert!(owner.open_image(), "{}", gate.status.get());
                        }
                        owner.settle();
                        false
                    }
                    kind @ 3..=6 => {
                        let to = (at + pick(if kind == 3 { 30 } else { 3 })).min(places.len() - 1);
                        let word = WORDS[pick(WORDS.len())];
                        elsewhere(source, owner, places[at]..places[to], word);
                        true
                    }
                    kind @ 7..=9 => {
                        owner.history(kind != 9);
                        owner.settle();
                        true
                    }
                    10 => {
                        press(
                            owner,
                            ["Backspace", "Delete", "Enter", "ArrowLeft"][pick(4)],
                        );
                        false
                    }
                    _ => {
                        let text = WORDS[1 + pick(6)];
                        let composed = false;
                        if !owner.input(InputEvent::Text { text, composed }) {
                            let mut tr = gate.session().state().tr();
                            tr.insert_text(text, None, None);
                            let _ = gate.session().dispatch(tr);
                        }
                        owner.input(InputEvent::Done);
                        false
                    }
                };
                let (new, now) = (text(), opened(owner));
                assert_eq!(owner.projection.borrow().source, new);
                let (Some((was, row)), true) = (open, around) else {
                    continue;
                };
                // What differs is above the lines or below them.
                let front = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b);
                let front = front.count();
                let ends = old.bytes().rev().zip(new.bytes().rev());
                let behind = ends.take_while(|(a, b)| a == b).count();
                let above = old.len() - behind.min(old.len() - front) < was.start;
                if !above && front <= was.end {
                    continue;
                }
                let Some((is, now)) = now else {
                    closed += 1;
                    continue;
                };
                kept += 1;
                assert_eq!(now, row, "{seed}/{step} {old:?} {new:?}");
                let from = if above {
                    was.start + new.len() - old.len()
                } else {
                    was.start
                };
                assert_eq!(is.start, from, "{seed}/{step} {old:?} {new:?}");
            }
        });
    }
    println!("{kept} kept, {closed} closed");
    assert!(kept > SEEDS as usize && closed > 0);
}

/// C02. What a cell cannot take leaves the text alone, and the reader can go on
/// in the source of the row, where a bar is what it is.
#[test]
fn an_edit_that_would_move_a_cell_offers_the_source_of_its_row() {
    let raw = "|H|K|\n|-|-|\n|a\\|b|C|";
    let at = raw.find('\\').unwrap() + 1;
    beside(raw, at, |source, gate, owner| {
        let text = || source.snapshot().unwrap().rope.to_string();
        press(owner, "Backspace");
        assert_eq!(text(), raw);
        assert!(
            gate.status.get().contains("单元格"),
            "{}",
            gate.status.get()
        );
        let offer = gate.take_row_offer().expect("an offer");
        assert!(matches!(offer, RowOffer::Refused(_)));
        assert_eq!(gate.take_row_offer(), None);
        gate.accept_row_offer(offer).unwrap();
        assert_eq!(shown(gate), "|a\\|b|C|");
        press(owner, "Backspace");
        assert_eq!(text(), "|H|K|\n|-|-|\n|a|b|C|");
        assert_eq!(gate.take_row_offer(), None);
    });
}
