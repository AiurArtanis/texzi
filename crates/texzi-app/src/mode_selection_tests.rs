//! FR-MD-10 through actual Source/Rich logical views and their single Store.
use super::*;
use nsh_base::editor::ExternalEditKind;

const RAW: &str = "zero😀\r\n\r\nsecond &amp; end\n\n<custom>keep</custom>\r\n";

#[derive(Debug, PartialEq, Eq)]
struct BodyAudit {
    bytes: Vec<u8>,
    revision: u64,
    token: texzi_document::StateToken,
    profile: texzi_document::Profile,
    eols: Vec<texzi_document::Eol>,
    origins: String,
    history: (usize, usize),
    dirty: bool,
}
fn body(view: &NativeView) -> BodyAudit {
    view.inspect(|store, id| {
        let s = store.snapshot(store.view(id).unwrap().doc).unwrap();
        BodyAudit {
            bytes: s.body.to_utf8(),
            revision: s.revision.0,
            token: s.token,
            profile: s.body.profile,
            eols: s.body.eols(),
            origins: format!("{:?}", s.body.origins()),
            history: store.history_depth(s.doc).unwrap(),
            dirty: store.dirty(s.doc).unwrap(),
        }
    })
}
fn view_state(view: &NativeView) -> String {
    view.inspect(|store, id| format!("{:?}", store.view(id).unwrap()))
}
fn runtime(f: impl FnOnce()) {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    f();
}
fn fixture() -> (
    Rc<NativeView>,
    Rc<NativeView>,
    Rc<ModeGate>,
    ExternalSelections,
) {
    let source = NativeView::fixture(RAW);
    let rich = source.sibling().unwrap();
    let gate = ModeGate::new(source.clone(), rich.clone());
    let s = source.snapshot().unwrap();
    let at = s.rope.to_string().find("second").unwrap();
    let selected = source
        .select(
            s.revision,
            s.view_epoch,
            ExternalSelections {
                primary: 1,
                ranges: vec![(0, 4), (at + 6, at)],
            },
        )
        .unwrap()
        .selections;
    assert_eq!(selected.primary, 1);
    assert_eq!(selected.ranges.len(), 2);
    assert!(
        selected.ranges[1].0 > selected.ranges[1].1,
        "primary direction is intentionally reversed"
    );
    (source, rich, gate, selected)
}
fn enter(gate: &ModeGate) {
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    assert_eq!(gate.status.get(), "排版视图使用主选区");
}
fn select_rich(gate: &ModeGate, a: usize, h: usize) {
    let session = gate.session();
    let state = session.state();
    let p = Projection::parse(
        state.schema(),
        gate.rich.snapshot().unwrap().rope.to_string(),
    )
    .unwrap();
    let mut tr = state.tr();
    tr.set_selection(TextSelection::create(
        state.doc(),
        p.rich_position(a).unwrap(),
        Some(p.rich_position(h).unwrap()),
    ));
    session.dispatch(tr).unwrap();
    assert!(gate.status.get().is_empty(), "{}", gate.status.get());
}
fn assert_primary(source: &NativeView, original: &ExternalSelections) {
    assert_eq!(
        source.snapshot().unwrap().selections,
        ExternalSelections {
            primary: 0,
            ranges: vec![original.ranges[original.primary]],
        }
    );
}

fn feedback_table_sizes(doc: &nsh_base::rich_editor::model::Node) -> Vec<Vec<usize>> {
    let mut sizes = Vec::new();
    doc.descendants(&mut |node, _, _, _| {
        if node.ty().name() == "table" {
            sizes.push(node.content().iter().map(|row| row.child_count()).collect());
        }
        true
    });
    sizes
}

#[test]
fn mixed_tab_code_round_trips_line_end_carets_and_reverse_selections() {
    runtime(|| {
        let source = NativeView::fixture("\tA\r\n\t\tB\r\n    C\r\n \tD\r\nE");
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        let clean = body(&source);
        let text = source.snapshot().unwrap().rope.to_string();
        for marker in ['A', 'B', 'C', 'D', 'E'] {
            let end = text.find(marker).unwrap() + 1;
            for head in [end, end - 1] {
                let selected = ExternalSelections {
                    primary: 0,
                    ranges: vec![(end, head)],
                };
                let snap = source.snapshot().unwrap();
                source
                    .select(snap.revision, snap.view_epoch, selected.clone())
                    .unwrap();
                gate.to_rich();
                assert!(gate.rich_mode.get(), "{marker}: {}", gate.status.get());
                assert!(gate.status.get().is_empty(), "{}", gate.status.get());
                let state = gate.session().state();
                let selection = state.selection();
                assert_eq!(selection.anchor(), selection.head() + (end - head));
                gate.to_source();
                gate.source_mounted();
                assert!(gate.status.get().is_empty(), "{}", gate.status.get());
                assert_eq!(source.snapshot().unwrap().selections, selected, "{marker}");
                assert_eq!(body(&source), clean);
            }
        }
    });
}

#[test]
fn ordinary_mode_switch_is_silent_and_preserves_the_file_and_undo_step() {
    use std::{fs, time::SystemTime};

    runtime(|| {
        let raw = "\u{feff}# Title\r\n\r\nKeep &amp; neighbor.\n";
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "texzi-mode-roundtrip-{}-{nonce}.md",
            std::process::id()
        ));
        fs::write(&path, raw).unwrap();
        let written = fs::metadata(&path).unwrap().modified().unwrap();
        let source = NativeView::open_file(&path).unwrap();
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        let clean = body(&source);
        // A file-backed view uses profile v2. Its logical body includes
        // authored EOLs, while the disk codec owns the BOM.
        let export = |state: &BodyAudit| {
            texzi_document::files::encode(
                std::str::from_utf8(&state.bytes).unwrap(),
                state.profile.file_format.unwrap(),
            )
            .unwrap()
        };
        assert_eq!(export(&clean), raw.as_bytes());
        let check = |expected: &BodyAudit| {
            let snapshot = source.snapshot().unwrap();
            let end = snapshot.rope.to_string().find("Keep").unwrap() + 4;
            let reverse = ExternalSelections {
                primary: 0,
                ranges: vec![(end, end - 4)],
            };
            source
                .select(snapshot.revision, snapshot.view_epoch, reverse.clone())
                .unwrap();
            for turn in 0..100 {
                gate.to_rich();
                assert!(gate.rich_mode.get(), "{}", gate.status.get());
                assert!(gate.status.get().is_empty());
                let state = gate.session().state();
                assert!(state.selection().anchor() > state.selection().head());
                assert_eq!(&body(&source), expected, "source -> rich turn {turn}");
                gate.to_source();
                gate.source_mounted();
                assert!(!gate.rich_mode.get());
                assert!(gate.status.get().is_empty());
                assert_eq!(source.snapshot().unwrap().selections, reverse);
                assert_eq!(&body(&source), expected, "rich -> source turn {turn}");
                assert_eq!(fs::read(&path).unwrap(), raw.as_bytes());
                assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);
            }
        };
        check(&clean);
        let snapshot = source.snapshot().unwrap();
        source
            .edit(
                snapshot.revision,
                snapshot.view_epoch,
                vec![(2..2, "New ".into())],
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(6, 6)],
                },
                ExternalEditKind::Typing,
            )
            .unwrap();
        let dirty = body(&source);
        assert!(dirty.dirty);
        assert_eq!(
            export(&dirty),
            raw.replacen("Title", "New Title", 1).as_bytes()
        );
        assert_eq!(dirty.history, (1, 0));
        check(&dirty);
        gate.shell_history(true).unwrap();
        let restored = body(&source);
        assert_eq!(restored.bytes, clean.bytes);
        assert_eq!(restored.token, clean.token);
        assert!(!restored.dirty);
        assert_eq!(restored.history, (0, 1));
        check(&restored);
        gate.shell_history(false).unwrap();
        let redo = body(&source);
        assert_eq!(
            (redo.bytes, redo.token, redo.history),
            (dirty.bytes, dirty.token, (1, 0))
        );
        assert!(redo.dirty);
        assert_eq!(fs::read(&path).unwrap(), raw.as_bytes());
        fs::remove_file(path).unwrap();
    });
}

#[test]
fn rich_line_ending_conversion_keeps_the_live_selection_and_accepts_the_next_edit() {
    use texzi_document::Eol;

    runtime(|| {
        let raw = "# Heading\r\n\r\nRich body.\n";
        let source = NativeView::fixture(raw);
        let rich = source.sibling().unwrap();
        let gate = ModeGate::new(source.clone(), rich.clone());
        gate.to_rich();
        let logical = source.snapshot().unwrap().rope.to_string();
        let position = logical.find("body").unwrap();
        select_rich(&gate, position, position + 4);
        let session = gate.session();
        let range = session.state().selection().clone();
        assert!(source.convert_line_endings(Eol::Lf).unwrap());
        assert!(gate.rich_mode.get());
        assert_eq!(session.state().selection(), &range);
        gate.shell_history(true).unwrap();
        assert_eq!(body(&source).bytes, raw.as_bytes());
        assert_eq!(session.state().selection(), &range);
        gate.shell_history(false).unwrap();

        let mut edit = session.state().tr();
        edit.insert_text("text", None, None);
        session.dispatch(edit).unwrap();
        assert_eq!(body(&source).bytes, b"# Heading\n\nRich text.\n");
        gate.to_source();
        assert_eq!(source.current_body().unwrap().uniform_eol(), Some(Eol::Lf));
    });
}

#[test]
fn feedback_table_edit_explicit_empty_cell_with_short_sibling_row() {
    runtime(|| {
        let raw = "\u{feff}| A | B | C |\r\n| --- | --- | --- |\n| apple |  | tail |\r\n| short |\n\nAdjacent paragraph.\r\n";
        let source = NativeView::fixture(raw);
        let rich = source.sibling().unwrap();
        let gate = ModeGate::new(source.clone(), rich.clone());
        let before = body(&source);
        let logical = source.snapshot().unwrap().rope.to_string();
        let at = logical.find("|  | tail").unwrap() + 2;
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        assert_eq!(
            feedback_table_sizes(gate.session().state().doc()),
            [vec![3, 3, 3]]
        );
        let projection = Projection::parse(gate.session().state().schema(), logical).unwrap();
        let inside = projection
            .rich_position(at)
            .expect("explicit cell before short row");
        select_rich(&gate, at, at);
        assert_eq!(gate.session().state().selection().head(), inside);
        gate.to_source();
        assert_eq!(source.snapshot().unwrap().selections.ranges, [(at, at)]);
        gate.source_mounted();
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let mut edit = gate.session().state().tr();
        edit.insert_text("Q", None, None);
        gate.session().dispatch(edit).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        assert_eq!(
            body(&source).bytes,
            raw.replacen("|  | tail", "| Q | tail", 1).as_bytes()
        );
        assert_eq!(body(&rich).eols, before.eols);
        gate.shell_history(true).unwrap();
        assert_eq!(body(&source).bytes, before.bytes);
        assert_eq!(body(&source).eols, before.eols);
        assert_eq!(body(&source).origins, before.origins);
    });
}

#[test]
fn feedback_table_implicit_cell_materializes_minimal_separators_and_saves_one_undo() {
    use std::{fs, time::SystemTime};

    runtime(|| {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("texzi-table-short-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("short.md");
        let raw = "\u{feff}| A | B | C |\r\n| --- | --- | --- |\n| apple | middle | tail |\r\n| short | \t\n\nNeighbor.\r\n";
        fs::write(&path, raw).unwrap();
        let io = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let source = NativeView::open_file(&path).unwrap();
        let rich = source.sibling().unwrap();
        let gate = ModeGate::new(source.clone(), rich.clone());
        let before = body(&source);
        let logical = source.snapshot().unwrap().rope.to_string();
        let row_end = logical.find("| short |").unwrap() + "| short |".len();
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        assert_eq!(
            feedback_table_sizes(gate.session().state().doc()),
            [vec![3, 3, 3]]
        );
        let select_missing = || {
            let session = gate.session();
            let state = session.state();
            let mut positions = Vec::new();
            state.doc().descendants(&mut |node, at, parent, _| {
                if node.ty().name() == "paragraph"
                    && node.content().size() == 0
                    && parent.is_some_and(|parent| parent.ty().name() == "tableCell")
                {
                    positions.push(at + 1);
                }
                true
            });
            assert_eq!(positions.len(), 2);
            let omitted = positions[1];
            let projection = Projection::parse(state.schema(), logical.clone()).unwrap();
            assert!(projection.source_position(omitted).is_none());
            let mut selection = state.tr();
            selection.set_selection(TextSelection::create(state.doc(), omitted, None));
            session.dispatch(selection).unwrap();
            assert!(gate.status.get().is_empty(), "{}", gate.status.get());
            assert_eq!(session.state().selection().head(), omitted);
            assert_eq!(
                rich.snapshot().unwrap().selections.ranges,
                [(row_end, row_end)]
            );
            omitted
        };
        let omitted = select_missing();
        assert_eq!(body(&source), before);
        gate.to_source();
        assert_eq!(
            source.snapshot().unwrap().selections.ranges,
            [(row_end, row_end)]
        );
        gate.source_mounted();
        // Moving away and back creates a new Source view epoch even when the
        // final source byte is the same. An old virtual cell must not revive.
        for at in [row_end - 2, row_end] {
            let snapshot = source.snapshot().unwrap();
            source
                .select(
                    snapshot.revision,
                    snapshot.view_epoch,
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(at, at)],
                    },
                )
                .unwrap();
        }
        gate.to_rich();
        assert_ne!(gate.session().state().selection().head(), omitted);
        select_missing();
        gate.to_source();
        gate.source_mounted();
        gate.to_rich();
        assert_eq!(
            gate.session().state().selection().head(),
            omitted,
            "an unchanged source roundtrip returns to the same projected column"
        );
        let mut edit = gate.session().state().tr();
        edit.insert_text("Q|R", None, None);
        gate.session().dispatch(edit).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        let expected = raw.replacen("| short |", "| short |  | Q\\|R |", 1);
        // NativeView's disk import stores the BOM in the encoding profile.
        // The actual writes below still compare the complete encoded bytes.
        let logical_expected = expected.strip_prefix('\u{feff}').unwrap();
        assert_eq!(body(&source).bytes, logical_expected.as_bytes());
        assert_eq!(body(&source).profile, before.profile);
        assert_eq!(body(&source).eols, before.eols);
        assert_eq!(body(&source).history, (1, 0));
        assert_eq!(fs::read(&path).unwrap(), raw.as_bytes());
        io.block_on(source.save_file(path.clone(), true, false))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), expected.as_bytes());
        assert!(!body(&source).dirty);

        let reopened = NativeView::open_file(&path).unwrap();
        let reopened_gate = ModeGate::new(reopened.clone(), reopened.sibling().unwrap());
        reopened_gate.to_rich();
        assert!(reopened_gate.rich_mode.get());
        let reopened_state = reopened_gate.session().state();
        assert_eq!(feedback_table_sizes(reopened_state.doc()), [vec![3, 3, 3]]);
        assert_eq!(
            reopened_state
                .doc()
                .child(0)
                .child(2)
                .child(2)
                .text_content(),
            "Q|R"
        );
        gate.shell_history(true).unwrap();
        assert_eq!(body(&source).history, (0, 1));
        assert_eq!(body(&source).bytes, before.bytes);
        assert_eq!(body(&source).origins, before.origins);
        io.block_on(source.save_file(path.clone(), true, false))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), raw.as_bytes());
        assert!(!body(&source).dirty);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    });
}

#[test]
fn feedback_table_without_edge_pipes_keeps_its_explicit_empty_interior_cell() {
    runtime(|| {
        let raw = "A | B | C\r\n--- | --- | ---\nleft |  | right\r\n\r\nFence stays here.\n";
        let source = NativeView::fixture(raw);
        let rich = source.sibling().unwrap();
        let gate = ModeGate::new(source.clone(), rich);
        let logical = source.snapshot().unwrap().rope.to_string();
        let at = logical.find("|  | right").unwrap() + 2;
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        assert_eq!(
            feedback_table_sizes(gate.session().state().doc()),
            [vec![3, 3]]
        );
        select_rich(&gate, at, at);
        let mut edit = gate.session().state().tr();
        edit.insert_text("Q", None, None);
        gate.session().dispatch(edit).unwrap();
        let expected = raw.replacen("|  | right", "| Q | right", 1);
        assert_eq!(body(&source).bytes, expected.as_bytes());
        let reopened = Projection::parse(gate.session().state().schema(), expected).unwrap();
        assert_eq!(feedback_table_sizes(&reopened.doc), [vec![3, 3]]);
    });
}

#[test]
fn feedback_table_inline_syntax_does_not_hide_neighbor_cells_or_prevent_their_edit() {
    runtime(|| {
        for inline in ["one<br />two", "$x^2$", "[^note]"] {
            let raw = format!(
                "| Label | Value |\r\n| :--- | ---: |\n| {inline} | editable |\r\n\n[^note]: Retained note.\n\n<keep>outside</keep>\r\n"
            );
            let source = NativeView::fixture(&raw);
            let rich = source.sibling().unwrap();
            let gate = ModeGate::new(source.clone(), rich);
            let before = body(&source);
            let logical = source.snapshot().unwrap().rope.to_string();
            let at = logical.find("editable").unwrap();
            gate.to_rich();
            assert!(gate.rich_mode.get(), "{}", gate.status.get());
            assert_eq!(
                feedback_table_sizes(gate.session().state().doc()),
                [vec![2, 2]],
                "{inline}"
            );
            select_rich(&gate, at, at);
            let mut edit = gate.session().state().tr();
            edit.insert_text("Q", None, None);
            gate.session().dispatch(edit).unwrap();
            assert!(gate.status.get().is_empty(), "{}", gate.status.get());
            assert_eq!(
                body(&source).bytes,
                raw.replacen("editable", "Qeditable", 1).as_bytes()
            );
            gate.shell_history(true).unwrap();
            assert_eq!(body(&source).bytes, before.bytes);
            assert_eq!(body(&source).eols, before.eols);
        }
    });
}

#[test]
fn feedback_table_inline_reference_label_remains_a_table_with_original_link_bytes() {
    runtime(|| {
        let raw = "| Label | Value |\r\n| --- | --- |\n| [x<br>y][ref] | editable |\r\n\n[ref]: https://example.invalid/item\n";
        let source = NativeView::fixture(raw);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        let at = source
            .snapshot()
            .unwrap()
            .rope
            .to_string()
            .find("editable")
            .unwrap();
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let session = gate.session();
        let state = session.state();
        assert_eq!(feedback_table_sizes(state.doc()), [vec![2, 2]]);
        let mut found = false;
        state.doc().descendants(&mut |node, _, _, _| {
            if node.ty().name() == "tableInlineSource" {
                assert_eq!(
                    node.attrs()
                        .get("source")
                        .and_then(serde_json::Value::as_str),
                    Some("<br>")
                );
                assert!(node.marks().iter().any(|mark| mark.ty.name() == "link"));
                found = true;
            }
            true
        });
        assert!(found);
        select_rich(&gate, at, at);
        let mut edit = session.state().tr();
        edit.insert_text("Q", None, None);
        session.dispatch(edit).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        assert_eq!(
            body(&source).bytes,
            raw.replacen("editable", "Qeditable", 1).as_bytes()
        );
    });
}

#[test]
fn feedback_table_inline_source_keeps_literal_stars_at_the_original_punctuation_boundary() {
    runtime(|| {
        let raw = "| A | B |\r\n| --- | --- |\n| a*<br>*b | beside |\r\n";
        let source = NativeView::fixture(raw);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        let logical = source.snapshot().unwrap().rope.to_string();
        let at = logical.find("*b").unwrap() + 1;
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let session = gate.session();
        let state = session.state();
        let paragraph = state.doc().child(0).child(1).child(0).child(0);
        assert_eq!(paragraph.child_count(), 3);
        assert_eq!(paragraph.child(0).text(), Some("a*"));
        assert_eq!(paragraph.child(1).ty().name(), "tableInlineSource");
        assert_eq!(paragraph.child(2).text(), Some("*b"));
        assert!(
            paragraph
                .content()
                .iter()
                .all(|node| node.marks().is_empty())
        );
        select_rich(&gate, at, at);
        let mut edit = session.state().tr();
        edit.insert_text("Q", None, None);
        session.dispatch(edit).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        assert_eq!(body(&source).bytes, raw.replacen("*b", "*Qb", 1).as_bytes());
    });
}

#[test]
fn feedback_table_inline_clipboard_replays_the_same_cell_content_and_source_atoms() {
    use nsh_base::rich_editor::{
        formats::{DomParser, DomSerializer, ParseOptions},
        model::Slice,
    };
    runtime(|| {
        let raw = "| A | B |\r\n| --- | --- |\n| one<br>two $x^2$ | editable |\r\n\nNeighbor.\n";
        let source = NativeView::fixture(raw);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let state = gate.session().state();
        let paragraph = state.doc().child(0).child(1).child(0).child(0);
        let html =
            DomSerializer::from_schema(state.schema()).serialize_fragment(paragraph.content());
        assert!(
            !html.contains("<br>"),
            "the raw token is never emitted as HTML"
        );
        let parsed =
            DomParser::from_schema(state.schema()).parse_slice(&html, &ParseOptions::default());
        assert_eq!(&parsed.content, paragraph.content());

        let at = source
            .snapshot()
            .unwrap()
            .rope
            .to_string()
            .find("editable")
            .unwrap();
        select_rich(&gate, at, at + "editable".len());
        let session = gate.session();
        let state = session.state();
        let mut paste = state.tr();
        paste
            .replace(
                state.selection().from(),
                state.selection().to(),
                Slice::new(parsed.content, 0, 0),
            )
            .unwrap();
        session.dispatch(paste).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        assert_eq!(
            body(&source).bytes,
            raw.replacen("editable", "one<br>two $x^2$", 1).as_bytes()
        );
        assert_eq!(feedback_table_sizes(session.state().doc()), [vec![2, 2]]);
        gate.shell_history(true).unwrap();
        assert_eq!(body(&source).bytes, raw.as_bytes());
    });
}

#[test]
fn feedback_nested_table_explicit_empty_cell_reuses_its_own_physical_row() {
    runtime(|| {
        let raw =
            "Before.\r\n\r\n> | X | Y | Z |\n> | --- | --- | --- |\r\n> | a |  | c |\n\nAfter.\r\n";
        let source = NativeView::fixture(raw);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        let at = source
            .snapshot()
            .unwrap()
            .rope
            .to_string()
            .find("|  | c")
            .unwrap()
            + 2;
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        assert_eq!(
            feedback_table_sizes(gate.session().state().doc()),
            [vec![3, 3]]
        );
        select_rich(&gate, at, at);
        gate.to_source();
        assert_eq!(source.snapshot().unwrap().selections.ranges, [(at, at)]);
        gate.source_mounted();
        gate.to_rich();
        let session = gate.session();
        let mut edit = session.state().tr();
        edit.insert_text("Q", None, None);
        session.dispatch(edit).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        assert_eq!(
            body(&source).bytes,
            raw.replacen("|  | c", "| Q | c", 1).as_bytes()
        );
        gate.shell_history(true).unwrap();
        assert_eq!(body(&source).bytes, raw.as_bytes());
    });
}

#[test]
fn feedback_nested_table_preserves_visible_text_and_source_position() {
    runtime(|| {
        let raw = "Before.\r\n\n>   | A | B |\n>   | --- | --- |\r\n>   | in quote | editable |\n\nAfter.\n";
        let source = NativeView::fixture(raw);
        let rich = source.sibling().unwrap();
        let gate = ModeGate::new(source.clone(), rich);
        let at = source
            .snapshot()
            .unwrap()
            .rope
            .to_string()
            .find("editable")
            .unwrap();
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        assert_eq!(
            feedback_table_sizes(gate.session().state().doc()),
            [vec![2, 2]]
        );
        select_rich(&gate, at, at);
        let mut edit = gate.session().state().tr();
        edit.insert_text("Q", None, None);
        gate.session().dispatch(edit).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        assert_eq!(
            body(&source).bytes,
            raw.replacen("editable", "Qeditable", 1).as_bytes()
        );
    });
}

#[test]
fn yaml_frontmatter_uses_one_protected_card_and_edits_the_real_source() {
    use crate::rich_projection::{FRONTMATTER_NODE, FrontmatterValue};
    runtime(|| {
        let raw = concat!(
            "\u{feff}--- \r\n# keep this comment\nname: 'cobalt # pigment' # annotation\r\n",
            "labels:\r\n  - one\n  - 'two words'\r\nempty: \"\"\r\nlist: []\n",
            "unset: # notice\r\nother: null\nshape:\r\n  nested: yes\n--- \r\n",
            "\r\nBody remains editable.\n\n***\r\n",
        );
        let source = NativeView::fixture(raw);
        let rich = source.sibling().unwrap();
        let gate = ModeGate::new(source.clone(), rich);
        let initial = body(&source);
        let snapshot = source.snapshot().unwrap();
        let logical = snapshot.rope.to_string();
        let at = logical.find("cobalt").unwrap();
        let caret = ExternalSelections {
            primary: 0,
            ranges: vec![(at, at)],
        };
        source
            .select(snapshot.revision, snapshot.view_epoch, caret.clone())
            .unwrap();
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let card = gate.frontmatter_at(0).unwrap();
        assert!(!card.raw_only);
        assert_eq!(card.raw, &logical[..logical.find("\n\nBody").unwrap()]);
        assert_eq!(card.source.source, 0..card.raw.len());
        let fields: Vec<_> = card
            .fields
            .iter()
            .map(|field| (field.key.as_str(), field.value.clone()))
            .collect();
        assert_eq!(
            fields,
            [
                ("name", FrontmatterValue::Scalar("cobalt # pigment".into())),
                (
                    "labels",
                    FrontmatterValue::List(vec!["one".into(), "two words".into()])
                ),
                ("empty", FrontmatterValue::Scalar(String::new())),
                ("list", FrontmatterValue::List(vec![])),
                ("unset", FrontmatterValue::Unset),
                ("other", FrontmatterValue::Unset),
                ("shape", FrontmatterValue::Complex),
            ]
        );
        let session = gate.session();
        let state = session.state();
        assert_eq!(state.doc().child(0).ty().name(), FRONTMATTER_NODE);
        assert!(state.selection().as_node().is_some());
        assert_eq!(
            state.doc().child(1).text_content(),
            "Body remains editable."
        );
        assert_eq!(state.doc().child(2).ty().name(), "horizontalRule");
        assert!(gate.frontmatter_at(1).is_none());
        let mut delete = state.tr();
        delete.delete(0, 1).unwrap();
        session.dispatch(delete).unwrap();
        assert!(!gate.status.get().is_empty());
        assert_eq!(body(&source), initial);
        gate.to_source();
        assert_eq!(source.snapshot().unwrap().selections, caret);
        gate.source_mounted();

        gate.to_rich();
        gate.edit_raw_block(&gate.frontmatter_at(0).unwrap().source)
            .unwrap();
        assert!(!gate.rich_mode.get());
        assert_eq!(
            source.snapshot().unwrap().selections.ranges,
            vec![(0, card.raw.len())]
        );
        gate.source_mounted();
        let snapshot = source.snapshot().unwrap();
        source
            .edit(
                snapshot.revision,
                snapshot.view_epoch,
                vec![(at..at + "cobalt".len(), "azure".into())],
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(at + 5, at + 5)],
                },
                ExternalEditKind::Other,
            )
            .unwrap();
        source.notify();
        assert_eq!(
            body(&source).bytes,
            raw.replacen("cobalt", "azure", 1).as_bytes()
        );
        gate.shell_history(true).unwrap();
        assert_eq!(body(&source).bytes, initial.bytes);
        assert_eq!(body(&source).eols, initial.eols);

        let snapshot = source.snapshot().unwrap();
        let body_end = logical.find("editable.").unwrap() + "editable.".len();
        source
            .select(
                snapshot.revision,
                snapshot.view_epoch,
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(body_end, body_end)],
                },
            )
            .unwrap();
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let session = gate.session();
        let mut edit = session.state().tr();
        edit.insert_text("!", None, None);
        session.dispatch(edit).unwrap();
        assert_eq!(
            body(&source).bytes,
            raw.replacen("editable.", "editable.!", 1).as_bytes()
        );
        assert_eq!(gate.frontmatter_at(0).unwrap().raw, card.raw);
        gate.shell_history(true).unwrap();
        assert_eq!(body(&source).bytes, initial.bytes);
        assert_eq!(body(&source).profile, initial.profile);
        assert_eq!(body(&source).eols, initial.eols);
    });
}

#[test]
fn yaml_frontmatter_requires_the_file_start_and_keeps_raw_only_recovery_exact() {
    use crate::rich_projection::FRONTMATTER_NODE;
    runtime(|| {
        let manager = manager();
        for raw in [
            "---\n\nA regular paragraph.\n\n---\n",
            "---\nname: no closing marker\n",
            "A regular paragraph.\n\n---\nname: after the start\n---\n",
            "```yaml\n---\nname: inside a fence\n---\n```\n",
            "+++\nname = 'TOML'\n+++\n",
        ] {
            let parsed = Projection::parse(manager.schema(), raw.into()).unwrap();
            assert!(
                parsed
                    .blocks
                    .iter()
                    .all(|block| block.frontmatter.is_none())
            );
            assert_eq!(parsed.source, raw);
        }

        let source = NativeView::fixture("---\ncolor: indigo\n'color': amber\n---\n");
        let rich = source.sibling().unwrap();
        let gate = ModeGate::new(source.clone(), rich);
        let before = body(&source);
        let snapshot = source.snapshot().unwrap();
        let eof = snapshot.rope.len_bytes();
        let caret = ExternalSelections {
            primary: 0,
            ranges: vec![(eof, eof)],
        };
        source
            .select(snapshot.revision, snapshot.view_epoch, caret.clone())
            .unwrap();
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        assert_eq!(
            gate.session().state().doc().child(0).ty().name(),
            FRONTMATTER_NODE
        );
        let card = gate.frontmatter_at(0).unwrap();
        assert!(card.raw_only);
        assert!(card.fields.is_empty());
        assert_eq!(card.raw, "---\ncolor: indigo\n'color': amber\n---");
        gate.to_source();
        assert_eq!(source.snapshot().unwrap().selections, caret);
        assert_eq!(body(&source), before);
    });
}

#[test]
fn source_caret_on_divider_enters_rich_once_and_roundtrips_without_body_changes() {
    runtime(|| {
        for (raw, rule) in [("一\r\n\r\n---\r\n\r\n二\n", "---"), ("***\n", "***")] {
            let source = NativeView::fixture(raw);
            let rich = source.sibling().unwrap();
            let gate = ModeGate::new(source.clone(), rich.clone());
            let before = body(&source);
            let logical = source.snapshot().unwrap().rope.to_string();
            let start = logical.find(rule).unwrap();
            let end = start + rule.len();
            for at in start..=end {
                let snapshot = source.snapshot().unwrap();
                let selection = ExternalSelections {
                    primary: 0,
                    ranges: vec![(at, at)],
                };
                source
                    .select(snapshot.revision, snapshot.view_epoch, selection.clone())
                    .unwrap();

                gate.to_rich();
                assert!(gate.rich_mode.get(), "{}", gate.status.get());
                let state = gate.session().state();
                let earlier = at - start <= end - at;
                let mapped_at = if let Some(next_text) = logical.find('二') {
                    assert!(state.selection().cursor().is_some());
                    if earlier { '一'.len_utf8() } else { next_text }
                } else {
                    assert!(state.selection().is_gap_cursor());
                    if earlier { start } else { end }
                };
                assert_eq!(
                    rich.snapshot().unwrap().selections.ranges,
                    vec![(mapped_at, mapped_at)]
                );
                assert!(gate.status.get().is_empty());
                gate.to_source();
                assert!(!gate.rich_mode.get(), "{}", gate.status.get());
                assert_eq!(source.snapshot().unwrap().selections, selection);
                gate.source_mounted();
                assert_eq!(body(&source), before);
                assert_eq!(body(&rich), before);
            }
        }
    });
}

#[test]
fn divider_trivia_keeps_its_exact_source_caret_on_a_mode_roundtrip() {
    runtime(|| {
        for (raw, offsets, rich_gap) in [
            ("***\n", &[4][..], 1),
            ("\u{feff}***\r\n", &[4], 1),
            (" \n***", &[0, 1], 0),
            ("***\n \t\n---", &[4, 5, 6], 1),
        ] {
            let source = NativeView::fixture(raw);
            let rich = source.sibling().unwrap();
            let gate = ModeGate::new(source.clone(), rich);
            let before = body(&source);
            for &at in offsets {
                let snapshot = source.snapshot().unwrap();
                let selection = ExternalSelections {
                    primary: 0,
                    ranges: vec![(at, at)],
                };
                source
                    .select(snapshot.revision, snapshot.view_epoch, selection.clone())
                    .unwrap();
                gate.to_rich();
                assert!(gate.rich_mode.get(), "byte {at}: {}", gate.status.get());
                assert!(gate.status.get().is_empty());
                let state = gate.session().state();
                assert!(state.selection().is_gap_cursor());
                assert_eq!(state.selection().head(), rich_gap);
                gate.to_source();
                assert!(!gate.rich_mode.get(), "{}", gate.status.get());
                assert_eq!(source.snapshot().unwrap().selections, selection);
                gate.source_mounted();
                assert_eq!(body(&source), before);
            }
        }
    });
}

#[test]
fn sibling_source_edit_refreshes_a_rich_divider_gap_without_losing_the_new_revision() {
    runtime(|| {
        let source = NativeView::fixture("\u{feff}***\r\n");
        let sibling = source.sibling_source().unwrap();
        let rich = source.sibling().unwrap();
        let gate = ModeGate::new(source.clone(), rich);
        let original = body(&source);
        let snapshot = source.snapshot().unwrap();
        source
            .select(
                snapshot.revision,
                snapshot.view_epoch,
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(4, 4)],
                },
            )
            .unwrap();
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        assert!(gate.session().state().selection().is_gap_cursor());

        let snapshot = sibling.snapshot().unwrap();
        batch(|| {
            sibling
                .edit(
                    snapshot.revision,
                    snapshot.view_epoch,
                    vec![(0..0, "---\n\n".into())],
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(5, 5)],
                    },
                    ExternalEditKind::Other,
                )
                .unwrap();
            sibling.notify();
        });

        let revised = body(&source);
        assert_eq!(revised.revision, original.revision + 1);
        let projected = gate.visible_text_root(revised.revision).unwrap();
        assert_eq!(projected.child_count(), 2);
        let state = gate.session().state();
        assert_eq!(state.doc(), &projected);
        assert!(state.selection().is_gap_cursor());
        assert_eq!(state.selection().head(), 2);
        assert!(gate.status.get().is_empty());
        gate.to_source();
        assert!(!gate.rich_mode.get(), "{}", gate.status.get());
        assert_eq!(source.snapshot().unwrap().selections.ranges, vec![(8, 8)]);
        assert_eq!(revised.history, (1, 0));
        assert!(revised.dirty);
        assert_eq!(revised.profile, original.profile);
        assert!(revised.bytes.starts_with("\u{feff}---".as_bytes()));
        assert!(revised.bytes.ends_with(b"***\r\n"));
        assert_eq!(body(&source), revised);
    });
}

#[test]
fn navigating_in_rich_mode_replaces_the_saved_divider_caret() {
    runtime(|| {
        let source = NativeView::fixture("before\n\n---\n\nafter\n");
        let rich = source.sibling().unwrap();
        let gate = ModeGate::new(source.clone(), rich);
        let before = body(&source);
        let snapshot = source.snapshot().unwrap();
        source
            .select(
                snapshot.revision,
                snapshot.view_epoch,
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(9, 9)],
                },
            )
            .unwrap();
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        select_rich(&gate, 2, 2);
        gate.to_source();
        assert_eq!(source.snapshot().unwrap().selections.ranges, vec![(2, 2)]);
        assert!(gate.status.get().is_empty());
        assert_eq!(body(&source), before);
    });
}

#[test]
fn multi_source_roundtrip_keeps_primary_direction_original_view_and_body_with_one_notice() {
    runtime(|| {
        let (source, rich, gate, multi) = fixture();
        let before = body(&source);
        let source_view = view_state(&source);
        enter(&gate);
        assert_eq!(source.snapshot().unwrap().selections, multi);
        assert_eq!(
            rich.snapshot().unwrap().selections,
            ExternalSelections {
                primary: 0,
                ranges: vec![multi.ranges[multi.primary]],
            }
        );
        let rich_snapshot = rich.snapshot().unwrap();
        let state = gate.session().state();
        let p = Projection::parse(state.schema(), rich_snapshot.rope.to_string()).unwrap();
        assert_eq!(
            p.source_position(state.selection().anchor()),
            Some(multi.ranges[1].0)
        );
        assert_eq!(
            p.source_position(state.selection().head()),
            Some(multi.ranges[1].1)
        );
        // Repeated requests/render reads do not re-emit the transition notice.
        gate.status.set("已读".into());
        gate.to_rich();
        assert_eq!(gate.status.get(), "已读");
        select_rich(&gate, multi.ranges[1].0, multi.ranges[1].1); // exact no-op
        assert_eq!(
            rich.snapshot().unwrap().view_epoch,
            rich_snapshot.view_epoch
        );
        gate.to_source();
        assert!(!gate.rich_mode.get(), "{}", gate.status.get());
        assert!(gate.status.get().is_empty());
        assert_eq!(source.snapshot().unwrap().selections, multi);
        assert_eq!(
            view_state(&source),
            source_view,
            "reuse the same Source view and its original anchors"
        );
        gate.source_mounted();
        assert_eq!(body(&source), before);
        assert_eq!(body(&rich), before);
    });
}

#[test]
fn rich_navigation_away_and_back_invalidates_old_multi_even_without_body_change() {
    runtime(|| {
        let (source, rich, gate, multi) = fixture();
        let before = body(&source);
        enter(&gate);
        let epoch = rich.snapshot().unwrap().view_epoch;
        select_rich(&gate, 1, 1);
        select_rich(&gate, multi.ranges[1].0, multi.ranges[1].1);
        assert!(rich.snapshot().unwrap().view_epoch > epoch);
        gate.to_source();
        assert!(!gate.rich_mode.get());
        assert_primary(&source, &multi);
        assert!(gate.status.get().contains("原多选已因正文或光标变化失效"));
        gate.status.set("已读".into());
        gate.to_source();
        assert_eq!(gate.status.get(), "已读", "no repeated transition notice");
        assert_eq!(
            body(&source),
            before,
            "navigation does not touch revision/token/history/dirty"
        );
    });
}

#[test]
fn source_selection_generation_change_also_invalidates_old_multi_after_return_to_same_ranges() {
    runtime(|| {
        let (source, _, gate, multi) = fixture();
        let before = body(&source);
        enter(&gate);
        let s = source.snapshot().unwrap();
        source
            .select(
                s.revision,
                s.view_epoch,
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(1, 1)],
                },
            )
            .unwrap();
        let s = source.snapshot().unwrap();
        source
            .select(s.revision, s.view_epoch, multi.clone())
            .unwrap();
        gate.to_source();
        assert!(!gate.rich_mode.get());
        assert_primary(&source, &multi);
        assert!(gate.status.get().contains("原多选已因正文或光标变化失效"));
        assert_eq!(body(&source), before);
    });
}

#[test]
fn body_edit_then_undo_does_not_restore_old_multi_or_consume_remaining_redo() {
    runtime(|| {
        let (source, _, gate, multi) = fixture();
        let original = body(&source);
        enter(&gate);
        let session = gate.session();
        let mut tr = session.state().tr();
        tr.insert_text("changed", None, None);
        session.dispatch(tr).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        gate.shell_history(true).unwrap();
        let undone = body(&source);
        assert_eq!(undone.bytes, original.bytes);
        assert_eq!(undone.token, original.token);
        assert!(undone.revision > original.revision);
        assert_eq!(undone.history, (0, 1));
        gate.to_source();
        assert!(!gate.rich_mode.get());
        assert_primary(&source, &multi);
        assert!(gate.status.get().contains("原多选已因正文或光标变化失效"));
        assert_eq!(
            body(&source),
            undone,
            "mode switch must preserve the redo and dirty state"
        );
    });
}

#[test]
fn blocked_switches_keep_multi_atomic_and_raw_source_entry_never_revives_it() {
    runtime(|| {
        let (source, rich, gate, multi) = fixture();
        let before = body(&source);
        let views = (view_state(&source), view_state(&rich));
        source.set_composing(true);
        gate.to_rich();
        assert!(!gate.rich_mode.get());
        assert_eq!((view_state(&source), view_state(&rich)), views);
        source.set_composing(false);
        assert!(
            gate.prepare_and_switch(|| Err("controlled prepare failure".into()))
                .is_err()
        );
        assert!(!gate.rich_mode.get());
        assert_eq!((view_state(&source), view_state(&rich)), views);
        enter(&gate);
        let views = (view_state(&source), view_state(&rich));
        rich.set_composing(true);
        gate.to_source();
        assert!(gate.rich_mode.get());
        assert_eq!((view_state(&source), view_state(&rich)), views);
        rich.set_composing(false);
        gate.to_source();
        assert!(!gate.rich_mode.get());
        assert_eq!(source.snapshot().unwrap().selections, multi);
        gate.source_mounted();
        enter(&gate);
        let action = gate.raw_blocks().into_iter().next().unwrap();
        let mut stale = action.clone();
        stale.revision += 1;
        let views = (view_state(&source), view_state(&rich));
        assert!(gate.edit_raw_block(&stale).is_err());
        assert!(gate.rich_mode.get());
        assert_eq!((view_state(&source), view_state(&rich)), views);
        gate.edit_raw_block(&action).unwrap();
        assert!(!gate.rich_mode.get());
        let local = ExternalSelections {
            primary: 0,
            ranges: vec![(action.source.start, action.source.end)],
        };
        assert_eq!(source.snapshot().unwrap().selections, local);
        gate.source_mounted();
        gate.to_source();
        assert_eq!(source.snapshot().unwrap().selections, local);
        assert_eq!(body(&source), before);
        assert_eq!(body(&rich), before);
    });
}

#[test]
fn late_source_mount_retains_the_published_rich_session() {
    runtime(|| {
        let (source, rich, gate, multi) = fixture();
        enter(&gate);
        let original = gate.session();
        let before = (body(&source), view_state(&rich));

        gate.source_mounted();
        assert!(gate.rich_mode.get());
        assert!(gate.session() == original);
        assert_eq!((body(&source), view_state(&rich)), before);

        gate.to_source();
        assert!(!gate.rich_mode.get(), "{}", gate.status.get());
        assert_eq!(source.snapshot().unwrap().selections, multi);
        gate.source_mounted();
        assert!(gate.active.borrow().is_none());
    });
}

#[test]
fn source_cell_partial_ranges_cannot_expand_during_table_normalization() {
    runtime(|| {
        for row in ["LX | YR | W", "LX | T | W |\n| S | YR | Z"] {
            let raw = format!("| A | B | C |\n| --- | --- | --- |\n| {row} |\n\nSAFE\n");
            for eol in ["\n", "\r\n"] {
                for reverse in [false, true] {
                    let source = NativeView::fixture(&raw.replace('\n', eol));
                    let rich = source.sibling().unwrap();
                    let gate = ModeGate::new(source.clone(), rich.clone());
                    let (lo, hi) = (raw.find('X').unwrap(), raw.find('Y').unwrap() + 1);
                    let snap = source.snapshot().unwrap();
                    let range = if reverse { (hi, lo) } else { (lo, hi) };
                    source
                        .select(
                            snap.revision,
                            snap.view_epoch,
                            ExternalSelections {
                                primary: 0,
                                ranges: vec![range],
                            },
                        )
                        .unwrap();
                    let before = (body(&source), view_state(&source), view_state(&rich));
                    gate.to_rich();
                    assert!(
                        !gate.rich_mode.get(),
                        "partial selection widened to {:?}",
                        rich.snapshot().unwrap().selections
                    );
                    assert!(!gate.status.get().is_empty());
                    assert_eq!(
                        (body(&source), view_state(&source), view_state(&rich)),
                        before
                    );
                }
            }
        }
    });
}
