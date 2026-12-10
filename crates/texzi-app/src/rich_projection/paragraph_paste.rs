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

    // An inline delimiter can give one rich position two source edges. Try
    // the smallest splice first. A wider candidate may include a delimiter of
    // a fully selected run, but may never take any more visible text.
    let starts = source_edges(left, from.parent_offset);
    let ends = source_edges(right, to.parent_offset);
    let mut ranges = Vec::new();
    for start in starts {
        ranges.extend(ends.iter().map(|&end| start..end));
    }
    ranges.sort_by_key(|range| range.len());

    let inserted = MarkdownFormat::default().serialize_fragment(content);
    for range in ranges {
        let Some(original) = current.source.get(range.clone()) else {
            continue;
        };
        let replacement = if original.contains("\r\n") {
            inserted.replace('\n', "\r\n")
        } else {
            inserted.clone()
        };
        let mut raw = current.source.clone();
        raw.replace_range(range.clone(), &replacement);
        if let Ok(projected) = Projection::parse_live(next, raw)
            && &projected.doc == next
        {
            return Ok(Some(((range, replacement), projected)));
        }
    }
    Err(REFUSED.into())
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
