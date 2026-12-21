//! Separate the initial projection of a restored table from mounting its grid.
use super::*;
use crate::{
    editor_owner::NativeView,
    rich_owner::ModeGate,
    rich_projection::{TABLE_AST_REUSES, import_format, references, table_rows, text_map::TextMap},
};
use nsh_base::editor::{ExternalDocument, ExternalSelections};
use sha2::{Digest, Sha256};
use std::{fmt::Write, time::Instant};

/// Force the original block reader as an independent oracle, even on a hit.
/// The timings here are separate calls, not a decomposition of gate.to_rich().
fn check_reader(p: &Projection) {
    let schema = p.doc.schema();
    let source = &p.source;
    let start = Instant::now();
    let tree = import_format()
        .parse_mdast(source, &parse_options())
        .unwrap();
    let ast_us = start.elapsed().as_micros();
    let [table @ mdast::Node::Table(_)] = tree.children().unwrap().as_slice() else {
        panic!("expected a single GFM table");
    };
    let pos = table.position().unwrap();
    let span = pos.start.offset..pos.end.offset;
    let start = Instant::now();
    let input = references::import_source(table, source, &Default::default()).unwrap();
    let overlay_us = start.elapsed().as_micros();
    assert!(input == source[span.clone()]);
    let start = Instant::now();
    let legacy = import_format().parse(schema, &input).unwrap();
    let reader_us = start.elapsed().as_micros();
    let start = Instant::now();
    let map = TextMap::build(legacy.child(0), table, source, false, span.clone(), false);
    let map_us = start.elapsed().as_micros();
    let start = Instant::now();
    let direct = crate::rich_projection::table_import::from_ast(schema, table, source)
        .expect("eligible table");
    let direct_us = start.elapsed().as_micros();
    assert!(direct == legacy);
    let mapped = TextMap::build(direct.child(0), table, source, false, span.clone(), false);
    assert_eq!(mapped.inline_start, map.inline_start);
    assert!(mapped.units[..] == map.units[..]);
    // Outside the measured calls, also compare every source position.
    // mdast equality alone can ignore locations.
    let mut original_spans = Vec::new();
    let mut gfm_spans = Vec::new();
    fn spans(node: &mdast::Node, out: &mut Vec<(usize, usize)>) {
        let p = node.position().expect("located table node");
        out.push((p.start.offset, p.end.offset));
        for child in node.children().into_iter().flatten() {
            spans(child, out);
        }
    }
    let gfm = import_format()
        .parse_mdast(&input, &markdown::ParseOptions::gfm())
        .unwrap();
    let [imported] = gfm.children().unwrap().as_slice() else {
        panic!("reader must receive one original table");
    };
    assert!(table == imported);
    spans(table, &mut original_spans);
    spans(imported, &mut gfm_spans);
    assert!(original_spans == gfm_spans);
    assert!(p.doc == legacy);
    assert_eq!(p.blocks.len(), 1);
    let block = &p.blocks[0];
    assert!(!block.opaque);
    assert_eq!(block.source, span);
    assert_eq!(map.inline_start, block.text_map.inline_start);
    assert!(map.units[..] == block.text_map.units[..]);
    eprintln!(
        "TABLE_READER bytes={} ast_us={ast_us} overlay_us={overlay_us} import_bytes={} reader_us={reader_us} direct_us={direct_us} map_us={map_us} units={}",
        source.len(),
        input.len(),
        map.units.len()
    );
}

#[test]
fn original_table_reader_and_source_map_agree() {
    let schema = manager().schema().clone();
    for line in [
        "| **bold** | 中文 😀 |",
        "| a | _italics_ and __bold__ |",
        "| e\u{301} | 中𠀀 |",
    ] {
        for tail in ["", "\n"] {
            let source = format!("| H | I |\n| --- | --- |\n{line}{tail}");
            let before = TABLE_AST_REUSES.get();
            let p = Projection::parse(&schema, source.clone()).unwrap();
            assert_eq!(TABLE_AST_REUSES.get() - before, 1);
            assert_eq!(p.source, source);
            check_reader(&p);
        }
    }
}

#[test]
fn empty_cell_and_joined_text_keep_their_coordinates_on_mixed_disk() {
    // Literal web links are flattened before both readers. Fragment joins
    // adjacent text without collapsing authored spaces or filling empty cells.
    let raw =
        "| H | I |\n| --- | --- |\n| 前  https://example.org 后 | __keep__ |\n|    | abcd |\n";
    let before = TABLE_AST_REUSES.get();
    let p = Projection::parse(manager().schema(), raw.into()).unwrap();
    assert_eq!(TABLE_AST_REUSES.get() - before, 1);
    check_reader(&p);
    let label = p.doc.child(0).child(1).child(0).child(0);
    assert_eq!(label.child_count(), 1);
    assert_eq!(label.child(0).text(), Some("前  https://example.org 后"));
    let empty = raw.find("|    |").unwrap() + 2;
    let positions: Vec<_> = table_rows::empty_positions(&p.blocks[0], raw).collect();
    assert_eq!(positions.len(), 1);
    let (rich, byte) = positions[0];
    assert_eq!(byte, empty);
    assert_eq!(p.rich_position(empty), Some(rich));
    assert_eq!(p.source_position(rich), Some(empty));

    let disk = |s: &str| format!("\u{feff}{}", s.replacen('\n', "\r\n", 2));
    let case = serde_json::json!({
        "id": "table-open-mixed", "source": raw, "originalDisk": disk(raw),
        "caretByte": raw.find("abcd").unwrap() + 2,
        "requiresEdit": true, "exactKeySequence": true, "autoCjkSpacing": false,
        "steps": [{"text":"𠀀","ownUndo":true,"path":"doc/table/tableRow/tableCell/paragraph",
                   "textContent":"ab𠀀cd","offset":4}],
        "finalDisk": disk(&raw.replace("abcd", "ab𠀀cd")),
    });
    crate::quiet_input_tests::run_case(&case, "\n");
}

#[test]
fn extensions_and_context_stay_with_the_reader() {
    let schema = manager().schema().clone();
    let table = "| H | I |\n| --- | --- |\n| A | B |";
    // The reader owns alignment, pads short rows and drops surplus cells.
    let original_reader = [
        table.replace("| --- | --- |", "| :--- | ---: |"),
        table.replace("| A | B |", "| A |"),
        table.replace("| A | B |", "| A | B | C |"),
    ];
    let marker = crate::rich_projection::headerless_table_marker();
    let mut controls = vec![
        format!("Before\n\n{table}"),
        format!("{table}\n\nAfter"),
        format!("{table}\n\n"),
        format!("{marker}\n{table}"),
        table.replace('\n', "\r\n"),
    ];
    for spelling in [
        "a\\|b",
        "A &amp; B",
        "`a`",
        "<u>A</u>",
        "[link](#x)",
        "[[Wiki]]",
        "[^ref]",
        "$x$",
        "~~deleted~~",
        "**a _b_**",
    ] {
        controls.push(table.replace(" A ", &format!(" {spelling} ")));
    }
    for raw in original_reader.iter().chain(&controls) {
        let tree = import_format().parse_mdast(raw, &parse_options()).unwrap();
        let table = tree
            .children()
            .unwrap()
            .iter()
            .find(|child| matches!(child, mdast::Node::Table(_)))
            .unwrap_or_else(|| panic!("not a table: {raw:?}"));
        assert!(
            crate::rich_projection::table_import::from_ast(&schema, table, raw).is_none(),
            "{raw:?}"
        );
        let before = TABLE_AST_REUSES.get();
        let p = Projection::parse(&schema, raw.clone()).unwrap();
        assert_eq!(TABLE_AST_REUSES.get(), before, "{raw:?}");
        assert_eq!(&p.source, raw);
        if original_reader.contains(raw) {
            assert_eq!(p.doc, import_format().parse(&schema, raw).unwrap());
        }
    }
}

#[test]
#[ignore = "explicit #129 large table projection, source coordinates and history without UI"]
fn restored_table_at_word_keeps_the_original_import_and_history() {
    // scripts/windows_performance_fixtures.py, including the exact padding.
    let mut source = String::from("| name | payload |\n| --- | --- |\n");
    let extra = 1_180_000 - source.len() - 20_000 * "| 00000 | 中文 **bold** 00 |\n".len();
    for i in 0..20_000 {
        let pad = extra / 20_000 + usize::from(i < extra % 20_000);
        writeln!(
            source,
            "| {i:05} | 中文 **bold** {:02} {}|",
            i % 100,
            "x".repeat(pad)
        )
        .unwrap();
    }
    assert_eq!(source.len(), 1_180_000);
    assert_eq!(
        format!("{:x}", Sha256::digest(&source)),
        "5c31338d1e74c64459517d2c4a3cc27617b4bdf7ce85ce8f7e9fd82b67cdb593"
    );
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let view = NativeView::fixture(&source);
    let before = view.snapshot().unwrap();
    view.select(
        before.revision,
        before.view_epoch,
        ExternalSelections {
            primary: 0,
            ranges: vec![(63, 63)],
        },
    )
    .unwrap();
    let gate = ModeGate::new(view.clone(), view.sibling().unwrap());
    let before_open = TABLE_AST_REUSES.get();
    let start = Instant::now();
    gate.to_rich();
    let open_us = start.elapsed().as_micros();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let reused = TABLE_AST_REUSES.get() - before_open;
    assert_eq!(reused, 1);
    let session = gate.session();
    let state = session.state();
    assert_eq!(state.selection().cursor().unwrap().pos, 46);
    assert_eq!(state.doc().child(0).child_count(), 20_001);
    let active = gate.selection_view();
    let rev = active.snapshot().unwrap().revision;
    gate.with_visible_projection(rev, |p| {
        let start = Instant::now();
        assert_eq!(p.rich_position(63), Some(46));
        assert_eq!(p.source_position(46), Some(63));
        let anchor_us = start.elapsed().as_micros();
        assert_eq!(p.blocks[0].text_map.units.len(), 879_978);
        eprintln!(
            "TABLE_OPEN open_us={open_us} anchor_us={anchor_us} empty_cache={} byte=63 pos=46 reused={reused}",
            p.blocks[0].table_cells.get().is_some()
        );
        check_reader(p);
    })
    .unwrap();
    let mut typed = source.clone();
    typed.insert(63, 'X');
    let original = Projection::parse(state.schema(), source).unwrap();
    let changed = Projection::parse(state.schema(), typed).unwrap();
    check_reader(&changed);
    let check = |p, at, depth| super::pipe_backspace::check_large(&gate, p, at, depth);
    check(&original, 63, (0, 0));
    active.fence();
    let mut tr = state.tr();
    tr.insert_text("X", None, None);
    tr.set_origin(TransactionOrigin::Input);
    session.dispatch(tr).unwrap();
    active.fence();
    check(&changed, 64, (1, 0));
    gate.shell_history(true).unwrap();
    check(&original, 63, (0, 1));
    gate.shell_history(false).unwrap();
    check(&changed, 64, (1, 0));
    eprintln!("TABLE_PROOF matched original, edit, undo, redo with source ownership");
}

#[test]
fn feedback_table_500_data_rows_has_exact_anchors_and_history() {
    // First 500 data rows of scripts/windows_performance_fixtures.py. This
    // is the new user limit, not a timing or visible-window assertion.
    let mut raw = String::from("| name | payload |\n| --- | --- |\n");
    for i in 0..500 {
        writeln!(
            raw,
            "| {i:05} | 中文 **bold** {:02} {}|",
            i % 100,
            "x".repeat(28)
        )
        .unwrap();
    }
    assert_eq!(
        format!("{:x}", Sha256::digest(&raw)),
        "24a8b1d1f80c618d423e31da4d0ac63680a609f53320940d9535ce8c42065d93"
    );
    let p = Projection::parse(manager().schema(), raw.clone()).unwrap();
    assert_eq!(p.doc.child(0).child_count(), 501);
    assert_eq!(p.rich_position(63), Some(46));
    check_reader(&p);
    for at in [3, 63, 63 + 250 * 59, 63 + 499 * 59] {
        let pos = p.rich_position(at).unwrap();
        assert_eq!(p.source_position(pos), Some(at));
        let mut expected = raw.clone();
        expected.insert(at, '界');
        let case = serde_json::json!({"id":"table-500","source":raw,"caretByte":at,
            "requiresEdit":true,"autoCjkSpacing":false,"exactKeySequence":true,
            "steps":[{"text":"界","ownUndo":true,"selection":[pos+1,pos+1]}],
            "final":expected});
        crate::quiet_input_tests::run_case(&case, "\n");
    }
}
