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

/// Resolve a completed reference or a newly available definition, in either
/// typing order. Keep incomplete and unresolved notes editable.
/// This changes only the pending rich state. Store still receives the original
/// insertion with its original intent, source caret and history grouping.
pub(super) fn complete_reference(
    before: &super::Projection,
    typed: &super::Projection,
    state: &EditorState,
    applied: &[Transaction],
    edits: &[texzi_markdown::change::SourceEdit],
) -> Option<(super::Projection, EditorState, Transaction)> {
    use nsh_base::rich_editor::state::TransactionOrigin;

    let [(range, added)] = edits else { return None };
    let [input] = applied else { return None };
    if input.origin() != Some(&TransactionOrigin::Input)
        || input.steps.len() != 1
        || !state.selection().empty()
        || state.selection().as_text().is_none()
    {
        return None;
    }
    let end = range.start.checked_add(added.len())?;
    if !before.literal_footnotes.is_empty()
        && let Some(resolved) = complete_definition(before, typed, state, range, end)
    {
        return Some(resolved);
    }
    if !range.is_empty() || !added.ends_with(']') {
        return None;
    }
    let i = typed
        .literal_footnotes
        .partition_point(|&pos| pos < end)
        .checked_sub(1)?;
    let start = typed.literal_footnotes[i];
    let token = typed.source.get(start..end)?;
    let (id, len) = texzi_markdown::footnote::reference(token)?;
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

    resolve_at(typed, state, id, &[(start, from..caret)], end)
}

/// A literal reference entered before its definition is outside the write
/// range. Only change its display when the edited label first becomes a
/// destination. Never infer a new binding from a bare spelling elsewhere.
fn complete_definition(
    before: &super::Projection,
    typed: &super::Projection,
    state: &EditorState,
    old: &Range<usize>,
    end: usize,
) -> Option<(super::Projection, EditorState, Transaction)> {
    let caret = state.selection().resolved_from();
    if caret.depth != 1 || caret.parent().ty().name() != "paragraph" {
        return None;
    }
    let block = typed.blocks.get(caret.index(0))?;
    let raw = typed.source.get(block.source.clone())?;
    let id = texzi_markdown::footnote::definition(raw)?;
    let (_, label) = texzi_markdown::footnote::reference(raw)?;
    if block.opaque
        || old.start < block.source.start
        || old.start > block.source.start + label
        || before.footnote_destination(id).is_some()
        || typed.footnote_destination(id)? != caret.start(1)
        || typed.rich_position(end)? != state.selection().head()
    {
        return None;
    }
    let token = &raw[..label];
    let mut refs = Vec::new();
    for &start in &typed.literal_footnotes {
        if !typed.source.get(start..)?.starts_with(token) {
            continue;
        }
        let previous = if start + label <= old.start {
            start
        } else if start >= end {
            old.end.checked_add(start - end)?
        } else {
            continue;
        };
        if before.literal_footnotes.binary_search(&previous).is_err()
            || !before.source.get(previous..)?.starts_with(token)
        {
            continue;
        }
        let from = typed.rich_position(start)?;
        let to = typed.rich_position(start + label)?;
        let node = state.doc().resolve(from).ok()?.node_after()?;
        if node.marks().is_empty()
            && node.text()?.starts_with(token)
            && to == from + token.encode_utf16().count()
        {
            refs.push((start, from..to));
        }
    }
    if refs.is_empty() {
        return None;
    }
    resolve_at(typed, state, id, &refs, end)
}

fn resolve_at(
    typed: &super::Projection,
    state: &EditorState,
    id: &str,
    refs: &[(usize, Range<usize>)],
    end: usize,
) -> Option<(super::Projection, EditorState, Transaction)> {
    use nsh_base::rich_editor::{model::Fragment, state::TransactionOrigin};

    // Reuse the importer's decision on tokens, links, escapes and attributes.
    // Other live notes retain their original literal representation.
    let mut literals = typed.literal_footnotes.clone();
    literals.retain(|pos| refs.binary_search_by_key(pos, |(byte, _)| *byte).is_err());
    let parsed = super::Projection::parse_with_literal_notes(
        state.doc().ty().schema(),
        typed.source.clone(),
        literals,
    )
    .ok()?;
    parsed.footnote_destination(id)?;
    let mut tr = state.tr();
    for (byte, range) in refs.iter().rev() {
        let at = parsed.rich_position(*byte)?;
        let atom = parsed.doc.node_at(at)?;
        if id_of_reference(&atom) != Some(id)
            || parsed.rich_position(byte + id.len() + 3) != Some(at + 1)
        {
            return None;
        }
        tr.replace_with(range.start, range.end, Fragment::from(vec![atom]))
            .ok()?;
    }
    let caret = parsed.rich_position(end)?;
    if tr.doc() != &parsed.doc || tr.selection().head() != caret {
        return None;
    }
    tr.set_selection(TextSelection::create(tr.doc(), caret, None));
    tr.set_origin(TransactionOrigin::Input);
    let (next, mut steps) = state.apply_transaction(tr).ok()?;
    if steps.len() != 1
        || next.doc() != &parsed.doc
        || !next.selection().empty()
        || next.selection().head() != caret
    {
        return None;
    }
    Some((parsed, next, steps.pop()?))
}

/// NSH removes the definition but leaves the unchanged references as atoms.
/// Expand precisely those that lost their destination. This is a projection
/// transition only, after write scope was fixed from the original command.
pub(super) fn release_unbound(
    projected: &super::Projection,
    state: &EditorState,
) -> Option<(super::Projection, EditorState, Transaction)> {
    use nsh_base::rich_editor::{model::Fragment, state::TransactionOrigin};
    let mut tr = state.tr();
    for &byte in projected.unbound_atoms.iter().rev() {
        let pos = projected.rich_position(byte)?;
        let atom = state.doc().node_at(pos)?;
        let id = id_of_reference(&atom)?;
        let raw = atom.attrs().get("source")?.as_str()?;
        if !atom.marks().is_empty()
            || projected.footnote_destination(id).is_some()
            || projected.source.get(byte..byte + raw.len())? != raw
            || projected.rich_position(byte + raw.len()) != Some(pos + 1)
        {
            return None;
        }
        tr.replace_with(
            pos,
            pos + 1,
            Fragment::from(state.schema().text(raw, vec![])),
        )
        .ok()?;
    }
    let parsed = super::Projection::parse_with_literal_notes(
        state.schema(),
        projected.source.clone(),
        projected.literal_footnotes.clone(),
    )
    .ok()?;
    if tr.doc() != &parsed.doc {
        return None;
    }
    let selection = tr.selection();
    tr.set_origin(TransactionOrigin::Input);
    let (next, mut steps) = state.apply_transaction(tr).ok()?;
    if steps.len() != 1
        || next.doc() != &parsed.doc
        || next.selection().anchor() != selection.anchor()
        || next.selection().head() != selection.head()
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
    let Some(pos) = pos else {
        // A pending spelling is editable text. Witness its exact mapped
        // bytes and check that no primary gesture is armed on its glyph.
        let active = gate.active.borrow();
        let projection = active.as_ref().unwrap().projection.borrow();
        assert_eq!(&projection.doc, state.doc());
        assert!(projection.footnote_destination(id).is_none());
        let spelling = format!("[^{id}]");
        let byte = *projection
            .literal_footnotes
            .iter()
            .find(|&&at| projection.source[at..].starts_with(&spelling))
            .expect("an actual pending reference with this ID");
        let pos = projection.rich_position(byte).unwrap() + 1;
        assert!(state.doc().node_at(pos).unwrap().is_text());
        assert!(state.plugins().iter().all(|p| {
            p.completed_click_target(&state, pos, &ClickEvent::default(), &|a, b| {
                a <= pos && pos < b
            })
            .is_none()
        }));
        return;
    };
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
