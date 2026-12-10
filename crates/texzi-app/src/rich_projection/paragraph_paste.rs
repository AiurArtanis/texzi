use super::{Block, MarkdownFormat, Node, Projection, ReplaceStep, SourceEdit, Transaction};
use nsh_base::rich_editor::state::TransactionOrigin;

const REFUSED: &str = "跨段粘贴暂不能保留原文写法，原文未变";

pub(super) fn edit_with_selected_list(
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
    selected_lists: bool,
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
    if selected_lists && !(0..content.child_count()).any(|i| is_list(content.child(i))) {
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
    // block is covered in full. A list containing either endpoint stays with
    // the ordinary list handler, as does any unsupported list structure.
    if selected_lists && !middle.iter().any(|block| is_ordinary_list(&block.node)) {
        return Ok(None);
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
            || !(is_paragraph(&block.node) || selected_lists && is_ordinary_list(&block.node))
    }) {
        return Ok(None);
    }
    // The rich tree cannot account for bytes that have no projected block.
    if !has_only_paragraph_source(&current.source, blocks) {
        return Err(REFUSED.into());
    }
    if selected_lists {
        // This path runs before the general projection's inline HTML guard.
        super::table_inline::protect_html_pairs(&current.doc, step)?;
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

fn is_paragraph(node: &Node) -> bool {
    node.ty().name() == "paragraph"
}

fn is_list(node: &Node) -> bool {
    matches!(node.ty().name(), "bulletList" | "orderedList")
}

fn is_ordinary_list(node: &Node) -> bool {
    is_list(node)
        && node.child_count() > 0
        && (0..node.child_count()).all(|i| {
            let item = node.child(i);
            item.ty().name() == "listItem"
                && item.first_child().is_some_and(|paragraph| {
                    is_paragraph(paragraph)
                        && paragraph.child_count() > 0
                        && (0..paragraph.child_count()).all(|i| paragraph.child(i).is_text())
                })
                // An item may have child lists after its leading paragraph.
                // Every child must meet the same ordinary-list constraint.
                && (1..item.child_count()).all(|i| is_ordinary_list(item.child(i)))
        })
}

fn has_only_paragraph_source(source: &str, blocks: &[Block]) -> bool {
    blocks
        .iter()
        .all(|block| source.get(block.source.clone()).is_some())
        && blocks.windows(2).all(|pair| {
            source
                .get(pair[0].source.end..pair[1].source.start)
                .is_some_and(|gap| {
                    gap.bytes()
                        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
                })
        })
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
    use super::super::manager;
    use super::{Projection, has_only_paragraph_source};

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
}
