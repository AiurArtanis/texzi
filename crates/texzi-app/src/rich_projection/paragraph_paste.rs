use super::{
    Block, MarkdownFormat, Node, Projection, ReplaceStep, SourceEdit, Transaction, import_format,
    parse_options, source_mark_content,
};
use markdown::mdast;
use nsh_base::rich_editor::{state::TransactionOrigin, transform::ReplaceAroundStep};
use std::ops::Range;
use texzi_markdown::splice::{has_only_layout_between, paste_candidates};

const REFUSED: &str = "跨段粘贴暂不能保留原文写法，原文未变";

pub(super) fn edit_with_selected_blocks(
    current: &Projection,
    next: &Node,
    applied: &[Transaction],
) -> Result<Option<(SourceEdit, Projection)>, String> {
    if &current.doc == next {
        return Ok(None);
    }
    let mut steps = applied.iter().flat_map(|tr| tr.steps.iter());
    let Some(step) = steps.next().and_then(|step| step.as_any().downcast_ref()) else {
        return Ok(None);
    };
    if steps.next().is_some() {
        return Ok(None);
    }
    splice(current, next, applied, step, true)
}

/// The open paragraph edges join the original first and last paragraphs.
/// Serialize the inserted slice alone, since serializing either joined
/// paragraph could rewrite authored Markdown beyond the selected range.
pub(super) fn edit(
    current: &Projection,
    next: &Node,
    applied: &[Transaction],
    step: &ReplaceStep,
) -> Result<Option<(SourceEdit, Projection)>, String> {
    splice(current, next, applied, step, false)
}

fn splice(
    current: &Projection,
    next: &Node,
    applied: &[Transaction],
    step: &ReplaceStep,
    selected_blocks: bool,
) -> Result<Option<(SourceEdit, Projection)>, String> {
    let content = &step.slice.content;
    if step.structure
        || step.from == step.to
        || step.slice.open_start != 1
        || step.slice.open_end != 1
        || content.child_count() < 2
        || !content.first_child().is_some_and(is_paragraph)
        || !content.last_child().is_some_and(is_paragraph)
        || (0..content.child_count()).any(|i| {
            let block = content.child(i);
            !is_paragraph(block) && !is_pasted_list(block)
        })
        || !is_paste(applied)
    {
        return Ok(None);
    }
    if selected_blocks && !(0..content.child_count()).any(|i| is_pasted_list(content.child(i))) {
        return Ok(None);
    }

    let from = current.doc.resolve(step.from).map_err(|_| REFUSED)?;
    let to = current.doc.resolve(step.to).map_err(|_| REFUSED)?;
    let left = from.index(0);
    let right = to.index(0);
    if from.depth != 1
        || to.depth != 1
        || right <= left
        || !is_paragraph(from.parent())
        || !is_paragraph(to.parent())
    {
        return Ok(None);
    }
    let blocks = current.blocks.get(left..=right).ok_or(REFUSED)?;
    let [left, middle @ .., right] = blocks else {
        return Err(REFUSED.into());
    };
    // The outer endpoints are in top-level text paragraphs, so each middle
    // block is covered in full. An endpoint inside another block stays with
    // its existing editing route.
    if selected_blocks {
        // A neighboring unsupported block must not let an unverified table
        // fall through to a rewrite of the whole selection.
        for table in middle
            .iter()
            .filter(|block| block.node.ty().name() == "table")
        {
            super::table_structures::validate_whole_source_table(table, &current.source)?;
            if !is_replaceable_source_block(table, &current.source) {
                return Err(REFUSED.into());
            }
        }
        if !middle.iter().any(|block| is_interior_kind(&block.node)) {
            return Ok(None);
        }
    }
    if blocks
        .iter()
        .any(|block| block.opaque || block.frontmatter.is_some())
    {
        return Err(REFUSED.into());
    }
    // Existing handlers still own selections spanning other known structures.
    if blocks.iter().any(|block| {
        block.has_source_action()
            || !(is_paragraph(&block.node) || selected_blocks && is_interior_kind(&block.node))
    }) {
        return Ok(None);
    }
    // The rich tree cannot account for bytes that have no projected block.
    if !has_only_paragraph_source(&current.source, blocks) {
        return Err(REFUSED.into());
    }
    if selected_blocks {
        if middle.iter().any(|block| {
            !is_paragraph(&block.node)
                && block.node.ty().name() != "table"
                && !is_replaceable_source_block(block, &current.source)
        }) {
            return Ok(None);
        }
        // This path runs before the general projection's inline HTML guard.
        super::table_inline::protect_html_pairs(&current.doc, step)?;
    }

    // An inline delimiter can give one rich position two source edges. Try
    // the smallest splice first. A wider candidate may include a delimiter of
    // a fully selected run, but may never take any more visible text.
    let starts = source_edges(left, from.parent_offset);
    let ends = source_edges(right, to.parent_offset);
    let inserted = MarkdownFormat::default().serialize_fragment(content);
    verify_source_splice(current, next, &starts, &ends, &inserted)
        .map(Some)
        .ok_or_else(|| REFUSED.into())
}

fn is_paste(applied: &[Transaction]) -> bool {
    applied.iter().any(|tr| {
        tr.origin() == Some(&TransactionOrigin::Paste)
            && tr.get_meta("paste").and_then(serde_json::Value::as_bool) == Some(true)
            && tr.steps.len() == 1
    })
}

/// Splice only the incoming content at a collapsed caret. In particular the
/// two open ends of a paste are not two new list items. Paragraph-edge spaces
/// are real text in the incoming model and would be trimmed by GFM.
pub(super) fn caret_insert(
    p: &Projection,
    next: &Node,
    applied: &[Transaction],
) -> Option<(SourceEdit, Projection)> {
    let [tr] = applied else { return None };
    if !is_paste(applied) || tr.docs.first()? != &p.doc {
        return None;
    }
    let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>()?;
    if step.from != step.to || step.structure {
        return None;
    }
    let caret = p.doc.resolve(step.from).ok()?;
    if caret.depth == 0 || !is_paragraph(caret.parent()) || p.blocks.get(caret.index(0))?.opaque {
        return None;
    }
    let at = p.source_position(step.from)?;
    let content = &step.slice.content;
    let format = import_format();
    let inserted = match (step.slice.open_start, step.slice.open_end) {
        (1, 1) if content.child_count() > 1 => {
            let indent = if caret.depth == 1 {
                0
            } else {
                super::list_items::paste_column(p, &caret, at)?
            };
            let mut parts = Vec::new();
            let mut guarded = false;
            for (index, block) in content.iter().enumerate() {
                if !is_paragraph(block)
                    || block.child_count() == 0
                    || !block
                        .content()
                        .iter()
                        .all(|n| n.is_text() && n.marks().is_empty())
                {
                    return None;
                }
                let mut line = format.serialize_fragment(block.content());
                if line.contains(['\n', '\r']) {
                    return None;
                }
                if index + 1 < content.child_count() && line.ends_with(' ') {
                    let len = line.trim_end_matches(' ').len();
                    let spaces = line.len() - len;
                    line.truncate(len);
                    line.push_str(&"&#32;".repeat(spaces));
                    guarded = true;
                }
                parts.push(line);
            }
            if !guarded && indent == 0 {
                return None;
            }
            parts.join(&format!("\n\n{}", " ".repeat(indent)))
        }
        (0, 0) if content.iter().all(Node::is_text) => {
            if caret.depth == 4
                && caret.node(1).ty().name() == "table"
                && content.iter().any(|n| !n.marks().is_empty())
            {
                let text = format.serialize_fragment(content);
                if text.contains(['\n', '\r']) {
                    return None;
                }
                text
            } else if caret.depth == 1 && content.child_count() == 1 {
                let n = content.child(0);
                let url = n.text()?;
                let [mark] = n.marks() else { return None };
                if mark.ty.name() != "link"
                    || mark.attrs.get("href")?.as_str()? != url
                    || url.contains(['<', '>', '\n', '\r'])
                {
                    return None;
                }
                // Insert just the marked leaf. Re-serializing its paragraph
                // discards source-only trailing spaces and changes breaks.
                if url.contains(['(', ')']) {
                    format!("[{url}](<{}>)", super::resources::destination(url))
                } else if caret.parent().content().size() == 0 && url.contains('&') {
                    format!("<{url}>")
                } else {
                    format.serialize_fragment(content)
                }
            } else {
                return None;
            }
        }
        _ => return None,
    };
    super::table_inline::protect_html_pairs(&p.doc, step).ok()?;
    let mut raw = p.source.clone();
    raw.insert_str(at, &inserted);
    let parsed = Projection::parse_live(next, raw).ok()?;
    (&parsed.doc == next).then_some(((at..at, inserted), parsed))
}

/// The fitter moves the right paragraph's unselected inline tail into the
/// last quoted paragraph. The paste ends at gap_from, before that tail.
pub(super) fn edit_from_quote(
    current: &Projection,
    next: &Node,
    applied: &[Transaction],
    step: &ReplaceAroundStep,
) -> Result<Option<(SourceEdit, Projection)>, String> {
    if step.structure
        || step.from >= step.gap_from
        || step.gap_from >= step.gap_to
        || (step.slice.open_start, step.slice.open_end) != (2, 0)
        || step.slice.size().checked_sub(2) != Some(step.insert)
        || !is_paste(applied)
    {
        return Ok(None);
    }
    let [inserted_quote] = step.slice.content.children() else {
        return Ok(None);
    };
    let [first, list, last] = inserted_quote.content().children() else {
        return Ok(None);
    };
    if inserted_quote.ty().name() != "blockquote"
        || !is_nonempty_plain_paragraph(first)
        || !is_nonempty_plain_paragraph(last)
        || !is_pasted_list(list)
        || list.child_count() == 0
        || !list.content().children().iter().all(|item| {
            let [paragraph] = item.content().children() else {
                return false;
            };
            item.ty().name() == "listItem" && is_nonempty_plain_paragraph(paragraph)
        })
    {
        return Ok(None);
    }

    let (Ok(from), Ok(to)) = (
        current.doc.resolve(step.from),
        current.doc.resolve(step.gap_from),
    ) else {
        return Ok(None);
    };
    if from.depth != 2
        || to.depth != 1
        || !is_paragraph(from.parent())
        || !is_paragraph(to.parent())
        || from.parent_offset == 0
        || from.parent_offset >= from.parent().content().size()
        || to.index(0) != from.index(0) + 1
        || step.gap_to != to.end(1)
        || step.to != to.after(1)
    {
        return Ok(None);
    }
    let Some(blocks @ [left, right]) = current.blocks.get(from.index(0)..=to.index(0)) else {
        return Ok(None);
    };
    if blocks
        .iter()
        .any(|block| block.has_source_action() || block.frontmatter.is_some())
        || left.node.ty().name() != "blockquote"
        || !current
            .source
            .get(left.source.clone())
            .is_some_and(|raw| is_plain_source_quote(&left.node, raw))
    {
        return Ok(None);
    }
    if !has_only_paragraph_source(&current.source, blocks) {
        return Err(REFUSED.into());
    }
    let starts = left.text_map.source_positions(from.pos - from.before(1));
    if starts.len() != 1 {
        return Err(REFUSED.into());
    }
    let ends = source_edges(right, to.parent_offset);
    // Use the existing quote writer for subsequent lines. The authored
    // first-line prefix is already immediately before the splice.
    let quoted = MarkdownFormat::default().serialize_fragment(&step.slice.content);
    let inserted = quoted.strip_prefix("> ").ok_or(REFUSED)?;
    verify_source_splice(current, next, &starts, &ends, inserted)
        .map(Some)
        .ok_or_else(|| REFUSED.into())
}

fn verify_source_splice(
    current: &Projection,
    next: &Node,
    starts: &[usize],
    ends: &[usize],
    inserted: &str,
) -> Option<(SourceEdit, Projection)> {
    for (edit, raw) in paste_candidates(&current.source, starts, ends, inserted) {
        if let Ok(projected) = Projection::parse_live(next, raw)
            && &projected.doc == next
        {
            return Some((edit, projected));
        }
    }
    None
}

fn is_paragraph(node: &Node) -> bool {
    node.ty().name() == "paragraph"
}

fn is_pasted_list(node: &Node) -> bool {
    matches!(node.ty().name(), "bulletList" | "orderedList")
}

fn is_interior_kind(node: &Node) -> bool {
    matches!(node.ty().name(), "heading" | "table" | "blockquote")
        || is_replaceable_source_list(node)
}

fn is_replaceable_source_block(block: &Block, source: &str) -> bool {
    let node = &block.node;
    if is_replaceable_source_list(node) {
        return true;
    }
    let Some(raw) = source.get(block.source.clone()) else {
        return false;
    };
    match node.ty().name() {
        "heading" => {
            let raw = raw.trim_start_matches(' ');
            let after = raw.trim_start_matches('#');
            (1..=6).contains(&(raw.len() - after.len()))
                && after.starts_with([' ', '\t'])
                && node.child_count() > 0
                && has_plain_inlines(node)
        }
        "blockquote" => is_owned_source_quote(raw),
        "table" => {
            // Only an authored GFM table with its visible header and simple
            // text cells may be consumed. A cell can hide source atoms even
            // when the overall table is not opaque.
            raw.trim_start().starts_with('|')
                && block.table_header_marker(source).is_none()
                && is_plain_table(node)
        }
        _ => false,
    }
}

fn source_quote_child<'node, 'source>(
    node: &'node Node,
    raw: &'source str,
) -> Option<(&'node Node, &'source str)> {
    let [child] = node.content().children() else {
        return None;
    };
    if node.ty().name() != "blockquote" {
        return None;
    }
    Some((child, raw.strip_prefix("> ")?))
}

fn quote_paragraph_text(paragraph: &Node) -> Option<&Node> {
    let [text] = paragraph.content().children() else {
        return None;
    };
    (is_paragraph(paragraph) && text.is_text()).then_some(text)
}

// A splice starting inside a quote can leave its prefix behind. This path
// therefore accepts only the original single plain paragraph shape.
fn is_plain_source_quote(node: &Node, raw: &str) -> bool {
    if raw.contains(['\r', '\n']) {
        return false;
    }
    source_quote_child(node, raw).is_some_and(|(paragraph, source)| {
        quote_paragraph_text(paragraph).is_some_and(|text| {
            text.marks().is_empty() && !source.is_empty() && text.text() == Some(source)
        })
    })
}

// Every byte in a fully covered quote must belong to explicit quote
// syntax, a verified text unit, or a delimiter owned by the Markdown parser.
fn is_owned_source_quote(raw: &str) -> bool {
    if raw
        .as_bytes()
        .iter()
        .enumerate()
        .any(|(i, &byte)| byte == b'\r' && raw.as_bytes().get(i + 1) != Some(&b'\n'))
    {
        return false;
    }
    let Ok(ast) = import_format().parse_mdast(raw, &parse_options()) else {
        return false;
    };
    let mdast::Node::Root(root) = ast else {
        return false;
    };
    let [node @ mdast::Node::Blockquote(_)] = root.children.as_slice() else {
        return false;
    };
    let mut node = node;
    let mut start = 0;
    let mut depth = 0;
    loop {
        if !node
            .position()
            .is_some_and(|p| p.start.offset == start && p.end.offset == raw.len())
        {
            return false;
        }
        match node {
            mdast::Node::Blockquote(quote) => {
                let [child] = quote.children.as_slice() else {
                    return false;
                };
                let Some(child_span) = child.position() else {
                    return false;
                };
                if raw.get(start..child_span.start.offset) != Some("> ") {
                    return false;
                }
                start = child_span.start.offset;
                depth += 1;
                node = child;
            }
            mdast::Node::Paragraph(paragraph) => {
                let continuation = "> ".repeat(depth);
                let prefixes: Option<Vec<_>> = raw
                    .match_indices('\n')
                    .map(|(offset, _)| {
                        let at = offset + 1;
                        let prefix = at..at + continuation.len();
                        (raw.get(prefix.clone()) == Some(continuation.as_str())).then_some(prefix)
                    })
                    .collect();
                let Some(prefixes) = prefixes else {
                    return false;
                };
                let mut coverage = QuoteSource {
                    raw,
                    at: start,
                    prefixes: &prefixes,
                };
                return owns_inline_source(&mut coverage, &paragraph.children, start..raw.len())
                    && coverage.prefixes.is_empty();
            }
            _ => return false,
        }
    }
}

struct QuoteSource<'a> {
    raw: &'a str,
    at: usize,
    prefixes: &'a [Range<usize>],
}

impl QuoteSource<'_> {
    // An AST boundary or a text unit may follow an explicit continuation.
    // No other gap may be consumed, and a prefix is never part of a token.
    fn advance_to(&mut self, at: usize) -> bool {
        if self.at == at {
            return true;
        }
        let [prefix, rest @ ..] = self.prefixes else {
            return false;
        };
        if prefix.start != self.at || prefix.end != at {
            return false;
        }
        self.at = at;
        self.prefixes = rest;
        true
    }

    fn consume(&mut self, span: Range<usize>) -> bool {
        if span.is_empty()
            || !self.advance_to(span.start)
            || self
                .prefixes
                .first()
                .is_some_and(|prefix| prefix.start < span.end)
        {
            return false;
        }
        self.at = span.end;
        true
    }
}

fn owns_inline_source(
    source: &mut QuoteSource<'_>,
    children: &[mdast::Node],
    range: Range<usize>,
) -> bool {
    if children.is_empty() || !source.advance_to(range.start) {
        return false;
    }
    for child in children {
        let Some(span) = child.position() else {
            return false;
        };
        let (start, end) = (span.start.offset, span.end.offset);
        if end <= start || end > range.end || !source.advance_to(start) {
            return false;
        }
        let owned = match child {
            mdast::Node::Text(text) => owns_quote_text(source, text, start..end),
            mdast::Node::Emphasis(_) | mdast::Node::Strong(_) => {
                source_mark_content(source.raw, child).is_some_and(|(_, content, children)| {
                    source.consume(start..content.start)
                        && owns_inline_source(source, children, content.clone())
                        && source.consume(content.end..end)
                })
            }
            _ => false,
        };
        if !owned || !source.advance_to(end) {
            return false;
        }
    }
    source.advance_to(range.end)
}

fn owns_quote_text(source: &mut QuoteSource<'_>, text: &mdast::Text, span: Range<usize>) -> bool {
    if source.raw.get(span.clone()) == Some(text.value.as_str()) {
        return source.consume(span);
    }
    let Some(units) = super::text_map::text_units(text, source.raw) else {
        return false;
    };
    let mut rendered_at = 0;
    for (rendered, authored) in units {
        if rendered.start != rendered_at
            || rendered.is_empty()
            || authored.start < span.start
            || authored.end > span.end
            || !source.consume(authored)
        {
            return false;
        }
        rendered_at = rendered.end;
    }
    rendered_at == text.value.len() && source.advance_to(span.end)
}

fn is_plain_table(table: &Node) -> bool {
    table.child_count() >= 2
        && table.first_child().is_some_and(|header| {
            let columns = header.child_count();
            columns > 0
                && (0..table.child_count()).all(|index| {
                    let row = table.child(index);
                    let cell_type = if index == 0 {
                        "tableHeader"
                    } else {
                        "tableCell"
                    };
                    row.ty().name() == "tableRow"
                        && row.child_count() == columns
                        && (0..columns).all(|column| {
                            let cell = row.child(column);
                            cell.ty().name() == cell_type
                                && cell.child_count() == 1
                                && cell.first_child().is_some_and(|paragraph| {
                                    is_paragraph(paragraph) && has_plain_inlines(paragraph)
                                })
                        })
                })
        })
}

fn is_nonempty_plain_paragraph(node: &Node) -> bool {
    is_paragraph(node) && node.child_count() > 0 && has_plain_inlines(node)
}

fn has_plain_inlines(block: &Node) -> bool {
    (0..block.child_count()).all(|index| {
        let inline = block.child(index);
        inline.is_text() && inline.marks().is_empty()
    })
}

// This checks fully covered original source blocks, not the inserted slice.
// Mixed GFM runs reach here as separate blocks with their own source spans.
fn is_replaceable_source_list(node: &Node) -> bool {
    let (item_type, task) = match node.ty().name() {
        "bulletList" | "orderedList" => ("listItem", false),
        "taskList" => ("taskItem", true),
        _ => return false,
    };
    node.child_count() > 0
        && (0..node.child_count()).all(|i| {
            let item = node.child(i);
            item.ty().name() == item_type
                && (!task || item.attrs().get("checked").is_some_and(serde_json::Value::is_boolean))
                && item.first_child().is_some_and(|paragraph| {
                    is_paragraph(paragraph)
                        && paragraph.child_count() > 0
                        && (0..paragraph.child_count()).all(|i| paragraph.child(i).is_text())
                })
                // An item may have child lists after its leading paragraph.
                // Every child must meet the same original-list constraint.
                && (1..item.child_count()).all(|i| is_replaceable_source_list(item.child(i)))
        })
}

fn has_only_paragraph_source(source: &str, blocks: &[Block]) -> bool {
    has_only_layout_between(source, blocks.iter().map(|block| &block.source))
}

fn source_edges(block: &Block, offset: usize) -> Vec<usize> {
    // At a paragraph boundary the splice can own the complete markup on the
    // selected side, including delimiters prior to or after its visible text.
    if offset == 0 {
        return vec![block.source.start];
    }
    if offset == block.node.content().size() {
        return vec![block.source.end];
    }
    block.text_map.source_positions(offset + 1)
}

#[cfg(test)]
mod tests {
    use nsh_base::rich_editor::model::Fragment;

    use super::super::manager;
    use super::{
        Projection, has_only_paragraph_source, is_plain_source_quote, is_replaceable_source_block,
        is_replaceable_source_list,
    };

    #[test]
    fn paragraph_chain_rejects_unmapped_bytes_in_each_gap() {
        let editor = manager();
        let projection = Projection::parse(editor.schema(), "X\n\nM\n\nY".into()).unwrap();
        assert_eq!(projection.blocks.len(), 3);
        assert!(has_only_paragraph_source(
            &projection.source,
            &projection.blocks
        ));
        for gap in [2..3, 5..6] {
            let mut source = projection.source.clone();
            source.replace_range(gap, "!");
            assert!(!has_only_paragraph_source(&source, &projection.blocks));
        }
    }

    #[test]
    fn replaceable_source_tasks_require_a_boolean_checkbox() {
        let editor = manager();
        let schema = editor.schema();
        let projection = Projection::parse(schema, "- [ ] Task\n- [x] Done".into()).unwrap();
        let list = &projection.blocks[0].node;
        assert!(is_replaceable_source_list(list));

        let task = list.child(0);
        let mut attrs = task.attrs().clone();
        attrs.insert("checked".into(), serde_json::Value::String("false".into()));
        let malformed = schema
            .node("taskItem", Some(attrs), task.content().clone(), vec![])
            .unwrap();
        let list = schema
            .node("taskList", None, Fragment::from(vec![malformed]), vec![])
            .unwrap();
        assert!(!is_replaceable_source_list(&list));
    }

    #[test]
    fn source_block_splices_require_the_authored_shape() {
        assert!(!super::is_owned_source_quote("> __Middle__ <!-- KEEP -->"));
        assert!(!super::is_owned_source_quote(
            "> First\n> <!-- KEEP -->\n> second"
        ));
        let editor = manager();
        for (source, node_type, eligible) in [
            ("## Middle", "heading", true),
            ("Middle\n------", "heading", false),
            ("> Middle", "blockquote", true),
            ("> > Middle", "blockquote", true),
            ("> > __Middle__", "blockquote", true),
            ("> Middle\n> continued", "blockquote", true),
            ("> Middle\r\n> continued", "blockquote", true),
            ("> First\n> _second_", "blockquote", true),
            ("> **First**\n> second", "blockquote", true),
            ("> > __First__\r\n> > _second_", "blockquote", true),
            ("> > First\n> > second", "blockquote", true),
            ("> First\nsecond", "blockquote", false),
            ("> > First\n> second", "blockquote", false),
            ("> paragraph\n>\n> separate", "blockquote", false),
            ("> __Middle__", "blockquote", true),
            ("> **Middle**", "blockquote", true),
            ("> _Middle_", "blockquote", true),
            ("> *Middle*", "blockquote", true),
            ("> before __Middle__ after", "blockquote", true),
            ("> _before __Middle__ after_", "blockquote", true),
            ("> __A &amp; B__", "blockquote", true),
            (r"> A \* B", "blockquote", true),
            ("> &NotEqualTilde;", "blockquote", true),
            ("> **A**B", "blockquote", true),
            ("> [Middle](https://example.invalid)", "blockquote", false),
            ("> &amp;", "blockquote", true),
            ("| H |\n| --- |\n| V |", "table", true),
            ("| H |\n| --- |\n| <span>KEEP</span> |", "table", false),
            (
                "<!-- texzi:table-no-header -->\n| H |\n| --- |\n| V |",
                "table",
                false,
            ),
        ] {
            let projection = Projection::parse(editor.schema(), source.into()).unwrap();
            let [block] = projection.blocks.as_slice() else {
                panic!("expected one projected block for {source:?}");
            };
            assert_eq!(block.node.ty().name(), node_type, "{source:?}");
            if node_type == "blockquote" {
                assert_eq!(
                    is_plain_source_quote(&block.node, source),
                    source == "> Middle"
                );
            }
            if source.starts_with("<!-- texzi:table-no-header -->") {
                assert!(block.table_header_marker(&projection.source).is_some());
                assert_eq!(block.node.child(0).child(0).ty().name(), "tableCell");
            }
            assert_eq!(
                is_replaceable_source_block(block, &projection.source),
                eligible,
                "{source:?}"
            );
        }
    }
}
