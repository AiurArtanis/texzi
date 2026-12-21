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
        ("- CD\n  - ", "- CD\n\n  - "),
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
