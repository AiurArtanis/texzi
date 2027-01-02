use super::{FULL_PARSE_COUNT, Projection, local_parse::FOLLOWED};
use crate::{editor_owner::NativeView, rich_owner::ModeGate, table_controls::cell_position};
use nsh_base::{
    editor::{ExternalDocument, ExternalEditKind, ExternalSelections},
    rich_editor::state::{KeyEvent, TextSelection},
};

const DRAFT: &str = concat!(
    "\u{feff}[Front][REF] start\r\n\r\n",
    "+ one\n+ two\n\n",
    "| A | B | C |\r\n| :---- | --- | ---: |\n| [Cell][ref] |  | rest |\r\n\r\n",
    "[ref]: <./guide.md> 'kept'\n\n",
    "Far [Back][Ref] sentinel\r\n",
);

fn verify(source: &NativeView, gate: &ModeGate, disk: &str, url: &str, nested: bool) {
    assert_eq!(source.current_body().unwrap().to_utf8(), disk.as_bytes());
    let logical = disk.strip_prefix('\u{feff}').unwrap().replace("\r\n", "\n");
    let revision = source.snapshot().unwrap().revision;
    let state = gate.session().state();
    let full = Projection::parse(state.schema(), logical.clone()).unwrap();
    gate.with_visible_projection(revision, |p| {
        assert_eq!(p.source, logical);
        assert_eq!(state.doc(), &p.doc);
        assert_eq!(p.doc, full.doc);
        assert_eq!(p.blocks.len(), full.blocks.len());
        for (live, rebuilt) in p.blocks.iter().zip(&full.blocks) {
            assert_eq!(live.source, rebuilt.source);
            assert_eq!(live.opaque, rebuilt.opaque);
        }

        let mut linked = Vec::new();
        state.doc().descendants(&mut |node, _, _, _| {
            if let Some(label @ ("Front" | "Cell" | "Back")) = node.text() {
                let mark = node.marks().iter().find(|m| m.ty.name() == "link").unwrap();
                assert_eq!(mark.attrs["href"].as_str(), Some(url));
                assert_eq!(mark.attrs["title"].as_str(), Some("kept"));
                linked.push(label.to_owned());
            }
            true
        });
        assert_eq!(linked, ["Front", "Cell", "Back"]);

        let list = state.doc().child(1);
        assert_eq!(list.ty().name(), "bulletList");
        if nested {
            assert_eq!(list.child_count(), 1);
            let sublist = list.child(0).child(1);
            assert_eq!(sublist.ty().name(), "bulletList");
            assert_eq!(sublist.child(0).text_content(), "two");
        } else {
            assert_eq!(list.child_count(), 2);
            assert_eq!(list.child(1).text_content(), "two");
        }
        let empty_byte = logical.find("|  | rest").unwrap() + 2;
        let empty_pos = cell_position(state.doc(), 2, 1, 1).unwrap();
        assert_eq!(p.rich_position(empty_byte), Some(empty_pos));
        for byte in [empty_byte, logical.find("sentinel").unwrap() + 3] {
            let pos = full.rich_position(byte).unwrap();
            assert_eq!(p.rich_position(byte), Some(pos));
            assert_eq!(p.source_position(pos), Some(byte));
        }
    })
    .expect("the visible projection must correspond to the accepted Store revision");
}

#[test]
fn source_definition_edit_and_rich_list_indent_invalidate_their_dependents() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let source = NativeView::fixture(DRAFT);
    let writer = source.sibling_source().unwrap();
    let rich = source.sibling().unwrap();
    let gate = ModeGate::new(source.clone(), rich.clone());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    verify(&source, &gate, DRAFT, "./guide.md", false);

    // An ordinary one-byte insertion between ASCII letters changes a
    // definition, which must update marks even *before* the source edit.
    let before = writer.snapshot().unwrap();
    let at = before.rope.to_string().find("guide.md").unwrap() + 3;
    let update = writer
        .edit(
            before.revision,
            before.view_epoch,
            vec![(at..at, "X".into())],
            ExternalSelections {
                primary: 0,
                ranges: vec![(at + 1, at + 1)],
            },
            ExternalEditKind::Typing,
        )
        .unwrap();
    writer.notify();
    let revision = update.snapshot.revision;
    assert_eq!(revision, before.revision + 1);
    assert_eq!(rich.following_offset(before.revision, revision), None);
    assert!(
        gate.with_visible_projection(before.revision, |_| ())
            .is_none()
    );
    let updated = DRAFT.replacen("guide.md", "guiXde.md", 1);
    verify(&source, &gate, &updated, "./guiXde.md", false);

    // Use the actual list keymap. Count only the command, which goes through
    // parse_live; the sibling's parse_with_literal_notes above is not counted
    // by FULL_PARSE_COUNT. Neither independent reconstruction is in this span.
    // Reading only the changed blocks again validates the command as well.
    let session = gate.session();
    let state = session.state();
    let caret = gate
        .with_visible_projection(revision, |p| {
            p.rich_position(p.source.find("+ two").unwrap() + 4)
                .unwrap()
        })
        .unwrap();
    let mut select = state.tr();
    select.set_selection(TextSelection::create(state.doc(), caret, None));
    session.dispatch(select).unwrap();
    let state = session.state();
    let count = || FULL_PARSE_COUNT.get() + FOLLOWED.get().0;
    let count_before = count();
    assert!(state.plugins().iter().any(|plugin| {
        plugin.handle_key_down(&state, &KeyEvent::new("Tab"), &mut |tr| {
            session.dispatch(tr).unwrap()
        })
    }));
    let list_parses = count() - count_before;
    assert!(
        list_parses > 0,
        "list indentation must validate its structural projection"
    );
    assert!(gate.status.get().is_empty(), "{}", gate.status.get());
    let indented = updated.replacen("+ two", "  + two", 1);
    verify(&source, &gate, &indented, "./guiXde.md", true);
    eprintln!(
        "DEPENDENCY_WORK source_definition_edits=1 updated_reference_marks=3 list_tab_commands=1 list_parse_calls={list_parses}"
    );

    gate.shell_history(true).unwrap();
    verify(&source, &gate, &updated, "./guiXde.md", false);
    writer.undo_redo(true).unwrap();
    verify(&source, &gate, DRAFT, "./guide.md", false);
}
