use super::*;
use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use nsh_base::{editor::ExternalDocument, rich_editor::state::TextSelection};

const HEADER: &str = "| A | B |\n| :--- | ---: |\n";
const ROW: &str = "| 中文 | **bold** 甲xxxx乙 |";

fn table() -> String {
    format!("{HEADER}{}\n", [ROW; 8].join("\n"))
}

#[test]
fn repeated_table_rows_match_cold_projection_and_history_at_all_three_sites() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    for (rows, site, eol) in [
        (8, 0, "\n"),
        (8, 3, "\r\n"),
        (8, 7, "\n"),
        (16, 0, "\n"),
        (16, 7, "\r\n"),
        (16, 15, "\n"),
    ] {
        let mut raw = format!("{HEADER}{}", format!("{ROW}\n").repeat(rows)).replace('\n', eol);
        let mut local = 0;
        let source = NativeView::fixture(&raw);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        let session = gate.session();
        let view = gate.selection_view();
        let mut disk = raw.match_indices("xxxx").nth(site).unwrap().0 + 1;
        let mut byte = raw[..disk].replace("\r\n", "\n").len();
        let pos = gate
            .with_visible_projection(view.snapshot().unwrap().revision, |p| {
                p.rich_position(byte).unwrap()
            })
            .unwrap();
        let state = session.state();
        let mut select = state.tr();
        select.set_selection(TextSelection::create(state.doc(), pos, Some(pos)));
        session.dispatch(select).unwrap();
        seeded::check(&gate, &raw, (byte, byte));
        for (turn, text) in ["X", "中", "e\u{301}", "R"]
            .into_iter()
            .cycle()
            .take(200)
            .enumerate()
        {
            view.fence();
            let rev = view.snapshot().unwrap().revision;
            let mut tr = session.state().tr();
            tr.insert_text(text, None, None);
            tr.set_origin(TransactionOrigin::Input);
            let count = FULL_PARSE_COUNT.get();
            session.dispatch(tr).unwrap();
            assert_eq!(view.snapshot().unwrap().revision, rev + 1);
            // The original 8-row draft reaches the cost boundary on input 88.
            // Keep typing through the transition, including across Undo/Redo.
            let reimported = FULL_PARSE_COUNT.get() == count;
            assert_eq!(
                reimported,
                rows == 16 || turn < 87,
                "{rows} rows, row {site}, turn {turn}, {text:?}"
            );
            local += usize::from(reimported);
            let mut next = raw.clone();
            next.insert_str(disk, text);
            let caret = byte + text.len();
            view.fence();
            seeded::check(&gate, &next, (caret, caret));
            gate.shell_history(true).unwrap();
            seeded::check(&gate, &raw, (byte, byte));
            gate.shell_history(false).unwrap();
            seeded::check(&gate, &next, (caret, caret));
            disk += text.len();
            byte = caret;
            raw = next;
        }
        eprintln!(
            "TABLE_ROW rows={rows} site={site} local={local} edits=200 cold=600 undo=200 redo=200"
        );
    }
}

#[test]
fn table_word_keeps_mixed_endings_alignment_and_unselected_marks_on_disk() {
    let raw = table().replacen(ROW, "|  | **left** 同样 |", 1);
    let byte = raw.find("xxxx").unwrap() + 2;
    let mut expected = raw.clone();
    expected.insert_str(byte, "e\u{301}");
    for (id, eol) in [("lf", "\n"), ("crlf", "\r\n"), ("mixed", "\n")] {
        let disk = |text: &str| {
            let marked = format!("\u{feff}{text}");
            if id == "mixed" {
                marked.replacen('\n', "\r\n", 5)
            } else {
                marked.replace('\n', eol)
            }
        };
        let case = serde_json::json!({
            "id":format!("table-row-local-{id}"),
            "source":raw,"originalDisk":disk(&raw),"caretByte":byte,
            "finalDisk":disk(&expected),"requiresEdit":true,
            "steps":[{"text":"e\u{301}","ownUndo":true,"path":"doc/table/tableRow/tableCell/paragraph"}],
        });
        crate::quiet_input_tests::run_case(&case, eol);
    }
}

#[test]
fn table_row_witnesses_reject_changed_neighbours_bad_maps_and_syntax() {
    let schema = manager().schema().clone();
    let raw = table();
    let at = raw.find("xxxx").unwrap() + 2;
    let mut p = Projection::parse(&schema, raw.clone()).unwrap();
    let state =
        EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone())).unwrap();
    let pos = p.rich_position(at).unwrap();
    let mut tr = state.tr();
    tr.insert_text("X", Some(pos), Some(pos));
    let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
    let (edit, local) = project(&p, tr.doc(), step).unwrap();
    let mut edited = raw.clone();
    edited.insert(at, 'X');
    assert_eq!(edit, (at..at, "X".into()));
    compare(&local, &Projection::parse(&schema, edited.clone()).unwrap());
    for wrong in [
        edited.replacen("xxXxx", "xxYxx", 1),
        edited.replacen("xxxx", "xxxY", 1),
        edited.replacen("| A |", "| C |", 1),
    ] {
        let unrelated = Projection::parse(&schema, wrong).unwrap();
        assert!(project(&p, &unrelated.doc, step).is_none());
    }
    for (byte, end, text) in [
        (at, at, "|"),
        (at, at, " "),
        (at, at, "*"),
        (at, at, "\n"),
        (at, at + 1, "Y"),
        (
            raw.find("bold").unwrap() + 1,
            raw.find("bold").unwrap() + 1,
            "Z",
        ),
    ] {
        let mut alt = state.tr();
        alt.insert_text(text, p.rich_position(byte), p.rich_position(end));
        let edit = alt.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
        assert!(
            project(&p, alt.doc(), edit).is_none(),
            "{byte}..{end} + {text:?}"
        );
    }
    // Corrupt one other cell in this witness without changing the target
    // offset or the original row text. Selection lookup alone must not suffice.
    let start = raw.find("中文").unwrap();
    p.blocks[0].text_map.units.edit(|units| {
        let u = units.iter_mut().find(|u| u.source.start == start).unwrap();
        u.source.start += 1;
    });
    assert_eq!(p.rich_position(at), Some(pos));
    assert!(project(&p, tr.doc(), step).is_none());
}

#[test]
fn a_table_edit_needing_more_context_still_takes_the_normal_import_path() {
    let schema = manager().schema().clone();
    let raw = table();
    for (doc, offset) in [
        (format!("前言\n\n{raw}"), 1),
        (format!("{raw}\nTail"), 1),
        (raw.replacen("xxxx", "x\u{345}xxx", 1), 1),
        (raw.replacen("中文", "[link](./next)", 1), 1),
        (raw.replacen("xxxx", "12", 1), 1),
        (raw.replacen("xxxx", "1x", 1), 1),
        (raw.replacen("xxxx", "x2", 1), 1),
    ] {
        let byte = doc.find("甲").unwrap() + "甲".len() + offset;
        let p = Projection::parse(&schema, doc).unwrap();
        let state =
            EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone())).unwrap();
        let mut tr = state.tr();
        let point = p.rich_position(byte).unwrap();
        tr.insert_text("X", Some(point), Some(point));
        let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
        assert!(project(&p, tr.doc(), step).is_none());
        let count = FULL_PARSE_COUNT.get();
        let (edits, actual) = p
            .transaction_edits_with_projection(tr.doc(), std::slice::from_ref(&tr))
            .unwrap();
        assert!(FULL_PARSE_COUNT.get() > count);
        assert_eq!(edits, [(byte..byte, "X".into())]);
        let mut raw = p.source.clone();
        raw.insert(byte, 'X');
        compare(&actual.unwrap(), &Projection::parse(&schema, raw).unwrap());
    }
}

#[test]
fn supplementary_letter_moves_the_next_identical_row_by_four_bytes_and_two_utf16_units() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let raw = table();
    let byte = raw.find("xxxx").unwrap() + 1;
    let later = raw.match_indices("xxxx").nth(1).unwrap().0 + 1;
    let source = NativeView::fixture(&raw);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    let view = gate.selection_view();
    let session = gate.session();
    let point = |at| {
        gate.with_visible_projection(view.snapshot().unwrap().revision, |p| {
            let pos = p.rich_position(at).unwrap();
            assert_eq!(p.source_position(pos), Some(at));
            pos
        })
        .unwrap()
    };
    let (before, after) = (point(byte), point(later));
    let state = session.state();
    let mut select = state.tr();
    select.set_selection(TextSelection::create(state.doc(), before, Some(before)));
    session.dispatch(select).unwrap();
    view.fence();
    let mut tr = session.state().tr();
    tr.insert_text("𠀀", None, None);
    tr.set_origin(TransactionOrigin::Input);
    let count = FULL_PARSE_COUNT.get();
    session.dispatch(tr).unwrap();
    assert_eq!(FULL_PARSE_COUNT.get(), count);
    view.fence();
    let mut expected = raw.clone();
    expected.insert(byte, '𠀀');
    seeded::check(&gate, &expected, (byte + 4, byte + 4));
    assert_eq!(point(later + 4), after + 2);
    gate.shell_history(true).unwrap();
    seeded::check(&gate, &raw, (byte, byte));
    assert_eq!(point(later), after);
    gate.shell_history(false).unwrap();
    seeded::check(&gate, &expected, (byte + 4, byte + 4));
    assert_eq!(point(later + 4), after + 2);
}
