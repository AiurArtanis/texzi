use super::*;
use nsh_base::editor::ExternalDocument;
const GO: &str = "texzi.navigation.gotoLine";
const SPOT: &str = "texzi.navigation.spotlight";
fn click(h: &mut Harness, id: &str) {
    let label = match id {
        "replace" => "替换原绑定",
        "cancel" => "取消",
        "resetAll" => "全部恢复默认",
        "record.texzi.navigation.gotoLine" => "转到行/列 · Ctrl+G",
        "record.texzi.navigation.spotlight" => "打开命令面板 · Ctrl+K",
        "reset.texzi.navigation.spotlight" => "恢复默认 · 打开命令面板",
        _ => panic!("unknown action {id}"),
    };
    let nodes = h
        .control_labels
        .iter()
        .filter_map(|(&node, name)| (name == label).then_some(node))
        .collect::<Vec<_>>();
    assert_eq!(
        nodes.len(),
        1,
        "expected {id} ({label}), mounted {:?}",
        h.control_labels
            .values()
            .filter(|s| s.contains("Ctrl+")
                || s.contains("替换")
                || s.contains("录制")
                || s.contains("取消"))
            .collect::<Vec<_>>()
    );
    let node = nodes[0];
    assert!(
        h.core
            .component_event(node, EventKind::Press, &EventPayload::None)
    );
    h.settle();
}
fn settings(h: &mut Harness) {
    h.with_shell(|shell| shell.show_settings());
    let id = *h
        .control_labels
        .iter()
        .find(|(_, label)| label.as_str() == "快捷键")
        .unwrap()
        .0;
    assert!(
        h.core
            .component_event(id, EventKind::Press, &EventPayload::None)
    );
    h.settle();
    // The settings scroll view mounts the visible slice. Use the actual
    // search input to bring both commands into the same visible region.
    let field = *h
        .control_labels
        .iter()
        .find(|(_, name)| name.as_str() == "搜索设置")
        .expect("settings search")
        .0;
    assert!(h.core.component_event(
        field,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "texzi.navigation".into(),
            count: 1,
        }
    ));
    h.settle();
}
fn hint(h: &mut Harness, id: &'static str, key: Option<&'static str>) {
    rich_origin::checked(h, move |shell| {
        assert_eq!(shell.settings.shortcut_hint(id).as_deref(), key)
    });
}
#[test]
fn custom_shortcuts_record_confirm_cancel_and_retire_the_old_keymap() {
    let mut h = Harness::new_at(Size::new(px(960.), px(640.)));
    assert!(h.press("escape").consumed());
    settings(&mut h);
    let start = format!("record.{GO}");
    click(&mut h, &start);
    assert!(h.press("escape").consumed());
    assert!(h.state().settings);
    hint(&mut h, GO, Some("Ctrl+G"));
    for action in ["cancel", "replace"] {
        click(&mut h, &start);
        assert!(h.press("ctrl+k").consumed());
        assert!(h.state().settings);
        assert_ne!(h.state().panel, "spotlight");
        hint(&mut h, SPOT, Some("Ctrl+K"));
        hint(&mut h, GO, Some("Ctrl+G"));
        click(&mut h, action);
    }
    hint(&mut h, SPOT, None);
    hint(&mut h, GO, Some("Ctrl+K"));
    assert!(!h.press("ctrl+g").consumed());
    assert!(h.press("ctrl+w").consumed());
    assert!(h.press("ctrl+k").consumed());
    assert_eq!(h.state().panel, "line");
    h.press("escape");
    settings(&mut h);
    click(&mut h, &format!("reset.{SPOT}"));
    click(&mut h, "replace");
    hint(&mut h, GO, None);
    hint(&mut h, SPOT, Some("Ctrl+K"));
    click(&mut h, &format!("record.{SPOT}"));
    assert!(h.press("backspace").consumed());
    hint(&mut h, SPOT, None);
    click(&mut h, "resetAll");
    hint(&mut h, SPOT, Some("Ctrl+K"));
    hint(&mut h, GO, Some("Ctrl+G"));
    assert!(h.press("ctrl+k").consumed());
    assert_eq!(h.state().panel, "spotlight");
}

#[test]
fn custom_shortcuts_synced_menu_and_palette_after_rebinding() {
    let mut h = Harness::new();
    h.press("escape");
    let rename = |shell: &Rc<Shell>| {
        let original = shell.settings.app_shortcuts();
        let (next, conflicts) = original.assign("texzi.file.save", vec!["ctrl+alt+j".into()]);
        assert!(conflicts.is_empty());
        assert!(shell.settings.save_shortcuts(&original, &next));
    };
    rich_origin::checked(&mut h, rename);
    assert!(!h.press("ctrl+s").consumed());
    assert!(
        h.keys
            .as_ref()
            .unwrap()
            .find(
                Keystroke::parse_with("ctrl+alt+j", false).unwrap(),
                true,
                false
            )
            .consumed()
    );
    let menu = h.installed_menu.as_ref().unwrap();
    let save = menu
        .iter()
        .find_map(|m| match m {
            MenuItem::Submenu { items, .. } => items.iter().find_map(|item| match item {
                MenuItem::Action(action) if action.label == "保存" => Some(action),
                _ => None,
            }),
            _ => None,
        })
        .expect("Save in native menu");
    assert_eq!(
        save.shortcut.as_ref(),
        Some(&nsh_core::desktop::Shortcut::parse("ctrl+alt+j", false).unwrap())
    );
    assert!(h.press("ctrl+k").consumed());
    h.focus_query();
    h.query(">ctrl+alt+j");
    assert!(h.texts.values().any(|text| text == "Ctrl+Alt+J"));
}

#[test]
fn custom_shortcuts_find_and_markdown_commands_do_not_escape_their_context() {
    let mut h = Harness::new();
    assert!(h.press("escape").consumed());
    rich_origin::checked(&mut h, |shell| {
        let start = shell.settings.app_shortcuts();
        let (next, _) = start.assign("texzi.find.toggleCase", vec!["ctrl+alt+f6".into()]);
        let (next, _) = next.assign(crate::shortcuts::MODE, vec!["ctrl+alt+f7".into()]);
        assert!(shell.settings.save_shortcuts(&start, &next));
    });
    assert!(!h.press("ctrl+alt+f6").consumed());
    assert!(!h.press("ctrl+alt+f7").consumed());
    assert!(h.press("ctrl+f").consumed());
    assert!(!h.press("alt+c").consumed());
    assert!(h.press("ctrl+alt+f6").consumed());
    assert!(!h.press("ctrl+alt+f7").consumed());
    h.press("escape");
    assert!(!h.press("ctrl+alt+f6").consumed());
}

#[test]
fn custom_shortcuts_editor_and_shell_retire_duplicate_line_together() {
    let mut h = Harness::new();
    h.press("escape");
    rich_origin::checked(&mut h, |shell| {
        let start = shell.settings.app_shortcuts();
        let (new, _) = start.assign("texzi.edit.copyLineDown", vec!["ctrl+alt+f6".into()]);
        assert!(shell.settings.save_shortcuts(&start, &new));
        shell.focus_group(1);
    });
    let sink = h.focus_request.expect("Source focus target");
    h.core.set_states(sink, nsh_core::tailwind::state::FOCUSED);
    h.core
        .component_event(sink, EventKind::Focus, &EventPayload::None);
    h.settle();
    // The default editor spells the same key as alt+shift+down.
    assert!(!h.press("shift+alt+down").consumed());
    assert!(h.press("ctrl+alt+f6").consumed());
    rich_origin::checked(&mut h, |s| {
        let doc = s.current().unwrap();
        assert_eq!(
            doc.source.snapshot().unwrap().rope.to_string(),
            "first file\nfirst file"
        );
        doc.gate.shell_history(true).unwrap();
        assert_eq!(
            doc.source.snapshot().unwrap().rope.to_string(),
            "first file"
        );
    });
}

/// Bind a command in English, then read its current binding in the Chinese
/// settings page. Both displays must use the command ID, not the translation.
#[test]
fn ui_language_keeps_navigation_search_and_shortcut_routes_in_sync() {
    fn press_label(h: &mut Harness, label: &str) {
        let targets: Vec<_> = h
            .control_labels
            .iter()
            .filter_map(|(&node, value)| (value == label).then_some(node))
            .collect();
        assert_eq!(targets.len(), 1, "{label}: {:?}", h.control_labels.values());
        assert!(
            h.core
                .component_event(targets[0], EventKind::Press, &EventPayload::None)
        );
        h.settle();
    }
    let mut h = Harness::new_at(Size::new(px(1100.), px(720.)));
    assert!(h.press("escape").consumed());
    settings(&mut h);
    rich_origin::checked(&mut h, |shell| {
        let guide = super::super::shortcut_routes::guide(&shell.settings);
        assert!(guide.contains("Ctrl+K 打开命令面板。"));
        assert!(shell.settings.apply(
            crate::settings::UI_LANGUAGE,
            None,
            Some(serde_json::json!("en"))
        ));
    });
    assert!(h.control_labels.values().any(|s| s == "Search Settings"));
    assert!(
        h.control_labels
            .values()
            .any(|s| s == "Open Command Palette · Ctrl+K")
    );
    press_label(&mut h, "Go to Line or Column · Ctrl+G");
    assert!(h.press("ctrl+k").consumed());
    assert!(
        h.texts
            .values()
            .any(|s| s.contains("Ctrl+K is assigned to") && s.contains("Open Command Palette"))
    );
    press_label(&mut h, "Replace Shortcut");
    hint(&mut h, GO, Some("Ctrl+K"));
    hint(&mut h, SPOT, None);
    rich_origin::checked(&mut h, |shell| {
        let guide = super::super::shortcut_routes::guide(&shell.settings);
        assert!(guide.contains("Unassigned opens the Command Palette."));
        assert!(guide.contains("${name}"));
        assert!(shell.settings.apply(
            crate::settings::UI_LANGUAGE,
            None,
            Some(serde_json::json!("zh-CN"))
        ));
    });
    assert!(h.control_labels.values().any(|s| s == "转到行/列 · Ctrl+K"));
    assert!(!h.press("ctrl+g").consumed());
    assert!(h.press("ctrl+w").consumed());
    assert!(h.press("ctrl+k").consumed());
    assert_eq!(h.state().panel, "line");
}
