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

/// A reference to an existing definition can become an atom as soon as the
/// closing bracket is committed. Keep incomplete and unresolved notes editable.
/// This changes only the pending rich state. Store still receives the original
/// insertion with its original intent, source caret and history grouping.
pub(super) fn complete_reference(
    before: &super::Projection,
    typed: &super::Projection,
    state: &EditorState,
    applied: &[Transaction],
    edits: &[texzi_markdown::change::SourceEdit],
) -> Option<(super::Projection, EditorState, Transaction)> {
    use nsh_base::rich_editor::{model::Fragment, state::TransactionOrigin};

    let [(range, added)] = edits else { return None };
    let [input] = applied else { return None };
    if !range.is_empty()
        || !added.ends_with(']')
        || input.origin() != Some(&TransactionOrigin::Input)
        || input.steps.len() != 1
        || !state.selection().empty()
        || state.selection().as_text().is_none()
    {
        return None;
    }
    let end = range.start.checked_add(added.len())?;
    let i = typed
        .literal_footnotes
        .partition_point(|&pos| pos < end)
        .checked_sub(1)?;
    let start = typed.literal_footnotes[i];
    let token = typed.source.get(start..end)?;
    let (id, len) = quiet_core::paste::footnote_ref(token)?;
    if len != token.len() {
        return None;
    }
    before.footnote_destination(id)?;
    let caret = state.selection().head();
    let from = caret.checked_sub(token.encode_utf16().count())?;
    let left = state.selection().resolved_from().node_before()?;
    if !left.marks().is_empty()
        || !left.text()?.ends_with(token)
        || typed.rich_position(start) != Some(from)
        || typed.rich_position(end) != Some(caret)
    {
        return None;
    }

    // Reuse the importer's decision on tokens, links, escapes and attributes.
    // Other live notes retain their original literal representation.
    let mut literals = typed.literal_footnotes.clone();
    literals.remove(i);
    let parsed = super::Projection::parse_with_literal_notes(
        state.doc().ty().schema(),
        typed.source.clone(),
        literals,
    )
    .ok()?;
    parsed.footnote_destination(id)?;
    let atom = parsed.doc.node_at(from)?;
    if id_of_reference(&atom) != Some(id) || parsed.rich_position(end) != Some(from + 1) {
        return None;
    }
    let mut tr = state.tr();
    tr.replace_with(from, caret, Fragment::from(vec![atom]))
        .ok()?;
    tr.set_selection(TextSelection::create(tr.doc(), from + 1, None));
    tr.set_origin(TransactionOrigin::Input);
    let (next, mut steps) = state.apply_transaction(tr).ok()?;
    if steps.len() != 1
        || next.doc() != &parsed.doc
        || !next.selection().empty()
        || next.selection().head() != from + 1
    {
        return None;
    }
    Some((parsed, next, steps.pop()?))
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
