//! Translate the intent's coordinates before examining the source patch.
//! Structural commands retain their individual projection/provenance contracts.
use super::{
    ExternalDocument, ExternalSelections, ExternalSnapshot, Projection, RichOwner, Transaction,
    TransactionOrigin,
};
use nsh_base::{
    editor::ExternalUpdate,
    rich_editor::{
        model::Node,
        transform::{AddMarkStep, ReplaceStep},
    },
};
use std::ops::Range;
use texzi_document::{DocId, InputKind, ViewId};
use texzi_markdown::change::{ChangeBase, PreparedChange, SourceEdit};

pub(super) enum Failure {
    Rejected(String),
    /// Store has already committed. Never replay this input.
    Accepted,
}

/// The only child of a plain paragraph has one text spelling per mapped
/// boundary (which can span an entire entity or escape). Exclude marked
/// seams, atom edges, generated heading spaces and structural replacements.
pub(super) fn intent_scope(
    p: &Projection,
    target: &Node,
    applied: &[Transaction],
    // The literal first half of inputRule$ is synthesized by the owner from
    // the actual input event. It carries no NSH origin of its own.
    rule_input: Option<Range<usize>>,
) -> Option<Vec<Range<usize>>> {
    let [tr] = applied else { return None };
    let [step] = &tr.steps[..] else { return None };
    if p.doc.child_count() != target.child_count() {
        return None;
    }
    let (start, end, add_mark) = if let Some(step) = step.as_any().downcast_ref::<ReplaceStep>() {
        if rule_input != Some(step.from..step.to)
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

pub(super) type Binding = (u64, DocId, ViewId);

impl RichOwner {
    pub(super) fn change_base(
        &self,
        snapshot: &ExternalSnapshot,
    ) -> Result<ChangeBase<Binding>, String> {
        self.native.inspect(|store, id| {
            let view = store.view(id).map_err(|e| format!("{e:?}"))?;
            Ok(ChangeBase {
                owner: (self.id, view.doc, id),
                revision: snapshot.revision,
                view_epoch: snapshot.view_epoch,
            })
        })
    }

    pub(super) fn commit_projected(
        &self,
        binding: ChangeBase<Binding>,
        base: &ExternalSnapshot,
        old: &Projection,
        new: &Projection,
        scope: Option<Vec<Range<usize>>>,
        edits: Vec<SourceEdit>,
        after: ExternalSelections,
        kind: InputKind,
    ) -> Result<ExternalUpdate, Failure> {
        let Some(scope) = scope else {
            return self
                .native
                .edit_scoped(base.revision, base.view_epoch, edits, after, kind)
                .map_err(Failure::Rejected);
        };
        let prepared = PreparedChange::prepare(binding, &old.source, &new.source, &scope, edits)
            .map_err(|e| Failure::Rejected(format!("无法验证本次 Markdown 编辑范围：{e:?}")))?;
        let (edits, expected) = self
            .native
            .inspect(|store, id| {
                let view = store.view(id).map_err(|e| format!("{e:?}"))?;
                let snapshot = store.snapshot(view.doc).map_err(|e| format!("{e:?}"))?;
                let source = snapshot.body.source();
                prepared
                    .into_submission(
                        ChangeBase {
                            owner: (self.id, view.doc, id),
                            revision: snapshot.revision.0,
                            view_epoch: view.epoch,
                        },
                        source.len_bytes(),
                        |range, bytes| source.get_byte_slice(range).is_some_and(|s| s == bytes),
                    )
                    .map_err(|e| format!("Markdown 编辑依据已失效：{e:?}"))
            })
            .map_err(Failure::Rejected)?;
        // No UI callbacks between the live read and submit. Store verifies
        // revision, view epoch, grapheme boundaries and selection under its
        // own mutable borrow before it publishes any history or body changes.
        let update = self
            .native
            .edit_scoped(base.revision, base.view_epoch, edits, after.clone(), kind)
            .map_err(Failure::Rejected)?;
        let Some(deltas) = &update.edits else {
            return Err(Failure::Accepted);
        };
        let changed = !deltas.is_empty();
        let moved = base.selections != after;
        if base.revision.checked_add(u64::from(changed)) != Some(update.snapshot.revision)
            || base.view_epoch.checked_add(u64::from(changed || moved))
                != Some(update.snapshot.view_epoch)
            || update.snapshot.selections != after
            || !expected.matches(
                update.snapshot.rope.len_bytes(),
                deltas.iter().rev().map(|(r, s)| (r, s.as_str())),
            )
        {
            return Err(Failure::Accepted);
        }
        Ok(update)
    }

    pub(super) fn recover_accepted(&self, message: &str) -> String {
        // Re-read the sole owner, never submit another edit on an uncertain
        // acknowledgement. Other views must see the already accepted update.
        if self.native.is_composing() {
            // The owner's existing composition-aware effect rebuilds when
            // this input object is released. Keep the IME session alive.
            self.native.notify();
            return message.to_owned();
        }
        let rebuilt = self.refresh_projection(true);
        self.native.notify();
        match rebuilt {
            Ok(()) => message.to_owned(),
            Err(e) => format!("{message}；富文本视图无法恢复，请切换到纯文本：{e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_owner::NativeView;
    use nsh_core::prelude::signal;

    #[test]
    fn a_mark_in_the_second_plain_paragraph_grants_only_its_two_delimiter_positions() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let owner =
            RichOwner::new(NativeView::fixture("word\n\nword"), signal(String::new())).unwrap();
        let state = owner.session.state();
        let projection = owner.projection.borrow();
        let from = state.doc().child(0).node_size() + 1;
        let to = from + 4;
        for name in ["bold", "italic"] {
            let mut tr = state.tr();
            tr.set_origin(TransactionOrigin::User);
            tr.add_mark(from, to, state.schema().mark(name, None).unwrap())
                .unwrap();
            let (next, applied) = state.apply_transaction(tr).unwrap();
            let scopes = intent_scope(&projection, next.doc(), &applied, None).unwrap();
            assert_eq!(scopes, [6..6, 10..10]);
            let wrong = PreparedChange::prepare(
                owner
                    .change_base(&owner.native.snapshot().unwrap())
                    .unwrap(),
                &projection.source,
                "word\n\n**word**",
                &scopes,
                vec![(6..10, "**word**".into())],
            );
            assert_eq!(
                wrong.err(),
                Some(texzi_markdown::change::ChangeError::OutsideIntent)
            );
        }
        let (unchanged, selection_only) = state.apply_transaction(state.tr()).unwrap();
        assert!(intent_scope(&projection, unchanged.doc(), &selection_only, None).is_none());
    }

    #[test]
    fn a_prepared_input_from_a_different_owner_cannot_edit_an_identical_store() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let a = RichOwner::new(NativeView::fixture("A&amp;B"), signal(String::new())).unwrap();
        let b = RichOwner::new(NativeView::fixture("A&amp;B"), signal(String::new())).unwrap();
        let right = b.session.state();
        let before = b.native.snapshot().unwrap();
        let foreign = a.change_base(&a.native.snapshot().unwrap()).unwrap();
        let mut tr = right.tr();
        tr.set_origin(TransactionOrigin::Input);
        tr.insert_text("C", Some(3), Some(4));
        let (next, applied) = right.apply_transaction(tr).unwrap();
        let projection = b.projection.borrow();
        let scopes = intent_scope(&projection, next.doc(), &applied, None).unwrap();
        let edits = projection.transaction_edits(next.doc(), &applied).unwrap();
        let candidate = Projection::parse(right.schema(), "A&amp;C".into()).unwrap();
        let result = b.commit_projected(
            foreign,
            &before,
            &projection,
            &candidate,
            Some(scopes),
            edits,
            ExternalSelections {
                primary: 0,
                ranges: vec![(7, 7)],
            },
            InputKind::Typing,
        );
        assert!(matches!(result, Err(Failure::Rejected(ref e)) if e.contains("StaleOwner")));
        let after = b.native.snapshot().unwrap();
        assert_eq!(
            (after.revision, after.view_epoch),
            (before.revision, before.view_epoch)
        );
        assert_eq!(after.selections, before.selections);
        assert_eq!(after.rope, "A&amp;B");
        assert_eq!(b.native.can_history(), (false, false));
    }
}
