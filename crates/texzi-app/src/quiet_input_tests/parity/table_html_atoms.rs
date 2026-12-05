use serde_json::{Value, json};
use std::ops::Range;

const PAIR: &str = "<em>x</em>";

fn shared_seed(id: &str) -> (String, usize) {
    let corpus: Value = serde_json::from_str(include_str!(
        "../../../../../experiments/quiet-input/syntax-actions.json"
    ))
    .unwrap();
    let seed = corpus["syntax"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["id"] == id)
        .unwrap()["seed"]
        .as_str()
        .unwrap();
    let caret = seed.find('¦').unwrap();
    let source = seed.replace(['¦', '⟦', '⟧'], "");
    assert!(source[caret..].starts_with(PAIR));
    (source, caret)
}

fn check(id: &str, source: &str, selection: Range<usize>, key: &str, expected: Option<&str>) {
    let step = match expected {
        Some(_) => json!({"key":key,"ownUndo":true}),
        None => json!({"key":key,"preserveEditorState":true,"statusContains":"源码"}),
    };
    let case = json!({
        "id":id, "source":source, "caretByte":selection.start, "endByte":selection.end,
        "steps":[step], "final":expected.unwrap_or(source), "requiresEdit":expected.is_some(),
    });
    for eol in ["\n", "\r\n"] {
        super::super::run_case(&case, eol);
    }
}

#[test]
fn delete_before_opening_tag_preserves_both_reported_tables() {
    for id in ["MD10-atom", "MD10-atom-cross"] {
        let (source, caret) = shared_seed(id);
        check(id, &source, caret..caret, "delete", None);
    }
}

#[test]
fn backspace_after_closing_tag_preserves_the_contents_and_selection() {
    let (source, start) = shared_seed("MD10-atom");
    let caret = start + PAIR.len();
    check(
        "MD10-closing-backspace",
        &source,
        caret..caret,
        "backspace",
        None,
    );
}

#[test]
fn selecting_the_complete_pair_deletes_only_that_cells_selected_content() {
    let (seed, start) = shared_seed("MD10-atom");
    let source = seed.replace("$y$", &format!("{PAIR} $y$"));
    let expected = source.replacen(PAIR, "", 1);
    check(
        "MD10-whole-pair",
        &source,
        start..start + PAIR.len(),
        "delete",
        Some(&expected),
    );
}

#[test]
fn ordinary_delete_inside_pair_preserves_tags_and_the_next_cell() {
    let (seed, start) = shared_seed("MD10-atom");
    let source = seed.replacen(PAIR, "<em>xy</em>", 1);
    let caret = start + "<em>".len();
    let expected = source.replacen("xy", "y", 1);
    check(
        "MD10-inside-pair",
        &source,
        caret..caret,
        "delete",
        Some(&expected),
    );
}

#[test]
fn standalone_br_is_still_deletable_as_one_atom() {
    let (seed, start) = shared_seed("MD10-atom-cross");
    let source = seed.replacen(PAIR, "<br>", 1);
    let expected = source.replacen("<br>", "", 1);
    check(
        "MD10-void-br",
        &source,
        start..start,
        "delete",
        Some(&expected),
    );
}

#[test]
fn nested_mixed_case_tag_pair_refuses_a_single_endpoint_replacement() {
    let (seed, _) = shared_seed("MD10-atom");
    let inner = "<EM title='原写法'>";
    let source = seed.replacen(PAIR, &format!("<em>a{inner}x</Em>b</em>"), 1);
    let start = source.find(inner).unwrap();
    let case = json!({
        "id":"MD10-nested-rename", "source":source,
        "caretByte":start, "endByte":start + inner.len(),
        "steps":[{"text":"z", "preserveEditorState":true, "statusContains":"源码"}],
        "final":source
    });
    for eol in ["\n", "\r\n"] {
        super::super::run_case(&case, eol);
    }
}

#[test]
fn tokens_in_separate_cells_do_not_make_a_pair() {
    let (seed, start) = shared_seed("MD10-atom");
    let source = seed.replacen(PAIR, "<em>x", 1).replace("$y$", "y</em> $y$");
    let expected = source.replacen("<em>", "", 1);
    check(
        "MD10-separate-cells",
        &source,
        start..start,
        "delete",
        Some(&expected),
    );
}
