use super::*;
use crate::quiet_input_tests::run_case;
use nsh_base::rich_editor::state::{NodeSelection, Selection};
use serde_json::{Value, json};

impl Projection {
    pub(crate) fn copy_test_node(state: &EditorState, request: &Value) -> Selection {
        let kind = request[0].as_str().unwrap();
        let index = request[1].as_u64().unwrap() as usize;
        let mut matches = Vec::new();
        state.doc().descendants(&mut |node, position, _, _| {
            if node.ty().name() == kind {
                matches.push(position);
            }
            true
        });
        let &pos = matches
            .get(index)
            .unwrap_or_else(|| panic!("expected occurrence {index} of {kind}"));
        NodeSelection::create(state.doc(), pos)
    }
}

fn copy(kind: &str, index: usize, original: &str, expected: &str) {
    let normalized = original.replace("\r\n", "\n").replace('\r', "\n");
    run_case(
        &json!({
            "id":format!("copy-node-{kind}-{index}"), "source":normalized,
            "originalDisk":original,"caretByte":0,"copyNode":[kind,index],
            "key":"copy-markdown","clipboard":expected
        }),
        "\n",
    );
}

#[test]
fn only_the_selected_horizontal_rule_and_raw_block_use_their_own_mixed_eol_bytes() {
    copy("horizontalRule", 0, "head\r\n\r\n---\r\rtail", "---");
    copy(
        "codeBlock",
        0,
        "head\r\n\r\n<custom>\ralpha\n</custom>\r\n\r\ntail",
        "<custom>\ralpha\n</custom>",
    );
}

#[test]
fn only_the_selected_display_formula_keeps_its_mixed_eol_bytes() {
    copy(
        "quietEquation",
        0,
        "head\r\n\r\n$$\rE=mc^2\n$$\r\n\r\ntail",
        "$$\rE=mc^2\n$$",
    );
}

#[test]
fn adjacent_selected_images_keep_only_the_chosen_objects_authored_wrappers() {
    let source = "head\r\n\r\n![](a)**![](b)**![](c)\r\rtail";
    for (n, expected) in ["![](a)", "**![](b)**", "![](c)"].into_iter().enumerate() {
        copy("image", n, source, expected);
    }
}

#[test]
fn cross_block_selection_ending_after_an_image_excludes_the_neighboring_open_mark() {
    let raw = "first\r\n\r\n![](a)**b**\r\rtail";
    run_case(
        &json!({
            "id":"copy-text-into-image","source":"fir‹st\n\n![](a)›**b**\n\ntail",
            "originalDisk":raw,"key":"copy-markdown","clipboard":"st\r\n\r\n![](a)"
        }),
        "\n",
    );
}

#[test]
fn only_the_selected_formula_in_a_table_cell_is_copied() {
    let source = "head\r\n\r\n| A | B |\r| --- | --- |\n| $x$ | $y$ |\r\n\r\ntail";
    copy("quietEquation", 0, source, "$x$");
    copy("quietEquation", 1, source, "$y$");
}
