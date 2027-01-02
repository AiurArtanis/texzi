//! Project a complete, rectangular GFM table from the parser-owned AST.
//! No text below is split or reinterpreted. A cell is admissible only if
//! its text is verbatim and its marks need no attribute or dialect handling.
use super::{Fragment, Node, Schema, import_format, mdast};
use nsh_base::rich_editor::{model::Attrs, tables::table_node_types};

/// The normal reader consumes the isolated block without surrounding context.
/// Reuse the outer parser's interpretation only when it saw this very block
/// alone and neither math, references, escapes nor HTML can change that input.
pub(super) fn from_ast(schema: &Schema, ast: &mdast::Node, source: &str) -> Option<Node> {
    let mdast::Node::Table(table) = ast else {
        return None;
    };
    let pos = table.position.as_ref()?;
    let width = table.align.len();
    let raw = source.get(..pos.end.offset)?;
    if pos.start.offset != 0
        || !matches!(source.get(pos.end.offset..)?, "" | "\n")
        || !raw.starts_with('|')
        || !raw.ends_with('|')
        || raw.contains(['\r', '$', '[', '<', '\\', '&', '`', '~'])
        || width == 0
        || table.align.iter().any(|a| *a != mdast::AlignKind::None)
    {
        return None;
    }

    let types = table_node_types(schema)?;
    let names = import_format().names;
    let mut rows = Vec::with_capacity(table.children.len());
    for (i, row) in table.children.iter().enumerate() {
        let mdast::Node::TableRow(row) = row else {
            return None;
        };
        // A row that goes on behind its last cell has more cells than the view
        // shows. The reader owns that.
        let ends = |pos: Option<&markdown::unist::Position>| pos.map(|p| p.end.offset);
        if row.children.len() != width
            || ends(row.position.as_ref())
                != ends(row.children.last().and_then(mdast::Node::position))
        {
            return None;
        }
        let ty = if i == 0 {
            &types.header_cell
        } else {
            &types.cell
        };
        let mut cells = Vec::with_capacity(width);
        for cell in &row.children {
            let mdast::Node::TableCell(cell) = cell else {
                return None;
            };
            let mut inline = Vec::with_capacity(cell.children.len());
            for child in &cell.children {
                let (leaf, mark) = match child {
                    mdast::Node::Text(_) => (child, None),
                    mdast::Node::Strong(s) => (only(&s.children)?, Some(&names.strong)),
                    mdast::Node::Emphasis(e) => (only(&e.children)?, Some(&names.emphasis)),
                    _ => return None,
                };
                let mdast::Node::Text(text) = leaf else {
                    return None;
                };
                let span = text.position.as_ref()?;
                if text.value.is_empty()
                    || raw.get(span.start.offset..span.end.offset)? != text.value
                {
                    return None;
                }
                let marks = match mark {
                    Some(name) => vec![schema.mark(name, Some(Attrs::new())).ok()?],
                    None => Vec::new(),
                };
                inline.push(schema.text(&text.value, marks));
            }
            let paragraph = schema
                .node(
                    &names.paragraph,
                    Some(Attrs::new()),
                    Fragment::from(inline),
                    vec![],
                )
                .ok()?;
            cells.push(
                ty.create(None, Fragment::from(vec![paragraph]), vec![])
                    .ok()?,
            );
        }
        rows.push(types.row.create(None, Fragment::from(cells), vec![]).ok()?);
    }
    let table = types
        .table
        .create(None, Fragment::from(rows), vec![])
        .ok()?;
    let doc = schema
        .node(
            schema.top_node_type().name(),
            Some(Attrs::new()),
            Fragment::from(vec![table]),
            vec![],
        )
        .ok()?;
    doc.check().ok()?;
    Some(doc)
}

fn only(nodes: &[mdast::Node]) -> Option<&mdast::Node> {
    let [one] = nodes else { return None };
    Some(one)
}
