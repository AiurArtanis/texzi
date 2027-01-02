//! Exact source seams for a plain GFM table's appended empty row.
use super::{Block, Projection, SourceEdit, local_patch, table_structures::SourceRow};
use markdown::mdast;
use nsh_base::rich_editor::{model::Node, transform::ReplaceStep};
use std::{
    borrow::Cow,
    ops::Range,
    sync::{Arc, OnceLock},
};

#[cfg(test)]
thread_local! {
    pub(super) static TABLE_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static APPEND_DIFFS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn parse_table_input(raw: &str) -> Option<mdast::Node> {
    #[cfg(test)]
    TABLE_PARSES.set(TABLE_PARSES.get() + 1);
    let mut ast = super::parse_import_gfm(raw).ok()?;
    super::keep_shown_cells(&mut ast);
    Some(ast)
}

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
    let ast = parse_table_input(raw)?;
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

#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub(super) struct EmptyCell {
    rich: usize,
    source: usize,
    omitted: Option<OmittedCell>,
}

#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Debug, PartialEq))]
struct OmittedCell {
    skip: usize,
    trailing_pipe: bool,
}

pub(super) fn empty_positions<'a>(
    block: &'a Block,
    source: &'a str,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    empty_cells(block, source)
        .filter(|cell| cell.omitted.is_none())
        .map(|cell| (cell.rich, cell.source))
}

pub(super) fn implicit_boundary(block: &Block, source: &str, rich: usize) -> Option<usize> {
    Some(omitted_cell(block, source, rich)?.source)
}

fn omitted_cell(block: &Block, source: &str, rich: usize) -> Option<EmptyCell> {
    empty_cells(block, source).find(|cell| cell.rich == rich && cell.omitted.is_some())
}

fn empty_cells<'a>(block: &'a Block, source: &'a str) -> impl Iterator<Item = EmptyCell> + 'a {
    let span = &block.source;
    let (cells, base): (Cow<'_, [EmptyCell]>, usize) =
        if block.opaque || block.node.is_textblock() || block.node.is_leaf() {
            (Cow::Borrowed(&[]), 0)
        } else if source.get(span.clone()).is_some()
            && (span.start == 0 || source.as_bytes()[span.start - 1] == b'\n')
            && (span.end == source.len() || source.as_bytes()[span.end] == b'\n')
        {
            // A cloned Block can move without changing its bytes or rich node.
            // bind_rows checks physical row prefixes and trailing padding; only
            // complete lines make those inputs independent of the neighbours.
            let cached = block.table_cells.get_or_init(|| {
                let mut cells = collect_empty_cells(block, source);
                for cell in &mut cells {
                    cell.source -= span.start;
                }
                cells.into()
            });
            (Cow::Borrowed(cached.as_ref()), span.start)
        } else {
            (Cow::Owned(collect_empty_cells(block, source)), 0)
        };
    (0..cells.len()).map(move |index| {
        let mut cell = cells[index];
        cell.source += base;
        cell
    })
}

/// The empty cells of a block after the positions in `old` were replaced by
/// `added` new ones, which have positions of their own.
pub(super) fn moved_cells(
    block: &Block,
    source: &str,
    old: &Range<usize>,
    added: usize,
) -> OnceLock<Arc<[EmptyCell]>> {
    let cells = empty_cells(block, source)
        .filter(|cell| !(old.start..=old.end).contains(&cell.rich))
        .map(|mut cell| {
            if cell.rich > old.end {
                cell.rich = cell.rich - old.len() + added;
            }
            cell.source -= block.source.start;
            cell
        })
        .collect::<Vec<_>>();
    OnceLock::from(Arc::from(cells))
}

/// The empty cells of a table after one of its rows was read again, if those
/// of the others are known. All places count from the start of the table.
/// `read` is a table of the new row alone, with where that begins in it.
pub(super) fn with_row(
    block: &Block,
    (old, new): (Range<usize>, usize),
    (line, bytes): (Range<usize>, usize),
    read: (&Block, &str, usize, usize),
) -> OnceLock<Arc<[EmptyCell]>> {
    let Some(known) = block.table_cells.get() else {
        return OnceLock::new();
    };
    let (row, text, rich, start) = read;
    let above = known.iter().filter(|cell| cell.rich < old.start).copied();
    let own = empty_cells(row, text)
        .filter(|cell| cell.rich >= rich)
        .map(|cell| EmptyCell {
            rich: cell.rich - rich + old.start,
            source: cell.source - start + line.start,
            ..cell
        });
    let below = known.iter().filter(|cell| cell.rich >= old.end);
    let below = below.map(|cell| EmptyCell {
        rich: cell.rich - old.len() + new,
        source: cell.source - line.len() + bytes,
        ..*cell
    });
    OnceLock::from(above.chain(own).chain(below).collect::<Arc<[_]>>())
}

fn collect_empty_cells(block: &Block, source: &str) -> Vec<EmptyCell> {
    // Without an empty paragraph there is no such cell, and nothing to read.
    let mut empty = false;
    block.node.descendants(&mut |node, _, _, _| {
        empty |= node.ty().name() == "paragraph" && node.content().size() == 0;
        !empty
    });
    if !empty {
        return Vec::new();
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
    let Some(ast) = parse_table_input(raw) else {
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
            if let Ok(parsed) = Projection::parse_live(next, raw)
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
        // Only the appended row itself can equal the slice checked below.
        // Ordinary typing must not diff every top-level block to find that out.
        || step.slice.content.child(0).ty().name() != "tableRow"
        || projection.doc.child_count() != next.child_count()
        || projection.blocks.len() != next.child_count()
        || !projection.doc.same_markup(next)
    {
        return Ok(None);
    }
    #[cfg(test)]
    APPEND_DIFFS.set(APPEND_DIFFS.get() + 1);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table_controls::cell_position;
    use nsh_base::rich_editor::state::{EditorState, EditorStateConfig, TransactionOrigin};
    use std::sync::Arc;

    fn insert(p: &Projection, pos: usize, text: &str) -> (Vec<SourceEdit>, Projection) {
        let state = EditorState::create(
            EditorStateConfig::new(p.doc.ty().schema().clone()).doc(p.doc.clone()),
        )
        .unwrap();
        let mut tr = state.tr();
        tr.insert_text(text, Some(pos), Some(pos));
        tr.set_origin(TransactionOrigin::Input);
        let (next, applied) = state.apply_transaction(tr).unwrap();
        let (edits, verified) = p
            .transaction_edits_with_projection(next.doc(), &applied)
            .unwrap();
        (edits, verified.unwrap())
    }

    #[test]
    fn explicit_and_omitted_seams_follow_the_same_table_through_a_prefix_edit() {
        let raw = "Lead text\n\n| A | B | C |\n| --- | --- | --- |\n| x |  | z |\n| y |\n\nTail";
        let manager = super::super::manager();
        let p = Projection::parse(manager.schema(), raw.into()).unwrap();
        let check = |p: &Projection| {
            let explicit = p.source.find("|  | z").unwrap() + 2;
            let tail = p.source.find("| y |").unwrap() + "| y |".len();
            let rich_explicit = cell_position(&p.doc, 1, 1, 1).unwrap();
            let rich_omitted = cell_position(&p.doc, 1, 2, 2).unwrap();
            assert_eq!(p.rich_position(explicit), Some(rich_explicit));
            assert_eq!(p.source_position(rich_explicit), Some(explicit));
            assert_eq!(p.implicit_table_boundary(rich_omitted), Some(tail));
            (rich_omitted, tail)
        };
        TABLE_PARSES.set(0);
        check(&p);
        check(&p);
        assert_eq!(TABLE_PARSES.get(), 1);

        APPEND_DIFFS.set(0);
        let (edits, moved) = insert(&p, p.rich_position(2).unwrap(), "more");
        assert_eq!(APPEND_DIFFS.get(), 0, "typing before a table");
        assert_eq!(edits, [(2..2, "more".to_owned())]);
        assert_eq!(moved.source, raw.replacen("Lead", "Lemoread", 1));
        let (rich, tail) = check(&moved);
        assert!(Arc::ptr_eq(
            p.blocks[1].table_cells.get().unwrap(),
            moved.blocks[1].table_cells.get().unwrap(),
        ));
        assert_eq!(TABLE_PARSES.get(), 1, "shifted lookups use the first parse");

        let full = Projection::parse(manager.schema(), moved.source.clone()).unwrap();
        assert_eq!(check(&full), (rich, tail));
        assert_eq!(TABLE_PARSES.get(), 2, "a fresh block parses independently");
        let (edits, filled) = insert(&moved, rich, "Note");
        assert_eq!(APPEND_DIFFS.get(), 0, "typing inside a table");
        assert_eq!(edits, [(tail..tail, "  | Note |".to_owned())]);
        assert_eq!(
            filled.source,
            moved.source.replacen("| y |", "| y |  | Note |", 1)
        );
        assert_eq!(
            filled.doc,
            Projection::parse(manager.schema(), filled.source.clone())
                .unwrap()
                .doc
        );
    }

    #[test]
    fn headerless_and_nested_cells_keep_their_physical_row_witnesses() {
        let manager = super::super::manager();
        for (raw, hidden_header) in [
            (
                "<!-- texzi:table-no-header -->\n|  | H |\n| --- | --- |\n| a | b |",
                true,
            ),
            ("> |  | H |\n> | --- | --- |\n> | a | b |", false),
        ] {
            let p = Projection::parse(manager.schema(), raw.into()).unwrap();
            let [block] = p.blocks.as_slice() else {
                panic!("expected one table or blockquote")
            };
            let table = if hidden_header {
                &block.node
            } else {
                block.node.child(0)
            };
            assert_eq!(
                table.child(0).child(0).ty().name(),
                if hidden_header {
                    "tableCell"
                } else {
                    "tableHeader"
                }
            );
            let at = raw.find("|  | H").unwrap() + 2;
            TABLE_PARSES.set(0);
            let cells = empty_positions(block, raw).collect::<Vec<_>>();
            assert_eq!(cells.len(), 1);
            let rich = cells[0].0;
            assert_eq!(cells[0].1, at);
            assert_eq!(p.rich_position(at), Some(rich));
            assert_eq!(p.source_position(rich), Some(at));
            assert_eq!(TABLE_PARSES.get(), 1);

            // Same Block bytes, but its last row now has a non-padding suffix
            // on the same physical line. A warmed result cannot justify it.
            let changed_line = format!("{raw} trailing");
            assert!(empty_positions(block, &changed_line).next().is_none());
            assert_eq!(TABLE_PARSES.get(), 2);
            assert_eq!(empty_positions(block, raw).next(), Some((rich, at)));
            assert_eq!(TABLE_PARSES.get(), 2);
        }
    }
}
