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
fn replacing_selected_code_keeps_delimiters_but_an_outside_caret_does_not() {
    for (id, source, expected) in [
        (
            "289-repeat",
            "**repeat** repeat _repeat_ `‹repeat›`",
            "**repeat** repeat _repeat_ `repeaT`",
        ),
        ("289-suffix", "前``A`‹𠀀B›``后", "前``A`repeaT``后"),
    ] {
        for reverse in [false, true] {
            let case = json!({"id":id,"source":format!("{source}{TAIL}"),"bom":true,
                "reverseSelection":reverse,"steps":keys("repeaT"),"requiresEdit":true,
                "final":format!("{expected}{TAIL}"),"untouchedSuffix":TAIL});
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
    check(
        "289-after",
        "前``A`B``|后",
        keys("中文"),
        "前``A`B``中文后",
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
            ("series", "前|", "`a`乙`b`后", "前`a`乙`b`后"),
            ("escaped-ticks", "前|", r"\`a\`", r"前\\`a\\&#96;"),
            ("author-escape", r"前\`a|", "`", r"前\`a`"),
        ] {
            check(id, start, keys(input), expected, command);
        }
        check(
            "ime-after-code",
            "前`code`|余",
            vec![
                json!({"composing":true,"value":"yi","unpublished":true}),
                json!({"sink":"yi","unpublished":true}),
                json!({"sink":"乙","unpublished":true}),
                json!({"composing":false,"value":""}),
            ],
            "前`code`乙余",
            command,
        );
        check(
            "paste-after-code",
            "前`code`|余",
            vec![json!({"matrixPaste":{"text":"后文"}})],
            "前`code`后文余",
            command,
        );
        check(
            "replace-selection",
            "前‹原文›后",
            vec![json!({"text":"`"})],
            "前`后",
            command,
        );
    }
    let mut steps = keys(" `");
    steps.extend([json!({"slash":{"opened":true}}), json!({"key":"escape"})]);
    steps.extend(keys("code` 后文"));
    check("dismiss", "前文|", steps, "前文 `code` 后文", true);
}

#[test]
fn typed_tags_preserve_authored_escapes_and_heading_shortcuts() {
    for (start, text, expected) in [
        ("|", "#项目/子项", "#项目/子项"),
        ("QA|", " #项目", "QA #项目"),
        ("\\#|", "项目", "\\#项目"),
        ("|", "# 标题", "# 标题"),
    ] {
        check("typed-tag", start, keys(text), expected, false);
    }
}

#[test]
fn indentation_and_lift_use_the_same_physical_line() {
    for (parent, next, child) in [
        ("1. 甲\n2. 乙", "3. ", "   1. "),
        ("- 甲\n- 乙", "- ", "  - "),
        ("8) 甲\n9) 乙", "10) ", "   1) "),
    ] {
        let line = |prefix: &str| format!("{parent}\n{prefix}{TAIL}");
        for lift in [false, true] {
            let mut steps = vec![
                json!({"key":"enter","raw":line(next),"save":true,"ownUndo":true}),
                json!({"key":"tab","raw":line(child),"save":true,"ownUndo":true}),
            ];
            if lift {
                steps.push(json!({"key":"shift+tab","raw":line(next),"save":true,"ownUndo":true}));
            }
            steps.push(json!({"text":"丙"}));
            let prefix = if lift { next } else { child };
            check(
                "tight",
                &format!("{parent}|"),
                steps,
                &format!("{parent}\n{prefix}丙"),
                false,
            );
        }
    }
    check(
        "dedented-next",
        "1. 甲\n2. 乙|\n3. 邻 __keep__",
        vec![
            json!({"key":"enter","ownUndo":true}),
            json!({"key":"tab","raw":format!("1. 甲\n2. 乙\n   1. \n3. 邻 __keep__{TAIL}"),"ownUndo":true}),
            json!({"text":"丙"}),
        ],
        "1. 甲\n2. 乙\n   1. 丙\n3. 邻 __keep__",
        false,
    );
    check(
        "loose",
        "- 甲\n\n- 乙|",
        vec![json!({"key":"tab","ownUndo":true})],
        "- 甲\n\n  - 乙",
        false,
    );
}
