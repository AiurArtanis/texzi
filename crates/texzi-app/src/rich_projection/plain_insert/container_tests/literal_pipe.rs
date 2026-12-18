use super::*;
use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use nsh_base::{editor::ExternalDocument, rich_editor::state::TextSelection};

#[test]
fn word_inside_a_literal_pipe_line_preserves_every_mapping_and_history_step() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let line = "中文 English 😀 | 0123456789 xxxx";
    for mut raw in [
        format!("{line}\n\nTail __keep__\n\n"),
        draft(line).replace('\n', "\r\n"),
        format!("前言\r\n\n{line}\n\n"),
    ] {
        let source = NativeView::fixture(&raw);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        assert!(gate.rich_mode.get());
        let session = gate.session();
        let view = gate.selection_view();
        let mut at = raw.find("xxxx").unwrap() + 1;
        let mut byte = raw[..at].replace("\r\n", "\n").len();
        let rev = view.snapshot().unwrap().revision;
        let pos = gate
            .with_visible_projection(rev, |p| p.rich_position(byte).unwrap())
            .unwrap();
        let state = session.state();
        let mut select = state.tr();
        select.set_selection(TextSelection::create(state.doc(), pos, Some(pos)));
        session.dispatch(select).unwrap();
        seeded::check(&gate, &raw, (byte, byte));
        for text in ["X", "中", "e\u{301}", "R"].into_iter().cycle().take(200) {
            view.fence();
            let rev = view.snapshot().unwrap().revision;
            let mut tr = session.state().tr();
            tr.insert_text(text, None, None);
            tr.set_origin(TransactionOrigin::Input);
            let count = FULL_PARSE_COUNT.get();
            session.dispatch(tr).unwrap();
            assert_eq!(view.snapshot().unwrap().revision, rev + 1);
            assert_eq!(
                FULL_PARSE_COUNT.get(),
                count,
                "full parse at {at} + {text:?}"
            );
            let mut next = raw.clone();
            next.insert_str(at, text);
            let caret = byte + text.len();
            view.fence();
            seeded::check(&gate, &next, (caret, caret));
            gate.shell_history(true).unwrap();
            seeded::check(&gate, &raw, (byte, byte));
            gate.shell_history(false).unwrap();
            seeded::check(&gate, &next, (caret, caret));
            raw = next;
            byte = caret;
            at += text.len();
        }
    }
}

#[test]
fn a_literal_pipe_does_not_allow_splitting_a_grapheme_or_a_marked_leaf() {
    let schema = manager().schema().clone();
    for line in ["ab\u{345}c | other", "**abc** | other", "ab | [cd][id]"] {
        let raw = draft(line);
        let byte = raw.find("ab").unwrap() + if line.starts_with("ab\u{345}") { 2 } else { 1 };
        let p = Projection::parse(&schema, raw).unwrap();
        let state =
            EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone())).unwrap();
        let pos = p.rich_position(byte).unwrap();
        let mut tr = state.tr();
        tr.insert_text("X", Some(pos), Some(pos));
        let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
        assert!(project(&p, tr.doc(), step).is_none(), "{line}");
    }
}
