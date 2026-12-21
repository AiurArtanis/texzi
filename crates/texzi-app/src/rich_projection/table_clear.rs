//! GFM cell clearing removes content while keeping the authored table grammar.
use super::{Projection, table_alignment};
use nsh_base::rich_editor::{
    model::Node,
    state::{EditorState, Transaction, TransactionOrigin},
    tables::CellSelection,
};
use std::ops::Range;

const META: &str = "texzi.markdown.clearCells";

pub(crate) fn handles(state: &EditorState, event: &nsh_base::rich_editor::state::KeyEvent) -> bool {
    !(event.shift || event.alt || event.ctrl || event.mod_key || event.meta)
        && matches!(event.key.as_str(), "Backspace" | "Delete")
        && state.selection().as_custom::<CellSelection>().is_some()
}

pub(crate) fn transaction(state: &EditorState) -> Result<Transaction, String> {
    let cells = state
        .selection()
        .as_custom::<CellSelection>()
        .ok_or("没有表格矩形选区")?;
    table_alignment::columns(state).ok_or("当前选区不能映射到普通表格")?;
    let mut contents = Vec::new();
    let mut valid = true;
    cells.for_each_cell(|cell, pos| {
        if cell.child_count() != 1 || cell.child(0).ty().name() != "paragraph" {
            valid = false;
            return;
        }
        let len = cell.child(0).content().size();
        if len != 0 {
            contents.push(pos + 2..pos + 2 + len);
        }
    });
    if !valid {
        return Err("该表格包含复杂单元格，请编辑源码".into());
    }
    let mut tr = state.tr();
    contents.sort_by_key(|r| r.start);
    for r in contents.into_iter().rev() {
        tr.delete(r.start, r.end).map_err(|e| e.to_string())?;
    }
    if tr.doc_changed() {
        let rect = table_alignment::same_rectangle(tr.doc(), cells).ok_or("无法恢复原表格选区")?;
        tr.set_selection(rect);
        tr.set_meta(
            META,
            serde_json::json!([cells.anchor_cell().pos, cells.head_cell().pos]),
        );
        tr.set_origin(TransactionOrigin::User);
    }
    Ok(tr)
}

type Edit = (Range<usize>, String);

/// An unframed edge cell loses its delimiter to the row frame when emptied.
/// Supply the missing outer pipe; never take a pipe from the next cell.
pub(super) fn clear_edge(
    p: &Projection,
    next: &Node,
    step: &nsh_base::rich_editor::transform::ReplaceStep,
) -> Option<(Edit, Projection)> {
    if step.from >= step.to || step.structure || step.slice.size() != 0 {
        return None;
    }
    let from = p.doc.resolve(step.from).ok()?;
    if from.depth != 4
        || from.node(1).ty().name() != "table"
        || from.parent_offset != 0
        || step.to != from.end(4)
        || from.parent().child_count() != 1
    {
        return None;
    }
    let block = p.blocks.get(from.index(0))?;
    let a = block.unique_text_source(step.from - from.before(1))?;
    let b = block.unique_text_source(step.to - from.before(1))?;
    let text = from.parent().child(0);
    if block.opaque || !text.marks().is_empty() || p.source.get(a..b)? != text.text()? {
        return None;
    }
    let row = from.node(2);
    let before = p.source[..a].rsplit('\n').next()?;
    let after = p.source[b..].split('\n').next()?;
    if !(from.index(2) == 0 && before.trim().is_empty() && after.trim_start().starts_with('|')
        || from.index(2) + 1 == row.child_count()
            && after.trim().is_empty()
            && before.trim_end().ends_with('|'))
    {
        return None;
    }
    let mut raw = p.source.clone();
    raw.replace_range(a..b, "|");
    let verified = Projection::parse_live(next, raw).ok()?;
    (&verified.doc == next && verified.source_position(step.from).is_some())
        .then_some(((a..b, "|".into()), verified))
}

pub(super) fn verified(
    p: &Projection,
    next: &Node,
    trs: &[Transaction],
) -> Result<Option<(Vec<Edit>, Projection)>, String> {
    let mut metas = trs.iter().filter_map(|tr| tr.get_meta(META));
    let Some(meta) = metas.next() else {
        return Ok(None);
    };
    let [a, h]: [usize; 2] = serde_json::from_value(meta.clone()).map_err(|_| "缺少原表格选区")?;
    let selection = CellSelection::create(&p.doc, a, Some(h)).ok_or("原表格选区已失效")?;
    let cells = selection
        .as_custom::<CellSelection>()
        .ok_or("原表格选区已失效")?;
    let ranges = table_alignment::source_selection(p, &selection)
        .ok_or("选区含不能保真映射的单元格，原文未变")?;
    if metas.next().is_some() {
        return Err("表格清除事务重复".into());
    }
    let (map, _, rect) = cells.rect();
    let table = cells.table();
    let width = rect.right - rect.left;
    let mut edits = Vec::new();
    for (i, (a, h)) in ranges.ranges.into_iter().enumerate() {
        let row = rect.top + i / width;
        let col = rect.left + i % width;
        let pos = map.map[row * map.width + col];
        let cell = table.node_at(pos).ok_or("单元格已变化")?;
        if cell.child_count() != 1 || cell.child(0).ty().name() != "paragraph" {
            return Err("此单元格内容不能保真清除".into());
        }
        if cell.child(0).content().size() > 0 && a != h {
            edits.push((a.min(h)..a.max(h), String::new()));
        }
    }
    let mut src = String::with_capacity(p.source.len());
    let mut last = 0;
    for (r, _) in &edits {
        src.push_str(&p.source[last..r.start]);
        last = r.end;
    }
    src.push_str(&p.source[last..]);
    let new = Projection::parse_live(next, src)?;
    if new.doc != *next {
        return Err("该表格不能保真清除，原文未变".into());
    }
    Ok(Some((edits, new)))
}

#[cfg(all(test, windows))]
mod tests {
    use crate::quiet_input_tests::run_case;
    use serde_json::json;
    const RAW: &str = "| aa | bb | cc | dd |\n| :-----  |  ----:\t | :------:  | ------- |\n| a1 &amp; | **b1** | c1 &amp; | d1 |\n| a2 | [b2][ref] | `c2` | d2 |\n\n[ref]: <u> 'keep'\n";
    #[test]
    fn selected_cell_delete_and_backspace_clear_only_contents_and_keep_rectangle_on_disk() {
        for (key, rect) in [("delete", [0, 1, 1, 2, 2]), ("backspace", [0, 2, 2, 1, 1])] {
            let final_text = RAW
                .replace("**b1**", "")
                .replace("c1 &amp;", "")
                .replace("[b2][ref]", "")
                .replace("`c2`", "");
            for eol in ["\n", "\r\n"] {
                run_case(
                    &json!({"id":format!("RECT-CLEAR-{key}"),"source":RAW,"caretByte":RAW.find("aa").unwrap(),
                    "tableRectangle":rect,"bom":true,"requiresEdit":true,
                    "steps":[{"key":key,"ownUndo":true,"cellRectangle":rect},{"key":key,"unpublished":true,"cellRectangle":rect}],
                    "final":final_text}),
                    eol,
                );
            }
        }
    }

    #[test]
    fn cut_delivers_the_selected_tsv_and_html_then_clears_cells_in_one_undo() {
        let raw = "| H | V | Z |\n| :----: | -----: | ---- |\n| **b1** | c1 &amp; | d1 |\n| [b2](x) | c2 | d2 |";
        let expected = raw
            .replace("**b1**", "")
            .replace("c1 &amp;", "")
            .replace("[b2](x)", "")
            .replace("c2", "");
        for (eol, rect) in [("\n", [0, 1, 0, 2, 1]), ("\r\n", [0, 2, 1, 1, 0])] {
            run_case(
                &json!({"id":"rect-cut","source":raw,"caretByte":2,"bom":true,
                "tableRectangle":rect,"requiresEdit":true,
                "steps":[{"cutCells":"b1\tc1 &\nb2\tc2","cellRectangle":rect,"ownUndo":true}],
                "final":expected}),
                eol,
            );
        }
    }

    #[test]
    fn full_cell_rectangle_keeps_table_header_and_authored_mixed_separators() {
        let raw = "| h1 | h2 |\n| :------- | ---: |\n| a | b |\n\n邻 [x](<keep> 'exact') &amp;\n";
        let original = "\u{feff}| h1 | h2 |\r\n| :------- | ---: |\n| a | b |\r\n\r\n邻 [x](<keep> 'exact') &amp;\n";
        let modified = original
            .replace(" h1 ", "  ")
            .replace(" h2 ", "  ")
            .replace(" a ", "  ")
            .replace(" b ", "  ");
        run_case(
            &json!({"id":"RECT-CLEAR-WHOLE","source":raw,"caretByte":2,"tableRectangle":[0,1,1,0,0],
            "originalDisk":original,"finalDisk":modified,"requiresEdit":true,
            "steps":[{"key":"delete","ownUndo":true}]}),
            "mixed",
        );
    }

    #[test]
    fn selected_marked_text_delete_then_typing_stays_local_in_both_history_entries() {
        let tail = " [keep](<target.txt> 'old') &amp;\n";
        for (key, middle) in [("delete", "[x](target.txt)"), ("backspace", "`x`")] {
            let raw = format!("**ab** {middle} cd{tail}");
            let changed = format!("**aQ**d{tail}");
            let pos = raw.find("ab").unwrap() + 1;
            let end = raw.find("cd").unwrap() + 1;
            run_case(
                &json!({"id":format!("DELETE-TYPE-{key}"),"source":raw,"caretByte":pos,"endByte":end,
                "steps":[{"key":key,"ownUndo":true,"save":true},{"text":"Q","ownUndo":true}],"final":changed}),
                "\r\n",
            );
        }
    }

    #[test]
    fn composing_rectangle_is_not_cleared_by_either_key() {
        run_case(
            &json!({"id":"RECT-CLEAR-IME","source":RAW,"caretByte":RAW.find("aa").unwrap(),
            "tableRectangle":[0,2,2,1,1],"steps":[{"composing":true,"value":"ni","unpublished":true},
                {"key":"delete","unpublished":true},{"key":"backspace","unpublished":true},
                {"composing":false,"value":"","unpublished":true}],"final":RAW}),
            "\r\n",
        );
    }
}
