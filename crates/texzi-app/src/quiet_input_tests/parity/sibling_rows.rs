//! The two independent routes reported in #160. The space must work
//! before the first item has acquired any text.
use super::super::run_case;
use serde_json::json;

#[test]
fn heading_space_opens_an_empty_item_at_the_marker() {
    for eol in ["\n", "\r\n"] {
        for tail in [
            "\n",
            "\n\nTail __Keep__  \n",
            "\n\n- Next\n- More\n",
            "\n\n+ Next\n+ More\n",
        ] {
            run_case(
                &json!({
                    "id":"160-heading-space", "source":format!("## 示例标题|{tail}"), "bom":true,"requiresEdit":true,
                    "steps":[{"key":"enter"},{"key":"enter"},
                        {"text":"-", "raw":format!("## 示例标题\n\n\n\n\\-{tail}"), "path":"doc/paragraph"},
                        {"text":" ", "path":"doc/bulletList/listItem/paragraph","textContent":"","offset":0}],
                    "final":format!("## 示例标题\n\n\n\n- {tail}")
                }),
                eol,
            );
        }
    }
}

#[test]
fn delete_whole_items_preserves_following_marker_and_direction() {
    for eol in ["\n", "\r\n"] {
        for key in ["delete", "backspace"] {
            for reverse in [false, true] {
                for (body, mark) in [
                    ("- A\n- ‹B\n- C›\n- D\n- E", "- "),
                    ("- A\n- ‹B\n- C\n- ›D\n- E", "- "),
                    ("+ A\n+ ‹B\n+ C›\n+ D\n+ E", "+ "),
                ] {
                    run_case(
                        &json!({
                            "id":"160-whole-items", "source":format!("{body}\n\nTail __keep__  \n"),"reverseSelection":reverse,"bom":true,"requiresEdit":true,
                            "steps":[{"key":key, "path":"doc/bulletList/listItem/paragraph","textContent":"D","offset":0,"ownUndo":true}],
                            "final":format!("{mark}A\n{mark}D\n{mark}E\n\nTail __keep__  \n")
                        }),
                        eol,
                    );
                }
            }
        }
    }
    run_case(
        &json!({
            "id":"160-whole-items-mixed","source":"- A\n- ‹B\n- C›\n- D\n- E\n", "reverseSelection":true,
            "originalDisk":"\u{feff}- A\r\n- B\n- C\r\n- D\n- E\r\n",
            "steps":[{"key":"backspace","ownUndo":true,"textContent":"D","offset":0}],
            "finalDisk":"\u{feff}- A\r\n- D\n- E\r\n","requiresEdit":true
        }),
        "mixed",
    );
}
