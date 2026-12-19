//! A pre-existing hard break, not a Shift+Enter in this session.
use super::*;
use crate::quiet_input_tests::run_observed_case;
use nsh_core::platform::Os;
use serde_json::json;

#[test]
fn mounted_backspaces_empty_an_authored_line_and_resume_at_its_original_marker() {
    for (marker, letter, tail, bom, eol) in [
        ("\\", "X", "", false, "\r\n"),
        ("\\", "X", "\n\nTail __keep__ &amp;\n", true, "\n"),
        ("  ", "𠀀", "\n\nTail __keep__ &amp;\n", true, "\r\n"),
        ("  ", "e\u{301}", "", false, "\n"),
    ] {
        let prefix = format!("AB{marker}\n");
        let original = format!("{prefix}{letter}Y{tail}");
        let expected = [
            original.clone(),
            format!("{prefix}{letter}{tail}"),
            format!("{prefix}{tail}"),
            format!("{prefix}C{tail}"),
            format!("{prefix}CD{tail}"),
        ];
        let mut steps = vec![
            json!({"key":"backspace", "raw":expected[1], "save":true}),
            json!({"key":"backspace", "raw":expected[2], "selection":[4,4]}),
            json!({"text":"C", "raw":expected[3], "selection":[5,5]}),
            json!({"text":"D", "raw":expected[4], "selection":[6,6], "save":true}),
        ];
        // Visit the pending state in both directions. Its bytes have a
        // distinct cold interpretation, already tested separately. Only
        // compare cold models after the final line has content again.
        for undo in [true, false, true] {
            for i in 0..4 {
                let index = if undo { 3 - i } else { i + 1 };
                steps.push(json!({"undo":undo, "raw":expected[index]}));
            }
        }
        let case = json!({
            "id":"authored-line-backspace", "source":original, "bom":bom,
            "caretByte":prefix.len()+letter.len()+1, "steps":steps, "final":original
        });
        run_observed_case(&case, eol, Os::Windows, Some(check_cycle));
    }
}

fn check_cycle(source: &NativeView, gate: &ModeGate, step: usize, _: usize) {
    let depth = [0, 1, 2, 3, 4, 3, 2, 1, 0, 1, 2, 3, 4, 3, 2, 1, 0][step];
    assert_eq!(md08_depth(source), (depth, step.min(4) - depth));
    let view = gate.selection_view();
    let snapshot = view.snapshot().unwrap();
    let owner = gate.active.borrow();
    let owner = owner.as_ref().unwrap();
    assert!(owner.status.get().is_empty(), "{}", owner.status.get());
    let state = owner.session.state();
    let raw = snapshot.rope.to_string();
    let first = raw.find('\n').unwrap() + 1;
    let line = raw[first..].split('\n').next().unwrap();
    let byte = first + line.len();
    let pos = 4 + line.encode_utf16().count();
    assert_eq!(snapshot.selections.ranges, [(byte, byte)]);
    assert_eq!(
        (state.selection().anchor(), state.selection().head()),
        (pos, pos)
    );
    if depth == 2 {
        assert!(line.is_empty());
        check_line(owner, first);
    } else {
        assert!(owner.projection.borrow().pending_break.is_none());
        let cold = Projection::parse(state.schema(), raw).unwrap();
        assert_eq!(&cold.doc, state.doc());
        assert_eq!(cold.source_position(pos), Some(byte));
        assert_eq!(cold.rich_position(byte), Some(pos));
    }
    // Test the history of each individual command independent of wall time.
    view.fence();
}

#[test]
fn forward_delete_at_the_start_of_the_last_character_keeps_the_break() {
    let case = json!({
        "id":"authored-line-delete","source":"AB\\\n|X",
        "steps":[
            {"key":"delete","raw":"AB\\\n","selection":[4,4]},
            {"text":"C","raw":"AB\\\nC","selection":[5,5],"save":true},
            {"undo":true,"raw":"AB\\\n","selection":[4,4]},
            {"undo":true,"raw":"AB\\\nX","selection":[4,4]}
        ],
        "final":"AB\\\nX"
    });
    run_observed_case(&case, "\r\n", Os::Windows, None);
}

#[test]
fn collapsed_deletion_cannot_claim_unrelated_or_encoded_source() {
    run(|| {
        for (raw, caret, from, to) in [
            ("AB\\\nX", 2, 4, 5),
            ("AB\\\nXY", 6, 4, 6),
            ("AB\\\n&amp;", 5, 4, 5),
            ("AB\\\n\\*", 5, 4, 5),
            ("AB\\\n**X**", 5, 4, 5),
            ("AB\\\nX", 4, 3, 5),
        ] {
            let source = NativeView::fixture(raw);
            let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            select(&owner, caret);
            let state = owner.session.state();
            let mut tr = state.tr();
            tr.delete(from, to).unwrap();
            let (next, applied) = state.apply_transaction(tr).unwrap();
            let p = owner.projection.borrow();
            assert!(p.terminal_edit(&state, &next, &applied).is_none(), "{raw}");
        }
    });
}
