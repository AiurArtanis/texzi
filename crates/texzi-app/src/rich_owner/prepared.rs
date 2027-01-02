//! Validate a source proposal, submit once to Store and reconcile its receipt.
use super::{ExternalDocument, ExternalSelections, ExternalSnapshot, Projection, RichOwner};
use nsh_base::editor::ExternalUpdate;
use std::ops::Range;
use texzi_document::{DocId, InputKind, ViewId};
use texzi_markdown::change::{ChangeBase, PreparedChange, SourceEdit};

pub(super) enum Failure {
    /// This way of writing the edit does not hold what was meant. The Store was
    /// not asked.
    NotTaken(String),
    Rejected(String),
    /// Store has already committed. Never replay this input.
    Accepted,
}

/// How an edit ended that did not end well. Only the first of these leaves the
/// input to somebody else.
#[derive(Debug)]
pub(super) enum Unfinished {
    /// This way does not know how. The Store was not asked.
    NotTaken(String),
    /// The Store refused, or its text is no longer the one that this was made
    /// for. It is unchanged.
    Rejected(String),
    /// The Store has the edit, and only the view may have to catch up. The same
    /// input once more would be a second edit.
    Written(String),
}

impl Unfinished {
    /// The same after an edit that the Store took before.
    pub(super) fn after_an_edit(self) -> Self {
        Self::Written(self.into())
    }
}

impl From<Unfinished> for String {
    fn from(end: Unfinished) -> Self {
        let (Unfinished::NotTaken(reason)
        | Unfinished::Rejected(reason)
        | Unfinished::Written(reason)) = end;
        reason
    }
}

impl From<String> for Unfinished {
    fn from(reason: String) -> Self {
        Self::NotTaken(reason)
    }
}

impl From<&str> for Unfinished {
    fn from(reason: &str) -> Self {
        Self::NotTaken(reason.into())
    }
}

pub(super) type Binding = (u64, DocId, ViewId);

#[cfg(test)]
thread_local! {
    /// The receipt of the next accepted edit does not fit it.
    pub(crate) static LOSE_RECEIPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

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
        let Some(mut scope) = scope else {
            let update = self
                .native
                .edit_scoped(base.revision, base.view_epoch, edits, after, kind)
                .map_err(Failure::Rejected)?;
            #[cfg(test)]
            if LOSE_RECEIPT.take() {
                return Err(Failure::Accepted);
            }
            return Ok(update);
        };
        old.generated_spaces
            .allow_literal_spaces(&mut scope, &edits);
        let prepared = PreparedChange::prepare(binding, &old.source, &new.source, &scope, edits)
            .map_err(|e| Failure::NotTaken(format!("无法验证本次 Markdown 编辑范围：{e:?}")))?;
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
        #[cfg(test)]
        if LOSE_RECEIPT.take() {
            return Err(Failure::Accepted);
        }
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
    use crate::markdown_adapter::{InputBasis, intent_scope};
    use nsh_base::rich_editor::state::TransactionOrigin;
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
            let scopes = intent_scope(
                &projection,
                next.doc(),
                &applied,
                InputBasis::Selection(state.selection()),
            )
            .unwrap();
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
        assert!(
            intent_scope(
                &projection,
                unchanged.doc(),
                &selection_only,
                InputBasis::Selection(state.selection())
            )
            .is_none()
        );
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
        let scopes = intent_scope(
            &projection,
            next.doc(),
            &applied,
            InputBasis::Selection(right.selection()),
        )
        .unwrap();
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

    #[test]
    fn typed_equation_only_expands_the_input_scope_to_the_witnessed_dollars() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let owner = RichOwner::new(
            NativeView::fixture("A $$ B\n\nTail __keep__"),
            signal(String::new()),
        )
        .unwrap();
        let initial = owner.session.state();
        let mut selection = initial.tr();
        selection.set_selection(nsh_base::rich_editor::state::TextSelection::create(
            initial.doc(),
            4,
            None,
        ));
        let state = initial.apply(selection).unwrap();
        assert_eq!(state.selection().head(), 4);
        let typed = super::super::equations::typed::on_input(&owner, &state, 4, "x").unwrap();
        let mut plain = state.tr();
        plain.insert_text("x", Some(4), Some(4));
        plain.set_origin(TransactionOrigin::Input);
        for (tr, expected) in [(typed, 2..4), (plain, 3..3)] {
            let (next, applied) = state.apply_transaction(tr).unwrap();
            let projection = owner.projection.borrow();
            let scope = intent_scope(
                &projection,
                next.doc(),
                &applied,
                InputBasis::Selection(state.selection()),
            )
            .unwrap();
            assert_eq!(scope, [expected]);
        }
    }

    #[test]
    fn untagged_cut_is_bound_to_the_actual_previous_selection() {
        use nsh_base::rich_editor::state::TextSelection;
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let owner = RichOwner::new(NativeView::fixture("A&amp;B"), signal(String::new())).unwrap();
        let initial = owner.session.state();
        let mut tr = initial.tr();
        tr.set_selection(TextSelection::create(initial.doc(), 3, Some(2)));
        let state = initial.apply(tr).unwrap();
        let mut cut = state.tr();
        cut.delete_selection();
        assert!(cut.origin().is_none());
        let (next, applied) = state.apply_transaction(cut).unwrap();
        let projection = owner.projection.borrow();
        let scope = |selection| {
            intent_scope(
                &projection,
                next.doc(),
                &applied,
                InputBasis::Selection(selection),
            )
        };
        assert_eq!(scope(state.selection()).unwrap(), [1..6]);
        assert!(scope(initial.selection()).is_none());
        let mut replacement = state.tr();
        replacement.insert_text("b", None, None);
        let (other, steps) = state.apply_transaction(replacement).unwrap();
        assert!(
            intent_scope(
                &projection,
                other.doc(),
                &steps,
                InputBasis::Selection(state.selection())
            )
            .is_none()
        );
    }
}
