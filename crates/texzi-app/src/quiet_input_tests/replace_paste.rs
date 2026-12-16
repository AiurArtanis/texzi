use super::run_case;
use serde_json::{Value, json};

// The source shared by the expert's word and cross-paragraph recordings.
// Preserve the author spellings and the absence of a final newline.
const SOURCE: &str = "第一段 __bold__ 末尾\n\n第二段开始。\n\n选外 [ref][id]、&amp;、\\* 保留。\n\n[id]: ./本地文件.md \"标题\"";
const NEIGHBOR: &str = "\n\n选外 [ref][id]、&amp;、\\* 保留。\n\n[id]: ./本地文件.md \"标题\"";
const WORD: (&str, &str) = ("第二段", "QA85D词 Hello");
const CROSS: (&str, &str) = ("末尾\n\n第二段", "QA85D跨段 Hello");

fn replay(id: &str, selected: &str, replacement: &str, steps: Vec<Value>) {
    assert_eq!(SOURCE.len(), 120);
    let start = SOURCE.find(selected).unwrap();
    let end = start + selected.len();
    assert_eq!(SOURCE.match_indices(selected).count(), 1);
    let expected = SOURCE.replacen(selected, replacement, 1);
    let case = json!({
        "id": id,
        "source": SOURCE,
        "caretByte": start,
        "endByte": end,
        "steps": steps,
        "requiresEdit": true,
        "untouchedSuffix": NEIGHBOR,
        "finalDisk": expected,
    });
    run_case(&case, "\n");
}

#[test]
fn one_paste_replaces_the_word_and_cross_paragraph_ranges_in_one_undo() {
    for (id, (selected, replacement)) in [("85-D-word-paste", WORD), ("85-D-cross-paste", CROSS)] {
        // This fixture delivers a single PasteEvent directly to the mounted
        // editor sink. The system clipboard is not involved.
        replay(
            id,
            selected,
            replacement,
            vec![json!({"matrixPaste":{"text":replacement}, "ownUndo":true, "save":true})],
        );
    }
}

#[test]
fn cross_paragraph_list_paste_preserves_both_authored_edges() {
    let payload = json!({
        "text": "P\n\n- L\n\nQ",
        "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>",
    });
    for (name, mark) in [("underscores", "__"), ("asterisks", "**")] {
        let prefix = format!("{mark}b{mark} ");
        let suffix = format!(" {mark}z{mark}\n\n* neighbor &amp; \\*");
        for reverse in [false, true] {
            let selection = if reverse { [7, 3] } else { [3, 7] };
            let case = json!({
                "id": format!("95-F-html-{name}-{reverse}"),
                "source": format!("{prefix}X\n\nY{suffix}"),
                "caretByte": prefix.len(),
                "endByte": prefix.len() + "X\n\nY".len(),
                "reverseSelection": reverse,
                "untouchedSuffix": suffix,
                "final": format!("{prefix}P\n\n- L\n\nQ{suffix}"),
                "requiresEdit": true,
                "steps": [
                    {"matrixPaste": payload, "ownUndo": true, "selection": [14, 14], "save": true},
                    {"undo": true, "selection": selection, "save": true},
                    {"undo": false, "selection": [14, 14], "save": true},
                ],
            });
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn cross_paragraph_plain_paste_keeps_list_like_text_literal() {
    for reverse in [false, true] {
        let selection = if reverse { [7, 3] } else { [3, 7] };
        let case = json!({
            "id": format!("95-F-plain-{reverse}"),
            "source": "__b__ X\n\nY Z",
            "caretByte": "__b__ ".len(),
            "endByte": "__b__ X\n\nY".len(),
            "reverseSelection": reverse,
            "final": "__b__ P\n\n\\- L\n\nQ Z",
            "requiresEdit": true,
            "steps": [
                {"matrixPaste": {"text": "P\n- L\nQ"}, "ownUndo": true, "selection": [12, 12], "save": true},
                {"undo": true, "selection": selection, "save": true},
                {"undo": false, "selection": [12, 12], "save": true},
            ],
        });
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    }
}

#[test]
fn cross_paragraph_list_paste_cannot_replace_a_source_only_definition() {
    const SOURCE: &str = "Lead X\n\n[keep]: ./other.md\n\nY tail";
    for reverse in [false, true] {
        let case = json!({
            "id": format!("95-F-definition-{reverse}"),
            "source": SOURCE,
            "caretByte": "Lead ".len(),
            "endByte": SOURCE.len() - " tail".len(),
            "reverseSelection": reverse,
            "final": SOURCE,
            "steps": [{
                "matrixPaste": {
                    "text": "P\n\n- L\n\nQ",
                    "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>",
                },
                "preserveEditorState": true,
                "statusContains": "原样块",
                "save": true,
            }],
        });
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    }
}

#[test]
fn a_coalesced_replacement_never_saves_part_of_the_first_grapheme_on_undo() {
    for first in ["e\u{301}", "👨‍👩‍👧", "👍🏾", "🇨🇳", "✈\u{fe0f}"] {
        let typed = format!("{first}Q");
        for reverse in [false, true] {
            let case = json!({
                "id":format!("149-grapheme-{}-{reverse}", first.len()),
                "source":"### 左‹ab›右 ###\n\n__Keep__ &amp;\n", "bom":true,
                "final":format!("### 左{typed}右 ###\n\n__Keep__ &amp;\n"),
                "reverseSelection":reverse, "requiresEdit":true,
                "steps":[
                    {"text":typed,"save":true},
                    {"undo":true,"textContent":format!("左{first}右"),"save":true},
                    {"undo":false,"textContent":format!("左{typed}右")}
                ]
            });
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn one_coalesced_sink_change_and_individual_character_changes_share_the_q_boundary() {
    for (range, (selected, replacement), intermediate) in [
        ("word", WORD, "Q开始。"),
        ("cross", CROSS, "第一段 bold Q开始。"),
    ] {
        for coalesced in [true, false] {
            let delivery = if coalesced { "coalesced" } else { "sequential" };
            let mut steps = if coalesced {
                vec![json!({"sink":replacement, "save":true})]
            } else {
                let mut events = Vec::new();
                let mut text = String::new();
                for ch in replacement.chars() {
                    text.push(ch);
                    events.push(json!({"sink":text}));
                }
                events.last_mut().unwrap()["save"] = true.into();
                events
            };
            // Both transport shapes leave the first replacement as its own
            // history entry under the current ordinary typing contract.
            steps.extend([
                json!({"undo":true, "textContent":intermediate, "save":true}),
                json!({"undo":false}),
            ]);
            replay(
                &format!("85-D-{range}-{delivery}-sink"),
                selected,
                replacement,
                steps,
            );
        }
    }
}

#[test]
fn cross_paragraph_paste_preserves_mark_seams_and_supports_ordered_lists() {
    const BULLET: &str = "<p>P</p><ul><li>L</li></ul><p>Q</p>";
    const ORDERED: &str = "<p>P</p><ol><li>L</li></ol><p>Q</p>";
    const BEFORE_MARK: &str = "<p>P</p><ul><li>L</li></ul><p>Q:</p>";
    for (name, source, start, end, html, text, expected) in [
        (
            "left-marker",
            "**b**X\n\nY Z",
            "**b**",
            "**b**X\n\nY",
            BULLET,
            "P\n\n- L\n\nQ",
            "**b**P\n\n- L\n\nQ Z",
        ),
        (
            "right-marker",
            "A X\n\nY**z**",
            "A ",
            "A X\n\nY",
            BULLET,
            "P\n\n- L\n\nQ",
            "A P\n\n- L\n\nQ**z**",
        ),
        (
            "selection-includes-mark",
            "__X__ left\n\nY Z",
            "__",
            "__X__ left\n\nY",
            BULLET,
            "P\n\n- L\n\nQ",
            "P\n\n- L\n\nQ Z",
        ),
        (
            "selection-ends-before-mark",
            "A X\n\n__z__",
            "A ",
            "A X\n\n__",
            BEFORE_MARK,
            "P\n\n- L\n\nQ:",
            "A P\n\n- L\n\nQ:__z__",
        ),
        (
            "ordered",
            "__b__ X\n\nY __z__",
            "__b__ ",
            "__b__ X\n\nY",
            ORDERED,
            "P\n\n1. L\n\nQ",
            "__b__ P\n\n1. L\n\nQ __z__",
        ),
    ] {
        for reverse in [false, true] {
            let case = json!({
                "id": format!("95-F-{name}-{reverse}"),
                "source": source,
                "caretByte": start.len(),
                "endByte": end.len(),
                "reverseSelection": reverse,
                "final": expected,
                "requiresEdit": true,
                "steps": [{"matrixPaste": {"text": text, "html": html}, "ownUndo": true, "save": true}],
            });
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn cross_paragraph_list_paste_preserves_bom_and_neighboring_line_endings() {
    let before = "\u{feff}__b__ X\r\n\nY __z__\r\n\r\nTail &amp;\n";
    let after = "\u{feff}__b__ P\r\n\r\n- L\r\n\r\nQ __z__\r\n\r\nTail &amp;\n";
    let case = json!({
        "id": "95-F-mixed-eol",
        "originalDisk": before,
        "source": "__b__ X\n\nY __z__\n\nTail &amp;\n",
        "caretByte": "__b__ ".len(),
        "endByte": "__b__ X\n\nY".len(),
        "finalDisk": after,
        "requiresEdit": true,
        "stageDisks": {"step-1-save": after, "save-final": after, "undo-0": before, "redo-1": after},
        "steps": [{
            "matrixPaste": {"text": "P\n\n- L\n\nQ", "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>"},
            "ownUndo": true,
            "selection": [14, 14],
            "save": true,
        }],
    });
    run_case(&case, "mixed");
}

#[test]
fn cross_paragraph_list_paste_replaces_fully_selected_inline_marks() {
    for (name, selected) in [
        ("left", "**X** left\n\nY"),
        ("right", "X\n\nright **Y**"),
        ("both", "**X** left\n\nright **Y**"),
    ] {
        for reverse in [false, true] {
            let case = json!({
                "id": format!("95-F-selected-mark-{name}-{reverse}"),
                "source": format!("A {selected} Z"),
                "caretByte": "A ".len(),
                "endByte": "A ".len() + selected.len(),
                "reverseSelection": reverse,
                "final": "A P\n\n- L\n\nQ Z",
                "requiresEdit": true,
                "steps": [{
                    "matrixPaste": {
                        "text": "P\n\n- L\n\nQ",
                        "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>",
                    },
                    "ownUndo": true,
                    "save": true,
                }],
            });
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn cross_paragraph_list_paste_preserves_source_across_three_or_more_paragraphs() {
    let payload = json!({
        "text": "P\n\n- L\n\nQ",
        "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>",
    });
    for (name, prefix, middle, suffix) in [
        (
            "three",
            "__左__ ",
            "完全选中的一段",
            " __右__\n\nTail &amp;",
        ),
        (
            "four",
            "__左__ ",
            "Second\n\nThird",
            " __右__\n\nTail &amp;",
        ),
        ("outside-entity", "A &amp; ", "整段已选", " Z"),
        (
            "selected-entity",
            "__b__ ",
            "Selected &amp; entity",
            " __z__",
        ),
    ] {
        let selected = format!("X\n\n{middle}\n\nY");
        for reverse in [false, true] {
            let case = json!({
                "id": format!("95-F-paragraph-chain-{name}-{reverse}"),
                "source": format!("{prefix}{selected}{suffix}"),
                "caretByte": prefix.len(),
                "endByte": prefix.len() + selected.len(),
                "reverseSelection": reverse,
                "untouchedSuffix": suffix,
                "final": format!("{prefix}P\n\n- L\n\nQ{suffix}"),
                "requiresEdit": true,
                "steps": [{"matrixPaste": payload, "ownUndo": true, "save": true}],
            });
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn cross_paragraph_list_paste_keeps_existing_structural_routes() {
    let payload = json!({
        "text": "P\n\n- L\n\nQ",
        "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>",
    });
    let heading = json!({
        "id": "95-F-selected-heading",
        "source": "A X\n\n## Middle\n\nY Z",
        "caretByte": 2,
        "endByte": "A X\n\n## Middle\n\nY".len(),
        "final": "A P\n\n- L\n\nQ Z",
        "requiresEdit": true,
        "steps": [{"matrixPaste": payload, "ownUndo": true, "save": true}],
    });
    for (label, middle, status) in [
        ("fence", "```sh\nopaque source\n```", "原文未变"),
        ("html", "<section>\nraw HTML\n</section>", "原样块"),
    ] {
        let through = format!("A X\n\n{middle}\n\nY");
        let source = format!("{through} Z");
        let case = json!({
            "id": format!("95-F-protected-selected-{label}"),
            "source": source,
            "caretByte": 2,
            "endByte": through.len(),
            "final": source,
            "steps": [{"matrixPaste": payload, "preserveEditorState": true, "statusContains": status, "save": true}],
        });
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    }
    for eol in ["\n", "\r\n"] {
        run_case(&heading, eol);
    }
}

#[test]
fn cross_paragraph_list_paste_preserves_mixed_endings_across_three_paragraphs() {
    let before = "\u{feff}__b__ X\r\n\nMiddle\r\n\r\nY __z__\r\n\r\nTail &amp;\n";
    let after = "\u{feff}__b__ P\r\n\r\n- L\r\n\r\nQ __z__\r\n\r\nTail &amp;\n";
    let case = json!({
        "id": "95-F-three-paragraph-mixed-eol-reverse",
        "originalDisk": before,
        "source": "__b__ X\n\nMiddle\n\nY __z__\n\nTail &amp;\n",
        "caretByte": "__b__ ".len(),
        "endByte": "__b__ X\n\nMiddle\n\nY".len(),
        "reverseSelection": true,
        "finalDisk": after,
        "requiresEdit": true,
        "stageDisks": {"step-1-save": after, "save-final": after, "undo-0": before, "redo-1": after},
        "steps": [{
            "matrixPaste": {"text": "P\n\n- L\n\nQ", "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>"},
            "ownUndo": true,
            "selection": [14, 14],
            "save": true,
        }],
    });
    run_case(&case, "mixed");
}

#[test]
fn cross_paragraph_list_paste_replaces_a_fully_selected_top_level_list() {
    let payload = json!({
        "text": "P\n\n- L\n\nQ",
        "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>",
    });
    let prefix = "__b__ ";
    let suffix = " __z__\n\nTail &amp;";
    for (label, source_item) in [
        ("bullet", "* Middle"),
        ("ordered", "7)  Middle"),
        ("nested-bullet", "* Middle\n  * Child"),
        ("nested-ordered", "* Middle\n  1. Child"),
    ] {
        let through = format!("{prefix}X\n\n{source_item}\n\nY");
        for reverse in [false, true] {
            let case = json!({
                "id": format!("95-F-fully-selected-list-{label}-{reverse}"),
                "source": format!("{through}{suffix}"),
                "caretByte": prefix.len(),
                "endByte": through.len(),
                "reverseSelection": reverse,
                "untouchedSuffix": suffix,
                "final": format!("{prefix}P\n\n- L\n\nQ{suffix}"),
                "requiresEdit": true,
                "steps": [{"matrixPaste": payload, "ownUndo": true, "save": true}],
            });
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn cross_paragraph_list_paste_replaces_fully_selected_source_blocks() {
    replay_fully_selected_source_blocks(&[
        ("task", "- [ ] Task\n- [x] Done"),
        ("mixed", "- Plain\n- [x] Done"),
        ("three-runs", "- Plain\n- [x] Done\n- Other"),
        ("atx-heading", "## Middle"),
        ("gfm-table", "| H |\n| --- |\n| V |"),
        ("single-line-quote", "> Middle"),
    ]);
}

#[test]
fn cross_paragraph_list_paste_replaces_fully_selected_marked_and_nested_quotes() {
    replay_fully_selected_source_blocks(&[
        ("marked-quote", "> __Middle__"),
        ("nested-quote", "> > Middle"),
        ("italic-quote", "> _Middle_"),
        ("mixed-quote", "> before __Middle__ after"),
    ]);
}

#[test]
fn cross_paragraph_list_paste_replaces_fully_selected_quotes_with_entities_and_continuations() {
    replay_fully_selected_source_blocks(&[
        ("quote-entity", "> __A &amp; B__"),
        ("quote-continuation", "> First\n> second"),
        ("quote-italic-continuation", "> First\n> _second_"),
    ]);
}

fn replay_fully_selected_source_blocks(cases: &[(&str, &str)]) {
    let payload = json!({
        "text": "QA95F-PLAIN-ONLY",
        "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>",
    });
    let prefix = "__b__ ";
    let suffix = " __z__\n\nTail &amp;";
    for (label, middle) in cases {
        let through = format!("{prefix}X\n\n{middle}\n\nY");
        for reverse in [false, true] {
            let case = json!({
                "id": format!("95-F-fully-selected-source-block-{label}-{reverse}"),
                "source": format!("{through}{suffix}"),
                "caretByte": prefix.len(),
                "endByte": through.len(),
                "reverseSelection": reverse,
                "untouchedSuffix": suffix,
                "final": format!("{prefix}P\n\n- L\n\nQ{suffix}"),
                "requiresEdit": true,
                "steps": [{"matrixPaste": payload, "ownUndo": true, "save": true}],
            });
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn cross_paragraph_list_paste_does_not_claim_partial_or_opaque_blocks() {
    let payload = json!({
        "text": "P\n\n- L\n\nQ",
        "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>",
    });
    for (label, through, start, status) in [
        (
            "nested-endpoint",
            "- Outer\n  - child\n\nY",
            "- Outer\n  - ch",
            "原文未变",
        ),
        (
            "raw-html",
            "A X\n\n- <span>KEEP</span>\n\nY",
            "A ",
            "原样块",
        ),
        (
            "nested-raw-html",
            "A X\n\n- Outer\n  - <span>KEEP</span>\n\nY",
            "A ",
            "原样块",
        ),
        (
            "task-endpoint",
            "- [ ] Task\n- [x] Done\n\nY",
            "- [ ] Ta",
            "原文未变",
        ),
        (
            "task-raw-html",
            "A X\n\n- [ ] Task\n- [x] <span>KEEP</span>\n\nY",
            "A ",
            "原样块",
        ),
        (
            "table-endpoint",
            "| Header |\n| --- |\n| Value |\n\nY",
            "| Header |\n| --- |\n| Va",
            "原文未变",
        ),
        (
            "table-raw-html",
            "A X\n\n| H |\n| --- |\n| <span>KEEP</span> |\n\nY",
            "A ",
            "跨段粘贴暂不能保留原文写法",
        ),
        (
            "table-overflow-cell",
            "__b__ X\n\n| H |\n| --- |\n| V | KEEP |\n\nY",
            "__b__ ",
            "原文未变",
        ),
        (
            "table-overflow-before-quote",
            "__b__ X\n\n| H |\n| --- |\n| V | KEEP |\n\n> Nearby\n\nY",
            "__b__ ",
            "该表格含省略单元格",
        ),
        (
            "table-no-header",
            "__b__ X\n\n<!-- texzi:table-no-header -->\n| H |\n| --- |\n| V |\n\nY",
            "__b__ ",
            "跨段粘贴暂不能保留原文写法",
        ),
        (
            "quote-raw-html",
            "__b__ X\n\n> <span>KEEP</span>\n\nY",
            "__b__ ",
            "原样块",
        ),
        (
            "quote-before-fence",
            "A X\n\n> Middle\n\n~~~txt\nKEEP\n~~~\n\nY",
            "A ",
            "原文未变",
        ),
    ] {
        let source = format!("{through} Z");
        let case = json!({
            "id": format!("95-F-block-splice-protected-{label}"),
            "source": source,
            "caretByte": start.len(),
            "endByte": through.len(),
            "final": source,
            "steps": [{"matrixPaste": payload, "preserveEditorState": true, "statusContains": status, "save": true}],
        });
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    }
}

#[test]
fn cross_paragraph_list_paste_preserves_source_only_content_with_covered_quotes() {
    let prefix = "__b__ ";
    let suffix = " __z__\n\nTail &amp;";
    for (label, middle) in [
        ("nested-quote-html", "> > <span>KEEP</span>"),
        (
            "marked-quote-with-definition",
            "> __Middle__\n\n[keep]: <https://example.invalid/keep>",
        ),
    ] {
        let through = format!("{prefix}X\n\n{middle}\n\nY");
        let source = format!("{through}{suffix}");
        let case = json!({
            "id": format!("95-F-covered-quote-protected-{label}"),
            "source": source,
            "caretByte": prefix.len(),
            "endByte": through.len(),
            "final": source,
            "steps": [{
                "matrixPaste": {"text": "QA95F-PLAIN-ONLY", "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>"},
                "preserveEditorState": true,
                "statusContains": "原样块",
                "save": true,
            }],
        });
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    }
}

#[test]
fn cross_paragraph_list_paste_retains_the_heading_endpoint_route() {
    let through = "## Middle\n\nY";
    let case = json!({
        "id": "95-F-heading-endpoint",
        "source": format!("{through} Z"),
        "caretByte": "## Mi".len(),
        "endByte": through.len(),
        "final": "## MiP\n\n- L\n\nQ Z",
        "requiresEdit": true,
        "steps": [{
            "matrixPaste": {"text": "QA95F-PLAIN-ONLY", "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>"},
            "ownUndo": true,
            "save": true,
        }],
    });
    for eol in ["\n", "\r\n"] {
        run_case(&case, eol);
    }
}

#[test]
fn cross_paragraph_list_paste_retains_the_quote_endpoint_route() {
    let prefix = "> Mi";
    let through = "> Middle\n\nY";
    let suffix = " __z__\n\nTail &amp;";
    for reverse in [false, true] {
        let case = json!({
            "id": format!("95-F-quote-endpoint-{reverse}"),
            "source": format!("{through}{suffix}"),
            "caretByte": prefix.len(),
            "endByte": through.len(),
            "reverseSelection": reverse,
            "untouchedSuffix": suffix,
            "final": format!("{prefix}P\n>\n> - L\n>\n> Q{suffix}"),
            "requiresEdit": true,
            "steps": [{
                "matrixPaste": {"text": "QA95F-PLAIN-ONLY", "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>"},
                "ownUndo": true,
                "save": true,
            }],
        });
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    }
}

#[test]
fn cross_paragraph_list_paste_keeps_a_quote_when_the_retained_delimiter_cannot_join() {
    let through = "> Middle\n\nY ";
    let source = format!("{through}__z__\n\nTail &amp;");
    let case = json!({
        "id": "95-F-quote-endpoint-delimiter",
        "source": source,
        "caretByte": "> Mi".len(),
        "endByte": through.len(),
        "final": source,
        "steps": [{
            "matrixPaste": {"text": "QA95F-PLAIN-ONLY", "html": "<p>P</p><ul><li>L</li></ul><p>Q</p>"},
            "preserveEditorState": true,
            "statusContains": "跨段粘贴暂不能保留原文写法",
            "save": true,
        }],
    });
    for eol in ["\n", "\r\n"] {
        run_case(&case, eol);
    }
}

#[test]
fn cross_paragraph_list_paste_keeps_source_when_the_rich_tree_is_unchanged() {
    let source = "__b__ A\n\n* Middle\n\nB __z__";
    let case = json!({
        "id": "95-F-same-rich-tree-list-paste",
        "source": source,
        "caretByte": "__b__ ".len(),
        "endByte": "__b__ A\n\n* Middle\n\nB".len(),
        "final": source,
        "steps": [{
            "matrixPaste": {"text": "A\n\n- Middle\n\nB", "html": "<p>A</p><ul><li>Middle</li></ul><p>B</p>"},
            "selection": [19, 19],
            "save": true,
        }],
    });
    for eol in ["\n", "\r\n"] {
        run_case(&case, eol);
    }
}
