//! Mirror the active list item's real ancestry and previous sibling. Quiet
//! decides whether the key splits, exits, nests, or outdents the item. NSH
//! supplies a structural step for the matching item in the source projection.
use nsh_base::rich_editor::{
    commands::{lift_list_item, sink_list_item, split_list_item},
    model::{Node, ResolvedPos},
    state::{EditorState, KeyEvent, Transaction},
};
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
        if key.shift {
            if !core.can_outdent(id) {
                return false;
            }
            core.outdent();
            lift_list_item(ty)
        } else {
            if !core.can_indent(id) {
                return false;
            }
            core.indent();
            sink_list_item(ty)
        }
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
