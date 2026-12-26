//! Mirror the active list item's real ancestry and previous sibling. Quiet
//! decides whether the key splits, exits, nests, or outdents the item. NSH
//! supplies a structural step for the matching item in the source projection.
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
        || kind(a.node(1), a.node(2)).is_none()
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
            "listItem" | "taskItem" if kind(at.node(depth - 1), node).is_some() => {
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
use quiet_core::{
    editor::core::{Core, Pos, Selection},
    model::{Block, BlockKind, Document, RichText},
};

fn kind(list: &Node, item: &Node) -> Option<BlockKind> {
    Some(match list.ty().name() {
        "bulletList" => BlockKind::Bullet,
        "orderedList" => BlockKind::Ordered { seq: None },
        "taskList" => BlockKind::Todo {
            done: item.attrs().get("checked")?.as_bool()?,
        },
        _ => return None,
    })
}

fn context(at: &ResolvedPos) -> Option<Core> {
    let depth = at.depth;
    if depth < 3
        || at.parent().ty().name() != "paragraph"
        || at.index(depth - 1) != 0
        || at.parent().content().size() > 8192
    {
        return None;
    }
    let item = at.node(depth - 1);
    // Splitting an item with existing nested blocks requires their actual
    // ancestry and position. Keep the host's existing subtree-aware handler.
    if item.child_count() != 1 {
        return None;
    }
    let text = at.parent().text_content();
    if (0..at.parent().child_count()).any(|i| !at.parent().child(i).is_text()) {
        return None;
    }
    let byte = super::inline::byte_offset(&text, at.parent_offset)?;
    let mut current = Block::new(kind(at.node(depth - 2), item)?, RichText::plain(text));
    let pos = Pos::new(current.id, byte);
    let mut level = depth - 2;
    let blocks = loop {
        let mut siblings = Vec::new();
        if let Some(i) = at.index(level).checked_sub(1) {
            let prev = at.node(level).maybe_child(i)?;
            siblings.push(Block::new(kind(at.node(level), prev)?, RichText::default()));
        }
        siblings.push(current);
        if level < 3 {
            break siblings;
        }
        let outer_item = at.node(level - 1);
        let outer_list = at.node(level - 2);
        let Some(parent_kind) = kind(outer_list, outer_item) else {
            break siblings;
        };
        current = Block::new(parent_kind, RichText::default());
        current.children = siblings;
        level -= 2;
    };
    let mut core = Core::new(Document {
        blocks,
        ..Default::default()
    });
    core.sel = Selection::caret(pos);
    Some(core)
}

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
    let Some(mut core) = context(at) else {
        return false;
    };
    let id = core.sel.head.block;
    let ty = at.node(at.depth - 1).ty().clone();
    let run = if key.key == "Tab" {
        let can_shift = if key.shift {
            core.can_outdent(id)
        } else {
            core.can_indent(id)
        };
        if !can_shift {
            return false;
        }
        shift_item(ty, key.shift)
    } else {
        let empty = at.parent().content().size() == 0;
        core.enter();
        if empty && core.sel.head.block == id {
            lift_list_item(ty)
        } else {
            split_list_item(ty, None)
        }
    };
    run(state, Some(dispatch))
}
