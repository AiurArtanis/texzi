//! What the clipboard brings is written the way it is spelled. Each case is
//! saved, undone, redone and opened again by the replay.
use crate::{
    editor_owner::NativeView,
    quiet_input_tests::{copied, run_case},
    rich_owner::ModeGate,
};
use nsh_base::{editor::ExternalDocument, rich_editor::view::InputEvent};
use serde_json::{Value, json};

const URL: &str = "https://a.test/file";
const LINK: &str = "[https://a.test/file](https://a.test/file)";

fn plain(text: &str) -> Value {
    json!({ "text": text })
}

fn both((text, html): (String, String)) -> Value {
    json!({ "text": text, "html": html })
}

/// One paste is one undo, in the ordinary display and beside shown source.
fn paste(id: &str, source: &str, payload: &Value, expected: &str, eols: &[&str]) {
    for live in [false, true] {
        let case = json!({
            "id": format!("{id}-live-{live}"), "source": source, "live": live,
            "steps": [{"matrixPaste": payload, "ownUndo": true, "raw": expected, "save": true}],
            "final": expected, "requiresEdit": true,
        });
        for eol in eols {
            run_case(&case, eol);
        }
    }
}

const BOTH: &[&str] = &["\n", "\r\n"];
/// A file without a line break gets the platform's.
const NEW: &[&str] = &["\r\n"];

#[test]
fn issue_326_marks_pasted_at_the_end_of_a_line_keep_the_blanks_behind_the_caret() {
    for (source, text, expected) in [
        ("p| ", "**x**", "p**x** "),
        ("p| ", "_x_", "p_x_ "),
        ("p| ", "`x`", "p`x` "),
        ("p| ", "[x](a.md)", "p[x](a.md) "),
        ("p| ", "~~x~~", "p~~x~~ "),
        ("p| ", "**x**.", "p**x**. "),
        ("p|  ", "**x**", "p**x**  "),
        ("p|\t", "**x**", "p**x**\t"),
        ("- p| \n- q", "**x**", "- p**x** \n- q"),
        ("> p| \n\nQ", "**x**", "> p**x** \n\nQ"),
        ("## p| \n\nQ", "**x**", "## p**x** \n\nQ"),
        ("p|   \n\nKEEP  \n", "**x**", "p**x**   \n\nKEEP  \n"),
        ("p|  \nnext", "**x**", "p**x**  \nnext"),
        ("前文|", " `code` 后文 ", "前文 `code` 后文 "),
    ] {
        paste("326", source, &plain(text), expected, BOTH);
    }
}

#[test]
fn issue_326_a_bold_word_copied_from_another_document_keeps_the_blank_too() {
    let bold = both(copied("**‹x›**", "\n"));
    paste("326-copied", "p| ", &bold, "p**x** ", BOTH);
    let word = both(copied("‹x› y", "\n"));
    paste("326-copied-plain", "p| ", &word, "px ", BOTH);
}

#[test]
fn issue_245_a_pasted_address_becomes_a_link_and_keeps_the_blanks_behind_it() {
    for (source, before, after, bytes) in [
        ("pre| ", "pre", " ", 46),
        ("> pre|  \n\nQ", "> pre", "  \n\nQ", 0),
        ("- pre|   \n\nQ", "- pre", "   \n\nQ", 0),
        ("> p| ", "> p", " ", 46),
        ("## p| ", "## p", " ", 47),
        ("- [ ] p| ", "- [ ] p", " ", 50),
        ("> p|\t", "> p", "\t", 46),
        ("- p|\t", "- p", "\t", 46),
        ("> > p| ", "> > p", " ", 0),
        ("> - p| ", "> - p", " ", 0),
        ("1. p| ", "1. p", " ", 0),
        ("> p|  \n> q", "> p", "  \n> q", 0),
        ("- p|  \n  q", "- p", "  \n  q", 0),
    ] {
        let expected = format!("{before}{LINK}{after}");
        if bytes > 0 {
            assert_eq!(expected.len(), bytes, "{source:?}");
        }
        paste("245", source, &plain(URL), &expected, BOTH);
    }
}

#[test]
fn a_bar_pasted_into_a_cell_is_text_and_the_row_is_offered_as_source() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let raw = "| a | b |\n|---|---|\n| c | d |\n";
    let source = NativeView::fixture(raw);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.set_live_source(true);
    let caret = |byte: usize| nsh_base::editor::ExternalSelections {
        primary: 0,
        ranges: vec![(byte, byte)],
    };
    let at = source.snapshot().unwrap();
    let cell = raw.find("c ").unwrap() + 1;
    source
        .select(at.revision, at.view_epoch, caret(cell))
        .unwrap();
    gate.to_rich();
    let paste = |text: &str| {
        let owner = gate.active.borrow().as_ref().unwrap().clone();
        assert!(owner.input(InputEvent::Paste { text, html: "" }));
        owner.input(InputEvent::Done);
    };
    let body = || source.snapshot().unwrap().rope.to_string();
    paste("x");
    assert_eq!(gate.take_row_offer(), None);
    paste("1|2");
    assert_eq!(body(), raw.replacen("c ", "cx1\\|2 ", 1));
    let offer = gate.take_row_offer().expect("one offer");
    assert_eq!(gate.take_row_offer(), None);
    gate.accept_row_offer(offer).unwrap();
    assert_eq!(body(), raw.replacen("c ", "cx ", 1));
    let shown = gate
        .session()
        .state()
        .selection()
        .resolved_head()
        .parent()
        .text_content();
    assert_eq!(shown, "| cx | d |");
    // In the row a bar is what it is, and a second line has no place.
    paste("|y");
    assert_eq!(
        body(),
        raw.replacen("c ", "cx|y ", 1),
        "{}",
        gate.status.get()
    );
    paste("p\nq");
    assert!(
        gate.status.get().contains("一行文字"),
        "{}",
        gate.status.get()
    );
    assert_eq!(body(), raw.replacen("c ", "cx|y ", 1));
    assert_eq!(gate.take_row_offer(), None);
    // After another change undo would take back the wrong one.
    assert!(gate.accept_row_offer(offer).is_err());
    assert_eq!(body(), raw.replacen("c ", "cx|y ", 1));
}

#[test]
fn issue_334_and_335_a_document_copied_as_markdown_arrives_byte_for_byte() {
    for source in [
        "[[note]]",
        "[[tile.png|32]]",
        "[图](tile.png)",
        "![图](tile.png)",
        "![](tile.png)",
        "![[tile.png]]",
        "L ![图](tile.png) R",
        "**L** ![图](tile.png) R",
        "> ![图](tile.png)",
        "- ![图](tile.png)",
        "# 标题\n\n![图](tile.png)",
        // #328: the breaks inside and between paragraphs are the text's own.
        "A\nB",
        "A\\\nB",
        "A  \nB",
        "A\n\nB",
        "A\n\n\nB\n",
        // #327: no paragraph of its own between blocks.
        "> QA\n\nEnd",
        "1. A\n\n2. B",
        "# 标题\n- a\n- b\n",
        "```rust\nfn main() {}\n```\n",
        "| a | b |\n|---|:-:|\n| 1 | \\| |\n",
        "A &amp; __b__ \\* [x][id]\n\n[id]: ./a.md\n",
        "- [ ] a\n- [x] b\n  1. c\n",
        "$$\nE=mc^2\n$$\n\n---\n\n尾  \n",
        // #327: the nine lines of #312, loose and with an empty item.
        "1. 这是1\n\n2. 这是2\n\n   1. 这是2-1\n   2. \n   3. 这是2-3\n\n3. 这是3",
    ] {
        let (text, html) = crate::quiet_input_tests::copied_as_markdown(source, "\n");
        assert_eq!((text.as_str(), html.as_str()), (source, ""));
        paste("334-335", "|", &plain(&text), source, NEW);
        paste(
            "334-335-into",
            "|\n\n尾",
            &plain(&text),
            &format!("{source}\n\n尾"),
            BOTH,
        );
    }
}

#[test]
fn issue_328_an_ordinary_copy_keeps_the_breaks_of_the_source() {
    for source in ["A\nB", "A\\\nB", "A  \nB", "A\n\nB", "A\n\n\n\nB"] {
        for eol in BOTH {
            let own = both(copied(&format!("‹{source}›"), eol));
            paste("328-copy", "|", &own, source, NEW);
        }
    }
}

#[test]
fn issue_328_plain_text_goes_in_as_it_does_in_the_source_view() {
    for breaks in 1..=3 {
        let text = format!("aa{}bb", "\n".repeat(breaks));
        let expected = format!("P{text}\n\nQ");
        paste("328-lines", "P|\n\nQ", &plain(&text), &expected, BOTH);
        let text = text.replace('\n', "\r\n");
        paste("328-lines-crlf", "P|\n\nQ", &plain(&text), &expected, BOTH);
    }
    for text in ["\na\n", "a\n", "\na", "a\n\n", "\n\na"] {
        let expected = format!("L{text}R\n\nKEEP  \n");
        paste(
            "328-edges",
            "L|R\n\nKEEP  \n",
            &plain(text),
            &expected,
            BOTH,
        );
        let text = text.replace('\n', "\r\n");
        paste(
            "328-edges-crlf",
            "L|R\n\nKEEP  \n",
            &plain(&text),
            &expected,
            BOTH,
        );
    }
    for (text, bytes) in [
        ("| A | B |\n| --- | --- |\n| 1 | 2 |\n", 0),
        ("|A|B|\n|:---|---:|\n|x\\|y|2|", 41),
        ("A\tB\nC\tD", 22),
    ] {
        let expected = format!("{text}\n\nKEEP __K__  \n");
        if bytes > 0 {
            assert_eq!(expected.len(), bytes);
        }
        paste(
            "328-table",
            "|\n\nKEEP __K__  \n",
            &plain(text),
            &expected,
            BOTH,
        );
    }
}

#[test]
fn issue_329_text_typed_after_a_paste_continues_the_pasted_text() {
    for (text, typed, clip) in [
        ("A\n\nB", "A\n\nB!", plain("A\n\nB")),
        ("- A\n- B", "- A\n- B!", plain("- A\n- B")),
        ("A\nB", "A\nB!", plain("A\nB")),
        // What the ordinary Copy of this editor brings.
        ("A\n\nB", "A\n\nB!", both(copied("‹A\n\nB›", "\n"))),
        ("- A\n- B", "- A\n- B!", both(copied("- ‹A\n- B›", "\n"))),
        ("## A", "## A!", both(copied("## ‹A›", "\n"))),
        ("A", "A!", both(copied("‹A›", "\n"))),
    ] {
        for tail in ["K", "KEEP __K__  \n"] {
            for live in [false, true] {
                let case = json!({
                    "id": "329", "source": format!("|\n\n{tail}"), "live": live,
                    "steps": [
                        {"matrixPaste": clip, "ownUndo": true, "raw": format!("{text}\n\n{tail}")},
                        {"undo": true, "raw": format!("\n\n{tail}")},
                        {"undo": false, "raw": format!("{text}\n\n{tail}")},
                        {"text": "!", "raw": format!("{typed}\n\n{tail}")},
                    ],
                    "final": format!("{typed}\n\n{tail}"), "requiresEdit": true,
                });
                for eol in BOTH {
                    run_case(&case, eol);
                }
            }
        }
    }
}

const NESTED: &str = "1. 这是1\n2. 这是2\n   1. 这是2-1\n   2. \n   3. 这是2-3\n3. 这是3";

#[test]
fn issue_312_a_copied_list_keeps_its_spelling_and_the_list_it_is_pasted_into() {
    assert_eq!(NESTED.len(), 76 - 5);
    for eol in BOTH {
        let all = both(copied(&format!("1. ‹{}›", &NESTED[3..]), eol));
        paste("312-new", "|", &all, NESTED, NEW);
        let joined =
            format!("{NESTED}\n4. 这是1\n5. 这是2\n   1. 这是2-1\n   2. \n   3. 这是2-3\n6. 这是3");
        paste("312-end", &format!("{NESTED}|"), &all, &joined, BOTH);
        paste(
            "312-after",
            &format!("P\n\n|\n\n{NESTED}"),
            &all,
            &format!("P\n\n{NESTED}\n\n{NESTED}"),
            BOTH,
        );
    }
}

#[test]
fn issue_234_a_pasted_bar_stays_in_its_cell_and_the_other_cells_keep_their_spelling() {
    for (cell, text, written) in [
        ("A\\|a¦|B", "`A|B`", "A\\|a`A\\|B`|B"),
        ("a¦|\\|", "`A|B`", "a`A\\|B`|\\|"),
        ("a¦|&#124;", "x|y", "ax\\|y|&#124;"),
        (
            "a¦|<em>B</em>",
            "**中** [邻](./qa-neighbor.md)",
            "a**中** [邻](./qa-neighbor.md)|<em>B</em>",
        ),
        ("a¦|B", URL, &format!("a{LINK}|B")),
    ] {
        let head = "|H|K|\n|---|---|\n|";
        let at = cell.find('¦').unwrap();
        let source = format!("{head}{}|", cell.replace('¦', ""));
        let expected = format!("{head}{written}|");
        for live in [false, true] {
            let case = json!({
                "id": "234", "source": source, "caretByte": head.len() + at, "live": live,
                "steps": [{"matrixPaste": {"text": text}, "ownUndo": true, "raw": expected, "save": true}],
                "final": expected, "requiresEdit": true,
            });
            for eol in BOTH {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn text_copied_from_a_quote_or_an_item_leaves_the_container_behind() {
    for (source, expected) in [
        ("> ‹A\n> B›", "A\nB"),
        ("> - ‹A\n> - B›", "- A\n- B"),
        ("- X\n  - ‹A\n  - B›", "- A\n- B"),
        ("P ‹__a__ b› c", "__a__ b"),
    ] {
        for eol in BOTH {
            paste("own", "|", &both(copied(source, eol)), expected, NEW);
        }
    }
}

/// An ordinary copy, pasted on a line of its own and into a line of text.
fn copy_and_paste(source: &str, alone: &str, beside: &str) {
    for eol in BOTH {
        let clip = both(copied(source, eol));
        paste("own-alone", "|", &clip, alone, NEW);
        paste(
            "own-beside",
            "L|R\n\nK",
            &clip,
            &format!("{beside}\n\nK"),
            BOTH,
        );
    }
}

#[test]
fn issue_327_a_copy_that_leaves_a_container_takes_all_of_its_markers_along() {
    for (source, alone, beside) in [
        ("> ‹QA\n\nEnd›", "> QA\n\nEnd", "L\n\n> QA\n\nEndR"),
        ("> ‹A\n> b\n\nC›", "> A\n> b\n\nC", "L\n\n> A\n> b\n\nCR"),
        ("> A\n>\n> ‹B\n\nC›", "> B\n\nC", "L\n\n> B\n\nCR"),
        (
            "> - ‹A\n> - b\n\nC›",
            "> - A\n> - b\n\nC",
            "L\n\n> - A\n> - b\n\nCR",
        ),
        ("> # ‹A\n>\n> B›", "# A\n\nB", "L\n\n# A\n\nBR"),
        (
            "10. A\n\n    ‹B\n\n    b\n\nC›",
            "B\n\nb\n\nC",
            "LB\n\nb\n\nCR",
        ),
        (
            "| ‹a | b |\n|---|:-:|\n| c | \\| |\n\nE›",
            "| a | b |\n|---|:-:|\n| c | \\| |\n\nE",
            "L\n\n| a | b |\n|---|:-:|\n| c | \\| |\n\nER",
        ),
    ] {
        copy_and_paste(source, alone, beside);
    }
}

#[test]
fn a_whole_heading_stays_one_on_its_own_line_and_is_text_beside_text() {
    for (source, alone, beside) in [
        ("## ‹标题›", "## 标题", "L标题R"),
        ("# __‹A__ b›", "# __A__ b", "L__A__ bR"),
        ("‹标题›\n====", "标题\n====", "L标题R"),
        // A part of it is text.
        ("## 标‹题›", "题", "L题R"),
        ("# 标‹题\n\n正›文", "# 题\n\n正", "L\n\n# 题\n\n正R"),
    ] {
        copy_and_paste(source, alone, beside);
    }
}

#[test]
fn copied_code_is_never_read_as_markdown() {
    for (source, alone, beside) in [
        (
            "```py\nx ‹*a* [b](c)› d\n```",
            "```py\n*a* [b](c)\n```",
            "L\\*a\\* \\[b\\]\\(c\\)R",
        ),
        (
            "```rust\nfn ‹a() {}\n```\n\n正文›",
            "```rust\na() {}\n```\n\n正文",
            "L\n\n```rust\na() {}\n```\n\n正文R",
        ),
        (
            "正‹文\n\n~~~\n# x› y\n~~~",
            "文\n\n~~~\n# x\n~~~",
            "L文\n\n~~~\n# x\n~~~\n\nR",
        ),
    ] {
        copy_and_paste(source, alone, beside);
    }
    // A line that begins like a heading goes in as a block of code.
    let note = both(copied("```py\n‹# note\na * b * c›\n```", "\n"));
    paste("own-code", "|", &note, "```py\n# note\na * b * c\n```", NEW);
}

#[test]
fn text_that_looks_like_a_marker_stays_text() {
    copy_and_paste("A ‹- b›", "\\- b", "L- bR");
}

#[test]
fn one_block_of_another_program_gets_a_line_of_its_own() {
    for (html, alone, beside) in [
        ("<h2>标题</h2>", "## 标题", "L\n\n## 标题\n\nR"),
        ("<blockquote><p>A</p></blockquote>", "> A", "L\n\n> A\n\nR"),
        ("<ul><li>A</li></ul>", "- A", "L\n\n- A\n\nR"),
        ("<b>x</b>", "**x**", "L**x**R"),
    ] {
        let clip = json!({ "text": "A", "html": html });
        paste("html-alone", "|", &clip, alone, NEW);
        let beside = format!("{beside}\n\nK");
        paste("html-beside", "L|R\n\nK", &clip, &beside, BOTH);
    }
}

#[test]
fn a_paste_over_text_of_two_containers_lands_in_the_first_one() {
    let blocks = both((
        "P\n\n- L\n\nQ".into(),
        "<p>P</p><ul><li>L</li></ul><p>Q</p>".into(),
    ));
    for (source, payload, expected) in [
        (
            "- Outer\n  - ch‹ild\n\nY› Z",
            &blocks,
            "- Outer\n  - chP\n\n    - L\n\n    Q Z",
        ),
        (
            "- [ ] Ta‹sk\n- [x] Done\n\nY› Z",
            &blocks,
            "- [ ] TaP\n\n  - L\n\n  Q Z",
        ),
        (
            "A ‹X\n\n- one\n- tw›o\n- three",
            &blocks,
            "A P\n\n- L\n\nQo\n- three",
        ),
        (
            "- a‹b\n- cd\n\n> e›f\n> gh",
            &plain("one two"),
            "- aone twof\n  gh",
        ),
        (
            "- a‹b\n- cd\n\nY› Z",
            &plain("- m\n- n"),
            "- a\n- m\n- n\n-  Z",
        ),
    ] {
        paste("330-across-paste", source, payload, expected, BOTH);
    }
}
