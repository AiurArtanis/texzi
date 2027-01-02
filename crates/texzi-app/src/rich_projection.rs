//! Source-preserving first rich projection. Source bytes remain authoritative.
use markdown::{ParseOptions, mdast};
use nsh_base::rich_editor::{
    extensions::{ExtensionManager, kit},
    formats::{DocFormat, MarkdownFormat},
    model::{Fragment, Node, Schema},
    state::{GapCursor, Selection, Transaction},
    transform::{ReplaceAroundStep, ReplaceStep},
};
use serde_json::json;
use std::{
    cell::OnceCell,
    ops::Range,
    sync::{Arc, OnceLock},
};
use unicode_segmentation::UnicodeSegmentation;

#[cfg(test)]
mod authored_gap_tests;
mod block_deletion;
mod block_handles;
mod block_links;
mod block_styles;
mod code_actions;
mod comparison;
pub(crate) use comparison::comparison_text;
mod copy_markdown;
#[cfg(test)]
mod core_contract_tests;
#[cfg(test)]
mod dependency_invalidation_tests;
pub(crate) mod equations;
mod fenced_input;
pub(crate) mod focus;
mod folded_edits;
pub(crate) mod footnotes;
mod frontmatter;
mod heading_gaps;
mod heading_import;
mod heading_spaces;
mod identity;
mod input_markers;
mod quote_edges;
pub(crate) use heading_spaces::GeneratedSpaces;
pub(crate) mod image_width;
mod list_items;
pub(crate) mod local_parse;
mod local_patch;
#[path = "markdown_wiki.rs"]
pub(crate) mod markdown_wiki;
mod paragraph_paste;
mod plain_insert;
mod references;
mod resources;
mod selected_blocks;
mod sidebar_positions;
#[cfg(test)]
mod source_action_tests;
pub(crate) mod table_alignment;
pub(crate) mod table_clear;
mod table_header;
mod table_import;
mod table_inline;
pub(crate) mod table_matrix;
mod table_rows;
mod table_structures;
mod tags;
mod terminal_break;
pub(crate) use terminal_break::PendingBreak;
mod text_breaks;
mod text_map;
mod underline;
pub(crate) mod wiki_images;
mod wiki_projection;
pub(crate) mod wiki_transfer;

pub(crate) use frontmatter::{FRONTMATTER_NODE, FrontmatterField, FrontmatterValue};
pub use resources::{ResourceKind, ResourceTarget, ResourceValues};

pub fn manager() -> ExtensionManager {
    ExtensionManager::with_core(vec![
        kit::starter_kit().configure(
            json!({"history":false,"trailingNode":false,"typography":false,"code":false,
                "codeBlock":{"enableTabIndentation":true,"tabSize":4,"exitOnTripleEnter":false}}),
        ),
        // Keep the kit's commands and rules. A caret freshly resolved at
        // the closing delimiter continues in prose, just as after typing it.
        kit::code().with_mark_spec(|_| {
            let mut spec = nsh_base::rich_editor::extensions::starter::marks::code().1;
            spec.inclusive = false;
            spec
        }),
        kit::table_kit().configure(json!({"table": {"allowTableNodeSelection": true}})),
        frontmatter::extension(),
        table_inline::extension(),
        equations::extension(),
        table_inline::note_extension(),
        wiki_images::extension(),
        wiki_projection::extension(),
    ])
    .expect("fixed rich schema")
}

type ListItemOffsetCache = OnceLock<Arc<Option<Vec<usize>>>>;

#[derive(Clone)]
pub struct Block {
    pub source: Range<usize>,
    pub node: Node,
    pub opaque: bool,
    pub(crate) frontmatter: Option<frontmatter::Properties>,
    text_map: text_map::TextMap,
    // Once read, clones share source-relative offsets for the same list bytes.
    list_item_offsets: ListItemOffsetCache,
    list_empty_offsets: Option<Arc<[(usize, usize)]>>,
    table_cells: OnceLock<Arc<[table_rows::EmptyCell]>>,
    links: block_links::Cache,
}
impl Block {
    pub(crate) fn unique_text_source(&self, relative: usize) -> Option<usize> {
        let positions = self.text_map.source_positions(relative);
        let [byte] = positions.as_slice() else {
            return None;
        };
        Some(*byte)
    }

    pub(crate) fn list_item_offsets(
        &self,
        source: &str,
        parse: impl FnOnce(&str) -> Option<Vec<usize>>,
    ) -> Option<&[usize]> {
        self.list_item_offsets
            .get_or_init(|| Arc::new(source.get(self.source.clone()).and_then(parse)))
            .as_ref()
            .as_deref()
    }

    /// Preserve whole-block source selection/deletion for a display equation
    /// even though its owned LaTeX field can now be edited in rich mode.
    pub(crate) fn has_source_action(&self) -> bool {
        self.opaque
            || self.node.ty().name() == "paragraph"
                && self.node.child_count() == 1
                && self.node.child(0).ty().name() == equations::NODE
                && self
                    .node
                    .child(0)
                    .attrs()
                    .get("display")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
    }
    fn table_source_span(&self, source: &str) -> Range<usize> {
        let start = self
            .table_header_marker(source)
            .map_or(self.source.start, |marker| marker.end);
        start..self.source.end
    }

    fn table_header_marker(&self, source: &str) -> Option<Range<usize>> {
        if self.opaque || self.node.ty().name() != "table" {
            return None;
        }
        let len = table_header::prefix_len(source.get(self.source.clone())?)?;
        Some(self.source.start..self.source.start + len)
    }
}
pub struct Projection {
    pub source: String,
    pub doc: Node,
    pub blocks: Vec<Block>,
    // Set only by a complete raw-block scan, or inherited by an exact
    // paragraph edit that preserves every block's opaque flag.
    pub(crate) opaque_free: OnceCell<()>,
    // Only physical line numbers, by paragraph ordinal. Never retain old
    // projections, source bytes, model positions or a view's selection.
    pub(crate) paragraph_lines: OnceCell<Arc<[u32]>>,
    handle_siblings: block_handles::HandleSiblings,
    footnote_index: OnceCell<texzi_markdown::references::FootnoteIndex>,
    resources: OnceCell<Result<Vec<ResourceTarget>, String>>,
    authored_resources: OnceCell<Result<resources::AuthoredResources, String>>,
    link_names: block_links::LinkNames,
    pub(crate) generated_spaces: GeneratedSpaces,
    pub(crate) literal_footnotes: Vec<usize>,
    // Only while verifying a transaction which still contains note atoms
    // after their definition disappeared. Never part of published state.
    pub(crate) unbound_atoms: Vec<usize>,
    pub(crate) pending_break: Option<PendingBreak>,
    // The one place whose display is its own source, with what it replaced.
    focus: Option<Box<focus::Focus>>,
    pub(crate) opened: focus::Opened,
    identities: identity::Identities,
}
pub(crate) use resources::new_image_source;

// Only an entire top-level node can be a source action. These are cumulative
// model sizes, not authored byte ranges (which may include empty paragraphs).
// At an exact boundary keep looking: the node on its right owns the start.
fn source_action_target<'a>(
    blocks: impl Iterator<Item = &'a Block>,
    range: Range<usize>,
) -> Option<(usize, &'a Block)> {
    if range.is_empty() {
        return None;
    }
    let mut base: usize = 0;
    for (index, block) in blocks.enumerate() {
        let end = base.checked_add(block.node.node_size())?;
        if end > range.start {
            return (base == range.start
                && end == range.end
                && block.has_source_action()
                && block.frontmatter.is_none())
            .then_some((index, block));
        }
        base = end;
    }
    None
}

pub(crate) fn headerless_table_marker() -> &'static str {
    table_header::MARKER
}
use texzi_markdown::{
    change::SourceEdit,
    edit::{
        blank_rows,
        tree::{line_end, line_start},
    },
};
fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn parse_options() -> ParseOptions {
    let mut options = ParseOptions::gfm();
    options.empty_child_marker = true;
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    options
}

fn import_format() -> MarkdownFormat {
    MarkdownFormat::default().keep_bare_web_urls_as_text()
}

/// GFM shows no more cells in a row than the header has. The rest of the row
/// stays in the source, without a place in the view.
fn keep_shown_cells(node: &mut mdast::Node) {
    if let mdast::Node::Table(table) = node {
        let header = table.children.first().and_then(mdast::Node::children);
        let columns = header.map_or(0, Vec::len);
        for row in &mut table.children {
            if let Some(cells) = row.children_mut() {
                cells.truncate(columns);
            }
        }
    } else if let Some(children) = node.children_mut() {
        children.iter_mut().for_each(keep_shown_cells);
    }
}

fn parse_import_gfm(input: &str) -> Result<mdast::Node, markdown::message::Message> {
    let mut options = ParseOptions::gfm();
    options.empty_child_marker = true;
    import_format().parse_mdast(input, &options)
}

fn paragraph_mark_edges(raw: &str, range: Range<usize>) -> Option<(String, String)> {
    let ast = import_format().parse_mdast(raw, &parse_options()).ok()?;
    let [mdast::Node::Paragraph(paragraph)] = ast.children()?.as_slice() else {
        return None;
    };
    let mut children = paragraph.children.as_slice();
    let mut markers = Vec::new();
    loop {
        let child = children.iter().find(|child| {
            child
                .position()
                .is_some_and(|span| span.start.offset < range.start && range.end < span.end.offset)
        })?;
        if matches!(child, mdast::Node::Text(_)) {
            break;
        }
        let (marker, _, marked_children) = source_mark_content(raw, child)?;
        children = marked_children;
        markers.push(marker);
    }
    (!markers.is_empty()).then(|| {
        let close = markers.iter().rev().copied().collect::<String>();
        (close, markers.concat())
    })
}

fn paragraph_mark_separator(raw: &str, byte: usize) -> Option<String> {
    let (close, open) = paragraph_mark_edges(raw, byte..byte)?;
    Some(format!("{close}\n\n{open}"))
}

fn source_mark_content<'source, 'ast>(
    raw: &'source str,
    node: &'ast mdast::Node,
) -> Option<(&'source str, Range<usize>, &'ast [mdast::Node])> {
    let allowed = match node {
        mdast::Node::Emphasis(_) => ["*", "_"],
        mdast::Node::Strong(_) => ["**", "__"],
        _ => return None,
    };
    let span = node.position()?;
    let children = node.children()?;
    let first = children.first()?.position()?;
    let last = children.last()?.position()?;
    let marker = raw.get(span.start.offset..first.start.offset)?;
    if !allowed.contains(&marker) || raw.get(last.end.offset..span.end.offset)? != marker {
        return None;
    }
    Some((marker, first.start.offset..last.end.offset, children))
}

fn list_content_end(node: &mdast::Node, source: &str) -> Option<usize> {
    match node {
        mdast::Node::List(list) => list
            .children
            .last()
            .and_then(|n| list_content_end(n, source)),
        mdast::Node::ListItem(item) => {
            if let Some(last) = item.children.last()
                && !matches!(last, mdast::Node::Paragraph(p) if p.children.is_empty())
            {
                return list_content_end(last, source);
            }
            // An empty item has syntax but no content child. Its complete
            // first-line prefix, including trailing spaces, remains source.
            let start = item.position.as_ref()?.start.offset;
            Some(
                start
                    + source
                        .get(start..)?
                        .find(['\r', '\n'])
                        .unwrap_or(source.len() - start),
            )
        }
        _ => node.position().map(|p| p.end.offset),
    }
}
fn root(schema: &Schema, nodes: Vec<Node>) -> Result<Node, String> {
    schema
        .node("doc", None, Fragment::from(nodes), vec![])
        .map_err(message)
}
impl Projection {
    /// The raw-block edit gate may admit this explicit resource form only
    /// after its AST target, values and complete resulting tree were checked.
    pub fn verified_resource_transaction(
        &self,
        next: &Node,
        applied: &[Transaction],
    ) -> Result<bool, String> {
        Ok(resources::transaction_edits(self, next, applied)?.is_some())
    }
    pub(crate) fn supports_table_header_edit(&self, block: usize) -> bool {
        self.blocks.get(block).is_some_and(|block| {
            !block.opaque
                && block.node.ty().name() == "table"
                && table_structures::has_exact_rows(block, &self.source)
        })
    }

    pub(crate) fn table_dimensions_supported(
        &self,
        table_position: usize,
        row: usize,
    ) -> Result<bool, String> {
        table_structures::dimensions_supported(self, table_position, row)
    }

    pub fn verified_table_transaction(
        &self,
        next: &Node,
        applied: &[Transaction],
    ) -> Result<bool, String> {
        Ok(table_structures::transaction_edits(self, next, applied)?.is_some())
    }
    /// Replacing the selected visible label keeps its existing resource. The
    /// upstream non-inclusive link mark deliberately does not extend at a
    /// cursor, but its generic marks_across also drops a whole selected label.
    /// Restore it only for a nonempty, text-only replacement wholly inside one
    /// identical link. Explicit unlink/format steps never enter this path.
    pub fn inherit_replacement_link(&self, tr: &mut Transaction) -> Result<(), String> {
        if tr.steps.len() != 1 || tr.docs.first() != Some(&self.doc) {
            return Ok(());
        }
        let Some(step) = tr.steps[0].as_any().downcast_ref::<ReplaceStep>() else {
            return Ok(());
        };
        if step.structure
            || step.from >= step.to
            || step.slice.open_start != 0
            || step.slice.open_end != 0
            || step.slice.content.child_count() == 0
            || !(0..step.slice.content.child_count()).all(|i| {
                step.slice.content.child(i).is_text()
                    && !step
                        .slice
                        .content
                        .child(i)
                        .marks()
                        .iter()
                        .any(|m| m.ty.name() == "link")
            })
        {
            return Ok(());
        }
        let (from, to, length) = (step.from, step.to, step.slice.content.size());
        let mut mark = None;
        let mut valid = true;
        self.doc.nodes_between(from, to, &mut |node, _, _, _| {
            if node.is_text() {
                let link = node.marks().iter().find(|m| m.ty.name() == "link");
                match (&mark, link) {
                    (None, Some(link)) => mark = Some(link.clone()),
                    (Some(old), Some(link)) if old == link => {}
                    _ => valid = false,
                }
            } else if node.is_leaf() {
                valid = false;
            }
            true
        });
        if valid && let Some(mark) = mark {
            tr.add_mark(from, from + length, mark).map_err(message)?;
        }
        Ok(())
    }
    pub fn rich_position(&self, byte: usize) -> Option<usize> {
        let mut base = 0;
        for block in &self.blocks {
            if let Some(found) = block.text_map.rich_position(byte) {
                return Some(base + found);
            }
            if (block.source.start..=block.source.end).contains(&byte)
                && let Some((pos, _)) = list_items::empty_positions(block)
                    .chain(table_rows::empty_positions(block, &self.source))
                    .find(|(_, at)| *at == byte)
            {
                return Some(base + pos);
            }
            if block.node.content().size() == 0 && Some(byte) == empty_position(block, &self.source)
            {
                return Some(base + 1);
            }
            base += block.node.node_size();
        }
        None
    }
    /// Whether a range has a complete raw block, and more than that.
    pub(crate) fn takes_raw_block(&self, range: &Range<usize>) -> bool {
        // Typed text takes nothing.
        !range.is_empty()
            && self.blocks.iter().any(|block| {
                block.opaque
                    && range.start <= block.source.start
                    && block.source.end <= range.end
                    && block.source != *range
            })
    }

    /// Whether a source range touches a block or text at these positions.
    pub(crate) fn reaches(&self, range: &Range<usize>, positions: &[Range<usize>]) -> bool {
        if positions.is_empty() {
            return false;
        }
        let touches =
            |source: &Range<usize>| source.start <= range.end && range.start <= source.end;
        let mut base = 0;
        self.blocks.iter().any(|block| {
            let start = base;
            base += block.node.node_size();
            if block.source.is_empty() || !touches(&block.source) {
                return false;
            }
            let inside = |rich: &Range<usize>| {
                positions
                    .iter()
                    .any(|r| r.start <= rich.start && rich.end <= r.end)
            };
            let empties = block.list_empty_offsets.as_deref().unwrap_or_default();
            inside(&(start..base))
                || block.text_map.units.iter().any(|unit| {
                    touches(&unit.source)
                        && inside(&(start + unit.rich.start..start + unit.rich.end))
                })
                || empties.iter().any(|&(rich, byte)| {
                    let at = block.source.start + byte;
                    touches(&(at..at)) && inside(&(start + rich..start + rich))
                })
        })
    }

    /// Syntax delimiters and expanded entities may have no exact visible
    /// boundary. A mode switch stays in the same source block, choosing its
    /// closest editable text boundary without changing any document bytes.
    pub fn nearest_rich_position(&self, byte: usize) -> Option<usize> {
        if let Some(exact) = self.rich_position(byte) {
            return Some(exact);
        }
        // Text on the same line, or in the same cell, however long the markup
        // is that stands between.
        let near = |block: &Block| {
            let line = line_start(&self.source, byte)..line_end(&self.source, byte);
            if block.node.ty().name() != "table" {
                return line.start..=line.end;
            }
            let bar = |at: usize| {
                let bytes = self.source.as_bytes();
                let slashes = bytes[..at].iter().rev().take_while(|&&b| b == b'\\');
                bytes[at] == b'|' && slashes.count() % 2 == 0
            };
            let start = (line.start..byte).rev().find(|&at| bar(at));
            let end = (byte..line.end).find(|&at| bar(at));
            start.map_or(line.start, |at| at + 1)..=end.unwrap_or(line.end)
        };
        let mut base = 0;
        for block in &self.blocks {
            if byte >= block.source.start && byte <= block.source.end {
                let near = near(block);
                let nearest = block
                    .text_map
                    .units
                    .endpoints()
                    .chain(
                        list_items::empty_positions(block)
                            .chain(table_rows::empty_positions(block, &self.source))
                            .map(|(pos, byte)| (byte, pos)),
                    )
                    .min_by_key(|(at, _)| (!near.contains(at), at.abs_diff(byte)));
                return nearest
                    .map(|(_, pos)| base + pos)
                    .or_else(|| (block.node.is_textblock()).then_some(base + 1));
            }
            base += block.node.node_size();
        }
        // A normal terminal EOL or a separator belongs to source trivia, not
        // to a text leaf. Keep its caret beside the closest surviving block.
        let mut base = 0;
        let mut nearest = None;
        for block in &self.blocks {
            for (at, pos) in block.text_map.units.endpoints() {
                let distance = at.abs_diff(byte);
                if nearest.is_none_or(|(best, _)| distance < best) {
                    nearest = Some((distance, base + pos));
                }
            }
            base += block.node.node_size();
        }
        nearest.map(|(_, pos)| pos)
    }
    fn divider_source_contains(&self, index: usize, byte: usize) -> bool {
        let span = &self.blocks[index].source;
        if (span.start..=span.end).contains(&byte) {
            return true;
        }
        // Parser positions omit adjoining whitespace. Only claim a source gap
        // between this rule and its immediate neighbor or the document edge.
        let trivia = if byte < span.start {
            let previous = index.checked_sub(1).map(|i| self.blocks[i].source.end);
            if previous.is_some_and(|end| byte <= end) {
                return false;
            }
            previous.unwrap_or(0)..span.start
        } else {
            let next = self.blocks.get(index + 1).map(|block| block.source.start);
            if byte > self.source.len() || next.is_some_and(|start| byte >= start) {
                return false;
            }
            span.end..next.unwrap_or(self.source.len())
        };
        self.source.as_bytes().get(trivia).is_some_and(|bytes| {
            bytes
                .iter()
                .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        })
    }

    /// A thematic break has a visible block but no inline source map. In mode
    /// switches, place the caret at a mapped boundary of an adjacent block, or
    /// in an actual editor gap when there is no neighboring text position.
    pub(crate) fn divider_caret(&self, byte: usize) -> Option<Selection> {
        let mut start = 0;
        for (index, block) in self.blocks.iter().enumerate() {
            let end = start + block.node.node_size();
            if block.node.ty().name() == "horizontalRule"
                && self.divider_source_contains(index, byte)
            {
                let mut edges = [(start, -1), (end, 1)];
                if byte.abs_diff(block.source.start) > byte.abs_diff(block.source.end) {
                    edges.swap(0, 1);
                }
                for (edge, direction) in edges {
                    let at = self.doc.resolve(edge).ok()?;
                    let neighbor = if direction < 0 {
                        at.node_before()
                    } else {
                        at.node_after()
                    };
                    if let Some(neighbor) = neighbor.filter(|node| !node.is_atom())
                        && let Some(caret) = Selection::find_from(&at, direction, true)
                        && edge.abs_diff(caret.head()) < neighbor.node_size()
                        && self.source_position(caret.head()).is_some()
                    {
                        return Some(caret);
                    }
                }
                return edges.into_iter().find_map(|(edge, _)| {
                    let at = self.doc.resolve(edge).ok()?;
                    GapCursor::valid(&at).then(|| GapCursor::create(at))
                });
            }
            start = end;
        }
        None
    }
    pub(crate) fn object_edits(
        &self,
        next: &Node,
        applied: &[Transaction],
    ) -> Result<Option<(Vec<SourceEdit>, Self)>, String> {
        if let Some((edit, verified)) = image_width::verify(self, next, applied)? {
            return Ok(Some((vec![edit], verified)));
        }
        if let Some((edit, verified)) = equations::verify(self, next, applied)? {
            return Ok(Some((vec![edit], verified)));
        }
        if let Some((edits, verified)) = folded_edits::verified(self, next, applied)? {
            return Ok(Some((edits, verified)));
        }
        if let Some((edit, verified)) = wiki_transfer::verified(self, next, applied)? {
            return Ok(Some((vec![edit], verified)));
        }
        if let Some((edit, verified)) = selected_blocks::edit(self, next, applied)? {
            return Ok(Some((vec![edit], verified)));
        }
        Ok(None)
    }

    /// Prefer a step's actual source identity over a serializer diff. Validate
    /// the target projection before accepting structural or literal edits.
    pub(crate) fn step_edits(
        &self,
        next: &Node,
        applied: &[Transaction],
        projection: &mut Option<Self>,
    ) -> Result<Vec<SourceEdit>, String> {
        if applied
            .iter()
            .any(|tr| tr.get_meta("texziQuietToggleTodos").is_some())
        {
            let (edits, verified) = task_selection_edits(self, next)?;
            *projection = Some(verified);
            return Ok(edits);
        }
        if let Some(edits) = code_actions::transaction_edits(self, next, applied)? {
            return Ok(edits);
        }
        if let Some(edits) = resources::transaction_edits(self, next, applied)? {
            return Ok(edits);
        }
        if let Some((edits, verified)) = table_structures::grip_move::verified(self, next, applied)?
        {
            *projection = Some(verified);
            return Ok(edits);
        }
        if let Some((edits, verified)) = table_clear::verified(self, next, applied)? {
            *projection = Some(verified);
            return Ok(edits);
        }
        if let Some((edits, verified)) = table_matrix::verified(self, next, applied)? {
            *projection = Some(verified);
            return Ok(edits);
        }
        if let Some((edits, verified)) = table_alignment::verified(self, next, applied)? {
            *projection = Some(verified);
            return Ok(edits);
        }
        if let Some(edits) = table_structures::transaction_edits(self, next, applied)? {
            return Ok(edits);
        }
        if let Some((edit, verified)) =
            paragraph_paste::edit_with_selected_blocks(self, next, applied)?
        {
            *projection = Some(verified);
            return Ok(vec![edit]);
        }
        if applied
            .iter()
            .any(|tr| tr.get_meta("texziDeleteWholeItems").is_some())
        {
            let (edit, verified) = list_items::delete_items(self, next, applied)
                .ok_or("选中的列表项无法完整映射，原文未变")?;
            *projection = Some(verified);
            return Ok(vec![edit]);
        }
        if let Some((edit, verified)) = paragraph_paste::caret_insert(self, next, applied) {
            *projection = Some(verified);
            return Ok(vec![edit]);
        }
        if let Some(edits) = list_items::transaction_edits(self, next, applied)? {
            return Ok(edits);
        }
        if &self.doc == next {
            return Ok(vec![]);
        }
        for tr in applied {
            for (before, step) in tr.docs.iter().zip(&tr.steps) {
                if let Some(step) = step.as_any().downcast_ref::<ReplaceStep>() {
                    table_inline::protect_html_pairs(before, step)?;
                }
            }
        }
        if let Some((edit, verified)) = wiki_projection::inherited_label(self, next, applied) {
            *projection = Some(verified);
            return Ok(vec![edit]);
        }
        if let Some(result) = self.shared_link_label_edit(next, applied) {
            let (edit, verified) = result?;
            *projection = Some(verified);
            return Ok(vec![edit]);
        }
        let steps: Vec<_> = applied.iter().flat_map(|t| t.steps.iter()).collect();
        if let [step] = steps.as_slice()
            && let Some(step) = step.as_any().downcast_ref::<ReplaceStep>()
            && let Some((edit, verified)) = heading_gaps::edit(self, next, step)
        {
            *projection = Some(verified);
            return Ok(vec![edit]);
        }
        if let [tr] = applied
            && let [step] = tr.steps.as_slice()
            && let Some(step) = step.as_any().downcast_ref::<ReplaceStep>()
            && let Some((edit, verified)) = block_deletion::complete_sections(self, next, step)
        {
            *projection = Some(verified);
            return Ok(vec![edit]);
        }
        if let [step] = steps.as_slice()
            && let Some((edits, verified)) = block_deletion::edit(self, next, step.as_ref())
        {
            *projection = Some(verified);
            return Ok(edits);
        }
        if let Some(edits) = block_styles::edits(self, next)? {
            return Ok(edits);
        }
        if let [step] = steps.as_slice()
            && let Some(step) = step.as_any().downcast_ref::<ReplaceAroundStep>()
            && let Some((edit, verified)) =
                paragraph_paste::edit_from_quote(self, next, applied, step)?
        {
            *projection = Some(verified);
            return Ok(vec![edit]);
        }
        if steps.len() == 1 {
            if let Some(step) = steps[0].as_any().downcast_ref::<ReplaceStep>() {
                if let Some((edits, verified)) = wiki_projection::split_label(self, next, step) {
                    *projection = Some(verified);
                    return Ok(edits);
                }
                if let Some((edit, verified)) = wiki_projection::relabel(self, next, step) {
                    *projection = Some(verified);
                    return Ok(vec![edit]);
                }
                if let Some((edit, verified)) = table_inline::paste_edit(self, next, step)? {
                    *projection = Some(verified);
                    return Ok(vec![edit]);
                }
                if let Some((edit, verified)) = paragraph_paste::edit(self, next, applied, step)? {
                    *projection = Some(verified);
                    return Ok(vec![edit]);
                }
                if let Some(edit) = self.delete_opaque_block(next, step)? {
                    return Ok(vec![edit]);
                }
                if let Some((edit, verified)) = text_breaks::edit(self, next, step) {
                    *projection = Some(verified);
                    return Ok(vec![edit]);
                }
                if let Some((range, text)) = table_rows::append_edit(self, next, step)? {
                    let mut raw = self.source.clone();
                    raw.replace_range(range.clone(), &text);
                    if let Ok(verified) = Self::parse_live(next, raw)
                        && &verified.doc == next
                    {
                        *projection = Some(verified);
                        return Ok(vec![(range, text)]);
                    }
                    return Err("新增表格行暂不能保真往返，原文未变".into());
                }
                if step.structure
                    && step.from == step.to
                    && step.slice.open_start == 2
                    && step.slice.open_end == 2
                {
                    let mut base = 0;
                    let in_bullet = self.blocks.iter().any(|block| {
                        let end = base + block.node.node_size();
                        let inside = block.node.ty().name() == "bulletList"
                            && step.from > base
                            && step.from < end;
                        base = end;
                        inside
                    });
                    if in_bullet {
                        let (range, text) = list_items::split_edit(self, next, step)
                            .ok_or("该列表拆分暂不能保真映射，原文未变")?;
                        let mut raw = self.source.clone();
                        raw.replace_range(range.clone(), &text);
                        if let Ok(verified) = Self::parse_live(next, raw)
                            && &verified.doc == next
                        {
                            *projection = Some(verified);
                            return Ok(vec![(range, text)]);
                        }
                        return Err("该列表拆分不能保真往返，原文未变".into());
                    }
                }
                if !step.structure
                    && step.slice.open_start == 0
                    && step.slice.open_end == 0
                    && (0..step.slice.content.child_count())
                        .all(|i| step.slice.content.child(i).is_text())
                {
                    if step.from == step.to
                        && let Some((edit, verified)) =
                            table_rows::materialize_cell(self, next, step)?
                    {
                        *projection = Some(verified);
                        return Ok(vec![edit]);
                    }
                    if let Some((edit, mut updated)) = plain_insert::project(self, next, step) {
                        // The isolated reimport kept the paragraph and all its
                        // siblings. Its start is unchanged; later blocks move by
                        // the byte delta only. Peer refreshes bypass this seam.
                        if let Some(lines) = self.paragraph_lines.get()
                            && lines.len() == updated.blocks.len()
                            && !edit.1.contains(['\r', '\n'])
                            && self
                                .source
                                .get(edit.0.clone())
                                .is_some_and(|s| !s.contains(['\r', '\n']))
                        {
                            updated.paragraph_lines = OnceCell::from(Arc::clone(lines));
                        }
                        *projection = Some(updated);
                        return Ok(vec![edit]);
                    }
                    // The parser may pad a shortened row with an implicit last
                    // cell. Preserve an explicit caret seam before trying that.
                    if let Some((edit, verified)) = table_clear::clear_edge(self, next, step) {
                        *projection = Some(verified);
                        return Ok(vec![edit]);
                    }
                    if let Some((edit, verified)) = local_patch::text_step(self, next, step) {
                        *projection = Some(verified);
                        return Ok(vec![edit]);
                    }
                    if let Some((edit, verified)) = quote_edges::insert_marked(self, next, step)? {
                        *projection = Some(verified);
                        return Ok(vec![edit]);
                    }
                    if let Some((edits, verified)) = local_patch::underscore_seam(self, next, step)
                    {
                        *projection = Some(verified);
                        return Ok(edits);
                    }
                    if let Some((edits, verified)) = local_patch::cross_mark_text(self, next, step)?
                    {
                        *projection = Some(verified);
                        return Ok(edits);
                    }
                    if let (Some(a), Some(h)) = (
                        self.source_position(step.from),
                        self.source_position(step.to),
                    ) {
                        if a <= h {
                            let text: String = (0..step.slice.content.child_count())
                                .filter_map(|i| step.slice.content.child(i).text())
                                .collect();
                            let mut raw = self.source.clone();
                            raw.replace_range(a..h, &text);
                            if (a != h || !text.is_empty())
                                && let Ok(verified) = Self::parse_live(next, raw)
                                && &verified.doc == next
                            {
                                *projection = Some(verified);
                                return Ok(vec![(a..h, text)]);
                            }
                            if let Some((edits, verified)) =
                                fenced_input::widen(self, next, step, a..h, &text)
                            {
                                *projection = Some(verified);
                                return Ok(edits);
                            }
                            if step.from == step.to && !text.is_empty() {
                                let mut base = 0;
                                let adjacent_fence = self.blocks.iter().any(|block| {
                                    let matches = step.from == base + 1
                                        && adjacent_empty_fence_at(block, &self.source) == Some(a);
                                    base += block.node.node_size();
                                    matches
                                });
                                if adjacent_fence {
                                    // Materialize the missing body/closing-fence separator.
                                    // All existing bytes and EOL provenance stay outside the edit.
                                    let replacement = format!("{text}\n");
                                    let mut raw = self.source.clone();
                                    raw.replace_range(a..h, &replacement);
                                    if let Ok(verified) = Self::parse_live(next, raw)
                                        && &verified.doc == next
                                    {
                                        *projection = Some(verified);
                                        return Ok(vec![(a..h, replacement)]);
                                    }
                                    return Err("该空围栏输入暂不能保真往返，原文未变".into());
                                }
                            }
                            if step.from == step.to {
                                let mut base = 0;
                                let empty_container = self.blocks.iter().any(|block| {
                                    let empty = list_items::empty_positions(block)
                                        .chain(table_rows::empty_positions(block, &self.source))
                                        .any(|(pos, _)| base + pos == step.from);
                                    base += block.node.node_size();
                                    empty
                                });
                                if empty_container {
                                    return Err("该空结构中的输入暂不能保真写回，原文未变".into());
                                }
                            }
                        }
                    }
                }
            }
        }
        self.source_edits(next)
    }

    /// Only an exact, closed deletion of one parser-owned raw block enters
    /// this seam. Remove separator trivia only when the complete projection
    /// requires it; retained bytes never pass through a serializer or diff.
    fn delete_opaque_block(
        &self,
        next: &Node,
        step: &ReplaceStep,
    ) -> Result<Option<(Range<usize>, String)>, String> {
        if step.slice.open_start != 0 || step.slice.open_end != 0 {
            return Ok(None);
        }
        let Some((index, block)) = source_action_target(self.blocks.iter(), step.from..step.to)
        else {
            return Ok(None);
        };
        let sole_empty_paragraph = if self.doc.child_count() == 1
            && next.child_count() == 1
            && step.slice.content.child_count() == 1
        {
            let empty = next
                .ty()
                .schema()
                .node("paragraph", None, Fragment::empty(), vec![])
                .map_err(message)?;
            step.slice.content.child(0) == &empty && next.child(0) == &empty
        } else {
            false
        };
        if step.slice.content.size() != 0 && !sole_empty_paragraph {
            return Ok(None);
        }
        let before = index
            .checked_sub(1)
            .map(|i| self.blocks[i].source.end)
            .unwrap_or(0);
        let after = self
            .blocks
            .get(index + 1)
            .map(|b| b.source.start)
            .unwrap_or(self.source.len());
        let eols = |range: Range<usize>| {
            self.source[range]
                .bytes()
                .all(|b| matches!(b, b'\r' | b'\n'))
        };
        let mut candidates = vec![block.source.clone()];
        if eols(block.source.end..after) {
            candidates.push(block.source.start..after);
        }
        if eols(before..block.source.start) {
            candidates.push(before..block.source.end);
        }
        if eols(before..block.source.start) && eols(block.source.end..after) {
            candidates.push(before..after);
        }
        candidates.sort_by_key(|range| range.len());
        candidates.dedup();
        for range in candidates {
            let mut raw = self.source.clone();
            raw.replace_range(range.clone(), "");
            if Self::parse_live(next, raw).is_ok_and(|p| &p.doc == next) {
                return Ok(Some((range, String::new())));
            }
        }
        Err("该原样块删除暂不能保真往返，原文未变".into())
    }
    /// Split a semantic block replacement into grapheme edits. Matched source
    /// spans (including every existing EOL) stay in Store's provenance tree.
    /// This first bridge rejects changes to line breaks inside multiline blocks
    /// rather than guessing which original newline an ambiguous diff denotes.
    pub fn source_edits(&self, next: &Node) -> Result<Vec<(Range<usize>, String)>, String> {
        let Some((range, text)) = self.patch(next)? else {
            return Ok(vec![]);
        };
        let before = &self.source[range.clone()];
        if before.len() > i32::MAX as usize || text.len() > i32::MAX as usize {
            return Err("源片段超过当前映射索引范围，原文未变".into());
        }
        let mut input = imara_diff::InternedInput::<&str>::default();
        input.update_before(before.graphemes(true));
        input.update_after(text.graphemes(true));
        let a: Vec<_> = before
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain(std::iter::once(before.len()))
            .collect();
        let b: Vec<_> = text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain(std::iter::once(text.len()))
            .collect();
        let diff = imara_diff::Diff::compute(imara_diff::Algorithm::Histogram, &input);
        let mut edits = Vec::new();
        for h in diff.hunks() {
            let old = a[h.before.start as usize]..a[h.before.end as usize];
            let new = b[h.after.start as usize]..b[h.after.end as usize];
            let simple_blocks = self
                .blocks
                .iter()
                .filter(|block| block.source.start < range.end && block.source.end > range.start)
                .all(|block| !block.opaque && !self.source[block.source.clone()].contains('\n'));
            if !simple_blocks
                && before.contains('\n')
                && (before[old.clone()].contains('\n') || text[new.clone()].contains('\n'))
            {
                return Err("该多行块的换行暂不能保真修改，请切换到纯文本后编辑；原文未变".into());
            }
            edits.push((
                range.start + old.start..range.start + old.end,
                text[new].to_owned(),
            ));
        }
        Ok(edits)
    }
    pub fn parse(schema: &Schema, source: String) -> Result<Self, String> {
        Self::parse_for_view(schema, source, None)
    }
    pub(crate) fn parse_for_view(
        schema: &Schema,
        source: String,
        pending: Option<PendingBreak>,
    ) -> Result<Self, String> {
        #[cfg(test)]
        FULL_PARSE_COUNT.set(FULL_PARSE_COUNT.get() + 1);
        Self::parse_session(schema, source, Vec::new(), pending)
    }
    pub(crate) fn parse_with_literal_notes(
        schema: &Schema,
        source: String,
        literal_footnotes: Vec<usize>,
    ) -> Result<Self, String> {
        Self::parse_session(schema, source, literal_footnotes, None)
    }
    pub(crate) fn parse_session(
        schema: &Schema,
        source: String,
        literal_footnotes: Vec<usize>,
        pending: Option<PendingBreak>,
    ) -> Result<Self, String> {
        Self::parse_notes(schema, source, literal_footnotes, false, pending, true)
    }
    fn parse_notes(
        schema: &Schema,
        source: String,
        mut literal_footnotes: Vec<usize>,
        verify_transaction: bool,
        pending_break: Option<PendingBreak>,
        from_start: bool,
    ) -> Result<Self, String> {
        let trace =
            std::env::var_os("TEXZI_TRACE_IME").as_deref() == Some(std::ffi::OsStr::new("1"));
        if trace {
            log::info!("RICH_PROJECTION action=full_parse bytes={}", source.len());
        }
        let ast_started = trace.then(std::time::Instant::now);
        let mut header = schema
            .node_type(FRONTMATTER_NODE)
            .filter(|_| from_start)
            .and_then(|_| frontmatter::read(&source));
        let mut options = parse_options();
        options.constructs.frontmatter = header.is_some();
        let mut tree = import_format()
            .parse_mdast(&source, &options)
            .map_err(message)?;
        let import_started = trace.then(std::time::Instant::now);
        keep_shown_cells(&mut tree);
        list_items::align_list_families(&mut tree, &source);
        let mut unbound_atoms = Vec::new();
        if source.contains("[^") {
            footnotes::expose_definitions(&mut tree, &source);
            footnotes::recognize_unresolved(&mut tree, &source);
            if !literal_footnotes.is_empty() {
                footnotes::keep_literal(&mut tree, &source, &literal_footnotes);
            }
            unbound_atoms = footnotes::unbound_in_paragraphs(&tree, &source);
            if !verify_transaction && !unbound_atoms.is_empty() {
                footnotes::keep_literal(&mut tree, &source, &unbound_atoms);
                literal_footnotes.append(&mut unbound_atoms);
                literal_footnotes.sort_unstable();
            }
        }
        let mut blocks = Vec::new();
        let children = tree.children().ok_or("missing Markdown root")?;
        let definitions: references::Definitions<'_> = children
            .iter()
            .filter_map(|n| {
                if let mdast::Node::Definition(d) = n {
                    Some((d.identifier.as_str(), d))
                } else {
                    None
                }
            })
            .collect();
        for (index, child) in children.iter().enumerate() {
            if matches!(child, mdast::Node::Yaml(_))
                && let Some(header) = header.take()
            {
                blocks.push(Block {
                    node: frontmatter::node(schema, &source[header.span.clone()])?,
                    source: header.span,
                    opaque: true,
                    frontmatter: Some(header.properties),
                    text_map: text_map::TextMap::default(),
                    list_item_offsets: Default::default(),
                    list_empty_offsets: None,
                    table_cells: Default::default(),
                    links: Default::default(),
                });
                continue;
            }
            let heading = heading_import::prepare(child, &source);
            let child = heading
                .as_ref()
                .map(|heading| &heading.ast)
                .unwrap_or(child);
            let p = child.position().ok_or("missing source span")?;
            let mut span = p.start.offset..p.end.offset;
            // A list container includes terminal separator EOLs beyond its
            // last actual item. Keep these parser-owned trivia bytes outside
            // the block so the existing empty-paragraph projection can see
            // them. The source itself, including every EOL, stays unchanged.
            if matches!(child, mdast::Node::List(_))
                && let Some(end) = list_content_end(child, &source)
            {
                span.end = end;
            }
            // The parser includes a footnote definition's terminating EOL in
            // its container span. It remains source trivia, like the terminal
            // EOL of a paragraph, rather than part of the literal block text.
            if matches!(child, mdast::Node::FootnoteDefinition(_)) {
                while span.end > span.start
                    && matches!(source.as_bytes()[span.end - 1], b'\n' | b'\r')
                {
                    span.end -= 1;
                }
            }
            let raw = source
                .get(span.clone())
                .ok_or("invalid parser byte boundary")?;
            // Unsupported syntax is represented visibly as a local source block.
            // It is never silently discarded by the Markdown importer.
            let mut table_inline_spans = Vec::new();
            let mut opaque = contains_opaque(child, false, &mut table_inline_spans)
                || raw.trim_start().starts_with(":::");
            let underlined = ((opaque || !table_inline_spans.is_empty())
                && raw.contains("<u>")
                && raw.contains("</u>")
                && !raw.trim_start().starts_with(":::"))
            .then(|| underline::import(schema, child, &source, &definitions))
            .flatten();
            let has_underline = underlined.is_some();
            let parsed = if let mdast::Node::Math(math) = child
                && let Some(display) = equations::display(schema, raw, math)
            {
                opaque = false;
                Some(display)
            } else if let Some(display) = equations::standalone_display(schema, raw, child) {
                Some(display)
            } else if let Some(node) = underlined {
                opaque = false;
                Some(node)
            } else if opaque {
                None
            } else if !table_inline_spans.is_empty() {
                table_inline::import(schema, child, &source, &definitions, &table_inline_spans)
            } else if let Some(heading) = heading.as_ref() {
                heading.import(schema, &source, &definitions)
            } else if children.len() == 1
                && let Some(doc) = table_import::from_ast(schema, child, &source)
            {
                // No reference overlay or independent block parse is needed
                // for this complete table. Keep the usual source map below.
                #[cfg(test)]
                TABLE_AST_REUSES.set(TABLE_AST_REUSES.get() + 1);
                Some(doc)
            } else {
                references::resolved(child, &source, &definitions).and_then(|block| {
                    import_format()
                        .import_mdast(schema, std::slice::from_ref(block.as_ref()))
                        .ok()
                })
            };
            let mut node = match parsed.filter(|d| d.child_count() == 1) {
                Some(d) => d.child(0).clone(),
                None => {
                    opaque = true;
                    schema
                        .node(
                            "codeBlock",
                            None,
                            Fragment::from(vec![schema.text(raw, vec![])]),
                            vec![],
                        )
                        .map_err(message)?
                }
            };
            let opaque = opaque
                || matches!(
                    child,
                    mdast::Node::Definition(_) | mdast::Node::FootnoteDefinition(_)
                );
            let mut block_source = span.clone();
            if !opaque
                && matches!(child, mdast::Node::Table(_))
                && let Some(prior) = index.checked_sub(1).and_then(|prior| children.get(prior))
                && let Some(start) = table_header::marker_before(prior, &source, span.start)
                && blocks
                    .last()
                    .is_some_and(|block: &Block| block.source.start == start && block.opaque)
                && let Some(ordinary) = table_header::without_header(schema, &node)
            {
                blocks.pop();
                node = ordinary;
                block_source.start = start;
            }
            if !opaque && node.ty().name() == "blockquote" {
                quote_edges::restore(&mut node, raw);
            }
            let mut text_map =
                text_map::TextMap::build(&node, child, &source, opaque, span, has_underline);
            if !opaque && raw.contains("[[") {
                if raw.contains("![[") {
                    wiki_images::display(child, &source, &mut node, &mut text_map);
                }
                wiki_projection::display(child, &source, &mut node, &mut text_map);
            }
            blocks.push(Block {
                source: block_source,
                text_map,
                list_item_offsets: Default::default(),
                list_empty_offsets: None,
                table_cells: Default::default(),
                links: Default::default(),
                node,
                opaque,
                frontmatter: None,
            });
        }
        // A session-owned terminal break consumes its physical newline before
        // any remaining separator pairs are counted as empty paragraphs.
        if let Some(edge) = pending_break {
            edge.bind(schema, &source, &mut blocks)
                .ok_or("该富文本操作不能保真往返；请在纯文本视图编辑此结构")?;
        }
        // Markdown discards blank paragraphs. Project otherwise unused blank
        // lines as empty top-level paragraphs without changing source. The
        // engine that edits them knows the same rows. A normal single
        // terminal LF remains trivia, not an extra paragraph.
        let mut spaced: Vec<Block> = Vec::new();
        let mut previous_end = 0;
        for block in blocks {
            let gap = &source[previous_end..block.source.start];
            let above = !spaced.is_empty();
            if gap.bytes().all(|b| b == b'\n') {
                // The LF of the text above is not a line of its own.
                let own = usize::from(above);
                for row in blank_rows(gap.len().saturating_sub(own), above, true) {
                    spaced.push(empty_block(schema, previous_end + own + row)?);
                }
            } else if let Some((anchor, end)) =
                block_deletion::padded_blank(gap, spaced.last(), Some(&block))
            {
                spaced.push(empty_block(schema, previous_end + anchor)?);
                for i in 0..(gap.len() - end) / 2 {
                    spaced.push(empty_block(schema, previous_end + end + 2 * i)?);
                }
            } else if spaced
                .last()
                .is_some_and(|b| b.node.ty().name() == "heading")
                && let Some(end) = heading_gaps::separator_end(gap)
            {
                // The padded lines count as the separator above the rows.
                for row in blank_rows(1 + gap.len() - end, true, true) {
                    let at = previous_end + end + row.saturating_sub(1);
                    spaced.push(empty_block(schema, at)?);
                }
            }
            previous_end = block.source.end;
            spaced.push(block);
        }
        let tail = &source[previous_end..];
        let blank = spaced.is_empty();
        if tail.bytes().all(|b| b == b'\n') {
            let lines = tail.len() + usize::from(blank);
            for row in blank_rows(lines, !blank, false) {
                let at = previous_end + usize::from(!blank) + row;
                spaced.push(empty_block(schema, at)?);
            }
        } else if blank {
            spaced.push(empty_block(schema, 0)?);
        } else if previous_end != 0
            && let Some((anchor, _)) = block_deletion::padded_blank(tail, spaced.last(), None)
        {
            spaced.push(empty_block(schema, previous_end + anchor)?);
        }
        let mut blocks = spaced;
        if blocks.is_empty() {
            let empty = schema
                .node("paragraph", None, Fragment::empty(), vec![])
                .map_err(message)?;
            blocks.push(Block {
                source: source.len()..source.len(),
                node: empty,
                opaque: false,
                frontmatter: None,
                text_map: text_map::TextMap::default(),
                list_item_offsets: Default::default(),
                list_empty_offsets: None,
                table_cells: Default::default(),
                links: Default::default(),
            });
        }
        list_items::index_empty_items(&mut blocks, &source, &tree);
        let doc = root(schema, blocks.iter().map(|b| b.node.clone()).collect())?;
        doc.check().map_err(message)?;
        if let (Some(ast), Some(import)) = (ast_started, import_started) {
            log::info!(
                "RICH_PROJECTION action=phase_timing ast_us={} import_us={}",
                import.duration_since(ast).as_micros(),
                import.elapsed().as_micros()
            );
        }
        if std::env::var_os("TEXZI_TRACE_PROJECTION").as_deref() == Some(std::ffi::OsStr::new("1"))
        {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut digest = DefaultHasher::new();
            doc.to_json().to_string().hash(&mut digest);
            for block in &blocks {
                block.source.hash(&mut digest);
                block.opaque.hash(&mut digest);
                for unit in &block.text_map.units {
                    unit.rich.hash(&mut digest);
                    unit.source.hash(&mut digest);
                }
            }
            log::info!(
                "RICH_PROJECTION action=fingerprint value={:016x} blocks={}",
                digest.finish(),
                blocks.len()
            );
        }
        Ok(Self {
            source,
            doc,
            blocks,
            opaque_free: Default::default(),
            paragraph_lines: Default::default(),
            handle_siblings: Default::default(),
            footnote_index: Default::default(),
            resources: OnceCell::new(),
            authored_resources: Default::default(),
            link_names: Default::default(),
            literal_footnotes,
            unbound_atoms,
            pending_break,
            focus: None,
            opened: Default::default(),
            identities: Default::default(),
            generated_spaces: Default::default(),
        })
    }
    /// Strict mapping of text leaves and block edges; no UTF16/byte coercion.
    pub fn source_position(&self, pos: usize) -> Option<usize> {
        let mut base = 0;
        for b in &self.blocks {
            let size = b.node.node_size();
            if pos <= base + size {
                return b.source_byte(self, pos - base);
            }
            base += size;
        }
        None
    }
    /// Where the source of the character or object before a position ends.
    pub(crate) fn source_end(&self, pos: usize) -> Option<usize> {
        let mut base = 0;
        for block in &self.blocks {
            let size = block.node.node_size();
            if pos <= base + size {
                let last = pos.checked_sub(base + 1)?;
                let unit = block.text_map.unit_at(last)?;
                return (unit.rich.end == last + 1).then_some(unit.source.end);
            }
            base += size;
        }
        None
    }
    pub(crate) fn implicit_table_boundary(&self, pos: usize) -> Option<usize> {
        let mut base = 0;
        for block in &self.blocks {
            let end = base + block.node.node_size();
            if pos < end {
                return table_rows::implicit_boundary(block, &self.source, pos - base);
            }
            base = end;
        }
        None
    }
    /// Produce one local source replacement. No-op projections produce no patch.
    /// An opaque source block may only be edited as that same code block.
    pub fn patch(&self, next: &Node) -> Result<Option<(Range<usize>, String)>, String> {
        if &self.doc == next {
            return Ok(None);
        }
        let mut first = 0;
        while first < self.blocks.len()
            && first < next.child_count()
            && self.blocks[first].node == *next.child(first)
        {
            first += 1;
        }
        let mut old_end = self.blocks.len();
        let mut new_end = next.child_count();
        while old_end > first
            && new_end > first
            && self.blocks[old_end - 1].node == *next.child(new_end - 1)
        {
            old_end -= 1;
            new_end -= 1;
        }
        if self.blocks[first..old_end].iter().any(|b| b.opaque) {
            if old_end - first != 1
                || new_end - first != 1
                || next.child(first).ty().name() != "codeBlock"
            {
                return Err("该操作跨越未知语法；请切换到纯文本后编辑此范围".into());
            }
            return Ok(Some((
                self.blocks[first].source.clone(),
                next.child(first).text_content(),
            )));
        }
        // Text-only edits can preserve delimiters and trivia even inside the block.
        if old_end - first == 1 && new_end - first == 1 {
            if let Some(patch) = local_patch::block_patch(self, first, next) {
                let mut raw = self.source.clone();
                raw.replace_range(patch.0.clone(), &patch.1);
                if Self::parse_live(next, raw).is_ok_and(|p| &p.doc == next) {
                    return Ok(Some(patch));
                }
            }
            if let Some(mut patches) =
                task_toggle_edits(&self.blocks[first], next.child(first), &self.source)?
                && patches.len() == 1
                && let Some(patch) = patches.pop()
            {
                return Ok(Some(patch));
            }
            if let Some((range, text)) =
                single_text_patch(&self.blocks[first], next.child(first), &self.source)
            {
                return Ok(Some((range, text)));
            }
        }
        let mut start = self
            .blocks
            .get(first)
            .map(|b| b.source.start)
            .unwrap_or(self.source.len());
        let mut end = if old_end > first {
            self.blocks[old_end - 1].source.end
        } else {
            start
        };
        // An empty paragraph is represented by a pair of line endings.
        if new_end == first && old_end > first && start == end && first > 0 {
            let previous = &self.blocks[first - 1];
            let gap = &self.source.as_bytes()[previous.source.end..start];
            if gap.ends_with(b"\n\n") {
                start -= 2;
            } else if gap == b"\n" && self.source[end..].starts_with("\n\n") {
                // One spare line between two others is a row as well.
                end += 1;
            }
        }
        if new_end == first && old_end > first && start == end && first == 0 {
            let following = self
                .blocks
                .get(old_end)
                .map(|b| b.source.start)
                .unwrap_or(self.source.len());
            if following >= end + 2 && &self.source[end..end + 2] == "\n\n" {
                end += 2;
            }
        }
        if self.source[start..end]
            .chars()
            .any(|c| c == '\\' || c == '&')
        {
            return Err("此块的转义或实体暂不能保真改写，请切换到纯文本后编辑；原文未变".into());
        }
        let mut pieces = Vec::new();
        for i in first..new_end {
            let node = next.child(i);
            if wiki_projection::contains_projected_mark(node) {
                return Err("此操作暂不能保留 Wiki 链接的原始写法，可切换到源码编辑。".into());
            }
            let doc = root(&self.doc.ty().schema(), vec![node.clone()])?;
            let mut piece = MarkdownFormat::default().serialize(&doc).map_err(message)?;
            if piece.ends_with('\n') {
                piece.pop();
            }
            pieces.push(piece);
        }
        let mut text = pieces.join("\n\n");
        // Match the modified block's EOL convention. Unchanged source stays raw.
        if self.source[start..end].contains("\r\n") {
            text = text.replace('\n', "\r\n");
        }
        if old_end == first && first > 0 && first == self.blocks.len() {
            text = format!("\n\n{text}");
        }
        if old_end == first && first < self.blocks.len() {
            // A heading or other block can be followed by a paragraph with
            // only one LF. The projection needs four LFs for an empty
            // paragraph between existing blocks. Extend that seam without
            // serializing either neighboring block.
            if first > 0
                && new_end > first
                && (first..new_end).all(|i| {
                    let node = next.child(i);
                    node.ty().name() == "paragraph" && node.content().size() == 0
                })
                && &self.source[self.blocks[first - 1].source.end..start] == "\n"
            {
                text.push('\n');
            }
            text.push_str("\n\n");
        }
        Ok(Some((start..end, text)))
    }
}

fn empty_block(schema: &Schema, at: usize) -> Result<Block, String> {
    Ok(Block {
        source: at..at,
        node: schema
            .node("paragraph", None, Fragment::empty(), vec![])
            .map_err(message)?,
        opaque: false,
        frontmatter: None,
        text_map: text_map::TextMap::default(),
        list_item_offsets: Default::default(),
        list_empty_offsets: None,
        table_cells: Default::default(),
        links: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_base::rich_editor::state::{EditorState, EditorStateConfig};
    fn edited(p: &Projection, from: usize, to: usize, text: &str) -> Node {
        let state = EditorState::create(
            EditorStateConfig::new(p.doc.ty().schema().clone()).doc(p.doc.clone()),
        )
        .unwrap();
        let mut tr = state.tr();
        tr.insert_text(text, Some(from), Some(to));
        state.apply(tr).unwrap().doc().clone()
    }
    fn apply(p: &Projection, n: &Node) -> String {
        let mut raw = p.source.clone();
        for (r, t) in p.source_edits(n).unwrap().iter().rev() {
            raw.replace_range(r.clone(), t);
        }
        raw
    }
    #[test]
    fn entity_paragraph_enter_preserves_source_spelling_on_save_undo_and_reopen() {
        use crate::{editor_owner::NativeView, rich_owner::ModeGate};
        use nsh_base::{
            editor::ExternalDocument,
            rich_editor::state::{KeyEvent, TextSelection},
        };
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };

        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let io = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("texzi-entity-split-{}-{nonce}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("实体段落.md");

        let cases = [
            ("&amp;", ""),
            ("&#x26;", ""),
            ("&amp;amp;", ""),
            ("&amp;", "**"),
            ("&#x26;", "_"),
            ("&amp;amp;", "__"),
        ];
        for (entity, marker) in cases {
            let raw = format!(
                "\u{feff}an A {entity} B {marker}paragraph{marker}\n\n<custom>KEEP</custom>\r\n\nAfter\n"
            );
            let expected = format!(
                "\u{feff}an A {entity} B {marker}para{marker}\n\n{marker}graph{marker}\n\n<custom>KEEP</custom>\r\n\nAfter\n"
            );
            fs::write(&path, raw.as_bytes()).unwrap();
            let open = || {
                let source = NativeView::open_file(&path).unwrap();
                let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
                gate.to_rich();
                assert!(gate.rich_mode.get(), "{}", gate.status.get());
                (source, gate)
            };
            let (source, gate) = open();
            let session = gate.session();
            let state = session.state();
            let canonical = source.snapshot().unwrap().rope.to_string();
            let mapped = Projection::parse(state.schema(), canonical.clone()).unwrap();
            let byte = canonical.find("paragraph").unwrap() + "para".len();
            let pos = mapped.rich_position(byte).unwrap();
            let mut select = state.tr();
            select.set_selection(TextSelection::create(state.doc(), pos, None));
            session.dispatch(select).unwrap();
            let state = session.state();
            assert!(state.plugins().iter().any(|plugin| {
                plugin.handle_key_down(&state, &KeyEvent::new("Enter"), &mut |tr| {
                    session.dispatch(tr).unwrap();
                })
            }));
            assert!(
                gate.status.get().is_empty(),
                "{entity}, {marker:?}: {}",
                gate.status.get()
            );
            assert_eq!(
                session.state().doc().child_count(),
                state.doc().child_count() + 1
            );
            assert_eq!(session.state().doc().child(2), state.doc().child(1));
            assert_eq!(fs::read(&path).unwrap(), raw.as_bytes());
            assert!(source.is_dirty().unwrap());
            io.block_on(source.save_file(path.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read(&path).unwrap(), expected.as_bytes());
            assert_eq!(
                open().1.session().state().doc().to_json(),
                session.state().doc().to_json()
            );

            gate.shell_history(true).unwrap();
            assert_eq!(session.state().doc(), state.doc());
            io.block_on(source.save_file(path.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read(&path).unwrap(), raw.as_bytes());
            assert_eq!(
                open().1.session().state().doc().to_json(),
                state.doc().to_json()
            );
        }
        fs::remove_file(path).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn entity_paragraph_split_rejects_a_separator_that_changes_the_block_kind() {
        let manager = manager();
        for right in ["---", "# stays a paragraph"] {
            let source = format!("A &amp; B{right}\n\n<custom>KEEP</custom>\n");
            let projection = Projection::parse(manager.schema(), source.clone()).unwrap();
            let byte = source.find(right).unwrap();
            let caret = projection.rich_position(byte).unwrap();
            let state = EditorState::create(
                EditorStateConfig::new(manager.schema().clone()).doc(projection.doc.clone()),
            )
            .unwrap();
            let mut tr = state.tr();
            tr.split(caret, 1, None).unwrap();
            let (next, applied) = state.apply_transaction(tr).unwrap();
            assert_eq!(next.doc().child(1).ty().name(), "paragraph");
            assert!(projection.transaction_edits(next.doc(), &applied).is_err());
            assert_eq!(projection.source, source);
        }
    }

    #[test]
    fn plain_insert_reuses_verified_source_and_positions() {
        let m = manager();
        let raw = "开头😀正文\r\n\r\n[保留][ref]\n\n[ref]: /original\n";
        let p = Projection::parse(m.schema(), raw.into()).unwrap();
        let state =
            EditorState::create(EditorStateConfig::new(m.schema().clone()).doc(p.doc.clone()))
                .unwrap();
        let byte = raw.find("正文").unwrap();
        let pos = p.rich_position(byte).unwrap();
        let mut tr = state.tr();
        tr.insert_text("Z", Some(pos), Some(pos));
        let (next, applied) = state.apply_transaction(tr).unwrap();
        let (edits, verified) = p
            .transaction_edits_with_projection(next.doc(), &applied)
            .unwrap();
        assert_eq!(edits, vec![(byte..byte, "Z".into())]);
        let verified = verified.unwrap();
        let expected = raw.replace("正文", "Z正文");
        let full = Projection::parse(m.schema(), expected.clone()).unwrap();
        assert_eq!(verified.source, expected);
        assert_eq!(verified.doc, full.doc);
        for pos in 0..=full.doc.content().size() {
            assert_eq!(verified.source_position(pos), full.source_position(pos));
        }
    }
    #[test]
    fn local_heading_edit_preserves_unknown_and_mixed_eol() {
        let m = manager();
        let raw = "# 甲😀\r\n\r\n<div data-unknown='x'>KEEP</div>\n\n- [x] 保留\r\n";
        let p = Projection::parse(m.schema(), raw.into()).unwrap();
        assert_eq!(p.blocks[0].source, 0..9);
        let n = edited(&p, 2, 4, "乙");
        let result = apply(&p, &n);
        assert_eq!(result, raw.replacen("😀", "乙", 1));
        assert_eq!(Projection::parse(m.schema(), result).unwrap().doc, n);
    }
    #[test]
    fn strict_utf16_positions_reject_surrogate_interior() {
        let m = manager();
        let p = Projection::parse(m.schema(), "# 甲😀".into()).unwrap();
        assert_eq!(p.source_position(1), Some(2));
        assert_eq!(p.source_position(2), Some(5));
        assert_eq!(p.source_position(3), None);
        assert_eq!(p.source_position(4), Some(9));
    }
    #[test]
    fn ast_text_map_distinguishes_repeated_leaves_and_entity_boundaries() {
        let m = manager();
        let raw = "**foo** foo &amp; \\*甲😀\\*";
        let p = Projection::parse(m.schema(), raw.into()).unwrap();
        for needle in ["**foo", "foo &", "&amp;", "甲😀"] {
            let byte = raw.find(needle).unwrap() + if needle.starts_with("**") { 2 } else { 0 };
            let pos = p.rich_position(byte).unwrap();
            assert_eq!(p.source_position(pos), Some(byte), "{needle}");
        }
        let amp = p.rich_position(raw.find("&amp;").unwrap()).unwrap();
        assert_eq!(
            p.source_position(amp + 1),
            Some(raw.find("&amp;").unwrap() + 5)
        );
        let n = edited(&p, amp, amp + 1, "和");
        assert_eq!(apply(&p, &n), raw.replace("&amp;", "和"));
    }
    #[test]
    fn code_span_backtick_edit_changes_only_necessary_node_fence() {
        let m = manager();
        let raw = "原 \\*样\\* &amp; `code` 后 **保留**\n";
        let p = Projection::parse(m.schema(), raw.into()).unwrap();
        let from = p.rich_position(raw.find("code").unwrap() + 2).unwrap();
        let n = edited(&p, from, from, "`");
        let result = apply(&p, &n);
        assert_eq!(result, raw.replace("`code`", "``co`de``"));
        assert_eq!(Projection::parse(m.schema(), result).unwrap().doc, n);
    }
    #[test]
    fn heading_level_change_preserves_existing_style_text_escape_and_trivia() {
        let m = manager();
        for (raw, level, expected) in [
            (
                "  ##  中文 &amp; \\*字\\* ##\n",
                3,
                "  ###  中文 &amp; \\*字\\* ##\n",
            ),
            (
                "中文 &amp; \\*字\\*\n=======\n",
                2,
                "中文 &amp; \\*字\\*\n-------\n",
            ),
        ] {
            let p = Projection::parse(m.schema(), raw.into()).unwrap();
            let state =
                EditorState::create(EditorStateConfig::new(m.schema().clone()).doc(p.doc.clone()))
                    .unwrap();
            let mut tr = state.tr();
            tr.set_node_attribute(0, "level", json!(level)).unwrap();
            let next = state.apply(tr).unwrap();
            assert_eq!(apply(&p, next.doc()), expected);
        }
    }
    #[test]
    fn imported_nested_code_and_references_map_to_original_source_text() {
        let m = manager();
        for raw in [
            "> ~~~rust\n> alpha\n> beta\n> ~~~\n",
            "+ outer\n  + **alpha** &amp; alpha\n",
            "[alpha &amp; 甲][ref]\n\n[ref]: <https://example.invalid> \"原题\"\n",
        ] {
            let p = Projection::parse(m.schema(), raw.into()).unwrap();
            let byte = raw.rfind("alpha").unwrap();
            let pos = p.rich_position(byte).unwrap();
            assert_eq!(p.source_position(pos), Some(byte));
            let state =
                EditorState::create(EditorStateConfig::new(m.schema().clone()).doc(p.doc.clone()))
                    .unwrap();
            let mut tr = state.tr();
            tr.insert_text("A", Some(pos), Some(pos + 1));
            let (next, applied) = state.apply_transaction(tr).unwrap();
            let mut result = raw.to_owned();
            for (r, t) in p
                .transaction_edits(next.doc(), &applied)
                .unwrap()
                .into_iter()
                .rev()
            {
                result.replace_range(r, &t);
            }
            let mut expected = raw.to_owned();
            expected.replace_range(byte..byte + 1, "A");
            assert_eq!(result, expected);
        }
    }
    #[test]
    fn unmarked_textblock_edge_input_preserves_link_spellings_and_mixed_eols() {
        let m = manager();
        let fixture = "[普通](target.md) <https://example.invalid> [引用][id]\n\n[id]: target.md\n";
        assert_eq!(fixture.len(), 76);
        for raw in [
            fixture,
            "[普通](target.md) <https://example.invalid> [引用][id]\r\n\r\n[id]: target.md\n\n<custom>stay</custom>\r\n",
        ] {
            let p = Projection::parse(m.schema(), raw.into()).unwrap();
            assert_eq!(p.doc.child(0).ty().name(), "paragraph");
            assert_eq!(p.blocks[0].source, 0..58);
            for (pos, byte) in [(1, 0), (p.doc.child(0).node_size() - 1, 58)] {
                let state = EditorState::create(
                    EditorStateConfig::new(m.schema().clone()).doc(p.doc.clone()),
                )
                .unwrap();
                let mut tr = state.tr();
                tr.set_stored_marks(Some(vec![]));
                tr.insert_text("甲", Some(pos), Some(pos));
                let (next, applied) = state.apply_transaction(tr).unwrap();
                let edits = p.transaction_edits(next.doc(), &applied).unwrap();
                assert_eq!(edits, vec![(byte..byte, "甲".to_owned())]);
                let mut result = raw.to_owned();
                for (range, text) in edits.into_iter().rev() {
                    result.replace_range(range, &text);
                }
                let mut expected = raw.to_owned();
                expected.insert_str(byte, "甲");
                assert_eq!(result, expected);
                assert_eq!(result.len(), raw.len() + 3);
                assert_eq!(
                    Projection::parse(m.schema(), result).unwrap().doc,
                    *next.doc()
                );
            }
        }
    }
    #[test]
    fn marked_reference_label_replacement_verifies_full_definition_context() {
        let m = manager();
        let raw = "[普通](target.md) <https://example.invalid> [引用][id]\r\n\r\n[id]: target.md\n\n<custom>stay</custom>\r\n";
        let p = Projection::parse(m.schema(), raw.into()).unwrap();
        for label in ["普通", "引用"] {
            let byte = raw.find(label).unwrap();
            let end = byte + label.len();
            let from = p.rich_position(byte).unwrap();
            let to = p.rich_position(end).unwrap();
            let state =
                EditorState::create(EditorStateConfig::new(m.schema().clone()).doc(p.doc.clone()))
                    .unwrap();
            let mut tr = state.tr();
            tr.set_stored_marks(Some(vec![]));
            tr.insert_text("甲", Some(from), Some(to));
            p.inherit_replacement_link(&mut tr).unwrap();
            assert!(
                tr.steps.len() > 1,
                "link inheritance uses the real added mark step"
            );
            let (next, applied) = state.apply_transaction(tr).unwrap();
            let expected_edit = (byte..end, "甲".to_owned());
            assert_eq!(
                local_patch::block_patch(&p, 0, next.doc()),
                Some(expected_edit.clone())
            );
            assert_eq!(
                p.transaction_edits(next.doc(), &applied).unwrap(),
                vec![expected_edit]
            );
            let mut result = raw.to_owned();
            result.replace_range(byte..end, "甲");
            assert_eq!(
                Projection::parse(m.schema(), result).unwrap().doc,
                *next.doc()
            );
        }
    }
    #[test]
    fn editable_equations_and_footnotes_preserve_custom_source_blocks() {
        let m = manager();
        let raw = "anchor\n\n$x_1 + y^2$\n\n$$\na + b = c\n$$\n\ntext[^note]\n\n[^note]: note body\n\n::: custom\nopaque body\n:::\n\nend\n";
        let p = Projection::parse(m.schema(), raw.into()).unwrap();
        let literal: Vec<_> = p
            .blocks
            .iter()
            .filter(|b| b.opaque)
            .map(|b| b.node.text_content())
            .collect();
        for (index, raw_formula, display) in
            [(1, "$x_1 + y^2$", false), (2, "$$\na + b = c\n$$", true)]
        {
            let block = &p.blocks[index];
            assert!(!block.opaque);
            let atom = block.node.child(0);
            assert_eq!(atom.ty().name(), super::equations::NODE);
            assert_eq!(atom.attrs()["source"], raw_formula);
            assert_eq!(atom.attrs()["display"], display);
            assert_eq!(&p.source[block.source.clone()], raw_formula);
        }
        assert!(
            literal
                .iter()
                .any(|text| text == "::: custom\nopaque body\n:::")
        );
        assert_eq!(
            footnotes::id_of_reference(p.blocks[3].node.child(1)),
            Some("note")
        );
        assert_eq!(p.blocks[4].node.text_content(), "[^note]: note body");
        assert!(!p.blocks[4].opaque);
        assert_eq!(p.source, raw);
    }
    #[test]
    fn whole_link_label_replacement_preserves_resource_before_source_patch() {
        let m = manager();
        for raw in [
            "[apple](<https://example.invalid/inline> \"keep title\")",
            "+ [ ] **outer**\n  + [X] [apple](./target \"keep\")\n  + third",
        ] {
            let p = Projection::parse(m.schema(), raw.into()).unwrap();
            let state =
                EditorState::create(EditorStateConfig::new(m.schema().clone()).doc(p.doc.clone()))
                    .unwrap();
            let from = p.rich_position(raw.find("apple").unwrap()).unwrap();
            let to = p.rich_position(raw.find("apple").unwrap() + 5).unwrap();
            let mut tr = state.tr();
            tr.insert_text("Apple", Some(from), Some(to));
            p.inherit_replacement_link(&mut tr).unwrap();
            let (next, applied) = state.apply_transaction(tr).unwrap();
            let mut found = false;
            next.doc().descendants(&mut |node, _, _, _| {
                found |= node.text() == Some("Apple")
                    && node.marks().iter().any(|m| m.ty.name() == "link");
                true
            });
            assert!(found);
            let mut result = raw.to_owned();
            for (range, text) in p
                .transaction_edits(next.doc(), &applied)
                .unwrap()
                .into_iter()
                .rev()
            {
                result.replace_range(range, &text);
            }
            assert_eq!(result, raw.replacen("apple", "Apple", 1));
        }
    }
    #[test]
    fn opaque_source_is_editable_but_never_serialized_as_code_fence() {
        let m = manager();
        let p = Projection::parse(m.schema(), "<custom>保留</custom>\r\n".into()).unwrap();
        assert!(p.blocks[0].opaque);
        let n = edited(&p, 9, 11, "更新");
        let raw = apply(&p, &n);
        assert_eq!(raw, "<custom>更新</custom>\r\n");
    }
    #[test]
    fn hundred_projection_switches_leave_owner_token_history_and_dirty_unchanged() {
        use texzi_document::*;
        let m = manager();
        let raw = "\u{feff}# 甲😀\r\n\n未知 <widget data-x='a'/>\n";
        let mut store = Store::new(HistoryBudget::default());
        let s = store.open_utf8(raw, Profile::default(), false).unwrap();
        let dirty = store.dirty(s.doc).unwrap();
        let depth = store.history_depth(s.doc).unwrap();
        for _ in 0..100 {
            let p = Projection::parse(m.schema(), s.body.source().to_string()).unwrap();
            assert!(p.patch(&p.doc).unwrap().is_none());
            assert_eq!(p.source, s.body.source().to_string());
        }
        let after = store.snapshot(s.doc).unwrap();
        assert_eq!(s.revision, after.revision);
        assert_eq!(s.token, after.token);
        assert_eq!(dirty, store.dirty(s.doc).unwrap());
        assert_eq!(depth, store.history_depth(s.doc).unwrap());
    }
    #[test]
    fn rich_local_patch_uses_shared_history_and_source_view_can_undo_raw_eols() {
        use texzi_document::*;
        let m = manager();
        let raw = "# 甲😀\r\n\r\n<custom>keep</custom>\n\n末尾\r";
        let mut store = Store::new(HistoryBudget::default());
        let s = store.open_utf8(raw, Profile::default(), false).unwrap();
        let set = SelectionSet::caret(&s, 0);
        let source = store
            .open_view(
                s.doc,
                ModeTag::Source,
                set.clone(),
                set.selections[0].head,
                0,
            )
            .unwrap();
        let rich = store
            .open_view(s.doc, ModeTag::Rich, set.clone(), set.selections[0].head, 0)
            .unwrap();
        let p = Projection::parse(m.schema(), s.body.source().to_string()).unwrap();
        let n = edited(&p, 2, 4, "乙");
        let edits = p.source_edits(&n).unwrap();
        let caret = edits[0].0.start + edits[0].1.len();
        let plan = store
            .plan_view_edits(
                rich.id,
                s.revision,
                rich.epoch,
                edits,
                vec![(caret, caret)],
                0,
                InputKind::Structural,
                0,
            )
            .unwrap();
        let r = store.submit_view(plan).unwrap();
        assert_eq!(
            r.snapshot.body.to_utf8(),
            raw.replacen("😀", "乙", 1).as_bytes()
        );
        assert_eq!(store.history_depth(s.doc).unwrap(), (1, 0));
        let v = store.view(source.id).unwrap();
        store.undo_view(v.id, v.epoch).unwrap();
        let undone = store.snapshot(s.doc).unwrap();
        assert_eq!(undone.body.to_utf8(), raw.as_bytes());
        assert_eq!(undone.token, s.token);
        let v = store.view(rich.id).unwrap();
        store.redo_view(v.id, v.epoch).unwrap();
        assert_eq!(
            store.snapshot(s.doc).unwrap().body.to_utf8(),
            raw.replacen("😀", "乙", 1).as_bytes()
        );
    }
    #[test]
    fn frozen_corpus_noop_preserves_every_source_byte_and_gap() {
        let m = manager();
        let cases = [
            include_str!("../tests/fixtures/markdown/code-fences.md"),
            include_str!("../tests/fixtures/markdown/escaped-inline.md"),
            include_str!("../tests/fixtures/markdown/images.md"),
            include_str!("../tests/fixtures/markdown/links.md"),
            include_str!("../tests/fixtures/markdown/list-style.md"),
            include_str!("../tests/fixtures/markdown/mixed-known.md"),
            include_str!("../tests/fixtures/markdown/no-final-newline.md"),
            include_str!("../tests/fixtures/markdown/opaque-extension.md"),
            include_str!("../tests/fixtures/markdown/opaque-html.md"),
            include_str!("../tests/fixtures/markdown/setext-and-tabs.md"),
            include_str!("../tests/fixtures/markdown/table-pipes.md"),
            include_str!("../tests/fixtures/markdown/unclosed-fence.md"),
        ];
        for raw in cases {
            for _ in 0..100 {
                let p = Projection::parse(m.schema(), raw.into()).unwrap();
                assert_eq!(p.source.as_bytes(), raw.as_bytes());
                assert!(p.patch(&p.doc).unwrap().is_none());
                let mut cursor = 0;
                for b in &p.blocks {
                    assert!(b.source.start >= cursor && b.source.end <= raw.len());
                    assert!(
                        raw.is_char_boundary(b.source.start) && raw.is_char_boundary(b.source.end)
                    );
                    cursor = b.source.end;
                }
            }
        }
    }
}
fn contains_opaque<'a>(
    n: &'a mdast::Node,
    in_table_cell: bool,
    table_inline_spans: &mut Vec<&'a mdast::Node>,
) -> bool {
    if table_inline::node_name(n, in_table_cell).is_some() {
        if n.position().is_some() {
            table_inline_spans.push(n);
            return false;
        }
        return true;
    }
    matches!(
        n,
        mdast::Node::Html(_)
            | mdast::Node::Math(_)
            | mdast::Node::InlineMath(_)
            | mdast::Node::Definition(_)
            | mdast::Node::FootnoteDefinition(_)
            | mdast::Node::FootnoteReference(_)
    ) || n.children().is_some_and(|children| {
        let in_table_cell = in_table_cell || matches!(n, mdast::Node::TableCell(_));
        children
            .iter()
            .any(|child| contains_opaque(child, in_table_cell, table_inline_spans))
    })
}
fn single_text_patch(b: &Block, next: &Node, source: &str) -> Option<(Range<usize>, String)> {
    // Descend unchanged wrappers (list/table/marks) and require exactly one
    // changed text leaf. Everything outside its verified raw range stays raw.
    fn changed<'a>(a: &'a Node, z: &'a Node, out: &mut Vec<(&'a str, &'a str)>) -> Option<()> {
        if a == z {
            return Some(());
        }
        if !a.same_markup(z) {
            return None;
        }
        if let (Some(x), Some(y)) = (a.text(), z.text()) {
            out.push((x, y));
            return Some(());
        }
        if a.child_count() != z.child_count() {
            return None;
        }
        for i in 0..a.child_count() {
            changed(a.child(i), z.child(i), out)?;
        }
        Some(())
    }
    let mut leaves = Vec::new();
    changed(&b.node, next, &mut leaves)?;
    if leaves.len() != 1 {
        return None;
    }
    let (old, new) = leaves[0];
    let at = raw_text_start(b, old, source)?;
    Some((
        b.source.start + at..b.source.start + at + old.len(),
        new.into(),
    ))
}

fn adjacent_empty_fence_at(b: &Block, source: &str) -> Option<usize> {
    if b.opaque || b.node.ty().name() != "codeBlock" || b.node.content().size() != 0 {
        return None;
    }
    let raw = source.get(b.source.clone())?;
    let (opening, closing) = raw.split_once('\n')?;
    // Runtime projections have canonical LF; do not reinterpret raw CR bytes.
    if raw.contains('\r') || closing.contains('\n') {
        return None;
    }
    fenced_input::is_pair(opening, closing).then_some(b.source.start + opening.len() + 1)
}

fn fenced_content_start(b: &Block, text: &str, source: &str) -> Option<usize> {
    let same_text = (b.node.child_count() == 0 && text.is_empty())
        || (b.node.child_count() == 1 && b.node.child(0).text() == Some(text));
    if b.opaque || b.node.ty().name() != "codeBlock" || !same_text {
        return None;
    }
    let raw = &source[b.source.clone()];
    let first = raw.split('\n').next()?.trim_start();
    if !first.starts_with("```") && !first.starts_with("~~~") {
        return None;
    }
    let at = raw.find('\n')? + 1;
    (raw.get(at..at + text.len()) == Some(text)).then_some(at)
}
fn top_level_fence_indent(source: &str, marker: usize) -> usize {
    let Some((before, after)) = source.split_at_checked(marker) else {
        return 0;
    };
    if !after.starts_with("```") && !after.starts_with("~~~") {
        return 0;
    }
    let indent = before.rsplit('\n').next().unwrap_or("");
    if indent.len() <= 3 && indent.bytes().all(|b| b == b' ') {
        indent.len()
    } else {
        0
    }
}
fn raw_text_start(b: &Block, text: &str, source: &str) -> Option<usize> {
    if let Some(at) = fenced_content_start(b, text, source) {
        return Some(at);
    }
    let content = b.table_source_span(source);
    let mut matches = source.get(content.clone())?.match_indices(text);
    let (at, _) = matches.next()?;
    matches
        .next()
        .is_none()
        .then_some(content.start - b.source.start + at)
}
fn empty_position(b: &Block, source: &str) -> Option<usize> {
    if b.node.ty().name() == "codeBlock" && !b.opaque {
        return fenced_content_start(b, "", source).map(|at| b.source.start + at);
    }
    if b.node.ty().name() == "heading" {
        let raw = source.get(b.source.clone())?;
        let indent = raw.bytes().take_while(|b| *b == b' ').count();
        let run = raw[indent..].bytes().take_while(|b| *b == b'#').count();
        if run > 0 {
            let after = indent + run;
            let spacing = raw[after..]
                .bytes()
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count();
            return Some(b.source.start + after + spacing);
        }
    }
    Some(b.source.start)
}

fn task_toggle_edits(
    b: &Block,
    next: &Node,
    source: &str,
) -> Result<Option<Vec<SourceEdit>>, String> {
    fn walk(a: &Node, z: &Node, index: &mut usize, changed: &mut Vec<(usize, bool, bool)>) -> bool {
        if a.ty().name() != z.ty().name()
            || a.text() != z.text()
            || a.child_count() != z.child_count()
        {
            return false;
        }
        let task = a.ty().name() == "taskItem";
        let ordinal = *index;
        if task {
            *index += 1;
        }
        if !a.same_markup(z) {
            if !task || a.marks() != z.marks() {
                return false;
            }
            let mut old = a.attrs().clone();
            let mut new = z.attrs().clone();
            let Some(x) = old.remove("checked").and_then(|v| v.as_bool()) else {
                return false;
            };
            let Some(y) = new.remove("checked").and_then(|v| v.as_bool()) else {
                return false;
            };
            if old != new || x == y {
                return false;
            }
            changed.push((ordinal, x, y));
        }
        (0..a.child_count()).all(|i| walk(a.child(i), z.child(i), index, changed))
    }
    let mut change = Vec::new();
    if !walk(&b.node, next, &mut 0, &mut change) {
        return Ok(None);
    }
    if change.is_empty() {
        return Ok(None);
    }
    fn tasks(n: &mdast::Node, out: &mut Vec<(usize, bool)>) {
        if let mdast::Node::ListItem(item) = n {
            if let (Some(done), Some(p)) = (item.checked, item.position.as_ref()) {
                out.push((p.start.offset, done));
            }
        }
        if let Some(children) = n.children() {
            for child in children {
                tasks(child, out);
            }
        }
    }
    let raw = &source[b.source.clone()];
    let mut ast = parse_import_gfm(raw).map_err(message)?;
    list_items::recognize_empty_tasks(&mut ast, raw);
    let mut items = Vec::new();
    tasks(&ast, &mut items);
    change
        .into_iter()
        .map(|(ordinal, old, new)| {
            let &(start, done) = items
                .get(ordinal)
                .ok_or("任务标记源位置不可映射，原文未变")?;
            if done != old {
                return Err("任务标记源状态不一致，原文未变".into());
            }
            let line = raw[start..].split('\n').next().unwrap_or("");
            // Bind the marker to the actual list prefix; never search the item's text.
            let bullet = line.trim_start_matches(|c| c == ' ' || c == '\t');
            if !bullet
                .as_bytes()
                .first()
                .is_some_and(|b| matches!(*b, b'-' | b'+' | b'*'))
            {
                return Err("任务列表前缀不可映射，原文未变".into());
            }
            let spacing = &bullet[1..];
            if !spacing
                .as_bytes()
                .first()
                .is_some_and(|b| *b == b' ' || *b == b'\t')
            {
                return Err("任务列表间隔不可映射，原文未变".into());
            }
            let task = spacing.trim_start_matches(|c| c == ' ' || c == '\t');
            let matches = if old {
                task.starts_with("[x]") || task.starts_with("[X]")
            } else {
                task.starts_with("[ ]")
            };
            if !matches
                || !task
                    .as_bytes()
                    .get(3)
                    .is_none_or(|b| *b == b' ' || *b == b'\t')
            {
                return Err("任务标记源语法不可映射，原文未变".into());
            }
            let marker = line.len() - task.len();
            let at = b.source.start + start + marker + 1;
            Ok((at..at + 1, if new { "x" } else { " " }.into()))
        })
        .collect::<Result<Vec<_>, String>>()
        .map(Some)
}

fn task_selection_edits(
    p: &Projection,
    next: &Node,
) -> Result<(Vec<SourceEdit>, Projection), String> {
    let mismatch = "任务选区的源码已变化，原文未变";
    if p.blocks.len() != next.child_count() {
        return Err(mismatch.into());
    }
    let mut edits = Vec::new();
    for (index, block) in p.blocks.iter().enumerate() {
        let after = next.child(index);
        if &block.node != after {
            edits.extend(task_toggle_edits(block, after, &p.source)?.ok_or(mismatch)?);
        }
    }
    let mut raw = p.source.clone();
    for (range, value) in edits.iter().rev() {
        raw.replace_range(range.clone(), value);
    }
    let verified = Projection::parse_live(next, raw)?;
    if &verified.doc != next {
        return Err(mismatch.into());
    }
    Ok((edits, verified))
}

#[cfg(test)]
thread_local! {
    pub(crate) static FULL_PARSE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static TABLE_AST_REUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
