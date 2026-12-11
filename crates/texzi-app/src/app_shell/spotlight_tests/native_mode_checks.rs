use super::{
    EventKind, EventPayload, Harness, MenuItem, PayloadValue, ROOT_ID, rich_origin::checked,
};
use crate::native_menu::{TYPEWRITER_COMMAND, WRITING_SPOTLIGHT_COMMAND, ZEN_COMMAND};
use nsh_core::{AccessibilityRole, Checked, desktop::MenuAction};
use std::{sync::Arc, time::Instant};

const TYPEWRITER: &str = "打字机模式";
const SPOTLIGHT: &str = "聚光灯模式";
const ZEN: &str = "切换禅模式";

fn workbench() -> Harness {
    let mut h = Harness::new();
    assert!(h.press("escape").consumed());
    h
}

fn submenu<'a>(items: &'a [MenuItem], name: &str) -> &'a [MenuItem] {
    items
        .iter()
        .find_map(|item| match item {
            MenuItem::Submenu {
                label,
                items,
                enabled: true,
                ..
            } if label == name => Some(items.as_slice()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing enabled submenu {name}: {items:?}"))
}

fn action<'a>(items: &'a [MenuItem], name: &str) -> &'a MenuAction {
    items
        .iter()
        .find_map(|item| match item {
            MenuItem::Action(action) if action.label == name => Some(action),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing action {name}: {items:?}"))
}

fn installed_modes(h: &Harness) -> &[MenuItem] {
    submenu(
        h.installed_menu
            .as_deref()
            .expect("installed native application menu"),
        "模式(&M)",
    )
}

fn assert_checks(items: &[MenuItem], expected: [bool; 3]) {
    assert_eq!(items.len(), 3);
    let actual = [TYPEWRITER, SPOTLIGHT, ZEN].map(|name| {
        let item = action(items, name);
        assert!(item.enabled, "{name} must be enabled");
        item.checked
    });
    assert_eq!(actual, expected.map(Some));
}

fn popup(h: &mut Harness, key: &str) {
    h.popup_items = Arc::default();
    assert!(h.press(key).consumed(), "missing {key} binding");
    assert!(
        !h.popup_items.is_empty(),
        "{key} must emit a fresh native popup"
    );
}

fn choose(h: &mut Harness, action_id: u32) {
    assert!(h.core.component_event(
        ROOT_ID,
        EventKind::Menu,
        &EventPayload::Map(vec![("id", PayloadValue::Number(f64::from(action_id)))])
    ));
    h.core.component_event(
        ROOT_ID,
        EventKind::Menu,
        &EventPayload::Map(vec![
            ("id", PayloadValue::Number(0.0)),
            ("closed", PayloadValue::Bool(true)),
        ]),
    );
    h.settle();
    h.core.run_frame(Instant::now());
    h.settle();
}

#[test]
fn alt_m_reopens_with_the_remaining_checks_after_a_native_menu_selection() {
    let mut h = workbench();
    h.run(TYPEWRITER_COMMAND);
    h.run(WRITING_SPOTLIGHT_COMMAND);
    h.run(ZEN_COMMAND);

    popup(&mut h, "alt+m");
    assert_checks(&h.popup_items, [true, true, true]);
    let disable_spotlight = action(&h.popup_items, SPOTLIGHT).id;
    choose(&mut h, disable_spotlight);
    popup(&mut h, "alt+m");
    assert_checks(&h.popup_items, [true, false, true]);

    let exit_zen = action(&h.popup_items, ZEN).id;
    choose(&mut h, exit_zen);
    assert_checks(installed_modes(&h), [true, false, false]);
    h.popup_items = Arc::default();
    assert!(h.press("alt+m").consumed());
    for _ in 0..3 {
        // This Core has no native surface to supply a focused text-input target.
        // Complete that optional lookup without executing platform tasks.
        drop(h.core.take_main_thread_tasks());
        h.core.run_frame(Instant::now());
        h.settle();
    }
    assert!(
        h.popup_items.is_empty(),
        "ordinary Alt+M stays in the title menu"
    );
    for (name, expected) in [
        (TYPEWRITER, Checked::True),
        (SPOTLIGHT, Checked::False),
        ("禅模式", Checked::False),
    ] {
        let states: Vec<_> = h
            .menu_nodes
            .iter()
            .filter_map(|(&id, item)| {
                let exposed = h.menu_nodes.iter().any(|(&menu, parent)| {
                    parent.role == AccessibilityRole::Menu && h.is_exposed_within(id, menu)
                });
                (item.role == AccessibilityRole::MenuItemCheckbox
                    && item.label.as_deref() == Some(name)
                    && exposed)
                    .then_some(item.state.checked)
            })
            .collect();
        assert_eq!(states, [Some(expected)], "ordinary menu row {name}");
    }
}

#[test]
fn f10_zen_only_checks_the_mode_submenu_and_leaves_file_actions_uncheckable() {
    let mut h = workbench();
    h.run(ZEN_COMMAND);
    popup(&mut h, "f10");
    assert_checks(submenu(&h.popup_items, "模式(&M)"), [false, false, true]);
    assert_eq!(
        action(submenu(&h.popup_items, "文件(&F)"), "新建文本").checked,
        None
    );
}

#[test]
fn settings_keeps_the_two_writing_options_and_disables_entering_zen() {
    let mut h = workbench();
    h.run(TYPEWRITER_COMMAND);
    h.installed_menu = None;
    h.run("texzi.settings.open");
    assert!(h.state().settings);
    let modes = installed_modes(&h);
    assert_eq!(modes.len(), 3);
    for (name, enabled, checked) in [
        (TYPEWRITER, true, true),
        (SPOTLIGHT, true, false),
        (ZEN, false, false),
    ] {
        let item = action(modes, name);
        assert_eq!(
            (item.enabled, item.checked),
            (enabled, Some(checked)),
            "{name}"
        );
    }
}

#[test]
fn active_composition_hides_blocked_writing_actions_and_suppresses_alt_m() {
    let mut h = workbench();
    h.run(ZEN_COMMAND);
    h.installed_menu = None;
    checked(&mut h, |shell| {
        shell.current().unwrap().source.set_composing(true)
    });
    let modes = installed_modes(&h);
    assert_eq!(modes.len(), 1);
    let zen = action(modes, ZEN);
    assert_eq!((zen.enabled, zen.checked), (false, Some(true)));
    h.popup_items = Arc::default();
    assert!(h.press("alt+m").consumed());
    assert!(h.popup_items.is_empty());

    checked(&mut h, |shell| {
        shell.current().unwrap().source.set_composing(false)
    });
    popup(&mut h, "alt+m");
    assert_checks(&h.popup_items, [false, false, true]);
}
