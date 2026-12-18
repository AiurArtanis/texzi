//! Build a single transaction against the old document. No command can
//! accidentally fall back to editing just the primary range.
use super::*;
use nsh_base::rich_editor::transform::ReplaceStep;
use texzi_markdown::{change::SourceEdit, spelling::inline_spellings};
use unicode_segmentation::UnicodeSegmentation;

fn target(doc: &Node, (a, h): Pair, verb: &str) -> Option<Range<usize>> {
    let at = doc.resolve(a).ok()?;
    let end = doc.resolve(h).ok()?;
    if !at.same_parent(&end)
        || !matches!(at.parent().ty().name(), "paragraph" | "heading")
        || !(1..at.depth).all(|depth| {
            matches!(
                at.node(depth).ty().name(),
                "bulletList" | "orderedList" | "taskList" | "listItem" | "taskItem"
            )
        })
        || (0..at.parent().child_count()).any(|i| !at.parent().child(i).is_text())
    {
        return None;
    }
    if a != h || verb == "replace" {
        return Some(a.min(h)..a.max(h));
    }
    let text = at.parent().text_content();
    let mut cursor = at.start(at.depth);
    for ch in text.graphemes(true) {
        let next = cursor + ch.encode_utf16().count();
        if (cursor == a && verb == "Delete") || (next == a && verb == "Backspace") {
            return Some(cursor..next);
        }
        cursor = next;
    }
    // Joining blocks or splitting a grapheme is never part of this command.
    None
}

struct Plan {
    ranges: Vec<Range<usize>>,
    primary: usize,
}
impl Plan {
    fn new(doc: &Node, sel: &Selection, verb: &str) -> Option<Self> {
        let old = &sel.as_custom::<Multi>()?.positions;
        let mut result = Self {
            ranges: vec![],
            primary: 0,
        };
        for (i, &pair) in old.pairs.iter().enumerate() {
            let range = target(doc, pair, verb)?;
            if let Some(prev) = result.ranges.last_mut()
                && prev.end > range.start
            {
                if verb == "replace" {
                    return None;
                }
                prev.start = prev.start.min(range.start);
                prev.end = prev.end.max(range.end);
            } else {
                result.ranges.push(range);
            }
            if i == old.primary {
                result.primary = result.ranges.len() - 1;
            }
        }
        Some(result)
    }
    fn after(&self, text: &str) -> Option<Positions> {
        let width = text.encode_utf16().count();
        let mut shift = 0isize;
        let mut out = Positions {
            pairs: vec![],
            primary: 0,
        };
        for (i, r) in self.ranges.iter().enumerate() {
            let pos = r.start.checked_add_signed(shift)?.checked_add(width)?;
            if out.pairs.last() != Some(&(pos, pos)) {
                out.pairs.push((pos, pos));
            }
            if self.primary == i {
                out.primary = out.pairs.len() - 1;
            }
            shift = shift
                .checked_add(isize::try_from(width).ok()?)?
                .checked_sub(isize::try_from(r.len()).ok()?)?;
        }
        Some(out)
    }
}

pub(super) fn transaction(state: &EditorState, text: &str, verb: &str) -> Option<Transaction> {
    if text.contains(['\n', '\r', '\0']) || (verb == "replace" && text.is_empty()) {
        return None;
    }
    let plan = Plan::new(state.doc(), state.selection(), verb)?;
    let mut tr = state.tr();
    for r in plan.ranges.iter().rev() {
        if text.is_empty() {
            tr.delete(r.start, r.end).ok()?;
        } else {
            tr.insert_text(text, Some(r.start), Some(r.end));
        }
    }
    tr.set_selection(plan.after(text)?.resolve_in(tr.doc())?);
    tr.set_meta(INTENT, json!([verb, text]));
    tr.set_origin(TransactionOrigin::User);
    tr.scroll_into_view();
    Some(tr)
}

pub(in crate::rich_owner) struct Batch {
    pub(in crate::rich_owner) edits: Vec<SourceEdit>,
    pub(in crate::rich_owner) scopes: Vec<Range<usize>>,
    pub(in crate::rich_owner) projection: Projection,
}

pub(in crate::rich_owner) fn prepare(
    p: &Projection,
    old: &EditorState,
    next: &EditorState,
    applied: &[Transaction],
) -> Result<Batch, String> {
    verified(p, old, next, applied).ok_or_else(|| unmapped().into())
}

fn verified(
    p: &Projection,
    old: &EditorState,
    next: &EditorState,
    applied: &[Transaction],
) -> Option<Batch> {
    let [tr] = applied else { return None };
    let meta = tr.get_meta(INTENT)?;
    let verb = meta[0].as_str()?;
    let text = meta[1].as_str()?;
    if !matches!(verb, "replace" | "Backspace" | "Delete")
        || (verb == "replace") == text.is_empty()
        || tr.origin() != Some(&TransactionOrigin::User)
        || text.contains(['\n', '\r', '\0'])
    {
        return None;
    }
    // Check every actual step against its independently derived old range.
    let plan = Plan::new(&p.doc, old.selection(), verb)?;
    let after = plan.after(text)?;
    if tr.steps.len() != plan.ranges.len() || &after.resolve_in(next.doc())? != next.selection() {
        return None;
    }
    let mut scopes: Vec<Range<usize>> = Vec::with_capacity(plan.ranges.len());
    for (r, step) in plan.ranges.iter().zip(tr.steps.iter().rev()) {
        let step = step.as_any().downcast_ref::<ReplaceStep>()?;
        if step.structure
            || step.from != r.start
            || step.to != r.end
            || step.slice.open_start != 0
            || step.slice.open_end != 0
            || step.slice.content.child_count() != usize::from(!text.is_empty())
            || !text.is_empty() && step.slice.content.child(0).text() != Some(text)
        {
            return None;
        }
        let a = p.doc.resolve(r.start).ok()?;
        let b = p.doc.resolve(r.end).ok()?;
        let block = p.blocks.get(a.index(0))?;
        if block.opaque {
            return None;
        }
        let base = a.start(1) - 1;
        let byte = |pos| {
            block.unique_text_source(pos - base).or_else(|| {
                (a.parent().content().size() == 0)
                    .then(|| p.source_position(pos))
                    .flatten()
            })
        };
        let start = byte(r.start)?;
        let end = byte(r.end)?;
        if start > end
            || p.rich_position(start) != Some(r.start)
            || p.rich_position(end) != Some(r.end)
            || !a.same_parent(&b)
            || scopes.last().is_some_and(|prev| prev.end > start)
        {
            return None;
        }
        scopes.push(start..end);
    }
    let variants = inline_spellings(text);
    for (index, spelling) in variants.iter().enumerate() {
        if variants[..index].contains(spelling) {
            continue;
        }
        let mut raw = String::with_capacity(p.source.len());
        let mut cursor = 0;
        let mut edits = Vec::new();
        for r in &scopes {
            raw.push_str(p.source.get(cursor..r.start)?);
            raw.push_str(spelling);
            cursor = r.end;
            if p.source.get(r.clone())? != spelling {
                edits.push((r.clone(), spelling.clone()));
            }
        }
        raw.push_str(p.source.get(cursor..)?);
        let Ok(projection) = Projection::parse_live(next.doc(), raw) else {
            continue;
        };
        if &projection.doc == next.doc() && after.external(&projection).is_some() {
            return Some(Batch {
                edits,
                scopes,
                projection,
            });
        }
    }
    None
}
