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
        ("backtick-opened", "backtick", "`"),
        ("middle-dot-opened", "middle-dot", "·"),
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
            {"slash": {"trigger": "middle-dot", "closed": true}},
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
fn middle_dot_ime_commit_opens_after_preedit() {
    check(json!({
        "id": "middle-dot-ime",
        "source": "A |tail",
        "slashTrigger": "middle-dot",
        "steps": [
            {"composing": true, "value": "·", "unpublished": true},
            {"sink": "·", "unpublished": true},
            {"slash": {"closed": true}},
            {"composing": false, "value": ""},
            {"slash": {"opened": true}},
            {"key": "escape"},
            {"slash": {"closed": true}}
        ],
        "final": "A ·tail"
    }));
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
