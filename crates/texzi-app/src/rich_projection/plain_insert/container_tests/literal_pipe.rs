use super::*;
use crate::{editor_owner::NativeView, rich_owner::ModeGate};
use nsh_base::{editor::ExternalDocument, rich_editor::state::TextSelection};

#[test]
fn a_word_insertion_cannot_turn_a_leading_rule_into_hidden_frontmatter_on_reopen() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    for (line, padding) in [
        ("ab | cd", 131055),
        ("ab z cd", 131055),
        ("ab | cd", 131054),
    ] {
        let raw = format!("---\nk: {}\n\n{line}\n\n---\n\nTail", "a".repeat(padding));
        let at = raw.find(line).unwrap() + 1;
        let crosses = padding == 131055;
        assert_eq!(at, padding + 10);
        let mut edited = raw.clone();
        edited.insert(at, 'X');
        let source = NativeView::fixture(&raw);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        let session = gate.session();
        let view = gate.selection_view();
        let state = session.state();
        assert_ne!(state.doc().child(0).ty().name(), "yamlFrontmatter");
        let cold = Projection::parse(state.schema(), edited.clone()).unwrap();
        assert_eq!(cold.doc.child(0).ty().name() == "yamlFrontmatter", crosses);
        let rev = view.snapshot().unwrap().revision;
        let pos = gate
            .with_visible_projection(rev, |p| p.rich_position(at).unwrap())
            .unwrap();
        let mut select = state.tr();
        select.set_selection(TextSelection::create(state.doc(), pos, Some(pos)));
        session.dispatch(select).unwrap();
        view.fence();
        let mut tr = session.state().tr();
        tr.insert_text("X", None, None);
        tr.set_origin(TransactionOrigin::Input);
        let count = FULL_PARSE_COUNT.get();
        let result = session.dispatch(tr);
        let calls = FULL_PARSE_COUNT.get() - count;
        let snap = view.snapshot().unwrap();
        let live = session.state();
        let depth =
            view.inspect(|store, id| store.history_depth(store.view(id).unwrap().doc).unwrap());
        eprintln!(
            "HEADER_LIMIT line={line:?} at={at} full={calls} revision={} history={depth:?} live={} candidate={} status={}",
            snap.revision,
            live.doc().child(0).ty().name(),
            cold.doc.child(0).ty().name(),
            gate.status.get()
        );
        if crosses {
            assert_eq!(snap.revision, rev);
            assert_eq!(depth, (0, 0));
            assert_eq!(snap.selections.ranges, [(at, at)]);
            assert!(live.doc() == state.doc());
            assert!(view.current_body().unwrap().to_utf8() == raw.as_bytes());
            assert!(!gate.status.get().is_empty());
        } else {
            result.unwrap();
            assert_eq!(snap.revision, rev + 1);
            assert_eq!(depth, (1, 0));
            assert_eq!(snap.selections.ranges, [(at + 1, at + 1)]);
            assert!(live.doc() == &cold.doc);
            assert!(view.current_body().unwrap().to_utf8() == edited.as_bytes());
            view.fence();
            gate.shell_history(true).unwrap();
            assert!(view.current_body().unwrap().to_utf8() == raw.as_bytes());
            assert_eq!(view.snapshot().unwrap().selections.ranges, [(at, at)]);
            gate.shell_history(false).unwrap();
            assert!(view.current_body().unwrap().to_utf8() == edited.as_bytes());
            assert!(session.state().doc() == &cold.doc);
        }
    }
}

#[test]
fn only_a_settled_header_can_be_reused_across_a_body_insert() {
    let schema = manager().schema().clone();
    for (prefix, local) in [
        ("---\nk: value\n---\n\n", true),
        ("--- \t\nunsettled\n\n", false),
        ("---\nk: open\n\n", false),
        ("----\n\n", true),
    ] {
        for body in ["ab | cd", "ab z cd"] {
            let mut raw = format!("{prefix}{body}\n\ntail");
            let at = prefix.len() + 1;
            let p = Projection::parse(&schema, raw.clone()).unwrap();
            let state =
                EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone()))
                    .unwrap();
            let pos = p.rich_position(at).unwrap();
            let mut tr = state.tr();
            tr.insert_text("X", Some(pos), Some(pos));
            let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
            let candidate = project(&p, tr.doc(), step);
            assert_eq!(candidate.is_some(), local, "{raw}");
            if let Some((_, actual)) = candidate {
                raw.insert(at, 'X');
                compare(&actual, &Projection::parse(&schema, raw).unwrap());
            }
        }
    }
}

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
fn blank_tail_blocks_do_not_turn_a_full_line_import_into_a_local_hit() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    for eol in ["\n", "\r\n"] {
        for terminal in [0, 1, 2, 4] {
            let raw = format!("ab | cd{}", eol.repeat(terminal));
            let source = NativeView::fixture(&raw);
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            gate.to_rich();
            let session = gate.session();
            let state = session.state();
            assert_eq!(state.doc().child_count(), 1 + terminal / 2);
            let mut select = state.tr();
            select.set_selection(TextSelection::create(state.doc(), 2, Some(2)));
            session.dispatch(select).unwrap();
            seeded::check(&gate, &raw, (1, 1));
            let mut tr = session.state().tr();
            tr.insert_text("X", None, None);
            tr.set_origin(TransactionOrigin::Input);
            let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
            let rev = source.snapshot().unwrap().revision;
            gate.with_visible_projection(rev, |p| {
                assert_eq!(p.blocks[0].source, 0..7);
                // A one-line text proof must never be reported as a smaller
                // block reimport. Additional blank nodes remain structural.
                assert!(
                    BlockEdit::plan(
                        BlockKind::Paragraph,
                        &p.source,
                        p.blocks[0].source.clone(),
                        1..1,
                        "X",
                    )
                    .is_err()
                );
                assert_eq!(project(p, tr.doc(), step).is_some(), terminal < 2);
            })
            .unwrap();
            let count = FULL_PARSE_COUNT.get();
            session.dispatch(tr).unwrap();
            assert_eq!(
                FULL_PARSE_COUNT.get() - count,
                usize::from(terminal >= 2),
                "{raw:?}"
            );
            seeded::check(&gate, &raw.replace("ab", "aXb"), (2, 2));
        }
    }
}

#[test]
fn a_valid_literal_insertion_rejects_stale_or_styled_block_witnesses() {
    let schema = manager().schema().clone();
    let mut p = Projection::parse(&schema, "abc | word\n\ntail".into()).unwrap();
    let state =
        EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone())).unwrap();
    let mut tr = state.tr();
    tr.insert_text("X", Some(2), Some(2));
    let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
    assert!(project(&p, tr.doc(), step).is_some());
    // Keep the raw bytes, map, old doc and transaction identical. Replace only
    // the block witness with an equal-sized but inconsistent cached paragraph.
    let size = p.blocks[0].node.node_size();
    for (stale, leaves, marked) in [
        ("abc | worX", 1, false),
        ("**abc | word**", 1, true),
        ("ab**c** | word", 3, false),
    ] {
        let doc = Projection::parse(&schema, stale.into()).unwrap();
        let node = doc.doc.child(0);
        assert_eq!(node.node_size(), size);
        assert_eq!(node.child_count(), leaves);
        assert_eq!(!node.child(0).marks().is_empty(), marked);
        p.blocks[0].node = node.clone();
        assert!(project(&p, tr.doc(), step).is_none(), "{stale}");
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
