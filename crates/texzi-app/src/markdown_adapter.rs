//! NSH dispatch priority and translation to logical Markdown edit scopes.
//! Ask the command providers to interpret their
//! private metadata. A provider error stops fallback to generic steps.
use crate::rich_projection::Projection;
use nsh_base::rich_editor::{
    model::Node,
    state::{Selection, Transaction, TransactionOrigin},
    transform::{AddMarkStep, ReplaceStep},
};
use std::ops::Range;
use texzi_markdown::change::SourceEdit;

impl Projection {
    pub fn transaction_edits(
        &self,
        next: &Node,
        applied: &[Transaction],
    ) -> Result<Vec<SourceEdit>, String> {
        self.transaction_edits_with_projection(next, applied)
            .map(|(edits, _)| edits)
    }

    pub fn transaction_edits_with_projection(
        &self,
        next: &Node,
        applied: &[Transaction],
    ) -> Result<(Vec<SourceEdit>, Option<Self>), String> {
        if let Some((edits, verified)) = self.object_edits(next, applied)? {
            return Ok((edits, Some(verified)));
        }
        if let Some((edits, verified)) = crate::rich_commands::mark_edits(self, next, applied)? {
            return Ok((edits, Some(verified)));
        }
        if let Some((edits, verified)) = crate::rich_owner::slash_edits(self, next, applied)? {
            return Ok((edits, Some(verified)));
        }
        if let Some((edits, verified)) = crate::rich_commands::spacing_edits(self, next, applied)? {
            return Ok((edits, Some(verified)));
        }
        let mut projection = None;
        let edits = self.step_edits(next, applied, &mut projection)?;
        Ok((edits, projection))
    }
}

pub(crate) enum InputBasis<'a> {
    // The selection before applying any transaction or appended plugin steps.
    Selection(&'a Selection),
    // RichOwner replays the literal part of a real inputRule$ without an origin.
    Rule(Range<usize>),
}

/// The only child of a plain paragraph has one text spelling per mapped
/// boundary (which can span an entire entity or escape). Exclude marked
/// seams, atom edges, generated heading spaces and structural replacements.
pub(super) fn intent_scope(
    p: &Projection,
    target: &Node,
    applied: &[Transaction],
    basis: InputBasis<'_>,
) -> Option<Vec<Range<usize>>> {
    let [tr] = applied else { return None };
    let [step] = &tr.steps[..] else { return None };
    if p.doc.child_count() != target.child_count() {
        return None;
    }
    let (start, end, add_mark) = if let Some(step) = step.as_any().downcast_ref::<ReplaceStep>() {
        // The NSH cut handler uses delete_selection without setting an
        // origin. Its complete, nonempty old selection is independent evidence.
        // An arbitrary untagged ReplaceStep carries no such grant.
        let witnessed = match basis {
            InputBasis::Rule(range) => range == (step.from..step.to),
            InputBasis::Selection(selection) => {
                tr.origin().is_none()
                    && selection.as_text().is_some()
                    && !selection.empty()
                    && (step.from, step.to) == (selection.from(), selection.to())
                    && step.slice.content.child_count() == 0
            }
        };
        if !witnessed
            && !matches!(
                tr.origin(),
                Some(TransactionOrigin::Input | TransactionOrigin::Paste)
            )
        {
            return None;
        }
        if step.structure
            || step.slice.open_start != 0
            || step.slice.open_end != 0
            || !(0..step.slice.content.child_count()).all(|i| step.slice.content.child(i).is_text())
        {
            return None;
        }
        (step.from, step.to, false)
    } else if let Some(mark) = step.as_any().downcast_ref::<AddMarkStep>() {
        if tr.origin() != Some(&TransactionOrigin::User)
            || !matches!(mark.mark.ty.name(), "bold" | "italic")
            || mark.from >= mark.to
        {
            return None;
        }
        (mark.from, mark.to, true)
    } else {
        return None;
    };
    let from = p.doc.resolve(start).ok()?;
    let to = p.doc.resolve(end).ok()?;
    if from.depth != 1 || !from.same_parent(&to) {
        return None;
    }
    let block = p.blocks.get(from.index(0))?;
    let plain = |n: &Node| {
        n.ty().name() == "paragraph"
            && (n.child_count() == 0
                || n.child_count() == 1 && n.child(0).is_text() && n.child(0).marks().is_empty())
    };
    if block.opaque || !plain(&block.node) || !add_mark && !plain(target.child(from.index(0))) {
        return None;
    }
    // A rich edge may touch two Markdown spellings. Never turn the old
    // navigation choice (one of them) into a grant to write either side.
    let point = |parent_offset: usize| {
        if block.source.is_empty() && parent_offset == 0 && block.node.content().size() == 0 {
            return Some(block.source.start);
        }
        block.unique_text_source(parent_offset + 1)
    };
    let a = point(from.parent_offset)?;
    let h = point(to.parent_offset)?;
    if add_mark {
        // In a plain word/space paragraph the selected text is preserved.
        // Only the two insertion points for delimiters belong to this intent.
        let raw = p.source.get(block.source.clone())?;
        let selected = p.source.get(a..h)?;
        if !raw.chars().all(|c| c.is_alphanumeric() || c == ' ')
            || selected.is_empty()
            || selected.trim() != selected
        {
            return None;
        }
        return Some(vec![a..a, h..h]);
    }
    // A typed equation can escape the opening dollars it already owns.
    // Its producer witnesses that exact old spelling before the ReplaceStep.
    // equations::verify separately checks the bytes and the entire target.
    if start == end
        && tr.origin() == Some(&TransactionOrigin::Input)
        && let Some(meta) = tr.get_meta(crate::rich_projection::equations::TYPED)
        && let Some(value) = meta.get(0)
        && let Ok(span) = serde_json::from_value::<Range<usize>>(value.clone())
        && block.source.start <= span.start
        && span.end <= block.source.end
        && span.start <= a
        && h <= span.end
        && let Some(old) = meta.get(1).and_then(|value| value.as_str())
        && old.contains('$')
        && p.source.get(span.clone()) == Some(old)
    {
        return Some(vec![span]);
    }
    Some(vec![a..h])
}

/// A real input rule recognizes either a pair of delimiters, or a block
/// marker ending at the newly typed caret. Its trailing content is not a
/// rewrite target. Entering a fence can add its closer at the far edge.
pub(super) fn rule_scope(
    typed: &Projection,
    target: &Node,
    meta: &serde_json::Value,
    caret: usize,
) -> Option<Vec<Range<usize>>> {
    let at = typed.doc.resolve(caret).ok()?;
    let end = typed.source_position(caret)?;
    if let Some(delimiters) = meta.get("quietDelimiter") {
        let edge = |i: usize| {
            let pos = usize::try_from(delimiters.get(i)?.as_u64()?).ok()?;
            typed.source_position(pos)
        };
        return Some(vec![edge(0)?..edge(1)?, edge(2)?..end]);
    }
    let index = at.index(0);
    let block = typed.blocks.get(index)?;
    if block.opaque || at.parent().ty().name() != "paragraph" {
        return None;
    }
    let mut scopes = vec![block.source.start..end];
    if target
        .maybe_child(index)
        .is_some_and(|n| n.ty().name() == "codeBlock")
    {
        scopes.push(block.source.end..block.source.end);
    }
    Some(scopes)
}
