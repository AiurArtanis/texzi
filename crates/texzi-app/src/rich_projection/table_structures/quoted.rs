//! A quoted GFM table has a structural prefix per physical row. Reuse the
//! column edit planner on the cell content, and edit row prefixes only when
//! adding or deleting that physical row.
use super::*;

const UNMAPPED: &str = "引用表格的原文行无法精确绑定，原文未变";

pub(super) fn edits(
    projection: &Projection,
    block: &Block,
    index: usize,
    at: usize,
    row: usize,
    col: usize,
    action: TableAction,
) -> Result<Vec<SourceEdit>, String> {
    let boundary = projection.doc.resolve(at).map_err(super::super::message)?;
    let depth = boundary.depth;
    if depth == 0
        || boundary.index(0) != index
        || (1..=depth).any(|d| boundary.node(d).ty().name() != "blockquote")
    {
        return Err(UNMAPPED.into());
    }
    let base: usize = projection.blocks[..index]
        .iter()
        .map(|b| b.node.node_size())
        .sum();
    let mut rich_tables = Vec::new();
    block.node.descendants(&mut |node, pos, _, _| {
        if node.ty().name() == "table" {
            rich_tables.push((base + 1 + pos, node.clone()));
            false
        } else {
            true
        }
    });
    let chosen = rich_tables
        .iter()
        .position(|(pos, _)| *pos == at)
        .ok_or(UNMAPPED)?;
    let source = &projection.source;
    let ast = super::super::parse_import_gfm(source.get(block.source.clone()).ok_or(UNMAPPED)?)
        .map_err(super::super::message)?;
    let mut pending = vec![&ast];
    let mut source_tables = Vec::new();
    while let Some(next) = pending.pop() {
        if let mdast::Node::Table(node) = next {
            source_tables.push(node);
        } else if let Some(children) = next.children() {
            pending.extend(children.iter().rev());
        }
    }
    if source_tables.len() != rich_tables.len() {
        return Err(UNMAPPED.into());
    }
    let ast = source_tables[chosen];
    let columns = ast.align.len();
    if columns == 0
        || ast.children.len() != rich_tables[chosen].1.child_count()
        || row >= ast.children.len()
        || col >= columns
    {
        return Err(UNMAPPED.into());
    }
    let local_row = match action {
        TableAction::RowAfter => Some(row),
        TableAction::RowBefore | TableAction::DeleteRow if row > 0 => Some(row),
        _ => None,
    };
    let mut rows = Vec::with_capacity(ast.children.len());
    let mut physical_starts = Vec::with_capacity(ast.children.len());
    for (i, entry) in ast.children.iter().enumerate() {
        let mdast::Node::TableRow(entry) = entry else {
            return Err(UNMAPPED.into());
        };
        let pos = entry.position.as_ref().ok_or(UNMAPPED)?;
        let cells = entry.children.len();
        if pos.start.line != pos.end.line
            || cells > columns
            || cells != columns && !local_row.is_some_and(|target| i > 0 && i != target)
        {
            return Err(UNMAPPED.into());
        }
        let start = block.source.start + pos.start.offset;
        let end = block.source.start + pos.end.offset;
        let physical = source
            .get(..start)
            .ok_or(UNMAPPED)?
            .rfind('\n')
            .map_or(0, |at| at + 1);
        let line_end = source
            .get(end..)
            .ok_or(UNMAPPED)?
            .find('\n')
            .map_or(source.len(), |at| end + at);
        let prefix = source.get(physical..start).ok_or(UNMAPPED)?;
        if !quote_prefix(prefix, depth).is_some_and(|len| horizontal(&prefix[len..]))
            || !horizontal(source.get(end..line_end).ok_or(UNMAPPED)?)
        {
            return Err(UNMAPPED.into());
        }
        rows.push(SourceRow::parse(source, start..line_end, cells)?);
        physical_starts.push(physical);
    }
    let header_end = rows.first().ok_or(UNMAPPED)?.range.end;
    if source.as_bytes().get(header_end) != Some(&b'\n') {
        return Err(UNMAPPED.into());
    }
    let separator_start = header_end + 1;
    let separator_end = source[separator_start..]
        .find('\n')
        .map_or(source.len(), |i| separator_start + i);
    let prefix_len =
        quote_prefix(&source[separator_start..separator_end], depth).ok_or(UNMAPPED)?;
    let separator = SourceRow::parse(source, separator_start + prefix_len..separator_end, columns)?;
    for cell in &separator.cells {
        marker_core(source, cell)?;
    }
    let mut preceding_end = separator_end;
    for (entry, physical_start) in rows.iter().zip(&physical_starts).skip(1) {
        if *physical_start != preceding_end + 1 {
            return Err(UNMAPPED.into());
        }
        preceding_end = entry.range.end;
    }
    let table = SourceTable {
        rows,
        separator,
        columns,
    };
    let row_text = |i: usize| &source[table.rows[i].range.clone()];
    let prefix = |i: usize| &source[physical_starts[i]..table.rows[i].range.start];
    let empty = format!("|{}", "  |".repeat(columns));
    let insert = |i: usize, text: &str, style: usize| {
        if let Some(&at) = physical_starts.get(i) {
            (at..at, format!("{}{text}\n", prefix(style)))
        } else {
            let end = if i == 1 {
                separator_end
            } else {
                table.rows[i - 1].range.end
            };
            if source.as_bytes().get(end) == Some(&b'\n') {
                let at = end + 1;
                (at..at, format!("{}{text}\n", prefix(style)))
            } else {
                (end..end, format!("\n{}{text}", prefix(style)))
            }
        }
    };
    let remove = |i: usize| {
        let start = physical_starts[i];
        let end = table.rows[i].range.end;
        if source.as_bytes().get(end) == Some(&b'\n') {
            (start..end + 1, String::new())
        } else {
            (start - 1..end, String::new())
        }
    };
    Ok(match action {
        TableAction::RowBefore if row == 0 => vec![
            (table.rows[0].range.clone(), empty),
            insert(1, row_text(0), 0),
        ],
        TableAction::RowBefore => vec![insert(row, &empty, row)],
        TableAction::RowAfter => vec![insert(row + 1, &empty, row)],
        TableAction::DeleteRow if row == 0 => {
            vec![(table.rows[0].range.clone(), row_text(1).into()), remove(1)]
        }
        TableAction::DeleteRow => vec![remove(row)],
        TableAction::ColumnBefore | TableAction::ColumnAfter | TableAction::DeleteColumn => {
            table.edits(source, row, col, action, None)?
        }
        _ => return Err(UNMAPPED.into()),
    })
}

fn horizontal(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b' ' | b'\t'))
}

fn quote_prefix(line: &str, depth: usize) -> Option<usize> {
    let mut rest = line;
    for _ in 0..depth {
        rest = rest.trim_start_matches([' ', '\t']).strip_prefix('>')?;
        if rest.starts_with([' ', '\t']) {
            rest = &rest[1..];
        }
    }
    Some(line.len() - rest.len())
}
