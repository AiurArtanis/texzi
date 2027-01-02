//! Product commands and Win32 menus share stable IDs from the design registry.
use nsh_core::{
    desktop::MenuRole,
    element::desktop::{MenuItem, set_application_menu},
};
use std::rc::Rc;

pub(super) const SHELL_SHORTCUTS: &[(&str, &str)] = &[
    ("mod+o", "texzi.file.open"),
    ("mod+shift+o", "texzi.folder.open"),
    ("mod+s", "texzi.file.save"),
    ("mod+shift+s", "texzi.file.saveAs"),
    ("f3", "texzi.find.next"),
    ("shift+f3", "texzi.find.previous"),
    ("mod+shift+w", "texzi.window.close"),
    ("mod+shift+n", "texzi.window.new"),
    ("mod+k", "texzi.navigation.spotlight"),
    ("mod+,", "texzi.settings.open"),
    ("alt+p", "texzi.view.openPagedPreview"),
    ("mod+f4", "texzi.tab.close"),
    ("mod+w", "texzi.tab.close"),
    ("mod+shift+t", "texzi.tab.reopenClosed"),
    ("mod+d", "texzi.multicursor.addNext"),
    ("mod+shift+l", "texzi.multicursor.selectAllOccurrences"),
    ("shift+alt+down", "texzi.edit.copyLineDown"),
    ("mod+shift+f", "texzi.find.inFolder"),
    ("mod+\\", "texzi.group.splitRight"),
    ("mod+shift+\\", "texzi.group.splitDown"),
    ("mod+[", "texzi.sidebar.toggle"),
    ("mod+g", "texzi.navigation.gotoLine"),
    ("mod+pagedown", "texzi.tab.next"),
    ("mod+pageup", "texzi.tab.previous"),
    ("mod+tab", "texzi.tab.next"),
    ("mod+shift+tab", "texzi.tab.previous"),
    ("mod+=", "texzi.view.pageZoomIn"),
    ("mod+-", "texzi.view.pageZoomOut"),
    ("mod+0", "texzi.view.pageZoomReset"),
    ("mod+f", "texzi.find.open"),
    ("mod+n", "texzi.file.new"),
    ("alt+z", "texzi.editor.toggleWrap"),
];
pub(super) const MENU_KEY: &str = "f10";

pub(super) const TOOLBOX_GROUPS: &[(&str, &[&str])] = &[
    ("撤销与重做", &["texzi.edit.undo", "texzi.edit.redo"]),
    (
        "剪贴板与选区",
        &[
            "texzi.edit.cut",
            "texzi.edit.copy",
            "texzi.edit.paste",
            "texzi.edit.selectAll",
        ],
    ),
    (
        "文内查找替换",
        &["texzi.find.open", "texzi.tools.formatDocument"],
    ),
];
pub(super) const ZEN_STROKE: &str = "f11";
pub(super) const ZEN_COMMAND: &str = "texzi.view.toggleZen";
pub(super) const TYPEWRITER_COMMAND: &str = "texzi.view.toggleTypewriter";
pub(super) const WRITING_SPOTLIGHT_COMMAND: &str = "texzi.view.toggleWritingSpotlight";
pub(super) const OUTLINE_COMMAND: &str = "texzi.navigation.toggleOutline";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuGroup {
    File,
    Appearance,
    Mode,
}

impl MenuGroup {
    pub(super) const ALL: [Self; 3] = [Self::File, Self::Appearance, Self::Mode];

    pub(super) fn shortcut(self) -> &'static str {
        match self {
            Self::File => "alt+f",
            Self::Appearance => "alt+v",
            Self::Mode => "alt+m",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::File => crate::i18n::text("menu.file"),
            Self::Appearance => crate::i18n::text("menu.appearance"),
            Self::Mode => crate::i18n::text("menu.mode"),
        }
    }

    pub(super) fn title(self) -> &'static str {
        crate::i18n::text(match self {
            Self::File => "menu.file.title",
            Self::Appearance => "menu.appearance.title",
            Self::Mode => "menu.mode.title",
        })
    }

    pub(super) fn position(self) -> f32 {
        self as u8 as f32
    }

    pub(super) fn commands(self) -> &'static [&'static str] {
        match self {
            Self::File => &[
                "texzi.file.new",
                "texzi.file.open",
                "texzi.folder.open",
                "",
                "texzi.file.save",
                "texzi.file.saveAs",
                "texzi.tab.close",
                "",
                "texzi.compare.open",
                "texzi.find.openResultsAsDocument",
            ],
            Self::Appearance => &[
                "texzi.sidebar.toggle",
                OUTLINE_COMMAND,
                "texzi.editor.toggleWrap",
                "",
                "texzi.appearance.light",
                "texzi.appearance.dark",
            ],
            Self::Mode => &[TYPEWRITER_COMMAND, WRITING_SPOTLIGHT_COMMAND, ZEN_COMMAND],
        }
    }
}

const REMOVED_COMMANDS: &[&str] = &[
    "texzi.file.saveWithEncoding",
    "texzi.file.reopenWithEncoding",
    "texzi.file.revert",
    "texzi.file.copyPath",
    "texzi.group.focusDirection",
    "texzi.tab.moveToNewWindow",
    "texzi.tab.copyToNewWindow",
    "texzi.settings.keybindings",
    "texzi.tab.closeOthers",
    "texzi.tab.closeAll",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub id: String,
    pub name: String,
    pub group: String,
    pub keywords: Vec<String>,
    pub keys: Vec<String>,
}

#[cfg(test)]
static REGISTRY_PARSES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn bundled_commands() -> Vec<Command> {
    #[cfg(test)]
    REGISTRY_PARSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let registry: serde_json::Value =
        serde_json::from_str(include_str!("../../../docs/design-v1/data/commands.json"))
            .expect("bundled command registry");
    let mut commands: Vec<_> = registry["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .filter(|c| {
            let id = c["id"].as_str().unwrap();
            !REMOVED_COMMANDS.contains(&id)
                && !matches!(id, "texzi.find.replaceOne" | "texzi.find.replaceAll")
        })
        .map(|c| Command {
            id: c["id"].as_str().unwrap().into(),
            name: c["name"].as_str().unwrap().into(),
            group: c["category"].as_str().unwrap().into(),
            keywords: c["keywords"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|keyword| keyword.as_str().map(str::to_owned))
                .collect(),
            keys: c["defaultKeys"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|k| k.as_str().map(str::to_owned))
                .collect(),
        })
        .collect();
    for (id, name) in [
        ("texzi.help.guide", "使用说明"),
        ("texzi.help.about", "关于 texzi"),
        ("texzi.appearance.light", "浅色主题"),
        ("texzi.appearance.dark", "深色主题"),
        ("texzi.multicursor.clear", "清除额外选区"),
        ("texzi.navigation.spotlight", "打开命令面板"),
        ("texzi.view.openPagedPreview", "只读分页查看"),
    ] {
        commands.push(Command {
            id: id.into(),
            name: name.into(),
            group: "帮助与外观".into(),
            keywords: Vec::new(),
            keys: vec![],
        });
    }
    commands.extend([
        Command {
            id: "texzi.compare.open".into(),
            name: "主动比较文稿".into(),
            group: "文本处理".into(),
            keywords: vec!["Compare documents".into()],
            keys: vec![],
        },
        Command {
            id: "texzi.find.openResultsAsDocument".into(),
            name: "将搜索结果打开为文档".into(),
            group: "文本处理".into(),
            keywords: vec!["Open search results as a document".into()],
            keys: vec![],
        },
        Command {
            id: "texzi.updates.open".into(),
            name: "关于与更新".into(),
            group: "帮助与外观".into(),
            keywords: vec!["Check for updates".into(), "检查更新".into()],
            keys: vec![],
        },
        Command {
            id: "texzi.tools.formatDocument".into(),
            name: "格式化文档".into(),
            group: "文本处理".into(),
            keywords: vec!["JSON JSONL TOML XML".into()],
            keys: vec![],
        },
        Command {
            id: "texzi.text.transform".into(),
            name: "文本处理：预览批量更改".into(),
            group: "文本处理".into(),
            keywords: Vec::new(),
            keys: vec![],
        },
        Command {
            id: "texzi.markdown.toggleSideBySide".into(),
            name: "Markdown 分屏对照（富文本／源码并排）".into(),
            group: "Markdown".into(),
            keywords: vec![
                "Markdown side by side rich source preview".into(),
                "双栏 并排 对照 预览".into(),
            ],
            keys: vec![],
        },
        Command {
            id: crate::rich_commands::EDIT_ROW_SOURCE.into(),
            name: "编辑表格整行源码".into(),
            group: "Markdown".into(),
            keywords: vec!["table row source".into(), "表格 竖线 对齐行".into()],
            keys: vec![],
        },
        Command {
            id: crate::rich_links::OPEN_COMMAND.into(),
            name: "打开当前链接".into(),
            group: "富文本".into(),
            keywords: Vec::new(),
            keys: vec!["Ctrl+Enter".into()],
        },
    ]);
    commands
}

#[cfg(test)]
thread_local! {
    static COMMAND_TABLES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn commands() -> Vec<Command> {
    #[cfg(test)]
    COMMAND_TABLES.set(COMMAND_TABLES.get() + 1);
    // Only the bundled templates are process-wide. Localize each request
    // before its caller applies the current window's shortcut overrides.
    static TEMPLATES: std::sync::OnceLock<Vec<Command>> = std::sync::OnceLock::new();
    let mut commands = TEMPLATES.get_or_init(bundled_commands).clone();
    for command in &mut commands {
        match command.id.as_str() {
            "texzi.sidebar.toggle" => command.name = "显示／隐藏侧边栏".into(),
            "texzi.markdown.toggleSource" => command.name = "切换富文本／纯文本".into(),
            "texzi.settings.open" => command.name = "外观主题设置".into(),
            _ => {}
        }
        command.name =
            crate::i18n::registry_text(&format!("command.{}", command.id), &command.name)
                .to_owned();
        command.group = match command.group.as_str() {
            "编辑" => crate::i18n::text("commandGroup.edit").into(),
            "文件" => crate::i18n::text("commandGroup.file").into(),
            "查找" => crate::i18n::text("commandGroup.find").into(),
            "分屏分窗" => crate::i18n::text("commandGroup.groups").into(),
            "帮助与外观" => crate::i18n::text("commandGroup.help").into(),
            "界面" => crate::i18n::text("commandGroup.interface").into(),
            "大文件" => crate::i18n::text("commandGroup.largeFile").into(),
            "Markdown" => crate::i18n::text("commandGroup.markdown").into(),
            "多光标" => crate::i18n::text("commandGroup.multicursor").into(),
            "导航" => crate::i18n::text("commandGroup.navigation").into(),
            "恢复" => crate::i18n::text("commandGroup.recovery").into(),
            "富文本" => crate::i18n::text("commandGroup.rich").into(),
            "选择" => crate::i18n::text("commandGroup.selection").into(),
            "标签" => crate::i18n::text("commandGroup.tab").into(),
            "文本处理" => crate::i18n::text("commandGroup.text").into(),
            "视图" => crate::i18n::text("commandGroup.view").into(),
            "窗口" => crate::i18n::text("commandGroup.window").into(),
            _ => command.group.clone(),
        };
        match command.id.as_str() {
            "texzi.navigation.spotlight"
            | "texzi.folder.open"
            | "texzi.sidebar.toggle"
            | "texzi.group.splitDown"
            | "texzi.view.openPagedPreview"
            | "texzi.settings.open" => {
                command.keys = SHELL_SHORTCUTS
                    .iter()
                    .filter(|(_, id)| *id == command.id.as_str())
                    .map(|(stroke, _)| shortcut_label(stroke))
                    .collect();
            }
            ZEN_COMMAND => command.keys = vec![shortcut_label(ZEN_STROKE)],
            "texzi.markdown.toggleSource" => command.keys = vec!["Ctrl+E".into()],
            "texzi.navigation.quickOpen"
            | "texzi.commandPalette.open"
            | "texzi.view.toggleFullScreen"
            | "texzi.file.saveAll"
            | "texzi.folder.close" => command.keys.clear(),
            _ => {}
        }
    }
    commands
}

pub fn role(id: &str) -> Option<MenuRole> {
    Some(match id {
        "texzi.edit.undo" => MenuRole::Undo,
        "texzi.edit.redo" => MenuRole::Redo,
        "texzi.edit.cut" => MenuRole::Cut,
        "texzi.edit.copy" => MenuRole::Copy,
        "texzi.edit.paste" | "texzi.edit.pastePlain" => MenuRole::Paste,
        "texzi.edit.selectAll" => MenuRole::SelectAll,
        _ => return None,
    })
}

pub(super) fn shortcut_label(stroke: &str) -> String {
    stroke
        .split('+')
        .map(|part| match part {
            "mod" | "ctrl" => "Ctrl".into(),
            "alt" => "Alt".into(),
            "shift" => "Shift".into(),
            value => value.to_ascii_uppercase(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn key(text: &str) -> Option<String> {
    (!text.contains(' ') && !text.contains("Drag"))
        .then(|| text.to_ascii_lowercase().replace("ctrl", "mod"))
}

pub(super) fn displayed_key(command: &Command) -> Option<&str> {
    match command.id.as_str() {
        "texzi.group.focusIndex" => Some("Ctrl+1 / Ctrl+2"),
        _ => command.keys.first().map(String::as_str),
    }
}

/// Window commands belong to the host rather than the rich text model. The
/// application keymap is independent of menu placement; text-edit roles stay in
/// the currently focused input, and Ctrl+B remains rich bold.
pub fn application_shortcuts() -> Vec<nsh_core::prelude::SharedString> {
    let mut shortcuts = std::collections::BTreeSet::new();
    shortcuts.extend(
        SHELL_SHORTCUTS
            .iter()
            .map(|(stroke, _)| (*stroke).to_owned()),
    );
    shortcuts.insert(MENU_KEY.to_owned());
    shortcuts.insert(ZEN_STROKE.to_owned());
    shortcuts.extend(MenuGroup::ALL.map(|group| group.shortcut().to_owned()));
    for index in 1..=8 {
        shortcuts.insert(format!("mod+{index}"));
    }
    shortcuts.into_iter().map(Into::into).collect()
}

pub fn install(
    bindings: &crate::shortcuts::Shortcuts,
    run: Rc<dyn Fn(&str)>,
    blocked: impl Fn(&str) -> Option<String>,
    checks: &[(&str, bool)],
) {
    set_application_menu(groups(bindings, &run, &blocked, checks));
}

pub(super) fn groups(
    bindings: &crate::shortcuts::Shortcuts,
    run: &Rc<dyn Fn(&str)>,
    blocked: &impl Fn(&str) -> Option<String>,
    checks: &[(&str, bool)],
) -> Vec<MenuItem> {
    // Keep one localized snapshot for this installation, never across windows.
    let commands = bindings.commands();
    MenuGroup::ALL
        .into_iter()
        .map(|group| {
            MenuItem::submenu(
                group.label(),
                group_entries(&commands, group, run, blocked, checks),
            )
        })
        .collect()
}

pub(super) fn entries(
    bindings: &crate::shortcuts::Shortcuts,
    group: MenuGroup,
    run: &Rc<dyn Fn(&str)>,
    blocked: &impl Fn(&str) -> Option<String>,
    checks: &[(&str, bool)],
) -> Vec<MenuItem> {
    group_entries(&bindings.commands(), group, run, blocked, checks)
}

fn group_entries(
    commands: &[Command],
    group: MenuGroup,
    run: &Rc<dyn Fn(&str)>,
    blocked: &impl Fn(&str) -> Option<String>,
    checks: &[(&str, bool)],
) -> Vec<MenuItem> {
    let mut entries = Vec::new();
    let mut separator = false;
    for &id in group.commands() {
        if id.is_empty() {
            separator = !entries.is_empty();
            continue;
        }
        let unavailable = blocked(id).is_some();
        if unavailable && id != ZEN_COMMAND {
            continue;
        }
        if std::mem::take(&mut separator) {
            entries.push(MenuItem::separator());
        }
        let command = commands
            .iter()
            .find(|c| c.id == id)
            .unwrap_or_else(|| panic!("unknown menu command: {id}"));
        let displayed_key = displayed_key(command);
        let mut item = match role(id) {
            Some(role) => MenuItem::role(role).label(command.name.clone()),
            None => {
                let run = run.clone();
                let id = id.to_owned();
                MenuItem::new(command.name.clone()).on_select(move || run(&id))
            }
        };
        if let Some(shortcut) = displayed_key.and_then(key) {
            item = item.shortcut(&shortcut);
        } else if let Some(label) = displayed_key {
            item = item.label(format!("{}\t{label}", command.name));
        }
        if let Some((_, checked)) = checks.iter().copied().find(|(command, _)| *command == id) {
            item = item.checked(checked).disabled(unavailable);
        }
        entries.push(item);
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_application_menu_builds_one_local_command_table() {
        let run: Rc<dyn Fn(&str)> = Rc::new(|_| {});
        let bindings = crate::shortcuts::Shortcuts::default();
        let mut rebound = bindings.clone();
        rebound.0.insert("texzi.file.save", vec!["ctrl+q".into()]);
        for window in [&bindings, &rebound, &bindings] {
            let before = COMMAND_TABLES.get();
            let menu = groups(window, &run, &|_| None, &[]);
            assert_eq!(menu.len(), MenuGroup::ALL.len());
            assert_eq!(COMMAND_TABLES.get() - before, 1);
        }
    }

    #[test]
    fn menu_rebuilds_parse_once_without_sharing_shortcut_overrides() {
        let defaults = crate::shortcuts::Shortcuts::default();
        let mut changed = defaults.clone();
        changed.0.insert("texzi.file.save", vec!["ctrl+q".into()]);
        let save = |bindings: &crate::shortcuts::Shortcuts| {
            bindings
                .commands()
                .into_iter()
                .find(|command| command.id == "texzi.file.save")
                .unwrap()
                .keys
        };
        assert_eq!(save(&defaults), ["Ctrl+S"]);
        assert_eq!(save(&changed), ["Ctrl+Q"]);
        assert_eq!(save(&defaults), ["Ctrl+S"]);
        assert_eq!(
            REGISTRY_PARSES.load(std::sync::atomic::Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn workbench_shortcuts_use_the_final_single_strokes() {
        let required = [
            ("mod+k", "texzi.navigation.spotlight", "Ctrl+K"),
            ("mod+shift+o", "texzi.folder.open", "Ctrl+Shift+O"),
            ("mod+[", "texzi.sidebar.toggle", "Ctrl+["),
            ("mod+shift+\\", "texzi.group.splitDown", "Ctrl+Shift+\\"),
        ];
        let commands = commands();
        for (key, id, label) in required {
            assert!(
                SHELL_SHORTCUTS.contains(&(key, id)),
                "{key} must route to {id}"
            );
            let command = commands.iter().find(|command| command.id == id).unwrap();
            assert_eq!(command.keys, [label]);
            assert_eq!(displayed_key(command), Some(label));
        }
        // The Windows platform reserves F11 in the generic keymap. Its
        // enabled native menu action is the sole accelerator for Zen.
        let zen = commands
            .iter()
            .find(|command| command.id == ZEN_COMMAND)
            .unwrap();
        assert_eq!(zen.name, "切换禅模式");
        assert_eq!(displayed_key(zen), Some("F11"));
        assert!(role(ZEN_COMMAND).is_none());
        for obsolete in ["f11", "f1", "mod+shift+p", "mod+p", "mod+e"] {
            assert!(!SHELL_SHORTCUTS.iter().any(|(key, _)| *key == obsolete));
        }
        for id in [
            "texzi.commandPalette.open",
            "texzi.navigation.quickOpen",
            "texzi.view.toggleFullScreen",
        ] {
            let command = commands.iter().find(|command| command.id == id).unwrap();
            assert!(command.keys.is_empty(), "old shortcut for {id}");
        }
    }
    #[test]
    fn application_shortcuts_keep_window_commands_and_leave_text_roles_to_the_editor() {
        use nsh_core::keymap::Keystroke;
        let strokes: Vec<_> = application_shortcuts()
            .iter()
            .map(|s| Keystroke::parse_with(s, false).expect("valid Windows host shortcut"))
            .collect();
        let contains = |s| strokes.contains(&Keystroke::parse_with(s, false).unwrap());
        for global in [
            "ctrl+o",
            "ctrl+shift+o",
            "ctrl+k",
            "ctrl+[",
            "f11",
            "ctrl+shift+\\",
            "ctrl+1",
            "ctrl+8",
            "ctrl+f4",
            "f10",
            "alt+f",
        ] {
            assert!(
                contains(global),
                "window command {global} must remain reachable in rich text"
            );
        }
        for editor in [
            "ctrl+e",
            "ctrl+p",
            "ctrl+shift+p",
            "f1",
            "ctrl+b",
            "ctrl+i",
            "ctrl+z",
            "ctrl+y",
            "ctrl+shift+z",
            "ctrl+a",
            "ctrl+c",
            "ctrl+x",
            "ctrl+v",
            "escape",
            "enter",
            "backspace",
            "delete",
        ] {
            assert!(
                !contains(editor),
                "host must not take rich editing key {editor}"
            );
        }
    }

    #[test]
    fn every_native_menu_entry_resolves_and_its_accelerator_parses() {
        let commands = commands();
        for (group, expected_count) in MenuGroup::ALL.into_iter().zip([8, 5, 3]) {
            let items = group.commands().iter().filter(|id| !id.is_empty());
            assert_eq!(items.clone().count(), expected_count, "{}", group.label());
            for id in items {
                let command = commands
                    .iter()
                    .find(|c| c.id == *id)
                    .unwrap_or_else(|| panic!("missing command: {id}"));
                assert!(
                    crate::app_shell::supported(id),
                    "expected application command route for {id}"
                );
                if let Some(stroke) = command.keys.first().and_then(|s| key(s)) {
                    nsh_core::desktop::Shortcut::parse(&stroke, false)
                        .unwrap_or_else(|e| panic!("{id}: {e}"));
                }
            }
        }
    }

    #[test]
    fn command_shortcuts_keep_their_bindings_and_placeholders_are_absent() {
        let commands = commands();
        assert!(
            commands
                .iter()
                .all(|command| !REMOVED_COMMANDS.contains(&command.id.as_str()))
        );
        for (key, id) in [
            ("mod+k", "texzi.navigation.spotlight"),
            ("mod+,", "texzi.settings.open"),
            ("alt+p", "texzi.view.openPagedPreview"),
        ] {
            assert!(SHELL_SHORTCUTS.contains(&(key, id)));
            assert!(commands.iter().any(|command| command.id == id));
            assert!(
                MenuGroup::ALL
                    .into_iter()
                    .all(|group| !group.commands().contains(&id))
            );
        }
        let keys = |id: &str| {
            commands
                .iter()
                .find(|command| command.id == id)
                .unwrap()
                .keys
                .as_slice()
        };
        assert_eq!(keys("texzi.markdown.toggleSource"), ["Ctrl+E"]);
        assert!(keys("texzi.file.saveAll").is_empty());
        assert!(keys("texzi.folder.close").is_empty());
        assert_eq!(
            TOOLBOX_GROUPS
                .iter()
                .flat_map(|(_, ids)| ids.iter().copied())
                .collect::<Vec<_>>(),
            [
                "texzi.edit.undo",
                "texzi.edit.redo",
                "texzi.edit.cut",
                "texzi.edit.copy",
                "texzi.edit.paste",
                "texzi.edit.selectAll",
                "texzi.find.open",
                "texzi.tools.formatDocument",
            ]
        );
        assert_eq!(keys("texzi.find.open"), ["Ctrl+F"]);
        assert!(!SHELL_SHORTCUTS.iter().any(|(key, _)| *key == "mod+h"));
        for id in [
            "texzi.find.replaceOpen",
            "texzi.find.replaceOne",
            "texzi.find.replaceAll",
        ] {
            assert!(!commands.iter().any(|command| command.id == id));
        }
        for id in ["texzi.file.saveAll", "texzi.help.guide"] {
            assert!(commands.iter().any(|command| command.id == id));
            assert!(
                MenuGroup::ALL
                    .into_iter()
                    .all(|group| !group.commands().contains(&id))
            );
        }
        let strokes = application_shortcuts();
        for (key, expected) in [
            ("alt+f", true),
            ("alt+e", false),
            ("alt+m", true),
            ("alt+v", true),
            ("alt+s", false),
            ("alt+g", false),
            ("alt+h", false),
        ] {
            assert_eq!(
                strokes.iter().any(|stroke| stroke.as_ref() == key),
                expected,
                "{key}"
            );
        }
    }
}
