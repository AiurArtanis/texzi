use crate::quiet_input_tests::run_case;
use serde_json::json;

const SOURCE: &str = "| H | I | J |\n| :-----  | ----: | :---: |\n| untouched &amp; | old-b | old-c |\n| [keep](<x> 'authored') | old-d | old-e |\n\n邻 &amp; 文";

#[test]
fn matrix_paste_two_by_two_replaces_four_distinct_cells_and_undoes_on_disk() {
    let rich_table = "<table><tr><td>甲</td><td><strong>β</strong></td></tr><tr><td>丙</td><td>丁</td></tr></table>";
    for (kind, html, expected_c, eol, resource) in [
        ("tsv", "", "β", "\n", None),
        ("html", rich_table, "**β**", "\r\n", None),
        ("html-bitmap", rich_table, "**β**", "\r\n", Some("image")),
    ] {
        let expected = SOURCE
            .replace("old-b", "甲")
            .replace("old-c", expected_c)
            .replace("old-d", "丙")
            .replace("old-e", "丁");
        run_case(
            &json!({"id":format!("matrix-{kind}"),"source":SOURCE,"caretByte":SOURCE.find("old-b").unwrap(),
            "tableRectangle":[0,2,2,1,1],"key":"paste","text":"甲\tβ\n丙\t丁","html":html, "pasteResource":resource,
            "neighbor":"邻 &amp; 文","expected":expected}),
            eol,
        );
    }
}

#[test]
fn matrix_paste_expands_from_the_last_cell_and_selects_the_pasted_grid() {
    let raw =
        "| head | value |\n| :-----  |  ----: |\n| [keep](<target> 'old') | old |\n\n邻 &amp; 文";
    let expected = "| head | value |  |\n| :-----  |  ----: | --- |\n| [keep](<target> 'old') | A | B |\n|  | C | D |\n\n邻 &amp; 文";
    for eol in ["\n", "\r\n"] {
        run_case(
            &json!({"id":"matrix-expand","source":raw,"caretByte":raw.rfind("old").unwrap(),
            "bom":true,"requiresEdit":true,"steps":[{"matrixPaste":{"text":"A\tB\nC\tD"},
            "cellRectangle":[0,1,1,2,2],"ownUndo":true}],"final":expected}),
            eol,
        );
    }
}

#[test]
fn matrix_paste_internal_rectangular_copy_keeps_source_and_marked_cells() {
    let raw = "| *a* | b | one | two |\n| :---- | ----: | ---- | ----- |\n| c | `d` | three | four |\n\n邻 &amp; 文";
    let expected = raw
        .replace("one", "*a*")
        .replace("two", "b")
        .replace("three", "c")
        .replace("four", "`d`");
    run_case(
        &json!({"id":"matrix-internal","source":raw,"caretByte":raw.find("one").unwrap(),
        "requiresEdit":true,"steps":[{"matrixPaste":{"copyCellsFrom":[0,0,0,1,1]},
        "cellRectangle":[0,0,2,1,3],"ownUndo":true}],"final":expected}),
        "\r\n",
    );
}

#[test]
fn matrix_paste_ragged_tsv_and_merged_html_leave_disk_and_history_untouched() {
    for (payload, diagnostic) in [
        (json!({"text":"a\tb\nc"}), "相同"),
        (
            json!({"html":"<table><tr><td colspan='2'>merged</td></tr><tr><td>a</td><td>b</td></tr></table>"}),
            "合并",
        ),
    ] {
        run_case(
            &json!({"id":"matrix-refusal","source":SOURCE,"caretByte":SOURCE.find("old-b").unwrap(),
            "tableRectangle":[0,2,2,1,1],"steps":[{"matrixPaste":payload,"unpublished":true,
            "statusContains":diagnostic}],"final":SOURCE}),
            "\n",
        );
    }
}

#[test]
fn matrix_paste_keeps_adjacent_raw_tokens_and_mixed_endings_on_disk() {
    let raw = "| h | v | z |\n| :-----:  | ----: | --- |\n| *old* | old2 | a<br />b |\n| old3 | old4 | [keep][ID] |\n\n[ID]: <https://example.test> 'A'\n";
    let original = format!(
        "\u{feff}{}",
        raw.replacen('\n', "\r\n", 1).replace("b |\n", "b |\r\n")
    );
    let expected = original
        .replace("*old*", "a\\|b")
        .replace("old2", "B")
        .replace("old3", "C")
        .replace("old4", "D");
    run_case(
        &json!({"id":"matrix-mixed","source":raw,"caretByte":raw.find("old").unwrap(),
        "originalDisk":original,"finalDisk":expected,"requiresEdit":true,
        "steps":[{"matrixPaste":{"text":"a|b\tB\nC\tD"},"cellRectangle":[0,1,0,2,1],"ownUndo":true}]}),
        "mixed",
    );
}

#[test]
fn matrix_paste_copies_source_owned_inline_break_and_escaped_pipe_from_the_editor() {
    let raw = "| a<br />b | old1 |\n| :----- | ---: |\n| a\\|b | old2 |";
    let expected = raw.replace("old1", "a<br />b").replace("old2", "a\\|b");
    run_case(
        &json!({"id":"matrix-atom","source":raw,"caretByte":raw.find("old1").unwrap(),
        "requiresEdit":true,"steps":[{"matrixPaste":{"copyCellsFrom":[0,0,0,1,0]},
        "cellRectangle":[0,0,1,1,1],"ownUndo":true}],"final":expected}),
        "\r\n",
    );
}

#[test]
fn matrix_paste_budget_refusal_preserves_rectangular_selection_and_no_history() {
    let too_wide = "\t".repeat(65_536);
    run_case(
        &json!({"id":"matrix-budget","source":SOURCE,"caretByte":SOURCE.find("old-b").unwrap(),
        "tableRectangle":[0,1,1,2,2],"steps":[{"matrixPaste":{"text":too_wide},
        "unpublished":true,"statusContains":"65,536"}],"final":SOURCE}),
        "\n",
    );
}
