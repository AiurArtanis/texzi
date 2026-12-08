use super::*;
use nsh_core::{ContextMenuEvent, PressEvent, keymap::Modifiers};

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
