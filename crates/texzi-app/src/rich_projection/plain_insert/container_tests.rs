use super::*;
use crate::rich_projection::{FULL_PARSE_COUNT, manager};
use nsh_base::rich_editor::state::{EditorState, EditorStateConfig, TransactionOrigin};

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
