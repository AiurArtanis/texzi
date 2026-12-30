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
