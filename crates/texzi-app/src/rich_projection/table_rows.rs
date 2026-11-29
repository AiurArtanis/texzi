//! Exact source seams for a plain GFM table's appended empty row.
use super::{Block, Projection, SourceEdit, local_patch, table_structures::SourceRow};
use markdown::{ParseOptions, mdast};
use nsh_base::rich_editor::{model::Node, transform::ReplaceStep};
use std::ops::Range;

struct CellSource {
    span: Range<usize>,
    empty: bool,
}

struct RowSource {
    line: Range<usize>,
    cells: Vec<CellSource>,
}

struct TableSource {
    columns: usize,
    rows: Vec<RowSource>,
}

fn cell_paragraph(cell: &Node, header: bool) -> Option<&Node> {
    if cell.ty().name() != if header { "tableHeader" } else { "tableCell" }
        || cell.child_count() != 1
        || ["colspan", "rowspan"]
            .iter()
            .any(|name| cell.attrs().get(*name).and_then(|v| v.as_u64()) != Some(1))
    {
        return None;
    }
    let paragraph = cell.child(0);
    (paragraph.ty().name() == "paragraph").then_some(paragraph)
}

// Bind every rich row and cell to an actual GFM AST node. In particular,
// an importer-filled cell in a short source row has no source seam.
fn table_source(block: &Block, source: &str) -> Option<TableSource> {
    if block.opaque || block.node.ty().name() != "table" {
        return None;
    }
    let table_span = block.table_source_span(source);
    let raw = source.get(table_span.clone())?;
    let has_header = block.table_header_marker(source).is_none();
    // Owner normally supplies canonical LF. Raw CRLF is deliberately outside
    // this seam so a CR can never be mistaken for cell padding or an LF byte.
    if raw.contains('\r') {
        return None;
    }
    let ast = markdown::to_mdast(raw, &ParseOptions::gfm()).ok()?;
    let [mdast::Node::Table(table)] = ast.children()?.as_slice() else {
        return None;
    };
    let bound = bind_rows(&block.node, table, source, table_span, has_header, false)?;
    let last = bound.rows.last()?;
    if block.source.end > last.line.end
        || !source
            .get(block.source.end..last.line.end)?
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t'))
    {
        return None;
    }
    Some(bound)
}

fn bind_rows(
    node: &Node,
    table: &mdast::Table,
    source: &str,
    ast_span: Range<usize>,
    has_header: bool,
    nested: bool,
) -> Option<TableSource> {
    let columns = table.align.len();
    if columns == 0 || table.children.is_empty() || table.children.len() != node.child_count() {
        return None;
    }
    let mut rows = Vec::new();
    for (i, child) in table.children.iter().enumerate() {
        let mdast::Node::TableRow(row) = child else {
            return None;
        };
        let rich_row = node.child(i);
        if rich_row.ty().name() != "tableRow"
            || rich_row.child_count() != columns
            || row.children.len() > columns
        {
            return None;
        }
        for j in 0..columns {
            let paragraph = cell_paragraph(rich_row.child(j), has_header && i == 0)?;
            if j >= row.children.len() && paragraph.content().size() > 0 {
                return None;
            }
        }
        let position = row.position.as_ref()?;
        if position.start.line != position.end.line
            || position.start.offset > position.end.offset
            || position.end.offset > ast_span.len()
        {
            return None;
        }
        let start = ast_span.start.checked_add(position.start.offset)?;
        let end = ast_span.start.checked_add(position.end.offset)?;
        // In a container the physical line includes its blockquote/list
        // prefix. The AST's row start skips it before we assign any pipes.
        let line_start = if nested {
            start
        } else {
            source.get(..start)?.rfind('\n').map_or(0, |at| at + 1)
        };
        let line_end = source
            .get(end..)?
            .find('\n')
            .map_or(source.len(), |at| end + at);
        // mdast may end before the physical row's trailing spaces. Extend
        // only across ASCII padding, never across later opaque source.
        if !source
            .get(end..line_end)?
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t'))
            || source.get(line_start..line_end)?.contains('\r')
            || rows
                .last()
                .is_some_and(|previous: &RowSource| previous.line.end >= line_start)
        {
            return None;
        }
        let mut cells = Vec::new();
        for child in &row.children {
            let mdast::Node::TableCell(cell) = child else {
                return None;
            };
            let cell_position = cell.position.as_ref()?;
            if cell_position.start.offset > cell_position.end.offset
                || cell_position.start.offset < position.start.offset
                || cell_position.end.offset > position.end.offset
            {
                return None;
            }
            cells.push(CellSource {
                span: ast_span.start.checked_add(cell_position.start.offset)?
                    ..ast_span.start.checked_add(cell_position.end.offset)?,
                empty: cell.children.is_empty(),
            });
        }
        rows.push(RowSource {
            line: line_start..line_end,
            cells,
        });
    }
    Some(TableSource { columns, rows })
}

struct EmptyCell {
    rich: usize,
    source: usize,
    omitted: Option<OmittedCell>,
}

struct OmittedCell {
    skip: usize,
    trailing_pipe: bool,
}

pub(super) fn empty_positions(block: &Block, source: &str) -> Vec<(usize, usize)> {
    empty_cells(block, source)
        .into_iter()
        .filter(|cell| cell.omitted.is_none())
        .map(|cell| (cell.rich, cell.source))
        .collect()
}

pub(super) fn implicit_boundary(block: &Block, source: &str, rich: usize) -> Option<usize> {
    Some(omitted_cell(block, source, rich)?.source)
}

fn omitted_cell(block: &Block, source: &str, rich: usize) -> Option<EmptyCell> {
    empty_cells(block, source)
        .into_iter()
        .find(|cell| cell.rich == rich && cell.omitted.is_some())
}

fn empty_cells(block: &Block, source: &str) -> Vec<EmptyCell> {
    if block.opaque {
        return vec![];
    }
    if block.node.ty().name() == "table" {
        return table_source(block, source)
            .map_or_else(Vec::new, |table| table_cells(&block.node, table, source, 0));
    }
    let mut rich_tables = Vec::new();
    block.node.descendants(&mut |node, at, _, _| {
        if node.ty().name() == "table" {
            rich_tables.push((at + 1, node.clone()));
            return false;
        }
        true
    });
    let span = block.source.clone();
    let Some(raw) = source.get(span.clone()).filter(|raw| !raw.contains('\r')) else {
        return vec![];
    };
    if rich_tables.is_empty() {
        return vec![];
    }
    let Ok(ast) = markdown::to_mdast(raw, &ParseOptions::gfm()) else {
        return vec![];
    };
    fn collect_tables<'a>(node: &'a mdast::Node, tables: &mut Vec<&'a mdast::Table>) {
        if let mdast::Node::Table(table) = node {
            tables.push(table);
        } else if let Some(children) = node.children() {
            for child in children {
                collect_tables(child, tables);
            }
        }
    }
    let mut ast_tables = Vec::new();
    collect_tables(&ast, &mut ast_tables);
    if ast_tables.len() != rich_tables.len() {
        return vec![];
    }
    rich_tables
        .into_iter()
        .zip(ast_tables)
        .filter_map(|((at, node), ast)| {
            bind_rows(&node, ast, source, span.clone(), true, true)
                .map(|table| table_cells(&node, table, source, at))
        })
        .flatten()
        .collect()
}

fn table_cells(
    node: &Node,
    table: TableSource,
    source: &str,
    table_start: usize,
) -> Vec<EmptyCell> {
    let mut positions = Vec::new();
    let mut before_row = table_start;
    for (i, row) in table.rows.iter().enumerate() {
        let rich_row = node.child(i);
        let Ok(raw_row) = SourceRow::parse(source, row.line.clone(), row.cells.len()) else {
            before_row += rich_row.node_size();
            continue;
        };
        let tail = raw_row.tail_boundary();
        let mut row_positions = Vec::new();
        let mut before_cell = 0;
        let mut valid = true;
        for (j, (cell, text_span)) in row.cells.iter().zip(raw_row.cells).enumerate() {
            // Cell AST spans include a left pipe/padding, and the final cell
            // may include its trailing pipe/padding. Keep them within the
            // corresponding physical cell rather than using span.start as
            // the caret.
            let span_end = if j + 1 == row.cells.len() {
                row.line.end
            } else {
                text_span.end + 1
            };
            if cell.span.start
                < if j == 0 {
                    row.line.start
                } else {
                    text_span.start - 1
                }
                || cell.span.start > text_span.end
                || cell.span.end < text_span.start
                || cell.span.end > span_end
            {
                valid = false;
                break;
            }
            let rich_cell = rich_row.child(j);
            let paragraph = rich_cell.child(0);
            if paragraph.content().size() == 0
                && cell.empty
                && source
                    .get(text_span.clone())
                    .is_some_and(|text| text.bytes().all(|b| matches!(b, b' ' | b'\t')))
            {
                let caret = text_span.start + usize::from(!text_span.is_empty());
                row_positions.push(EmptyCell {
                    rich: before_row + before_cell + 4,
                    source: caret,
                    omitted: None,
                });
            }
            before_cell += rich_cell.node_size();
        }
        if valid {
            positions.extend(row_positions);
            if let Some((source, trailing_pipe)) = tail {
                for (skip, col) in (row.cells.len()..table.columns).enumerate() {
                    positions.push(EmptyCell {
                        rich: before_row + before_cell + 4,
                        source,
                        omitted: Some(OmittedCell {
                            skip,
                            trailing_pipe,
                        }),
                    });
                    before_cell += rich_row.child(col).node_size();
                }
            }
        }
        before_row += rich_row.node_size();
    }
    positions
}

/// A click in a padded cell has a rich coordinate but no independent source
/// coordinate. Use the remembered structural target to insert only the row's
/// missing suffix, retaining even its existing terminal pipe and whitespace.
pub(super) fn materialize_cell(
    projection: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Result<Option<(SourceEdit, Projection)>, String> {
    if projection.doc.resolve(step.from).ok().is_none_or(|at| {
        at.parent().ty().name() != "paragraph" || at.parent().content().size() != 0
    }) {
        return Ok(None);
    }
    let mut base = 0;
    let cell = projection.blocks.iter().find_map(|block| {
        let start = base;
        base += block.node.node_size();
        (start < step.from && step.from < base)
            .then(|| omitted_cell(block, &projection.source, step.from - start))
            .flatten()
    });
    let Some(EmptyCell {
        source,
        omitted: Some(omitted),
        ..
    }) = cell
    else {
        return Ok(None);
    };
    let text: String = step.slice.content.iter().filter_map(Node::text).collect();
    if text.is_empty() {
        return Ok(None);
    }
    if !text.contains(['\r', '\n']) {
        for text in local_patch::inline_spellings(&text) {
            let mut suffix = String::new();
            if !omitted.trailing_pipe {
                suffix.push('|');
            }
            suffix.push_str(&"  |".repeat(omitted.skip));
            suffix.push(' ');
            suffix.push_str(&text);
            if omitted.trailing_pipe {
                suffix.push_str(" |");
            }
            let mut raw = projection.source.clone();
            raw.insert_str(source, &suffix);
            if let Ok(parsed) = Projection::parse(next.ty().schema(), raw)
                && &parsed.doc == next
            {
                return Ok(Some(((source..source, suffix), parsed)));
            }
        }
    }
    Err("省略的表格单元格暂不能保真写入该内容，原文未变".into())
}

pub(super) fn append_edit(
    projection: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Result<Option<(Range<usize>, String)>, String> {
    if step.structure
        || step.from != step.to
        || step.slice.open_start != 0
        || step.slice.open_end != 0
        || step.slice.content.child_count() != 1
        || projection.doc.child_count() != next.child_count()
        || projection.blocks.len() != next.child_count()
        || !projection.doc.same_markup(next)
    {
        return Ok(None);
    }
    let changed: Vec<_> = projection
        .blocks
        .iter()
        .enumerate()
        .filter(|(i, block)| block.node != *next.child(*i))
        .map(|(i, _)| i)
        .collect();
    let [index] = changed.as_slice() else {
        return Ok(None);
    };
    let block = &projection.blocks[*index];
    let old = &block.node;
    let new = next.child(*index);
    if block.opaque
        || old.ty().name() != "table"
        || !old.same_markup(new)
        || old.child_count() == 0
        || new.child_count() != old.child_count() + 1
        || (0..old.child_count()).any(|i| old.child(i) != new.child(i))
    {
        return Ok(None);
    }
    let appended = new.child(old.child_count());
    let columns = old.child(0).child_count();
    if appended.ty().name() != "tableRow"
        || columns == 0
        || appended.child_count() != columns
        || (0..columns).any(|i| {
            !cell_paragraph(appended.child(i), false)
                .is_some_and(|paragraph| paragraph.content().size() == 0)
        })
        || *step.slice.content.child(0) != *appended
    {
        return Ok(None);
    }
    let base: usize = projection.blocks[..*index]
        .iter()
        .map(|block| block.node.node_size())
        .sum();
    if step.from != base + old.node_size() - 1 {
        return Ok(None);
    }
    let Some(table) = table_source(block, &projection.source) else {
        return Err("该表格追加行暂不能保真映射，原文未变".into());
    };
    if table.columns != columns {
        return Err("表格列数与原文不一致，原文未变".into());
    }
    let end = table.rows.last().expect("table has rows").line.end;
    let mut row = String::from("|");
    for _ in 0..columns {
        row.push_str("  |");
    }
    let (at, text) = if projection.source.as_bytes().get(end) == Some(&b'\n') {
        // Retain the old row's LF identity and the original blank-line tail.
        (end + 1, format!("{row}\n"))
    } else {
        (end, format!("\n{row}"))
    };
    Ok(Some((at..at, text)))
}
