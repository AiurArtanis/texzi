use super::{Projection, list_items, manager};
use serde_json::json;

#[test]
fn entity_spellings_preserve_authored_bytes_history_and_reopen() {
    for (kind, spelling, byte) in [
        ("named", "&amp;", 6),
        ("decimal", "&#38;", 6),
        ("escape", r"\&", 3),
    ] {
        let paragraph = format!("A{spelling}B");
        assert_eq!(&paragraph[byte..], "B");
        for duplicate in [false, true] {
            let prefix = if duplicate {
                format!("{paragraph}\n\n")
            } else {
                String::new()
            };
            for reverse in [false, true] {
                let case = json!({
                    "id":format!("core-entity-{kind}-{byte}-{duplicate}-{reverse}"),
                    "source":format!("{prefix}A{spelling}‹B›"),
                    "final":format!("{prefix}A{spelling}C"),
                    "bom":duplicate, "reverseSelection":reverse, "requiresEdit":true,
                    "steps":[{"text":"C","ownUndo":true,"path":"doc/paragraph"}],
                });
                for eol in ["\n", "\r\n"] {
                    crate::quiet_input_tests::run_case(&case, eol);
                }
            }
        }
    }
}

#[test]
fn repeated_empty_list_queries_measure_actual_gfm_input() {
    let source = "ordinary text\n\n- first\n- \n\n".to_owned() + &"next paragraph\n\n".repeat(256);
    let empty = source.find("- \n").unwrap() + 2;
    list_items::ITEM_SOURCE_INPUT.set((0, 0));
    let projection = Projection::parse(manager().schema(), source.clone()).unwrap();
    assert_eq!(list_items::ITEM_SOURCE_INPUT.take(), (0, 0));
    for (label, byte) in [("ordinary", 3), ("empty", empty)] {
        list_items::ITEM_SOURCE_INPUT.set((0, 0));
        let pos = projection.rich_position(byte).expect("mapped query");
        for _ in 1..8 {
            assert_eq!(projection.rich_position(byte), Some(pos));
        }
        let (calls, bytes) = list_items::ITEM_SOURCE_INPUT.get();
        eprintln!(
            "QUERY_WORK subject={label} requests=8 source_bytes={} calls={calls} parsed_bytes={bytes} rich={pos}",
            source.len()
        );
        assert_eq!((calls, bytes), (0, 0));
    }
}

#[test]
fn full_document_parse_work_per_rich_replacement() {
    use super::FULL_PARSE_COUNT;
    use crate::{editor_owner::NativeView, rich_owner::ModeGate};
    use nsh_base::{
        editor::ExternalDocument,
        rich_editor::state::{TextSelection, TransactionOrigin},
    };

    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let mut expected = String::new();
    let filler = " unchanged words with space".repeat(16);
    for row in 0..129 {
        if row == 96 {
            expected.push_str("[resource label][RefKey]\n\n[RefKey]: <./asset.md> 'keep'\n\n");
        }
        expected.push_str(&format!("row{row:03} abracadabra{filler}\n\n"));
    }
    // Keep the last numbered paragraph at the actual end of the document.
    expected.truncate(expected.len() - 2);
    let view = NativeView::fixture(&expected);
    let gate = ModeGate::new(view.clone(), view.sibling().unwrap());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let session = gate.session();
    let schema = session.state().schema().clone();
    let mut full = Projection::parse(&schema, expected.clone()).unwrap();
    let mut plain_counts = Vec::new();
    for (case, row, input) in [
        ("first", 0, "XY"),
        ("middle", 64, "中文"),
        ("last", 128, "END"),
        ("markdown-asterisk", 32, "*"),
    ] {
        // Select "rac" between two word characters in the named paragraph.
        let prefix = format!("row{row:03} ab");
        let start = expected.find(&prefix).unwrap() + prefix.len();
        let end = start + 3;
        assert_eq!(&expected[start..end], "rac");
        let from = full.rich_position(start).unwrap();
        let to = full.rich_position(end).unwrap();
        let state = session.state();
        let mut select = state.tr();
        select.set_selection(TextSelection::create(state.doc(), to, Some(from)));
        session.dispatch(select).unwrap();
        let before = gate.selection_view().snapshot().unwrap();
        assert_eq!(before.selections.ranges, [(end, start)]);

        let mut tr = session.state().tr();
        tr.insert_text(input, None, None);
        tr.set_origin(TransactionOrigin::Input);
        // Count only this dispatch, excluding opening, selection and the full
        // reconstruction used as an independent oracle after collecting it.
        let count_before = FULL_PARSE_COUNT.get();
        session.dispatch(tr).unwrap();
        let count = FULL_PARSE_COUNT.get() - count_before;
        eprintln!(
            "PROJECTION_WORK subject={case} dispatches=1 source_bytes={} top_level_blocks={} replaced_bytes={} inserted_bytes={} full_parse_calls={count}",
            expected.len(),
            full.doc.child_count(),
            end - start,
            input.len(),
        );
        assert_eq!(gate.status.get(), "", "{case}");
        if case == "markdown-asterisk" {
            assert!(
                count > 0,
                "the Markdown punctuation must reach the full parser"
            );
            assert_eq!(plain_counts, [0, 0, 0]);
        } else {
            plain_counts.push(count);
        }
        expected.replace_range(start..end, input);
        assert_eq!(view.current_body().unwrap().to_utf8(), expected.as_bytes());
        let after = gate.selection_view().snapshot().unwrap();
        let caret = start + input.len();
        assert_eq!(after.revision, before.revision + 1);
        assert_eq!(after.selections.ranges, [(caret, caret)]);
        full = Projection::parse(&schema, expected.clone()).unwrap();
        let actual = session.state();
        assert_eq!(actual.doc(), &full.doc, "{case}");
        let rich_caret = full.rich_position(caret).unwrap();
        assert_eq!(actual.selection().anchor(), rich_caret);
        assert_eq!(actual.selection().head(), rich_caret);

        let label_byte = expected.find("resource label").unwrap();
        let label_pos = full.rich_position(label_byte + 1).unwrap();
        let at = actual.doc().resolve(label_pos).unwrap();
        let label = at.parent().child(0);
        assert_eq!(label.text(), Some("resource label"));
        assert!(label.marks().iter().any(|m| {
            m.ty.name() == "link"
                && m.attrs["href"].as_str() == Some("./asset.md")
                && m.attrs["title"].as_str() == Some("keep")
        }));
    }
}

#[test]
fn composition_before_a_heading_rule_keeps_the_original_undo_boundaries() {
    let tail = "\n\nTail __keep__\n";
    for cancel in [false, true] {
        let mut steps = vec![
            json!({"text":"#","raw":format!("#abc{tail}")}),
            json!({"composing":true,"value":"x","unpublished":true}),
            json!({"sink":"#x","unpublished":true}),
            json!({"sink":if cancel {"#"} else {"# "},"unpublished":true}),
        ];
        if cancel {
            steps.push(json!({"composing":false,"value":"","unpublished":true}));
        } else {
            steps.extend([
                json!({"composing":false,"value":"","raw":format!("# abc{tail}"),"path":"doc/heading"}),
                json!({"undo":true,"path":"doc/paragraph","raw":format!("#&#32;abc{tail}")}),
                json!({"undo":true,"raw":format!("abc{tail}")}),
                json!({"undo":false,"raw":format!("#&#32;abc{tail}")}),
                json!({"undo":false,"raw":format!("# abc{tail}")}),
            ]);
        }
        let case = json!({
            "id":format!("core-ime-heading-cancel-{cancel}"),"source":format!("|abc{tail}"),
            "bom":true, "requiresEdit":true,"steps":steps,
            "final":format!("{}{tail}",if cancel { "#abc" } else { "# abc" }),
        });
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(&case, eol);
        }
    }
}

#[test]
fn deleting_a_space_on_either_underscore_edge_preserves_unrelated_markers() {
    for (marks, stars) in [("__", "**"), ("_", "*")] {
        for (key, gap) in [("delete", "| "), ("backspace", " |")] {
            for (side, text, result) in [
                (
                    "before",
                    format!("word{gap}{marks}左{marks}"),
                    format!("word{stars}左{stars}"),
                ),
                (
                    "after",
                    format!("{marks}右{marks}{gap}word"),
                    format!("{stars}右{stars}word"),
                ),
            ] {
                for (kind, prefix, suffix) in [("h", "## ", " ###"), ("p", "", "")] {
                    let draft = |word: &str| {
                        format!(
                            "{prefix}__keep__ 基线 {word} [Ref][id] &amp;{suffix}\n\nTail __guard__\n\n[id]: <./a> 'T'\n"
                        )
                    };
                    let case = serde_json::json!({
                        "id":format!("edge-{kind}-{side}-{key}-{}",marks.len()),
                        "source":draft(&text),"final":draft(&result),
                        "requiresEdit":true,"bom":true,"exactKeySequence":true,
                        "steps":[{"key":key,"ownUndo":true}]
                    });
                    for eol in ["\n", "\r\n"] {
                        crate::quiet_input_tests::run_case(&case, eol);
                    }
                }
            }
        }
    }
}

#[test]
fn unterminated_fence_body_edits_keep_literal_space_and_final_eol() {
    for (fence, body) in [
        ("~~~Rust", "b|eta\n"),
        ("  ~~~~Rust", "  汉|字  \n  ~~~\n\n"),
    ] {
        let draft = format!("QA-before\n\n{fence}\n{body}");
        let case = serde_json::json!({
            "id":"literal-unclosed-fence",
            "source":draft,"final":draft.replace('|',"Q"),
            "requiresEdit":true,"bom":true,
            "steps":[{"text":"Q","ownUndo":true,"path":"doc/codeBlock"}]
        });
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(&case, eol);
        }
    }
}

#[test]
fn indented_code_enter_preserves_line_prefix_and_blank_line_typing() {
    for (prefix, other) in [
        ("    ", "\t"),
        ("\t", "    "),
        (" \t", "\t"),
        ("  \t", "   \t"),
        ("   \t", "    "),
    ] {
        for eol in ["\n", "\r\n"] {
            for (line, after, steps) in [
                (
                    "be|ta",
                    format!("be\n{prefix}ta"),
                    json!([{"key":"enter","ownUndo":true,"save":true,"path":"doc/codeBlock"}]),
                ),
                (
                    "beta|",
                    format!("beta\n{prefix}Q"),
                    json!([{"key":"enter","ownUndo":true,"save":true,"path":"doc/codeBlock"},{"text":"Q","save":true,"path":"doc/codeBlock"}]),
                ),
            ] {
                let src =
                    format!("前 __Q__\n\n{prefix}{line}\n{other}other\n\nTail __Keep__ &amp;\n");
                crate::quiet_input_tests::run_case(
                    &json!({
                        "id":"indent-code-enter","bom":true,"source":src,"requiresEdit":true,
                        "final":src.replace(line, &after),"steps":steps
                    }),
                    eol,
                );
            }
        }
    }
}

#[test]
fn angle_link_label_edit_keeps_destination_and_bare_neighbor() {
    let url = "https://example.invalid/path";
    for (marked, changed, steps) in [
        ("pa|th", "paqth", json!([{"text":"q","ownUndo":true}])),
        ("pa|th", "pth", json!([{"key":"backspace","ownUndo":true}])),
        ("pa|th", "pah", json!([{"key":"delete","ownUndo":true}])),
        ("pa‹th›", "paq", json!([{"text":"q","ownUndo":true}])),
        (
            "pa|th",
            "pa中文th",
            json!([
                {"composing":true,"value":"zhongwen","unpublished":true},
                {"sink":"zhongwen","unpublished":true},{"sink":"中文","unpublished":true},
                {"composing":false,"value":"","ownUndo":true}
            ]),
        ),
    ] {
        let tail = format!("，https://example.invalid/other。\n\n__QA-tail__ <{url}>\n");
        let src = format!("<https://example.invalid/{marked}>{tail}");
        let expected = format!("[https://example.invalid/{changed}](<{url}>){tail}");
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(
                &json!({
                    "id":"angle-label","bom":true,"source":src,"requiresEdit":true,"final":expected,
                    "steps":steps,"reverseSelection":true
                }),
                eol,
            );
        }
    }
}

#[test]
fn angle_mail_and_mixed_case_scheme_keep_the_original_target() {
    for (before, after) in [
        (
            "<q|a@example.invalid>",
            "[qqa@example.invalid](<mailto:qa@example.invalid>)",
        ),
        (
            "<HtTp://Example.invalid/pa|th>",
            "[HtTp://Example.invalid/paqth](<HtTp://Example.invalid/path>)",
        ),
        (
            "http://example.invalid/pa|th",
            "http://example.invalid/paqth",
        ),
    ] {
        let guard = "，保留 [other](./qa.md 'keep')\n\n__QA-tail__\n";
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(
                &json!({
                    "id":"label-autolink-scheme","bom":true,"source":format!("{before}{guard}"),
                    "final":format!("{after}{guard}"),"requiresEdit":true,
                    "steps":[{"text":"q","save":true,"ownUndo":true}]
                }),
                eol,
            );
        }
    }
}

#[test]
fn quoted_item_enter_keeps_nested_task_and_lazy_continuation() {
    for (key, insertion) in [("enter", "\n> 2. "), ("shift+enter", "\\\n>    ")] {
        let src = "> 1. QA be|ta\n>    - [ ] next\n> keep\n\nQA-tail\n";
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(
                &json!({
                    "id":"quoted-split","bom":true,"source":src,
                    "final":src.replace('|',insertion),"requiresEdit":true,
                    "steps":[{"key":key,"save":true,"ownUndo":true}]
                }),
                eol,
            );
        }
    }
}

#[test]
fn quoted_cross_item_selection_keeps_the_unselected_text_in_the_target() {
    use nsh_base::rich_editor::state::{EditorState, EditorStateConfig};
    let source = "> 1. QA beta\n>    - [ ] next\n> keep\n\nQA-tail\n";
    let p = Projection::parse(manager().schema(), source.to_owned()).unwrap();
    let start = p.rich_position(source.find("ta\n").unwrap()).unwrap();
    let end = p.rich_position(source.find("\n> keep").unwrap()).unwrap();
    let state =
        EditorState::create(EditorStateConfig::new(p.doc.ty().schema().clone()).doc(p.doc.clone()))
            .unwrap();
    let mut tr = state.tr();
    tr.insert_text("q", Some(start), Some(end));
    let action = tr.steps[0].to_json();
    let target = state.apply(tr).unwrap();
    eprintln!(
        "QUOTED_TARGET {start} {end} {action} {}",
        target.doc().to_json()
    );
    let expected = "> 1. QA beq\n> keep\n\nQA-tail\n";
    assert_eq!(
        target.doc(),
        &Projection::parse(state.schema(), expected.into())
            .unwrap()
            .doc
    );
    for reverse in [false, true] {
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(
                &json!({
                    "id":"quote-child-replace","bom":true,
                    "source":"> 1. QA be‹ta\n>    - [ ] next›\n> keep\n\nQA-tail\n",
                    "final":expected,"requiresEdit":true,"reverseSelection":reverse,
                    "steps":[{"text":"q","ownUndo":true,"save":true}]
                }),
                eol,
            );
        }
    }
}
