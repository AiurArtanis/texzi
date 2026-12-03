//! Session-only ownership of Markdown space entities written by rich input.
//! Undo restores a Store token even though its revision advances. A sibling
//! sees the same token, while a reopened file has a new Owner and an empty map.
use super::{NativeView, doc};
use crate::rich_projection::GeneratedSpaces;
use std::{cell::RefCell, collections::HashMap};

pub(super) type History = RefCell<HashMap<doc::StateToken, GeneratedSpaces>>;

impl NativeView {
    fn space_state(&self, store: &doc::Store, revision: u64) -> Option<doc::Snapshot> {
        let doc = store.view(self.view).ok()?.doc;
        let state = store.snapshot(doc).ok()?;
        (state.revision.0 == revision).then_some(state)
    }

    pub(crate) fn generated_heading_spaces(&self, revision: u64) -> GeneratedSpaces {
        self.heading_spaces_in(&self.owner.store.borrow(), revision)
    }

    pub(super) fn heading_spaces_in(&self, store: &doc::Store, revision: u64) -> GeneratedSpaces {
        let history = self.owner.heading_spaces.borrow();
        if history.is_empty() {
            return GeneratedSpaces::default();
        }
        self.space_state(store, revision)
            .and_then(|state| history.get(&state.token).cloned())
            .unwrap_or_default()
    }

    pub(crate) fn record_heading_spaces(&self, revision: u64, spaces: &GeneratedSpaces) {
        if spaces.is_empty() {
            return;
        }
        let store = self.owner.store.borrow();
        let Some(state) = self.space_state(&store, revision) else {
            return;
        };
        self.record_spaces_at(&store, &state, spaces);
    }

    pub(super) fn carry_serialized_spaces(
        &self,
        store: &doc::Store,
        before: doc::StateToken,
        receipt: &doc::Receipt,
    ) {
        if receipt.changed && receipt.forward.is_empty() {
            let previous = self.owner.heading_spaces.borrow().get(&before).cloned();
            if let Some(spaces) = previous {
                self.record_spaces_at(store, &receipt.snapshot, &spaces);
            }
        }
    }

    pub(super) fn record_spaces_at(
        &self,
        store: &doc::Store,
        state: &doc::Snapshot,
        spaces: &GeneratedSpaces,
    ) {
        if spaces.is_empty() {
            return;
        }
        let mut history = self.owner.heading_spaces.borrow_mut();
        history.insert(state.token, spaces.clone());
        // Grouped typing, a new undo branch and history eviction can retire
        // tokens. Amortize collection and never keep document or history roots.
        let Ok((undo, redo)) = store.history_depth(state.doc) else {
            return;
        };
        if history.len() > (2 * (undo + redo + 1)).max(32)
            && let Ok(live) = store.retained_state_tokens(state.doc)
        {
            *history = live
                .filter_map(|token| history.remove(&token).map(|s| (token, s)))
                .collect();
        }
    }
}
