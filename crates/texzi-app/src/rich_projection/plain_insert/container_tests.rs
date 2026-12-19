use super::*;
use crate::rich_projection::{FULL_PARSE_COUNT, manager};
use nsh_base::rich_editor::state::{EditorState, EditorStateConfig, TransactionOrigin};

mod literal_pipe;
mod pipe_backspace;
mod seeded;
mod table_open;
mod table_word;
mod verbatim_line;

const CASES: &[(&str, &str, &str)] = &[
    (
        "ordered",
        "09) Alphabet\n10) next",
        "doc/orderedList/listItem/paragraph",
    ),
    (
        "nested",
        "- outer\n  - Alphabet\n  - child\n- next",
        "doc/bulletList/listItem/bulletList/listItem/paragraph",
    ),
    (
        "empty-item",
        "+ Alphabet\n+ ",
        "doc/bulletList/listItem/paragraph",
    ),
    ("quote", "> Alphabet\n> stay", "doc/blockquote/paragraph"),
    (
        "table",
        "| A | B |\n| :--- | ---: |\n| Alphabet |  |",
        "doc/table/tableRow/tableCell/paragraph",
    ),
];

fn draft(container: &str) -> String {
    format!(
        "前言 [Jump][id]\n\n{container}\n\nTail __keep__ &amp; [Jump][id]\n\n[id]: <./guide> 't'\n"
    )
}

fn compare(local: &Projection, full: &Projection) {
    assert_eq!(local.source, full.source);
    assert_eq!(local.doc, full.doc);
    assert_eq!(local.blocks.len(), full.blocks.len());
    for (a, b) in local.blocks.iter().zip(&full.blocks) {
        assert_eq!((&a.source, a.opaque), (&b.source, b.opaque));
        assert_eq!(&a.text_map.units[..], &b.text_map.units[..]);
        assert_eq!(&a.list_empty_offsets, &b.list_empty_offsets);
    }
    for pos in 0..=local.doc.content().size() {
        assert_eq!(
            local.source_position(pos),
            full.source_position(pos),
            "pos={pos}"
        );
    }
    for byte in 0..=full.source.len() {
        assert_eq!(
            local.rich_position(byte),
            full.rich_position(byte),
            "byte={byte}"
        );
    }
}

#[test]
fn complete_container_reimport_matches_fresh_anchors_before_and_after_warming() {
    let schema = manager().schema().clone();
    for &(id, raw, _) in CASES {
        for eol in ["\n", "\r\n"] {
            let mut expected = draft(raw).replace('\n', eol);
            let mut p = Projection::parse(&schema, expected.clone()).unwrap();
            // Read every empty cell and item before applying both signs of
            // displacement. A stale cache can otherwise pass the first edit.
            compare(&p, &Projection::parse(&schema, expected.clone()).unwrap());
            for (remove, add) in [("", "中"), ("中p", ""), ("h", "中文字")] {
                let start = expected.find("Al").unwrap() + 2;
                let end = start + remove.len();
                assert_eq!(&expected[start..end], remove);
                let state =
                    EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone()))
                        .unwrap();
                let mut tr = state.tr();
                tr.insert_text(add, p.rich_position(start), p.rich_position(end));
                tr.set_origin(TransactionOrigin::Input);
                let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
                let (edit, local) = project(&p, tr.doc(), step)
                    .unwrap_or_else(|| panic!("expected a local edit in {id} {eol:?} {remove:?}"));
                assert_eq!(edit, (start..end, add.into()));
                expected.replace_range(start..end, add);
                let count = FULL_PARSE_COUNT.get();
                let (edits, actual) = p
                    .transaction_edits_with_projection(tr.doc(), std::slice::from_ref(&tr))
                    .unwrap();
                assert_eq!(FULL_PARSE_COUNT.get(), count, "{id}");
                assert_eq!(edits, [edit]);
                let full = Projection::parse(&schema, expected.clone()).unwrap();
                compare(&local, &full);
                p = actual.unwrap();
                compare(&p, &full);
            }
        }
    }
}

#[test]
fn real_container_replacement_keeps_selection_history_and_file_spelling() {
    for &(id, raw, path) in CASES {
        for reverse in [false, true] {
            let case = serde_json::json!({
                "id":format!("core-container-{id}-{reverse}"),
                "source":draft(&raw.replace("Alphabet","Al‹ph›abet")),
                "final":draft(&raw.replace("Alphabet","Al中abet")),
                "bom":true,"reverseSelection":reverse,"requiresEdit":true,
                "steps":[{"text":"中","ownUndo":true,"path":path}],
            });
            for eol in ["\n", "\r\n"] {
                crate::quiet_input_tests::run_case(&case, eol);
            }
        }
    }
}

#[test]
fn container_accents_need_complete_graphemes_at_both_seams() {
    let schema = manager().schema().clone();
    for (before, suffix, local) in [
        ("", "pha", true),
        ("n\u{303}", "pha", true),
        ("", "\u{345}pha", false),
        ("n", "\u{345}pha", false),
    ] {
        // U+0345 is alphabetic but extends the previous grapheme.
        let source = draft(&format!("- Al{before}{suffix}\n- next"));
        let start = source.find("Al").unwrap() + 2;
        let end = start + before.len();
        let p = Projection::parse(&schema, source.clone()).unwrap();
        let state =
            EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone())).unwrap();
        let mut tr = state.tr();
        let add = "a\u{308}\u{301}";
        tr.insert_text(
            add,
            Some(p.rich_position(start).unwrap()),
            Some(p.rich_position(end).unwrap()),
        );
        let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
        let candidate = project(&p, tr.doc(), step);
        assert_eq!(candidate.is_some(), local, "{source:?}");
        if let Some((edit, actual)) = candidate {
            assert_eq!(edit, (start..end, add.to_owned()));
            let mut expected = source;
            expected.replace_range(start..end, add);
            compare(&actual, &Projection::parse(&schema, expected).unwrap());
        }
    }
}

#[test]
fn labels_task_markers_mixed_syntax_and_container_edges_require_full_validation() {
    let schema = manager().schema().clone();
    for (container, at) in [
        ("- Alphabet [Jump][id]", 2),
        ("- [x] Alphabet", 2),
        ("- Alphabet\n  ~~~\n  held\n  ~~~", 2),
        ("> Alphabet **stay**", 2),
        ("- Alphabet", 0),
        ("| A | B |\n| --- | --- |\n| Alphabet | [Jump][id] |", 2),
    ] {
        let text = draft(container);
        let start = text.find("Alphabet").unwrap() + at;
        let p = Projection::parse(&schema, text).unwrap();
        let state =
            EditorState::create(EditorStateConfig::new(schema.clone()).doc(p.doc.clone())).unwrap();
        let pos = p.rich_position(start).unwrap();
        let mut tr = state.tr();
        tr.insert_text("Q", Some(pos), Some(pos));
        let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
        assert!(project(&p, tr.doc(), step).is_none(), "{container}");
    }
}

// Reuse the mounted editor and Store history, forcing all mapping caches
// warm between edits. The oracle never supplies the next live projection.
#[test]
fn a08_mixed_editor_sequences_match_cold_import_after_every_command() {
    use crate::{editor_owner::NativeView, quiet_input_tests, rich_owner::ModeGate};
    use nsh_base::editor::ExternalDocument;
    use serde_json::json;

    fn check(source: &NativeView, gate: &ModeGate, step: usize, full_parses: usize) {
        let snapshot = source.snapshot().unwrap();
        let state = gate.session().state();
        let revision = snapshot.revision;
        eprintln!("A08_CHECK step={step} revision={revision} parse_calls={full_parses}");
        if step == 1 || step == 3 {
            assert_eq!(full_parses, 0, "expected local word edit");
        } else if step == 2 {
            assert!(full_parses > 0, "Tab requires full structural validation");
        }
        let fresh = Projection::parse(state.schema(), snapshot.rope.to_string()).unwrap();
        let positions: Vec<_> = (0..=fresh.doc.content().size()).collect();
        gate.with_visible_projection(revision, |live| {
            assert_eq!(live.doc, *state.doc());
            compare(live, &fresh);
            assert_eq!(
                live.sidebar_source_positions(&positions),
                fresh.sidebar_source_positions(&positions)
            );
        })
        .expect("current projection");
        if revision > 0 {
            assert!(gate.with_visible_projection(revision - 1, |_| ()).is_none());
        }
        let caret = state.selection().head();
        let byte = fresh.source_position(caret).expect("source caret");
        assert_eq!(fresh.rich_position(byte), Some(caret));
        let active = gate.selection_view().snapshot().unwrap();
        assert_eq!(active.revision, revision);
        // A hard break and the following leaf can share a caret. The
        // default source edge precedes the indentation, whereas the edit
        // ends just after it. Both edges must resolve to the same caret.
        let suffix = fresh.source.find("ta\n+ ").expect("unchanged suffix");
        assert_eq!(fresh.rich_position(suffix), Some(caret));
        assert_eq!(active.selections.ranges, [(suffix, suffix)]);
    }

    let source = "首 [ref][id] &amp;\n\n+ Alpha\n+ Beta\n+ \n\n| A | B |\n| --- | --- |\n| kiwi |  |\n\nTail __guard__ [next][id]\n\n[id]: <./a> 'T'\n";
    for (seed, branch, result) in [
        (
            "indent-break",
            vec![json!({"key":"shift+enter"}), json!({"text":"Ω"})],
            "  + Be汉猫\\\n    Ω\n  + ta",
        ),
        (
            "outdent",
            vec![json!({"key":"shift+tab"})],
            "+ Be汉猫\n+ ta",
        ),
    ] {
        let mut steps = vec![
            json!({"text":"汉"}),
            json!({"key":"tab"}),
            json!({"text":"猫"}),
        ];
        steps.extend(branch);
        steps.extend([
            json!({"key":"enter"}),
            json!({"text":"空"}),
            json!({"key":"backspace"}),
        ]);
        for step in &mut steps {
            step["ownUndo"] = true.into();
        }
        let case = json!({
            "id":format!("A08-{seed}"),"source":source,"caretByte":source.find("Beta").unwrap()+2,
            "bom":true,"steps":steps,"exactKeySequence":true,"requiresEdit":true,
            "final":source.replace("+ Beta",result)
        });
        for eol in ["\n", "\r\n"] {
            quiet_input_tests::run_observed_case(
                &case,
                eol,
                nsh_core::platform::Os::Windows,
                Some(check),
            );
        }
    }
}
