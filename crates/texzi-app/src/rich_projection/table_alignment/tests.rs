use super::*;
use crate::quiet_input_tests::run_case;
use crate::table_controls::cell_position;

pub(crate) fn rectangle(state: &EditorState, spec: &Value) -> Selection {
    let coords: [usize; 5] = serde_json::from_value(spec.clone()).unwrap();
    let [block, row, col, head_row, head_col] = coords;
    let cell = |r, c| cell_position(state.doc(), block, r, c).unwrap() - 2;
    CellSelection::create(state.doc(), cell(row, col), Some(cell(head_row, head_col))).unwrap()
}

pub(crate) fn coordinates(state: &EditorState) -> Option<[usize; 5]> {
    let sel = state.selection().as_custom::<CellSelection>()?;
    let (map, start, _) = sel.rect();
    let a = map.try_find_cell(sel.anchor_cell().pos - start)?;
    let h = map.try_find_cell(sel.head_cell().pos - start)?;
    Some([sel.anchor_cell().index(0), a.top, a.left, h.top, h.left])
}

const SOURCE: &str = "| aa | bb | cc | dd |\n| :-----  |  ----:\t | :------:  | ------- |\n| a1 | **b1** | c1 &amp; | d1 |\n| a2 | [b2][ref] | c2 | d2 |\n\n[ref]: <u> 'keep'\n";
const SEP: &str = "| :-----  |  ----:\t | :------:  | ------- |";

#[test]
fn forward_and_reverse_rectangle_keep_cells_change_only_selected_colons_and_undo_on_disk() {
    for (key, sep, rect) in [
        (
            "ctrl+shift+e",
            "| :-----  |  :----:\t | :------:  | ------- |",
            [0, 1, 1, 2, 2],
        ),
        (
            "ctrl+shift+r",
            "| :-----  |  ----:\t | ------:  | ------- |",
            [0, 2, 2, 1, 1],
        ),
        (
            "ctrl+shift+l",
            "| :-----  |  :----\t | :------  | ------- |",
            [0, 1, 2, 2, 1],
        ),
    ] {
        for eol in ["\n", "\r\n"] {
            let changed = SOURCE.replace(SEP, sep);
            let mut ranges = Vec::new();
            for text in ["**b1**", "c1 &amp;", "[b2][ref]", "c2"] {
                let pos = changed.find(text).unwrap();
                ranges.push(if rect[1] > rect[3] {
                    (pos + text.len(), pos)
                } else {
                    (pos, pos + text.len())
                });
            }
            let primary = (rect[3] - 1) * 2 + rect[4] - 1;
            run_case(
                &json!({"id":format!("TABLE-RECT-{key}"),"source":SOURCE,"caretByte":SOURCE.find("aa").unwrap(),
                "tableRectangle":rect,"bom":true,"requiresEdit":true,
                "steps":[{"key":key,"ownUndo":true,"cellRectangle":rect,"sourceRanges":{"primary":primary,"ranges":ranges}},
                         {"key":key,"unpublished":true,"cellRectangle":rect}],
                "final":changed}),
                eol,
            );
        }
    }
}

#[test]
fn single_caret_changes_one_column_and_composition_or_plain_paragraph_do_not_publish() {
    run_case(
        &json!({"id":"TABLE-ONE","source":SOURCE,"caretByte":SOURCE.find("a1").unwrap()+1,
        "steps":[{"key":"ctrl+shift+r","ownUndo":true}],"final":SOURCE.replace(":-----  ","-----:  ")}),
        "\r\n",
    );
    run_case(
        &json!({"id":"TABLE-IME","source":SOURCE,"caretByte":SOURCE.find("a1").unwrap()+1,
        "steps":[{"composing":true,"value":"ni","unpublished":true},{"key":"ctrl+shift+e","unpublished":true},
                 {"composing":false,"value":"","unpublished":true}],"final":SOURCE}),
        "\n",
    );
    run_case(
        &json!({"id":"TABLE-BODY","source":"正文 tail\n","caretByte":3,
        "steps":[{"key":"ctrl+shift+e","unpublished":true}],"final":"正文 tail\n"}),
        "\n",
    );
}

#[test]
fn explicit_markdown_alignment_and_existing_table_menu_preserve_reverse_rectangle() {
    use crate::{
        editor_owner::NativeView,
        rich_commands,
        rich_owner::ModeGate,
        table_controls::{TableAction, TableControls},
    };
    use nsh_base::editor::ExternalDocument;
    let runtime = nsh_core::element::Runtime::default();
    let _enter = runtime.enter();
    let view = NativeView::fixture(SOURCE);
    let gate = ModeGate::new(view.clone(), view.sibling().unwrap());
    gate.to_rich();
    let session = gate.session();
    let state = session.state();
    let spec = json!([0, 2, 2, 1, 1]);
    let mut tr = state.tr();
    tr.set_selection(rectangle(&state, &spec));
    session.dispatch(tr).unwrap();
    assert_eq!(gate.status.get(), "");
    assert_eq!(
        gate.selection_view()
            .snapshot()
            .unwrap()
            .selections
            .ranges
            .len(),
        4
    );
    assert_eq!(view.snapshot().unwrap().selections.ranges, vec![(0, 0)]);
    rich_commands::run_with(
        &gate,
        &view,
        "texzi.markdown.table.alignColumn",
        &json!({"alignment":"left"}),
        true,
    )
    .unwrap();
    assert_eq!(
        view.snapshot().unwrap().rope.to_string(),
        SOURCE.replace(SEP, "| :-----  |  :----\t | :------  | ------- |")
    );
    let controls = TableControls::new(gate.clone(), view.clone());
    controls.begin().unwrap();
    controls.apply(TableAction::AlignRight).unwrap();
    assert_eq!(
        view.snapshot().unwrap().rope.to_string(),
        SOURCE.replace(SEP, "| :-----  |  ----:\t | ------:  | ------- |")
    );
    assert_eq!(coordinates(&session.state()), Some([0, 2, 2, 1, 1]));
    gate.shell_history(true).unwrap();
    gate.shell_history(true).unwrap();
    assert_eq!(view.snapshot().unwrap().rope.to_string(), SOURCE);
    assert_eq!(coordinates(&session.state()), Some([0, 2, 2, 1, 1]));
}

#[test]
fn another_views_text_and_mismatched_external_ranges_cannot_resurrect_a_rectangle() {
    use nsh_base::rich_editor::state::EditorStateConfig;
    let manager = super::super::manager();
    let schema = manager.schema().clone();
    let projection = Projection::parse(&schema, SOURCE.to_owned()).unwrap();
    let state =
        EditorState::create(EditorStateConfig::new(schema).doc(projection.doc.clone())).unwrap();
    let cells = rectangle(&state, &json!([0, 2, 2, 1, 1]));
    let mut saved = source_selection(&projection, &cells).unwrap();
    assert!(restore(&projection, &cells, &saved).is_some());
    assert!(restore(&projection, state.selection(), &saved).is_none());
    saved.primary = 3;
    assert!(restore(&projection, &cells, &saved).is_none());
    saved.primary = 0;
    saved.ranges[1].1 += 1;
    assert!(restore(&projection, &cells, &saved).is_none());
}

#[test]
fn undo_after_typing_over_cells_restores_the_grid_before_typing_again() {
    let source = "| A | B | C |\n| --- | --- | --- |\n| left<em>x</em> | [^qa] $y$ right | 邻 |\n\n[^qa]: foot\n";
    for (rect, row) in [([0, 1, 0, 1, 1], " | Z"), ([0, 1, 1, 1, 0], "Z | ")] {
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({"id":"RECT-HISTORY-TYPE","source":source,"caretByte":source.find("left").unwrap(),
                "initialTableRectangle":rect, "requiresEdit":true, "steps":[
                    {"text":"q","ownUndo":true},{"undo":true,"cellRectangle":rect},
                    {"text":"Z","ownUndo":true}],
                "final":source.replace("left<em>x</em> | [^qa] $y$ right",row)}),
                eol,
            );
        }
    }
}
