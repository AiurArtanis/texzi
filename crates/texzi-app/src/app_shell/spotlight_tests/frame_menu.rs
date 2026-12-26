use super::*;
use nsh_core::{
    ContextMenuEvent, PointerType, PressEvent, TouchEvent, TouchPhase, TouchPoint,
    keymap::Modifiers,
};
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

#[test]
fn frame_menu_watches_a_caption_click_only_while_open() {
    let (mut h, _) = scene(false);
    let title = h.frame_regions["texzi.frame.title"];
    let ancestry: Vec<_> =
        std::iter::successors(Some(title), |id| h.parents.get(id).copied()).collect();
    assert_eq!(ancestry.last(), Some(&ROOT_ID));
    assert!(ancestry.contains(&h.frame_regions["texzi.frame.caption"]));
    // The permanent trigger still handles a secondary click and finger holds.
    assert!(h.core.listens(title, EventKind::ContextMenu));
    assert!(h.core.listens(title, EventKind::Touch));
    assert!(
        ancestry[1..]
            .iter()
            .all(|&id| !h.core.listens(id, EventKind::Touch))
    );

    let menu = open(&mut h, "texzi.frame.title");
    let host = h.parents[&menu];
    assert!(ancestry[1..].contains(&host));
    assert!(h.core.listens(host, EventKind::Touch));
    assert!(h.core.listens(menu, EventKind::PressOutside));

    let title_frame = h.core.measure(title).unwrap();
    let popup_frame = h.core.measure(menu).unwrap();
    let location = point(px(2.0), title_frame.frame.size.height * 0.5);
    let page = title_frame.page + location;
    assert!(!Bounds::new(popup_frame.page, popup_frame.frame.size).contains(&page));
    let path: Vec<_> = ancestry
        .iter()
        .copied()
        .filter(|&id| h.core.listens(id, EventKind::Touch))
        .collect();
    // The Windows held-release path replays a Mouse down and up. Route
    // those through Core so the popup itself decides this press is outside.
    for (phase, timestamp) in [(TouchPhase::Start, 0.0), (TouchPhase::End, 1.0)] {
        h.core.component_event(
            ROOT_ID,
            EventKind::Touch,
            &EventPayload::Touch(Box::new(TouchEvent {
                phase,
                timestamp,
                points: vec![TouchPoint {
                    id: 1,
                    target: title,
                    path: path.clone(),
                    page,
                    location,
                    changed: true,
                    pointer_type: PointerType::Mouse,
                    pressure: TouchPoint::default_pressure(phase, true),
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                }],
                activated: None,
                modifiers: Modifiers::default(),
            })),
        );
    }
    let mut events = Vec::new();
    h.core.take_events(&mut events);
    let mut presses = events.into_iter().filter_map(|event| match event {
        JsEvent::Event(id, EventKind::PressOutside, payload) if id == menu => Some(payload),
        _ => None,
    });
    let outside = presses.next().expect("the caption press misses the menu");
    assert!(presses.next().is_none());
    assert!(
        h.core
            .component_event(menu, EventKind::PressOutside, &outside)
    );
    h.settle();
    assert!(!h.is_exposed_within(menu, ROOT_ID));
    assert!(
        ancestry[1..]
            .iter()
            .all(|&id| !h.core.listens(id, EventKind::Touch))
    );
    assert!(h.core.listens(title, EventKind::Touch));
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
fn modern_second_row_tab_background_keeps_the_frame_menu() {
    let mut harness = Harness::new_at(Size::new(px(490.0), px(640.0)));
    harness.with_shell(|shell| shell.close_panel());
    let menu = open(&mut harness, "texzi.frame.tabs");
    close_frame_menu(&mut harness, menu, false);
}

#[test]
fn frame_menu_blitz_without_a_saved_receiver_is_copy_only() {
    let mut h = Harness::new();
    h.with_shell(|s| s.close_panel());
    let menu = open(&mut h, "texzi.frame.activity");
    let id = h
        .menu_nodes
        .iter()
        .find_map(|(&id, item)| {
            (item.label.as_deref() == Some("闪写") && h.is_exposed_within(id, menu)).then_some(id)
        })
        .unwrap();
    let rect = h.core.measure(id).unwrap();
    assert!(h.core.component_event(
        id,
        EventKind::Press,
        &EventPayload::Press(PressEvent {
            position: Point::default(),
            page_position: rect.page,
            modifiers: Modifiers::default(),
            clicks: 1
        })
    ));
    h.settle();
    assert!(h.frame_regions.contains_key("blitz-window"));
    // #285: the frame can survive a caught panic in the draft's first render.
    #[cfg(windows)]
    assert!(h.frame_regions.contains_key("texzi.blitz.keyboard-input"));
    assert!(!h.control_labels.values().any(|s| s == "回填"));
}
#[test]
fn mounted_frame_menu_opens_from_chrome_and_runs_the_real_layout_command() {
    let mut harness = Harness::new();
    harness.with_shell(|shell| shell.close_panel());
    for region in [
        "texzi.frame.title",
        "texzi.frame.activity",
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

fn settings_return(open_find: bool) {
    use nsh_base::editor::{EditorApi, ExternalDocument};

    let (mut h, _) = scene(false);
    let origin = h.state().current_path.unwrap();
    h.run("texzi.settings.open");
    advance_frame(&mut h);
    advance_frame(&mut h);
    rich_origin::checked(&mut h, |s| assert!(s.settings_active()));
    h.focus_log.clear();
    let tab = h.first_tab.expect("mounted original document tab");
    assert!(
        h.core
            .component_event(tab, EventKind::Press, &EventPayload::None)
    );
    h.settle();
    assert_eq!(h.state().current_path.as_ref(), Some(&origin));

    // Commit the remount without running the deferred focus frame.
    let check_body = |s: &Rc<Shell>| {
        assert!(!s.settings_active());
        let doc = s.current().unwrap();
        let snap = doc.source.snapshot().unwrap();
        assert_eq!(snap.rope.to_string(), "first file");
        assert_eq!(snap.selections.ranges, [(0, 0)]);
        assert_eq!(
            doc.reference.api::<EditorApi>().unwrap().scroll_offset().y,
            px(0.0)
        );
    };
    rich_origin::checked(&mut h, check_body);
    let query = open_find.then(|| {
        h.run("texzi.find.open");
        assert_eq!(h.state().panel, "find");
        let query = h.find_input.expect("mounted autofocus Find input");
        assert!(
            h.core
                .component_event(query, EventKind::Focus, &EventPayload::None)
        );
        h.settle();
        query
    });
    let prior = std::mem::take(&mut h.focus_log);
    h.focus_request = None;
    h.core.run_frame(Instant::now());
    h.settle();
    let requests = std::mem::take(&mut h.focus_log);
    assert_eq!(h.find_input, query);
    assert_eq!(h.state().current_path.as_ref(), Some(&origin));
    assert_eq!(h.state().panel, if open_find { "find" } else { "" });
    rich_origin::checked(&mut h, check_body);
    // Resolve the actual post-remount sink only after recording the frame.
    h.focus_request = None;
    h.with_shell(|s| s.focus_group(1));
    let body = h.focus_request.expect("live document sink");
    eprintln!("settings-return before={prior:?} frame={requests:?} body={body:?} query={query:?}");
    if let Some(query) = query {
        assert_ne!(body, query);
        assert!(
            requests.iter().all(|&id| id == query),
            "unexpected focus requests {requests:?}"
        );
    } else {
        assert_eq!(requests.last(), Some(&body));
    }
}

#[test]
fn returning_from_settings_yields_the_deferred_frame_to_find() {
    settings_return(true);
}

#[test]
fn returning_from_settings_without_find_still_focuses_the_document() {
    settings_return(false);
}

#[test]
fn custom_shortcuts_frame_menu_reads_remapped_and_cleared_labels() {
    let mut harness = Harness::new_at(Size::new(px(960.), px(640.)));
    assert!(harness.press("escape").consumed());
    rich_origin::checked(&mut harness, |shell| {
        let old = shell.settings.app_shortcuts();
        let (new, _) = old.assign("texzi.navigation.spotlight", vec!["ctrl+alt+k".into()]);
        let (new, _) = new.assign("texzi.file.new", vec![]);
        assert!(shell.settings.save_shortcuts(&old, &new));
    });
    let menu = open(&mut harness, "texzi.frame.title");
    let shown = |key: &str| {
        harness
            .texts
            .iter()
            .any(|(&id, text)| text == key && harness.is_exposed_within(id, menu))
    };
    assert!(shown("Ctrl+Alt+K"));
    assert!(shown("Ctrl+O"));
    assert!(!shown("Ctrl+N"));
    assert!(!shown("Ctrl+K"));
}

#[test]
fn title_typewriter_resumes_the_original_source_for_both_toggle_directions() {
    title_typewriter(true, false);
}

#[test]
fn title_typewriter_yields_to_another_group_and_requires_a_captured_editor() {
    title_typewriter(true, true);
    title_typewriter(false, false);
}

fn title_typewriter(captured: bool, switch_group: bool) {
    use super::rich_origin::checked;
    use crate::app_shell::{title_menu, writing_modes::Mode};
    use crate::native_menu::MenuGroup;
    use nsh_base::editor::ExternalDocument;
    let (mut h, left) = scene(true);
    let rt = h._runtime.handle().clone();
    let _guard = rt.enter();
    for enabled in [true, false] {
        h.core.set_states(left, nsh_core::tailwind::state::FOCUSED);
        h.core
            .component_event(left, EventKind::Focus, &EventPayload::None);
        h.settle();
        checked(&mut h, move |s| {
            let doc = s.current().unwrap();
            assert!(!doc.displayed_rich());
            assert_eq!(doc.editing_focus.get(), Some(false));
            // Substitute only the opaque HWND capture in this windowless Core.
            title_menu::TEST_SAVE_BODY.set(captured.then(|| doc.body.node().unwrap()));
            s.open_title_menu
                .set(Some(title_menu::Selection::Group(MenuGroup::Mode)));
        });
        advance_frame(&mut h);
        let item = h
            .menu_nodes
            .iter()
            .find_map(|(&id, item)| (item.label.as_deref() == Some("打字机模式")).then_some(id))
            .expect("mounted typewriter menu item");
        let rect = h.core.measure(item).unwrap();
        h.core.set_states(left, 0);
        h.core
            .component_event(left, EventKind::Blur, &EventPayload::None);
        h.core.set_states(item, nsh_core::tailwind::state::FOCUSED);
        h.core
            .component_event(item, EventKind::Focus, &EventPayload::None);
        h.settle();
        assert!(h.core.component_event(
            item,
            EventKind::Press,
            &EventPayload::Press(PressEvent {
                position: Point::default(),
                page_position: rect.page,
                modifiers: Modifiers::default(),
                clicks: 1,
            })
        ));
        h.settle();
        title_menu::TEST_SAVE_BODY.set(None);
        checked(&mut h, move |s| {
            assert!(s.open_title_menu.get().is_none());
            assert_eq!(s.writing_mode_active(Mode::Typewriter), enabled);
        });
        if switch_group {
            h.focus_request = None;
            assert!(h.press("ctrl+2").consumed());
            assert_ne!(h.focus_request.unwrap(), left);
            assert!(h.state().current_path.unwrap().ends_with("east/同名.md"));
        }
        h.focus_log.clear();
        h.focus_request = None;
        advance_frame(&mut h);
        if !captured || switch_group {
            assert!(!h.focus_log.contains(&left));
            return;
        }
        assert_eq!(h.focus_request, Some(left), "toggle={enabled}");
        // Deliver the requested focus, then route keys through the mounted keymap.
        h.core.set_states(left, nsh_core::tailwind::state::FOCUSED);
        h.core
            .component_event(left, EventKind::Focus, &EventPayload::None);
        h.settle();
        for (key, col) in [("right", 1), ("left", 0)] {
            assert!(h.press(key).consumed());
            checked(&mut h, move |s| {
                let doc = s.current().unwrap();
                assert_eq!(
                    doc.gate
                        .selection_view()
                        .snapshot()
                        .unwrap()
                        .selections
                        .ranges,
                    [(col, col)]
                );
                assert_eq!(
                    s.visible_split()
                        .unwrap()
                        .gate
                        .selection_view()
                        .snapshot()
                        .unwrap()
                        .selections
                        .ranges,
                    [(0, 0)]
                );
            });
        }
    }
}
