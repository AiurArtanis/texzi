//! #330: what the active block shows, and the keys that work on that source.
//! `¦` marks the caret, since tables have bars of their own.
use super::{marked, run_case};
use serde_json::{Value, json};

/// Steps in the mounted editor with the active block shown as source.
fn live(id: &str, before: &str, steps: Value) {
    let (raw, (start, end)) = marked(before);
    let last = steps
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find_map(|step| step["source"].as_str())
        .map_or_else(|| raw.clone(), |after| marked(after).0);
    let case = json!({
        "id": id, "source": raw, "caretByte": start, "endByte": end, "live": true,
        "switchFromSource": true, "steps": steps, "final": last,
    });
    for eol in ["\n", "\r\n"] {
        run_case(&case, eol);
    }
}

const ROW: &str = "texzi.markdown.table.editRowSource";

#[test]
fn a_cell_shows_its_own_source_and_a_typed_bar_is_text() {
    live(
        "330-cell",
        "| **a**¦ | b |\n|:---:|---|\n| c | d |\n",
        json!([
            {"text":"|","source":"| **a**\\|¦ | b |\n|:---:|---|\n| c | d |\n","textContent":"**a**\\|","ownUndo":true},
            {"text":"x","source":"| **a**\\|x¦ | b |\n|:---:|---|\n| c | d |\n"},
            {"key":"backspace","source":"| **a**\\|¦ | b |\n|:---:|---|\n| c | d |\n"},
        ]),
    );
}

/// C02. A backslash in front of a bar decides whether the cell ends there. No
/// key and no paste in one cell may hand text over to the next one.
#[test]
fn a_backslash_in_a_cell_never_moves_the_border_to_the_next_one() {
    let head = "|H|K|\n|---|---|\n";
    let refused = |step: Value| {
        let mut step = step;
        step["unpublished"] = json!(true);
        step["statusContains"] = json!("单元格");
        step
    };
    for (before, step, after) in [
        // Typed in front of the bar that ends the cell.
        ("|a¦|B|", json!({"text":"\\"}), "|a\\¦ |B|"),
        ("|a|B¦|", json!({"text":"\\"}), "|a|B\\¦ |"),
        ("|a|B¦", json!({"text":"\\"}), "|a|B\\¦"),
        ("|a ¦ |B|", json!({"text":"\\"}), "|a \\¦ |B|"),
        // Taken away behind it.
        ("|a\\b¦|B|", json!({"key":"backspace"}), "|a\\¦ |B|"),
        ("|a\\\\¦|B|", json!({"key":"backspace"}), "|a\\¦ |B|"),
        ("|‹a\\\\›\\\\|B|", json!({"text":"x"}), "|x¦\\\\|B|"),
        // A bar and what makes it text go together.
        ("|a\\|¦|B|", json!({"key":"backspace"}), "|a¦|B|"),
        ("|a¦\\|b|C|", json!({"key":"delete"}), "|a¦b|C|"),
        ("|a\\|¦b|C|", json!({"key":"ctrl+backspace"}), "|a¦b|C|"),
        // Nothing keeps the cells here.
        (
            "|a\\¦|b|C|",
            refused(json!({"key":"backspace"})),
            "|a\\¦|b|C|",
        ),
        (
            "|a‹\\›|b|C|",
            refused(json!({"key":"delete"})),
            "|a‹\\›|b|C|",
        ),
        ("|a¦\\|b|C|", refused(json!({"text":"\\"})), "|a¦\\|b|C|"),
        ("|a‹\\›|b|C|", refused(json!({"text":"x"})), "|a‹\\›|b|C|"),
        // Pasted.
        (
            "|a¦|B|",
            json!({"matrixPaste":{"text":"C:\\"}}),
            "|aC:\\¦ |B|",
        ),
        // Without a bar at its start a row begins with its first text.
        ("a¦|B", json!({"key":"backspace"}), "|¦|B"),
        ("-¦a|B", json!({"text":" "}), "|- ¦a|B"),
        ("‹a›|B", json!({"text":"#"}), "|#¦|B"),
        ("‹a›|B", json!({"text":"x"}), "x¦|B"),
    ] {
        for (above, below) in [(head, ""), (head, "\n|c|d|\n\nEnd")] {
            let place = |row: &str| format!("{above}{row}{below}");
            let mut step = step.clone();
            step["source"] = json!(place(after));
            live("C02", &place(before), json!([step]));
        }
    }
    // The heading and its line of alignments stay a table.
    live(
        "C02-head",
        "|H¦|K|\n|:-:|---|\n|a|B|",
        json!([
            {"text":"\\","source":"|H\\¦ |K|\n|:-:|---|\n|a|B|"},
            {"text":"*","source":"|H\\*¦ |K|\n|:-:|---|\n|a|B|","textContent":"H\\*"},
            {"key":"backspace","source":"|H\\¦ |K|\n|:-:|---|\n|a|B|"},
            {"key":"backspace","source":"|H¦ |K|\n|:-:|---|\n|a|B|"},
        ]),
    );
    // What an input method commits is text like any other.
    live(
        "C02-ime",
        &format!("{head}|a¦|B|"),
        json!([
            {"composing":true,"value":"lujing","unpublished":true},
            {"sink":"lujing","unpublished":true},
            {"sink":"路径\\"},
            {"composing":false,"value":"","source":format!("{head}|a路径\\¦ |B|"),"ownUndo":false},
        ]),
    );
}

/// C04. The Store has the text already when its receipt does not fit. Another
/// way to paste or to delete would do it a second time.
#[test]
fn an_accepted_edit_with_a_lost_receipt_is_never_written_again() {
    for live in [true, false] {
        for (source, step, raw) in [
            ("A|B\n\nC", json!({"matrixPaste":{"text":"x"}}), "AxB\n\nC"),
            (
                "A|B\n\nC",
                json!({"matrixPaste":{"text":"p\n\nq"}}),
                "Ap\n\nqB\n\nC",
            ),
            ("AB|CD\n\nE", json!({"key":"backspace"}), "ACD\n\nE"),
            ("AB|CD\n\nE", json!({"key":"delete"}), "ABD\n\nE"),
            ("A‹BC›D\n\nE", json!({"key":"delete"}), "AD\n\nE"),
            ("AB|CD\n\nE", json!({"text":"x"}), "ABxCD\n\nE"),
            ("AB|CD\n\nE", json!({"key":"enter"}), "AB\n\nCD\n\nE"),
        ] {
            let (text, (start, end)) = marked(source);
            let mut step = step;
            step["loseReceipt"] = json!(true);
            step["raw"] = json!(raw);
            step["undos"] = json!(1);
            step["statusContains"] = json!("已提交");
            let case = json!({
                "id": format!("C04 {live} {source:?} {raw:?}"), "source": text, "caretByte": start, "endByte": end, "live": live,
                "switchFromSource": true, "steps": [step], "final": raw,
            });
            run_case(&case, "\n");
        }
    }
}

/// C12. Clearing the last line of an unclosed fence showed that such a line had
/// no place of its own: the next letter went to the line above, or out of the
/// item that holds the code.
#[test]
fn code_goes_on_in_its_next_line_wherever_it_is() {
    for (id, before, keys, after) in [
        // Without a second fence, down to the end of the file.
        ("open", "```\nAB¦", "⏎x⏎⏎y", "```\nAB\nx\n\ny¦"),
        (
            "open-indent",
            "P\n\n~~~py\n    a¦",
            "⏎b⏎c",
            "P\n\n~~~py\n    a\n    b\n    c¦",
        ),
        ("open-empty", "```\n¦\n", "x", "```\nx¦\n"),
        ("open-back", "```\nAB\n\n¦", "⌫⌫C", "```\nABC¦"),
        (
            "open-quote",
            "> ```\n> AB¦",
            "⏎x⏎⏎y",
            "> ```\n> AB\n> x\n> \n> y¦",
        ),
        (
            "open-item",
            "- ```\n  AB¦",
            "⏎x⏎⏎y",
            "- ```\n  AB\n  x\n  \n  y¦",
        ),
        (
            "open-both",
            "> - ```\n>   AB¦",
            "⏎x⏎y",
            "> - ```\n>   AB\n>   x\n>   y¦",
        ),
        // With one, typed or not, also on the line of the marker.
        (
            "item",
            "P\n\n- ¦",
            "```⏎x⏎y",
            "P\n\n- ```\n  x\n  y¦\n  ```",
        ),
        (
            "item-number",
            "1. ```¦\n   ```",
            "⏎x⏎y",
            "1. ```\n   x\n   y¦\n   ```",
        ),
        (
            "item-second",
            "- a\n- ¦\n- c",
            "```⏎x",
            "- a\n- ```\n  x¦\n  ```\n- c",
        ),
        ("item-pair", "P\n\n- ¦", "```⌫", "P\n\n- ``¦"),
        (
            "quote",
            "P\n\n> ¦",
            "```⏎x⏎y",
            "P\n\n> ```\n> x\n> y¦\n> ```",
        ),
        // Below a closed one text is text.
        ("closed", "```\nAB\n```\n\n¦", "x", "```\nAB\n```\n\nx¦"),
    ] {
        let mut steps: Vec<Value> = keys
            .chars()
            .map(|ch| match ch {
                '⏎' => json!({"key": "enter"}),
                '⌫' => json!({"key": "backspace"}),
                ch => json!({"text": ch.to_string()}),
            })
            .collect();
        steps.last_mut().unwrap()["source"] = json!(after);
        live(&format!("C12-{id}"), before, steps.into());
    }
}

/// One leaf that could not be read back took the places of all text in its
/// block, down to the last item of a list. No caret could be there, the view of
/// the source did not change to this one, and where a key made such a leaf, the
/// caret went to another item.
#[test]
fn every_spelling_of_a_text_has_its_places() {
    for (id, before, keys, after) in [
        (
            "quote",
            "> 甲\n> \\-乙¦\n\n丙",
            "x⌫⌫丁",
            "> 甲\n> \\-丁¦\n\n丙",
        ),
        ("quote-above", "> 甲¦\n> \\- 乙", "丁", "> 甲丁¦\n> \\- 乙"),
        ("item", "- 甲\n  \\#乙¦\n- 丙", "x", "- 甲\n  \\#乙x¦\n- 丙"),
        ("item-front", "- 甲\n  ¦\\*乙", "x", "- 甲\n  x¦\\*乙"),
        ("both", "> - A\n>   &lt;B¦", "x", "> - A\n>   &lt;Bx¦"),
        (
            "table",
            "> |ab|\n> |-|-|\n> \\|c|¦",
            "x",
            "> |ab|\n> |-|-|\n> \\|c|x¦",
        ),
        (
            "code",
            "- \n- `甲\n  ¦乙\n- 丙",
            "`x",
            "- \n- `甲\n  `x¦乙\n- 丙",
        ),
        ("note", "> 甲\n> [^1¦\n\n丙", "]x", "> 甲\n> [^1]x¦\n\n丙"),
        (
            "formula",
            "$a$\n乙¦\n\n丙",
            " **x**",
            "$a$\n乙 **x**¦\n\n丙",
        ),
        (
            "formula-item",
            "- \n- $a$\n  乙¦",
            " x",
            "- \n- $a$\n  乙 x¦",
        ),
        ("late-code", "甲` 乙\n¦丙", "`x", "甲` 乙\n`x¦丙"),
        ("escape-first", "¦\\*甲", "x", "x¦\\*甲"),
        (
            "address",
            "- 甲¦\n- https://a.b/?x=1&amp;y=2",
            "x",
            "- 甲x¦\n- https://a.b/?x=1&amp;y=2",
        ),
        (
            "address-end",
            "https://a.b/c\\_d¦",
            "x⌫⌫e",
            "https://a.b/c\\_e¦",
        ),
        (
            "address-link",
            "> <https://a.b/?x=1&amp;y=2> 甲¦",
            "x",
            "> <https://a.b/?x=1&amp;y=2> 甲x¦",
        ),
    ] {
        let mut steps: Vec<Value> = keys
            .chars()
            .map(|ch| match ch {
                '⌫' => json!({"key": "backspace"}),
                ch => json!({"text": ch.to_string()}),
            })
            .collect();
        steps.last_mut().unwrap()["source"] = json!(after);
        live(&format!("spelling-{id}"), before, steps.into());
    }
}

/// A part of the markup is text in the source at the caret, and Ctrl+C and Ctrl+X
/// take just that. They took nothing of an address, and with one letter of a
/// formula or of the address of an image they took all of it.
#[test]
fn what_is_selected_in_the_shown_source_is_what_goes_to_the_clipboard() {
    for (before, copied, after) in [
        ("P [甲](‹http://x.y›) d", "http://x.y", "P [甲](¦) d"),
        ("P $x‹y›z$ d", "y", "P $x¦z$ d"),
        ("P ![al](‹p.png›) d", "p.png", "P ![al](¦) d"),
        ("P ‹**›ab** d", "**", "P ¦ab** d"),
        ("P ‹\\›*甲 d", "\\", "P ¦*甲 d"),
        ("‹# ›甲", "# ", "¦甲"),
        ("```‹js›\nab\n```", "js", "```¦\nab\n```"),
        ("P <b>‹甲›</b> d", "甲", "P <b>¦</b> d"),
        ("| a\\‹|b› | c |\n|-|-|", "|b", "| a\\¦ | c |\n|-|-|"),
        ("‹[甲](http://x›.y) d", "[甲](http://x", "¦.y) d"),
        ("P ‹a $x›y$ d", "a $x", "P ¦y$ d"),
        // With all the markup at its ends the rendered text stands for it.
        ("‹# 甲›\n\n乙", "甲", "¦\n\n乙"),
        ("‹**甲** 乙›\n\n丙", "甲 乙", "¦\n\n丙"),
        ("- 甲\n- ‹[乙](u) `丙`›", "乙 丙", "- 甲\n- ¦"),
        // The ordinary display has these as well, with their styles.
        ("P **‹甲乙›** d", "甲乙", "P **¦** d"),
        ("P 甲‹乙›丙 d", "乙", "P 甲¦丙 d"),
        ("P [甲‹乙›](u) d", "乙", "P [甲¦](u) d"),
        // #60: a blank stays a blank, at both ends of the text.
        ("‹甲› **乙** 丙", "甲", " ¦**乙** 丙"),
        ("甲 ‹**乙** 丙›", "乙 丙", "甲 ¦"),
    ] {
        let copies = json!({"key": "ctrl+c", "clipboard": copied, "source": before});
        let cuts = json!({"key": "ctrl+x", "clipboard": copied, "source": after});
        // N04. Another program can hold the clipboard, and then nothing goes.
        let refused = json!({"key": "ctrl+x", "clipboard": copied, "clipboardHeld": true,
            "source": before, "unpublished": true, "statusContains": "剪贴板没有接收"});
        live(before, before, json!([copies, refused, refused, cuts]));
        // A cut takes what the Backspace key takes.
        live(
            before,
            before,
            json!([{"key": "backspace", "source": after}]),
        );
    }
    // A list that is selected as one object goes with its markers.
    for (before, after) in [
        ("甲\n\n‹- 乙›\n\n丙", "甲¦\n\n丙"),
        ("甲\n\n‹- 乙 [丙](u)\n- 丁›", "甲¦"),
        ("‹- 乙\n- 丙›\n\n丁", "¦丁"),
    ] {
        for key in ["ctrl+x", "delete"] {
            live(
                before,
                before,
                json!([{"key": key, "source": after, "ownUndo": true}]),
            );
        }
        let refused = json!({"key": "ctrl+x", "clipboardHeld": true, "source": before,
            "unpublished": true, "statusContains": "剪贴板没有接收"});
        live(before, before, json!([refused]));
    }
}

/// A rule, a fence and the line below a heading show as text. What was pasted
/// there went into the block beside it.
#[test]
fn a_paste_goes_to_the_caret_in_every_line_that_shows() {
    for (before, after) in [
        ("甲\n\n-¦--\n\n乙", "甲\n\n-x¦--\n\n乙"),
        ("甲\n\n---¦\n\n乙", "甲\n\n---x¦\n\n乙"),
        ("甲\n==¦=\n\n乙", "甲\n==x¦=\n\n乙"),
        ("```¦js\n甲\n```", "```x¦js\n甲\n```"),
        ("```js\n甲\n``¦`", "```js\n甲\n``x¦`"),
        ("¦$a$ 乙", "x¦$a$ 乙"),
        ("1. 甲\n¦\n   乙", "1. 甲\n\nx¦\n\n   乙"),
    ] {
        for paste in [
            json!({"matrixPaste": {"text": "x"}}),
            json!({"plainPaste": "x"}),
        ] {
            let mut paste = paste;
            paste["source"] = json!(after);
            paste["ownUndo"] = json!(true);
            live(&format!("line {before:?}"), before, json!([paste]));
        }
    }
}

/// An address that is pasted beside text becomes a link that shows it. Inside of
/// shown markup it is the address that the link or the image has from now on.
#[test]
fn an_address_pasted_into_shown_markup_stays_an_address() {
    let new = "https://a.b/c?d=e";
    let titled = format!("<a href=\"{new}\">题</a>");
    for html in ["", titled.as_str()] {
        for (before, after) in [
            ("P [甲](¦) d", "P [甲](%¦) d"),
            ("P [甲](‹http://x.y›) d", "P [甲](%¦) d"),
            ("![甲](‹p.png›)\n乙", "![甲](%¦)\n乙"),
            ("> [甲](http://‹x.y› \"t\")", "> [甲](http://%¦ \"t\")"),
            ("| [甲](‹u›) | c |\n|-|-|", "| [甲](%¦) | c |\n|-|-|"),
        ] {
            let after = after.replace('%', new);
            let paste = json!({"matrixPaste": {"text": new, "html": html}, "source": after, "ownUndo": true});
            live(before, before, json!([paste]));
        }
    }
    // Beside the markup it is prose.
    for (before, after) in [
        ("P [甲](u)¦", "P [甲](u)[%](%)¦"),
        ("P ¦**乙**", "P [%](%)¦**乙**"),
    ] {
        let after = after.replace('%', new);
        let paste = json!({"matrixPaste": {"text": new}, "source": after, "ownUndo": true});
        live(before, before, json!([paste]));
    }
}

/// A key that the text has no use for leaves the caret on its side of a mark.
#[test]
fn a_shortcut_of_the_window_does_not_move_the_caret() {
    for (before, after) in [
        ("P *乙¦*", "P *乙x¦*"),
        ("# 甲 `乙¦`", "# 甲 `乙x¦`"),
        ("[¦甲](u) 乙", "[x¦甲](u) 乙"),
    ] {
        let steps = json!([{"key": "ctrl+s", "source": before}, {"text": "x", "source": after}]);
        live(&format!("shortcut {before:?}"), before, steps);
    }
}

/// Ctrl+Shift+V gets its text later, when the source at the caret shows again.
/// With any markup in front of the caret nothing came.
#[test]
fn a_plain_paste_goes_to_the_caret_in_the_shown_source() {
    for (before, text, after) in [
        ("P **a** b¦", "x", "P **a** bx¦"),
        ("P **a** ‹b› c", "x *y*", "P **a** x \\*y\\*¦ c"),
        ("P **a** b¦\n\nQ", "x\ny", "P **a** bx\n\ny¦\n\nQ"),
        ("P **a** b ¦\n\nQ", "# x", "P **a** b # x¦\n\nQ"),
        ("- **a**\n- ¦", "# x", "- **a**\n- \\# x¦"),
        ("P\n\n¦\n\nQ", "# x\n- y", "P\n\n\\# x\n\n\\- y¦\n\nQ"),
        (
            "| **a** b¦ | c |\n|-|-|",
            "x|y",
            "| **a** bx\\|y¦ | c |\n|-|-|",
        ),
        // In markup and in code nothing is escaped.
        (
            "P [**甲**](‹u›) d",
            "http://x.y/*",
            "P [**甲**](http://x.y/*¦) d",
        ),
        ("```\nab¦\n```", "*x*\n- y", "```\nab*x*\n- y¦\n```"),
        ("P $x‹y›$", "\\alpha_1", "P $x\\alpha_1¦$"),
        // At the edge of a mark it stays on its side.
        ("P *乙¦*", "x", "P *乙x¦*"),
        ("P **乙**¦ 丙", "x", "P **乙**x¦ 丙"),
        ("[¦甲](u) 乙", "x", "[x¦甲](u) 乙"),
    ] {
        let paste = json!({"plainPaste": text, "source": after, "ownUndo": true});
        live(&format!("plain {before:?}"), before, json!([paste]));
    }
}

/// N02. Blanks, tabs and empty lines are a part of the text. Lines are paragraphs
/// as in the ordinary display, so an empty line is an empty one.
#[test]
fn a_plain_paste_keeps_every_blank_and_every_empty_line() {
    for (before, text, after) in [
        ("A¦B", " ", "A ¦B"),
        ("A¦B", "\t", "A\t¦B"),
        ("A¦B", " x ", "A x ¦B"),
        ("P **a** b¦", "  ", "P **a** b  ¦"),
        ("P **a** b¦\n", "\r\nX\r\n", "P **a** b\n\nX\n\n¦\n"),
        ("P **a** b¦ c\n", "x\n\ny", "P **a** bx\n\n\n\ny¦ c\n"),
        (
            "P **a** b¦\n\nQ",
            "x\n\n\ny",
            "P **a** bx\n\n\n\n\n\ny¦\n\nQ",
        ),
        (
            "P **a** b¦\n",
            "x \n  \n  y\t",
            "P **a** bx \n\n  \n\n  y\t¦\n",
        ),
        ("P\n\n¦\n\nQ", "\t", "P\n\n\t¦\n\nQ"),
        ("P\n\n¦\n\nQ", "\nx\n", "P\n\n\n\nx\n\n¦\n\nQ"),
        ("- **a**¦\n- b", " ", "- **a** ¦\n- b"),
        ("- **a**¦\n- b", "x\n\ny", "- **a**x\n\n\n\n  y¦\n- b"),
        ("> **a**¦\n\nQ", "\nx", "> **a**\n>\n> x¦\n\nQ"),
        ("# *T*¦\n\nQ", " \tx ", "# *T* \tx ¦\n\nQ"),
        ("| **a**¦ | c |\n|-|-|", " x ", "| **a** x ¦ | c |\n|-|-|"),
        ("```\na¦\n```", " \n\n\tb", "```\na \n\n\tb¦\n```"),
        // Over a selection, whichever way that goes.
        ("P **‹a b›** c", " ", "P ** ¦** c"),
        ("P ‹**a** b›c\n", "\n", "P \n\n¦c\n"),
        ("‹a\n\n**b**› c", "x\n\ny", "x\n\n\n\ny¦ c"),
        // Only what would make code of a paragraph is written as an entity.
        ("P\n\n¦\n\nQ", "   x", "P\n\n   x¦\n\nQ"),
        ("P\n\n¦\n\nQ", "    x", "P\n\n&#32;   x¦\n\nQ"),
        ("P **a**¦\n", "x\n\ty", "P **a**x\n\n&#9;y¦\n"),
    ] {
        let paste = json!({"plainPaste": text, "source": after, "ownUndo": true, "save": true});
        live(
            &format!("plain {before:?} {text:?}"),
            before,
            json!([paste]),
        );
    }
    // A cell has one line, and nothing of the others is lost without a word.
    let cell = "| **a**¦ | c |\n|-|-|";
    for text in ["\n", "\nx", "x\n\n", "x\ny"] {
        live(
            "plain lines in a cell",
            cell,
            json!([{"plainPaste": text, "source": cell, "unpublished": true, "statusContains": "原文未变"}]),
        );
    }
    // The line break that a spreadsheet puts behind a cell is not in the cell.
    live(
        "plain cell",
        cell,
        json!([{"plainPaste": "x\r\n", "source": "| **a**x¦ | c |\n|-|-|"}]),
    );
}

/// N02. What is pasted as text is no list, no heading and no code, whatever is
/// beside it, and it makes none of that either.
#[test]
fn a_plain_paste_is_text_wherever_it_lands() {
    for (before, text, after) in [
        ("A¦B\n", "- a\n- b", "A- a\n\n\\- b¦B\n"),
        ("P **a**¦\n", "```\nx", "P **a**```\n\nx¦\n"),
        ("P **a**¦\n", "1. x\ny", "P **a**1. x\n\ny¦\n"),
        ("**甲**\n¦乙", "# x", "**甲**\n\\# x¦乙"),
        ("**甲**\n¦", "===", "**甲**\n\n\\===¦"),
        ("1¦", ". x", "1\\. x¦"),
        ("P ¦*b*", "x\\", "P x\\\\¦*b*"),
        ("P **a** x¦\nb", "\\", "P **a** x\\\\¦\nb"),
        ("P ¦b_ c", "_a", "P \\_a¦b_ c"),
        ("P `a¦b` c", "*x*", "P `a*x*¦b` c"),
        ("P **a** ¦", "snake_case", "P **a** snake_case¦"),
        // In an address each character is what it is, but it makes no block.
        ("P [**甲**](¦u) c\n", "x_y", "P [**甲**](x_y¦u) c\n"),
        (
            "P [**甲**](¦u) c\n",
            "- x\n- y",
            "P [**甲**](- x\n\n\\- y¦u) c\n",
        ),
        ("P **a*¦* c\n", "```\nx", "P **a*```\nx¦* c\n"),
        // A paragraph that is only shown as it is written is one all the same.
        (
            "P <b>甲</b> ¦乙\n",
            "- x\n- y",
            "P <b>甲</b> - x\n\n\\- y¦乙\n",
        ),
        ("P <b>甲</b> ¦乙\n", "a_b *c*", "P <b>甲</b> a_b *c*¦乙\n"),
        // On its side of a mark, which the ordinary display does not know.
        ("P **a**¦ c", "_x_", "P **a**\\_x\\_¦ c"),
        ("P ¦**a**", "_x_", "P \\_x\\_¦**a**"),
        ("P a¦*b*", "*x", "P a\\*x¦*b*"),
    ] {
        let paste = json!({"plainPaste": text, "source": after, "ownUndo": true, "save": true});
        live(
            &format!("plain {before:?} {text:?}"),
            before,
            json!([paste]),
        );
    }
}

/// N02. A blank behind a dash or a number makes an item of a line, one behind a
/// hash a heading, and a tab in front of it code. Pasted as text it is a blank, and
/// the line is what it was when the caret has left.
#[test]
fn a_blank_that_is_pasted_as_text_makes_no_other_block() {
    let item = "doc/bulletList/listItem/paragraph";
    for (before, text, after, path, shown) in [
        ("-¦foo", " x", "-&#32;x¦foo", "doc/paragraph", "- xfoo"),
        ("-¦foo", " ", "-&#32;¦foo", "doc/paragraph", "- foo"),
        ("-¦foo", "  ", "-&#32; ¦foo", "doc/paragraph", "-  foo"),
        ("-¦foo", "\t", "-&#9;¦foo", "doc/paragraph", "-\tfoo"),
        ("+¦甲", " - y", "+&#32;- y¦甲", "doc/paragraph", "+ - y甲"),
        ("1.¦foo", " x", "1.&#32;x¦foo", "doc/paragraph", "1. xfoo"),
        ("#¦foo", " ", "#&#32;¦foo", "doc/paragraph", "# foo"),
        (
            "甲\n-¦乙",
            " ",
            "甲\n-&#32;¦乙",
            "doc/paragraph",
            "甲\n- 乙",
        ),
        ("- [x]¦a\n- b", " ", "- [x]&#32;¦a\n- b", item, "[x] a"),
        ("- ¦a\n  - b", " x", "- &#32;x¦a\n  - b", item, " xa"),
        ("¦-foo", "\t", "&#9;¦-foo", "doc/paragraph", "\t-foo"),
        // In place of what was there before.
        ("-‹x›foo", " ", "-&#32;¦foo", "doc/paragraph", "- foo"),
        ("‹甲›-foo", "\t", "&#9;¦-foo", "doc/paragraph", "\t-foo"),
        // The first of several lines, and an empty line below a list.
        (
            "¦foo\n\n乙",
            "-\n x",
            "\\-\n\n x¦foo\n\n乙",
            "doc/paragraph",
            "xfoo",
        ),
        (
            "-¦foo\n\n乙",
            " x\ny",
            "-&#32;x\n\ny¦foo\n\n乙",
            "doc/paragraph",
            "yfoo",
        ),
        (
            "- a\n\n¦\n\n乙",
            "  x",
            "- a\n\n&#32; x¦\n\n乙",
            "doc/paragraph",
            "  x",
        ),
        // A rule is one with a blank in front of it, and text beside letters.
        ("-¦--", " x", "-&#32;x¦--", "doc/paragraph", "- x--"),
        ("甲\n=¦==", " ", "甲\n= ¦==", "doc/paragraph", "甲\n= =="),
        // Where a blank is nothing else it is written as it is.
        ("- ¦foo", " x", "-  x¦foo", item, "xfoo"),
        ("--¦foo", " x", "-- x¦foo", "doc/paragraph", "-- xfoo"),
    ] {
        let paste = json!({"plainPaste": text, "source": after, "ownUndo": true, "save": true});
        let leave = json!({"key": "escape", "source": after, "path": path, "textContent": shown});
        live(
            &format!("blank {before:?} {text:?}"),
            before,
            json!([paste, leave]),
        );
    }
    for (before, text, after) in [
        ("甲\n\n¦---\n\n乙", " ", "甲\n\n ¦---\n\n乙"),
        // All that is written shows in an unknown block, and in plain text.
        ("-¦<b>x</b> 乙", " x", "- x¦<b>x</b> 乙"),
        ("¦[a]: u\n\n乙", "x", "x¦[a]: u\n\n乙"),
    ] {
        let paste = json!({"plainPaste": text, "source": after, "ownUndo": true, "save": true});
        live(
            &format!("blank {before:?} {text:?}"),
            before,
            json!([paste]),
        );
    }
    // A line that has just been opened in an item is a part of its text.
    live(
        "blank line of an item",
        "- 甲¦\n- b",
        json!([
            {"key": "shift+enter", "source": "- 甲\n  ¦\n- b"},
            {"plainPaste": "|-|", "source": "- 甲\n  \\|\\-\\|¦\n- b", "ownUndo": true},
            {"key": "escape", "path": item, "textContent": "甲\n|-|"},
        ]),
    );
    // Code is neither of them.
    let html = "¦<div>\n甲\n</div>";
    let refused = json!({"plainPaste": "\t", "source": html, "unpublished": true, "statusContains": "原文未变"});
    live("blank in front of a block", html, json!([refused]));
}

/// C02. A cell that cannot hold what is pasted refuses it like a typed one, and
/// the other ways to paste do not get to see it.
#[test]
fn a_paste_that_would_move_a_cell_changes_nothing_and_offers_the_row() {
    for (before, paste) in [
        ("|a¦\\|b|C|", json!({"text": "\\"})),
        ("|a¦\\|b|C|", json!({"text": "C:\\"})),
        ("|a‹\\›|b|C|", json!({"text": "x"})),
        (
            "|a¦\\|b|C|",
            json!({"text": "C:\\", "html": "<span style='color:red'>C:\\</span>"}),
        ),
        // The text alone as well, over a backslash that the bar needs.
        ("|a‹\\›|b|C|", json!("x")),
        // Beside an object that has the cell for itself.
        ("|![i](u)¦\\|b|C|", json!({"text": "\\"})),
    ] {
        for head in [
            "|H|K|\n|---|---|\n",
            "<!-- texzi:table-no-header -->\n|a|b|\n|---|---|\n",
        ] {
            for tail in ["", "\n|c|d|\n\nEnd"] {
                let source = format!("{head}{before}{tail}");
                let way = match paste.is_string() {
                    true => "plainPaste",
                    false => "matrixPaste",
                };
                let refused = json!({way: paste, "source": source, "unpublished": true,
                    "statusContains": "单元格的边界", "offersRow": true});
                live("C02-paste", &source, json!([refused, refused]));
            }
        }
    }
    // Cells go into cells, and lines have no place in one.
    live(
        "C02-cells",
        "|H|K|\n|---|---|\n|a¦\\|b|C|",
        json!([{"matrixPaste": {"text": "1\t2"}, "source": "|H|K|\n|---|---|\n|‹1›|2|", "offersRow": false}]),
    );
}

/// C02. The comment in front of a table without a heading is no row of it.
#[test]
fn a_table_without_a_heading_is_read_from_its_first_row_on() {
    let head = "<!-- texzi:table-no-header -->\n|a|b|\n|---|---|\n";
    for (before, step, after) in [
        ("|c¦|d|", json!({"text": "|"}), "|c\\|¦|d|"),
        ("|![i](u)¦|d|", json!({"text": "x"}), "|![i](u)x¦|d|"),
        ("|$y$¦|d|", json!({"text": "x"}), "|$y$x¦|d|"),
        ("|c|d¦|", json!({"text": "\\"}), "|c|d\\¦ |"),
        (
            "|c¦|d|",
            json!({"matrixPaste": {"text": "1|2"}, "offersRow": true}),
            "|c1\\|2¦|d|",
        ),
    ] {
        for eol in ["", "\n\nEnd"] {
            let mut step = step.clone();
            step["source"] = json!(format!("{head}{after}{eol}"));
            live("no heading", &format!("{head}{before}{eol}"), json!([step]));
        }
    }
    live(
        "no heading, first row",
        "<!-- texzi:table-no-header -->\n|a¦|b|\n|---|---|",
        json!([
            {"text": "|", "source": "<!-- texzi:table-no-header -->\n|a\\|¦|b|\n|---|---|"},
            {"command": ROW, "textContent": "|a\\||b|\n|---|---|", "unpublished": true},
        ]),
    );
}

/// C08. `goto_line::tests::source_edits` has the same for the source view.
#[test]
fn undo_takes_back_word_by_word_what_was_typed_without_a_pause() {
    for (source, typed) in [
        ("|\n\nEnd", "ab cd ef"),
        ("甲|", "一二 三四 x"),
        ("- a|", "b c d"),
        ("甲¦\n乙", " a b"),
    ] {
        let (text, (at, _)) = marked(source);
        let types = |ch: char| json!({"text": ch.to_string()});
        let mut steps: Vec<Value> = typed.chars().map(types).collect();
        let blanks = typed.match_indices(' ').map(|(stop, _)| stop);
        let mut stops: Vec<usize> = [0].into_iter().chain(blanks).collect();
        stops.dedup();
        for stop in stops.into_iter().rev() {
            let raw = format!("{}{}{}", &text[..at], &typed[..stop], &text[at..]);
            steps.push(json!({"undo": true, "raw": raw}));
        }
        let case = json!({
            "id": "C08", "source": text, "caretByte": at, "live": true,
            "switchFromSource": true, "steps": steps, "final": text,
        });
        run_case(&case, "\n");
    }
}

/// C10. Browsers copy one line of text together with HTML that says the same.
/// Its bars are written as text like those of the plain text, with the offer.
#[test]
fn html_with_a_bar_pasted_into_a_cell_is_offered_as_row_source_as_well() {
    let table = "| a | b¦ |\n|---|---|\n| c | d |\n";
    for (html, written) in [
        ("", "b1\\|2"),
        (
            "<meta charset='utf-8'><span style=\"color: red\">1|2</span>",
            "b1\\|2",
        ),
        (
            "<html><body><!--StartFragment--><p>1|2</p><!--EndFragment--></body></html>",
            "b1\\|2",
        ),
        ("<b>1|2</b>", "b**1\\|2**"),
    ] {
        for live in [true, false] {
            let raw = table.replace('¦', "");
            let after = raw.replacen("b |", &format!("{written} |"), 1);
            let case = json!({
                "id": "C10", "source": raw, "caretByte": table.find('¦').unwrap(), "live": live,
                "switchFromSource": true,
                "steps": [{"matrixPaste": {"text": "1|2", "html": html}, "raw": after, "offersRow": true, "ownUndo": true},
                          {"text": "x", "offersRow": false}],
            });
            run_case(&case, "\n");
        }
    }
    // As many bars as there were before, and the paste of the text alone.
    let span = "<span>1|2</span>";
    for (cell, written) in [
        ("|‹a\\|b›|C|", "|1\\|2¦|C|"),
        ("|x‹\\|\\|›y|C|", "|x1\\|2¦y|C|"),
        ("|a\\|‹b›|C|", "|a\\|1\\|2¦|C|"),
        ("|a¦|C|", "|a1\\|2¦|C|"),
    ] {
        for paste in [
            json!({"matrixPaste": {"text": "1|2"}}),
            json!({"matrixPaste": {"text": "1|2", "html": span}}),
            json!({"plainPaste": "1|2"}),
        ] {
            let head = "|H|K|\n|---|---|\n";
            let mut paste = paste;
            paste["source"] = json!(format!("{head}{written}"));
            paste["offersRow"] = json!(true);
            paste["ownUndo"] = json!(true);
            let next = written.replace('¦', "x¦");
            let next = json!({"text": "x", "source": format!("{head}{next}"), "offersRow": false});
            live("C10-equal", &format!("{head}{cell}"), json!([paste, next]));
        }
    }
    // Some programs copy no text at all, or another one than the HTML. What is
    // written in the cell decides.
    for (text, html, written, offers) in [
        ("", "<b>1|2</b>", "a**1\\|2**", true),
        ("", "<b>1&#124;2</b>", "a**1\\|2**", true),
        ("12", "<b>1|2</b>", "a**1\\|2**", true),
        ("1\\|2", "<b>1|2</b>", "a**1\\|2**", true),
        ("1|2", "<b>12</b>", "a**12**", false),
        ("", "<b>12</b>", "a**12**", false),
    ] {
        for live in [true, false] {
            let raw = "|H|K|\n|---|---|\n|a|C|";
            let case = json!({
                "id": "C10-html", "source": raw, "caretByte": 18, "live": live,
                "switchFromSource": true,
                "steps": [{"matrixPaste": {"text": text, "html": html}, "raw": raw.replace("|a|", &format!("|{written}|")), "offersRow": offers, "ownUndo": true},
                          {"text": "x", "offersRow": false}],
            });
            run_case(&case, "\n");
        }
    }
    // In the source of the row a bar is what it is.
    live(
        "C10-row",
        "|H|K|\n|---|---|\n|a¦|C|",
        json!([
            {"command": ROW, "unpublished": true},
            {"matrixPaste": {"text": "1\\|2"}, "source": "|H|K|\n|---|---|\n|a1\\|2¦|C|", "offersRow": false},
        ]),
    );
    // Text that has its escapes already, or none, says nothing new.
    for (paste, written) in [
        (json!({"matrixPaste": {"text": "1\\|2"}}), "|1\\|2¦|C|"),
        (json!({"plainPaste": "12"}), "|12¦|C|"),
    ] {
        let mut paste = paste;
        paste["source"] = json!(format!("|H|K|\n|---|---|\n{written}"));
        paste["offersRow"] = json!(false);
        live("C10-plain", "|H|K|\n|---|---|\n|‹a\\|b›|C|", json!([paste]));
    }
    // Cells go into cells, and nothing is offered.
    let cells = "<table><tr><td>1|2</td><td>3</td></tr></table>";
    let case = json!({
        "id": "C10-cells", "source": table.replace("| b¦ |", "| b |").replacen("| c", "| ¦c", 1).replace('¦', ""),
        "caretByte": table.replace('¦', "").find("| c").unwrap() + 2, "live": true, "switchFromSource": true,
        "steps": [{"matrixPaste": {"text": "1|2\t3", "html": cells}, "offersRow": false}],
    });
    run_case(&case, "\n");
}

/// N06. Bars with their escape are text, whoever reads them, so there is nothing
/// to offer. Where no source shows, as beside an image that has the cell for
/// itself, a paste of the text takes another way, and it holds there as well.
#[test]
fn escaped_bars_that_are_pasted_as_text_are_not_offered_as_row_source() {
    let head = "|H|K|\n|---|---|\n";
    for (cell, shown) in [("![i](u)", ""), ("甲", "甲"), ("", "")] {
        for (text, written, offers) in [
            ("1\\|2", "1\\\\\\|2", false),
            ("1|2", "1\\|2", true),
            ("1\\|2|3", "1\\\\\\|2\\|3", true),
            ("12", "12", false),
        ] {
            for live in [true, false] {
                let raw = format!("{head}|{cell}|d|");
                let after = format!("{head}|{cell}{written}|d|");
                let read = format!("{shown}{text}");
                let case = json!({
                    "id": format!("N06 {cell:?} {text:?}"), "source": raw, "live": live,
                    "caretByte": head.len() + 1 + cell.len(), "switchFromSource": true,
                    "steps": [
                        {"plainPaste": text, "raw": after, "offersRow": offers, "ownUndo": true, "save": true},
                        {"key": "escape", "raw": after, "textContent": read},
                    ],
                });
                run_case(&case, "\n");
            }
        }
    }
}

/// #234. The new row takes the alignment of its columns, or the view would not
/// show what the source says.
#[test]
fn tab_adds_a_row_to_a_table_with_aligned_columns() {
    for heading in ["|:-:|-|", "| :- | -: |", "| - | :-: |", "| - | - |"] {
        for tail in ["", "\n", "\n\nEnd"] {
            let table = format!("| 甲 | b |\n{heading}\n| c | **d**");
            live(
                "234-aligned",
                &format!("{table}¦ |{tail}"),
                json!([
                    {"key":"tab","source":format!("{table} |\n| ¦ |  |{tail}"),"ownUndo":true,"save":true},
                    {"text":"新","source":format!("{table} |\n| 新¦ |  |{tail}")},
                    {"key":"tab","source":format!("{table} |\n| 新 | ¦ |{tail}"),"unpublished":true},
                    {"key":"tab","source":format!("{table} |\n| 新 |  |\n| ¦ |  |{tail}"),"ownUndo":true},
                ]),
            );
        }
    }
}

#[test]
fn enter_goes_down_the_column_and_tab_to_the_next_cell() {
    let table = "| a | *b* |\n|---|---|\n| c | `d` |\n\nEnd";
    let at = |text: &str| table.replacen(text, &format!("{text}¦"), 1);
    live(
        "330-cell-keys",
        &at("| a"),
        json!([
            {"key":"tab","source":at("*b*"),"textContent":"*b*","unpublished":true},
            {"key":"enter","source":table.replacen("`d`","¦`d`",1),"textContent":"`d`","unpublished":true},
            {"key":"shift+tab","source":at("| c"),"textContent":"c","unpublished":true},
            {"key":"enter","source":at("| c"),"statusContains":"表格已到最后一行","unpublished":true},
        ]),
    );
}

#[test]
fn a_whole_row_opens_as_source_with_its_bars() {
    let source = "| a | b¦ |\n|---|---|\n| c | d |\n";
    live(
        "330-row-head",
        source,
        json!([
            {"command":ROW,"source":source,"textContent":"| a | b |\n|---|---|","unpublished":true},
            {"key":"right","unpublished":true},
            {"key":"right","source":"| a | b |¦\n|---|---|\n| c | d |\n","unpublished":true},
            {"key":"right","source":"| a | b |\n¦|---|---|\n| c | d |\n","unpublished":true},
            {"key":"right","source":"| a | b |\n|¦---|---|\n| c | d |\n","unpublished":true},
            {"text":":","source":"| a | b |\n|:¦---|---|\n| c | d |\n","textContent":"| a | b |\n|:---|---|","ownUndo":true},
            {"key":"escape","source":"| a | b |\n|:¦---|---|\n| c | d |\n","unpublished":true},
        ]),
    );
    live(
        "330-row-body",
        "| a | b |\n|---|---|\n| c¦ | d |\n",
        json!([
            {"command":ROW,"textContent":"| c | d |","unpublished":true},
            {"key":"right","source":"| a | b |\n|---|---|\n| c ¦| d |\n","unpublished":true},
            {"text":"e","source":"| a | b |\n|---|---|\n| c e¦| d |\n","textContent":"| c e| d |"},
            {"key":"enter","source":"| a | b |\n|---|---|\n| c e¦| d |\n","textContent":"c e","unpublished":true},
        ]),
    );
}

#[test]
fn the_line_of_alignments_stays_a_line() {
    let source = "| a | b |\n¦|---|---|\n| c | d |\n";
    live(
        "330-row-break",
        "| a | b¦ |\n|---|---|\n| c | d |\n",
        json!([
            {"command":ROW,"unpublished":true},
            {"key":"right","unpublished":true},
            {"key":"right","unpublished":true},
            {"key":"right","source":source,"unpublished":true},
            {"key":"backspace","source":source,"statusContains":"各占一行","unpublished":true},
        ]),
    );
}

/// C01. The row was opened where the text above it was shorter by one Chinese
/// character. After undo the same byte is in the middle of that character.
#[test]
fn undo_above_a_row_that_is_open_as_source_only_closes_it() {
    let table = "|a|b|\n|-|-|\n|c|d|";
    live(
        "330-row-undo",
        &format!("甲乙¦\n\n{table}"),
        json!([
            {"key":"backspace","source":format!("甲¦\n\n{table}"),"ownUndo":true},
            {"key":"right","source":"甲\n\n|¦a|b|\n|-|-|\n|c|d|","unpublished":true},
            {"command":ROW,"textContent":"|a|b|\n|-|-|","unpublished":true},
            {"undo":true,"source":format!("甲乙¦\n\n{table}"),"textContent":"甲乙"},
            {"undo":false,"source":format!("甲¦\n\n{table}"),"textContent":"甲"},
            {"text":"丙","source":format!("甲丙¦\n\n{table}")},
        ]),
    );
}

#[test]
fn escape_shows_the_block_like_the_others_until_the_next_input() {
    live(
        "330-escape",
        "一 **二**¦ 三\n\nB",
        json!([
            {"key":"escape","textContent":"一 二 三","unpublished":true},
            {"text":"x","source":"一 **二**x¦ 三\n\nB","textContent":"一 **二**x 三","ownUndo":true},
            {"key":"right","source":"一 **二**x ¦三\n\nB","unpublished":true},
        ]),
    );
}

#[test]
fn a_formula_typed_at_the_start_of_a_paragraph_becomes_one() {
    let steps: Vec<_> = ["$", "$", "x", "$", "$"]
        .iter()
        .map(|text| json!({"text":text}))
        .collect();
    live("330-formula", "¦\n\nB", {
        let mut steps = steps;
        steps.push(json!({"text":" ok","source":"$$x$$ ok¦\n\nB","textContent":"$$x$$ ok"}));
        steps.into()
    });
}

/// The setting for spaces between Chinese and Latin, in the source display.
fn spaced(id: &str, before: &str, typed: &[&str], after: &str) {
    let (raw, (start, end)) = marked(before);
    let steps: Vec<_> = typed.iter().map(|text| json!({"text": text})).collect();
    let case = json!({
        "id": id, "source": raw, "caretByte": start, "endByte": end, "live": true,
        "switchFromSource": true, "autoCjkSpacing": true, "steps": steps, "final": after,
    });
    for eol in ["\n", "\r\n"] {
        run_case(&case, eol);
    }
}

#[test]
fn typed_text_gets_its_spaces_in_the_active_block() {
    spaced(
        "250-spaces",
        "用¦。\n\nEND",
        &["i", "Phone", "拍了3张", " ", "a"],
        "用 iPhone 拍了 3 张 a。\n\nEND",
    );
    for (id, before, typed, after) in [
        ("bold", "**A中**¦ x\n", "B", "**A中** B x\n"),
        ("in-bold", "**A中¦文**\n", "B", "**A中 B文**\n"),
        ("heading", "## 邻¦。\n", "2", "## 邻 2。\n"),
        ("item", "- 邻¦。\n", "2", "- 邻 2。\n"),
        ("quote", "> 邻¦。\n", "2", "> 邻 2。\n"),
        (
            "cell",
            "| H |\n| :----- |\n| 邻¦。 |\n",
            "2",
            "| H |\n| :----- |\n| 邻 2。 |\n",
        ),
        ("blank", "甲\n\n¦\n\n乙\n", "用B", "甲\n\n用 B\n\n乙\n"),
        ("replace", "中‹旧字›外\n", "A", "中 A外\n"),
        // Text that belongs together stays as it is typed.
        ("code", "`a¦z`\n", "中", "`a中z`\n"),
        ("link", "[a¦z](<x> 'T')\n", "中", "[a中z](<x> 'T')\n"),
        ("target", "[a](./中¦)\n", "b", "[a](./中b)\n"),
        ("wiki", "[[中¦]]\n", "b", "[[中b]]\n"),
        ("fence", "~~~rs\na¦\n~~~\n", "中", "~~~rs\na中\n~~~\n"),
    ] {
        spaced(&format!("250-spaces-{id}"), before, &[typed], after);
    }
}

#[test]
fn a_composition_gets_its_spaces_when_it_is_done() {
    let case = json!({
        "id": "250-spaces-ime", "source": "A|。\n\n[邻](u 'T')", "live": true,
        "autoCjkSpacing": true, "bom": true, "final": "A 中文 B 文。\n\n[邻](u 'T')",
        "steps": [
            {"composing":true,"value":"zhong","unpublished":true},
            {"sink":"中文B文","unpublished":true},
            {"composing":false,"value":"","ownUndo":true},
        ],
    });
    run_case(&case, "\r\n");
}

#[test]
fn a_full_width_sign_starts_a_block_like_the_plain_one() {
    for (id, before, after) in [
        ("heading", "＃＃¦标题\n", "## ¦标题\n"),
        ("bullet", "－¦项\n", "- ¦项\n"),
        ("dash", "——¦项\n", "- ¦项\n"),
        ("number", "3。¦项\n", "3. ¦项\n"),
        ("quote", "》¦引\n", "> ¦引\n"),
        ("task", "【】¦做\n", "- [ ] ¦做\n"),
        ("item-task", "- []¦做\n", "- [ ] ¦做\n"),
        ("in-quote", "> ＃¦标题\n", "> # ¦标题\n"),
        // Not at the start of the paragraph, or no leader at all.
        ("inside", "甲 ＃¦乙\n", "甲 ＃ ¦乙\n"),
        ("seven", "＃＃＃＃＃＃＃¦乙\n", "＃＃＃＃＃＃＃ ¦乙\n"),
        ("second-line", "甲\n＃¦乙\n", "甲\n＃ ¦乙\n"),
    ] {
        live(
            &format!("250-leader-{id}"),
            before,
            json!([{"text":" ","source":after,"ownUndo":true}]),
        );
    }
}

/// A search counts in the rendered text. The place at the caret shows its
/// source, and nothing that a panel remembers may depend on that.
#[test]
fn a_search_finds_the_rendered_text_wherever_the_caret_is() {
    use crate::{app_shell::find_panel::fixtures::find_rich, editor_owner::NativeView};
    use nsh_base::editor::ExternalDocument;
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let raw = "前 **苹果** [x](苹果.md) 苹\n\n# **苹**果\n\n- *苹果*\n  - ~~苹果~~ 末";
    let source = NativeView::fixture(raw);
    let gate = crate::rich_owner::ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.set_live_source(true);
    gate.to_rich();
    let rendered = gate.plain_model();
    let shown = || gate.session().state().doc().text_content();
    let revision = source.snapshot().unwrap().revision;
    let starts: Vec<_> = raw.match_indices("苹").map(|(at, _)| at).collect();
    let matches = [starts[0], starts[3], starts[4], starts[5]];
    for (i, start) in matches.into_iter().enumerate() {
        // An input to the editor shows the source at the caret again.
        gate.command(|| Ok(())).unwrap();
        assert_ne!(shown(), rendered.text_content(), "match {i}");
        assert_eq!(gate.find_rich_root().unwrap().0, rendered);
        assert_eq!(gate.visible_text_root(revision).unwrap(), rendered);
        assert_eq!(
            find_rich(&gate, &source, "苹果").unwrap(),
            (i as u64 + 1, 4)
        );
        assert_eq!(shown(), rendered.text_content(), "the text does not move");
        let ranges = gate.selection_view().snapshot().unwrap().selections.ranges;
        let end = start + raw[start..].find('果').unwrap() + '果'.len_utf8();
        assert_eq!(ranges, [(start, end)], "match {i}");

        // What the panel remembers is marked at the same text on screen.
        let plain = gate.find_rich_root().unwrap().1;
        gate.command(|| Ok(())).unwrap();
        let on_screen = gate.shown_ranges(&[plain.clone()]).unwrap()[0]
            .clone()
            .unwrap();
        let state = gate.session().state();
        let text = state
            .doc()
            .text_between(on_screen.start, on_screen.end, None, None);
        assert_eq!(text, raw[start..end], "match {i}");
        assert_eq!(gate.plain_range(on_screen), Some(plain));
    }
    // The search goes on at the top.
    assert_eq!(find_rich(&gate, &source, "苹果").unwrap(), (1, 4));
    assert_eq!(source.snapshot().unwrap().rope.to_string(), raw);
    assert_eq!(source.snapshot().unwrap().revision, revision);

    let blocks: Vec<u32> = (0..rendered.child_count())
        .scan(0, |at, i| {
            let start = *at;
            *at += rendered.child(i).node_size() as u32;
            Some(start)
        })
        .collect();
    gate.command(|| Ok(())).unwrap();
    let on_screen = gate.shown_blocks(&blocks);
    assert_ne!(on_screen, blocks);
    assert_eq!(gate.plain_blocks(&on_screen), blocks);
}

/// The same with one node of this kind selected, as a press on it does.
fn live_on(id: &str, raw: &str, kind: &str, steps: Value) {
    let last = steps.as_array().unwrap().iter().rev();
    let last = last
        .filter_map(|step| step["source"].as_str())
        .next()
        .map_or_else(|| raw.to_owned(), |after| marked(after).0);
    let text = raw.find(char::is_alphabetic);
    let case = json!({
        "id": id, "source": raw, "caretByte": text, "copyNode": [kind, 0], "live": true,
        "steps": steps, "final": last,
    });
    for eol in ["\n", "\r\n"] {
        run_case(&case, eol);
    }
}

#[test]
fn enter_opens_the_source_of_a_selected_image() {
    // Alone in its paragraph, in a list item, and between words.
    for (id, opened, spelled) in [
        ("alone", "Above\n\n![pic](a.png)¦\n\nBelow", "![pic](a.png)"),
        ("item", "- one\n- ![pic](a.png)¦\n- two", "![pic](a.png)"),
        ("words", "An ![pic](a.png)¦ here", "An ![pic](a.png) here"),
    ] {
        live_on(
            &format!("330-image-{id}"),
            &opened.replace('¦', ""),
            "image",
            json!([
                {"key":"enter","source":opened,"textContent":spelled,"unpublished":true},
                {"key":"backspace","source":opened.replace(")¦", "¦"),"textContent":spelled.replacen(')', "", 1)},
                {"text":")","source":opened,"textContent":spelled},
            ]),
        );
    }
}

#[test]
fn an_opened_image_stays_open_until_the_caret_leaves_it() {
    let opened = "Above\n\n![pic](a.png)¦\n\nBelow";
    live_on(
        "330-image-open",
        &opened.replace('¦', ""),
        "image",
        json!([
            {"key":"enter","source":opened,"textContent":"![pic](a.png)","unpublished":true},
            {"text":"x","source":opened.replace('¦', "x¦"),"textContent":"![pic](a.png)x"},
            {"key":"backspace","source":opened,"textContent":"![pic](a.png)"},
            {"key":"escape","unpublished":true,"textContent":""},
        ]),
    );
}

#[test]
fn enter_on_a_selected_object_never_removes_it() {
    let below = "Above\n\n---\n\n¦\n\nBelow";
    let rule = below.replace("\n\n¦", "");
    live_on(
        "330-object-rule",
        &rule,
        "horizontalRule",
        json!([{"key":"enter","source":below}]),
    );
    // A formula has an editor of its own, which opens.
    for (id, raw) in [
        ("formula", "Above\n\n$$\nx\n$$\n\nBelow"),
        ("inline", "An $x$ here"),
    ] {
        live_on(
            &format!("330-object-{id}"),
            raw,
            "quietEquation",
            json!([{"key":"enter","unpublished":true}]),
        );
    }
}

/// A rule has no text of its own in the ordinary display. Keys and commands
/// that would work there must not reach the paragraph beside it.
/// C06. The arrow keys come to a diagram as to an image: first the object, then
/// what is behind it. Its source opens on demand.
#[test]
fn a_key_that_comes_to_a_diagram_selects_it_first() {
    let fence = "~~~mermaid\npie\n \"A\" : 1\n~~~";
    let body = "pie\n \"A\" : 1";
    let at = |place: &str| match place {
        "above" => format!("P¦\n\n{fence}\n\nQ"),
        "below" => format!("P\n\n{fence}\n\n¦Q"),
        "object" => format!("P\n\n‹{fence}›\n\nQ"),
        _ => format!("P\n\n{}\n\nQ", fence.replacen("pie", "¦pie", 1)),
    };
    let run = |id: &str, before: &str, steps: Value| {
        let (raw, (start, end)) = marked(before);
        let case = json!({
            "id": id, "source": raw, "caretByte": start, "endByte": end, "live": true,
            "diagrams": true, "switchFromSource": true, "steps": steps,
        });
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    };
    run(
        "C06-keys",
        &at("above"),
        json!([
            {"key":"right","source":at("object"),"unpublished":true},
            {"key":"right","source":at("below"),"unpublished":true},
            {"key":"left","source":at("object"),"unpublished":true},
            {"key":"left","source":at("above"),"unpublished":true},
            {"key":"right","source":at("object"),"unpublished":true},
            {"text":"x","source":at("object"),"unpublished":true,"statusContains":"已选中整个图表"},
            {"key":"enter","source":at("inside"),"textContent":fence,"unpublished":true},
            {"key":"escape","source":at("inside"),"textContent":body,"unpublished":true},
            {"key":"right","textContent":fence,"unpublished":true},
            {"key":"left","source":at("inside"),"unpublished":true},
            {"text":"x","source":at("inside").replace("¦pie","x¦pie"),"ownUndo":true},
        ]),
    );
    // As one object it can also go in one step.
    for key in ["backspace", "delete"] {
        run(
            "C06-delete",
            &at("above"),
            json!([
                {"key":"right","source":at("object"),"unpublished":true},
                {"key":key,"raw":"P\n\nQ","undos":1},
            ]),
        );
    }
    // Where no picture is drawn the fence is code like any other.
    live(
        "C06-code",
        &at("above"),
        json!([{"key":"right","source":at("inside"),"textContent":fence,"unpublished":true}]),
    );
}

#[test]
fn a_key_beside_a_rule_never_changes_the_paragraph_next_to_it() {
    for (before, key) in [
        ("Above\n\n¦---\n\nBelow", "backspace"),
        ("Above\n\n---¦\n\nBelow", "delete"),
        ("Above\n¦* * *\n\nBelow", "backspace"),
        ("Above\n\n* * *¦\n\nBelow", "ctrl+delete"),
        ("- Above\n- item\n\n¦***\n\nBelow", "tab"),
    ] {
        live(
            &format!("330-rule-{key}"),
            before,
            json!([{"key":key,"source":before,"statusContains":"原文未变","unpublished":true}]),
        );
    }
    let before = "Above\n\n¦---\n\nBelow";
    for command in ["texzi.markdown.bold", "texzi.markdown.moveBlockDown"] {
        live(
            "330-rule-command",
            before,
            json!([{"command":command,"source":before,"statusContains":"原文未变","unpublished":true}]),
        );
    }
    // Its own source can still be edited, and Enter makes room beside it.
    live(
        "330-rule-source",
        "Above\n\n---¦\n\nBelow",
        json!([{"key":"backspace","source":"Above\n\n--¦\n\nBelow"}]),
    );
    for (before, after) in [
        ("Above\n\n¦---\n\nBelow", "Above\n\n\n\n¦---\n\nBelow"),
        ("Above\n\n---¦\n\nBelow", "Above\n\n---\n\n¦\n\nBelow"),
    ] {
        live(
            "330-rule-enter",
            before,
            json!([{"key":"enter","source":after,"ownUndo":true,"save":true}]),
        );
    }
    live(
        "330-rule-break",
        "Above\n\n* * *¦\n\nBelow",
        json!([{"key":"shift+enter","source":"Above\n\n* * *\n¦\n\nBelow","ownUndo":true}]),
    );
}

#[test]
fn at_an_edge_a_word_key_follows_the_rules_of_the_plain_key() {
    for (before, key, after) in [
        // #318, #312, #324
        ("1. A\n2. ¦B\n3. C", "ctrl+backspace", "1. A\n\n¦B\n\n3. C"),
        ("1. A\n2. ¦\n3. C", "ctrl+backspace", "1. A\n¦\n3. C"),
        ("- A\n  - ¦B\n  - C", "ctrl+backspace", "- A\n- ¦B\n  - C"),
        // #320, #321, #318
        ("P¦\n> A", "ctrl+delete", "P¦\n\nA"),
        (
            "P¦\n\n> - A\n> - B\n\nQ",
            "ctrl+delete",
            "P¦\n\n> A\n> - B\n\nQ",
        ),
        ("P¦\n1. A\n2. B\n\nQ", "ctrl+delete", "P¦\n\nA\n\n2. B\n\nQ"),
        // #256
        ("A\n\n\n¦\n\nB", "ctrl+backspace", "A\n\n¦\n\nB"),
        ("A\n\n¦\n\nB", "shift+enter", "A\n\n\n¦\n\nB"),
        // Beside a word it takes the word.
        (
            "1. A\n2. one two¦\n3. C",
            "ctrl+backspace",
            "1. A\n2. one ¦\n3. C",
        ),
    ] {
        live(
            &format!("330-word-{key}"),
            before,
            json!([{"key":key,"source":after,"ownUndo":true}]),
        );
    }
}

/// Enter where nothing follows in a quote leaves one level of it, and what is
/// typed then stands where the caret is.
#[test]
fn enter_on_the_empty_last_line_leaves_the_quote_and_typing_goes_on_there() {
    for (before, first, left, more) in [
        (
            "Top\n\n> A¦\n\nEnd",
            "Top\n\n> A\n>\n> ¦\n\nEnd",
            "Top\n\n> A\n\n¦\n\nEnd",
            "Top\n\n> A\n\nx¦\n\nEnd",
        ),
        ("> A¦\n", "> A\n>\n> ¦\n", "> A\n\n¦\n", "> A\n\nx¦\n"),
        (
            "> > A¦\n\nEnd",
            "> > A\n> >\n> > ¦\n\nEnd",
            "> > A\n>\n> ¦\n\nEnd",
            "> > A\n>\n> x¦\n\nEnd",
        ),
        (
            "- One\n\n  > A¦\n- Two",
            "- One\n\n  > A\n  >\n  > ¦\n- Two",
            "- One\n\n  > A\n\n  ¦\n- Two",
            "- One\n\n  > A\n\n  x¦\n\n- Two",
        ),
        (
            "> - A¦\n\nEnd",
            "> - A\n> - ¦\n\nEnd",
            "> - A\n> ¦\n\nEnd",
            "> - A\n>\n> x¦\n\nEnd",
        ),
    ] {
        live(
            "330-quote-end",
            before,
            json!([
                {"key":"enter","source":first,"ownUndo":true},
                {"key":"enter","source":left,"ownUndo":true},
                {"text":"x","source":more,"save":true},
            ]),
        );
        // Each Backspace takes one Enter back.
        if !before.contains("- A") {
            live(
                "330-quote-end-back",
                before,
                json!([
                    {"key":"enter","source":first},
                    {"key":"backspace","source":before,"ownUndo":true},
                ]),
            );
        }
    }
    // Between two texts of a quote there is one more line instead.
    live(
        "330-quote-middle",
        "> A¦\n>\n> B",
        json!([
            {"key":"enter","source":"> A\n>\n> ¦\n>\n> B"},
            {"key":"enter","source":"> A\n>\n> \n> ¦\n>\n> B"},
            {"text":"x","source":"> A\n>\n> \n> x¦\n>\n> B"},
        ]),
    );
    live(
        "330-quote-shift",
        "> ¦\n",
        json!([
            {"key":"shift+enter","source":"> \n> ¦\n"},
            {"text":"x","source":"> \n> x¦\n"},
        ]),
    );
}

/// The caret keeps its place while a marker is typed, character by character,
/// in every kind of empty line.
#[test]
fn markdown_typed_on_an_empty_line_stays_there() {
    let typed = |id: &str, before: &str, text: &str, after: &str| {
        let mut steps: Vec<_> = text.chars().map(|ch| json!({"text": ch})).collect();
        steps.last_mut().unwrap()["source"] = after.into();
        live(id, before, steps.into());
    };
    let texts = ["> x", "- x", "**x", "---", "# x", "1. x", "> - x"];
    for (i, place) in [
        "Top\n\n§\n\nEnd",
        "> §",
        "> A\n>\n> §\n\nEnd",
        "> A\n>\n> §\n>\n> B",
        "> > A\n> >\n> > §",
        "> A\n>\n> > §",
        "- A\n\n  §\n\n- B",
        "- A\n\n  > §\n- B",
        "> - §",
    ]
    .into_iter()
    .enumerate()
    {
        for text in texts {
            let after = place.replace('§', &format!("{text}¦"));
            typed(
                &format!("330-typed-{i}-{text}"),
                &place.replace('§', "¦"),
                text,
                &after,
            );
        }
    }
    // Below a list its marker can still become a divider, a mark or a number.
    for (list, text) in [
        ("- A", "---"),
        ("- A", "-x"),
        ("* A", "**x**"),
        ("* A", "***"),
        ("1. A", "2.5 x"),
        ("> * A\n>\n> ", "*x*"),
    ] {
        let place = match list.strip_prefix('>') {
            Some(_) => list.to_owned(),
            None => format!("{list}\n\n"),
        };
        typed(
            "330-typed-list",
            &format!("{place}¦"),
            text,
            &format!("{place}{text}¦"),
        );
    }
    typed("330-typed-item", "- A\n\n¦", "- x", "- A\n\n- x¦");
    // A marker that was there before is an item, and takes text.
    typed("330-typed-authored", "- A\n-¦\n- B", "x", "- A\n- x¦\n- B");
}

/// A definition or HTML between the ends is no text that the user reads there,
/// and other places can depend on it.
/// Backspace at the start of a text and Delete at its end, where the rendered
/// text has no way to join it with the one beside it.
#[test]
fn texts_beside_each_other_become_one_in_quotes_and_items_as_well() {
    for (upper, lower, one) in [
        ("> A¦\n>\n> B\n\nEnd", "> A\n>\n> ¦B\n\nEnd", "> A¦B\n\nEnd"),
        ("> A¦\n>\n> B\n> C\n", "> A\n>\n> ¦B\n> C\n", "> A¦B\n> C\n"),
        ("- A¦\n\n  B\n- C", "- A\n\n  ¦B\n- C", "- A¦B\n- C"),
        (
            "- x\n\n  > A¦\n  >\n  > B\n",
            "- x\n\n  > A\n  >\n  > ¦B\n",
            "- x\n\n  > A¦B\n",
        ),
        ("A\n\nB¦\n\nC", "A\n\nB\n\n¦C", "A\n\nB¦C"),
        ("A\n**B**¦\n\nC", "A\n**B**\n\n¦C", "A\n**B**¦C"),
        ("> A `B`¦\n>\n> C", "> A `B`\n>\n> ¦C", "> A `B`¦C"),
        ("> [B](#)¦\n>\n> C", "> [B](#)\n>\n> ¦C", "> [B](#)¦C"),
    ] {
        for (before, key) in [(upper, "delete"), (lower, "backspace")] {
            live(
                "330-join",
                before,
                json!([
                    {"key":key,"source":one,"ownUndo":true,"save":true},
                    {"text":"x","source":one.replace('¦', "x¦")},
                ]),
            );
        }
    }
    // An item loses its marker first when the key goes backwards.
    for (before, one) in [
        ("1. A\n   B¦\n2. C", "1. A\n   B¦C"),
        ("- A¦\n  - B\n- C", "- A¦B\n- C"),
        ("- A¦\n\nEnd", "- A¦End"),
    ] {
        live(
            "330-join-item",
            before,
            json!([{"key":"delete","source":one,"ownUndo":true,"save":true}]),
        );
    }
    // Code is no text to go on in.
    live(
        "330-join-code",
        "A¦\n\n```\nB\n```",
        json!([{"key":"delete","source":"A¦\n\n```\nB\n```","unpublished":true,
            "statusContains":"原文未变"}]),
    );
}

/// The source at the caret shows the blanks at the end of a line. They are in
/// front of the caret, so Delete leaves them alone.
#[test]
fn delete_behind_a_blank_keeps_it_when_the_next_text_comes_up() {
    for (before, after) in [
        ("A ¦\n\nB", "A ¦B"),
        ("A  ¦\n\nB\n\nEnd", "A  ¦B\n\nEnd"),
        ("## A ¦\n\nB", "## A ¦B"),
        ("- A ¦\n- B\n- C", "- A ¦B\n- C"),
        ("- [x] A ¦\n- [ ] B", "- [x] A ¦B"),
        ("- A ¦\n  - B", "- A ¦B"),
        ("> A ¦\n>\n> B", "> A ¦B"),
        // Backwards they stay as well.
        ("A \n\n¦B", "A ¦B"),
    ] {
        let key = if before.contains("¦B") {
            "backspace"
        } else {
            "delete"
        };
        live(
            "330-blank",
            before,
            json!([{"key":key,"source":after,"ownUndo":true,"save":true}]),
        );
    }
    live(
        "330-blank-typed",
        "- A¦\n- B",
        json!([
            {"text":" ","source":"- A ¦\n- B"},
            {"key":"delete","source":"- A ¦B","ownUndo":true},
        ]),
    );
}

#[test]
fn a_quote_marker_typed_by_mistake_goes_again() {
    for (before, typed) in [
        ("> A\n>\n> ¦\n", "> A\n>\n> >¦\n"),
        ("> ¦\n", "> >¦\n"),
        ("¦\n\nEnd", ">¦\n\nEnd"),
        ("- A\n\n  > ¦\n", "- A\n\n  > >¦\n"),
    ] {
        live(
            "330-quote-marker",
            before,
            json!([
                {"text":">","source":typed},
                {"key":"backspace","source":before},
                {"text":"x","source":before.replace('¦', "x¦")},
            ]),
        );
    }
    // The first line of a quote loses the marker, not the quote below it.
    live(
        "330-quote-first",
        "A\n\n> ¦\n> B",
        json!([{"key":"backspace","source":"A\n\n¦\n> B","ownUndo":true}]),
    );
}

#[test]
fn a_selection_never_takes_a_raw_block_along() {
    for before in [
        "Al‹pha [a][k]\n\n[k]: ./b.md\n\n- ga›mma\n",
        "- al‹pha\n\n<div>raw</div>\n\nga›mma\n",
        "> al‹pha\n\n[k]: ./b.md\n\n- one\n\n›\n\nEnd\n",
    ] {
        for step in [
            json!({"key":"delete"}),
            json!({"text":"x"}),
            json!({"key":"enter"}),
        ] {
            let mut step = step;
            step["statusContains"] = "原文未变".into();
            step["unpublished"] = true.into();
            live("330-across-raw", before, json!([step]));
        }
    }
}

/// #330: a selection across blocks is only refused with an end in a table,
/// code, a diagram or a raw block.
#[test]
fn text_from_one_container_into_another_goes_in_one_step() {
    for (before, after) in [
        ("Al‹pha\n\n- ga›mma\n- delta", "Al¦mma\n- delta"),
        ("- al‹pha\n- omega\n\nga›mma\ndelta", "- al¦mma\n  delta"),
        ("> al‹pha\n>\n> omega\n\n- ga›mma", "> al¦mma"),
        ("Al‹pha\n\n> ga›mma\n>\n> delta", "Al¦mma\n\n> delta"),
        ("1. al‹pha\n\n## ga›mma\n\nEnd", "1. al¦mma\n\nEnd"),
        ("**al‹pha**\n\n- [ ] **ga›mma**", "**al¦mma**"),
        ("- ‹alpha\n\ngamma›\n\nEnd", "- ¦\n\nEnd"),
        // From and to a line or an item without text.
        ("- al‹pha\n- omega\n\n›\n\nEnd", "- al¦\n\nEnd"),
        ("Top\n\n‹\n\n- al›pha\n- omega", "Top\n\n¦pha\n- omega"),
        ("- ‹\n- al›pha\n- omega", "- ¦pha\n- omega"),
        // Items of one list, which the rendered text could only replace.
        ("- ‹alpha\n- omega›\n", "- ¦\n"),
    ] {
        for step in [
            json!({"key":"delete","source":after,"ownUndo":true,"save":true}),
            json!({"key":"ctrl+x","source":after,"ownUndo":true}),
            json!({"text":"x","source":after.replace('¦', "x¦"),"ownUndo":true}),
        ] {
            let (raw, (start, end)) = marked(before);
            for (reverse, eol) in [(false, "\n"), (true, "\r\n")] {
                let step = step.clone();
                let last = marked(step["source"].as_str().unwrap()).0;
                let case = json!({
                    "id": "330-across", "source": raw, "caretByte": start, "endByte": end,
                    "live": true, "reverseSelection": reverse, "requiresEdit": true,
                    "steps": [step], "final": last,
                });
                run_case(&case, eol);
            }
        }
    }
    for (before, after) in [
        ("Al‹pha\n\n- ga›mma\n- delta", "Al\n\n¦mma\n- delta"),
        ("- al‹pha\n\nga›mma", "- al\n- ¦mma"),
        ("## al‹pha\n\n- ga›mma", "## al\n\n## ¦mma"),
        ("al‹pha\n\nga›mma", "al\n\n¦mma"),
        ("- al‹pha\n- omega\n\n›\n\nEnd", "- al\n- ¦\n\nEnd"),
    ] {
        live(
            "330-across-enter",
            before,
            json!([{"key":"enter","source":after,"ownUndo":true}]),
        );
    }
    live(
        "330-across-break",
        "- al‹pha\n\ngamma›\n\nEnd",
        json!([
            {"key":"shift+enter","source":"- al\n  ¦\n\nEnd","ownUndo":true},
            {"text":"x","source":"- al\n  x¦\n\nEnd"},
        ]),
    );
    // Only this display has the row that Enter wrote. It stays in view while
    // the selection ends there, and nothing beside the selection goes.
    live(
        "330-across-row",
        "- one\n\n  > A¦\n",
        json!([
            {"key":"enter","source":"- one\n\n  > A\n  >\n  > ¦\n"},
            {"key":"shift+left","source":"- one\n\n  > A‹\n  >\n  > ›\n","unpublished":true},
            {"key":"backspace","source":"- one\n\n  > A¦\n"},
        ]),
    );
    for before in [
        "Al‹pha\n\n| ga›mma | b |\n|---|---|\n| c | d |",
        "```\nal‹pha\n```\n\nga›mma",
        "- al‹pha\n\n```\nga›mma\n```",
    ] {
        for step in [
            json!({"key":"delete"}),
            json!({"text":"x"}),
            json!({"key":"enter"}),
            json!({"key":"tab"}),
        ] {
            let mut step = step;
            let reason = match step["key"].as_str() {
                Some("tab") => "选区",
                _ => "选区有一端在表格、代码、图表或原样块里",
            };
            step["statusContains"] = reason.into();
            step["unpublished"] = true.into();
            live("330-across-object", before, json!([step]));
        }
    }
}

/// The locked rule of #340: Shift+Enter writes one line break. Behind a text
/// the new line goes on with it, and Backspace takes the break back.
#[test]
fn shift_enter_is_one_line_break_and_the_text_goes_on_in_the_new_line() {
    for (before, broken) in [
        ("A¦B\n\nEnd", "A\n¦B\n\nEnd"),
        ("A¦\n\nEnd", "A\n¦\n\nEnd"),
        ("Top\n\nA¦\n", "Top\n\nA\n¦\n"),
        ("A¦\nB", "A\n¦\nB"),
        ("- A¦\n- B", "- A\n  ¦\n- B"),
        ("1. A¦\n   - B", "1. A\n   ¦\n   - B"),
        ("- [ ] A¦\n", "- [ ] A\n  ¦\n"),
        ("> A¦\n\nEnd", "> A\n> ¦\n\nEnd"),
        ("- A\n\n  > B¦\n", "- A\n\n  > B\n  > ¦\n"),
        ("## A¦\n\nEnd", "## A\n¦\n\nEnd"),
        ("**A**¦\n\nEnd", "**A**\n¦\n\nEnd"),
    ] {
        let typed = |text: &str| broken.replace('¦', &format!("{text}¦"));
        live(
            "340-soft",
            before,
            json!([
                {"key":"shift+enter","source":broken,"ownUndo":true},
                {"text":"x","source":typed("x"),"save":true},
                {"key":"backspace","source":broken},
                {"text":"y","source":typed("y")},
            ]),
        );
        live(
            "340-soft-back",
            before,
            json!([
                {"key":"shift+enter","source":broken},
                {"key":"backspace","source":before,"ownUndo":true},
            ]),
        );
        live(
            "340-soft-ime",
            before,
            json!([
                {"key":"shift+enter","source":broken},
                {"composing":true,"value":"zi"},
                {"sink":"字"},
                {"composing":false,"value":"","source":typed("字")},
            ]),
        );
    }
    // Enter there is Enter behind the text.
    for (before, broken, after) in [
        ("A¦\n\nEnd", "A\n¦\n\nEnd", "A\n\n¦\n\nEnd"),
        ("- A¦\n- B", "- A\n  ¦\n- B", "- A\n- ¦\n- B"),
        ("> A¦\n", "> A\n> ¦\n", "> A\n>\n> ¦\n"),
    ] {
        live(
            "340-soft-enter",
            before,
            json!([
                {"key":"shift+enter","source":broken},
                {"key":"enter","source":after},
            ]),
        );
    }
    // Dashes below a text underline it until more follows. The caret stays.
    live(
        "340-soft-list",
        "A¦\n\nEnd",
        json!([
            {"key":"shift+enter"},
            {"text":"-","source":"A\n-¦\n\nEnd","textContent":"A\n-"},
            {"text":" ","source":"A\n- ¦\n\nEnd"},
            {"text":"x","source":"A\n- x¦\n\nEnd"},
        ]),
    );
}

/// Whole documents, key by key, as someone writes them. `⏎` is Enter, `⇧` with
/// Shift, `⇥` and `⇤` are Tab, `⌫` is Backspace.
#[test]
fn documents_typed_key_by_key_read_as_they_were_meant() {
    for (id, keys, after) in [
        (
            "text",
            "# 标题⏎**粗** _it_ `c` ~~x~~ [a](b.md)⏎*it* first⏎One⇧two⏎---⏎#tag 2.5⏎## End⏎Text",
            "# 标题\n\n**粗** _it_ `c` ~~x~~ [a](b.md)\n\n*it* first\n\nOne\ntwo\n\n---\n\n\
             #tag 2.5\n\n## End\n\nText\n",
        ),
        (
            "lists",
            "- one⏎⇥child⏎child two⏎⏎two⇧more⏎⇥sub⏎⇤three⏎⏎---⏎1. a⏎b⏎⏎2.5 kg⏎- [ ] t⏎u⏎⏎* s⏎⏎**B** x",
            "- one\n  - child\n  - child two\n- two\n  more\n  - sub\n- three\n\n---\n\n1. a\n2. b\n\n\
             2.5 kg\n\n- [ ] t\n- [ ] u\n\n* s\n\n**B** x\n",
        ),
        (
            "quotes",
            "> **a**⏎b⇧c⏎⏎P⏎> > n⏎⏎m⏎⏎Q⏎> - i⏎j⏎⏎k⏎⏎R⏎> # H⏎t⏎⏎S",
            "> **a**\n>\n> b\n> c\n\nP\n\n> > n\n>\n> m\n\nQ\n\n> - i\n> - j\n>\n> k\n\nR\n\n\
             > # H\n>\n> t\n\nS\n",
        ),
        (
            "mistakes",
            "Helo⌫⌫llo⏎⌫!⏎- a⏎⌫b⏎- - c⏎d⏎⏎e⏎⏎> x⏎⏎⌫y",
            "Hello!\n\n- a\n\nb\n\n- - c\n  - d\n- e\n\n> xy\n",
        ),
    ] {
        let mut steps: Vec<_> = keys
            .chars()
            .map(|ch| match ch {
                '⏎' => json!({"key": "enter"}),
                '⇧' => json!({"key": "shift+enter"}),
                '⇥' => json!({"key": "tab"}),
                '⇤' => json!({"key": "shift+tab"}),
                '⌫' => json!({"key": "backspace"}),
                ch => json!({"text": ch}),
            })
            .collect();
        let text = after.strip_suffix('\n').unwrap();
        steps.last_mut().unwrap()["source"] = format!("{text}¦\n").into();
        live(&format!("330-written-{id}"), "¦\n", steps.into());
    }
}
