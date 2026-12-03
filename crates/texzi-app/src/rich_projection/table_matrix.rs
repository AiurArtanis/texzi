//! Place a clipboard grid at the top-left selected cell. A GFM paste changes
//! cell contents, preserving the destination's header and column alignments.
use super::{Projection, SourceEdit, table_alignment};
use nsh_base::rich_editor::{
    model::{Fragment, Node, Slice},
    state::{EditorState, Transaction, TransactionOrigin},
    tables::{self, CellSelection},
};

const META: &str = "texzi.markdown.pasteMatrix";
const CELL_BUDGET: usize = 65_536;
type Grid = Vec<Vec<Fragment>>;
type Placement = [usize; 5]; // block, top, left, height, width

fn table_cells(rows: &Fragment) -> Result<Grid, String> {
    if rows.iter().map(Node::child_count).sum::<usize>() > CELL_BUDGET {
        return Err("一次矩阵粘贴超过 65,536 个单元格，请分批粘贴".into());
    }
    rows.iter()
        .map(|row| {
            if row.ty().name() != "tableRow" {
                return Err("剪贴板包含矩阵以外的区块".into());
            }
            row.content()
                .iter()
                .map(|cell| {
                    if !matches!(cell.ty().name(), "tableCell" | "tableHeader")
                        || tables::colspan(cell) != 1
                        || tables::rowspan(cell) != 1
                        || cell.child_count() != 1
                        || cell.child(0).ty().name() != "paragraph"
                    {
                        return Err("该矩阵含合并格或多段单元格，不能写入 Markdown 表格".into());
                    }
                    Ok(cell.child(0).content().clone())
                })
                .collect()
        })
        .collect()
}

/// The native parser calls this only for a text clipboard flavor. An HTML
/// paragraph containing a tab must remain formatted prose.
pub(crate) fn tsv_slice(state: &EditorState, text: &str) -> Result<Option<Slice>, String> {
    if !text.contains('\t') || !tables::is_in_table(state) {
        return Ok(None);
    }
    let schema = state.schema();
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let grid = normalized.strip_suffix('\n').unwrap_or(&normalized);
    if grid.len() >= CELL_BUDGET
        && grid
            .bytes()
            .filter(|b| matches!(b, b'\t' | b'\n'))
            .nth(CELL_BUDGET - 1)
            .is_some()
    {
        return Err("一次矩阵粘贴超过 65,536 个单元格，请分批粘贴".into());
    }
    let mut rows = Vec::new();
    for line in grid.split('\n') {
        let mut cells = Vec::new();
        for value in line.split('\t') {
            let content = if value.is_empty() {
                Fragment::empty()
            } else {
                Fragment::from(vec![schema.text(value, vec![])])
            };
            let paragraph = schema
                .node("paragraph", None, content, vec![])
                .map_err(|e| e.to_string())?;
            cells.push(
                schema
                    .node("tableCell", None, Fragment::from(vec![paragraph]), vec![])
                    .map_err(|e| e.to_string())?,
            );
        }
        rows.push(
            schema
                .node("tableRow", None, Fragment::from(cells), vec![])
                .map_err(|e| e.to_string())?,
        );
    }
    Ok(Some(Slice::new(Fragment::from(rows), 1, 1)))
}

fn grid(slice: &Slice) -> Option<Result<Grid, String>> {
    let content = &slice.content;
    let first = content.first_child()?;
    if first.ty().name() == "tableRow" {
        return Some(table_cells(content));
    }
    // Quiet ignores empty surrounding paragraphs in a copied HTML table.
    let table = content.iter().find(|n| n.ty().name() == "table")?;
    if content
        .iter()
        .filter(|n| !(n.ty().name() == "paragraph" && n.content().size() == 0))
        .count()
        != 1
    {
        return Some(Err("不能把表格与其它区块作为同一个矩阵粘贴".into()));
    }
    Some(table_cells(table.content()))
}

pub(crate) fn paste(state: &EditorState, slice: &Slice) -> Option<Result<Transaction, String>> {
    if state.selection().as_custom::<CellSelection>().is_none()
        && (state.selection().as_text().is_none() || !tables::is_in_table(state))
    {
        return None;
    }
    let rect = tables::selected_rect(state)?;
    let incoming = grid(slice)?;
    Some(incoming.and_then(|incoming| transaction(state, &rect, incoming)))
}

fn transaction(
    state: &EditorState,
    rect: &tables::TableRect,
    incoming: Grid,
) -> Result<Transaction, String> {
    table_alignment::columns(state).ok_or("矩阵目标须位于同一个普通表格")?;
    let height = incoming.len();
    let width = incoming.first().map_or(0, Vec::len);
    if width == 0 || incoming.iter().any(|r| r.len() != width) {
        return Err("剪贴板矩阵各行须有相同数量的单元格".into());
    }
    let block = state.selection().resolved_head().index(0);
    let (top, left) = (rect.rect.top, rect.rect.left);
    let rows = rect.map.height.max(top + height);
    let cols = rect.map.width.max(left + width);
    // A thin input beside a tall table can otherwise allocate an
    // arbitrarily large, mostly empty Cartesian product.
    let total = rows.checked_mul(cols).ok_or("矩阵扩展过大")?;
    if total.saturating_sub(rect.map.height * rect.map.width) > CELL_BUDGET {
        return Err("一次矩阵粘贴新增单元格超过 65,536 个，请分批粘贴".into());
    }
    let schema = state.schema();
    let paragraph = schema
        .node("paragraph", None, Fragment::empty(), vec![])
        .map_err(|e| e.to_string())?;
    let old = &rect.table;
    let mut output = Vec::with_capacity(rows);
    for r in 0..rows {
        let original = old.maybe_child(r);
        let mut cells = Vec::with_capacity(cols);
        for c in 0..cols {
            let field = r
                .checked_sub(top)
                .and_then(|i| incoming.get(i))
                .and_then(|row| c.checked_sub(left).and_then(|j| row.get(j)));
            let old_cell = original.and_then(|row| row.maybe_child(c));
            if let Some(cell) = old_cell
                && field.is_none()
            {
                cells.push(cell.clone());
                continue;
            }
            let base = old_cell.or_else(|| old.child(0).maybe_child(c));
            if base.is_some_and(|cell| {
                cell.child_count() != 1 || cell.child(0).ty().name() != "paragraph"
            }) {
                return Err("目标含多段单元格，请在源码中编辑".into());
            }
            let template = base.map_or(&paragraph, |cell| cell.child(0));
            let body = Fragment::from(vec![template.copy(field.cloned().unwrap_or_default())]);
            let cell = if let Some(cell) = old_cell {
                cell.copy(body)
            } else {
                let ty = if r == 0 {
                    old.child(0).child(0).ty().name()
                } else {
                    "tableCell"
                };
                schema
                    .node(ty, None, body, vec![])
                    .map_err(|e| e.to_string())?
            };
            cells.push(cell);
        }
        output.push(
            old.child(r.min(old.child_count() - 1))
                .copy(Fragment::from(cells)),
        );
    }
    let table = old.copy(Fragment::from(output));
    let mut tr = state.tr();
    if table != *old {
        let start = rect.table_start - 1;
        tr.replace_with_node(start, start + old.node_size(), table)
            .map_err(|e| e.to_string())?;
    }
    let pos = |r, c| {
        crate::table_controls::cell_position(tr.doc(), block, r, c)
            .and_then(|p| p.checked_sub(2))
            .ok_or("矩阵选区失效")
    };
    let selection = CellSelection::create(
        tr.doc(),
        pos(top, left)?,
        Some(pos(top + height - 1, left + width - 1)?),
    )
    .ok_or("矩阵选区失效")?;
    tr.set_selection(selection);
    tr.set_origin(TransactionOrigin::Paste);
    tr.set_meta("paste", serde_json::Value::Bool(true));
    tr.set_meta(META, serde_json::json!([block, top, left, height, width]));
    Ok(tr)
}

pub(super) fn verified(
    p: &Projection,
    next: &Node,
    trs: &[Transaction],
) -> Result<Option<(Vec<SourceEdit>, Projection)>, String> {
    let mut metas = trs.iter().filter_map(|tr| tr.get_meta(META));
    let Some(meta) = metas.next() else {
        return Ok(None);
    };
    if metas.next().is_some() {
        return Err("重复的矩阵粘贴事务".into());
    }
    let [b, r, c, h, w]: Placement =
        serde_json::from_value(meta.clone()).map_err(|_| "无效矩阵范围")?;
    let block = p
        .blocks
        .get(b)
        .filter(|b| !b.opaque && b.node.ty().name() == "table")
        .ok_or("找不到原表格")?;
    let table = next
        .maybe_child(b)
        .filter(|n| n.ty().name() == "table")
        .ok_or("找不到目标表格")?;
    let mut edits = super::table_structures::matrix_edits(block, &p.source, table, r, c, h, w)?;
    edits.retain(|(range, text)| p.source[range.clone()] != *text);
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    let mut merged: Vec<SourceEdit> = Vec::with_capacity(edits.len());
    for (range, text) in edits {
        if range.is_empty()
            && let Some((last, added)) = merged.last_mut()
            && *last == range
        {
            // A last unbordered cell and extra rows can share the EOF insertion.
            added.push_str(&text);
        } else {
            merged.push((range, text));
        }
    }
    let mut raw = String::with_capacity(p.source.len());
    let mut last = 0;
    for (range, text) in &merged {
        if range.start < last {
            return Err("矩阵原文范围重叠".into());
        }
        raw.push_str(&p.source[last..range.start]);
        raw.push_str(text);
        last = range.end;
    }
    raw.push_str(&p.source[last..]);
    let projected = Projection::parse(next.ty().schema(), raw)?;
    if projected.doc != *next {
        return Err("矩阵内容不能在该表格中保真往返，原文未变".into());
    }
    Ok(Some((merged, projected)))
}
