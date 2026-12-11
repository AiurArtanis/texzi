//! Exact LF ownership for empty paragraphs after a heading's padded blank line.
use super::{Projection, SourceEdit};
use nsh_base::rich_editor::{model::Node, transform::ReplaceStep};

pub(super) fn separator_end(gap: &str) -> Option<usize> {
    let prefix = gap.trim_end_matches('\n');
    (prefix.len() < gap.len()
        && prefix.contains('\n')
        && prefix.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\n')))
    .then_some(prefix.len() + 1)
}

pub(super) fn edit(
    projection: &Projection,
    next: &Node,
    step: &ReplaceStep,
) -> Option<(SourceEdit, Projection)> {
    // A tree diff cannot distinguish neighboring empty paragraphs. Locate the
    // split or join from the actual transaction before comparing the full tree.
    let split = step.from == step.to
        && step.slice.open_start == 1
        && step.slice.open_end == 1
        && next.child_count() == projection.blocks.len() + 1;
    let index = if split {
        let cursor = projection.doc.resolve(step.from).ok()?;
        if cursor.depth != 1 || cursor.parent_offset != cursor.parent().content().size() {
            return None;
        }
        cursor.index(0)
    } else if step.to.checked_sub(step.from) == Some(2)
        && step.slice.size() == 0
        && next.child_count() + 1 == projection.blocks.len()
    {
        // The midpoint is inside the deleted empty node, or at the cut before
        // the right-hand node for a join of two textblocks.
        projection.doc.resolve(step.from + 1).ok()?.index(0)
    } else {
        return None;
    };
    let block = projection.blocks.get(index)?;
    let heading = projection.blocks[..=index]
        .iter()
        .rposition(|b| !b.source.is_empty())?;
    let preceding = &projection.blocks[heading];
    if preceding.node.ty().name() != "heading" {
        return None;
    }
    let gap = projection
        .source
        .get(preceding.source.end..projection.blocks.get(heading + 1)?.source.start)?;
    let first = preceding.source.end + separator_end(gap)?;
    let (range, text) = if index == heading && split {
        (first..first, "\n\n")
    } else {
        let at = block.source.start;
        if !block.source.is_empty()
            || block.node.ty().name() != "paragraph"
            || projection.source.as_bytes().get(at..at + 2)? != b"\n\n"
        {
            return None;
        }
        if split {
            // Splitting an empty textblock inserts its new left half at
            // the caret. Backspace in the right half deletes the left one.
            (at..at, "\n\n")
        } else {
            (at..at + 2, "")
        }
    };
    let mut raw = projection.source.clone();
    raw.replace_range(range.clone(), text);
    let verified = Projection::parse_live(next, raw).ok()?;
    (&verified.doc == next).then(|| ((range, text.to_owned()), verified))
}
