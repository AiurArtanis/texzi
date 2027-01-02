//! Keys inside a list item, and deletions that take whole items. NSH supplies
//! the structural step for the matching item in the source projection.
use nsh_base::rich_editor::{
    commands::{BoxCommand, Dispatch, lift_list_item, sink_list_item, split_list_item},
    extensions::input_rules::undo_input_rule,
    model::{Node, NodeType, ResolvedPos},
    state::{EditorState, KeyEvent, Transaction},
    transform::lift_target,
};

/// Backspace removes the bullet, not a level of indentation. Lift only
/// the paragraph into its parent item, splitting the nested list around
/// it. Explicit Shift+Tab still lifts the item with the following siblings.
pub(super) fn nested_backspace(state: &EditorState) -> Option<Transaction> {
    let sel = state.selection();
    let at = sel.resolved_head();
    if at.depth != 5
        || at.parent_offset != 0
        || at.parent().ty().name() != "paragraph"
        || at.parent().content().size() == 0
        || at.node(1).ty().name() != "bulletList"
        || at.node(3).ty().name() != "bulletList"
        || at.index(3) == 0
        || at.index(3) + 1 >= at.node(3).child_count()
        || at.node(4).child_count() != 1
        || sel.as_text().is_none()
        || undo_input_rule(state, None)
    {
        return None;
    }
    let range = at.block_range(at, None)?;
    if lift_target(&range) != Some(2) {
        return None;
    }
    let mut tr = state.tr();
    tr.lift(&range, 2).ok()?;
    tr.set_meta("texziNestedContinuation", true.into());
    tr.scroll_into_view();
    Some(tr)
}

/// When a text selection covers entire sibling items, deleting just the
/// inline slice would join two empty paragraphs and leave a phantom marker.
/// Keep the next sibling intact, including its marker and indentation.
pub(super) fn delete_items(state: &EditorState) -> Option<Transaction> {
    use nsh_base::rich_editor::state::TextSelection;
    let selection = state.selection();
    if selection.empty() || selection.as_text().is_none() {
        return None;
    }
    let a = state.doc().resolve(selection.from()).ok()?;
    let b = state.doc().resolve(selection.to()).ok()?;
    if a.depth != 3
        || b.depth != 3
        || a.index(0) != b.index(0)
        || a.index(2) != 0
        || b.index(2) != 0
        || a.parent_offset != 0
        || a.parent().ty().name() != "paragraph"
        || b.parent().ty().name() != "paragraph"
        || !is_list(a.node(1), a.node(2))
    {
        return None;
    }
    let list = a.node(1);
    let first = a.index(1);
    let last = b.index(1);
    let end = if b.parent_offset == 0 {
        last
    } else if b.parent_offset == b.parent().content().size() {
        last + 1
    } else {
        return None;
    };
    let simple = |i| {
        let item = list.child(i);
        item.child_count() == 1 && item.child(0).ty().name() == "paragraph"
    };
    if first >= last || !(first..end).all(simple) {
        return None;
    }
    let from = a.start(2) - 1;
    let caret = if end == list.child_count() {
        // No next sibling. Only remove complete, nonempty items with a
        // surviving paragraph immediately before them. A single selected
        // body still clears in place, as does an author-created empty item.
        if first == 0
            || !simple(first - 1)
            || !matches!(list.ty().name(), "orderedList" | "bulletList")
            || (first..end).any(|i| list.child(i).child(0).content().size() == 0)
        {
            return None;
        }
        from.checked_sub(2)?
    } else {
        if list.child(end).child(0).ty().name() != "paragraph" {
            return None;
        }
        from + 2
    };
    let to = b.start(2) - 1
        + if end == last {
            0
        } else {
            list.child(last).node_size()
        };
    let mut tr = state.tr();
    tr.delete(from, to).ok()?;
    tr.set_selection(TextSelection::create(tr.doc(), caret, None));
    tr.set_meta("texziDeleteWholeItems", true.into());
    tr.scroll_into_view();
    Some(tr)
}

fn shift_item(ty: NodeType, outdent: bool) -> BoxCommand {
    if outdent {
        lift_list_item(ty)
    } else {
        sink_list_item(ty)
    }
}

fn list_at(at: &ResolvedPos) -> Option<(usize, NodeType)> {
    for depth in (1..=at.depth).rev() {
        let node = at.node(depth);
        match node.ty().name() {
            "table" | "codeBlock" => return None,
            "listItem" | "taskItem" if is_list(at.node(depth - 1), node) => {
                return Some((at.start(depth - 1), node.ty().clone()));
            }
            _ => {}
        }
    }
    None
}

/// Uses the same list step builder as Tab, without sending a key to table,
/// code or adjacent-paragraph handlers that also bind Tab.
pub(crate) fn list_indentation(
    state: &EditorState,
    outdent: bool,
    dispatch: Dispatch<'_>,
) -> Result<(), String> {
    let selection = state.selection();
    let list = list_at(selection.resolved_head());
    let Some((_, ty)) = list.filter(|head| {
        selection.as_text().is_some() && list_at(selection.resolved_anchor()).as_ref() == Some(head)
    }) else {
        return Err("请先把光标或选区放在同一列表内".into());
    };
    if shift_item(ty, outdent)(state, dispatch) {
        Ok(())
    } else if outdent {
        Err("当前列表项不能减少缩进".into())
    } else {
        Err("当前列表项没有可缩进的前一项".into())
    }
}

fn is_list(list: &Node, item: &Node) -> bool {
    match list.ty().name() {
        "bulletList" | "orderedList" => true,
        "taskList" => item.attrs().get("checked").is_some_and(|v| v.is_boolean()),
        _ => false,
    }
}

/// The depth of an item that a paragraph has for itself. An item with nested
/// blocks keeps the host's handler, which knows the subtree.
fn own_item(at: &ResolvedPos) -> Option<usize> {
    let depth = at.depth.checked_sub(1).filter(|&depth| depth >= 2)?;
    let (item, list) = (at.node(depth), at.node(depth - 1));
    let text = at.parent();
    (text.ty().name() == "paragraph"
        && at.index(depth) == 0
        && text.content().size() <= 8192
        && text.content().iter().all(Node::is_text)
        && item.child_count() == 1
        && is_list(list, item))
    .then_some(depth)
}

/// Enter splits an item or leaves it when it is empty. Tab needs an item in
/// front to go below, and Shift+Tab one around to come out of.
pub(super) fn command(
    state: &EditorState,
    key: &KeyEvent,
    dispatch: &mut dyn FnMut(Transaction),
) -> bool {
    if !matches!(key.key.as_str(), "Enter" | "Tab")
        || key.mod_key
        || key.ctrl
        || key.alt
        || (!state.selection().empty())
        || key.key == "Enter" && key.shift
    {
        return false;
    }
    let at = state.selection().resolved_head();
    let Some(depth) = own_item(at) else {
        return false;
    };
    let ty = at.node(depth).ty().clone();
    let run = if key.key == "Tab" {
        let movable = if key.shift {
            depth >= 4 && is_list(at.node(depth - 3), at.node(depth - 2))
        } else {
            at.index(depth - 1) > 0
        };
        if !movable {
            return false;
        }
        shift_item(ty, key.shift)
    } else if at.parent().content().size() == 0 {
        lift_list_item(ty)
    } else {
        split_list_item(ty, None)
    };
    run(state, Some(dispatch))
}
