//! Quiet's Select All stops depend on selection coverage and containing blocks,
//! not the spelling or number of bytes in the document. Give its Core a bounded
//! witness for those relationships, then use the real NSH node boundaries.
use nsh_base::rich_editor::{
    model::ResolvedPos,
    state::{
        AllSelection, EditorState, KeyEvent, NodeSelection, Selection, TextSelection, Transaction,
        TransactionOrigin,
    },
    tables::CellSelection,
};
use quiet_core::{
    editor::core::{Core, Pos, Selection as QuietSelection},
    model::{Block, BlockKind, Document, RichText, Table, TableCell},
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

    // Two proxy characters distinguish no text, a partial selection, and a
    // completely selected text block, including reversed/inline selections.
    let has_text = from.parent().content().size() > 0;
    let first = Block::text(if has_text { "ab" } else { "" });
    let first_id = first.id;
    let mut scope = vec![first];
    let last_id = if in_one {
        first_id
    } else {
        let last = Block::text("b");
        let id = last.id;
        scope.push(last);
        id
    };
    let mut table_id = None;
    let mut cell_ids = Vec::new();
    let root_block = if let Some(d) = cell {
        // An extra sibling is enough to distinguish a selection of some
        // blocks from one already spanning the entire cell.
        if from.index(d) > 0 || to.index(d) + 1 < from.node(d).child_count() {
            scope.push(Block::text(""));
        }
        cell_ids.extend(scope.iter().map(|b| b.id));
        let table = Table {
            col_widths: vec![Table::DEFAULT_WIDTH],
            header_rows: 0,
            header_col: false,
            rows: vec![vec![TableCell {
                blocks: scope,
                ..TableCell::empty()
            }]],
        };
        let table = Block::new(BlockKind::Table(table), RichText::default());
        table_id = Some(table.id);
        table
    } else {
        scope.remove(0)
    };
    let mut blocks = vec![root_block];
    if doc.child_count() > 1 || cell.map_or(from.depth > 1, |d| d > 3) {
        blocks.push(Block::text(""));
    }
    let mut core = Core::new(Document {
        blocks,
        ..Default::default()
    });
    let full_text =
        in_one && from.parent_offset == 0 && to.parent_offset == from.parent().content().size();
    core.sel = QuietSelection {
        anchor: Pos::new(first_id, 0),
        head: Pos::new(last_id, if full_text && has_text { 2 } else { 0 }),
    };
    core.select_all();
    let ids = core.block_sel_ids();
    if ids.is_empty() {
        if in_one && has_text && core.sel.head.offset == 2 {
            return TextSelection::create(doc, from.start(from.depth), Some(from.end(from.depth)));
        }
        return current.clone();
    }
    if let (Some(d), Some(table)) = (cell, table_id) {
        if ids == [table] {
            return NodeSelection::create(doc, from.before(d - 2));
        }
        if ids == cell_ids {
            let start = doc.resolve(from.start(d)).expect("cell start in document");
            let end = doc.resolve(from.end(d)).expect("cell end in document");
            return TextSelection::between(&start, &end, Some(1));
        }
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
