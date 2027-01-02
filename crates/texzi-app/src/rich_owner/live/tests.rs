//! What a view remembers about its display, while the text below it changes.
use super::*;
use crate::editor_owner::{NativeView, Rewrite};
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
    unseen(source, range, text);
    owner.refresh_external().unwrap();
    owner.settle();
}

/// The same before the rich view hears of it.
fn unseen(source: &NativeView, range: Range<usize>, text: &str) {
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

/// N01. Each sign is a piece of its own for the text engine, which takes the
/// square of their number: a key in a paragraph of 4,000 lines took a second. So
/// a long one has its signs around the caret, wherever that goes.
#[test]
fn a_paragraph_of_thousands_of_lines_has_its_signs_around_the_caret() {
    use nsh_base::rich_editor::state::DecorationKind;
    for (line, lines, each) in [
        ("words", 200, 1),
        ("words", 257, 1),
        ("words", 5_000, 1),
        ("\\-words", 5_000, 2),
        ("**w**", 5_000, 3),
    ] {
        let raw = vec![line; lines].join("\n");
        beside(&raw, 1, |_, _, owner| {
            owner.engage();
            let plugin = crate::rich_owner::live_marks::plugin(owner.id);
            for at in [1, raw.len() / 2, raw.len(), 1] {
                let current = owner.current().unwrap();
                owner.select_source(&current, Caret::at(at)).unwrap();
                owner.settle();
                let state = owner.session.state();
                let head = state.selection().head();
                let set = plugin.decorations(&state).unwrap();
                let (bar, signs): (Vec<_>, Vec<_>) = set
                    .iter()
                    .partition(|mark| matches!(mark.kind, DecorationKind::Node { .. }));
                assert_eq!(bar.len(), 1);
                let all = lines * each - 1;
                let before = signs.iter().filter(|mark| mark.from < head).count();
                let behind = signs.len() - before;
                if lines < 300 {
                    // All of them, up to 256.
                    assert_eq!(signs.len(), all, "{at}");
                    continue;
                }
                assert!(signs.len() < 400, "{line:?} {at}: {}", signs.len());
                // Those on both sides of the caret, as far as there are any.
                assert!(before >= 128 || at == 1, "{line:?} {at}: {before}");
                assert!(behind >= 128 || at == raw.len(), "{line:?} {at}: {behind}");
                let reach = line.len() + 1;
                let near = signs.iter().any(|mark| mark.from.abs_diff(head) <= reach);
                assert!(near, "{line:?} {at}");
            }
            if lines < 300 {
                return;
            }
            // Nothing moves below a pointer that is down.
            let signs = || plugin.decorations(&owner.session.state()).unwrap();
            let before = signs();
            owner.input(InputEvent::PointerDown { clicks: 1 });
            let current = owner.current().unwrap();
            owner
                .select_source(&current, Caret::at(raw.len() / 2))
                .unwrap();
            assert!(signs().iter().eq(before.iter()));
            owner.input(InputEvent::PointerUp);
            assert!(!signs().iter().eq(before.iter()));
            // So the second click of two goes by the caret of the first one.
            assert!(owner.input(InputEvent::PointerDown { clicks: 2 }));
            owner.input(InputEvent::PointerUp);
            assert!(!owner.input(InputEvent::PointerDown { clicks: 2 }));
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

/// C01. Another view takes the row away. What is in front of it stays as it was,
/// and the next row begins at the same byte: that one was never opened.
#[test]
fn a_row_that_goes_in_another_view_leaves_its_source_to_no_other_one() {
    let raw = "|H|K|\n|-|-|\n|a|b|\n|c|d|";
    let typed = "|H|K|\n|-|-|\n|c\\||d|";
    // The line with the break behind it or in front of it, the same seen one
    // character further, and the row with another one written over it.
    let gone = [(12..18, ""), (11..17, ""), (13..19, ""), (10..16, "")];
    let over = [(12..17, "|c|d|"), (13..16, "c|d"), (12..18, "|c|d|\n")];
    for (range, text) in gone.into_iter().chain(over) {
        beside(raw, 13, |source, gate, owner| {
            gate.edit_row_source().unwrap();
            assert_eq!(shown(gate), "|a|b|");
            if text == "c|d" {
                // All of the row was selected, and only the difference written.
                let now = source.snapshot().unwrap();
                let all = ExternalSelections {
                    primary: 0,
                    ranges: vec![(12, 17)],
                };
                source.select(now.revision, now.view_epoch, all).unwrap();
            }
            elsewhere(source, owner, range.clone(), text);
            assert_eq!(owner.projection.borrow().opened, Opened::Nothing);
            assert!(!owner.in_row(), "{range:?} {text:?}");
            // In a cell a bar is text.
            let current = owner.current().unwrap();
            owner.select_source(&current, Caret::at(14)).unwrap();
            owner.settle();
            assert_eq!(shown(gate), "c");
            let composed = false;
            assert!(owner.input(InputEvent::Text {
                text: "|",
                composed
            }));
            owner.input(InputEvent::Done);
            let now = source.snapshot().unwrap().rope.to_string();
            let rest = if text.is_empty() { "" } else { "\n|c|d|" };
            assert_eq!(now, format!("{typed}{rest}"), "{range:?} {text:?}");
        });
    }
}

/// C01. Several edits can be there before the view hears of the first. Each one
/// says where the row went.
#[test]
fn a_row_open_as_source_is_followed_through_every_edit_that_was_missed() {
    let raw = "|H|K|\n|-|-|\n|a|b|\n|a|b|\n|a|b|";
    let second = 18..23;
    for (edits, open) in [
        // The one above it goes: three equal rows, and it is the first of two.
        (vec![(12..18, "")], Some(12)),
        (vec![(12..18, ""), (0..0, "甲\n\n")], Some(17)),
        (vec![(20..21, "x"), (12..18, "")], Some(12)),
        (vec![(23..29, ""), (18..18, "|x|y|\n")], Some(24)),
        // It goes itself, and another one comes.
        (vec![(18..24, "")], None),
        (vec![(18..24, ""), (18..18, "|a|b|\n")], None),
        (vec![(12..18, ""), (12..18, "")], None),
        // Two halves of it are no row, and neither is one with more behind it.
        (vec![(20..20, "\n")], None),
        (vec![(23..23, "|x|y|")], None),
        (vec![(23..24, "")], None),
        (vec![(17..18, "")], None),
    ] {
        beside(raw, second.start + 1, |source, gate, owner| {
            gate.edit_row_source().unwrap();
            for (range, text) in &edits {
                unseen(source, range.clone(), text);
            }
            owner.refresh_external().unwrap();
            owner.settle();
            let opened = owner.projection.borrow().opened;
            let wanted = open.map_or(Opened::Nothing, Opened::Row);
            assert_eq!(opened, wanted, "{edits:?}");
            assert_eq!(owner.in_row(), open.is_some(), "{edits:?}");
        });
    }
}

/// C01. The text and the caret can be what they were when the view hears of the
/// edits. What was open can be another thing all the same.
#[test]
fn a_row_that_went_is_not_open_when_the_same_text_is_back() {
    let raw = "|H|K|\n|-|-|\n|a|b|\n|a|b|\n|a|b|";
    for (edits, open) in [
        // All of the row but its first bar goes, and the next one comes up.
        (vec![(13..19, ""), (18..18, "|a|b|\n")], false),
        (
            vec![(0..0, "x"), (14..20, ""), (19..19, "|a|b|\n"), (0..1, "")],
            false,
        ),
        // Above it, below it and in another cell of it.
        (vec![(0..0, "甲\n\n"), (0..5, "")], true),
        (vec![(18..24, ""), (18..18, "|a|b|\n")], true),
        (vec![(15..16, "x"), (15..16, "b")], true),
    ] {
        beside(raw, 13, |source, gate, owner| {
            gate.edit_row_source().unwrap();
            for (range, text) in &edits {
                unseen(source, range.clone(), text);
            }
            let text = || source.snapshot().unwrap().rope.to_string();
            assert_eq!(text(), raw);
            owner.refresh_external().unwrap();
            owner.settle();
            let opened = owner.projection.borrow().opened;
            let wanted = if open {
                Opened::Row(12)
            } else {
                Opened::Nothing
            };
            assert_eq!(opened, wanted, "{edits:?}");
            assert_eq!(owner.in_row(), open, "{edits:?}");
            assert_eq!(owner.current().unwrap().selections, caret(13));
            // A bar is text in a cell, and the border of one in an open row.
            let composed = false;
            assert!(owner.input(InputEvent::Text {
                text: "|",
                composed
            }));
            owner.input(InputEvent::Done);
            let bar = if open { "||" } else { "|\\|" };
            let now = format!("{}{bar}{}", &raw[..12], &raw[13..]);
            assert_eq!(text(), now, "{edits:?}");
        });
    }
    // Other line ends in the file are no other text.
    beside(raw, 13, |source, gate, owner| {
        gate.edit_row_source().unwrap();
        let before = owner.revision.get_untracked();
        assert!(
            source
                .convert_line_endings(texzi_document::Eol::CrLf)
                .unwrap()
        );
        owner.refresh_external().unwrap();
        owner.settle();
        assert!(owner.revision.get_untracked() > before);
        assert!(owner.in_row());
    });
    // And so it is when this view takes back an edit that changed nothing.
    beside(raw, 13, |source, gate, owner| {
        let now = source.snapshot().unwrap();
        let moved = vec![(12..18, String::new()), (24..24, "|a|b|\n".into())];
        source
            .edit_scoped(
                now.revision,
                now.view_epoch,
                moved,
                caret(0),
                InputKind::Structural,
            )
            .unwrap();
        owner.refresh_external().unwrap();
        owner.engage();
        gate.edit_row_source().unwrap();
        owner
            .select_source(&owner.current().unwrap(), Caret::at(13))
            .unwrap();
        owner.settle();
        // Where the undo puts the caret as well.
        assert_eq!(owner.current().unwrap().selections, caret(13));
        assert_eq!(owner.projection.borrow().opened, Opened::Row(12));
        owner.history(true);
        owner.settle();
        assert_eq!(source.snapshot().unwrap().rope.to_string(), raw);
        assert!(!owner.in_row(), "{}", gate.status.get());
        assert_ne!(owner.projection.borrow().opened, Opened::Row(12));
    });
}

/// C01, C11. The same for an image that was opened and for two equal diagrams.
#[test]
fn an_image_and_a_diagram_that_went_are_not_the_ones_in_the_same_text() {
    let raw = "![a](u)\n\n![a](u)\n\n末";
    beside(raw, 0, |source, gate, owner| {
        owner.engage();
        let state = gate.session().state();
        let pos = owner.projection.borrow().rich_position(0).unwrap();
        let mut tr = state.tr();
        tr.set_selection(NodeSelection::create(state.doc(), pos));
        gate.session().dispatch(tr).unwrap();
        assert!(owner.open_image(), "{}", gate.status.get());
        owner
            .select_source(&owner.current().unwrap(), Caret::at(1))
            .unwrap();
        owner.settle();
        assert_eq!(owner.projection.borrow().opened, Opened::Image(0));
        unseen(source, 1..10, "");
        unseen(source, 7..7, "\n\n![a](u)");
        assert_eq!(source.snapshot().unwrap().rope.to_string(), raw);
        owner.refresh_external().unwrap();
        owner.settle();
        assert_eq!(owner.projection.borrow().opened, Opened::Nothing);
    });
    let diagram = "~~~mermaid\nflowchart LR\n A --> B\n~~~";
    let raw = format!("甲\n\n{diagram}\n\n{diagram}\n\n末");
    beside(&raw, 0, |source, _, owner| {
        let first = 5..5 + diagram.len();
        let second = first.end + 2..first.end + 2 + diagram.len();
        let id = |at: &Range<usize>| owner.projection.borrow().identity(at);
        let (a, b) = (id(&first), id(&second));
        unseen(source, first.start..second.start, "");
        unseen(source, first.end..first.end, &format!("\n\n{diagram}"));
        assert_eq!(source.snapshot().unwrap().rope.to_string(), raw);
        owner.refresh_external().unwrap();
        // The second one moved up, and what stands there now is new.
        assert_eq!(id(&first), b);
        assert!(![a, b].contains(&id(&second)));
    });
}

/// C11. A view hears of each edit, or of several at once. Each one is judged by
/// the text that it was made in, so both ways end with the same diagram or with
/// another one.
#[test]
fn a_diagram_is_the_same_one_however_many_edits_come_at_once() {
    let raw = "甲\n\n~~~mermaid\nflowchart LR\n A --> B\n~~~\n\n末";
    // By bytes of the block. All words of it are written over in two parts.
    let (code, arrow) = (11..24, 24..32);
    let mut cases = Vec::new();
    for (at, text, same) in [
        // Blanks behind the code, in front of it, between its lines, and in
        // front of the fence.
        (32, " ", false),
        (32, "\n\n", false),
        (33, "\n", false),
        (33, "  ", false),
        (11, " ", false),
        (10, "\n", false),
        (24, " ", false),
        // A word that stays.
        (32, " x", true),
        (33, "x\n", true),
        (11, "x ", true),
        (10, "\nx", true),
        (24, "x\n", true),
        // The fences are no code, whatever they say.
        (10, " x", false),
        (33, "~", false),
    ] {
        let start = |from: usize| from + if from >= at { text.len() } else { 0 };
        let end = |to: usize| to + if to > at { text.len() } else { 0 };
        let all = vec![
            (start(code.start)..end(code.end), "flowchart TD\n"),
            (start(arrow.start)..end(arrow.end), " C -->["),
        ];
        cases.push((vec![vec![(at..at, text)], all], same));
    }
    let all = |by: usize| {
        vec![
            (code.start + by..code.end + by, "flowchart TD\n"),
            (arrow.start + by..arrow.end + by, " C -->["),
        ]
    };
    // A new first line comes letter by letter. A word comes and goes again.
    let line = vec![vec![(10..10, "\n")], vec![(11..11, "x")], all(2)];
    let word = vec![vec![(32..32, " x")], vec![(33..34, "")], all(0)];
    cases.extend([(line, true), (word, false), (vec![all(0)], false)]);
    for (steps, same) in cases {
        for at_once in [false, true] {
            beside(raw, 0, |source, _, owner| {
                let id = || {
                    let p = owner.projection.borrow();
                    let end = p.source.rfind("\n\n末").unwrap();
                    p.identity(&(5..end))
                };
                let before = id();
                for edits in &steps {
                    let edits = edits
                        .iter()
                        .map(|(at, text)| (at.start + 5..at.end + 5, (*text).to_owned()));
                    let now = source.snapshot().unwrap();
                    let (revision, epoch) = (now.revision, now.view_epoch);
                    let kind = InputKind::Structural;
                    source
                        .edit_scoped(revision, epoch, edits.collect(), caret(0), kind)
                        .unwrap();
                    if !at_once {
                        owner.refresh_external().unwrap();
                        id();
                    }
                }
                owner.refresh_external().unwrap();
                assert_eq!(id() == before, same, "{steps:?} at once: {at_once}");
            });
        }
    }
}

/// C01. Whatever the user writes in the opened row belongs to it, and also what
/// is taken back.
#[test]
fn a_row_stays_open_while_its_own_user_writes_all_of_it_anew() {
    let raw = "|H|K|\n|-|-|\n|a|b|\n|c|d|";
    beside(raw, 13, |source, gate, owner| {
        gate.edit_row_source().unwrap();
        let type_over = |from: usize, to: usize, text: &str| {
            let current = owner.current().unwrap();
            let all = Caret {
                anchor: from,
                head: to,
            };
            owner.select_source(&current, all).unwrap();
            let composed = false;
            assert!(owner.input(InputEvent::Text { text, composed }));
            owner.input(InputEvent::Done);
        };
        type_over(12, 17, "|x|y|");
        assert_eq!(shown(gate), "|x|y|", "{}", gate.status.get());
        type_over(12, 12, "|");
        assert_eq!(shown(gate), "||x|y|");
        type_over(18, 18, "z");
        assert_eq!(shown(gate), "||x|y|z");
        for text in ["||x|y|", "|x|y|", "|a|b|"] {
            owner.history(true);
            owner.settle();
            assert_eq!(shown(gate), text, "{}", gate.status.get());
            assert!(owner.in_row());
        }
        assert_eq!(source.snapshot().unwrap().rope.to_string(), raw);
    });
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
        // Another one that is written over it is not open.
        elsewhere(source, owner, 4..4 + "![a](b.png)".len(), "![c](d.png)");
        assert_eq!(owner.projection.borrow().opened, Opened::Nothing);
        assert_ne!(shown(gate), "![c](d.png)");
    });
    // The next one comes to the same byte.
    let raw = "甲\n\n![a](b.png)\n\n![c](d.png)\n\n末";
    beside(raw, 0, |source, gate, owner| {
        owner.engage();
        let state = gate.session().state();
        let pos = owner.projection.borrow().rich_position(at).unwrap();
        let mut tr = state.tr();
        tr.set_selection(NodeSelection::create(state.doc(), pos));
        gate.session().dispatch(tr).unwrap();
        assert!(owner.open_image(), "{}", gate.status.get());
        elsewhere(source, owner, at..at + "![a](b.png)\n\n".len(), "");
        assert_eq!(owner.projection.borrow().opened, Opened::Nothing);
        assert_ne!(shown(gate), "![c](d.png)");
    });
}

const SEEDS: u64 = 40;

/// A row or an image that is open because the user asked for it, and where the
/// line begins that it is in.
struct Open {
    top: usize,
    line: Range<usize>,
}

fn opened(owner: &RichOwner) -> Option<Open> {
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
    Some(Open {
        top: line_start(&p.source, open.start),
        line: open,
    })
}

/// A name for each byte of a text, which stays with it through every edit.
struct Names {
    now: Vec<u32>,
    last: u32,
    /// Undo and Redo bring the same bytes back.
    states: HashMap<StateToken, Vec<u32>>,
}

impl Names {
    fn write(&mut self, range: Range<usize>, len: usize) {
        let first = self.last + 1;
        self.last += len as u32;
        self.now.splice(range, first..=self.last);
    }

    /// The first and the last byte of what is open, and the breaks around it.
    fn of(&self, open: &Open) -> [Option<u32>; 4] {
        let Open { top, line } = open;
        let places = [
            Some(line.start),
            line.end.checked_sub(1),
            top.checked_sub(1),
            Some(line.end),
        ];
        places.map(|at| at.and_then(|at| self.now.get(at).copied()))
    }
}

/// C01. Whatever the other view, undo and redo change, what is open is still the
/// row or image that was opened, or it is closed.
#[test]
fn what_is_open_as_source_is_itself_after_any_change_or_closed() {
    const TEXT: &str = "甲乙\n\n|表|é|\n|-|-|\n|丙|丁|\n|丙|丁|\n|戊😀|己|\n\n![图](b.png)\n\n> |庚|辛|\n> |-|-|\n> |壬|癸|\n\n末";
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
            let token = || source.body_snapshot().unwrap().token;
            let revision = || source.snapshot().unwrap().revision;
            let mut names = Names {
                now: (0..TEXT.len() as u32).collect(),
                last: TEXT.len() as u32,
                states: HashMap::new(),
            };
            names.states.insert(token(), names.now.clone());
            for step in 0..30 {
                let (old, open, before) = (text(), opened(owner), revision());
                let was = open.map(|open| names.of(&open));
                let mut places: Vec<_> = old.char_indices().map(|(at, _)| at).collect();
                places.push(old.len());
                let at = pick(places.len());
                let kind = pick(13);
                match kind {
                    0 | 1 => {
                        let current = owner.current().unwrap();
                        let _ = owner.select_source(&current, Caret::at(places[at]));
                        owner.settle();
                        let _ = gate.edit_row_source();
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
                    }
                    3..=7 => {
                        // Up to three edits at once, also of whole lines.
                        for _ in 0..1 + pick(3) * usize::from(kind == 7) {
                            let old = text();
                            let mut places: Vec<_> = old.char_indices().map(|(at, _)| at).collect();
                            places.push(old.len());
                            let at = pick(places.len());
                            let to =
                                (at + pick(if kind == 3 { 30 } else { 3 })).min(places.len() - 1);
                            let mut range = places[at]..places[to];
                            if kind == 6 {
                                let line = line_start(&old, range.start);
                                range = line..(line_end(&old, line) + 1).min(old.len());
                            }
                            let word = WORDS[pick(WORDS.len())];
                            unseen(source, range.clone(), word);
                            if old[range.clone()] != *word {
                                names.write(range, word.len());
                            }
                            names.states.insert(token(), names.now.clone());
                        }
                        owner.refresh_external().unwrap();
                        owner.settle();
                    }
                    8..=10 => {
                        owner.history(kind != 10);
                        owner.settle();
                    }
                    11 => {
                        press(
                            owner,
                            ["Backspace", "Delete", "Enter", "ArrowLeft"][pick(4)],
                        );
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
                    }
                }
                let (new, now) = (text(), opened(owner));
                assert_eq!(owner.projection.borrow().source, new);
                match names.states.get(&token()) {
                    Some(known) => names.now = known.clone(),
                    None => {
                        for made in before..revision() {
                            let steps = source.rewrites(made, made + 1).unwrap();
                            let [Rewrite::Edits { edits, .. }] = &steps[..] else {
                                panic!("one edit")
                            };
                            for (range, len) in edits.iter().rev() {
                                names.write(range.clone(), *len);
                            }
                        }
                        names.states.insert(token(), names.now.clone());
                    }
                }
                assert_eq!(names.now.len(), new.len());
                let (Some(was), 3..=10) = (was, kind) else {
                    continue;
                };
                let Some(open) = now else {
                    closed += 1;
                    continue;
                };
                // Another view leaves the line both its ends. What this view takes
                // back can be all of it, but it begins where it began.
                let is = names.of(&open);
                let itself = is[..2] == was[..2];
                let back = kind >= 8 && (is[0] == was[0] || is[2] == was[2]);
                assert!(itself || back, "{seed}/{step} {old:?} {new:?}");
                kept += 1;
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
        assert!(matches!(offer, RowOffer::Refused(..)));
        assert_eq!(gate.take_row_offer(), None);
        gate.accept_row_offer(offer).unwrap();
        assert_eq!(shown(gate), "|a\\|b|C|");
        press(owner, "Backspace");
        assert_eq!(text(), "|H|K|\n|-|-|\n|a|b|C|");
        assert_eq!(gate.take_row_offer(), None);
    });
}

/// C02. The offer is about one row and one text. It opens that row from wherever
/// the caret is by then, and nothing after another edit.
#[test]
fn an_offer_of_a_row_is_for_that_row_and_for_the_text_it_was_made_for() {
    let raw = "|H|K|\n|-|-|\n|a\\|b|C|\n|c|d|\n\n末 **尾**\n\n![图](b.png)";
    let at = raw.find('\\').unwrap() + 1;
    let refuse = |gate: &ModeGate, owner: &RichOwner| {
        let html = "";
        assert!(owner.input(InputEvent::Paste { text: "\\", html }));
        owner.input(InputEvent::Done);
        gate.take_row_offer().expect("an offer")
    };
    for away in ["|c|", "末", "尾", "|H|", "![图]"] {
        beside(raw, at - 1, |source, gate, owner| {
            let offer = refuse(gate, owner);
            let place = raw.find(away).unwrap() + 1;
            if away.starts_with('!') {
                owner.plain();
                let state = gate.session().state();
                let pos = owner.projection.borrow().rich_position(place - 1).unwrap();
                let mut tr = state.tr();
                tr.set_selection(NodeSelection::create(state.doc(), pos));
                gate.session().dispatch(tr).unwrap();
            } else {
                let caret = Caret::at(raw.find(away).unwrap() + usize::from(away.starts_with('|')));
                owner
                    .select_source(&owner.current().unwrap(), caret)
                    .unwrap();
            }
            owner.settle();
            gate.accept_row_offer(offer).unwrap();
            assert_eq!(shown(gate), "|a\\|b|C|", "{away}");
            assert_eq!(owner.current().unwrap().selections, caret(at - 1));
            assert_eq!(source.snapshot().unwrap().rope.to_string(), raw);
        });
    }
    beside(raw, at - 1, |source, gate, owner| {
        let offer = refuse(gate, owner);
        // The same row is another one now, and then there is none at the place.
        for (range, text) in [(0..0, "甲\n\n"), (0..raw.len(), "字")] {
            elsewhere(source, owner, range, text);
            let error = gate.accept_row_offer(offer).unwrap_err();
            assert!(error.contains("失效"), "{error}");
            assert!(!owner.in_row());
        }
    });
}
