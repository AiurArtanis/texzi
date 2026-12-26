//! #307. Typing immediately after moving must keep the original cell text.
use super::*;
use crate::quiet_input_tests::run_case;
use serde_json::json;

#[test]
fn direct_tab_and_backtab_append_and_undo_each_edit_on_disk() {
    const RAW: &str = "QA __Keep__ &amp;\n\n| H | K |\n| --- | --- |\n| Alpha | Beta |";
    const BOTH: &str = "QA __Keep__ &amp;\n\n| H | K |\n| --- | --- |\n| Alphaλ | Betaλ |";
    for (key, start, target) in [("tab", "Alpha", "Beta"), ("shift+tab", "Beta", "Alpha")] {
        let first = RAW.replace(start, &format!("{start}λ"));
        for (eol, end) in [("\n", false), ("\r\n", false), ("\n", true)] {
            let mut steps = vec![
                json!({"text":"λ","raw":first,"ownUndo":true,"save":true}),
                json!({"key":key,"raw":first,"unpublished":true,
                       "textContent":target,"offset":target.len()}),
            ];
            if end {
                steps.push(json!({"key":"end","unpublished":true,"textContent":target,
                                  "offset":target.len()}));
            }
            steps.push(json!({"text":"λ","raw":BOTH,"ownUndo":true}));
            run_case(
                &json!({
                    "id":format!("307-{key}-end-{end}"), "source":RAW, "bom":eol=="\r\n",
                    "caretByte":RAW.find(start).unwrap()+start.len(), "steps":steps,
                    "requiresEdit":true,"final":BOTH
                }),
                eol,
            );
        }
    }
}

#[test]
fn tab_keeps_authored_spaces_and_explicit_selection_still_replaces() {
    let raw = "| H | K |\n| --- | --- |\n| A &amp; B |  中 文  |";
    let expected = "| H | K |\n| --- | --- |\n| A &amp; B |  中 文Q  |";
    run_case(
        &json!({
            "id":"307-spaces","source":raw,"caretByte":raw.find("A &amp;").unwrap(),
            "steps":[{"key":"tab","unpublished":true,"textContent":"中 文","offset":3},
                     {"text":"Q","ownUndo":true}],
            "requiresEdit":true,"final":expected
        }),
        "\n",
    );
    let at = raw.find("中 文").unwrap();
    run_case(
        &json!({
            "id":"307-explicit","source":raw,"caretByte":at,"endByte":at+"中 文".len(),
            "steps":[{"text":"Q","ownUndo":true}],
            "requiresEdit":true,"final":"| H | K |\n| --- | --- |\n| A &amp; B |  Q  |"
        }),
        "\r\n",
    );
}

fn press_tab(gate: &ModeGate, backward: bool) {
    let session = gate.session();
    let state = session.state();
    let mut event = KeyEvent::new("Tab");
    event.shift = backward;
    assert!(state.plugins().iter().any(|plugin| {
        plugin.handle_key_down(&state, &event, &mut |tr| session.dispatch(tr).unwrap())
    }));
    assert!(gate.status.get().is_empty(), "{}", gate.status.get());
}

#[test]
fn tab_lands_after_formatted_text_and_terminal_atom_across_rows_without_publishing() {
    runtime(|| {
        let raw = "| H | **中😀** |\r\n| --- | --- |\r\n| 末 $x$ |  |\r\n";
        let source = NativeView::fixture(raw);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        select(&gate, 0, 0, 0);
        let before = body_audit(&source);
        let old = gate.session().state();
        let header = old.doc().child(0).child(0).child(1).child(0);
        assert!(!header.child(0).marks().is_empty());
        let body = old.doc().child(0).child(1).child(0).child(0);
        let atom = body.last_child().unwrap();
        assert!(atom.is_atom() && !atom.is_text());
        gate.selection_view().set_composing(true);
        press_tab(&gate, false);
        assert_eq!(
            gate.session().state().selection().to_json(),
            old.selection().to_json()
        );
        gate.selection_view().set_composing(false);
        for (backward, row, col) in [
            (false, 0, 1),
            (false, 1, 0),
            (false, 1, 1),
            (true, 1, 0),
            (true, 0, 1),
        ] {
            press_tab(&gate, backward);
            let state = gate.session().state();
            let start = cell_position(old.doc(), 0, row, col).unwrap();
            let at = old.doc().resolve(start).unwrap();
            let end = at.end(at.depth);
            assert_eq!(state.selection().cursor().unwrap().pos, end);
            assert_eq!(body_audit(&source), before);
        }
    });
}
