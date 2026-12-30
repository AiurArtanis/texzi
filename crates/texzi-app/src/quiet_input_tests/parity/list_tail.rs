//! #288. Complete sibling selections must not leave a manufactured last item.
use super::super::run_case;
use serde_json::json;

#[test]
fn whole_sibling_selections_distinguish_list_tail_from_middle() {
    for (id, selection, remaining, label, offset, caret) in [
        (
            "tail",
            "- A\n- B\n- C\n- ‹D\n- E›",
            "- A\n- B\n- C",
            "C",
            1,
            14,
        ),
        (
            "eof",
            "- A\n- B\n- C\n- ‹D\n- E›",
            "- A\n- B\n- C",
            "C",
            1,
            14,
        ),
        (
            "middle",
            "- A\n- ‹B\n- C›\n- D\n- E",
            "- A\n- D\n- E",
            "D",
            0,
            8,
        ),
        (
            "edge",
            "- A\n- ‹B\n- C\n- ›D\n- E",
            "- A\n- D\n- E",
            "D",
            0,
            8,
        ),
    ] {
        let suffix = if id == "eof" {
            ""
        } else {
            "\n\nTail __keep__  \n"
        };
        for key in ["backspace", "delete"] {
            for reverse in [false, true] {
                let raw = format!("{remaining}{suffix}");
                let case = json!({
                    "id":format!("288-{id}-{key}-{reverse}"),"source":format!("{selection}{suffix}"),
                    "reverseSelection":reverse,"switchFromSource":true,"bom":true,"exactKeySequence":true,
                    "requiresEdit":true,"untouchedSuffix":suffix,"final":raw,
                    "steps":[{"key":key,"save":true,"ownUndo":true,"raw":raw,
                        "path":"doc/bulletList/listItem/paragraph","textContent":label,
                        "offset":offset,"selection":[caret,caret]}]
                });
                for eol in ["\n", "\r\n"] {
                    run_case(&case, eol);
                }
            }
        }
    }
}

#[test]
fn tail_deletion_keeps_empty_neighbors_and_partial_bodies() {
    for (input, expected) in [
        ("- C\n- \n- ‹D\n- E›", "- C\n- "),
        ("- C\n- ‹D\n- E›\n- ", "- C\n- "),
        ("- A\n- C  \n- ‹D\n- E›", "- A\n- C  "),
        ("- A\n- C\n- ‹D\n- E›\n", "- A\n- C\n"),
        ("3) C\n4) ‹D\n5) E›", "3) C"),
        ("- C\n- ‹D›", "- C\n- "),
        ("- C\n- D‹E›F", "- C\n- DF"),
    ] {
        for (key, rev, eol) in [("delete", false, "\n"), ("backspace", true, "\r\n")] {
            run_case(
                &json!({
                    "id":"288-edge","source":input,"reverseSelection":rev,"bom":true,
                    "steps":[{"key":key,"ownUndo":true,"save":true,"raw":expected}],
                    "requiresEdit":true,"exactKeySequence":true,"final":expected
                }),
                eol,
            );
        }
    }
    // The old multi-item partial replacement cannot be treated as a
    // whole-item deletion. It must keep the unselected F and the selection.
    run_case(
        &json!({
            "id":"288-partial","source":"- C\n- ‹D\n- E›F","bom":true,
            "steps":[{"key":"delete","preserveEditorState":true,"statusContains":"暂不能保真映射"}],
            "final":"- C\n- D\n- EF"
        }),
        "\r\n",
    );
    run_case(
        &json!({
            "id":"288-multiline","source":"- C\n- ‹D\n- E\n  lazy›\n\nTail\n","bom":true,
            "steps":[{"key":"backspace","preserveEditorState":true,"statusContains":"无法完整映射"}],
            "final":"- C\n- D\n- E\n  lazy\n\nTail\n"
        }),
        "\n",
    );
}
