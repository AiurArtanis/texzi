use super::{Block, MarkdownFormat, Node, Projection, ReplaceStep, SourceEdit, Transaction};
use nsh_base::rich_editor::state::TransactionOrigin;

const REFUSED: &str = "跨段粘贴暂不能保留原文写法，原文未变";

/// The open paragraph edges join the original first and last paragraphs.
/// Serialize the inserted slice alone, since serializing either joined
/// paragraph could rewrite authored Markdown beyond the selected range.
pub(super) fn edit(
    current: &Projection,
    next: &Node,
    applied: &[Transaction],
    step: &ReplaceStep,
) -> Result<Option<(SourceEdit, Projection)>, String> {
    let content = &step.slice.content;
    let is_paragraph = |node: &Node| node.ty().name() == "paragraph";
    if step.structure
        || step.from == step.to
        || step.slice.open_start != 1
        || step.slice.open_end != 1
        || content.child_count() < 2
        || !content.first_child().is_some_and(is_paragraph)
        || !content.last_child().is_some_and(is_paragraph)
        || (0..content.child_count()).any(|i| {
            !matches!(
                content.child(i).ty().name(),
                "paragraph" | "bulletList" | "orderedList"
            )
        })
        || !applied.iter().any(|tr| {
            tr.origin() == Some(&TransactionOrigin::Paste)
                && tr.get_meta("paste").and_then(serde_json::Value::as_bool) == Some(true)
                && tr.steps.len() == 1
        })
    {
        return Ok(None);
    }

    let from = current.doc.resolve(step.from).map_err(|_| REFUSED)?;
    let to = current.doc.resolve(step.to).map_err(|_| REFUSED)?;
    let left = from.index(0);
    let right = to.index(0);
    if from.depth != 1
        || to.depth != 1
        || right != left + 1
        || !is_paragraph(from.parent())
        || !is_paragraph(to.parent())
    {
        return Ok(None);
    }
    let left = &current.blocks[left];
    let right = &current.blocks[right];
    let gap = current
        .source
        .get(left.source.end..right.source.start)
        .ok_or(REFUSED)?;
    if left.opaque || right.opaque || !gap.bytes().all(|byte| byte.is_ascii_whitespace()) {
        return Err(REFUSED.into());
    }

    // At a paragraph edge the selection owns the complete inline spelling on
    // its side of the splice. Inside a paragraph retain the longest untouched
    // prefix and suffix, including delimiters of neighboring marks.
    let start = source_edge(left, from.parent_offset, true).ok_or(REFUSED)?;
    let end = source_edge(right, to.parent_offset, false).ok_or(REFUSED)?;
    let range = start..end;
    let original = current.source.get(range.clone()).ok_or(REFUSED)?;
    let mut replacement = MarkdownFormat::default().serialize_fragment(content);
    if original.contains("\r\n") {
        replacement = replacement.replace('\n', "\r\n");
    }
    let mut raw = current.source.clone();
    raw.replace_range(range.clone(), &replacement);
    let projected = Projection::parse_live(next, raw).map_err(|_| REFUSED)?;
    if &projected.doc != next {
        return Err(REFUSED.into());
    }
    Ok(Some(((range, replacement), projected)))
}

fn source_edge(block: &Block, offset: usize, start: bool) -> Option<usize> {
    if offset == 0 {
        return Some(block.source.start);
    }
    if offset == block.node.content().size() {
        return Some(block.source.end);
    }
    let positions = block.text_map.source_positions(offset + 1).into_iter();
    if start {
        positions.max()
    } else {
        positions.min()
    }
}
