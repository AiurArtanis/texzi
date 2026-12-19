use super::{EventKind, EventPayload, Harness, NativeView, rich_origin::checked};
use nsh_base::{editor::ExternalDocument, rich_editor::view::RichEditorApi};

const BODY: &str = "one\n\nmiddle\n\nlast";
const ALL: &str = "texzi.edit.selectAll";
const LINE: &str = "texzi.selection.line";

fn scene() -> Harness {
    let mut h = Harness::new();
    assert!(h.press("escape").consumed());
    checked(&mut h, |shell| {
        let doc = shell.add_with_mode(
            NativeView::fixture(BODY),
            Some("selection.md".into()),
            Some(false),
        );
        let right = shell.mount_split(&doc, false).unwrap();
        right.gate.to_rich();
        shell.second_active.set(true);
    });
    h.focus_request = None;
    checked(&mut h, |s| s.focus_active_page());
    let input = h.focus_request.expect("mounted right editor");
    h.core.set_states(input, nsh_core::tailwind::state::FOCUSED);
    h.core
        .component_event(input, EventKind::Focus, &EventPayload::None);
    h.settle();
    checked(&mut h, |s| {
        let d = s.current().unwrap();
        assert_eq!(d.editing_focus.get(), Some(true));
        d.rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .set_selection(7, 7);
        assert_eq!(
            d.gate
                .selection_view()
                .snapshot()
                .unwrap()
                .selections
                .ranges,
            [(6, 6)]
        );
    });
    h
}

fn palette(h: &mut Harness, id: &str, caption: &str) {
    h.run("texzi.commandPalette.open");
    h.focus_query();
    h.query(id);
    h.option_row(caption, false);
    assert!(h.press("enter").consumed());
    assert!(h.state().panel.is_empty());
}

fn verify(h: &mut Harness, rich: bool, range: (usize, usize)) {
    h.core.run_frame(std::time::Instant::now());
    h.settle();
    checked(h, move |s| {
        let d = s.current().unwrap();
        let snap = d.gate.selection_view().snapshot().unwrap();
        eprintln!(
            "rich={} selection={:?} notice={}",
            d.displayed_rich(),
            snap.selections.ranges,
            s.notice.get()
        );
        assert!(s.second_active.get());
        assert_eq!(d.displayed_rich(), rich);
        assert_eq!(snap.selections.ranges, [range]);
        assert_eq!(snap.rope.to_string(), BODY);
        assert!(!d.source.is_dirty().unwrap());
        assert_eq!(d.source.can_history(), (false, false));
        let left = s.primary().unwrap();
        assert!(!left.displayed_rich());
        assert_eq!(left.source.snapshot().unwrap().selections.ranges, [(0, 0)]);
    });
}

#[test]
fn rich_select_all_from_palette_then_menu_advances_scope_in_place() {
    let mut h = scene();
    palette(&mut h, ALL, "全选");
    verify(&mut h, true, (5, 11));
    h.run(ALL);
    checked(&mut h, |s| {
        assert!(
            s.current()
                .unwrap()
                .gate
                .session()
                .state()
                .selection()
                .is_all()
        )
    });
    verify(&mut h, true, (0, BODY.len()));
}

#[test]
fn rich_line_from_palette_transfers_then_extends_in_source() {
    let mut h = scene();
    palette(&mut h, LINE, "选择当前行");
    verify(&mut h, false, (5, 12));
    h.run(LINE);
    verify(&mut h, false, (5, 13));
}

#[test]
fn rich_line_key_uses_focused_group_only() {
    let mut h = scene();
    assert!(h.press("ctrl+l").consumed());
    verify(&mut h, false, (5, 12));
}

#[test]
fn rich_selection_commands_cannot_override_composition_or_a_moved_origin() {
    let mut h = scene();
    checked(&mut h, |s| s.current().unwrap().source.set_composing(true));
    h.run(ALL);
    h.run(LINE);
    verify(&mut h, true, (6, 6));
    checked(&mut h, |s| s.current().unwrap().source.set_composing(false));
    h.run("texzi.commandPalette.open");
    h.focus_query();
    assert!(!h.press("ctrl+l").consumed());
    h.query(LINE);
    checked(&mut h, |s| {
        s.current()
            .unwrap()
            .rich_reference
            .api::<RichEditorApi>()
            .unwrap()
            .set_selection(8, 8)
    });
    assert!(h.press("enter").consumed());
    verify(&mut h, true, (7, 7));
}

#[test]
fn remounted_line_command_yields_to_a_new_panel() {
    let mut h = scene();
    h.run(LINE);
    h.run("texzi.commandPalette.open");
    h.focus_query();
    verify(&mut h, false, (6, 6));
    assert!(!h.state().panel.is_empty());
}
