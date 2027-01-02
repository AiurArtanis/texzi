//! Store owns history. A per-view witness can recover a non-text selection
//! only on its original Store state and with the exact restored source ranges.
use super::{
    ExternalSelections, NodeSelection, Projection, RichOwner, Selection, source_selection,
};
use nsh_base::rich_editor::{state::GapCursor, tables::CellSelection};
use texzi_document::StateToken;

#[derive(Clone, Copy)]
pub(super) enum Witness {
    Cells(usize, usize),
    Divider(usize),
    DividerGap(usize),
}

impl Witness {
    fn capture(selection: &Selection) -> Option<Self> {
        if let Some(cells) = selection.as_custom::<CellSelection>() {
            return Some(Self::Cells(cells.anchor_cell().pos, cells.head_cell().pos));
        }
        let at = selection.resolved_from();
        if at.depth != 0 {
            return None;
        }
        if let Some(selected) = selection.as_node() {
            return (selected.node().ty().name() == "horizontalRule")
                .then_some(Self::Divider(selection.from()));
        }
        if selection.is_gap_cursor()
            && [at.node_before(), at.node_after()]
                .into_iter()
                .flatten()
                .any(|node| node.ty().name() == "horizontalRule")
        {
            return Some(Self::DividerGap(selection.from()));
        }
        None
    }

    fn restore(self, p: &Projection, saved: &ExternalSelections) -> Option<Selection> {
        let selection = match self {
            Self::Cells(anchor, head) => CellSelection::create(&p.doc, anchor, Some(head))?,
            Self::Divider(pos) => {
                let at = p.doc.resolve(pos).ok()?;
                if at.depth != 0 || at.node_after()?.ty().name() != "horizontalRule" {
                    return None;
                }
                NodeSelection::create(&p.doc, pos)
            }
            Self::DividerGap(pos) => {
                let at = p.doc.resolve(pos).ok()?;
                if !GapCursor::valid(&at) {
                    return None;
                }
                let gap = GapCursor::create(at);
                Self::capture(&gap)?;
                gap
            }
        };
        let spans = source_selection(p, &selection, |pos| p.source_position(pos))?;
        (&spans == saved).then_some(selection)
    }
}

impl RichOwner {
    pub(super) fn selection_checkpoint(
        &self,
        selection: &Selection,
    ) -> Option<(StateToken, Witness)> {
        let witness = Witness::capture(selection)?;
        Some((self.state_token()?, witness))
    }

    pub(super) fn state_token(&self) -> Option<StateToken> {
        self.native
            .inspect(|store, view| Some(store.snapshot(store.view(view).ok()?.doc).ok()?.token))
    }

    pub(super) fn record_selection(&self, token: StateToken, witness: Witness) {
        let mut history = self.selection_history.borrow_mut();
        let added = history.insert(token, witness).is_none();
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

    pub(super) fn history_selection(
        &self,
        p: &Projection,
        saved: &ExternalSelections,
    ) -> Option<Selection> {
        let history = self.selection_history.borrow();
        if history.is_empty() {
            return None;
        }
        let witness = self.native.inspect(|store, view| {
            let token = store.snapshot(store.view(view).ok()?.doc).ok()?.token;
            history.get(&token).copied()
        })?;
        witness.restore(p, saved)
    }
}

#[test]
fn divider_witness_needs_its_own_range_node_and_valid_gap() {
    let manager = crate::rich_projection::manager();
    let parse = |source: &str| Projection::parse(manager.schema(), source.into()).unwrap();
    let p = parse("~~~\nx\n~~~\n\n* * *\n\n---\n\nTail\n");
    let start = p.doc.child(0).node_size();
    let selected = NodeSelection::create(&p.doc, start);
    let ranges = source_selection(&p, &selected, |_| None).unwrap();
    let witness = Witness::capture(&selected).unwrap();
    assert!(witness.restore(&p, &ranges).unwrap().eq(&selected));
    assert!(Witness::Divider(start + 1).restore(&p, &ranges).is_none());
    assert!(
        witness
            .restore(&parse("~~~\nx\n~~~\n\nTitle\n"), &ranges)
            .is_none()
    );
    let at = p.doc.resolve(start + 1).unwrap();
    assert!(GapCursor::valid(&at));
    let gap = GapCursor::create(at);
    let point = source_selection(&p, &gap, |pos| p.source_position(pos)).unwrap();
    assert!(witness.restore(&p, &point).is_none());
    let gap_witness = Witness::capture(&gap).unwrap();
    assert!(gap_witness.restore(&p, &point).unwrap().eq(&gap));
    assert!(
        gap_witness
            .restore(&parse("~~~\nx\n~~~\n\n* * *\n\nTail\n"), &point)
            .is_none()
    );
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
