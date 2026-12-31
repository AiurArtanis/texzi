//! Table navigation and source-backed append at the last nested cell.
//! The caller checks live IME composition before invoking this command.
use crate::table_controls::{
    TableAction, action_at_table, cell_in_table, cell_position, table_container_supported,
};
use nsh_base::rich_editor::{
    commands::{BoxCommand, command},
    model::{Node, ResolvedPos},
    state::{EditorState, TextSelection, Transaction, TransactionOrigin},
    tables::{
        TableRect, cell_around, colspan, commands::go_to_next_cell, in_same_table, rowspan,
        selected_rect,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnterTarget {
    OutsideTable,
    NextRow { position: usize },
    LastRow,
}

/// Only ordinary text selections wholly within one cell participate. Other
/// selections return control to the editor's existing key bindings.
pub(crate) fn target(state: &EditorState) -> EnterTarget {
    let Some(rect) = single_text_cell(state) else {
        return EnterTarget::OutsideTable;
    };
    let mut base = 0;
    let block = (0..state.doc().child_count()).find(|index| {
        let start = base;
        base += state.doc().child(*index).node_size();
        start + 1 == rect.table_start
    });
    let Some(block) = block else {
        return EnterTarget::OutsideTable;
    };
    let row = rect.rect.top + 1;
    if row >= rect.map.height {
        return EnterTarget::LastRow;
    }
    match cell_position(state.doc(), block, row, rect.rect.left) {
        Some(position) => EnterTarget::NextRow { position },
        None => EnterTarget::OutsideTable,
    }
}

fn single_text_cell(state: &EditorState) -> Option<TableRect> {
    let selection = state.selection();
    selection.as_text()?;
    let anchor = cell_around(selection.resolved_anchor())?;
    let head = cell_around(selection.resolved_head())?;
    if anchor.pos != head.pos {
        return None;
    }
    let rect = selected_rect(state)?;
    (rect.map.problems.is_empty()
        && rect.rect.right == rect.rect.left + 1
        && rect.rect.bottom == rect.rect.top + 1)
        .then_some(rect)
}

/// Markdown cells have one paragraph. Leave nested blocks, spanning cells
/// and explicit selections to their existing commands.
fn paragraph_cell(at: &ResolvedPos) -> Option<ResolvedPos> {
    let cell = cell_around(at)?;
    if at.depth != cell.depth + 2 || at.parent().ty().name() != "paragraph" {
        return None;
    }
    let node = at.node(at.depth - 1);
    (node.child_count() == 1 && colspan(node) == 1 && rowspan(node) == 1).then_some(cell)
}

/// #307. Let NSH determine the adjacent cell in reading order, including
/// row transitions. Its text range ends after the last inline atom in either
/// direction. Collapse it *before* dispatch, so no transient selection is
/// published. The non-appending command declines at either outer boundary.
pub(crate) fn adjacent_end(state: &EditorState, backward: bool) -> Option<Transaction> {
    let from = paragraph_cell(state.selection().cursor()?)?;
    let navigate = go_to_next_cell(if backward { -1 } else { 1 });
    let mut moved = None;
    navigate(state, Some(&mut |tr| moved = Some(tr)));
    let mut tr = moved?;
    let selection = tr.selection();
    let range = selection.as_text()?;
    let end = range.head();
    let to = paragraph_cell(end)?;
    if tr.doc_changed()
        || !in_same_table(&from, &to)
        || !range.anchor().same_parent(end)
        || end.pos != end.end(end.depth)
    {
        return None;
    }
    tr.set_selection(TextSelection::new(end.clone(), end.clone()).into());
    tr.set_add_to_history(false);
    Some(tr)
}

pub(crate) struct NewRow {
    block: usize,
    table: usize,
    row: usize,
    column: usize,
    nested: bool,
}

/// Match only the Tab which appends a row to a nested table or to one with an
/// aligned column. The built-in key would leave the new cells unaligned.
/// Earlier cells, Shift+Tab and other tables follow their key bindings.
pub(crate) fn last_cell(state: &EditorState) -> Option<NewRow> {
    let rect = single_text_cell(state)?;
    if rect.rect.right != rect.map.width || rect.rect.bottom != rect.map.height {
        return None;
    }
    let table = rect.table_start.checked_sub(1)?;
    let boundary = state.doc().resolve(table).ok()?;
    let nested = boundary.depth > 0;
    let mine = if nested {
        table_container_supported(&boundary)
    } else {
        let heading = rect.table.child(0);
        let aligned = |cell: &Node| {
            let align = cell
                .maybe_child(0)
                .map(|text| text.attrs().get("textAlign"));
            align.flatten().is_some_and(|align| !align.is_null())
        };
        (0..heading.child_count()).any(|i| aligned(heading.child(i)))
    };
    mine.then(|| NewRow {
        block: boundary.index(0),
        table,
        row: rect.rect.top,
        column: rect.rect.left,
        nested,
    })
}

impl NewRow {
    pub(crate) fn append(&self, state: &EditorState) -> Result<Transaction, String> {
        let mut tr = action_at_table(
            state,
            self.block,
            self.table,
            self.row,
            self.column,
            TableAction::RowAfter,
            self.nested,
        )?;
        let table = tr.doc().node_at(self.table).ok_or("表格结果位置无效")?;
        let first = cell_in_table(&table, self.table, self.row + 1, 0).ok_or("表格结果位置无效")?;
        tr.set_selection(TextSelection::create(tr.doc(), first, None));
        tr.scroll_into_view();
        Ok(tr)
    }
}

/// `on_boundary` supplies the owner's explicit last-row feedback. A command
/// availability query (`dispatch=None`) never invokes it or changes state.
pub(crate) fn enter(on_boundary: impl Fn() + Send + Sync + 'static) -> BoxCommand {
    command(move |state, dispatch| match target(state) {
        EnterTarget::OutsideTable => false,
        EnterTarget::LastRow => {
            if dispatch.is_some() {
                on_boundary();
            }
            true
        }
        EnterTarget::NextRow { position } => {
            if let Some(dispatch) = dispatch {
                let mut tr = state.tr();
                tr.set_selection(TextSelection::create(state.doc(), position, None));
                tr.set_origin(TransactionOrigin::User);
                tr.set_add_to_history(false);
                tr.scroll_into_view();
                dispatch(tr);
            }
            true
        }
    })
}
