//! A completed primary press on a verified reference reveals its definition.
//! Quiet moves the caret to the definition's first position when revealing it.
use super::owner;
use crate::rich_projection::footnotes::id_of_reference;
use nsh_base::rich_editor::state::{
    ClickEvent, EditorState, Plugin, PluginSpec, TextSelection, Transaction,
};
use std::{ops::Range, sync::Arc};

impl super::RichOwner {
    pub(super) fn record_literal_notes(&self, positions: &[usize]) {
        if positions.is_empty() {
            return;
        }
        self.native.inspect(|store, view| {
            let Ok(v) = store.view(view) else { return };
            let Ok(state) = store.snapshot(v.doc) else {
                return;
            };
            let mut history = self.note_history.borrow_mut();
            history.insert(state.token, positions.to_vec());
            if history.len() >= 64
                && history.len().is_multiple_of(64)
                && let Ok(retained) = store.retained_state_tokens(v.doc)
            {
                *history = retained
                    .filter_map(|t| history.remove(&t).map(|p| (t, p)))
                    .collect();
            }
        });
    }
    pub(super) fn history_literal_notes(&self) -> Vec<usize> {
        let history = self.note_history.borrow();
        if history.is_empty() {
            return Vec::new();
        }
        self.native
            .inspect(|store, view| {
                let state = store.snapshot(store.view(view).ok()?.doc).ok()?;
                history.get(&state.token).cloned()
            })
            .unwrap_or_default()
    }
}

struct Footnotes(u64);
pub(super) fn plugin(owner: u64) -> Plugin {
    Arc::new(Footnotes(owner))
}

impl PluginSpec for Footnotes {
    fn completed_click_target(
        &self,
        state: &EditorState,
        pos: usize,
        event: &ClickEvent,
        on_glyph: &dyn Fn(usize, usize) -> bool,
    ) -> Option<Range<usize>> {
        if event.button != 0 || event.shift || event.ctrl || event.alt || event.meta {
            return None;
        }
        [Some(pos), pos.checked_sub(1)]
            .into_iter()
            .flatten()
            .find_map(|at| {
                let node = state.doc().node_at(at)?;
                id_of_reference(&node)?;
                let end = at + node.node_size();
                on_glyph(at, end).then_some(at..end)
            })
    }

    fn handle_completed_click(
        &self,
        state: &EditorState,
        range: Range<usize>,
        dispatch: &mut dyn FnMut(Transaction),
    ) -> bool {
        let Some(node) = state.doc().node_at(range.start) else {
            return false;
        };
        let Some(id) = id_of_reference(&node) else {
            return false;
        };
        if range.len() != node.node_size() {
            return false;
        }
        let Some(owner) = owner(self.0) else {
            return false;
        };
        if owner.session.composing() || owner.native.is_composing() {
            return true;
        }
        let target = {
            let projection = owner.projection.borrow();
            if &projection.doc != state.doc() {
                return true;
            }
            projection.footnote_destination(id)
        };
        if let Some(pos) = target {
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), pos, None));
            tr.scroll_into_view();
            dispatch(tr);
        }
        true
    }
}

#[cfg(all(test, windows))]
pub(crate) fn activate_test_reference(gate: &super::ModeGate, id: &str) {
    let session = gate.session();
    let state = session.state();
    let mut pos = None;
    state.doc().descendants(&mut |node, at, _, _| {
        if pos.is_none() && id_of_reference(node) == Some(id) {
            pos = Some(at);
        }
        true
    });
    let pos = pos.expect("a rendered note with this ID");
    let range = pos..pos + 1;
    let event = ClickEvent::default();
    let (plugin, armed) = state
        .plugins()
        .iter()
        .find_map(|p| {
            p.completed_click_target(&state, pos, &event, &|a, b| (a..b) == range)
                .map(|r| (p, r))
        })
        .expect("mounted primary gesture plugin");
    assert_eq!(armed, range);
    assert!(
        plugin
            .completed_click_target(&state, pos, &event, &|_, _| false)
            .is_none()
    );
    assert!(plugin.handle_completed_click(&state, armed, &mut |tr| session.dispatch(tr).unwrap()));
}
