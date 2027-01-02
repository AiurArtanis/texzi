//! Read-only Markdown export. Use the same source coordinates that guard editing.
use super::{Block, Projection, parse_options, table_structures};
use markdown::mdast;
use nsh_base::rich_editor::{
    state::EditorState,
    tables::{CellSelection, selected_rect},
};
use std::ops::Range;
use texzi_document::Body;

const UNMAPPED: &str = "此选区缺少精确的 Markdown 源范围，可切换到源码复制";

#[cfg(all(test, windows))]
mod node_tests;

impl Projection {
    /// Whether text can take the place of a range without leaving a mark, link
    /// or code span of the same block half open. Several blocks are joined with
    /// their marks closed.
    pub(crate) fn whole_marks(&self, range: &Range<usize>) -> bool {
        let Some(block) = self
            .blocks
            .iter()
            .find(|block| block.source.start <= range.start && range.end <= block.source.end)
        else {
            return true;
        };
        let raw = &self.source[block.source.clone()];
        let mut edges = Edges::default();
        match super::import_format().parse_mdast(raw, &parse_options()) {
            Ok(ast) => edges.collect(&ast, raw, block.source.start, range),
            Err(_) => return false,
        }
        !edges.cut
    }

    /// The selection as Markdown that can stand on its own. The blocks that it
    /// begins in and leaves keep what opens them, and the prefixes of a
    /// container around all of it stay behind. Code and rows that have no such
    /// form come as they are. Line endings are the authored ones.
    pub(crate) fn markdown_clip(&self, state: &EditorState, body: &Body) -> Result<String, String> {
        let copied = self.markdown_copy(state, body)?;
        Ok(self.standing(state, &copied)?.unwrap_or(copied))
    }

    /// The same for a paste in this editor, where a whole heading stays one.
    /// `None` if the Markdown would read as something else there.
    pub(crate) fn own_clip(
        &self,
        state: &EditorState,
        body: &Body,
    ) -> Result<Option<String>, String> {
        let selection = state.selection();
        let (from, to) = (selection.resolved_from(), selection.resolved_to());
        if selection.as_text().is_some()
            && !selection.empty()
            && from.same_parent(&to)
            && from.parent().ty().name() == "heading"
            && from.parent_offset == 0
            && to.parent_offset == to.parent().content().size()
            && let Some(at) = self.source_position(selection.from())
            && let Some(heading) = texzi_markdown::edit::heading_at(&self.source, at)
        {
            return Ok(Some(heading));
        }
        let copied = self.markdown_copy(state, body)?;
        self.standing(state, &copied)
    }

    fn standing(&self, state: &EditorState, copied: &str) -> Result<Option<String>, String> {
        let selection = state.selection();
        if selection.empty()
            || selection.is_all()
            || selection.as_node().is_some()
            || selection.as_custom::<CellSelection>().is_some()
        {
            return Ok(Some(copied.to_owned()));
        }
        let (range, _) = self.text_span(state)?;
        let clip = texzi_markdown::edit::clip(&self.source, range);
        // Every later line of the copy is a line of the source.
        Ok(clip
            .filter(|clip| clip.cuts.len() == copied.matches('\n').count())
            .map(|clip| clip.apply(copied)))
    }

    pub(crate) fn markdown_copy(&self, state: &EditorState, body: &Body) -> Result<String, String> {
        let selection = state.selection();
        if state.doc() != &self.doc {
            return Err(UNMAPPED.into());
        }
        if selection.as_custom::<CellSelection>().is_some() {
            let rect = selected_rect(state).ok_or(UNMAPPED)?;
            let block = self
                .blocks
                .get(selection.resolved_head().index(0))
                .filter(|b| b.node == rect.table)
                .ok_or(UNMAPPED)?;
            return table_structures::copy_rectangle(block, &self.source, rect.rect, body);
        }
        if selection.empty() || selection.is_all() {
            return body
                .source_spelling(0..body.len_bytes())
                .ok_or_else(|| UNMAPPED.into());
        }
        let start = selection.resolved_from();
        let first = start.index(0);
        let first_block = self.blocks.get(first).ok_or(UNMAPPED)?;
        if let Some(selected) = selection.as_node() {
            let node = selected.node();
            if start.depth == 0 && &first_block.node == node {
                // The point before this block is also the preceding block's end.
                // Only the parser's span belongs to the selected object.
                return body
                    .source_spelling(first_block.source.clone())
                    .ok_or_else(|| UNMAPPED.into());
            }
            if node.is_inline() && node.is_leaf() {
                let at = selection
                    .from()
                    .checked_sub(start.before(1))
                    .ok_or(UNMAPPED)?;
                let unit = first_block.text_map.unit_at(at).ok_or(UNMAPPED)?;
                if unit.rich != (at..at + node.node_size())
                    || start.node_after().as_ref() != Some(node)
                {
                    return Err(UNMAPPED.into());
                }
                // Two neighboring inline atoms can share a rich caret, yet
                // have distinct Markdown boundaries on either side of a mark.
                return self.copy_marked_span(body, unit.source.clone(), &[first_block]);
            }
            let from = self.source_position(selection.from()).ok_or(UNMAPPED)?;
            let to = self.source_position(selection.to()).ok_or(UNMAPPED)?;
            return body
                .source_spelling(from..to)
                .ok_or_else(|| UNMAPPED.into());
        }
        let (range, blocks) = self.text_span(state)?;
        self.copy_marked_span(body, range, &blocks)
    }

    /// The bytes between the ends of selected text, and the blocks they are in.
    fn text_span(&self, state: &EditorState) -> Result<(Range<usize>, Vec<&Block>), String> {
        let selection = state.selection();
        let start = selection.resolved_from();
        let first = start.index(0);
        let first_block = self.blocks.get(first).ok_or(UNMAPPED)?;
        let end = selection.resolved_to();
        let last = end.index(0);
        let last_block = self.blocks.get(last).ok_or(UNMAPPED)?;
        // An inline atom and adjacent marked text can share this caret. Pick
        // the source unit inside the selection, on the correct side of it.
        let endpoint = |block: &Block, absolute: usize, base: usize, start: bool| {
            let local = absolute.checked_sub(base)?;
            let map = &block.text_map;
            let selected = if start {
                map.unit_at(local)
                    .filter(|u| u.rich.start == local)
                    .map(|u| u.source.start)
            } else {
                local
                    .checked_sub(1)
                    .and_then(|i| map.unit_at(i))
                    .filter(|u| u.rich.end == local)
                    .map(|u| u.source.end)
            };
            selected
                .or_else(|| {
                    let boundaries = map.source_positions(local);
                    if start {
                        boundaries.last().copied()
                    } else {
                        boundaries.first().copied()
                    }
                })
                .or_else(|| self.source_position(absolute))
        };
        let mut a =
            endpoint(first_block, selection.from(), start.before(1), true).ok_or(UNMAPPED)?;
        let mut b = endpoint(last_block, selection.to(), end.before(1), false).ok_or(UNMAPPED)?;
        if first != last {
            if start.parent_offset == 0 && start.depth == 1 {
                a = first_block.source.start;
            }
            if end.depth == 1 && end.parent_offset == end.parent().content().size() {
                b = last_block.source.end;
            }
        }
        let range = a..b;
        let blocks = if first == last {
            vec![first_block]
        } else {
            vec![first_block, last_block]
        };
        Ok((range, blocks))
    }

    fn copy_marked_span(
        &self,
        body: &Body,
        range: Range<usize>,
        blocks: &[&Block],
    ) -> Result<String, String> {
        let mut edges = Edges::default();
        let mut wiki_fragments = Vec::new();
        let mut whole_ast = None;
        for block in blocks.iter().copied().filter(|b| !b.opaque) {
            super::wiki_projection::copy_fragments(block, &range, body, &mut wiki_fragments)
                .ok_or(UNMAPPED)?;
            let raw = self.source.get(block.source.clone()).ok_or(UNMAPPED)?;
            // Definitions can live in a separate block. Reuse one parse for
            // both endpoints when the selection could include a reference.
            if raw.contains('[') && self.blocks.len() > 1 {
                if whole_ast.is_none() {
                    whole_ast = Some(
                        super::import_format()
                            .parse_mdast(&self.source, &parse_options())
                            .map_err(|_| UNMAPPED)?,
                    );
                }
                for node in whole_ast
                    .as_ref()
                    .and_then(mdast::Node::children)
                    .into_iter()
                    .flatten()
                {
                    if node
                        .position()
                        .is_some_and(|p| block.source.contains(&p.start.offset))
                    {
                        edges.collect(node, &self.source, 0, &range);
                    }
                }
            } else {
                let ast = super::import_format()
                    .parse_mdast(raw, &parse_options())
                    .map_err(|_| UNMAPPED)?;
                edges.collect(&ast, raw, block.source.start, &range);
            }
        }
        let mut out = String::new();
        edges.open.sort_by_key(|t| t.start);
        edges.close.sort_by_key(|t| t.start);
        for span in edges.open {
            out.push_str(&body.source_spelling(span).ok_or(UNMAPPED)?);
        }
        let mut at = range.start;
        for (span, fragment) in wiki_fragments {
            out.push_str(&body.source_spelling(at..span.start).ok_or(UNMAPPED)?);
            out.push_str(&fragment);
            at = span.end;
        }
        out.push_str(&body.source_spelling(at..range.end).ok_or(UNMAPPED)?);
        for span in edges.close {
            out.push_str(&body.source_spelling(span).ok_or(UNMAPPED)?);
        }
        Ok(out)
    }
}

// Complete a clipped inline mark using its own authored delimiters, target
// and title. The selected text and line endings come from the original Body.
#[derive(Default)]
struct Edges {
    open: Vec<Range<usize>>,
    close: Vec<Range<usize>>,
    /// The selection starts inside a mark and ends outside, or the reverse.
    cut: bool,
}

/// At a caret strictly inside a run, the same authored edges used by
/// Markdown copy can close the left paragraph and reopen the right one.
/// A split must never duplicate an unrelated link, HTML or code delimiter.
pub(super) fn underline_split(raw: &str, at: usize, marks: usize) -> Option<String> {
    let ast = super::import_format()
        .parse_mdast(raw, &parse_options())
        .ok()?;
    let [mdast::Node::Paragraph(_)] = ast.children()?.as_slice() else {
        return None;
    };
    let mut edges = Edges::default();
    edges.collect(&ast, raw, 0, &(at..at));
    if edges.open.len() != marks || edges.close.len() != marks {
        return None;
    }
    edges.open.sort_by_key(|s| s.start);
    edges.close.sort_by_key(|s| s.start);
    let mut underlined = false;
    for (left, right) in edges.open.iter().zip(edges.close.iter().rev()) {
        match (raw.get(left.clone())?, raw.get(right.clone())?) {
            ("<u>", "</u>") => underlined = true,
            (a @ ("*" | "**" | "_" | "__"), b) if a == b => (),
            _ => return None,
        }
    }
    if !underlined {
        return None;
    }
    let mut separator = String::new();
    for close in edges.close {
        separator.push_str(raw.get(close)?);
    }
    separator.push_str("\n\n");
    for open in edges.open {
        separator.push_str(raw.get(open)?);
    }
    Some(separator)
}

impl Edges {
    fn mark(&mut self, left: Range<usize>, right: Range<usize>, sel: &Range<usize>) {
        let starts = left.end <= sel.start && sel.start < right.start;
        let ends = left.end < sel.end && sel.end <= right.start;
        self.cut |= starts != ends;
        if starts {
            self.open.push(left.clone());
        }
        if ends {
            self.close.push(right);
        }
    }

    fn collect(&mut self, ast: &mdast::Node, raw: &str, base: usize, sel: &Range<usize>) {
        let Some(pos) = ast.position() else {
            return;
        };
        let (left, right) = (pos.start.offset, pos.end.offset);
        if base + right <= sel.start || base + left >= sel.end {
            return;
        }
        let authored = match ast {
            mdast::Node::Strong(_)
            | mdast::Node::Emphasis(_)
            | mdast::Node::Delete(_)
            | mdast::Node::Link(_)
            | mdast::Node::LinkReference(_) => ast.children().and_then(|v| {
                Some((
                    v.first()?.position()?.start.offset,
                    v.last()?.position()?.end.offset,
                ))
            }),
            mdast::Node::InlineCode(_) => raw.get(left..right).and_then(|s| {
                let fence = s.bytes().take_while(|&b| b == 96).count();
                let text = s.get(fence..s.len().checked_sub(fence)?)?;
                let pad = usize::from(
                    text.starts_with(' ')
                        && text.ends_with(' ')
                        && !text.trim_matches(' ').is_empty(),
                );
                (fence > 0).then_some((left + fence + pad, right - fence - pad))
            }),
            _ => None,
        };
        if let Some((inside, end)) = authored {
            self.mark(base + left..base + inside, base + end..base + right, sel);
        }
        if let Some(children) = ast.children() {
            let mut underline = Vec::new();
            for child in children {
                if let mdast::Node::Html(h) = child
                    && let Some(pos) = child.position()
                {
                    let tag = base + pos.start.offset..base + pos.end.offset;
                    match h.value.as_str() {
                        "<u>" => underline.push(tag),
                        "</u>" => {
                            if let Some(open) = underline.pop() {
                                self.mark(open, tag, sel);
                            }
                        }
                        _ => (),
                    }
                }
                self.collect(child, raw, base, sel);
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use crate::quiet_input_tests::run_case;
    use serde_json::json;
    #[test]
    fn windows_code_binding_is_separate_from_markdown_copy() {
        for (source, steps, expected) in [
            ("A ‹xy› Z", json!([{"key":"ctrl+shift+c"}]), "A `xy` Z"),
            (
                "A |Z",
                json!([{"key":"ctrl+shift+c","unpublished":true},{"text":"q"}]),
                "A `q`Z",
            ),
        ] {
            run_case(
                &json!({"id":"pc-inline-code","source":source,"steps":steps,"final":expected}),
                "\n",
            );
        }
    }

    #[test]
    fn clipboard_payload_keeps_spelling_line_endings_and_owner_state() {
        let raw = "A &amp; **bold**\r\n\r次 __字__\n\n[x]: <p a>";
        let norm = raw.replace("\r\n", "\n").replace('\r', "\n");
        run_case(
            &json!({"id":"copy-full","source":norm,"originalDisk":format!("\u{feff}{raw}"),"caretByte":1,"key":"copy-markdown","clipboard":raw}),
            "\n",
        );
        for (ranges, expected) in [
            (json!([[0, 0]]), "AB\r\nCD\rEF"),
            (json!([[2, 0], [6, 8]]), "AB\nEF"),
        ] {
            run_case(
                &json!({"id":"copy-source","source":"AB\nCD\nEF","originalDisk":"AB\r\nCD\rEF","caretByte":0,"key":"copy-markdown-source","clipboard":expected,"ranges":ranges}),
                "\n",
            );
        }
        for eol in ["\n", "\r\n"] {
            for (source, expected) in [
                ("head\n\n__ab‹中›cd__ tail", "__中__"),
                ("head [l‹ab›el][ref] x\n\n[ref]: <a>", "[ab][ref]"),
                ("head <u>__a‹中›b__</u> tail", "<u>__中__</u>"),
                ("head __<u>a‹中›b</u>__ tail", "__<u>中</u>__"),
                ("A ‹&amp;  \\*› z", "&amp;  \\*"),
                ("head [l‹ab›el](<p a> 'title') x", "[ab](<p a> 'title')"),
                ("A ‹**bold**\n\n段› x", "**bold**\n\n段"),
            ] {
                // The rich caret can only be marked inside visible textual spans.
                let source = source.replace("‹**bold**", "**‹bold**");
                run_case(
                    &json!({"id":"copy-range","source":source,"key":"copy-markdown","clipboard":expected.replace('\n',eol)}),
                    eol,
                );
            }
            let grid =
                "| A | B | C |\n| --- | :----: | ----: |\n| a | __b__ | c |\n| d | e | &amp; |";
            let sub = "| __b__ | c |\n| :----: | ----: |\n| e | &amp; |";
            run_case(
                &json!({"id":"copy-cells","source":grid,"caretByte":2,"tableRectangle":[0,1,1,2,2],"key":"copy-markdown","clipboard":sub.replace('\n',eol)}),
                eol,
            );
        }
    }
}
