//! Markdown has one alignment per table column. Preserve all authored separator
//! bytes except the colons required for that alignment.
use super::{
    Projection,
    table_structures::{SourceRow, marker_core},
};
use nsh_base::{
    editor::ExternalSelections,
    rich_editor::{
        model::Node,
        state::{EditorState, Selection, Transaction, TransactionOrigin},
        tables::{self, CellSelection},
    },
};
use serde_json::{Value, json};
use std::ops::Range;

type Edit = (Range<usize>, String);
const META: &str = "texzi.markdown.tableAlignment";

pub(crate) fn columns(state: &EditorState) -> Option<Range<usize>> {
    let selection = state.selection();
    if selection.as_custom::<CellSelection>().is_none() {
        let a = tables::cell_around(selection.resolved_anchor())?;
        let h = tables::cell_around(selection.resolved_head())?;
        if selection.as_text().is_none() || !tables::in_same_table(&a, &h) {
            return None;
        }
    }
    let rect = tables::selected_rect(state)?;
    let b = selection.resolved_head().index(0);
    if state.doc().maybe_child(b) != Some(&rect.table) || !rect.map.problems.is_empty() {
        return None;
    }
    Some(rect.rect.left..rect.rect.right)
}

pub(crate) fn transaction(state: &EditorState, align: Option<&str>) -> Result<Transaction, String> {
    let cols = columns(state).ok_or("请在一个普通表格内选择单元格或放置光标")?;
    let sel = state.selection();
    let b = sel.resolved_head().index(0);
    let rect = tables::selected_rect(state).ok_or("表格位置已变化")?;
    let table = &rect.table;
    if !matches!(align, None | Some("left" | "center" | "right")) {
        return Err("对齐方式无效".into());
    }
    let value = json!(align);
    let mut tr = state.tr();
    for row in 0..rect.map.height {
        for col in cols.clone() {
            let slot = rect.map.map[row * rect.map.width + col];
            let cell = table.node_at(slot).ok_or("表格单元格已变化")?;
            if cell.child_count() != 1
                || cell.child(0).ty().name() != "paragraph"
                || tables::colspan(&cell) != 1
                || tables::rowspan(&cell) != 1
            {
                return Err("该表格包含复杂单元格，请使用源码".into());
            }
            if cell.child(0).attrs().get("textAlign") != Some(&value) {
                tr.set_node_attribute(rect.table_start + slot + 1, "textAlign", value.clone())
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    tr.set_meta(
        META,
        json!({"block":b,"first":cols.start,"end":cols.end,"alignment":align}),
    );
    tr.set_origin(TransactionOrigin::User);
    Ok(tr)
}

/// The actual source selection of each cell. A rectangle is deliberately never
/// widened into a linear byte range containing cells outside its columns.
pub(crate) fn source_selection(
    p: &Projection,
    selection: &Selection,
) -> Option<ExternalSelections> {
    let cells = selection.as_custom::<CellSelection>()?;
    let (map, start, rect) = cells.rect();
    let block = p.blocks.get(cells.anchor_cell().index(0))?;
    if block.node != cells.table() || !map.problems.is_empty() {
        return None;
    }
    let head = map.try_find_cell(cells.head_cell().pos - start)?;
    let reverse = cells.anchor_cell().pos > cells.head_cell().pos;
    let span = block.table_source_span(&p.source);
    let mut at = span.start;
    let mut ranges = Vec::new();
    for (line_num, line) in p.source[span].split_inclusive('\n').enumerate() {
        let begin = at;
        at += line.len();
        if line_num == 1 {
            continue;
        }
        let row = line_num.saturating_sub(1);
        if row >= rect.bottom {
            break;
        }
        if row < rect.top {
            continue;
        }
        let len = line.trim_end_matches('\n').len();
        let source_row = SourceRow::parse(&p.source, begin..begin + len, map.width).ok()?;
        for col in rect.left..rect.right {
            let r = &source_row.cells[col];
            let raw = &p.source[r.clone()];
            let left = r.end - raw.trim_start_matches([' ', '\t']).len();
            let right = (r.start + raw.trim_end_matches([' ', '\t']).len()).max(left);
            ranges.push(if reverse {
                (right, left)
            } else {
                (left, right)
            });
        }
    }
    if ranges.len() != (rect.right - rect.left) * (rect.bottom - rect.top) {
        return None;
    }
    Some(ExternalSelections {
        primary: (head.top - rect.top) * (rect.right - rect.left) + head.left - rect.left,
        ranges,
    })
}

/// Only carry a rectangle from the same view across a reparse when every
/// member's exact source span and the active cell match Store's own selection.
pub(crate) fn restore(
    p: &Projection,
    previous: &Selection,
    saved: &ExternalSelections,
) -> Option<Selection> {
    let c = previous.as_custom::<CellSelection>()?;
    let candidate = same_rectangle(&p.doc, c)?;
    (source_selection(p, &candidate).as_ref() == Some(saved)).then_some(candidate)
}

/// Cell content lengths may have changed across history, so resolve the two
/// known grid coordinates in this projection rather than reusing old offsets.
pub(super) fn same_rectangle(doc: &Node, previous: &CellSelection) -> Option<Selection> {
    let block = previous.anchor_cell().index(0);
    let (old, start, _) = previous.rect();
    let table = doc.maybe_child(block)?;
    if table.ty().name() != "table" {
        return None;
    }
    let new = tables::TableMap::get(table);
    if (old.width, old.height) != (new.width, new.height) || !new.problems.is_empty() {
        return None;
    }
    let position = |p| {
        let cell = old.try_find_cell(p - start)?;
        let table_start = (0..block).map(|i| doc.child(i).node_size()).sum::<usize>() + 1;
        Some(table_start + new.map[cell.top * new.width + cell.left])
    };
    CellSelection::create(
        doc,
        position(previous.anchor_cell().pos)?,
        Some(position(previous.head_cell().pos)?),
    )
}

pub(super) fn colon_edits(
    source: &str,
    cell: &Range<usize>,
    left: bool,
    right: bool,
) -> Result<Vec<Edit>, String> {
    let r = marker_core(source, cell)?;
    let raw = &source[r.clone()];
    let has_left = raw.starts_with(':');
    let has_right = raw.ends_with(':');
    let mut edits = Vec::with_capacity(2);
    if has_left != left {
        edits.push((
            r.start..r.start + usize::from(has_left),
            if left { ":".into() } else { String::new() },
        ));
    }
    if has_right != right {
        edits.push((
            r.end - usize::from(has_right)..r.end,
            if right { ":".into() } else { String::new() },
        ));
    }
    Ok(edits)
}

pub(super) fn verified(
    p: &Projection,
    next: &Node,
    trs: &[Transaction],
) -> Result<Option<(Vec<Edit>, Projection)>, String> {
    let mut metas = trs.iter().filter_map(|t| t.get_meta(META));
    let Some(m) = metas.next() else {
        return Ok(None);
    };
    if metas.next().is_some() {
        return Err("表格对齐事务重复".into());
    }
    let index = |key: &str| {
        m[key]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("表格列信息无效")
    };
    let block = p.blocks.get(index("block")?).ok_or("表格位置无效")?;
    if block.opaque || block.node.ty().name() != "table" {
        return Err("对齐需要当前表格".into());
    }
    let width = block.node.child(0).child_count();
    let (first, end) = (index("first")?, index("end")?);
    if first >= end || end > width {
        return Err("表格列范围无效".into());
    }
    let align = m.get("alignment").ok_or("对齐方式无效")?;
    let (left, right) = match align {
        Value::Null => (false, false),
        Value::String(s) => match s.as_str() {
            "left" => (true, false),
            "right" => (false, true),
            "center" => (true, true),
            _ => return Err("对齐方式无效".into()),
        },
        _ => return Err("对齐方式无效".into()),
    };
    let span = block.table_source_span(&p.source);
    let body = &p.source[span.clone()];
    let line0 = body.find('\n').ok_or("表格缺少对齐分隔符")? + 1;
    let line1 = body[line0..].find('\n').map_or(body.len(), |i| line0 + i);
    let sep = SourceRow::parse(&p.source, span.start + line0..span.start + line1, width)?;
    let mut edits = Vec::new();
    for col in first..end {
        edits.extend(colon_edits(&p.source, &sep.cells[col], left, right)?);
    }
    let mut raw = String::with_capacity(p.source.len());
    let mut last = 0;
    for (r, text) in &edits {
        raw.push_str(&p.source[last..r.start]);
        raw.push_str(text);
        last = r.end;
    }
    raw.push_str(&p.source[last..]);
    let parsed = Projection::parse_live(next, raw)?;
    if parsed.doc != *next {
        return Err("该表格对齐不能保真往返，原文未变".into());
    }
    Ok(Some((edits, parsed)))
}

#[cfg(all(test, windows))]
pub(crate) mod tests;
