use super::*;
use nsh_base::rich_editor::state::KeyEvent;
use std::fs;

mod authored_tail;

// open_file records the BOM in the file format, outside the UTF-8 body.
fn encoded_file(source: &NativeView) -> Vec<u8> {
    source.inspect(|store, view| {
        let snapshot = store.snapshot(store.view(view).unwrap().doc).unwrap();
        let format = snapshot.body.profile.file_format.unwrap();
        assert!(format.bom);
        texzi_document::files::encode_body(&snapshot.body, format).unwrap()
    })
}

fn shift_enter(owner: &RichOwner) {
    let state = owner.session.state();
    let mut event = KeyEvent::new("Enter");
    event.shift = true;
    assert!(state.plugins().iter().any(|p| {
        p.handle_key_down(&state, &event, &mut |tr| {
            owner.session.dispatch(tr).unwrap()
        })
    }));
    assert!(owner.status.get().is_empty(), "{}", owner.status.get());
}

fn check_line(owner: &RichOwner, byte: usize) {
    let state = owner.session.state();
    let p = owner.projection.borrow();
    assert_eq!(state.doc(), &p.doc);
    assert!(p.pending_break.is_some());
    let paragraph = state.doc().child(0);
    assert_eq!(paragraph.child_count(), 2);
    assert_eq!(paragraph.child(0).text(), Some("AB"));
    assert_eq!(paragraph.child(1).ty().name(), "hardBreak");
    assert_eq!(p.source_position(3), Some(2));
    assert_eq!(p.rich_position(2), Some(3));
    assert_eq!(p.source_position(4), Some(byte));
    assert_eq!(p.rich_position(byte), Some(4));
}

#[test]
fn saved_pending_line_continues_in_one_store_and_cold_reads_never_guess() {
    run(|| {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("texzi-break-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for (i, (body, marker, tail, switch)) in [
            ("AB", "  ", "", false),
            ("AB", "  ", "\n", true),
            ("AB", "  ", "\r\n\r\n", true),
            ("AB", "  ", "\n\nTail __keep__ &amp;\n", false),
            ("AB\\\r\nCD", "\\", "", false),
            ("AB  \nCD", "  ", "", true),
            ("AB\\\r\nCD", "\\", "\r\n\r\nTail __keep__ &amp;\n", true),
        ]
        .into_iter()
        .enumerate()
        {
            let file = dir.join(format!("{i}.md"));
            let before = format!("\u{feff}{body}{tail}");
            let eol = if body.contains('\r')
                || tail.starts_with('\r')
                || (tail.is_empty() && body == "AB")
            {
                "\r\n"
            } else {
                "\n"
            };
            let edge = format!("\u{feff}AB{marker}{eol}");
            let pending = format!("{edge}{tail}");
            let complete = format!("{edge}甲D{tail}");
            fs::write(&file, &before).unwrap();
            let source = NativeView::open_file(&file).unwrap();
            let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
            gate.to_rich();
            let owner = gate.active.borrow().clone().unwrap();
            if body == "AB" {
                select(&owner, 3);
                shift_enter(&owner);
            } else {
                let state = owner.session.state();
                let mut sel = state.tr();
                sel.set_selection(TextSelection::create(state.doc(), 6, Some(4)));
                owner.session.dispatch(sel).unwrap();
                key(&owner, "Delete");
            }
            let end = 2 + marker.len() + 1;
            check_line(&owner, end);
            assert_eq!(owner.session.state().selection().head(), 4);
            assert_eq!(md08_depth(&source), (1, 0));
            assert_eq!(encoded_file(&source), pending.as_bytes());
            rt.block_on(source.save_file(file.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read(&file).unwrap(), pending.as_bytes());
            let cold = NativeView::open_file(&file).unwrap();
            let reader = RichOwner::new(cold.sibling().unwrap(), signal(String::new())).unwrap();
            assert!(reader.projection.borrow().pending_break.is_none());
            let doc = reader.session.state();
            assert_eq!(doc.doc().child(0).child_count(), 1);
            assert_eq!(
                doc.doc().child(0).child(0).text(),
                Some(if marker == "\\" { "AB\\" } else { "AB" })
            );
            let peer = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            check_line(&peer, end);
            drop(owner);
            if switch {
                gate.to_source();
                gate.source_mounted();
                assert_eq!(source.snapshot().unwrap().selections.ranges, [(end, end)]);
                gate.to_rich();
            }
            let owner = gate.active.borrow().clone().unwrap();
            check_line(&owner, end);
            assert_eq!(owner.session.state().selection().head(), 4);
            assert_eq!(encoded_file(&source), pending.as_bytes());
            type_text(&owner, "甲D");
            assert_eq!(encoded_file(&source), complete.as_bytes());
            assert_eq!(md08_depth(&source), (2, 0));
            assert!(owner.projection.borrow().pending_break.is_none());
            assert_eq!(
                peer.session.state().doc().to_json(),
                owner.session.state().doc().to_json()
            );
            rt.block_on(source.save_file(file.clone(), true, false))
                .unwrap();
            assert_eq!(fs::read(&file).unwrap(), complete.as_bytes());
            let fresh = NativeView::open_file(&file).unwrap();
            assert_eq!(encoded_file(&fresh), complete.as_bytes());
            let clean = Projection::parse(
                owner.session.state().schema(),
                fresh.snapshot().unwrap().rope.to_string(),
            )
            .unwrap();
            assert_eq!(&clean.doc, owner.session.state().doc());
            assert_eq!(clean.doc.child(0).child(1).ty().name(), "hardBreak");
            owner.history(true);
            check_line(&owner, end);
            assert_eq!(encoded_file(&source), pending.as_bytes());
            assert_eq!(owner.session.state().selection().head(), 4);
            owner.history(true);
            assert_eq!(encoded_file(&source), before.as_bytes());
            assert!(owner.projection.borrow().pending_break.is_none());
            if body != "AB" {
                let initial = owner.session.state();
                assert_eq!(
                    (initial.selection().anchor(), initial.selection().head()),
                    (6, 4)
                );
            }
            owner.history(false);
            check_line(&owner, end);
            owner.history(false);
            assert_eq!(&clean.doc, owner.session.state().doc());
            assert_eq!(encoded_file(&source), complete.as_bytes());
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    });
}

#[test]
fn explicit_backspace_removes_only_its_own_newline_and_old_paths_stay_literal() {
    run(|| {
        for raw in ["C:\\Docs\\\r\n", "AB  \n", "AB\\\n", "AB  \n\n"] {
            let source = NativeView::fixture(raw);
            let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
            assert!(owner.projection.borrow().pending_break.is_none());
            let first = owner.session.state().doc().child(0).text_content();
            assert_eq!(first, raw.trim_end());
            select(&owner, 2);
            type_text(&owner, "q");
            assert_eq!(
                bytes(&source),
                format!("{}q{}", &raw[..1], &raw[1..]).as_bytes()
            );
            owner.history(true);
            assert_eq!(bytes(&source), raw.as_bytes());
            assert!(owner.projection.borrow().pending_break.is_none());
        }
    });

    // Collapsed Backspace goes through the mounted view's delete_by_key
    // fallback after plugins decline it. Check both history directions live.
    let case = serde_json::json!({
        "id": "terminal-break-backspace", "source": "AB|\n", "bom": true,
        "steps": [
            {"key":"shift+enter", "raw":"AB  \n\n", "selection":[4,4], "ownUndo":true},
            {"key":"backspace", "raw":"AB\n", "selection":[3,3], "ownUndo":true, "save":true},
            {"undo":true, "raw":"AB  \n\n", "selection":[4,4]},
            {"undo":false, "raw":"AB\n", "selection":[3,3]},
            {"undo":true, "raw":"AB  \n\n", "selection":[4,4]},
            {"undo":true, "raw":"AB\n", "selection":[3,3]}
        ],
        "final":"AB\n"
    });
    for eol in ["\n", "\r\n"] {
        crate::quiet_input_tests::run_observed_case(
            &case,
            eol,
            nsh_core::platform::Os::Windows,
            Some(|source, gate, step, _| {
                let owner = gate.active.borrow();
                let owner = owner.as_ref().unwrap();
                if matches!(step, 1 | 3 | 5) {
                    check_line(owner, 5);
                } else {
                    assert!(owner.projection.borrow().pending_break.is_none());
                }
                assert_eq!(
                    md08_depth(source),
                    [(0, 0), (1, 0), (2, 0), (1, 1), (2, 0), (1, 1), (0, 2)][step]
                );
            }),
        );
    }
}

#[test]
fn switching_focus_and_typing_two_keys_rejoins_the_standard_projection() {
    run(|| {
        let source = NativeView::fixture("AB\n\nTail __keep__ &amp;\n");
        let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
        select(&owner, 3);
        shift_enter(&owner);
        check_line(&owner, 5);
        let peer = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
        select(&peer, 1);
        select(&owner, 2);
        select(&owner, 4);
        check_line(&owner, 5);
        assert_eq!(md08_depth(&source), (1, 0));
        for (key, line) in [("C", "C"), ("D", "CD")] {
            type_text(&owner, key);
            let raw = format!("AB  \n{line}\n\nTail __keep__ &amp;\n");
            assert_eq!(bytes(&source), raw.as_bytes());
            let state = owner.session.state();
            let full = Projection::parse(state.schema(), raw).unwrap();
            assert_eq!(&full.doc, state.doc());
            assert_eq!(
                full.source_position(state.selection().head()),
                Some(5 + line.len())
            );
            assert_eq!(peer.session.state().doc().to_json(), full.doc.to_json());
        }
    });
}

#[test]
fn old_view_cannot_write_after_a_sibling_changes_the_pending_line() {
    run(|| {
        let source = NativeView::fixture("AB\n");
        let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
        select(&owner, 3);
        shift_enter(&owner);
        check_line(&owner, 5);
        let stale = owner.session.state();
        let mut late = stale.tr();
        late.insert_text("late", Some(4), Some(4));
        let before = source.snapshot().unwrap();
        source
            .edit(
                before.revision,
                before.view_epoch,
                vec![(0..2, "CD".into())],
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(2, 2)],
                },
                ExternalEditKind::Other,
            )
            .unwrap();
        let accepted = exact_body(&source);
        assert!(owner.dispatch(&owner.session, late).is_err());
        assert_eq!(exact_body(&source), accepted);
        source.notify();
        assert!(owner.projection.borrow().pending_break.is_none());
        assert_eq!(bytes(&source), b"CD  \n\n");
        source.undo_redo(true).unwrap();
        check_line(&owner, 5);
    });
}
