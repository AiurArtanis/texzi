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
