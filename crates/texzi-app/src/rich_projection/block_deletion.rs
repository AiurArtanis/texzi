//! Source edits for textblock joins and for deleting or demoting empty headings. Each
//! candidate is anchored to the old step range and reparsed in context.
use super::{Block, Projection, SourceEdit};
use nsh_base::rich_editor::{
    model::Node,
    state::{EditorState, TextSelection, Transaction, TransactionOrigin},
    transform::{ReplaceAroundStep, ReplaceStep, Step, Transform},
};
use std::ops::Range;

pub(super) fn edit(
    projection: &Projection,
    next: &Node,
    step: &dyn Step,
) -> Option<(Vec<SourceEdit>, Projection)> {
    let (edit, parsed) = if let Some(step) = step.as_any().downcast_ref::<ReplaceStep>() {
        if step.slice.size() != 0 {
            return None;
        }
        if projection.blocks.len() == next.child_count() + 1 {
            if let Some(joined) = join(projection, next, step, None) {
                return Some(joined);
            }
            remove(projection, next, step)
        } else {
            clear_setext(projection, next, step)
        }
    } else {
        demote(projection, next, step.as_any().downcast_ref()?)
    }?;
    Some((vec![edit], parsed))
}

impl Projection {
    /// Deleting the entire text leaf is not a selection of the surrounding
    /// Markdown. Keep invisible padding, or the fence and its language.
    /// An indented block with no text, unlike a fence, becomes a paragraph.
    pub(crate) fn selected_body(
        &self,
        old: &EditorState,
        tr: &mut Transaction,
    ) -> Option<Range<usize>> {
        let selection = old.selection();
        if selection.empty() || tr.get_meta("composition").is_some() {
            return None;
        }
        let [step] = tr.steps.as_slice() else {
            return None;
        };
        let step = step.as_any().downcast_ref::<ReplaceStep>()?;
        if step.structure
            || step.slice.open_start != 0
            || step.slice.open_end != 0
            || (step.from, step.to) != (selection.from(), selection.to())
            || old.doc() != &self.doc
        {
            return None;
        }
        // AllSelection replaces the top-level range with the schema's empty
        // paragraph. Authorize the same checked block span as typing over it,
        // including Cut, never infer this intent from the resulting tree.
        if selection.is_all() {
            if let [p] = step.slice.content.children()
                && p.ty().name() == "paragraph"
                && p.content().size() == 0
            {
                tr.set_meta(
                    "texziQuietSelectedBlocks",
                    serde_json::json!([selection.from(), selection.to(), ""]),
                );
            }
            return None;
        }
        if selection.as_text().is_none() || step.slice.size() != 0 {
            return None;
        }
        let at = selection.resolved_from();
        if at.depth == 0
            || !at.same_parent(selection.resolved_to())
            || (step.from, step.to) != (at.start(at.depth), at.end(at.depth))
        {
            return None;
        }
        let block = self.blocks.get(at.index(0))?;
        // Selecting all visible text inside a single item or a Setext title
        // does not select its marker. Let the regular one-step writer verify
        // the emptied structure instead of appending NSH's clearDocument.
        if !block.opaque
            && ((at.depth == 1
                && block.node.ty().name() == "heading"
                && self.source.get(block.source.clone())?.contains('\n'))
                || (at.depth >= 3
                    && at.parent().ty().name() == "paragraph"
                    && matches!(at.node(at.depth - 1).ty().name(), "listItem" | "taskItem")))
        {
            tr.set_meta(
                nsh_base::rich_editor::extensions::clear_document::PREVENT_CLEAR_DOCUMENT,
                true.into(),
            );
            return None;
        }
        if at.depth != 1 {
            return None;
        }
        if block.opaque
            || block.node.child_count() != 1
            || !(block.node.ty().name() == "paragraph"
                || self.blocks.len() == 1 && block.node.ty().name() == "codeBlock")
        {
            return None;
        }
        let leaf = block.node.child(0);
        let literal = leaf.text()?;
        if !leaf.marks().is_empty() || literal.contains('\r') {
            return None;
        }
        let a = block.unique_text_source(1)?;
        let b = block.unique_text_source(block.node.node_size() - 1)?;
        if self.source.get(a..b)? != literal {
            return None;
        }
        let (left, right) = if self.blocks.len() == 1 {
            // An isolated fence must reach PREVENT_CLEAR_DOCUMENT below,
            // even when its payload starts with a literal space or tab.
            (
                &self.source[..a],
                self.source[b..]
                    .strip_suffix('\n')
                    .unwrap_or(&self.source[b..]),
            )
        } else {
            (
                &self.source[line_start(&self.source, a)..a],
                self.source[b..].split('\n').next()?,
            )
        };
        if literal.contains('\n') {
            // A complete selection of the sole literal paragraph owns its
            // internal soft breaks. clearDocument may append a markup step
            // even though the empty paragraph is already the target. Keep
            // padding and the final EOL outside this exact, reverified edit.
            return (self.blocks.len() == 1
                && block.node.ty().name() == "paragraph"
                && horizontal(left)
                && horizontal(right))
            .then_some(a..b);
        }
        if horizontal(left) && horizontal(right) && (!left.is_empty() || !right.is_empty()) {
            return Some(a..b);
        }
        let raw = self.source.get(block.source.clone())?;
        if block.node.ty().name() == "codeBlock"
            && (raw.starts_with("```") || raw.starts_with("~~~"))
        {
            // NSH would otherwise append a clearDocument conversion to an
            // empty paragraph just because this is the only visible block.
            tr.set_meta(
                nsh_base::rich_editor::extensions::clear_document::PREVENT_CLEAR_DOCUMENT,
                true.into(),
            );
            return Some(a..b);
        }
        None
    }

    pub(crate) fn clear_body(
        &self,
        next: &EditorState,
        range: Range<usize>,
    ) -> Option<(SourceEdit, Projection)> {
        if !next.selection().empty() || self.rich_position(range.start)? != next.selection().head()
        {
            return None;
        }
        verify(self, next.doc(), range, String::new())
    }

    /// Removing the entire first or last physical line can expose a soft
    /// newline at the paragraph edge. Markdown keeps that newline as layout,
    /// while NSH keeps it in the text leaf. Remove it only from the model.
    /// A lazy continuation can require its own quote prefix after that
    /// newline. Insert the prefix separately so the original EOL survives.
    pub(crate) fn selected_soft_edge(
        &self,
        old: &EditorState,
        next: &EditorState,
        applied: &[Transaction],
    ) -> Option<(Vec<SourceEdit>, Projection, EditorState, Transaction)> {
        let selection = old.selection();
        if selection.empty() || selection.as_text().is_none() || !next.selection().empty() {
            return None;
        }
        let [input] = applied else { return None };
        let [step] = input.steps.as_slice() else {
            return None;
        };
        let step = step.as_any().downcast_ref::<ReplaceStep>()?;
        if step.structure
            || step.slice.size() != 0
            || step.slice.open_start != 0
            || step.slice.open_end != 0
            || input.get_meta("composition").is_some()
            || (step.from, step.to) != (selection.from(), selection.to())
            || next.selection().head() != step.from
        {
            return None;
        }
        let start = selection.resolved_from();
        let end = selection.resolved_to();
        let quote = start.depth > 1
            && (1..start.depth)
                .all(|d| start.node(d).ty().name() == "blockquote" && start.index(d) == 0);
        if (start.depth != 1 && !quote)
            || !start.same_parent(end)
            || start.parent().ty().name() != "paragraph"
        {
            return None;
        }
        let block = self.blocks.get(start.index(0))?;
        if block.opaque {
            return None;
        }
        let first = start.parent_offset == 0;
        let last = end.parent_offset == end.parent().content().size();
        if first == last || (quote && !first) {
            return None;
        }
        let caret = next.selection().resolved_from();
        let (edge, lf) = if first {
            (caret.node_after()?, step.from)
        } else {
            (caret.node_before()?, step.from.checked_sub(1)?)
        };
        if !edge.marks().is_empty()
            || !(if first {
                edge.text()?.starts_with('\n')
            } else {
                edge.text()?.ends_with('\n')
            })
        {
            return None;
        }
        let base = start.before(1);
        let a = block.unique_text_source(step.from.checked_sub(base)?)?;
        let b = block.unique_text_source(step.to.checked_sub(base)?)?;
        let literal = self.source.get(a..b)?;
        let mut prefix = "";
        if first {
            prefix = self.source.get(line_start(&self.source, a)..a)?;
            let mut padding = prefix;
            for _ in 1..start.depth {
                padding = padding.trim_start_matches([' ', '\t']).strip_prefix('>')?;
            }
            if !horizontal(padding) || !self.source[b..].starts_with('\n') {
                return None;
            }
        }
        if literal.is_empty()
            || literal.contains(['\r', '\n'])
            || literal
                != start.parent().content().text_between(
                    start.parent_offset,
                    end.parent_offset,
                    None,
                    None,
                )
            || (last && (b != block.source.end || !self.source[..a].ends_with('\n')))
        {
            return None;
        }
        let mut normalize = next.tr();
        normalize.delete(lf, lf + 1).ok()?;
        normalize.set_selection(TextSelection::create(normalize.doc(), lf, None));
        normalize.set_origin(TransactionOrigin::Input);
        let (state, mut extra) = next.apply_transaction(normalize).ok()?;
        if extra.len() != 1 || state.selection().head() != lf || !state.selection().empty() {
            return None;
        }
        let mut edits = vec![(a..b, String::new())];
        let verified = if let Some((_, parsed)) = verify(self, state.doc(), a..b, String::new()) {
            parsed
        } else if quote {
            // An empty quote line ends lazy continuation. Only the marker
            // may be added, immediately before the original following line.
            let at = b + 1;
            let tail = self.source.get(at..block.source.end)?;
            if tail.trim_start_matches([' ', '\t']).starts_with('>') || tail.is_empty() {
                return None;
            }
            let marker = if tail.starts_with("    ") {
                prefix.trim_end_matches([' ', '\t'])
            } else {
                prefix
            };
            let mut raw = self.source.clone();
            raw.insert_str(at, marker);
            raw.replace_range(a..b, "");
            let parsed = Projection::parse_live(state.doc(), raw).ok()?;
            if &parsed.doc != state.doc() {
                return None;
            }
            edits.push((at..at, marker.into()));
            parsed
        } else {
            return None;
        };
        if verified.source_position(lf).is_none() {
            return None;
        }
        Some((edits, verified, state, extra.pop()?))
    }

    /// A structural join can append an automatic LF-to-hardBreak conversion.
    /// Keep just the join when its original soft line round-trips as Setext.
    pub(crate) fn preserve_setext_soft_line(
        &self,
        tr: &mut Transaction,
        body: &texzi_document::Body,
    ) -> Option<(Vec<SourceEdit>, Projection)> {
        let [first, second] = tr.steps.as_slice() else {
            return None;
        };
        let seam = first.as_any().downcast_ref::<ReplaceStep>()?;
        let conversion = second.as_any().downcast_ref::<ReplaceStep>()?;
        if !seam.structure
            || seam.slice.size() != 0
            || conversion.structure
            || conversion.to.checked_sub(conversion.from) != Some(1)
            || conversion.slice.open_start != 0
            || conversion.slice.open_end != 0
            || conversion.slice.content.child_count() != 1
            || conversion.slice.content.child(0).ty().name() != "hardBreak"
            || tr.selection_set()
            || tr.stored_marks_set()
            || !tr.is_generic()
            || tr.before() != &self.doc
        {
            return None;
        }
        let mut joined = Transform::new(self.doc.clone());
        joined.step(Box::new(seam.clone())).ok()?;
        let verified = join(self, joined.doc(), seam, Some((conversion.from, body)))?;
        // Retain the transaction's revision, origin and lazy selection mapping.
        **tr = joined;
        Some(verified)
    }
}

/// Join adjacent textblocks without serializing their inline content. The
/// surviving heading keeps its closing hashes or Setext underline, including
/// when a selection removes some text on either side of the block boundary.
fn join(
    projection: &Projection,
    next: &Node,
    step: &ReplaceStep,
    soft_line: Option<(usize, &texzi_document::Body)>,
) -> Option<(Vec<SourceEdit>, Projection)> {
    if step.structure && step.to.checked_sub(step.from) != Some(2) {
        return None;
    }
    let left_pos = projection.doc.resolve(step.from).ok()?;
    let right_pos = projection.doc.resolve(step.to).ok()?;
    let index = left_pos.index(0);
    if left_pos.depth != 1 || right_pos.depth != 1 || right_pos.index(0) != index + 1 {
        return None;
    }
    let left = projection.blocks.get(index)?;
    let right = projection.blocks.get(index + 1)?;
    let kind = left.node.ty().name();
    if !matches!(kind, "paragraph" | "heading")
        || !matches!(right.node.ty().name(), "paragraph" | "heading")
        || left.has_source_action()
        || right.has_source_action()
        || (step.structure
            && (left_pos.parent_offset != left.node.content().size()
                || right_pos.parent_offset != 0))
        || !left.node.same_markup(next.child(index))
    {
        return None;
    }
    let source = &projection.source;
    let gap = source.get(left.source.end..right.source.start)?;
    if !gap.contains('\n')
        || !gap
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
    {
        return None;
    }
    let paragraphs = kind == "paragraph" && right.node.ty().name() == "paragraph";
    if soft_line.is_some() && (kind != "heading" || right.node.ty().name() != "paragraph") {
        return None;
    }
    if paragraphs && !step.structure {
        return None;
    }
    if paragraphs {
        let separator = left.source.end..right.source.start;
        if let Some((edit, parsed)) = verify(projection, next, separator, String::new()) {
            return Some((vec![edit], parsed));
        }
    }
    let body = |block: &Block, opening: bool| {
        let raw = source.get(block.source.clone())?;
        let ast = super::parse_import_gfm(raw).ok()?;
        let [node] = ast.children()?.as_slice() else {
            return None;
        };
        let children = match node {
            markdown::mdast::Node::Heading(heading) => &heading.children,
            markdown::mdast::Node::Paragraph(paragraph) => &paragraph.children,
            _ => return None,
        };
        let first = children.first()?;
        let last = children.last()?;
        let start = first.position()?.start.offset;
        let end = last.position()?.end.offset;
        let edge = if opening { first } else { last };
        Some((
            block.source.start + start..block.source.start + end,
            emphasis_delimiter(raw, edge, opening),
            code_edge(raw, edge),
        ))
    };
    let (left_body, left_mark, left_code) = body(left, false)?;
    let (right_body, right_mark, right_code) = body(right, true)?;
    let closing = source.get(left_body.end..left.source.end)?;
    let setext = closing.contains('\n');
    let heading_code = kind == "heading"
        && right.node.ty().name() == "paragraph"
        && !closing.contains('\r')
        && (!setext
            || soft_line.is_some()
            || !source.get(right.source.clone())?.contains(['\n', '\r']))
        && left_pos.parent_offset == left.node.content().size()
        && right_pos.parent_offset == 0
        && left_code.is_some()
        && right_code.is_some();
    if let Some((at, _)) = soft_line {
        if !setext
            || !heading_code
            || right.node.child_count() != 2
            || step.from.checked_add(right.node.child(0).node_size())? != at
            || !right.node.child(1).text()?.starts_with('\n')
        {
            return None;
        }
    }
    if paragraphs || heading_code {
        if (paragraphs && left.source.end != left_body.end)
            || right.source.start != right_body.start
        {
            return None;
        }
        if let (Some(a), Some(b)) = (left_code, right_code) {
            let mut edits = Vec::new();
            let start = left.source.start + a.payload.start;
            let end = right.source.start + b.payload.end;
            let seam = left.source.start + a.payload.end..right.source.start + b.payload.start;
            let first = source.get(start..seam.start)?;
            let last = source.get(seam.end..end)?;
            // Joining two payloads can create a matching run across the seam.
            let payload = [first, last].concat();
            let mut width = a.width.max(b.width);
            let runs = || payload.split(|c| c != '`').map(str::len);
            if runs().any(|n| n == width) {
                width = runs().max()? + 1;
            }
            // A pair of semantic outer spaces needs one additional padding
            // pair, otherwise CommonMark strips those original spaces.
            let padded = a.padding
                || b.padding
                || payload.starts_with(' ')
                    && payload.ends_with(' ')
                    && !payload.trim_matches(' ').is_empty();
            let pad = if padded { " " } else { "" };
            if a.width < width || padded && !a.padding {
                edits.push((
                    start - a.width - usize::from(a.padding)..start,
                    format!("{}{pad}", "`".repeat(width)),
                ));
            }
            if heading_code && setext {
                let tail_start = end + b.width + usize::from(b.padding);
                let tail = source.get(tail_start..right.source.end)?;
                if let Some((_, body)) = soft_line {
                    if !tail.starts_with('\n')
                        || tail[1..].contains(['\n', '\r'])
                        || last.contains(['\n', '\r'])
                        || closing.matches('\n').count() != 1
                    {
                        return None;
                    }
                    // Input inserts the dominant EOL. Leave a minority soft LF
                    // in place and move the underline only if its EOL is safe.
                    if body.uniform_eol().is_none() {
                        let eols = body.eols();
                        let ending = |byte| {
                            let line = body.line_column(byte).ok()?.0.checked_sub(1)?;
                            eols.get(line).copied()
                        };
                        let soft = ending(tail_start)?;
                        if soft != body.dominant_eol() {
                            let (trailing, marker) = closing.split_once('\n')?;
                            let first_lf = left_body.end + trailing.len();
                            let underline = ending(first_lf)?;
                            if underline == soft {
                                // Keep both physical breaks in place. Trailing
                                // space belongs at the end of the joined heading.
                                if !trailing.bytes().all(|byte| matches!(byte, b' ' | b'\t')) {
                                    return None;
                                }
                                edits.push((
                                    seam.start..first_lf,
                                    format!("{last}{pad}{}", "`".repeat(width)),
                                ));
                                edits.push((
                                    first_lf + 1..tail_start,
                                    format!("{}{trailing}", &tail[1..]),
                                ));
                                edits.push((tail_start + 1..right.source.end, marker.to_owned()));
                                return verify_join(source, next, edits);
                            }
                            if underline != body.dominant_eol() {
                                return None;
                            }
                            edits.push((
                                seam.start..tail_start,
                                format!("{last}{pad}{}", "`".repeat(width)),
                            ));
                            edits.push((right.source.end..right.source.end, closing.to_owned()));
                            return verify_join(source, next, edits);
                        }
                    }
                }
                // Leave the underline and its original line ending untouched.
                edits.push((
                    seam.start..left_body.end,
                    format!("{last}{pad}{}{tail}", "`".repeat(width)),
                ));
                edits.push((left.source.end..right.source.end, String::new()));
                return verify_join(source, next, edits);
            }
            edits.push((seam, String::new()));
            if b.width < width || padded && !b.padding {
                edits.push((
                    end..end + b.width + usize::from(b.padding),
                    format!("{pad}{}", "`".repeat(width)),
                ));
            }
            if heading_code {
                // Move only the single-line ATX suffix.
                if source.get(right_body.end..right.source.end)? != closing {
                    edits.push((right_body.end..right.source.end, closing.to_owned()));
                }
            }
            return verify_join(source, next, edits);
        }
        let mark = left_mark?;
        if right_mark != Some(mark) {
            return None;
        }
        let range = left_body.end.checked_sub(mark.len())?..right_body.start + mark.len();
        let (edit, parsed) = verify(projection, next, range, String::new())?;
        return Some((vec![edit], parsed));
    }
    let suffix = right_body.end..right.source.end;
    let verify = |seam: Range<usize>| {
        let mut edits = vec![(seam, String::new())];
        if source.get(suffix.clone())? != closing {
            edits.push((suffix.clone(), closing.to_owned()));
        }
        verify_join(source, next, edits)
    };
    let from = if left_pos.parent_offset == left.node.content().size() {
        left_body.end
    } else {
        projection.source_position(step.from)?
    };
    let to = if right_pos.parent_offset == 0 {
        right_body.start
    } else {
        projection.source_position(step.to)?
    };
    if !(left_body.start..=left_body.end).contains(&from)
        || !(right_body.start..=right_body.end).contains(&to)
    {
        return None;
    }
    if let Some(joined) = verify(from..to) {
        return Some(joined);
    }
    // The rich join merges adjacent equal marks. Their original close/open
    // pair can form a different CommonMark delimiter run after joining.
    if from != left_body.end || to != right_body.start {
        return None;
    }
    let mark = left_mark?;
    if right_mark? != mark {
        return None;
    }
    verify(left_body.end - mark.len()..right_body.start + mark.len())
}

fn verify_join(
    source: &str,
    next: &Node,
    edits: Vec<SourceEdit>,
) -> Option<(Vec<SourceEdit>, Projection)> {
    let mut raw = source.to_owned();
    for (range, text) in edits.iter().rev() {
        raw.replace_range(range.clone(), text);
    }
    let parsed = Projection::parse_live(next, raw).ok()?;
    (&parsed.doc == next).then_some((edits, parsed))
}

struct CodeEdge {
    payload: Range<usize>,
    width: usize,
    padding: bool,
}

fn code_edge(raw: &str, node: &markdown::mdast::Node) -> Option<CodeEdge> {
    let markdown::mdast::Node::InlineCode(code) = node else {
        return None;
    };
    let pos = node.position()?;
    let span = raw.get(pos.start.offset..pos.end.offset)?;
    let width = span.bytes().take_while(|&b| b == b'`').count();
    let fence = span.get(..width)?;
    let inner = span.strip_prefix(fence)?.strip_suffix(fence)?;
    let padding = inner != code.value;
    if width == 0 || (padding && inner.strip_prefix(' ')?.strip_suffix(' ')? != code.value) {
        return None;
    }
    let offset = width + usize::from(padding);
    Some(CodeEdge {
        payload: pos.start.offset + offset..pos.end.offset - offset,
        width,
        padding,
    })
}

fn emphasis_delimiter<'a>(
    raw: &'a str,
    node: &markdown::mdast::Node,
    opening: bool,
) -> Option<&'a str> {
    let width = match node {
        markdown::mdast::Node::Emphasis(_) => 1,
        markdown::mdast::Node::Strong(_) => 2,
        _ => return None,
    };
    let pos = node.position()?;
    let at = if opening {
        pos.start.offset
    } else {
        pos.end.offset.checked_sub(width)?
    };
    let mark = raw.get(at..at + width)?;
    matches!(mark, "*" | "_" | "**" | "__").then_some(mark)
}

/// A start-to-start deletion lifts both endpoints to root boundaries.
/// Keep the following block's own line, including any authored indentation.
pub(super) fn complete_sections(
    projection: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Option<(SourceEdit, Projection)> {
    if step.structure || step.slice.content.child_count() != 0 || step.from >= step.to {
        return None;
    }
    let from = projection.doc.resolve(step.from).ok()?;
    let to = projection.doc.resolve(step.to).ok()?;
    if from.depth != 0 || to.depth != 0 {
        return None;
    }
    let blocks = projection.blocks.get(from.index(0)..=to.index(0))?;
    let [heading, body @ .., retained] = blocks else {
        return None;
    };
    if body.is_empty()
        || heading.node.ty().name() != "heading"
        || blocks[1..]
            .iter()
            .any(|b| b.node.ty().name() != "paragraph")
        || blocks
            .iter()
            .any(|b| b.has_source_action() || b.frontmatter.is_some() || b.source.is_empty())
    {
        return None;
    }

    let source = &projection.source;
    for pair in blocks.windows(2) {
        let gap = source.get(pair[0].source.end..pair[1].source.start)?;
        if !gap.contains('\n') || !gap.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\n')) {
            return None;
        }
    }
    let start = line_start(source, heading.source.start);
    if !horizontal(source.get(start..heading.source.start)?) {
        return None;
    }
    verify(
        projection,
        next,
        start..line_start(source, retained.source.start),
        String::new(),
    )
}

fn remove(
    projection: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Option<(SourceEdit, Projection)> {
    let at = if step.structure {
        step.to
    } else {
        step.from.checked_add(1)?
    };
    let caret = projection.doc.resolve(at).ok()?;
    if caret.depth != 1 || caret.parent_offset != 0 {
        return None;
    }
    let is_heading_removal = if step.structure {
        step.from.checked_add(1)? == caret.before(1)
    } else {
        step.from == caret.before(1) && step.to == caret.after(1)
    };
    let index = caret.index(0);
    let block = projection.blocks.get(index)?;
    if !is_heading_removal || !is_empty_heading(block) {
        return None;
    }

    let source = &projection.source;
    let line = owned_line(source, block)?;
    let left = index.checked_sub(1).and_then(|i| {
        let old_end = projection.blocks[i].source.end;
        let gap = source.get(old_end..line.start)?;
        let offset = gap.find('\n')?;
        // Keep possible hard-break whitespace on the preceding text line.
        (horizontal(&gap[..offset]) && newlines(&gap[offset..]))
            .then_some(old_end + offset..line.end)
    });
    let right = projection.blocks.get(index + 1).and_then(|following| {
        let after = line_start(source, following.source.start);
        newlines(source.get(line.end..after)?).then_some(line.start..after)
    });

    // Preserve both separators if they suffice. Otherwise keep one side
    // verbatim rather than regenerating identical-looking CRLF/LF bytes.
    [Some(line), left, right]
        .into_iter()
        .flatten()
        .find_map(|range| verify(projection, next, range, String::new()))
}

fn demote(
    projection: &Projection,
    next: &Node,
    step: &ReplaceAroundStep,
) -> Option<(SourceEdit, Projection)> {
    if !step.structure || step.gap_from != step.gap_to {
        return None;
    }
    let caret = projection.doc.resolve(step.gap_from).ok()?;
    if caret.depth != 1
        || caret.parent_offset != 0
        || caret.before(1) != step.from
        || caret.after(1) != step.to
        || projection.blocks.len() != next.child_count()
    {
        return None;
    }
    let index = caret.index(0);
    let block = projection.blocks.get(index)?;
    let target = next.child(index);
    if !is_empty_heading(block) || target.ty().name() != "paragraph" || target.content().size() != 0
    {
        return None;
    }

    let line = owned_line(&projection.source, block)?;
    // When an ATX heading shared a single LF with its next block, the
    // demoted empty paragraph needs a second LF to survive reparsing.
    ["", "\n"]
        .into_iter()
        .find_map(|text| verify(projection, next, line.clone(), text.to_owned()))
}

fn clear_setext(
    projection: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Option<(SourceEdit, Projection)> {
    if step.structure || projection.blocks.len() != next.child_count() {
        return None;
    }
    let caret = projection.doc.resolve(step.from).ok()?;
    if caret.depth != 1 || caret.parent_offset != 0 || step.to != caret.end(1) {
        return None;
    }
    let index = caret.index(0);
    let block = projection.blocks.get(index)?;
    let target = next.child(index);
    if block.opaque
        || block.node.ty().name() != "heading"
        || target.ty() != block.node.ty()
        || target.attrs() != block.node.attrs()
        || target.content().size() != 0
    {
        return None;
    }
    let level = block.node.attrs()["level"].as_u64()?;
    let marker = match level {
        1 => b'=',
        2 => b'-',
        _ => return None,
    };
    let (_, underline) = projection.source[block.source.clone()].rsplit_once('\n')?;
    let marker_line = underline.trim_matches([' ', '\t']);
    if marker_line.is_empty() || !marker_line.bytes().all(|byte| byte == marker) {
        return None;
    }

    // The emptied Setext heading cannot retain an underline without
    // changing the parsed block kind. Convert only that heading's source.
    verify(
        projection,
        next,
        block.source.clone(),
        format!("{} ", "#".repeat(level as usize)),
    )
}

fn verify(
    projection: &Projection,
    next: &Node,
    range: Range<usize>,
    text: String,
) -> Option<(SourceEdit, Projection)> {
    let mut source = projection.source.clone();
    source.replace_range(range.clone(), &text);
    let parsed = Projection::parse_live(next, source).ok()?;
    (&parsed.doc == next).then_some(((range, text), parsed))
}

fn is_empty_heading(block: &Block) -> bool {
    !block.opaque && block.node.ty().name() == "heading" && block.node.content().size() == 0
}

fn owned_line(source: &str, block: &Block) -> Option<Range<usize>> {
    let span = block.source.clone();
    let start = line_start(source, span.start);
    let end = source[span.end..]
        .find('\n')
        .map_or(source.len(), |n| span.end + n);
    (!source[span.clone()].contains('\n')
        && horizontal(&source[start..span.start])
        && horizontal(&source[span.end..end]))
    .then_some(start..end)
}

fn line_start(source: &str, offset: usize) -> usize {
    source[..offset].rfind('\n').map_or(0, |index| index + 1)
}

fn horizontal(text: &str) -> bool {
    text.bytes().all(|byte| matches!(byte, b' ' | b'\t'))
}

/// An ordinary paragraph cleared by a text selection can leave its indentation
/// and trailing whitespace on the same physical line. Require a complete blank
/// separator on each non-document edge. A normal inter-paragraph gap, the
/// indentation of following content, and heading separators do not qualify.
/// Place the caret before the padding so subsequent input cannot turn four
/// newly adjacent spaces into the indentation of a code block.
pub(super) fn padded_blank(
    gap: &str,
    before: Option<&Block>,
    after: Option<&Block>,
) -> Option<(usize, usize)> {
    if before.is_none() && after.is_none()
        || before
            .into_iter()
            .chain(after)
            .any(|b| b.has_source_action() || b.node.ty().name() != "paragraph")
    {
        return None;
    }
    let rest = if before.is_some() {
        gap.strip_prefix("\n\n")?
    } else {
        gap
    };
    let anchor = gap.len() - rest.len();
    let line = rest.split('\n').next()?;
    if line.is_empty() || !horizontal(line) {
        return None;
    }
    if after.is_none() {
        return (rest.len() - line.len() <= 1).then_some((anchor, gap.len()));
    }
    let (separator, suffix) = rest.get(line.len() + 1..)?.split_once('\n')?;
    (horizontal(separator) && suffix.bytes().all(|b| b == b'\n'))
        .then_some((anchor, gap.len() - suffix.len()))
}

fn newlines(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte == b'\n')
}

#[test]
fn complete_sections_do_not_claim_definitions_or_raw_blocks() {
    let manager = super::manager();
    for hidden in ["[ref]: /hidden", "<custom>raw</custom>"] {
        let source = format!("## Heading ##\n\nBody\n\n{hidden}\n\nTail");
        let projection = Projection::parse(manager.schema(), source).unwrap();
        let mut tr = Transform::new(projection.doc.clone());
        let end =
            projection.doc.content().size() - projection.blocks.last().unwrap().node.node_size();
        tr.delete(0, end).unwrap();
        let step = tr.steps[0].as_any().downcast_ref::<ReplaceStep>().unwrap();
        assert!(complete_sections(&projection, tr.doc(), step).is_none());
    }
}
