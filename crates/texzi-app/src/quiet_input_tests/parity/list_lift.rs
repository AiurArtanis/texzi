//! #286: a second Backspace starts at the nonempty item created by Enter.
//! Each gesture crosses the normal mounted editor and an explicit save.
use super::super::run_case;
use serde_json::json;

const SEEDS: [(&str, &str, &str, &str, &str); 3] = [
    ("period", "3. QA be", "4. ", "\n4. item", "\n\n"),
    ("paren", "3) QA be", "4) ", "\n4) item", "\n\n"),
    (
        "bullet",
        "- outer\n  - QA be",
        "  - ",
        "\n  - item\n- last",
        "\n- ",
    ),
];

#[test]
fn backspace_lifts_the_split_item_but_removes_an_inline_break() {
    for (id, left, marker, siblings, lifted) in SEEDS {
        for action in ["split", "hard", "outdent", "loose"] {
            let hard = action == "hard";
            let outdent = action == "outdent";
            let loose = action == "loose";
            if (outdent || loose) && id != "bullet" {
                continue;
            }
            let suffix = format!("{}{siblings}\n\nQA-tail\n", if loose { "\n" } else { "" });
            let source = format!("{left}|ta{suffix}");
            let separator = if hard {
                format!("\\\n{}", " ".repeat(marker.len()))
            } else {
                format!("\n{marker}")
            };
            let split = format!("{left}{separator}ta{suffix}");
            let (output, path, offset) = if hard {
                (
                    source.replace('|', ""),
                    if id == "bullet" {
                        "doc/bulletList/listItem/bulletList/listItem/paragraph"
                    } else {
                        "doc/orderedList/listItem/paragraph"
                    },
                    5,
                )
            } else if outdent {
                (
                    format!("{left}{lifted}ta{suffix}"),
                    "doc/bulletList/listItem/paragraph",
                    0,
                )
            } else if id == "bullet" {
                // A single LF here would join "ta" to the preceding child.
                // The bullet after it already interrupts a paragraph.
                (
                    format!("{left}\n\n  ta{suffix}"),
                    "doc/bulletList/listItem/paragraph",
                    0,
                )
            } else {
                // #318: only a blank line keeps the next number an item. A
                // CommonMark reader takes `4.` below text for more text.
                (format!("{left}{lifted}ta\n{suffix}"), "doc/paragraph", 0)
            };
            let start = if id == "bullet" { 17 } else { 8 };
            let split_at = start + if hard { 1 } else { 4 };
            let lifted_at = if hard {
                start
            } else if outdent {
                23
            } else if id == "bullet" {
                split_at
            } else {
                12
            };
            let case = json!({
                "id":format!("286-{id}-{action}"),
                "source":source,"switchFromSource":true,"exactKeySequence":true,
                "untouchedSuffix":suffix,"final":output,
                "steps":[
                    {"key":if hard {"shift+enter"} else {"enter"},"save":true,"ownUndo":true,"raw":split,
                     "selection":[split_at,split_at]},
                    {"text":"λ","save":true,"ownUndo":true,"raw":format!("{left}{separator}λta{suffix}"),
                     "selection":[split_at+1,split_at+1]},
                    {"key":"backspace","save":true,"ownUndo":true,"raw":split,"selection":[split_at,split_at]},
                    {"key":if outdent {"shift+tab"} else {"backspace"},"save":true,"ownUndo":true,"raw":output,"path":path,"offset":offset,
                     "selection":[lifted_at,lifted_at]}
                ]
            });
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn nested_backspace_preserves_authored_gaps_and_the_parent_of_repeated_siblings() {
    for (before, after) in [("\n\n", "\n"), ("\n", "\n\n"), ("\n \t\n", "\n  \n")] {
        let left = "*   甲 &amp;\n    *  头 __keep__";
        let gap = if before == "\n" { "\n\n" } else { before };
        let tail = format!("{after}    *  two\n    *  two\n*   尾\n\nTail  \n");
        let case = json!({
            "id":"296-authored","source":format!("{left}{before}    *  |two{tail}"),
            "bom":true,"switchFromSource":true,"exactKeySequence":true,"untouchedSuffix":tail,
            "steps":[
                {"key":"backspace","save":true,"ownUndo":true,"path":"doc/bulletList/listItem/paragraph","offset":0,
                 "raw":format!("{left}{gap}    two{tail}"),"selection":[20,20]},
                {"text":"续","save":true,"ownUndo":true,"offset":1,"selection":[21,21]}
            ],
            "final":format!("{left}{gap}    续two{tail}")
        });
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    }
}

#[test]
fn middle_lift_preserves_authored_start_and_the_blocks_of_later_siblings() {
    let tail = "\n\n009) __keep__ &amp;\n\nTail  \n";
    let case = json!({
        "id":"286-authored","source":format!("7) one\n8) |two{tail}"),
        "bom":true,"switchFromSource":true,"exactKeySequence":true,
        "steps":[{"key":"backspace","ownUndo":true,"path":"doc/paragraph","offset":0}],
        "untouchedSuffix":tail,"final":format!("7) one\n\ntwo{tail}")
    });
    for eol in ["\n", "\r\n"] {
        run_case(&case, eol);
    }
    let source = "- outer\n  - one\n  - |two\n  - next\n\n    ~~~\n    opaque\n    ~~~\n- last\n";
    run_case(
        &json!({
            // The fence of the next item is not touched, so nothing is refused.
            "id":"286-fence-below","source":source,"switchFromSource":true,
            "steps":[{"key":"backspace","ownUndo":true}],
            "final":source.replace("\n  - |two", "\n\n  two")
        }),
        "\r\n",
    );
}

// Quiet's native block model demotes a list item to Text on this key.
// Keep its writer output visible as a reference, never as Texzi's byte oracle.
#[test]
fn quiet_reference_demotes_the_item_in_place() {
    use quiet_core::{
        editor::core::{Core, Pos, Selection},
        markdown::{self, Options},
        model::BlockKind,
    };
    for (id, left, _, siblings, _) in SEEDS {
        let mut disk = format!("{left}ta{siblings}\n\nQA-tail\n");
        let mut editor = Core::new(markdown::parse_file(&disk, "", None));
        let first = &editor.doc.blocks[0];
        let item = if id == "bullet" {
            &first.children[0]
        } else {
            first
        };
        assert_eq!(item.text.text, "QA beta");
        editor.sel = Selection::caret(Pos::new(item.id, 5));
        for i in 1..=4 {
            match i {
                1 => editor.enter(),
                2 => editor.insert_text("λ"),
                _ => editor.backspace(),
            }
            let active = editor.block(editor.sel.head.block).unwrap();
            assert_eq!(active.text.text, if i == 2 { "λta" } else { "ta" });
            assert_eq!(editor.sel.head.offset, usize::from(i == 2) * "λ".len());
            assert_eq!(matches!(active.kind, BlockKind::Text), i == 4);
            disk = markdown::write_file_with(
                &editor.doc,
                "",
                &Options {
                    original: Some(&disk),
                    ..Default::default()
                },
            )
            .text;
            eprintln!("QUIET_REFERENCE {id} {i} {disk:?}");
        }
    }
}
