//! Verified local rewrites. Every candidate must reparse to the requested tree.
#[cfg(test)]
mod cross_mark_tests;

use super::{Block, Projection, SourceEdit};
use nsh_base::rich_editor::{
    model::{Mark, Node},
    transform::ReplaceStep,
};
use std::{borrow::Cow, ops::Range};

use texzi_markdown::mapping::indented_code_prefix;
pub(super) use texzi_markdown::spelling::inline_spellings;
use texzi_markdown::spelling::{SPACE_ENTITY, Spelling, text_spellings};

impl Projection {
    /// A deletion at the edge can expose an ordinary content space to the
    /// Markdown parser's indentation/trailing-space trimming. Shield only the
    /// single adjacent, mapped character. Authored indentation is not text.
    pub(crate) fn exposed_space(&self, step: &ReplaceStep) -> Option<(Range<usize>, &'static str)> {
        if step.from >= step.to || step.slice.size() != 0 || step.structure {
            return None;
        }
        let from = self.doc.resolve(step.from).ok()?;
        let to = self.doc.resolve(step.to).ok()?;
        if from.depth != 1
            || !from.same_parent(&to)
            || !matches!(from.parent().ty().name(), "paragraph" | "heading")
        {
            return None;
        }
        let block = self.blocks.get(from.index(0))?;
        if block.opaque {
            return None;
        }
        let start = from.parent_offset + 1;
        let end = to.parent_offset + 1;
        let (a, z, space) = if start == 1 {
            (start, end + 1, end)
        } else if to.parent_offset == to.parent().content().size() {
            (start.checked_sub(1)?, end, start - 1)
        } else {
            return None;
        };
        let mut at = a;
        let mut bytes: Option<Range<usize>> = None;
        for unit in block
            .text_map
            .units
            .iter()
            .filter(|u| u.rich.end > a && u.rich.start < z)
        {
            if unit.rich.start != at || unit.rich.end > z {
                return None;
            }
            if at == space && self.source.get(unit.source.clone())? != " " {
                return None;
            }
            if let Some(r) = bytes.as_mut() {
                if r.end != unit.source.start {
                    return None;
                }
                r.end = unit.source.end;
            } else {
                bytes = Some(unit.source.clone());
            }
            at = unit.rich.end;
        }
        if at != z || space == 0 {
            return None;
        }
        Some((bytes?, SPACE_ENTITY))
    }
}

/// Deleting a space on either side of an underscore span can leave a
/// delimiter inside a word. Change just that pair, after the literal
/// deletion failed to represent the requested tree.
pub(super) fn underscore_seam(
    p: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Option<(Vec<SourceEdit>, Projection)> {
    if step.to != step.from + 1 || step.slice.size() != 0 {
        return None;
    }
    let a = p.doc.resolve(step.from).ok()?;
    let b = p.doc.resolve(step.to).ok()?;
    if a.depth != 1
        || !a.same_parent(&b)
        || !matches!(a.parent().ty().name(), "heading" | "paragraph")
    {
        return None;
    }
    let block = p.blocks.get(a.index(0))?;
    if block.opaque {
        return None;
    }
    let left = a.node_before()?;
    let right = b.node_after()?;
    let before = left.marks().is_empty();
    let marked = if before && b.text_offset() == 0 && left.text()?.ends_with(char::is_alphanumeric)
    {
        right
    } else if !before
        && a.text_offset() == 0
        && right.marks().is_empty()
        && right.text()?.starts_with(char::is_alphanumeric)
    {
        left
    } else {
        return None;
    };
    let [mark] = marked.marks() else { return None };
    let (old, new) = match mark.ty.name() {
        "bold" => ("__", "**"),
        "italic" => ("_", "*"),
        _ => return None,
    };
    let space = block
        .text_map
        .units
        .iter()
        .find(|u| u.rich == (a.parent_offset + 1..b.parent_offset + 1))?
        .source
        .clone();
    let text = marked.text()?;
    let width = old.len();
    let begin = if before {
        space.end
    } else {
        space.start.checked_sub(2 * width + text.len())?
    };
    let end = begin + width + text.len();
    if begin < block.source.start
        || end + width > block.source.end
        || p.source.get(space.clone())? != " "
        || p.source.get(begin..begin + width)? != old
        || p.source.get(begin + width..end)? != text
        || p.source.get(end..end + width)? != old
    {
        return None;
    }
    let edits = vec![
        (begin.min(space.start)..begin + width, new.to_owned()),
        (end..(end + width).max(space.end), new.to_owned()),
    ];
    let mut raw = p.source.clone();
    for (range, text) in edits.iter().rev() {
        raw.replace_range(range.clone(), text);
    }
    let projected = Projection::parse_live(next, raw).ok()?;
    (&projected.doc == next).then_some((edits, projected))
}

fn candidates(p: &Projection, pos: usize) -> Vec<usize> {
    let mut base = 0;
    let mut out = Vec::new();
    let mut edges = Vec::new();
    for block in &p.blocks {
        if pos >= base && pos <= base + block.node.node_size() {
            out.extend(block.text_map.source_positions(pos - base));
            if block.node.is_textblock() && !block.opaque {
                if pos == base + 1 {
                    edges.push(block.source.start);
                }
                if pos == base + block.node.node_size() - 1 {
                    edges.push(block.source.end);
                }
            }
        }
        base += block.node.node_size();
    }
    if let Some(at) = p.source_position(pos) {
        if !out.contains(&at) {
            out.push(at);
        }
    }
    // At a textblock edge, visible text may start/end inside a link or
    // another inline wrapper. Try its outside source boundary only after
    // exact visible boundaries; text_step verifies the complete next tree.
    for at in edges {
        if !out.contains(&at) {
            out.push(at);
        }
    }
    out
}

pub(super) fn text_step(
    p: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Option<(SourceEdit, Projection)> {
    let text: String = (0..step.slice.content.child_count())
        .filter_map(|i| step.slice.content.child(i).text())
        .collect();
    if step.from == step.to && text.is_empty() {
        return None;
    }
    let starts = candidates(p, step.from);
    let ends = candidates(p, step.to);
    // A final space may need a temporary entity until the next key makes
    // it internal. Only the accepted spelling creates a witness.
    let needs_edge_spelling = !text.is_empty()
        && (text.contains([' ', '\t']) || !p.generated_spaces.is_empty())
        && (0..step.slice.content.child_count())
            .all(|i| step.slice.content.child(i).marks().is_empty());
    let edges = needs_edge_spelling
        .then(|| {
            let a = p.doc.resolve(step.from).ok()?;
            let z = p.doc.resolve(step.to).ok()?;
            (matches!(a.parent().ty().name(), "heading" | "paragraph") && a.same_parent(&z)).then(
                || {
                    (
                        a.parent_offset == 0,
                        z.parent_offset == z.parent().content().size(),
                    )
                },
            )
        })
        .flatten();
    // A later keystroke cannot safely go back and escape an opener that
    // already belongs to the author. Protect only the new punctuation.
    // Keep a pending star run literal until Quiet owns both edges; before
    // a word, one unescaped star may otherwise form unintended emphasis.
    let protect = step.from == step.to
        && matches!(text.as_str(), "<" | "*" | ":")
        && step.slice.content.child_count() == 1
        && step.slice.content.child(0).marks().is_empty()
        && p.doc.resolve(step.from).is_ok_and(|at| {
            if at.depth != 1 || at.parent().ty().name() != "paragraph" {
                return false;
            }
            if text == "<" {
                return at.parent().content().size() == 0;
            }
            if text == ":" {
                // A generated trailing space entity could become the URL
                // of a new reference definition and silently rebind other
                // blocks. No input rule creates definitions in prose.
                return at.parent_offset == at.parent().content().size()
                    && at.parent().child_count() == 1
                    && at.parent().child(0).marks().is_empty()
                    && at.parent().child(0).text().is_some_and(|s| {
                        s.strip_prefix('[')
                            .and_then(|s| s.strip_suffix(']'))
                            .is_some_and(|id| {
                                !id.is_empty()
                                    && !id.starts_with('^')
                                    && !id.contains(['[', ']', '\n'])
                            })
                    });
            }
            at.node_before()
                .is_some_and(|n| n.marks().is_empty() && n.text().is_some_and(|s| s.ends_with('*')))
                || at.node_after().is_some_and(|n| {
                    n.marks().is_empty()
                        && n.text()
                            .is_some_and(|s| s.starts_with(char::is_alphanumeric))
                })
        });
    let protected = protect.then(|| Spelling {
        text: format!("\\{text}"),
        generated_spaces: Vec::new(),
    });
    // Backslashes inside a code span have no escaping power. If neither
    // ordinary spelling round-trips, encode only the pending backtick.
    let literal_tick = (text == "`"
        && step.from == step.to
        && p.doc
            .resolve(step.from)
            .is_ok_and(|at| at.depth == 1 && at.parent().ty().name() == "paragraph")
        && p.source_position(step.from).is_some_and(|byte| {
            let prior = &p.source[..byte];
            prior.ends_with("&#32;")
                || prior.ends_with("&#96;")
                || prior
                    .rsplit('\n')
                    .next()
                    .is_some_and(|line| line.contains("``"))
        }))
    .then(|| Spelling {
        text: "&#96;".into(),
        generated_spaces: Vec::new(),
    });
    for spelling in protected
        .into_iter()
        .chain(text_spellings(&text, edges).filter(|s| !protect || s.text == text))
        .chain(literal_tick)
    {
        let inserted = spelling.text;
        let generated = spelling.generated_spaces;
        for &a in &starts {
            for &z in &ends {
                if a > z || (step.from == step.to && a != z) {
                    continue;
                }
                let (left, right) = edges
                    .map(|_| p.generated_spaces.adjacent(a..z))
                    .unwrap_or_default();
                // Try literalizing both witnessed edges first. An edge that
                // still needs its entity must pass through verbatim.
                let counts = |n| std::iter::once(n).chain((n != 0).then_some(0));
                for (before, after) in counts(left).flat_map(|l| counts(right).map(move |r| (l, r)))
                {
                    let width = SPACE_ENTITY.len();
                    let range = a - before * width..z + after * width;
                    let replacement = if before == 0 && after == 0 {
                        Cow::Borrowed(inserted.as_str())
                    } else {
                        let mut literal = " ".repeat(before);
                        literal.push_str(&inserted);
                        literal.extend(std::iter::repeat_n(' ', after));
                        Cow::Owned(literal)
                    };
                    let mut raw = p.source.clone();
                    raw.replace_range(range.clone(), &replacement);
                    if let Ok(mut projected) = Projection::parse_live(next, raw)
                        && &projected.doc == next
                    {
                        reuse_list_offsets(p, &mut projected, &range, &replacement);
                        if !generated.is_empty() {
                            projected
                                .generated_spaces
                                .record_inserted(range.start + before, &generated);
                        }
                        return Some(((range, replacement.into_owned()), projected));
                    }
                }
            }
        }
    }
    // A preceding literal backslash can absorb the new escape. A code
    // closer needs an entity because a backslash cannot stop a code span.
    if matches!(text.as_str(), "*" | "`")
        && step.from == step.to
        && let Some(at) = p.source_position(step.from)
        && p.source[..at].ends_with('\\')
    {
        let mut raw = p.source.clone();
        let protected = if text == "*" { r"\\*" } else { r"\&#96;" };
        raw.insert_str(at, protected);
        if let Ok(projected) = Projection::parse_live(next, raw)
            && &projected.doc == next
        {
            return Some(((at..at, protected.into()), projected));
        }
    }
    if text.is_empty()
        && let Some((range, replacement)) = p.exposed_space(step)
    {
        let mut raw = p.source.clone();
        raw.replace_range(range.clone(), replacement);
        if let Ok(mut projected) = Projection::parse_live(next, raw)
            && &projected.doc == next
        {
            projected
                .generated_spaces
                .record_inserted(range.start, &[0]);
            return Some(((range, replacement.to_owned()), projected));
        }
    }
    code_line_edit(p, next, step, &text)
}

// The full parse above remains authoritative. Only transfer already computed
// source-relative item offsets, never the old nodes, text maps or line numbers.
fn reuse_list_offsets(
    old: &Projection,
    new: &mut Projection,
    range: &Range<usize>,
    inserted: &str,
) {
    if old.blocks.len() != new.blocks.len() || range.is_empty() == inserted.is_empty() {
        return;
    }
    let changed = if range.is_empty() {
        inserted
    } else {
        &old.source[range.clone()]
    };
    let single = changed
        .chars()
        .next()
        .is_some_and(|c| c.len_utf8() == changed.len() && !matches!(c, '\n' | '\r'));
    if !single && !inserted.is_empty() {
        return;
    }
    let eligible = old.blocks.iter().any(|block| {
        if block.opaque || block.source.start >= range.start || range.end >= block.source.end {
            return false;
        }
        match block.node.ty().name() {
            "bulletList" | "orderedList" | "taskList" => single,
            "paragraph" => {
                inserted.is_empty()
                    && block.node.child_count() == 1
                    && block.node.child(0).marks().is_empty()
                    && block
                        .node
                        .child(0)
                        .text()
                        .is_some_and(|text| Some(text) == old.source.get(block.source.clone()))
            }
            _ => false,
        }
    });
    if !eligible {
        return;
    }
    // Match by ordinal and translated span, even for byte-identical siblings.
    // The edited list (including all its nested items) must start cold.
    for (before, after) in old.blocks.iter().zip(&mut new.blocks) {
        let Some(offsets) = before.list_item_offsets.get() else {
            continue;
        };
        let expected = if before.source.end <= range.start {
            before.source.clone()
        } else if before.source.start >= range.end {
            let translate = |at: usize| at - range.len() + inserted.len();
            translate(before.source.start)..translate(before.source.end)
        } else {
            continue;
        };
        if after.source == expected
            && old.source[before.source.clone()] == new.source[after.source.clone()]
            && before.node == after.node
        {
            let _ = after.list_item_offsets.set(offsets.clone());
        }
    }
}

/// The literal edit failed. A code block can own indentation not exposed
/// as text. Supply only that syntax, then verify the complete next tree.
fn code_line_edit(
    p: &Projection,
    next: &Node,
    step: &ReplaceStep,
    text: &str,
) -> Option<(SourceEdit, Projection)> {
    if step.from != step.to || text.is_empty() {
        return None;
    }
    let pos = p.doc.resolve(step.from).ok()?;
    let block = p.blocks.get(pos.index(0))?;
    if pos.depth != 1 || block.opaque || block.node.ty().name() != "codeBlock" {
        return None;
    }
    let indent = super::top_level_fence_indent(&p.source, block.source.start);
    let at = p.source_position(step.from)?;
    let replacement = if indent == 0 {
        // An unindented fence is not an indented block. Require the
        // actual block opening and the current mapped line to agree.
        let opening = indented_code_prefix(p.source.get(block.source.clone())?)?;
        let before = p.source.get(block.source.start..at)?;
        let mut lines = before.rsplit('\n');
        let line = lines.next()?;
        if let Some(rest) = text.strip_prefix('\n') {
            if !rest.bytes().all(|b| matches!(b, b' ' | b'\t')) {
                return None;
            }
            format!("\n{}{rest}", indented_code_prefix(line)?)
        } else if line.is_empty()
            && p.source.get(at..block.source.end)?.starts_with('\n')
            && !text.contains('\n')
        {
            // A physical blank line between code lines needs a prefix
            // only when the first character is typed.
            format!(
                "{}{text}",
                lines
                    .next()
                    .and_then(indented_code_prefix)
                    .unwrap_or(opening)
            )
        } else {
            return None;
        }
    } else if let Some(whitespace) = text.strip_prefix('\n') {
        if !whitespace.bytes().all(|b| matches!(b, b' ' | b'\t')) {
            return None;
        }
        // CommonMark consumes up to the opening fence indentation on the
        // new source line before exposing the code's own indentation.
        format!("\n{}{whitespace}", " ".repeat(indent))
    } else {
        if !text.starts_with([' ', '\t']) {
            return None;
        }
        let before = p.source.get(block.source.start..at)?;
        let (_, prefix) = before.rsplit_once('\n')?;
        if prefix.len() >= indent || !prefix.bytes().all(|b| b == b' ') {
            return None;
        }
        " ".repeat(indent - prefix.len()) + text
    };
    let mut raw = p.source.clone();
    raw.insert_str(at, &replacement);
    let projected = Projection::parse_live(next, raw).ok()?;
    (&projected.doc == next).then_some(((at..at, replacement), projected))
}

struct Verify<'a> {
    projection: &'a Projection,
    next: &'a Node,
}

/// Remove the syntax of fully selected inline nodes along with their text.
/// Delimiters of partially selected nodes and their destinations remain verbatim.
fn include_selected_wrappers(source: &str, runs: &mut Vec<Range<usize>>) -> Result<(), String> {
    use markdown::mdast;

    fn visit(
        node: &mdast::Node,
        selected: &Range<usize>,
        visible: &[Range<usize>],
        out: &mut Vec<Range<usize>>,
    ) {
        let Some(p) = node.position() else { return };
        let span = p.start.offset..p.end.offset;
        if span.end <= selected.start || span.start >= selected.end {
            return;
        }
        if selected.start <= span.start
            && span.end <= selected.end
            && matches!(
                node,
                mdast::Node::Strong(_)
                    | mdast::Node::Emphasis(_)
                    | mdast::Node::Delete(_)
                    | mdast::Node::InlineCode(_)
                    | mdast::Node::Link(_)
                    | mdast::Node::LinkReference(_)
            )
        {
            // Do not delete a pre-existing invisible link merely because a selection straddles it.
            let i = visible.partition_point(|r| r.end <= span.start);
            if visible.get(i).is_some_and(|r| r.start < span.end) {
                out.push(span);
                return;
            }
        }
        if let Some(children) = node.children() {
            for child in children {
                visit(child, selected, visible, out);
            }
        }
    }

    if runs.len() < 2 {
        return Ok(());
    }
    let selected = runs[0].start..runs.last().unwrap().end;
    let ast = super::parse_import_gfm(source).map_err(super::message)?;
    let mut wrappers = Vec::new();
    visit(&ast, &selected, runs, &mut wrappers);
    if !wrappers.is_empty() {
        runs.extend(wrappers);
        runs.sort_unstable_by_key(|r| r.start);
        runs.dedup_by(|later, earlier| {
            if later.start <= earlier.end {
                earlier.end = earlier.end.max(later.end);
                true
            } else {
                false
            }
        });
    }
    Ok(())
}

/// Both endpoints are inside surviving inline leaves with different marks.
/// Preserve their original delimiters while dropping fully selected markup.
pub(super) fn cross_mark_text(
    p: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Result<Option<(Vec<SourceEdit>, Projection)>, String> {
    if step.from >= step.to {
        return Ok(None);
    }
    let Some((from, to)) = p
        .doc
        .resolve(step.from)
        .ok()
        .zip(p.doc.resolve(step.to).ok())
    else {
        return Ok(None);
    };
    if from.depth != 1
        || to.depth != 1
        || from.index(0) != to.index(0)
        || from.text_offset() == 0
        || to.text_offset() == 0
        || from.marks() == to.marks()
    {
        return Ok(None);
    }
    let block = &p.blocks[from.index(0)];
    if block.opaque || !matches!(block.node.ty().name(), "paragraph" | "heading") {
        return Ok(None);
    }
    let start = from.parent_offset + 1;
    let end = to.parent_offset + 1;
    let mut cursor = start;
    let mut runs: Vec<Range<usize>> = Vec::new();
    for unit in block
        .text_map
        .units
        .iter()
        .filter(|u| u.rich.end > start && u.rich.start < end)
    {
        if unit.rich.start != cursor || unit.rich.end > end {
            break;
        }
        if let Some(last) = runs.last_mut()
            && last.end == unit.source.start
        {
            last.end = unit.source.end;
        } else {
            runs.push(unit.source.clone());
        }
        cursor = unit.rich.end;
    }
    if cursor == end && !runs.is_empty() && runs.windows(2).all(|r| r[0].end <= r[1].start) {
        include_selected_wrappers(&p.source, &mut runs)?;
        let inserted: String = (0..step.slice.content.child_count())
            .filter_map(|i| step.slice.content.child(i).text())
            .collect();
        for spelling in inline_spellings(&inserted) {
            for at in [0, runs.len() - 1] {
                let mut edits: Vec<_> = runs.iter().map(|r| (r.clone(), String::new())).collect();
                edits[at].1 = spelling.clone();
                let mut candidate = p.source.clone();
                for (range, text) in edits.iter().rev() {
                    candidate.replace_range(range.clone(), text);
                }
                if let Ok(projected) = Projection::parse_live(next, candidate)
                    && &projected.doc == next
                {
                    return Ok(Some((edits, projected)));
                }
            }
        }
    }
    Err("该跨格式选区不能保真写回，原文未变".into())
}

fn verified(
    verify: &Verify<'_>,
    block: &Block,
    range: Range<usize>,
    text: String,
) -> Option<(Range<usize>, String)> {
    if range.start < block.source.start || range.end > block.source.end {
        return None;
    }
    let mut raw = verify.projection.source.clone();
    raw.get(range.clone())?;
    raw.replace_range(range.clone(), &text);
    // Reference labels depend on definitions outside this block. Retain that
    // import context and verify every block, not just the edited child.
    let projected = Projection::parse_live(verify.next, raw).ok()?;
    (&projected.doc == verify.next).then_some((range, text))
}

fn heading(
    block: &Block,
    next: &Node,
    source: &str,
    verify: &Verify<'_>,
) -> Option<(Range<usize>, String)> {
    let old = &block.node;
    let (a, z) = (old.ty().name(), next.ty().name());
    if !matches!(a, "heading" | "paragraph")
        || !matches!(z, "heading" | "paragraph")
        || a == "paragraph" && z == "paragraph"
    {
        return None;
    }
    let raw = source.get(block.source.clone())?;
    let level = next
        .attrs()
        .get("level")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    if old.content() == next.content() {
        let first = raw.split('\n').next()?;
        let indent = first.bytes().take_while(|b| *b == b' ').count();
        let run = first[indent..].bytes().take_while(|b| *b == b'#').count();
        if a == "heading" && run > 0 {
            let end = indent + run;
            let marker = if z == "heading" {
                "#".repeat(level)
            } else {
                String::new()
            };
            let end = if z == "paragraph" {
                end + first[end..]
                    .bytes()
                    .take_while(|b| matches!(b, b' ' | b'\t'))
                    .count()
            } else {
                end
            };
            if let Some(edit) = verified(
                verify,
                block,
                block.source.start + indent..block.source.start + end,
                marker,
            ) {
                return Some(edit);
            }
        }
        if a == "heading" && run == 0 {
            if let Some(at) = raw.rfind('\n') {
                let underline = &raw[at + 1..];
                let pad = underline.bytes().take_while(|b| *b == b' ').count();
                let count = underline[pad..].trim_end().len();
                if z == "heading" && matches!(level, 1 | 2) {
                    let marker = if level == 1 { "=" } else { "-" }.repeat(count);
                    if let Some(edit) = verified(
                        verify,
                        block,
                        block.source.start + at + 1 + pad
                            ..block.source.start + at + 1 + pad + count,
                        marker,
                    ) {
                        return Some(edit);
                    }
                }
                let text = if z == "heading" {
                    format!("{} {}", "#".repeat(level), &raw[..at])
                } else {
                    raw[..at].into()
                };
                if let Some(edit) = verified(verify, block, block.source.clone(), text) {
                    return Some(edit);
                }
            }
        }
        if a == "paragraph" && z == "heading" {
            if let Some(edit) = verified(
                verify,
                block,
                block.source.start..block.source.start,
                format!("{} ", "#".repeat(level)),
            ) {
                return Some(edit);
            }
        }
    }
    // A heading input rule consumes only the paragraph's literal hash run.
    // Escaped hashes used during its preceding keystrokes are owned by this
    // exact block; unrelated escaped/entity text never gets serialized.
    if a == "paragraph"
        && z == "heading"
        && next.content().size() == 0
        && (old.text_content() == "#".repeat(level)
            || old.text_content() == format!("{} ", "#".repeat(level)))
    {
        return verified(
            verify,
            block,
            block.source.clone(),
            format!("{} ", "#".repeat(level)),
        );
    }
    None
}

fn text_leaf(block: &Block, next: &Node, verify: &Verify<'_>) -> Option<(Range<usize>, String)> {
    fn changed<'a>(
        a: &'a Node,
        z: &'a Node,
        at: usize,
        out: &mut Vec<(usize, &'a str, &'a str)>,
    ) -> Option<()> {
        if a == z {
            return Some(());
        }
        if !a.same_markup(z) {
            return None;
        }
        if let (Some(x), Some(y)) = (a.text(), z.text()) {
            out.push((at, x, y));
            return Some(());
        }
        if a.child_count() != z.child_count() {
            return None;
        }
        let mut offset = at + 1;
        for i in 0..a.child_count() {
            changed(a.child(i), z.child(i), offset, out)?;
            offset += a.child(i).node_size();
        }
        Some(())
    }
    let mut leaves = Vec::new();
    changed(&block.node, next, 0, &mut leaves)?;
    let [(at, old, new)] = leaves.as_slice() else {
        return None;
    };
    let prefix = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, z)| a == z)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    let suffix = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, z)| a == z)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();
    let from = at + old[..prefix].encode_utf16().count();
    let to = at + old[..old.len() - suffix].encode_utf16().count();
    let replacement = &new[prefix..new.len() - suffix];
    for a in block.text_map.source_positions(from) {
        for z in block.text_map.source_positions(to) {
            if a > z {
                continue;
            }
            for text in inline_spellings(replacement) {
                if let Some(edit) = verified(verify, block, a..z, text) {
                    return Some(edit);
                }
            }
        }
    }
    None
}

fn marked_chars(node: &Node) -> Vec<(usize, char, Vec<Mark>)> {
    let mut out = Vec::new();
    node.descendants(&mut |n, at, _, _| {
        if let Some(text) = n.text() {
            let mut pos = at + 1;
            for ch in text.chars() {
                out.push((pos, ch, n.marks().to_vec()));
                pos += ch.len_utf16();
            }
        }
        true
    });
    out
}

fn inline_code(
    block: &Block,
    next: &Node,
    source: &str,
    verify: &Verify<'_>,
) -> Option<(Range<usize>, String)> {
    fn leaves(node: &Node) -> Vec<(usize, Node)> {
        let mut out = Vec::new();
        node.descendants(&mut |n, at, _, _| {
            if n.is_text() {
                out.push((at + 1, n.clone()));
            }
            true
        });
        out
    }
    let old = leaves(&block.node);
    let new = leaves(next);
    if old.len() != new.len() {
        return None;
    }
    let changed: Vec<_> = old.iter().zip(&new).filter(|(a, z)| a.1 != z.1).collect();
    let [((at, old), (_, new))] = changed.as_slice() else {
        return None;
    };
    if !old.same_markup(new) || !old.marks().iter().any(|m| m.ty.name() == "code") {
        return None;
    }
    let old_text = old.text()?;
    let new_text = new.text()?;
    let ast = super::parse_import_gfm(source.get(block.source.clone())?).ok()?;
    fn spans<'a>(node: &'a markdown::mdast::Node, out: &mut Vec<&'a markdown::mdast::InlineCode>) {
        if let markdown::mdast::Node::InlineCode(code) = node {
            out.push(code);
        }
        if let Some(children) = node.children() {
            for child in children {
                spans(child, out);
            }
        }
    }
    let mut codes = Vec::new();
    spans(&ast, &mut codes);
    for code in codes {
        if code.value != old_text {
            continue;
        }
        let p = code.position.as_ref()?;
        let range = block.source.start + p.start.offset..block.source.start + p.end.offset;
        if !block
            .text_map
            .source_positions(*at)
            .iter()
            .any(|a| *a >= range.start && *a < range.end)
            || !block
                .text_map
                .source_positions(*at + old_text.encode_utf16().count())
                .iter()
                .any(|z| *z > range.start && *z <= range.end)
        {
            continue;
        }
        let previous = source
            .get(range.clone())?
            .bytes()
            .take_while(|b| *b == b'`')
            .count();
        let required = new_text
            .split(|c| c != '`')
            .map(str::len)
            .max()
            .unwrap_or(0)
            + 1;
        let fence = "`".repeat(previous.max(required));
        let pad = new_text.starts_with('`')
            || new_text.ends_with('`')
            || new_text.starts_with(' ')
                && new_text.ends_with(' ')
                && !new_text.trim_matches(' ').is_empty();
        let text = format!(
            "{fence}{}{new_text}{}{fence}",
            if pad { " " } else { "" },
            if pad { " " } else { "" }
        );
        if let Some(edit) = verified(verify, block, range, text) {
            return Some(edit);
        }
    }
    None
}

fn image(
    block: &Block,
    next: &Node,
    source: &str,
    verify: &Verify<'_>,
) -> Option<(Range<usize>, String)> {
    fn changed<'a>(
        a: &'a Node,
        z: &'a Node,
        at: usize,
        out: &mut Vec<(usize, &'a Node)>,
    ) -> Option<()> {
        if a == z {
            return Some(());
        }
        if a.ty().name() == "image" && z.ty().name() == "image" && a.marks() == z.marks() {
            out.push((at, z));
            return Some(());
        }
        if !a.same_markup(z) || a.child_count() != z.child_count() {
            return None;
        }
        let mut offset = at + 1;
        for i in 0..a.child_count() {
            changed(a.child(i), z.child(i), offset, out)?;
            offset += a.child(i).node_size();
        }
        Some(())
    }
    let mut changes = Vec::new();
    changed(&block.node, next, 0, &mut changes)?;
    let [(pos, node)] = changes.as_slice() else {
        return None;
    };
    let ast = super::parse_import_gfm(source.get(block.source.clone())?).ok()?;
    fn images<'a>(node: &'a markdown::mdast::Node, out: &mut Vec<&'a markdown::mdast::Image>) {
        if let markdown::mdast::Node::Image(image) = node {
            out.push(image);
        }
        if let Some(children) = node.children() {
            for child in children {
                images(child, out);
            }
        }
    }
    let mut nodes = Vec::new();
    images(&ast, &mut nodes);
    for image in nodes {
        let p = image.position.as_ref()?;
        let range = block.source.start + p.start.offset..block.source.start + p.end.offset;
        if !block.text_map.source_positions(*pos).contains(&range.start)
            || !block
                .text_map
                .source_positions(pos + 1)
                .contains(&range.end)
        {
            continue;
        }
        let text = nsh_base::rich_editor::formats::MarkdownFormat::default().serialize_fragment(
            &nsh_base::rich_editor::model::Fragment::from(vec![(*node).clone()]),
        );
        if let Some(edit) = verified(verify, block, range, text) {
            return Some(edit);
        }
    }
    None
}

fn format(
    block: &Block,
    next: &Node,
    source: &str,
    verify: &Verify<'_>,
) -> Option<(Range<usize>, String)> {
    let old = marked_chars(&block.node);
    let new = marked_chars(next);
    if old.len() != new.len() || old.iter().zip(&new).any(|(a, z)| a.0 != z.0 || a.1 != z.1) {
        return None;
    }
    let changed: Vec<_> = old.iter().zip(&new).filter(|(a, z)| a.2 != z.2).collect();
    let &(first, first_next) = changed.first()?;
    let (added, removed): (Vec<_>, Vec<_>) = (
        first_next
            .2
            .iter()
            .filter(|m| !first.2.contains(m))
            .collect(),
        first
            .2
            .iter()
            .filter(|m| !first_next.2.contains(m))
            .collect(),
    );
    let (mark, add) = match (added.as_slice(), removed.as_slice()) {
        ([m], []) => (*m, true),
        ([], [m]) => (*m, false),
        _ => return None,
    };
    if changed.iter().any(|(a, z)| {
        let mut expected = a.2.clone();
        if add {
            expected = mark.add_to_set(&expected);
        } else {
            expected.retain(|m| m != mark);
        }
        expected != z.2
    }) {
        return None;
    }
    let &(last, _) = changed.last()?;
    let from = first.0;
    let to = last.0 + last.1.len_utf16();
    // Do not include an unmodified run in the middle of a format operation.
    if old
        .iter()
        .zip(&new)
        .any(|(a, z)| a.0 >= from && a.0 < to && a.2 == z.2)
    {
        return None;
    }
    let delimiters: &[&str] = match mark.ty.name() {
        "bold" => &["**", "__"],
        "italic" => &["*", "_"],
        "strike" => &["~~"],
        "underline" => &["<u>"],
        "code" => &["`"],
        _ => return None,
    };
    for a in block.text_map.source_positions(from) {
        for z in block.text_map.source_positions(to) {
            if a > z {
                continue;
            }
            for &delimiter in delimiters {
                let close = if delimiter == "<u>" {
                    "</u>"
                } else {
                    delimiter
                };
                if add {
                    let text = if mark.ty.name() == "code" {
                        let visible: String = old
                            .iter()
                            .filter(|c| c.0 >= from && c.0 < to)
                            .map(|c| c.1)
                            .collect();
                        let run = visible.split(|c| c != '`').map(str::len).max().unwrap_or(0) + 1;
                        let fence = "`".repeat(run);
                        let pad = visible.starts_with('`')
                            || visible.ends_with('`')
                            || visible.starts_with(' ')
                                && visible.ends_with(' ')
                                && !visible.trim_matches(' ').is_empty();
                        format!(
                            "{fence}{}{visible}{}{fence}",
                            if pad { " " } else { "" },
                            if pad { " " } else { "" }
                        )
                    } else {
                        format!("{delimiter}{}{close}", source.get(a..z)?)
                    };
                    if let Some(edit) = verified(verify, block, a..z, text) {
                        return Some(edit);
                    }
                } else if a >= delimiter.len()
                    && source.get(a - delimiter.len()..a) == Some(delimiter)
                    && source.get(z..z + close.len()) == Some(close)
                {
                    if let Some(edit) = verified(
                        verify,
                        block,
                        a - delimiter.len()..z + close.len(),
                        source.get(a..z)?.into(),
                    ) {
                        return Some(edit);
                    }
                } else if !add && mark.ty.name() != "code" {
                    let left = a >= delimiter.len()
                        && source.get(a - delimiter.len()..a) == Some(delimiter);
                    let right = source.get(z..z + close.len()) == Some(close);
                    let range = if left { a - delimiter.len() } else { a }..if right {
                        z + close.len()
                    } else {
                        z
                    };
                    let text = format!(
                        "{}{}{}",
                        if left { "" } else { close },
                        source.get(a..z)?,
                        if right { "" } else { delimiter }
                    );
                    if let Some(edit) = verified(verify, block, range, text) {
                        return Some(edit);
                    }
                }
            }
        }
    }
    None
}

pub(super) fn block_patch(
    projection: &Projection,
    index: usize,
    next: &Node,
) -> Option<(Range<usize>, String)> {
    let block = projection.blocks.get(index)?;
    let target = next.child(index);
    let verify = Verify { projection, next };
    let source = projection.source.as_str();
    heading(block, target, source, &verify)
        .or_else(|| text_leaf(block, target, &verify))
        .or_else(|| inline_code(block, target, source, &verify))
        .or_else(|| image(block, target, source, &verify))
        .or_else(|| format(block, target, source, &verify))
}
