//! Regression cases from the v0.7.0 feedback. Exercise mounted keys and the
//! real Store, including the save/reopen and undo/redo checks in run_case.
use super::run_case;
use serde_json::json;

#[test]
fn clear_selected_list_text_keeps_the_marker_and_can_continue_typing() {
    for (prefix, empty) in [
        ("- ", "- "),
        ("+ ", "+ "),
        ("* ", "* "),
        ("1. ", "1. "),
        ("9) ", "9) "),
        ("- [ ] ", "- [ ] "),
        ("- [x] ", "- [x] "),
        ("- CD\n  - ", "- CD\n  - "),
        ("- CD\n\n  - ", "- CD\n\n  - "),
    ] {
        for (key, reverse, eol) in [("delete", false, "\n"), ("backspace", true, "\r\n")] {
            run_case(
                &json!({"id":"selected-list-body","source":format!("{prefix}‹AB›"),
                "bom":reverse, "reverseSelection":reverse, "requiresEdit":true,
                "steps":[{"key":key,"ownUndo":true,"raw":empty,"textContent":"","offset":0,"save":true},
                         {"text":"Ω","textContent":"Ω","save":true}],
                "final":format!("{empty}Ω")}),
                eol,
            );
        }
    }
}

#[test]
fn clear_selected_setext_text_retains_an_editable_empty_heading() {
    for (underline, empty) in [("===", "# "), ("---", "## ")] {
        for (key, reverse, eol) in [("delete", false, "\n"), ("backspace", true, "\r\n")] {
            run_case(
                &json!({"id":"selected-setext","source":format!("‹AB›\n{underline}"),
                "reverseSelection":reverse, "bom":reverse,"requiresEdit":true,
                "steps":[{"key":key,"path":"doc/heading","ownUndo":true,"raw":empty,"save":true},
                         {"text":"Ω","path":"doc/heading"}],
                "final":format!("{empty}Ω")}),
                eol,
            );
        }
    }
}

#[test]
fn explicit_whole_document_delete_preserves_the_distinction_from_inline_selection() {
    for source in ["- |甲\n- 乙", "UT|C71\n\n- B", "```py\n|x\n```\n\n文字"] {
        for (key, eol) in [("delete", "\n"), ("backspace", "\r\n"), ("ctrl+x", "\r\n")] {
            run_case(
                &json!({"id":"selected-all","source":source,"bom":eol=="\r\n",
                "requiresEdit":true,"steps":[{"key":"ctrl+a"},{"key":"ctrl+a"},
                    {"key":key,"raw":"","path":"doc/paragraph","ownUndo":true,"save":true},
                    {"text":"继续"}],"final":"继续"}),
                eol,
            );
        }
    }
}

#[test]
fn deleting_text_at_an_unframed_edge_keeps_the_other_cell_and_alignment() {
    for (row, expected) in [(r"‹AB›|C\|D", r"||C\|D"), (r"C\|D|‹AB›", r"C\|D||")] {
        let header = "H|I\n:---|---:\n";
        for (key, eol) in [("delete", "\n"), ("backspace", "\r\n")] {
            run_case(
                &json!({"id":"table-edge-body","source":format!("{header}{row}"),
              "bom":eol=="\r\n", "requiresEdit":true,
              "steps":[{"key":key,"ownUndo":true,"textContent":"","save":true}],
              "final":format!("{header}{expected}")}),
                eol,
            );
        }
    }
}

#[test]
fn paste_paragraphs_in_the_same_item_without_changing_its_marker_or_neighbours() {
    for (prefix, column, path) in [
        ("- ", 2, "doc/bulletList/listItem/paragraph"),
        ("11) ", 4, "doc/orderedList/listItem/paragraph"),
        ("- [x] ", 2, "doc/taskList/taskItem/paragraph"),
    ] {
        for (left, right) in [("A", "B"), ("", "")] {
            let indent = " ".repeat(column);
            let tail = "\n\nSAFE __keep__ &amp;\n";
            for eol in ["\n", "\r\n"] {
                run_case(
                    &json!({
                        "id":"QL-PP", "source":format!("{prefix}{left}|{right}{tail}"),
                        "requiresEdit":true, "exactKeySequence":true, "bom":eol=="\r\n",
                        "steps":[{"matrixPaste":{"text":"甲\n\n乙"}, "ownUndo":true,
                            "textContent":format!("乙{right}"), "path":path,"offset":1,"save":true}],
                        "final":format!("{prefix}{left}甲\n\n{indent}乙{right}{tail}")
                    }),
                    eol,
                );
                // #328: one line end stays one line end, inside the item.
                run_case(
                    &json!({
                        "id":"QL-PP-soft", "source":format!("{prefix}{left}|{right}{tail}"),
                        "requiresEdit":true, "exactKeySequence":true, "bom":eol=="\r\n",
                        "steps":[{"matrixPaste":{"text":"甲\n乙"}, "ownUndo":true,
                            "textContent":format!("{left}甲\n乙{right}"), "path":path,"save":true}],
                        "final":format!("{prefix}{left}甲\n{indent}乙{right}{tail}")
                    }),
                    eol,
                );
            }
        }
    }
}

#[test]
fn paste_retains_query_parameters_and_authored_hard_breaks() {
    let url = "https://example.org/foo?a=x&b=y";
    for (id, input, value, expected, visible) in [
        ("UR007", "|", url, "<https://example.org/foo?a=x&b=y>", url),
        // #328: two spaces at a line end are the text's own hard break.
        ("HBR07", "A|B", "前  \n后", "A前  \n后B", "A前\n后B"),
    ] {
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({
                    "id":id, "source":format!("{input}\n\nSAFE\n"), "bom":eol=="\r\n",
                    "requiresEdit":true,"exactKeySequence":true,
                    "steps":[{"matrixPaste":{"text":value}, "textContent":visible, "ownUndo":true}],
                    "final":format!("{expected}\n\nSAFE\n")
                }),
                eol,
            );
        }
    }
}

#[test]
fn first_item_lift_takes_the_next_authored_start_not_the_old_or_computed_number() {
    for (first, second) in [("3. ", "4. "), ("1. ", "2. "), ("7) ", "009) ")] {
        let tail = format!("{second}item\n\nQA-tail &amp;\n");
        for eol in ["\n", "\r\n"] {
            for tab in [true, false] {
                let mut steps = vec![];
                if tab {
                    steps.push(json!({"key":"tab","unpublished":true}));
                }
                steps.push(json!({"key":"shift+tab","ownUndo":true,"save":true,
                    "path":"doc/paragraph","offset":5}));
                run_case(
                    &json!({
                        "id":"TI004", "source":format!("{first}QA be|ta\n{tail}"),
                        "steps":steps, "requiresEdit":true, "bom":eol=="\r\n",
                        "exactKeySequence":!tab, "final":format!("QA beta\n\n{tail}")
                    }),
                    eol,
                );
            }
        }
    }
}

#[test]
fn paste_a_relative_markdown_link_before_a_cell_atom_preserves_both_marks() {
    let before = "| A | B |\n| --- | --- |\n| left";
    let value = "**中** [邻](./qa-neighbor.md)";
    for after in [
        "<em>x</em> | [^qa] $y$ right |\n\n[^qa]: foot\n\nQA-tail\n",
        "<em>x</em> | simple |\n",
        " | [^qa] $y$ right |\n\n[^qa]: foot\n",
    ] {
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({
                    "id":"PT008", "source":format!("{before}{after}"),"caretByte":before.len(),
                    "requiresEdit":true, "exactKeySequence":true,"bom":eol=="\r\n",
                    "steps":[{"matrixPaste":{"text":value},"offset":7,"ownUndo":true}],
                    "final":format!("{before}{value}{after}")
                }),
                eol,
            );
        }
    }
}
