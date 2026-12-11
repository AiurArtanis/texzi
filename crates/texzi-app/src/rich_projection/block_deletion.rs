//! Source edits for textblock joins and for deleting or demoting empty headings. Each
//! candidate is anchored to the old step range and reparsed in context.
use super::{Block, Projection, SourceEdit};
use nsh_base::rich_editor::{
    model::Node,
    transform::{ReplaceAroundStep, ReplaceStep, Step},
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
            if let Some(joined) = join(projection, next, step) {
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

/// Join adjacent textblocks without serializing their inline content. The
/// surviving heading keeps its closing hashes or Setext underline, including
/// when a selection removes some text on either side of the block boundary.
fn join(
    projection: &Projection,
    next: &Node,
    step: &ReplaceStep,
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
    if paragraphs && !step.structure {
        return None;
    }
    if paragraphs {
        let separator = left.source.end..right.source.start;
        if let Some((edit, parsed)) = verify(projection, next, separator, String::new()) {
            return Some((vec![edit], parsed));
        }
    }
    let body = |block: &Block| {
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
        Some((
            block.source.start + start..block.source.start + end,
            emphasis_delimiter(raw, first, true),
            emphasis_delimiter(raw, last, false),
        ))
    };
    let (left_body, _, left_mark) = body(left)?;
    let (right_body, right_mark, _) = body(right)?;
    if paragraphs {
        let mark = left_mark?;
        if right_mark != Some(mark)
            || left.source.end != left_body.end
            || right.source.start != right_body.start
        {
            return None;
        }
        let range = left_body.end.checked_sub(mark.len())?..right_body.start + mark.len();
        let (edit, parsed) = verify(projection, next, range, String::new())?;
        return Some((vec![edit], parsed));
    }
    let closing = source.get(left_body.end..left.source.end)?;
    let suffix = right_body.end..right.source.end;
    let verify = |seam: Range<usize>| {
        let mut edits = vec![(seam, String::new())];
        if source.get(suffix.clone())? != closing {
            edits.push((suffix.clone(), closing.to_owned()));
        }
        let mut raw = source.clone();
        for (range, text) in edits.iter().rev() {
            raw.replace_range(range.clone(), text);
        }
        let parsed = Projection::parse_live(next, raw).ok()?;
        (&parsed.doc == next).then_some((edits, parsed))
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

fn newlines(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte == b'\n')
}
