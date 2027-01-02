//! Real installed list keymaps through ModeGate, sibling NativeViews and Store.
//! These are component tests; application-window and manual evidence is separate.
use crate::{editor_owner::NativeView, rich_owner::ModeGate, rich_projection::Projection};
use nsh_base::{
    editor::ExternalDocument,
    rich_editor::state::{KeyEvent, TextSelection},
};
use nsh_core::prelude::*;
use std::rc::Rc;

#[derive(Debug, PartialEq, Eq)]
struct Identity {
    bytes: Vec<u8>,
    token: texzi_document::StateToken,
    eols: Vec<texzi_document::Eol>,
    origins: String,
}
fn identity(source: &NativeView) -> Identity {
    source.inspect(|store, id| {
        let s = store.snapshot(store.view(id).unwrap().doc).unwrap();
        Identity {
            bytes: s.body.to_utf8(),
            token: s.token,
            eols: s.body.eols(),
            origins: format!("{:?}", s.body.origins()),
        }
    })
}
fn history(source: &NativeView) -> (usize, usize) {
    source.inspect(|s, id| s.history_depth(s.view(id).unwrap().doc).unwrap())
}
fn runtime(f: impl FnOnce()) {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    f();
}
fn fixture(raw: &str) -> (Rc<NativeView>, Rc<ModeGate>) {
    let source = NativeView::fixture(raw);
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    assert!(gate.status.get().is_empty(), "{}", gate.status.get());
    (source, gate)
}
fn select_byte(source: &NativeView, gate: &ModeGate, at: usize) {
    let before = identity(source);
    let state = gate.session().state();
    let p = Projection::parse(state.schema(), source.snapshot().unwrap().rope.to_string()).unwrap();
    let pos = p.rich_position(at).expect("exact AST-bound caret");
    let mut tr = state.tr();
    tr.set_selection(TextSelection::create(state.doc(), pos, None));
    gate.session().dispatch(tr).unwrap();
    assert!(gate.status.get().is_empty(), "{}", gate.status.get());
    assert_eq!(gate.session().state().selection().anchor(), pos);
    assert_eq!(
        identity(source),
        before,
        "selection must not edit the Store body"
    );
}
fn key(gate: &ModeGate, name: &str, shift: bool) {
    let session = gate.session();
    let state = session.state();
    let mut event = KeyEvent::new(name);
    event.shift = shift;
    let mut attempted = Vec::new();
    assert!(
        state.plugins().iter().any(|plugin| {
            plugin.handle_key_down(&state, &event, &mut |tr| {
                attempted.push(serde_json::json!({
                    "steps": tr.steps.iter().map(|step| step.to_json()).collect::<Vec<_>>(),
                    "next": tr.doc().to_json(),
                }));
                session.dispatch(tr).unwrap();
            })
        }),
        "installed keymap did not handle {name} (shift={shift})"
    );
    assert!(
        gate.status.get().is_empty(),
        "{name}: {}; before={}; attempted={attempted:?}",
        gate.status.get(),
        state.doc().to_json()
    );
    assert_ne!(
        session.state().doc(),
        state.doc(),
        "a rejection is not a successful structural edit"
    );
}
fn source_roundtrip(source: &NativeView, gate: &ModeGate, original: &Identity, expected: &str) {
    let edited = identity(source);
    assert_eq!(edited.bytes, expected.as_bytes());
    assert_ne!(edited.token, original.token);
    assert_eq!(history(source), (1, 0));
    gate.to_source();
    assert!(!gate.rich_mode.get(), "{}", gate.status.get());
    gate.source_mounted();
    gate.shell_history(true).unwrap();
    assert_eq!(
        &identity(source),
        original,
        "Source Undo restores bytes/token/EOL origins"
    );
    assert_eq!(history(source), (0, 1));
    gate.shell_history(false).unwrap();
    assert_eq!(
        identity(source),
        edited,
        "Source Redo restores the exact edited identity"
    );
    assert_eq!(history(source), (1, 0));
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let state = gate.session().state();
    assert_eq!(
        Projection::parse(state.schema(), source.snapshot().unwrap().rope.to_string())
            .unwrap()
            .doc,
        *state.doc()
    );
}

fn marked_item_split_roundtrip(
    raw: &str,
    at: usize,
    expected: &str,
    mark: &str,
    halves: [&str; 2],
) {
    runtime(|| {
        let (source, gate) = fixture(raw);
        let original = identity(&source);
        assert_eq!(original.bytes, raw.as_bytes());
        assert_eq!(history(&source), (0, 0));

        let initial = gate.session().state();
        let list = initial.doc().child(0);
        assert_eq!(list.ty().name(), "bulletList");
        assert_eq!(list.child_count(), 1);
        let text = list.child(0).child(0).child(0);
        assert_eq!(text.text_content(), halves.concat());
        assert_eq!(text.marks().len(), 1);
        assert_eq!(text.marks()[0].ty.name(), mark);

        select_byte(&source, &gate, at);
        key(&gate, "Enter", false);
        assert_eq!(identity(&source).bytes, expected.as_bytes());

        let edited = gate.session().state();
        let list = edited.doc().child(0);
        assert_eq!(list.ty().name(), "bulletList");
        assert_eq!(list.child_count(), 2);
        for (i, half) in halves.into_iter().enumerate() {
            let item = list.child(i);
            assert_eq!(item.child_count(), 1);
            let paragraph = item.child(0);
            assert_eq!(paragraph.child_count(), 1);
            let text = paragraph.child(0);
            assert_eq!(text.text_content(), half);
            assert_eq!(text.marks().len(), 1);
            assert_eq!(text.marks()[0].ty.name(), mark);
        }
        assert_eq!(edited.doc().child(1), initial.doc().child(1));
        source_roundtrip(&source, &gate, &original, expected);
    });
}

fn ordered_item_join_roundtrip(
    raw: &str,
    at: usize,
    expected: &str,
    runs: &[(&str, Option<&str>)],
) {
    runtime(|| {
        let (source, gate) = fixture(raw);
        let original = identity(&source);
        assert_eq!(original.bytes, raw.as_bytes());
        assert_eq!(history(&source), (0, 0));
        let initial = gate.session().state();
        let original_list = initial.doc().child(0);
        assert_eq!(original_list.ty().name(), "orderedList");
        select_byte(&source, &gate, at);
        let caret = gate.session().state().selection().from();

        key(&gate, "Delete", false);
        let edited = gate.session().state();
        let list = edited.doc().child(0);
        assert_eq!(edited.selection().from(), caret);
        assert!(edited.selection().empty());
        assert_eq!(list.child_count(), original_list.child_count() - 1);
        assert_eq!(list.attrs(), original_list.attrs());
        let paragraph = list.child(0).child(0);
        assert_eq!(paragraph.child_count(), runs.len());
        for (text, &(value, mark)) in paragraph.content().children().iter().zip(runs) {
            assert_eq!(text.text(), Some(value));
            assert_eq!(text.marks().len(), usize::from(mark.is_some()));
            assert_eq!(text.marks().first().map(|mark| mark.ty.name()), mark);
        }
        for i in 1..list.child_count() {
            assert_eq!(list.child(i), original_list.child(i + 1));
        }
        for i in 1..edited.doc().child_count() {
            assert_eq!(edited.doc().child(i), initial.doc().child(i));
        }
        source_roundtrip(&source, &gate, &original, expected);
        assert_eq!(
            gate.session().state().doc().to_json(),
            edited.doc().to_json()
        );
    });
}

#[test]
fn list_structural_delete_joins_ordered_items_with_adjacent_code_spans() {
    ordered_item_join_roundtrip("7) `a`\n8) `b`", 5, "7) `ab`", &[("ab", Some("code"))]);
}

#[test]
fn list_structural_delete_keeps_authored_long_code_fences_and_neighbor_bytes() {
    ordered_item_join_roundtrip(
        "7) ``a`x``\n8) ``b`y``\n9) __untouched__\n\nTail &amp;",
        8,
        "7) ``a`xb`y``\n9) __untouched__\n\nTail &amp;",
        &[("a`xb`y", Some("code"))],
    );
}

#[test]
fn list_structural_delete_keeps_plain_ordered_join_and_other_marks() {
    ordered_item_join_roundtrip(
        "7) aa\n8) bb\n9) __untouched__\n\nTail &amp;",
        5,
        "7) aabb\n9) __untouched__\n\nTail &amp;",
        &[("aabb", None)],
    );
    ordered_item_join_roundtrip(
        "7) `a`\n8) **b**",
        5,
        "7) `a`**b**",
        &[("a", Some("code")), ("b", Some("bold"))],
    );
}

#[test]
fn list_structural_enter_inside_bold_preserves_underline_markers_and_tail_bytes() {
    marked_item_split_roundtrip(
        "- __bold__\n\nTail &amp;\n",
        6,
        "- __bo__\n- __ld__\n\nTail &amp;\n",
        "bold",
        ["bo", "ld"],
    );
}

#[test]
fn list_structural_enter_inside_italic_preserves_asterisk_and_marker_padding() {
    marked_item_split_roundtrip(
        "*   _pina_\n\nTail &amp;\n",
        7,
        "*   _pi_\n*   _na_\n\nTail &amp;\n",
        "italic",
        ["pi", "na"],
    );
}

fn continuation_split_roundtrip(original: &str, expected: &str, neighbor_paragraphs: usize) {
    runtime(|| {
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("texzi-list-split-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("续行.md");
        fs::write(&path, original).unwrap();
        let io = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let source = NativeView::open_file(&path).unwrap();
        let before = identity(&source);
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let initial = gate.session().state();
        let neighbor = initial.doc().child(0).child(1);
        assert_eq!(neighbor.child_count(), neighbor_paragraphs);
        assert!(
            neighbor
                .content()
                .children()
                .iter()
                .all(|node| node.ty().name() == "paragraph")
        );
        let canonical = source.snapshot().unwrap().rope.to_string();
        select_byte(
            &source,
            &gate,
            canonical.find("continuation").unwrap() + "conti".len(),
        );
        key(&gate, "Enter", false);
        let edited = gate.session().state();
        let list = edited.doc().child(0);
        assert_eq!(list.child_count(), 3);
        assert_eq!(list.child(1).text_content(), "nuation");
        assert_eq!(list.child(2), neighbor);
        assert_eq!(edited.doc().child(1), initial.doc().child(1));
        assert_eq!(history(&source), (1, 0));
        assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
        io.block_on(source.save_file(path.clone(), true, false))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), expected.as_bytes());

        let reopen = || {
            let reopened = NativeView::open_file(&path).unwrap();
            let gate = ModeGate::new(reopened.clone(), reopened.sibling().unwrap());
            gate.to_rich();
            assert!(gate.rich_mode.get(), "{}", gate.status.get());
            gate.session().state().doc().to_json()
        };
        assert_eq!(reopen(), edited.doc().to_json());

        gate.to_source();
        gate.source_mounted();
        gate.shell_history(true).unwrap();
        assert_eq!(identity(&source), before);
        assert_eq!(history(&source), (0, 1));
        io.block_on(source.save_file(path.clone(), true, false))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
        assert_eq!(reopen(), initial.doc().to_json());
        fs::remove_file(&path).unwrap();
        fs::remove_dir(dir).unwrap();
    });
}

#[test]
fn list_structural_continuation_enter_preserves_neighbor_bytes_on_save_undo_and_reopen() {
    continuation_split_roundtrip(
        "\u{feff}- first\r\n  continuation\n- keep\r\n\r\n<custom>KEEP</custom>\n",
        "\u{feff}- first\r\n  conti\r\n- nuation\n- keep\r\n\r\n<custom>KEEP</custom>\n",
        1,
    );
}

#[test]
fn list_structural_continuation_enter_preserves_two_paragraph_neighbor() {
    continuation_split_roundtrip(
        "\u{feff}- first\r\n  continuation\n- keep\r\n\r\n  second paragraph\n\r\n<custom>KEEP</custom>\n",
        "\u{feff}- first\r\n  conti\r\n- nuation\n- keep\r\n\r\n  second paragraph\n\r\n<custom>KEEP</custom>\n",
        2,
    );
}

#[test]
fn list_structural_nested_ordered_enter_preserves_starts_delimiter_and_mixed_eols() {
    runtime(|| {
        // runtime06: `7) root\n   4) alpha甲\n   5) spare` is one
        // continuing paragraph, not the intended nested ordered list.
        // A non-1 ordered marker cannot interrupt the parent's paragraph.
        // The blank line makes this an actual nested list starting at four.
        let raw = "7) root\r\n\r\n   4) alpha甲\n   5) spare\r\n\r\n<custom>KEEP</custom>\n";
        let expected = raw.replacen("alpha", "alpha\r\n   5) ", 1);
        let (source, gate) = fixture(raw);
        let original = identity(&source);
        let initial = gate.session().state();
        let initial_nested = initial.doc().child(0).child(0).child(1);
        assert_eq!(initial_nested.ty().name(), "orderedList");
        assert_eq!(
            initial_nested.attrs().get("start"),
            Some(&serde_json::json!(4))
        );
        assert_eq!(initial_nested.child_count(), 2);
        let canonical = source.snapshot().unwrap().rope.to_string();
        select_byte(&source, &gate, canonical.find("alpha").unwrap() + 5);
        key(&gate, "Enter", false);
        let state = gate.session().state();
        let list = state.doc().child(0);
        assert_eq!(list.ty().name(), "orderedList");
        assert_eq!(list.attrs().get("start"), Some(&serde_json::json!(7)));
        let nested = list.child(0).child(1);
        assert_eq!(nested.attrs().get("start"), Some(&serde_json::json!(4)));
        assert_eq!(nested.child_count(), 3);
        source_roundtrip(&source, &gate, &original, &expected);
    });
}

#[test]
fn list_structural_task_enter_keeps_original_checked_spelling_and_resets_new_item() {
    runtime(|| {
        let raw = "* [X] alpha甲\r\n* [ ] spare\n\n<custom>KEEP</custom>\r\n";
        let expected = raw.replacen("alpha", "alpha\r\n* [ ] ", 1);
        let (source, gate) = fixture(raw);
        let original = identity(&source);
        select_byte(&source, &gate, "* [X] alpha".len());
        key(&gate, "Enter", false);
        let state = gate.session().state();
        let list = state.doc().child(0);
        assert_eq!(list.ty().name(), "taskList");
        assert_eq!(list.child_count(), 3);
        assert_eq!(
            list.child(0).attrs().get("checked"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(
            list.child(1).attrs().get("checked"),
            Some(&serde_json::json!(false))
        );
        source_roundtrip(&source, &gate, &original, &expected);
    });
}

#[test]
fn task_gui_done_end_enter_types_and_deletes_back_to_empty_with_source_step_history() {
    runtime(|| {
        // Exact round-lists-06 GUI failure: End on `done`, then Enter.
        // A middle split with nonempty right text does not cover empty GFM tasks.
        let raw = "- [x] done\n";
        let after_enter = "- [x] done\n- [ ] \n";
        let after_text = "- [x] done\n- [ ] next\n";
        let (source, gate) = fixture(raw);
        let original = identity(&source);
        select_byte(&source, &gate, 10);
        key(&gate, "Enter", false);
        assert_eq!(identity(&source).bytes, after_enter.as_bytes());
        let entered = identity(&source);
        let session = gate.session();
        let state = session.state();
        let list = state.doc().child(0);
        assert_eq!(list.ty().name(), "taskList");
        assert_eq!(list.child_count(), 2);
        assert_eq!(
            list.child(0).attrs().get("checked"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(
            list.child(1).attrs().get("checked"),
            Some(&serde_json::json!(false))
        );
        assert_eq!(list.child(1).child(0).content().size(), 0);
        let p =
            Projection::parse(state.schema(), source.snapshot().unwrap().rope.to_string()).unwrap();
        assert_eq!(
            p.rich_position(6),
            Some(3),
            "existing done leaf keeps its source map"
        );
        assert_eq!(p.rich_position(10), Some(7));
        assert_eq!(p.source_position(state.selection().anchor()), Some(17));
        assert_eq!(p.rich_position(17), Some(state.selection().anchor()));
        let mut tr = state.tr();
        tr.insert_text("next", None, None);
        session.dispatch(tr).unwrap();
        assert!(gate.status.get().is_empty(), "{}", gate.status.get());
        assert_eq!(identity(&source).bytes, after_text.as_bytes());
        let typed = identity(&source);
        let state = session.state();
        let p =
            Projection::parse(state.schema(), source.snapshot().unwrap().rope.to_string()).unwrap();
        let start = p.rich_position(17).unwrap();
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), start, Some(start + 4)));
        session.dispatch(tr).unwrap();
        key(&gate, "Backspace", false);
        assert_eq!(identity(&source).bytes, after_enter.as_bytes());
        let cleared = identity(&source);
        assert_eq!(history(&source), (3, 0));
        source.inspect(|store, id| {
            let s = store.snapshot(store.view(id).unwrap().doc).unwrap();
            let retained: Vec<_> = s
                .body
                .origins()
                .into_iter()
                .filter_map(|(_, origin)| origin)
                .flat_map(|origin| origin.source.as_bytes()[origin.raw].to_vec())
                .collect();
            assert_eq!(
                retained,
                raw.as_bytes(),
                "every original byte and terminal LF keeps its provenance"
            );
        });
        gate.to_source();
        assert!(!gate.rich_mode.get(), "{}", gate.status.get());
        gate.source_mounted();
        for (undo, expected, depth) in [
            (true, &typed, (2, 1)),
            (true, &entered, (1, 2)),
            (true, &original, (0, 3)),
            (false, &entered, (1, 2)),
            (false, &typed, (2, 1)),
            (false, &cleared, (3, 0)),
        ] {
            gate.shell_history(undo).unwrap();
            assert_eq!(
                &identity(&source),
                expected,
                "Source history restores bytes/token/EOL origins"
            );
            assert_eq!(history(&source), depth);
        }
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        assert_eq!(
            gate.session()
                .state()
                .doc()
                .child(0)
                .child(1)
                .child(0)
                .content()
                .size(),
            0
        );
    });
}

#[test]
fn task_empty_import_is_mapped_but_escaped_checkbox_and_real_placeholder_text_stay_literal() {
    runtime(|| {
        for (raw, list_kind, text) in [
            ("- [ ] \n", "taskList", ""),
            ("- \\[ \\]\n", "bulletList", "[ ]"),
            ("- [x] \u{e000}\n- [ ] \n", "taskList", "\u{e000}"),
        ] {
            let source = NativeView::fixture(raw);
            let original = identity(&source);
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            gate.to_rich();
            assert!(gate.rich_mode.get(), "{raw:?}: {}", gate.status.get());
            let state = gate.session().state();
            assert_eq!(state.doc().child(0).ty().name(), list_kind);
            assert_eq!(state.doc().child(0).text_content(), text);
            if raw == "- [ ] \n" {
                let p =
                    Projection::parse(state.schema(), source.snapshot().unwrap().rope.to_string())
                        .unwrap();
                assert_eq!(p.rich_position(6), Some(3));
                assert_eq!(p.source_position(3), Some(6));
            }
            assert_eq!(identity(&source), original);
            assert_eq!(history(&source), (0, 0));
            gate.to_source();
            assert!(!gate.rich_mode.get(), "{}", gate.status.get());
            gate.source_mounted();
            assert_eq!(identity(&source), original);
        }
        for (raw, literal, needle) in [
            ("- [ ] \n- normal\n", true, "normal"),
            // A box alone in a quote inside an item is an empty task there too.
            ("- outer\n  > - [ ] \n", false, "outer"),
        ] {
            let (source, gate) = fixture(raw);
            let original = identity(&source);
            let state = gate.session().state();
            let canonical = source.snapshot().unwrap().rope.to_string();
            let p = Projection::parse(state.schema(), canonical.clone()).unwrap();
            assert!(!p.blocks[0].opaque);
            assert!(state.doc().text_content().contains(needle));
            assert_eq!(state.doc().text_content().contains("[ ]"), literal);
            assert!(!state.doc().text_content().contains('\u{e000}'));
            let byte = canonical.find(needle).unwrap();
            let pos = p
                .rich_position(byte)
                .expect("existing ordinary/raw leaf keeps its map");
            assert_eq!(p.source_position(pos), Some(byte));
            assert!(gate.raw_blocks().is_empty());
            assert_eq!(identity(&source), original);
            assert_eq!(history(&source), (0, 0));
        }
    });
}

#[test]
fn list_structural_bullet_tab_and_shift_tab_keep_marker_body_and_opaque_neighbor() {
    runtime(|| {
        for (raw, expected, shift) in [
            (
                "+ first\r\n+ second甲\n\n<custom>KEEP</custom>\r\n",
                "+ first\r\n  + second甲\n\n<custom>KEEP</custom>\r\n",
                false,
            ),
            (
                "+ first\r\n  + second甲\n\n<custom>KEEP</custom>\r\n",
                "+ first\r\n+ second甲\n\n<custom>KEEP</custom>\r\n",
                true,
            ),
        ] {
            let (source, gate) = fixture(raw);
            let original = identity(&source);
            let canonical = source.snapshot().unwrap().rope.to_string();
            select_byte(&source, &gate, canonical.find("second").unwrap() + 6);
            key(&gate, "Tab", shift);
            source_roundtrip(&source, &gate, &original, expected);
        }
    });
}

#[test]
fn list_structural_empty_item_enter_exits_top_level_and_lifts_nested_item() {
    runtime(|| {
        // runtime06's `+ first\n  + ` has an empty marker interrupting
        // a paragraph, so it is not a nested empty item. A preceding child
        // establishes the nested list before its final empty item.
        for (raw, caret, expected) in [
            ("+ first\r\n+ \n", "+ first\n+ ".len(), "+ first\r\n\n"),
            (
                "+ first\r\n  + child\n  + \n",
                "+ first\n  + child\n  + ".len(),
                "+ first\r\n  + child\n+ \n",
            ),
            ("7) first\r\n8) \n", "7) first\n8) ".len(), "7) first\r\n\n"),
        ] {
            eprintln!("empty-list Enter fixture: {raw:?}");
            let (source, gate) = fixture(raw);
            let original = identity(&source);
            let initial = gate.session().state();
            let list = if raw.contains("child") {
                let nested = initial.doc().child(0).child(0).child(1);
                assert_eq!(nested.ty().name(), "bulletList");
                nested
            } else {
                initial.doc().child(0)
            };
            assert_eq!(list.child_count(), 2);
            assert_eq!(list.child(1).child(0).content().size(), 0);
            select_byte(&source, &gate, caret);
            key(&gate, "Enter", false);
            source_roundtrip(&source, &gate, &original, expected);
        }
    });
}

#[test]
fn quiet_task_indent_keeps_checked_neighbor_and_mixed_line_endings() {
    runtime(|| {
        let (source, gate) = fixture("* [x] first\r\n* [ ] second\n");
        let canonical = source.snapshot().unwrap().rope.to_string();
        select_byte(&source, &gate, canonical.find("second").unwrap() + 3);
        let before = identity(&source);
        key(&gate, "Tab", false);
        source_roundtrip(&source, &gate, &before, "* [x] first\r\n  * [ ] second\n");
    });
}

#[test]
fn list_terminal_trivia_keeps_imported_empty_items_and_mode_switches_byte_exact() {
    runtime(|| {
        for (raw, blocks, items, empty_tail) in [
            ("+ first\n", 1, 1, false),
            ("+ first\r\n", 1, 1, false),
            ("+ first\r\n+ \n", 1, 2, false),
            ("+ first\r\n\n", 2, 1, true),
            ("+ first\r\n+ second\n\nend\r\n", 2, 2, false),
        ] {
            let source = NativeView::fixture(raw);
            let original = identity(&source);
            let revision = source.snapshot().unwrap().revision;
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            for _ in 0..2 {
                gate.to_rich();
                assert!(gate.rich_mode.get(), "{raw:?}: {}", gate.status.get());
                let state = gate.session().state();
                assert_eq!(state.doc().child_count(), blocks, "{raw:?}");
                assert_eq!(state.doc().child(0).ty().name(), "bulletList");
                assert_eq!(state.doc().child(0).child_count(), items);
                if items == 2 && !raw.contains("second") {
                    assert_eq!(state.doc().child(0).child(1).child(0).content().size(), 0);
                }
                if empty_tail {
                    assert_eq!(state.doc().child(1).ty().name(), "paragraph");
                    assert_eq!(state.doc().child(1).content().size(), 0);
                }
                assert_eq!(identity(&source), original);
                assert_eq!(source.snapshot().unwrap().revision, revision);
                assert_eq!(history(&source), (0, 0));
                assert!(!source.inspect(|s, id| s.dirty(s.view(id).unwrap().doc).unwrap()));
                gate.to_source();
                assert!(!gate.rich_mode.get(), "{}", gate.status.get());
                gate.source_mounted();
                assert_eq!(identity(&source), original);
            }
        }
    });
}
