use super::{ExternalSelections, Projection, RichOwner, Selection};
use nsh_base::rich_editor::tables::CellSelection;
use texzi_document::StateToken;

impl RichOwner {
    pub(super) fn selected_cells_checkpoint(
        &self,
        selection: &Selection,
    ) -> Option<(StateToken, (usize, usize))> {
        let cells = selection.as_custom::<CellSelection>()?;
        let token = self
            .native
            .inspect(|store, view| Some(store.snapshot(store.view(view).ok()?.doc).ok()?.token))?;
        Some((token, (cells.anchor_cell().pos, cells.head_cell().pos)))
    }

    pub(super) fn record_selected_cells(&self, token: StateToken, cells: (usize, usize)) {
        let mut history = self.cell_history.borrow_mut();
        let added = history.insert(token, cells).is_none();
        if added && history.len().is_multiple_of(64) {
            self.native.inspect(|store, view| {
                if let Ok(view) = store.view(view)
                    && let Ok(live) = store.retained_state_tokens(view.doc)
                {
                    *history = live
                        .filter_map(|key| history.remove(&key).map(|v| (key, v)))
                        .collect();
                }
            });
        }
    }

    // Typing replaces a cell selection with a text caret. Only this view's
    // witnessed cell endpoints on the restored document may recreate the grid.
    pub(super) fn history_cells(
        &self,
        p: &Projection,
        saved: &ExternalSelections,
    ) -> Option<Selection> {
        let history = self.cell_history.borrow();
        if history.is_empty() {
            return None;
        }
        let (anchor, head) = self.native.inspect(|store, view| {
            let token = store.snapshot(store.view(view).ok()?.doc).ok()?.token;
            history.get(&token).copied()
        })?;
        let selection = CellSelection::create(&p.doc, anchor, Some(head))?;
        (crate::rich_projection::table_alignment::source_selection(p, &selection).as_ref()
            == Some(saved))
        .then_some(selection)
    }
}

#[test]
fn mounted_divider_history_restores_the_selected_rule_before_continued_typing() {
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("divider_history.json")).unwrap();
    for case in &cases {
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(case, eol);
        }
    }
}
