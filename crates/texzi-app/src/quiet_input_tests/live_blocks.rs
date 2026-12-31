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
#[test]
fn a_key_beside_a_rule_never_changes_the_paragraph_next_to_it() {
    for (before, key) in [
        ("Above\n\n¦---\n\nBelow", "backspace"),
        ("Above\n\n---¦\n\nBelow", "delete"),
        ("Above\n¦* * *\n\nBelow", "backspace"),
        ("Above\n\n¦* * *\n\nBelow", "shift+enter"),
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
