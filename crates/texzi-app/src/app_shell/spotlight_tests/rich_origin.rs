use super::Harness;
use crate::app_shell::Shell;
use crate::editor_owner::NativeView;
use nsh_base::{editor::ExternalDocument, rich_editor::view::RichEditorApi};
use nsh_core::prelude::*;
use std::{cell::Cell, fs, path::PathBuf, rc::Rc, time::SystemTime};

struct File(PathBuf);

impl Drop for File {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

const ORIGINAL: &str = "\u{feff}alpha &amp; beta\r\n\r\n末行\n";

pub(super) fn checked(harness: &mut Harness, run: impl FnOnce(&Rc<Shell>) + 'static) {
    // Core contains panics from component callbacks. Verify completion outside it.
    let finished = Rc::new(Cell::new(false));
    let verified = finished.clone();
    harness.with_shell(move |shell| {
        run(shell);
        verified.set(true);
    });
    assert!(finished.get(), "mounted workbench assertions completed");
}

#[test]
fn dismissing_spotlight_restores_the_rich_origin_for_the_next_edit_and_undo() {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let file = File(std::env::temp_dir().join(format!("texzi-spotlight-origin-{nonce}.md")));
    fs::write(&file.0, ORIGINAL).unwrap();
    let mut harness = Harness::new();
    assert!(harness.press("escape").consumed());
    let path = file.0.clone();
    checked(&mut harness, move |shell| {
        let source = NativeView::open_file(&path).unwrap();
        shell.add_with_mode(source, Some(path), Some(true));
    });
    checked(&mut harness, |shell| {
        let doc = shell.current().unwrap();
        let editor = doc.rich_reference.api::<RichEditorApi>().unwrap();
        editor.set_selection(3, 1);
        assert_eq!(
            doc.gate
                .selection_view()
                .snapshot()
                .unwrap()
                .selections
                .ranges,
            [(2, 0)]
        );
    });
    harness.reopen();
    checked(&mut harness, |shell| {
        let doc = shell.current().unwrap();
        // The real editor accepts a body selection before the closing panel
        // restores its origin. Both positions belong to the same revision.
        doc.rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .set_selection(5, 5);
        assert_eq!(
            doc.gate
                .selection_view()
                .snapshot()
                .unwrap()
                .selections
                .ranges,
            [(4, 4)]
        );
    });
    assert!(harness.press("escape").consumed());
    assert!(harness.state().panel.is_empty());
    let rt = harness._runtime.handle().clone();
    let path = file.0.clone();
    checked(&mut harness, move |shell| {
        let doc = shell.current().unwrap();
        let editor = doc.rich_reference.api::<RichEditorApi>().unwrap();
        let selected = editor.selection();
        let store_selection = doc.gate.selection_view().snapshot().unwrap().selections;
        assert_eq!(store_selection.ranges, [(2, 0)]);
        editor.insert_text("Q".into());
        let status = doc.gate.status.get_untracked();
        rt.block_on(doc.source.save_file(path.clone(), true, false))
            .unwrap();
        let disk = fs::read(&path).unwrap();
        let reopened = NativeView::open_file(&path).unwrap();
        eprintln!(
            "SPOTLIGHT_ORIGIN editor={}:{} store={:?} status={:?} disk={:?}",
            selected.anchor,
            selected.head,
            store_selection.ranges,
            status,
            String::from_utf8_lossy(&disk)
        );
        assert_eq!(disk, ORIGINAL.replacen("al", "Q", 1).as_bytes());
        assert_eq!(
            reopened.snapshot().unwrap().rope.to_string(),
            "Qpha &amp; beta\n\n末行\n"
        );
        assert_eq!((selected.anchor, selected.head), (3, 1));
        assert_eq!(status, "");
        assert_eq!(doc.gate.selection_view().can_history(), (true, false));
        doc.gate.shell_history(true).unwrap();
        rt.block_on(doc.source.save_file(path.clone(), true, false))
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), ORIGINAL.as_bytes());
        assert_eq!(doc.gate.selection_view().can_history(), (false, true));
    });
}

const TABLE: &str = "before\n\n| h1 | h2 |\n| --- | --- |\n| a | b |\n\nafter";

#[test]
fn returning_to_block_and_reverse_cell_selections_preserves_their_kind_and_primary_range() {
    use crate::rich_projection::table_alignment::tests::rectangle;
    use nsh_base::rich_editor::state::NodeSelection;
    for cells in [false, true] {
        let mut harness = Harness::new();
        assert!(harness.press("escape").consumed());
        checked(&mut harness, |shell| {
            shell.add_with_mode(
                NativeView::fixture(TABLE),
                Some("table.md".into()),
                Some(true),
            );
        });
        let before = Rc::new(std::cell::RefCell::new(None));
        let saved = before.clone();
        checked(&mut harness, move |shell| {
            let doc = shell.current().unwrap();
            let session = doc.gate.session();
            let state = session.state();
            let selection = if cells {
                rectangle(&state, &serde_json::json!([1, 1, 1, 0, 0]))
            } else {
                NodeSelection::create(state.doc(), 0)
            };
            let mut tr = state.tr();
            tr.set_selection(selection.clone());
            session.dispatch(tr).unwrap();
            assert_eq!(&selection, session.state().selection());
            let raw = doc.gate.selection_view().snapshot().unwrap().selections;
            assert_eq!(raw.ranges.len(), if cells { 4 } else { 1 });
            *saved.borrow_mut() = Some((selection, raw));
        });
        harness.reopen();
        checked(&mut harness, |shell| {
            let doc = shell.current().unwrap();
            doc.rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .set_selection(3, 3);
        });
        assert!(harness.press("escape").consumed());
        checked(&mut harness, move |shell| {
            let doc = shell.current().unwrap();
            let (selection, raw) = before.borrow_mut().take().unwrap();
            assert_eq!(doc.gate.session().state().selection(), &selection);
            let now = doc.gate.selection_view().snapshot().unwrap();
            assert_eq!(now.selections, raw);
            assert_eq!(now.rope.to_string(), TABLE);
            assert_eq!(doc.gate.selection_view().can_history(), (false, false));
        });
    }
}

#[test]
fn a_changed_revision_composition_or_stale_owner_cannot_restore_an_old_rich_selection() {
    let mut harness = Harness::new();
    assert!(harness.press("escape").consumed());
    checked(&mut harness, |shell| {
        shell.add_with_mode(
            NativeView::fixture("alpha"),
            Some("guard.md".into()),
            Some(true),
        );
    });
    checked(&mut harness, |shell| {
        let doc = shell.current().unwrap();
        let gate = &doc.gate;
        let view = gate.selection_view();
        let editor = doc.rich_reference.api::<RichEditorApi>().unwrap();
        editor.set_selection(3, 1);
        let initial = gate.capture_focus_selection().unwrap();
        editor.set_selection(6, 6);
        editor.insert_text("X".into());
        let edited = view.snapshot().unwrap();
        assert_eq!(edited.rope.to_string(), "alphaX");
        gate.restore_focus_selection(initial);
        assert_eq!(view.snapshot().unwrap().selections, edited.selections);
        assert_eq!(editor.selection().head, 7);

        let ime = gate.capture_focus_selection().unwrap();
        editor.set_selection(2, 2);
        view.composition_changed(true);
        gate.restore_focus_selection(ime);
        assert!(gate.capture_focus_selection().is_none());
        assert_eq!(editor.selection().head, 2);
        assert_eq!(view.snapshot().unwrap().selections.ranges, [(1, 1)]);
        view.composition_changed(false);

        let saved = gate.capture_focus_selection().unwrap();
        let current = view.snapshot().unwrap();
        // A real unmatched external selection must still reject subsequent editing.
        view.select(current.revision, current.view_epoch, edited.selections)
            .unwrap();
        let foreign = view.snapshot().unwrap();
        gate.restore_focus_selection(saved);
        assert_eq!(view.snapshot().unwrap().view_epoch, foreign.view_epoch);
        assert_eq!(editor.selection().head, 2);
        editor.insert_text("Y".into());
        assert!(gate.status.get_untracked().contains("过期"));
        assert_eq!(view.snapshot().unwrap().rope.to_string(), "alphaX");
        assert_eq!(view.can_history(), (true, false));
    });
}

#[test]
fn title_file_save_returns_the_same_rich_input_after_writing_the_selection() {
    title_save(true, false);
}

#[test]
fn title_save_does_not_focus_an_uncaptured_input_or_interrupt_spotlight() {
    title_save(false, false);
    title_save(true, true);
}

fn title_save(captured: bool, interrupt: bool) {
    use crate::app_shell::title_menu;
    use crate::native_menu::MenuGroup;
    use nsh_core::{EventKind, EventPayload, Point, PressEvent, keymap::Modifiers};
    use std::time::{Duration, Instant};
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let file = File(std::env::temp_dir().join(format!("texzi-title-save-{nonce}.md")));
    fs::write(&file.0, "alpha beta").unwrap();
    let mut h = Harness::new();
    let rt = h._runtime.handle().clone();
    let _guard = rt.enter();
    assert!(h.press("escape").consumed());
    let open = file.0.clone();
    checked(&mut h, move |s| {
        s.add_with_mode(
            NativeView::open_file(&open).unwrap(),
            Some(open),
            Some(true),
        );
    });
    h.focus_request = None;
    checked(&mut h, |s| s.focus_active_page());
    let editor = h.focus_request.expect("original Rich sink");
    h.core
        .set_states(editor, nsh_core::tailwind::state::FOCUSED);
    h.core
        .component_event(editor, EventKind::Focus, &EventPayload::None);
    h.settle();
    checked(&mut h, move |s| {
        let doc = s.current().unwrap();
        assert_eq!(doc.editing_focus.get(), Some(true));
        let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
        api.set_selection(3, 3);
        api.insert_text("X".into());
        api.set_selection(5, 2);
        assert!(doc.source.is_dirty().unwrap());
        assert_eq!(
            doc.gate
                .selection_view()
                .snapshot()
                .unwrap()
                .selections
                .ranges,
            [(4, 1)]
        );
        // The windowless Core cannot query a Win32 receiver. Enter at the
        // controlled File group and dispatch the real mounted item's Press.
        title_menu::TEST_SAVE_BODY.set(captured.then(|| doc.body.node().unwrap()));
        s.open_title_menu
            .set(Some(title_menu::Selection::Group(MenuGroup::File)));
    });
    h.core.run_frame(Instant::now());
    h.settle();
    let save = h
        .menu_nodes
        .iter()
        .find_map(|(&id, item)| (item.label.as_deref() == Some("保存")).then_some(id))
        .unwrap_or_else(|| panic!("missing Save: {:?}", h.control_labels));
    let rect = h.core.measure(save).expect("Save item");
    h.core.set_states(editor, 0);
    h.core
        .component_event(editor, EventKind::Blur, &EventPayload::None);
    h.core.set_states(save, nsh_core::tailwind::state::FOCUSED);
    h.core
        .component_event(save, EventKind::Focus, &EventPayload::None);
    h.settle();
    h.focus_request = None;
    h.focus_log.clear();
    assert!(h.core.component_event(
        save,
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            position: Point::default(),
            page_position: rect.page,
            modifiers: Modifiers::default(),
            clicks: 1,
        })
    ));
    h.settle();
    if interrupt {
        h.reopen();
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        h.settle();
        h.core.run_frame(Instant::now());
        h.settle();
        let done = Rc::new(Cell::new(false));
        let read = done.clone();
        checked(&mut h, move |s| {
            read.set(!s.saving_explicitly.get() && !s.current().unwrap().source.is_dirty().unwrap())
        });
        if done.get() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "save did not finish, disk={:?}",
            fs::read_to_string(&file.0)
        );
        std::thread::sleep(Duration::from_millis(3));
    }
    assert_eq!(fs::read(&file.0).unwrap(), b"alXpha beta");
    checked(&mut h, |s| {
        assert!(s.open_title_menu.get().is_none());
        let doc = s.current().unwrap();
        assert!(doc.displayed_rich());
        assert_eq!(
            doc.gate
                .selection_view()
                .snapshot()
                .unwrap()
                .selections
                .ranges,
            [(4, 1)]
        );
    });
    eprintln!(
        "saved alXpha beta; selection=(4,1); original={editor:?} focus={:?}",
        h.focus_request
    );
    for node in &h.focus_log {
        eprintln!("focus {node}: {:?}", h.control_labels.get(node));
    }
    if captured && !interrupt {
        assert_eq!(h.focus_request, Some(editor));
        assert_eq!(h.focus_log.iter().filter(|&&id| id == editor).count(), 1);
    } else {
        assert!(!h.focus_log.contains(&editor));
        if interrupt {
            assert_eq!(h.state().panel, crate::app_shell::SPOTLIGHT_PANEL);
            assert_eq!(h.focus_request, Some(h.input.unwrap()));
        }
    }
}
