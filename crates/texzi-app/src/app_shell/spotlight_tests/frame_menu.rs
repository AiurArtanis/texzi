use super::*;
use nsh_core::{ContextMenuEvent, PressEvent, keymap::Modifiers};
use std::time::Instant;

fn advance_frame(h: &mut Harness) {
    h.settle();
    h.core.run_frame(Instant::now());
    h.settle();
}

fn close_frame_menu(h: &mut Harness, menu: NodeId, outside: bool) {
    let handled = if outside {
        h.core.component_event(
            menu,
            EventKind::PressOutside,
            &EventPayload::Map(vec![(
                "pagePosition",
                PayloadValue::Point(Point::new(px(10.0), px(620.0))),
            )]),
        )
    } else {
        h.core
            .component_event(menu, EventKind::Cancel, &EventPayload::None)
    };
    assert!(handled);
    h.settle();
    assert!(!h.is_exposed_within(menu, ROOT_ID));
}

fn scene(paired: bool) -> (Harness, NodeId) {
    PAIR.with(|p| p.set(paired));
    let mut h = Harness::new();
    h.with_shell(|s| s.close_panel());
    advance_frame(&mut h);
    h.focus_request = None;
    h.with_shell(|s| s.focus_group(1));
    let body = h.focus_request.expect("left editor accepts focus");
    (h, body)
}

#[test]
fn escape_restores_the_editor_after_the_frame_menu() {
    let (mut h, body) = scene(false);
    let menu = open(&mut h, "texzi.frame.title");
    h.focus_request = None;
    close_frame_menu(&mut h, menu, false);
    advance_frame(&mut h);
    assert_eq!(h.focus_request, Some(body));
}

fn find_after_dismissal(outside: bool) {
    let (mut h, body) = scene(false);
    let menu = open(&mut h, "texzi.frame.title");
    h.focus_request = None;
    close_frame_menu(&mut h, menu, outside);
    let immediately_after_close = h.focus_request.take();
    h.run("texzi.find.open");
    assert_eq!(h.state().panel, "find");
    let query = h.find_input.expect("mounted find query with autofocus");
    assert_ne!(query, body);
    let before_frame = h.focus_request.take();
    advance_frame(&mut h);
    eprintln!(
        "frame-menu outside={outside} body={body:?} query={query:?} after_close={immediately_after_close:?} after_find={before_frame:?} next={:?}",
        h.focus_request
    );
    assert!(
        h.focus_request.is_none_or(|target| target == query),
        "the dismissed menu must not request focus away from the new Find input"
    );
    if outside {
        assert_ne!(
            immediately_after_close,
            Some(body),
            "outside target owns the press"
        );
    }
}

#[test]
fn pressing_outside_then_opening_find_yields_to_the_query() {
    find_after_dismissal(true);
}

#[test]
fn escape_followed_by_opening_find_yields_to_the_query() {
    find_after_dismissal(false);
}

#[test]
fn pressing_outside_to_refocus_an_open_find_query_keeps_its_focus_command() {
    let (mut h, body) = scene(false);
    h.run("texzi.find.open");
    let query = h.find_input.expect("the Find field is already mounted");
    let menu = open(&mut h, "texzi.frame.title");
    close_frame_menu(&mut h, menu, true);
    h.focus_request = None;
    h.run("texzi.find.open");
    assert_eq!(h.focus_request, Some(query), "Find requests its own input");
    advance_frame(&mut h);
    eprintln!(
        "frame-menu existing query={query:?} body={body:?} final={:?}",
        h.focus_request
    );
    assert_eq!(h.focus_request, Some(query));
}

#[test]
fn pressing_outside_then_focusing_the_other_group_does_not_reissue_focus() {
    let (mut h, left) = scene(true);
    let menu = open(&mut h, "texzi.frame.status");
    close_frame_menu(&mut h, menu, true);
    h.focus_request = None;
    assert!(h.press("ctrl+2").consumed());
    let right = h.focus_request.take().expect("right editor accepts focus");
    assert_ne!(left, right);
    assert!(h.state().current_path.unwrap().ends_with("east/同名.md"));
    advance_frame(&mut h);
    eprintln!(
        "frame-menu switch left={left:?} right={right:?} next={:?}",
        h.focus_request
    );
    assert!(
        h.focus_request.is_none(),
        "the menu must not issue another command to the new group"
    );
}

fn open(harness: &mut Harness, region: &str) -> NodeId {
    let trigger = harness.frame_regions[region];
    let rect = harness
        .core
        .measure(trigger)
        .expect("mounted frame hit region");
    assert!(
        rect.frame.size.width.0 > 0.0 && rect.frame.size.height.0 > 0.0,
        "{region}"
    );
    let center = Point::new(rect.frame.size.width * 0.5, rect.frame.size.height * 0.5);
    let event = ContextMenuEvent::new(center, rect.page + center, Modifiers::default(), None);
    assert!(
        harness.core.component_event(
            trigger,
            EventKind::ContextMenu,
            &EventPayload::ContextMenu(event)
        ),
        "{region}"
    );
    harness.settle();
    let menu = harness
        .menu_nodes
        .iter()
        .find_map(|(&id, item)| {
            (item.role == AccessibilityRole::Menu
                && harness
                    .core
                    .measure(id)
                    .is_some_and(|rect| rect.frame.size.width.0 > 200.0))
            .then_some(id)
        })
        .expect("the frame region opens its own P2 menu");
    let close = harness
        .menu_nodes
        .iter()
        .find_map(|(&id, item)| {
            item.label
                .as_deref()
                .is_some_and(|label| label.starts_with("关闭工作区"))
                .then_some((id, item.state.disabled))
        })
        .expect("the workspace action is present with its own state");
    assert!(harness.is_exposed_within(close.0, menu));
    assert!(
        close.1,
        "a workbench without an open workspace cannot close one"
    );
    menu
}

#[test]
fn mounted_frame_menu_opens_from_chrome_and_runs_the_real_layout_command() {
    let mut harness = Harness::new();
    harness.with_shell(|shell| shell.close_panel());
    for region in [
        "texzi.frame.title",
        "texzi.frame.activity",
        "texzi.frame.tabs",
        "texzi.frame.status",
    ] {
        let menu = open(&mut harness, region);
        assert!(
            harness
                .core
                .component_event(menu, EventKind::Cancel, &EventPayload::None)
        );
        harness.settle();
        assert!(
            !harness.is_exposed_within(menu, ROOT_ID),
            "{region} closes with Esc"
        );
    }
    let menu = open(&mut harness, "texzi.frame.title");
    let layout = harness
        .menu_nodes
        .iter()
        .find_map(|(&id, item)| {
            (item.role == AccessibilityRole::MenuItemRadio
                && item.label.as_deref() == Some("书架布局")
                && harness.is_exposed_within(id, menu))
            .then_some(id)
        })
        .expect("the precise target view is offered");
    let rect = harness
        .core
        .measure(layout)
        .expect("mounted bookshelf choice");
    assert!(harness.core.component_event(
        layout,
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            position: Point::default(),
            page_position: rect.page,
            modifiers: Modifiers::default(),
            clicks: 1,
        })
    ));
    harness.settle();
    harness.with_shell(|shell| assert!(shell.is_bookshelf()));
    assert_eq!(harness.state().current.as_deref(), Some(FIRST));
}
