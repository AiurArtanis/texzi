//! Session-only ownership of Markdown space entities written by rich input.
//! Undo restores a Store token even though its revision advances. A sibling
//! sees the same token, while a reopened file has a new Owner and an empty map.
use super::{NativeView, doc};
use crate::rich_projection::GeneratedSpaces;
use std::{cell::RefCell, collections::HashMap};

pub(super) type History = RefCell<HashMap<doc::StateToken, GeneratedSpaces>>;

impl NativeView {
    fn space_state(
        &self,
        store: &doc::Store,
        revision: u64,
    ) -> Option<(doc::DocId, doc::StateToken)> {
        let doc = store.view(self.view).ok()?.doc;
        let state = store.snapshot(doc).ok()?;
        (state.revision.0 == revision).then_some((doc, state.token))
    }

    pub(crate) fn generated_heading_spaces(&self, revision: u64) -> GeneratedSpaces {
        let history = self.owner.heading_spaces.borrow();
        if history.is_empty() {
            return GeneratedSpaces::default();
        }
        self.space_state(&self.owner.store.borrow(), revision)
            .and_then(|(_, token)| history.get(&token).cloned())
            .unwrap_or_default()
    }

    pub(crate) fn record_heading_spaces(&self, revision: u64, spaces: &GeneratedSpaces) {
        if spaces.is_empty() {
            return;
        }
        let store = self.owner.store.borrow();
        let Some((doc, token)) = self.space_state(&store, revision) else {
            return;
        };
        let mut history = self.owner.heading_spaces.borrow_mut();
        history.insert(token, spaces.clone());
        // Grouped typing, a new undo branch and history eviction can retire
        // tokens. Amortize collection and never keep document or history roots.
        let Ok((undo, redo)) = store.history_depth(doc) else {
            return;
        };
        if history.len() > (2 * (undo + redo + 1)).max(32)
            && let Ok(live) = store.retained_state_tokens(doc)
        {
            *history = live
                .filter_map(|token| history.remove(&token).map(|s| (token, s)))
                .collect();
        }
    }
}
