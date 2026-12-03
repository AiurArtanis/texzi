//! Map Quiet’s topmost selected task blocks to the corresponding GFM markers.
use super::{BlockKind, EditorState, Transaction, session};
use nsh_base::rich_editor::model::ResolvedPos;
use std::collections::BTreeMap;

fn remember(at: &ResolvedPos, selected: &mut BTreeMap<usize, (usize, Option<bool>)>) {
    for level in (1..=at.depth).rev() {
        let item = at.node(level);
        if matches!(item.ty().name(), "listItem" | "taskItem") {
            let start = at.before(level);
            selected.entry(start).or_insert_with(|| {
                (
                    start + item.node_size(),
                    item.attrs()
                        .get("checked")
                        .and_then(|value| value.as_bool()),
                )
            });
            break;
        }
    }
}

fn targets(state: &EditorState) -> Vec<(usize, bool)> {
    let sel = state.selection();
    if sel.as_text().is_none() {
        return vec![];
    }
    let mut selected = BTreeMap::new();
    remember(sel.resolved_from(), &mut selected);
    if !sel.empty() {
        remember(sel.resolved_to(), &mut selected);
        state
            .doc()
            .nodes_between(sel.from(), sel.to(), &mut |node, pos, _, _| {
                if node.is_textblock() {
                    if let Ok(at) = state.doc().resolve(pos + 1) {
                        remember(&at, &mut selected);
                    }
                    return false;
                }
                true
            });
    }
    let mut tasks = Vec::new();
    let mut covered = 0;
    for (start, (end, checked)) in selected {
        if start < covered {
            continue;
        }
        // Upstream selects only the outer item when both it and a child are touched.
        covered = end;
        if let Some(done) = checked {
            tasks.push((start, done));
        }
    }
    tasks
}

pub(crate) fn can_toggle_tasks(state: &EditorState) -> bool {
    !targets(state).is_empty()
}

pub(crate) fn toggle_selected(state: &EditorState) -> Option<Transaction> {
    let mut tr = state.tr();
    for (start, done) in targets(state) {
        let mut core = session(BlockKind::Todo { done }, "", 0);
        let id = core.doc.blocks[0].id;
        core.toggle_todo(id);
        let BlockKind::Todo { done } = core.doc.blocks[0].kind else {
            return None;
        };
        tr.set_node_attribute(start, "checked", done.into()).ok()?;
    }
    if !tr.doc_changed() {
        return None;
    }
    tr.set_meta("texziQuietToggleTodos", true.into());
    Some(tr)
}
