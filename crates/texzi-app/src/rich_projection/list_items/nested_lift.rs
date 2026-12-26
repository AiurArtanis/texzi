//! Lifting a middle item of a nested list reattaches the remaining siblings
//! as its children. In Markdown their source lines can stay exactly in place.
use super::{
    Edit, LaterParagraphs, Node, Projection, ReplaceAroundStep, Transaction, indent_candidates,
    item_sources, verified,
};

pub(super) fn middle_bullet(
    projection: &Projection,
    next: &Node,
    tr: &Transaction,
) -> Option<Vec<Edit>> {
    let [wrap, lift] = tr.steps.as_slice() else {
        return None;
    };
    let wrap = wrap.as_any().downcast_ref::<ReplaceAroundStep>()?;
    let lift = lift.as_any().downcast_ref::<ReplaceAroundStep>()?;
    if !wrap.structure
        || !lift.structure
        || tr.origin().is_some()
        || tr.docs.first()? != &projection.doc
        || !tr.selection().empty()
        || (wrap.slice.open_start, wrap.slice.open_end, wrap.insert) != (1, 0, 1)
        || (lift.slice.open_start, lift.slice.open_end, lift.insert) != (2, 0, 2)
    {
        return None;
    }

    // NSH lift_to_outer_list closes the item around all its younger siblings,
    // then lifts exactly that enlarged item out of the parent's final list.
    let at = projection.doc.resolve(wrap.from).ok()?;
    if at.depth != 4
        || at.node(1).ty().name() != "bulletList"
        || at.node(3).ty().name() != "bulletList"
        || at.index(3) == 0
        || at.node(4).child_count() != 1
        || wrap.from != at.end(4)
        || wrap.gap_from != at.after(4)
        || wrap.gap_from >= wrap.gap_to
        || wrap.gap_to != at.end(3)
        || wrap.to != wrap.gap_to
    {
        return None;
    }
    let wrapped = tr.docs.get(1)?.resolve(wrap.from).ok()?;
    if wrapped.depth != 4
        || wrapped.node(4).child_count() != 2
        || !wrapped.node(4).child(1).same_markup(at.node(3))
        || lift.from != at.before(4)
        || lift.gap_from != wrapped.before(4)
        || lift.gap_to != wrapped.after(4)
        || lift.to != wrapped.after(2)
    {
        return None;
    }
    let block = projection.blocks.get(at.index(0))?;
    let items = item_sources(block, &projection.source, LaterParagraphs::Reject)?;
    let item = items
        .iter()
        .find(|i| i.rich.start == at.before(4) - at.before(1))?;
    let parent = items.get(item.parent?)?;
    if item.paragraph.is_empty() || item.span.end != item.head.body.end {
        return None;
    }
    // Only the lifted line's indentation and, if necessary, its family
    // delimiter may change. Never regenerate any of the following lines.
    let prefix = item.head.prefix.start..item.head.marker.start;
    let mut candidates = Vec::new();
    indent_candidates(
        &projection.source,
        item,
        vec![(prefix, " ".repeat(parent.head.indent))],
        Some(parent),
        &mut candidates,
    );
    candidates
        .into_iter()
        .find_map(|edits| verified(projection, next, edits))
}
