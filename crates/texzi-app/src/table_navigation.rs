//! Table navigation and source-backed append at the last nested cell.
//! The caller checks live IME composition before invoking this command.
use crate::table_controls::{
    TableAction, action_at_table, cell_in_table, cell_position, table_container_supported,
};
use nsh_base::rich_editor::{
    commands::{BoxCommand, command},
    state::{EditorState, TextSelection, Transaction, TransactionOrigin},
    tables::{TableRect, cell_around, selected_rect},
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

pub(crate) struct NestedTableTab {
    block: usize,
    table: usize,
    row: usize,
    column: usize,
}

/// Match only the Tab which appends a row. Earlier cells, Shift+Tab and
/// top-level tables follow their existing key bindings.
pub(crate) fn nested_last_cell(state: &EditorState) -> Option<NestedTableTab> {
    let rect = single_text_cell(state)?;
    if rect.rect.right != rect.map.width || rect.rect.bottom != rect.map.height {
        return None;
    }
    let table = rect.table_start.checked_sub(1)?;
    let boundary = state.doc().resolve(table).ok()?;
    (boundary.depth > 0 && table_container_supported(&boundary)).then(|| NestedTableTab {
        block: boundary.index(0),
        table,
        row: rect.rect.top,
        column: rect.rect.left,
    })
}

impl NestedTableTab {
    pub(crate) fn append(&self, state: &EditorState) -> Result<Transaction, String> {
        let mut tr = action_at_table(
            state,
            self.block,
            self.table,
            self.row,
            self.column,
            TableAction::RowAfter,
            true,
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
