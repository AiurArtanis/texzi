//! Select All widens in steps: the text of the block, the table cell, the
//! table, the document. Each press takes the next step that adds something.
use nsh_base::rich_editor::{
    model::ResolvedPos,
    state::{
        AllSelection, EditorState, KeyEvent, NodeSelection, Selection, TextSelection, Transaction,
        TransactionOrigin,
    },
    tables::CellSelection,
};

pub(super) fn command(
    state: &EditorState,
    event: &KeyEvent,
    dispatch: &mut dyn FnMut(Transaction),
) -> bool {
    if !(event.ctrl || event.mod_key) || event.shift || !event.key.eq_ignore_ascii_case("a") {
        return false;
    }
    let mut tr = state.tr();
    let selection = next(state);
    if !state.selection().eq(&selection) {
        tr.set_selection(selection);
        tr.scroll_into_view();
        dispatch(tr);
    }
    true
}

fn cell_depth(at: &ResolvedPos) -> Option<usize> {
    (1..=at.depth)
        .rev()
        .find(|&d| matches!(at.node(d).ty().name(), "tableCell" | "tableHeader"))
}

fn next(state: &EditorState) -> Selection {
    let doc = state.doc();
    let current = state.selection();
    let whole = || AllSelection::new(doc).into();
    if let Some(rect) = current.as_custom::<CellSelection>() {
        // A rectangle (including one covering all cells) is still a cell
        // selection. The enclosing block also includes the table structure.
        let at = rect.anchor_cell();
        let table = (1..=at.depth)
            .rev()
            .find(|&d| at.node(d).ty().name() == "table");
        return table.map_or_else(whole, |d| NodeSelection::create(doc, at.before(d)));
    }
    if current.as_text().is_none() {
        return whole();
    }
    let (from, to) = (current.resolved_from(), current.resolved_to());
    let in_one = from.same_parent(to) && from.parent().is_textblock();
    let cell = cell_depth(from).filter(|&d| to.depth >= d && from.before(d) == to.before(d));
    if !in_one && cell.is_none() {
        return whole();
    }

    let text = from.parent().content().size();
    let covered = from.parent_offset == 0 && to.parent_offset == text;
    if in_one && text > 0 && !covered {
        return TextSelection::create(doc, from.start(from.depth), Some(from.end(from.depth)));
    }
    if let Some(d) = cell {
        // A cell with one paragraph is that paragraph; the table comes next.
        let blocks = from.node(d).child_count();
        let whole_cell = from.index(d) == 0
            && from.parent_offset == 0
            && to.index(d) + 1 == blocks
            && to.parent_offset == to.parent().content().size();
        if blocks > 1 && !whole_cell {
            let start = doc.resolve(from.start(d)).expect("cell start in document");
            let end = doc.resolve(from.end(d)).expect("cell end in document");
            return TextSelection::between(&start, &end, Some(1));
        }
        return NodeSelection::create(doc, from.before(d - 2));
    }
    // A document of one block has nothing more to take in.
    if in_one && doc.child_count() == 1 && from.depth == 1 {
        return current.clone();
    }
    whole()
}

/// Preserve the explicit extent of a structural selection for the source
/// planner. Ordinary text selections keep their existing leaf edit path.
pub(super) fn replace(
    state: &EditorState,
    text: &str,
    dispatch: &mut dyn FnMut(Transaction),
) -> bool {
    let selection = state.selection();
    if !selection.is_all()
        && !selection
            .as_node()
            .is_some_and(|n| n.node().ty().name() == "table")
    {
        return false;
    }
    let mut tr = state.tr();
    tr.insert_text(text, None, None);
    tr.set_origin(TransactionOrigin::Input);
    tr.set_meta(
        "texziQuietSelectedBlocks",
        serde_json::json!([selection.from(), selection.to(), text]),
    );
    tr.scroll_into_view();
    dispatch(tr);
    true
}

#[cfg(all(test, windows))]
mod tests {
    use serde_json::{Value, json};

    #[test]
    fn paragraph_cell_table_and_document_selection() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../experiments/quiet-input/hierarchy-table.json"
        )))
        .unwrap();
        for case in cases {
            if case["id"].as_str().unwrap().starts_with("SCOPE-CELL-") {
                continue;
            }
            for eol in ["\n", "\r\n"] {
                crate::quiet_input_tests::run_case(&case, eol);
            }
        }
    }

    #[test]
    fn selecting_text_preserves_utf16_graphemes_and_creates_no_history() {
        let case = json!({"id":"SCOPE-MIXED-TEXT","source":"one\n\n中👩‍💻|e\u{0301}\n\nother",
            "steps":[{"key":"ctrl+a","selection":[6,14],"unpublished":true},{"text":"Q","ownUndo":true}],
            "requiresEdit":true,"final":"one\n\nQ\n\nother"});
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(&case, eol);
        }
    }

    #[test]
    fn a_selection_already_crossing_paragraphs_extends_to_the_document() {
        let case = json!({"id":"SCOPE-CROSS-PARAGRAPHS","source":"one\n\nmiddle\n\nend",
            "caretByte":2,"endByte":7,"steps":[{"key":"ctrl+a","unpublished":true},{"text":"Q","ownUndo":true}],
            "requiresEdit":true,"final":"Q"});
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(&case, eol);
        }
    }

    #[test]
    fn selecting_a_protected_block_does_not_authorize_overwriting_its_source() {
        let raw = "before\n\nbody\n\n[id]: https://local/fixed\n";
        let case = json!({"id":"SCOPE-OPAQUE-REFUSAL","source":raw,"caretByte":9,
            "steps":[{"key":"ctrl+a","unpublished":true},{"key":"ctrl+a","unpublished":true},
                     {"text":"Q","statusContains":"编辑源码","unpublished":true}],
            "final":raw});
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(&case, eol);
        }
    }

    #[test]
    fn replacing_the_table_keeps_bom_metadata_reference_source_and_final_newline() {
        let raw = "---\ntitle: 'Keep  this'\n---\n\n| A | B |\n| --- | --- |\n| a | beta |\n\n[id]: https://local/fixed\n";
        let final_raw = "---\ntitle: 'Keep  this'\n---\n\nQ\n\n[id]: https://local/fixed\n";
        let case = json!({"id":"SCOPE-TABLE-PROTECTED-NEIGHBORS","source":raw,
            "caretByte":raw.find("beta").unwrap()+2,"bom":true,
            "steps":[{"key":"ctrl+a","unpublished":true},{"key":"ctrl+a","unpublished":true},{"text":"Q","ownUndo":true}],
            "requiresEdit":true,"final":final_raw});
        for eol in ["\n", "\r\n"] {
            crate::quiet_input_tests::run_case(&case, eol);
        }
    }
}
