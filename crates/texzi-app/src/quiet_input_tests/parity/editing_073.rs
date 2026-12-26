//! Mounted rich input, explicit save and complete Store undo/redo on both line endings.
use super::super::run_case;
use serde_json::{Value, json};

const TAIL: &str = "\n\n未改 &#32; 旁 &amp; &nbsp; \\*\n\nQA-tail";

fn keys(text: &str) -> Vec<Value> {
    text.chars()
        .map(|ch| json!({"text":ch.to_string()}))
        .collect()
}

fn check(id: &str, source: &str, steps: Vec<Value>, expected: &str, command_ticks: bool) {
    let mut case = json!({
        "id": id, "source": format!("{source}{TAIL}"), "bom": true,
        "steps": steps, "final": format!("{expected}{TAIL}"), "requiresEdit":true,
        "untouchedSuffix":TAIL
    });
    if command_ticks {
        case["slashTrigger"] = json!(crate::settings::DOT_OR_BACKTICK);
    }
    for eol in ["\n", "\r\n"] {
        run_case(&case, eol);
    }
}

#[test]
fn only_new_spaces_can_become_literal_after_more_input() {
    for (id, prefix, input) in [
        ("plain", "QA", "中文 A B"),
        ("double", "QA", "中文  A  B"),
        ("heading", "## QA", "中文 A B"),
        ("bullet", "- QA", "中文 A B"),
        ("author", "QA&#32;", "中文 A B"),
    ] {
        check(
            id,
            &format!("{prefix}|"),
            keys(input),
            &format!("{prefix}{input}"),
            false,
        );
    }
    check("middle", "Q|A", keys("  "), "Q  A", false);
    check("edge", "QA|", keys(" "), "QA&#32;", false);
    check(
        "paste",
        "QA|",
        vec![json!({"matrixPaste":{"text":"中文 A B"}})],
        "QA中文 A B",
        false,
    );
    check(
        "ime",
        "QA|",
        vec![
            json!({"composing":true,"value":"zhong","unpublished":true}),
            json!({"sink":"zhong","unpublished":true}),
            json!({"sink":"中文 A B","unpublished":true}),
            json!({"composing":false,"value":""}),
        ],
        "QA中文 A B",
        false,
    );
}
