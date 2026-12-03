//! Edit the original cell interiors and add only the missing grid slots.
use super::{Block, SourceEdit, SourceRow, SourceTable};
use crate::rich_projection::{import_format, table_inline};
use nsh_base::rich_editor::model::{Fragment, Node};

fn cell_source(cell: &Node) -> Result<String, String> {
    let paragraph = cell
        .first_child()
        .filter(|n| n.ty().name() == "paragraph" && cell.child_count() == 1)
        .ok_or("无法将多段单元格写入一行 Markdown")?;
    let mut result = String::new();
    let mut run = Vec::new();
    let flush = |run: &mut Vec<Node>, out: &mut String| {
        if !run.is_empty() {
            out.push_str(&import_format().serialize_fragment(&Fragment::from(std::mem::take(run))));
        }
    };
    for n in paragraph.content().iter() {
        if n.ty().name() == table_inline::NODE && n.marks().is_empty() {
            flush(&mut run, &mut result);
            result.push_str(
                n.attrs()
                    .get("source")
                    .and_then(|v| v.as_str())
                    .ok_or("表格原子缺少原文")?,
            );
        } else {
            run.push(n.clone());
        }
    }
    flush(&mut run, &mut result);
    if result.contains(['\n', '\r']) {
        return Err("无法在一个 Markdown 单元格内保真写入多行".into());
    }
    let mut escaped = String::with_capacity(result.len());
    let mut odd_slashes = false;
    for ch in result.chars() {
        if ch == '|' && !odd_slashes {
            escaped.push('\\');
        }
        escaped.push(ch);
        odd_slashes = ch == '\\' && !odd_slashes;
    }
    Ok(escaped)
}

fn append_columns(row: &SourceRow, values: impl Iterator<Item = String>) -> SourceEdit {
    let mut text = String::new();
    for value in values {
        text.push_str("| ");
        text.push_str(&value);
        text.push(' ');
    }
    // Insert before the optional last pipe. Leave the original choice intact.
    let at = row.cells.last().expect("validated nonempty source row").end;
    (at..at, text)
}

pub(in crate::rich_projection) fn matrix_edits(
    block: &Block,
    source: &str,
    next: &Node,
    top: usize,
    left: usize,
    height: usize,
    width: usize,
) -> Result<Vec<SourceEdit>, String> {
    let old = SourceTable::parse(block, source, None)?;
    let bottom = top.checked_add(height).ok_or("矩阵行范围无效")?;
    let right = left.checked_add(width).ok_or("矩阵列范围无效")?;
    let rows = old.rows.len().max(bottom);
    let cols = old.columns.max(right);
    if top >= old.rows.len()
        || left >= old.columns
        || width == 0
        || height == 0
        || next.child_count() != rows
        || next.content().iter().any(|r| r.child_count() != cols)
    {
        return Err("矩阵范围或新表格大小无效".into());
    }
    // An appended row or column can contain blank filler outside the paste,
    // never additional content supplied by a transaction with a forged tag.
    for (r, row) in next.content().iter().enumerate() {
        for (c, cell) in row.content().iter().enumerate() {
            if (r >= old.rows.len() || c >= old.columns)
                && !((top..bottom).contains(&r) && (left..right).contains(&c))
                && (cell.child_count() != 1 || cell.child(0).content().size() != 0)
            {
                return Err("矩阵修改了目标区域外的单元格".into());
            }
        }
    }
    let mut edits = Vec::new();
    for (r, row) in old.rows.iter().enumerate() {
        if (top..bottom).contains(&r) {
            for c in left..right.min(old.columns) {
                let cell = next.child(r).child(c);
                if block.node.child(r).child(c) == cell {
                    continue;
                }
                let raw = &row.cells[c];
                let spelling = &source[raw.clone()];
                let start = raw.end - spelling.trim_start_matches([' ', '\t']).len();
                let end = (raw.start + spelling.trim_end_matches([' ', '\t']).len()).max(start);
                // Both padding bytes of an empty "|  |" remain around its new content.
                let at = if spelling.len() > 1 && start == raw.end && start == end {
                    raw.start + 1
                } else {
                    start
                };
                let end = if start == end { at } else { end };
                edits.push((at..end, cell_source(cell)?));
            }
        }
        if cols > old.columns {
            let values = (old.columns..cols)
                .map(|c| cell_source(next.child(r).child(c)))
                .collect::<Result<Vec<_>, _>>()?;
            edits.push(append_columns(row, values.into_iter()));
        }
    }
    if cols > old.columns {
        edits.push(append_columns(
            &old.separator,
            (old.columns..cols).map(|_| "---".to_owned()),
        ));
    }
    if rows > old.rows.len() {
        let last = if old.rows.len() == 1 {
            old.separator.range.end
        } else {
            old.rows.last().unwrap().range.end
        };
        let follows_eol = source.as_bytes().get(last) == Some(&b'\n');
        let at = last + usize::from(follows_eol);
        let mut added = String::new();
        for r in old.rows.len()..rows {
            if !follows_eol {
                added.push('\n');
            }
            added.push('|');
            for cell in next.child(r).content().iter() {
                added.push(' ');
                added.push_str(&cell_source(cell)?);
                added.push_str(" |");
            }
            if follows_eol {
                added.push('\n');
            }
        }
        edits.push((at..at, added));
    }
    Ok(edits)
}
