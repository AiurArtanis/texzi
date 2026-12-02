//! Source edits for deleting or demoting empty top-level headings. Each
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
) -> Option<(SourceEdit, Projection)> {
    if let Some(step) = step.as_any().downcast_ref::<ReplaceStep>() {
        if step.slice.size() != 0 {
            return None;
        }
        if projection.blocks.len() == next.child_count() + 1 {
            remove(projection, next, step)
        } else {
            clear_setext(projection, next, step)
        }
    } else {
        demote(projection, next, step.as_any().downcast_ref()?)
    }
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
    let parsed = Projection::parse(next.ty().schema(), source).ok()?;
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
