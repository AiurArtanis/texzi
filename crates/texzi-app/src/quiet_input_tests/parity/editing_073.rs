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

#[test]
fn code_delimiters_and_command_trigger_keep_separate_ownership() {
    for command in [false, true] {
        for (id, start, input, expected) in [
            ("old", "前`code`|余", "k", "前`code`k余"),
            ("inner", "前`co|de`余", "甲", "前`co甲de`余"),
            ("new", "前文|", " `code` 后文", "前文 `code` 后文"),
            ("two", "QA|", " ``a`b``后文", "QA ``a`b``后文"),
            ("mid", "前|余", "`code`乙", "前`code`乙余"),
        ] {
            check(id, start, keys(input), expected, command);
        }
    }
    let mut steps = keys(" `");
    steps.extend([json!({"slash":{"opened":true}}), json!({"key":"escape"})]);
    steps.extend(keys("code` 后文"));
    check("dismiss", "前文|", steps, "前文 `code` 后文", true);
}
