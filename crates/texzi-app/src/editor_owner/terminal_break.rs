//! Only a live Store state can attest to an unfinished hard line. This map
//! contains byte endpoints, never document text or a second undo stack.
use super::{NativeView, doc};
use crate::rich_projection::PendingBreak;
use std::{cell::RefCell, collections::HashMap};

pub(super) type History = RefCell<HashMap<doc::StateToken, PendingBreak>>;

impl NativeView {
    pub(crate) fn pending_break(&self, revision: u64) -> Option<PendingBreak> {
        let edges = self.owner.pending_breaks.borrow();
        if edges.is_empty() {
            return None;
        }
        self.inspect(|store, view| {
            let snap = store.snapshot(store.view(view).ok()?.doc).ok()?;
            (snap.revision.0 == revision).then_some(())?;
            edges.get(&snap.token).copied()
        })
    }

    pub(crate) fn remember_break(&self, revision: u64, edge: PendingBreak) {
        self.inspect(|store, view| {
            let Ok(view) = store.view(view) else { return };
            let Ok(snap) = store.snapshot(view.doc) else {
                return;
            };
            if snap.revision.0 == revision {
                self.remember_break_at(store, &snap, edge);
            }
        });
    }

    pub(super) fn carry_serialized_break(
        &self,
        store: &doc::Store,
        before: doc::StateToken,
        receipt: &doc::Receipt,
    ) {
        if receipt.changed && receipt.forward.is_empty() {
            let edge = self.owner.pending_breaks.borrow().get(&before).copied();
            if let Some(edge) = edge {
                self.remember_break_at(store, &receipt.snapshot, edge);
            }
        }
    }

    fn remember_break_at(&self, store: &doc::Store, snap: &doc::Snapshot, edge: PendingBreak) {
        let mut edges = self.owner.pending_breaks.borrow_mut();
        edges.insert(snap.token, edge);
        if edges.len().is_multiple_of(64)
            && let Ok(live) = store.retained_state_tokens(snap.doc)
        {
            *edges = live
                .filter_map(|t| edges.remove(&t).map(|e| (t, e)))
                .collect();
        }
    }
}
