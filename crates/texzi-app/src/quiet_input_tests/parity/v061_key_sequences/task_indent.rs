//! Empty task indentation with and without an existing ordinary child list.

use super::{TAIL, run_case};
use crate::rich_projection::{Projection, manager};
use nsh_base::rich_editor::state::{EditorState, EditorStateConfig, TextSelection};
use serde_json::json;

const CHECKED: &str = "- [x] 甲";
const SIBLING: &str = "- [x] 甲\n- [ ] ";
const SAME_FAMILY: &str = "- [x] 甲\n  - [ ] ";
const MIXED: &str = "- [x] 甲\n  - 子\n- [ ] ";
const MIXED_SAME_MARKER: &str = "- [x] 甲\n  - 子\n  - [ ] ";
const MIXED_SEPARATE_MARKER: &str = "- [x] 甲\n  - 子\n  * [ ] ";
const TOP: &str = "doc/taskList/taskItem/paragraph";
const NESTED: &str = "doc/taskList/taskItem/taskList/taskItem/paragraph";

fn assert_caret(projection: &Projection, byte: usize, item: usize, text: &str) -> usize {
    let pos = projection.rich_position(byte).expect("exact source caret");
    let at = projection.doc.resolve(pos).unwrap();
    assert_eq!(at.depth, 3);
    assert_eq!(at.node(1).ty().name(), "taskList");
    assert_eq!(at.index(1), item);
    assert_eq!(at.node(2).ty().name(), "taskItem");
    assert_eq!(at.node(2).attrs()["checked"], item == 0);
    assert_eq!(at.parent().ty().name(), "paragraph");
    assert_eq!(at.parent().text_content(), text);
    assert_eq!(at.parent_offset, text.chars().count());
    assert_eq!(projection.source_position(pos), Some(byte));
    pos
}

#[test]
fn projected_task_indent_requires_separate_marker_when_bullet_child_exists() {
    let manager = manager();
    let parse = |body: &str| Projection::parse(manager.schema(), format!("{body}{TAIL}")).unwrap();
    let before = parse(MIXED);
    let pos = assert_caret(&before, MIXED.len(), 1, "");
    let state = EditorState::create(
        EditorStateConfig::new(manager.schema().clone())
            .doc(before.doc.clone())
            .selection(TextSelection::create(&before.doc, pos, None)),
    )
    .unwrap();
    let mut transaction = None;
    crate::rich_owner::list_indentation(&state, false, Some(&mut |tr| transaction = Some(tr)))
        .unwrap();
    let transaction = transaction.expect("one list indentation transaction");

    let legacy = parse(MIXED_SAME_MARKER);
    let legacy_host = legacy.doc.child(0).child(0);
    assert_eq!(legacy_host.child_count(), 2);
    let legacy_bullet = legacy_host.child(1);
    assert_eq!(legacy_bullet.ty().name(), "bulletList");
    assert_eq!(legacy_bullet.child_count(), 2);
    assert_eq!(legacy_bullet.child(1).text_content(), "[ ]");
    assert_ne!(transaction.doc(), &legacy.doc);

    let separate = parse(MIXED_SEPARATE_MARKER);
    let outer = separate.doc.child(0);
    assert_eq!(outer.child_count(), 1);
    let host = outer.child(0);
    assert_eq!(host.attrs()["checked"], true);
    assert_eq!(host.child_count(), 3);
    let before_bullet = before.doc.child(0).child(0).child(1);
    assert_eq!(before_bullet.ty().name(), "bulletList");
    assert_eq!(before_bullet.text_content(), "子");
    assert_eq!(host.child(1), before_bullet);
    let nested = host.child(2);
    assert_eq!(nested.ty().name(), "taskList");
    assert_eq!(nested.child_count(), 1);
    assert_eq!(nested.child(0).ty().name(), "taskItem");
    assert_eq!(nested.child(0).attrs()["checked"], false);
    assert_eq!(nested.child(0).child_count(), 1);
    assert_eq!(nested.child(0).child(0).ty().name(), "paragraph");
    assert_eq!(nested.child(0).child(0).text_content(), "");
    assert_eq!(transaction.doc(), &separate.doc);
}

fn mixed(eol: &str) {
    mixed_case(MIXED, MIXED_SEPARATE_MARKER, eol);
}

fn mixed_case(source: &str, after: &str, eol: &str) {
    let manager = manager();
    let initial = Projection::parse(manager.schema(), format!("{source}{TAIL}")).unwrap();
    assert_caret(&initial, source.len(), 1, "");
    let after_tab = format!("{after}{TAIL}");
    run_case(
        &json!({
            "id": "v061-85-task-indent-after-bullet",
            "source": format!("{source}{TAIL}"), "caretByte": source.len(),
            "bom": true, "exactKeySequence": true, "requiresEdit": true,
            "untouchedSuffix": TAIL,
            "steps": [{"key": "tab", "raw": &after_tab, "offset": 0, "textContent": "",
                       "path": NESTED, "ownUndo": true}],
            "final": after_tab
        }),
        eol,
    );
}

fn same_family(eol: &str) {
    let manager = manager();
    let initial = Projection::parse(manager.schema(), format!("{CHECKED}{TAIL}")).unwrap();
    assert_caret(&initial, CHECKED.len(), 0, "甲");
    let after_enter = format!("{SIBLING}{TAIL}");
    let after_tab = format!("{SAME_FAMILY}{TAIL}");
    run_case(
        &json!({
            "id": "v061-85-task-enter-tab",
            "source": format!("{CHECKED}{TAIL}"), "caretByte": CHECKED.len(),
            "bom": true, "exactKeySequence": true, "requiresEdit": true,
            "untouchedSuffix": TAIL,
            "steps": [
                {"key": "enter", "raw": after_enter, "offset": 0, "textContent": "",
                 "path": TOP, "ownUndo": true},
                {"key": "tab", "raw": &after_tab, "offset": 0, "textContent": "",
                 "path": NESTED, "ownUndo": true}
            ],
            "final": after_tab
        }),
        eol,
    );
}

#[test]
fn mixed_lf() {
    mixed("\n");
}

#[test]
fn mixed_crlf() {
    mixed("\r\n");
}

#[test]
fn same_family_lf() {
    same_family("\n");
}

#[test]
fn same_family_crlf() {
    same_family("\r\n");
}

#[test]
fn mixed_keeps_an_already_distinct_task_marker() {
    mixed_case(
        "* [x] 甲
  - 子
* [ ] ",
        "* [x] 甲
  - 子
  * [ ] ",
        "
",
    );
}
