//! #85 sequential keys on one mounted rich editor, followed by disk round-trips.

mod task_indent;

use super::super::run_case;
use serde_json::json;

const TAIL: &str = "\n\n尾 __Keep__ &amp;";

fn list(eol: &str, marker: &str, list_type: &str, id: &str, second: &str) {
    let next_marker = if marker == "1. " { "2. " } else { marker };
    // Golden for an empty child: unlike a child with text, the empty marker
    // cannot interrupt the parent's paragraph.
    let separator = if second.is_empty() { "\n\n" } else { "\n" };
    let indentation = " ".repeat(marker.len());
    let after_enter = format!("{marker}甲\n{next_marker}{second}{TAIL}");
    let after_tab = format!("{marker}甲{separator}{indentation}{marker}{second}{TAIL}");
    run_case(
        &json!({
            "id": id, "source": format!("{marker}甲|{second}{TAIL}"), "bom": true,
            "exactKeySequence": true, "requiresEdit": true, "untouchedSuffix": TAIL,
            "steps": [
                {"key": "enter", "raw": after_enter, "offset": 0, "textContent": second,
                 "path": format!("doc/{list_type}/listItem/paragraph"), "ownUndo": true},
                {"key": "tab", "raw": &after_tab, "offset": 0, "textContent": second,
                 "path": format!("doc/{list_type}/listItem/{list_type}/listItem/paragraph"),
                 "ownUndo": true}
            ],
            "final": after_tab
        }),
        eol,
    );
}

fn heading(eol: &str) {
    let head = "前章\n\n# 标题| ###\n\n正文 __保留__";
    let states = [
        ("前章\n\n# 标 ###\n\n正文 __保留__", "doc/heading", "标", 1),
        ("前章\n\n#  ###\n\n正文 __保留__", "doc/heading", "", 0),
        ("前章\n\n正文 __保留__", "doc/paragraph", "前章", 2),
        ("前\n\n正文 __保留__", "doc/paragraph", "前", 1),
    ];
    let steps: Vec<_> = states
        .iter()
        .enumerate()
        .map(|(index, (body, path, text, offset))| {
            json!({
                "key": "backspace", "raw": format!("{body}{TAIL}"), "path": path,
                "textContent": text, "offset": offset, "ownUndo": index == 2
            })
        })
        .collect();
    run_case(
        &json!({
            "id": "v061-85-heading-backspace", "source": format!("{head}{TAIL}"), "bom": true,
            "exactKeySequence": true, "requiresEdit": true, "untouchedSuffix": TAIL,
            "steps": steps, "final": format!("{}{TAIL}", states.last().unwrap().0)
        }),
        eol,
    );
}

macro_rules! pair {
    ($group:ident, $run:ident $(, $arg:expr)*) => {
        mod $group {
            #[test]
            fn lf() {
                super::$run("\n" $(, $arg)*);
            }
            #[test]
            fn crlf() {
                super::$run("\r\n" $(, $arg)*);
            }
        }
    };
}

pair!(
    empty_ordered,
    list,
    "1. ",
    "orderedList",
    "v061-85-empty-ordered",
    ""
);
pair!(
    empty_bullet,
    list,
    "- ",
    "bulletList",
    "v061-85-empty-bullet",
    ""
);
pair!(
    split_ordered,
    list,
    "1. ",
    "orderedList",
    "v061-85-split-ordered",
    "乙"
);
pair!(
    split_bullet,
    list,
    "- ",
    "bulletList",
    "v061-85-split-bullet",
    "乙"
);
pair!(heading_backspace, heading);
