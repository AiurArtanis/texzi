//! A linear source selection is not permission to select extra text after
//! NSH normalizes the selection to an object or a table rectangle.
use super::{
    EditorState, ExternalSelections, Projection, RichOwner, Selection, TextSelection, Transaction,
};
use nsh_base::rich_editor::{model::Fragment, tables::CellSelection, transform::ReplaceStep};
use std::ops::Range;

const UNMAPPED: &str = "当前源码位置不能映射到正文，已保留纯文本视图";

pub(super) fn check_cells(
    p: &Projection,
    source: &ExternalSelections,
    target: &Selection,
) -> Result<(), String> {
    if target.as_custom::<CellSelection>().is_none() {
        return Ok(());
    }
    let cells =
        crate::rich_projection::table_alignment::source_selection(p, target).ok_or(UNMAPPED)?;
    if &cells == source {
        return Ok(());
    }
    // A complete run in one authored row may include the delimiters
    // between selected cells. Across rows a rectangle can silently omit a
    // third column, even if both visual endpoints happen to be exact.
    let &(a, h) = source.ranges.get(source.primary).ok_or(UNMAPPED)?;
    let lo = a.min(h);
    let hi = a.max(h);
    let first = cells.ranges.first().ok_or(UNMAPPED)?;
    let last = cells.ranges.last().ok_or(UNMAPPED)?;
    if first.0.min(first.1) != lo
        || last.0.max(last.1) != hi
        || cells.primary != if a > h { 0 } else { cells.ranges.len() - 1 }
        || p.source[lo..hi].contains('\n')
        || !cells.ranges.windows(2).all(|w| {
            let gap = w[0].0.max(w[0].1)..w[1].0.min(w[1].1);
            p.source
                .get(gap)
                .is_some_and(|s| s.trim_matches([' ', '\t']) == "|")
        })
    {
        return Err(UNMAPPED.into());
    }
    Ok(())
}

/// Do not turn the two ends of a selected divider into a selection from
/// the end of the paragraph above to the start of the paragraph below.
pub(super) fn selected_rule(
    p: &Projection,
    source: &ExternalSelections,
) -> Result<Option<usize>, String> {
    let &(a, h) = source.ranges.get(source.primary).ok_or(UNMAPPED)?;
    if a == h {
        return Ok(None);
    }
    let range = a.min(h)..a.max(h);
    let mut pos = 0;
    for (i, block) in p.blocks.iter().enumerate() {
        if block.source.start > range.end {
            break;
        }
        if block.node.ty().name() == "horizontalRule"
            && let Some(span) = p.handle_root_span(i)
            && span.start <= range.start
            && span.end >= range.end
        {
            return if span == range {
                Ok(Some(pos))
            } else {
                Err(UNMAPPED.into())
            };
        }
        pos += block.node.node_size();
    }
    Ok(None)
}

impl RichOwner {
    /// Deleting only the marker in source leaves the surrounding line
    /// endings intact. Four such LFs project an empty paragraph. Mirror it
    /// in the same transaction only if the original Store witness matches.
    pub(super) fn erase_source_rule(
        &self,
        old: &EditorState,
        tr: &mut Transaction,
    ) -> Result<Option<(Range<usize>, Projection)>, String> {
        let Some((token, pos)) = self.source_rule.get() else {
            return Ok(None);
        };
        let sel = old.selection();
        if sel.from() != pos
            || sel
                .as_node()
                .is_none_or(|node| node.node().ty().name() != "horizontalRule")
            || self
                .selection_checkpoint(sel)
                .is_none_or(|(current, _)| current != token)
        {
            return Ok(None);
        }
        let [step] = tr.steps.as_slice() else {
            return Ok(None);
        };
        let Some(step) = step.as_any().downcast_ref::<ReplaceStep>() else {
            return Ok(None);
        };
        if step.structure
            || (step.from, step.to) != (sel.from(), sel.to())
            || step.slice.size() != 0
        {
            return Ok(None);
        }
        let p = self.projection.borrow();
        let err = "该富文本操作不能保真往返；请在纯文本视图编辑此结构";
        let index = sel.resolved_from().index(0);
        let range = p.handle_root_span(index).ok_or(err)?;
        let mut raw = p.source.clone();
        raw.replace_range(range.clone(), "");
        let parsed = Projection::parse_live(tr.doc(), raw)?;
        if tr.doc() != &parsed.doc {
            let empty = old
                .schema()
                .node("paragraph", None, Fragment::empty(), vec![])
                .map_err(|_| err)?;
            tr.insert(pos, Fragment::from(vec![empty]))
                .map_err(|_| err)?;
            tr.set_selection(TextSelection::create(tr.doc(), pos + 1, None));
        }
        if tr.doc() != &parsed.doc {
            return Err(err.into());
        }
        Ok(Some((range, parsed)))
    }
}
