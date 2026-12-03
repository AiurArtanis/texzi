use crate::{editor_owner::NativeView, rich_owner::ModeGate, rich_projection::Projection};
use nsh_base::{
    editor::ExternalDocument,
    rich_editor::state::{KeyEvent, TextSelection},
};
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

fn backspace_and_save(middle: &str, neighbor: &str) {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let io = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let salt = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("texzi-cross-mark-{}-{salt}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("mixed.md");
    let tail =
        "\r\n\r\nNeighbor &amp; [x](target.txt \"keep\")\n\n[other]: target.txt 'original'\n";
    let original = format!("\u{feff}**ab** {middle} cd{neighbor}{tail}");
    let expected = format!("\u{feff}**a**d{neighbor}{tail}");
    fs::write(&path, original.as_bytes()).unwrap();
    let source = NativeView::open_file(&path).unwrap();
    let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
    gate.to_rich();
    assert!(gate.rich_mode.get(), "{}", gate.status.get());
    let session = gate.session();
    let before = session.state();
    let raw = source.snapshot().unwrap().rope.to_string();
    let p = Projection::parse(before.schema(), raw.clone()).unwrap();
    let left = p.rich_position(raw.find("ab").unwrap() + 1).unwrap();
    let right = p.rich_position(raw.find("cd").unwrap() + 1).unwrap();
    let mut selection = before.tr();
    selection.set_selection(TextSelection::create(before.doc(), left, Some(right)));
    session.dispatch(selection).unwrap();
    let selected = session.state();
    assert!(selected.plugins().iter().any(|plugin| {
        plugin.handle_key_down(&selected, &KeyEvent::new("Backspace"), &mut |tr| {
            session.dispatch(tr).unwrap();
        })
    }));
    let edited = session.state();
    io.block_on(source.save_file(path.clone(), true, false))
        .unwrap();
    let disk = fs::read(&path).unwrap();
    let receipt = |stage: &str, bytes: &[u8]| {
        eprintln!(
            "CROSS_MARK {}",
            serde_json::json!({
                "stage":stage, "middle":middle, "neighbor":neighbor,
                "status":gate.status.get(), "disk":std::str::from_utf8(bytes).unwrap()
            })
        );
    };
    receipt("saved", &disk);
    assert_eq!(disk, expected.as_bytes(), "{}", gate.status.get());
    assert!(gate.status.get().is_empty(), "{}", gate.status.get());
    assert!(edited.doc().child(0).text_content().starts_with("ad"));
    let reopen = NativeView::open_file(&path).unwrap();
    let rebuilt =
        Projection::parse(edited.schema(), reopen.snapshot().unwrap().rope.to_string()).unwrap();
    assert_eq!(&rebuilt.doc, edited.doc());
    gate.shell_history(true).unwrap();
    io.block_on(source.save_file(path.clone(), true, false))
        .unwrap();
    let restored = fs::read(&path).unwrap();
    receipt("undo-saved", &restored);
    assert_eq!(restored, original.as_bytes());
    assert_eq!(session.state().doc(), before.doc());
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn backspace_over_a_complete_code_span_preserves_surviving_mark_and_disk_history() {
    backspace_and_save("\x60x\x60", "");
}

#[test]
fn backspace_over_a_complete_link_removes_its_destination_and_restores_it_on_undo() {
    backspace_and_save("[x](target.txt)", "");
}

#[test]
fn deleting_a_reference_label_preserves_the_definition_and_its_other_uses() {
    backspace_and_save("[x][other]", " keep [second][other]");
}

#[test]
fn unselected_link_and_entity_in_the_same_paragraph_keep_their_spelling() {
    backspace_and_save("[x](target.txt)", " [x](<target.txt> 'Keep') &amp;amp;");
}

#[test]
fn a_selection_inside_a_two_character_entity_has_no_lossless_source_boundary() {
    use nsh_base::rich_editor::state::{EditorState, EditorStateConfig};
    let manager = crate::rich_projection::manager();
    let raw = "**a&fjlig;** [x](target.txt) cd\n\nkeep [x](target.txt)";
    let p = Projection::parse(manager.schema(), raw.to_owned()).unwrap();
    let state =
        EditorState::create(EditorStateConfig::new(manager.schema().clone()).doc(p.doc.clone()))
            .unwrap();
    assert_eq!(p.doc.child(0).text_content(), "afj x cd");
    let from = p.rich_position(raw.find("&fjlig;").unwrap()).unwrap() + 1;
    let to = p.rich_position(raw.find("cd").unwrap() + 1).unwrap();
    let mut tr = state.tr();
    tr.delete(from, to).unwrap();
    let (next, applied) = state.apply_transaction(tr).unwrap();
    assert!(p.transaction_edits(next.doc(), &applied).is_err());
    assert_eq!(p.source, raw);
}
