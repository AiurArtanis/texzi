use super::*;
use serde_json::{Value, json};
pub(crate) fn test_slash_action(g: &ModeGate, args: &Value) {
    if let Some(trigger) = args["trigger"].as_str() {
        g.set_slash_trigger(SlashTrigger::from_setting(trigger));
    }
    if args["closed"] == true {
        assert!(g.slash_menu().is_none());
        return;
    }
    let menu = g.slash_menu().expect("mounted editor published slash menu");
    if args["opened"] == true {
        assert!(!menu.items.is_empty());
        return;
    }
    if let Some(count) = args["count"].as_u64() {
        assert_eq!(menu.items.len(), count as usize);
        return;
    }
    let kind = match args["kind"].as_str().unwrap() {
        "code" => SlashKind::Code,
        "quote" => SlashKind::Quote,
        "table" => SlashKind::Table,
        "h1" => SlashKind::Heading(1),
        "bullet" => SlashKind::Bullet,
        "task" => SlashKind::Todo,
        "ordered" => SlashKind::Ordered,
        "divider" => SlashKind::Divider,
        "image" => SlashKind::Image,
        x => panic!("unknown {x}"),
    };
    if let Some(expected) = args["query"].as_str() {
        assert_eq!(menu.query, expected)
    }
    if let Some(sized) = args["request"].as_bool() {
        assert!(menu.request.is_some());
        assert_eq!(menu.choose_table_size, sized);
        assert_eq!(menu.items[menu.selected].kind, kind);
    }
    match g.accept_slash(&menu, kind).unwrap() {
        SlashOutcome::Applied => {}
        SlashOutcome::Table(t) => {
            assert!(g.insert_slash_table(&t, 0, 3).is_err());
            g.insert_slash_table(&t, 3, 2).unwrap();
            assert!(g.insert_slash_table(&t, 3, 2).is_err());
        }
        SlashOutcome::Image(t) => {
            g.insert_slash_image(&t, "p a.png", "猫", "标题".into())
                .unwrap();
            assert!(g.insert_slash_image(&t, "again.png", "猫", None).is_err());
        }
        SlashOutcome::Link => {}
    }
    assert!(
        g.accept_slash(&menu, kind).is_err(),
        "a closed activation cannot be reused"
    );
}
fn check(case: Value) {
    for eol in ["\n", "\r\n"] {
        crate::quiet_input_tests::run_case(&case, eol);
    }
}
#[test]
fn trigger_membership_focus_and_keyboard_request() {
    for (id, trigger, prefix) in [
        ("slash-opened", "slash", "/"),
        ("backtick-opened", DOT_OR_BACKTICK, "`"),
        ("middle-dot-opened", DOT_OR_BACKTICK, "·"),
    ] {
        check(
            json!({"id":id,"source":"|\n\nEND","slashTrigger":trigger,"steps":[{"text":prefix},{"text":"h1"},{"key":"enter"},{"slash":{"kind":"h1","query":"h1","request":false}},{"text":"章","path":"doc/heading"}],"final":"# 章\n\nEND"}),
        );
    }
    check(
        json!({"id":"escape","source":"A |tail","steps":[{"text":"/"},{"key":"escape"},{"slash":{"closed":true}},{"text":"x"}],"final":"A /xtail"}),
    );
    check(
        json!({"id":"url","source":"https:|","steps":[{"text":"/"},{"slash":{"closed":true}}],"final":"https:/"}),
    );
    check(
        json!({"id":"code","source":"~~~\nx|\n~~~","steps":[{"text":"/"},{"slash":{"closed":true}}],"final":"~~~\nx/\n~~~"}),
    );
}

#[test]
fn switching_trigger_does_not_consume_existing_text() {
    check(json!({
        "id": "switch-trigger",
        "source": "A |tail",
        "steps": [
            {"text": "/"},
            {"slash": {"opened": true}},
            {"slash": {"trigger": DOT_OR_BACKTICK, "closed": true}},
            {"text": " /"},
            {"slash": {"closed": true}},
            {"text": " 张·三 、"},
            {"slash": {"closed": true}},
            {"text": " ·"},
            {"slash": {"opened": true}},
            {"key": "escape"},
            {"slash": {"closed": true}}
        ],
        "final": "A / / 张·三 、 ·tail"
    }));
}

#[test]
fn combined_trigger_waits_for_ime_commit() {
    for (id, prefix) in [("middle-dot-ime", "·"), ("backtick-ime", "`")] {
        check(json!({
            "id": id,
            "source": "A |tail",
            "slashTrigger": DOT_OR_BACKTICK,
            "steps": [
                {"composing": true, "value": prefix, "unpublished": true},
                {"sink": prefix, "unpublished": true},
                {"slash": {"closed": true}},
                {"composing": false, "value": ""},
                {"slash": {"opened": true}},
                {"key": "escape"},
                {"slash": {"closed": true}}
            ],
            "final": format!("A {prefix}tail")
        }));
    }
}

fn windows_ime_trigger_undo(prefix: &str, trigger: &str, eol: &str) {
    crate::quiet_input_tests::run_case(
        &json!({
            "id": format!("windows-ime-trigger-undo-{prefix}"),
            "source": "A |tail\n\nKEEP",
            "bom": true,
            "slashTrigger": trigger,
            "steps": [
                {"text": "Q"},
                {"text": " "},
                {"composing": true, "value": prefix, "preserveEditorState": true},
                {"slash": {"closed": true}},
                {"sink": format!("Q {prefix}"), "preserveEditorState": true},
                {"slash": {"closed": true}},
                {"composing": false, "value": "", "textContent": format!("A Q {prefix}tail"), "ownUndo": true},
                {"slash": {"opened": true}},
                {"key": "escape", "preserveEditorState": true},
                {"slash": {"closed": true}}
            ],
            "final": format!("A Q {prefix}tail\n\nKEEP")
        }),
        eol,
    );
}

macro_rules! windows_ime_trigger_undo_for {
    ($tests:ident, $prefix:literal, $setting:expr) => {
        mod $tests {
            #[test]
            fn lf() {
                super::windows_ime_trigger_undo($prefix, $setting, "\n");
            }

            #[test]
            fn crlf() {
                super::windows_ime_trigger_undo($prefix, $setting, "\r\n");
            }
        }
    };
}

windows_ime_trigger_undo_for!(windows_ime_slash_undo, "/", "slash");
windows_ime_trigger_undo_for!(windows_ime_middle_dot_undo, "·", super::DOT_OR_BACKTICK);
windows_ime_trigger_undo_for!(windows_ime_backtick_undo, "`", super::DOT_OR_BACKTICK);

#[test]
fn windows_ime_cancel_without_sink_change_leaves_later_typing_in_its_ordinary_undo_group() {
    for (id, typed, opens) in [("plain-letter", "x", false), ("direct-slash", "/", true)] {
        let mut steps = vec![
            json!({"text": "Q"}),
            json!({"text": " "}),
            json!({"composing": true, "value": "/", "preserveEditorState": true}),
            json!({"slash": {"closed": true}}),
            json!({"composing": false, "value": "", "preserveEditorState": true}),
            json!({"slash": {"closed": true}}),
            json!({"text": typed, "textContent": format!("A Q {typed}tail")}),
        ];
        if opens {
            steps.extend([
                json!({"slash": {"opened": true}}),
                json!({"key": "escape", "preserveEditorState": true}),
            ]);
        }
        steps.extend([
            json!({"slash": {"closed": true}}),
            // #330: the blank began this group, and the cancelled composition
            // did not end it.
            json!({"undo": true, "textContent": "A Qtail"}),
            json!({"undo": false, "textContent": format!("A Q {typed}tail")}),
        ]);
        check(json!({
            "id": format!("windows-ime-cancel-{id}"),
            "source": "A |tail\n\nKEEP",
            "bom": true,
            "steps": steps,
            "final": format!("A Q {typed}tail\n\nKEEP")
        }));
    }
}

#[test]
fn windows_ime_cancel_without_sink_change_keeps_ordinary_trigger_rules_for_batched_text() {
    check(json!({
        "id": "windows-ime-cancel-batched-typing",
        "source": "A |tail\n\nKEEP",
        "bom": true,
        "steps": [
            {"composing": true, "value": "/", "preserveEditorState": true},
            {"slash": {"closed": true}},
            {"composing": false, "value": "", "preserveEditorState": true},
            {"text": "Q /", "textContent": "A Q /tail"},
            {"slash": {"opened": true}},
            {"key": "escape", "preserveEditorState": true},
            {"slash": {"closed": true}}
        ],
        "final": "A Q /tail\n\nKEEP"
    }));
}

#[test]
fn non_windows_ime_trigger_keeps_its_undo_group_when_commit_follows_end() {
    use nsh_core::platform::Os;

    for (os, label) in [(Os::MacOs, "macos"), (Os::Android, "android")] {
        crate::quiet_input_tests::run_case_on_platform(
            &json!({
                "id": format!("{label}-ime-late-commit"),
                "source": "A |tail\n\nKEEP",
                "steps": [
                    {"text": "Q"},
                    {"text": " "},
                    {"composing": true, "value": "/", "preserveEditorState": true},
                    {"composing": false, "value": "", "preserveEditorState": true},
                    {"slash": {"closed": true}},
                    {"sink": "Q /", "textContent": "A Q /tail", "ownUndo": true},
                    {"slash": {"opened": true}},
                    {"key": "escape", "preserveEditorState": true}
                ],
                "final": "A Q /tail\n\nKEEP"
            }),
            "\n",
            os,
        );
    }
}

#[test]
fn combined_trigger_keeps_double_prefixes_and_code_as_editor_input() {
    for (id, first, second) in [
        ("mixed-trigger-dot-backtick", "·", "`"),
        ("mixed-trigger-backtick-dot", "`", "·"),
        ("repeat-middle-dot", "·", "·"),
        ("repeat-backtick", "`", "`"),
    ] {
        check(json!({
            "id": id,
            "source": "A |tail",
            "slashTrigger": DOT_OR_BACKTICK,
            "steps": [
                {"text": first},
                {"slash": {"opened": true}},
                {"text": " "},
                {"text": second},
                {"slash": {"closed": true}}
            ],
            "final": format!("A {first} {second}tail")
        }));
    }
    for (id, dismiss) in [
        ("backtick-inline-code-with-menu", false),
        ("backtick-inline-code-after-escape", true),
    ] {
        let mut steps = vec![
            json!({"text": "`"}),
            json!({"slash": {"opened": true}}),
            json!({"text": "fmt "}),
            json!({"slash": {"count": 0}}),
        ];
        if dismiss {
            steps.push(json!({"key": "escape"}));
        }
        steps.extend([
            json!({"text": "`"}),
            json!({"slash": {"closed": true}, "textContent": "A fmt tail"}),
        ]);
        check(json!({
            "id": id,
            "source": "A |tail\n\nKEEP",
            "bom": true,
            "slashTrigger": DOT_OR_BACKTICK,
            "steps": steps,
            "final": "A `fmt `tail\n\nKEEP"
        }));
    }
    check(json!({
        "id": "combined-in-existing-inline-code",
        "source": "A `red |blue`",
        "slashTrigger": DOT_OR_BACKTICK,
        "steps": [
            {"text": "·"},
            {"slash": {"closed": true}}
        ],
        "final": "A `red ·blue`"
    }));
    check(json!({
        "id": "combined-in-existing-fenced-code",
        "source": "~~~\nx |\n~~~",
        "slashTrigger": DOT_OR_BACKTICK,
        "steps": [
            {"text": "·"},
            {"slash": {"closed": true}},
            {"text": " "},
            {"text": "`"},
            {"slash": {"closed": true}}
        ],
        "final": "~~~\nx · `\n~~~"
    }));
}

#[test]
fn combined_and_slash_modes_leave_other_characters_literally_typed() {
    for (id, trigger, prefix) in [
        ("slash-excluded-in-combined", DOT_OR_BACKTICK, "/"),
        ("period-excluded-in-combined", DOT_OR_BACKTICK, "."),
        ("backtick-excluded-in-slash", "slash", "`"),
        ("middle-dot-excluded-in-slash", "slash", "·"),
    ] {
        check(json!({
            "id": id,
            "source": "A |tail",
            "slashTrigger": trigger,
            "steps": [
                {"text": prefix},
                {"slash": {"closed": true}}
            ],
            "final": format!("A {prefix}tail")
        }));
    }
}
#[test]
fn preserve_unselected_author_source_when_inserting_a_block() {
    check(
        json!({"id":"slash-after-entity","source":"A &amp; |末\n\n[x]: p","steps":[{"text":"/"},{"text":"h1"},{"slash":{"kind":"h1"}},{"text":"章"}],"final":"A &amp; 末\n\n# 章\n\n[x]: p"}),
    );
}
#[test]
fn supported_empty_blocks_and_resource_forms() {
    for (kind, key, path) in [
        ("code", "code", "doc/codeBlock"),
        ("quote", "quote", "doc/blockquote/paragraph"),
        ("ordered", "ordered", "doc/orderedList/listItem/paragraph"),
        ("task", "todo", "doc/taskList/taskItem/paragraph"),
        ("bullet", "bullet", "doc/bulletList/listItem/paragraph"),
        ("divider", "divider", "doc/paragraph"),
    ] {
        check(
            json!({"id":kind,"source":"|\n\nEND", "steps":[{"text":"/"},{"text":key},{"slash":{"kind":kind}},{"text":"Q","path":path}],"requiresEdit":true,"untouchedSuffix":"END"}),
        );
    }
}
#[test]
fn table_with_size_and_image_are_real_source_edits() {
    check(
        json!({"id":"table","source":"|\n\nEND","steps":[{"text":"/"},{"text":"table"},{"key":"right"},{"slash":{"kind":"table","request":true}},{"text":"Q","path":"doc/table/tableRow/tableCell/paragraph"}],"requiresEdit":true,"untouchedSuffix":"END"}),
    );
    check(
        json!({"id":"image","source":"A |末","steps":[{"text":"/"},{"text":"image"},{"slash":{"kind":"image"}}],"final":"A ![猫](<p a.png> \"标题\")末"}),
    );
}

#[test]
fn no_match_enter_returns_to_the_same_editor() {
    // Quiet a3a866c, view.rs::list_menu_key: an empty Slash menu releases
    // Enter to the editor. Keep text on both sides of the trigger space so
    // the source position maps to visible text before any key is delivered.
    check(json!({
        "id": "no-results",
        "source": "A |tail\n\nEND",
        "steps": [
            {"text": "/"},
            {"text": "unrelatedword"},
            {"slash": {"count": 0}},
            {"key": "enter", "path": "doc/paragraph", "textContent": "tail", "offset": 0, "ownUndo": true},
            {"slash": {"closed": true}},
            {"text": "Q", "path": "doc/paragraph", "textContent": "Qtail", "offset": 1, "ownUndo": true}
        ],
        "final": "A /unrelatedword\n\nQtail\n\nEND"
    }));
}
