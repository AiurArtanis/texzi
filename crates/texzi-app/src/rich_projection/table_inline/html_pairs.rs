use super::NODE;
use nsh_base::rich_editor::{model::Node, transform::ReplaceStep};
use std::ops::Range;
use texzi_markdown::splice::splits_html_pair;

/// The Markdown reader exposes an HTML opening tag and its closing tag as
/// separate atoms. Re-parsing a lone closing tag therefore still succeeds.
/// Preserve pairs when a normal text edit would consume only one endpoint.
pub(in crate::rich_projection) fn protect_html_pairs(
    before: &Node,
    step: &ReplaceStep,
) -> Result<(), String> {
    if step.from >= step.to
        || step.structure
        || step.slice.open_start != 0
        || step.slice.open_end != 0
        || !step.slice.content.iter().all(Node::is_text)
    {
        return Ok(());
    }
    let from = before.resolve(step.from).map_err(|e| e.to_string())?;
    let to = before.resolve(step.to).map_err(|e| e.to_string())?;
    let same_parent = from.same_parent(&to);
    // A GFM cell has one inline paragraph. Every cell strictly between the
    // endpoints is selected in full, so only boundary paragraphs can split a pair.
    let removed = step.from..step.to;
    for edge in std::iter::once(&from).chain((!same_parent).then_some(&to)) {
        if edge.depth == 0
            || edge.parent().ty().name() != "paragraph"
            || !matches!(
                edge.node(edge.depth - 1).ty().name(),
                "tableCell" | "tableHeader"
            )
        {
            continue;
        }
        if same_parent
            && !edge.parent().content().children()[from.index(from.depth)..to.index_after(to.depth)]
                .iter()
                .any(|n| n.ty().name() == NODE)
        {
            continue;
        }
        if splits_pair(edge.parent(), edge.start(edge.depth), &removed) {
            return Err("此编辑只会删除配对 HTML 标签的一端，请选中完整范围或在源码中编辑".into());
        }
    }
    Ok(())
}

fn splits_pair(paragraph: &Node, mut pos: usize, removed: &Range<usize>) -> bool {
    let atoms = paragraph.content().iter().filter_map(|node| {
        let selected = removed.contains(&pos);
        pos += node.node_size();
        if node.ty().name() != NODE {
            return None;
        }
        Some((node.attrs().get("source")?.as_str()?, selected))
    });
    splits_html_pair(atoms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_projection::{Projection, manager};
    use nsh_base::rich_editor::model::Slice;

    #[test]
    fn a_closed_slice_spanning_two_cells_checks_both_endpoint_paragraphs() {
        let editor = manager();
        let raw = "| Left | Right |\n| --- | --- |\n| <em>x</em> | <b>y</b> |";
        let projection = Projection::parse(editor.schema(), raw.into()).unwrap();
        let mut atoms = Vec::new();
        projection.doc.descendants(&mut |node, pos, _, _| {
            if node.ty().name() == NODE {
                atoms.push(pos);
            }
            true
        });
        let [left_open, left_close, right_open, right_close] = atoms.as_slice() else {
            panic!("expected both actual pairs, got {atoms:?}");
        };
        let guard = |from, to| {
            let step = ReplaceStep::new(from, to, Slice::empty(), false);
            protect_html_pairs(&projection.doc, &step)
        };
        assert!(guard(*left_open, right_close + 1).is_ok());
        assert!(guard(*left_close, right_close + 1).is_err());
        assert!(guard(*left_open, right_open + 1).is_err());
    }
}
