//! Application shortcuts belong to commands, never translated labels or physical
//! characters. NSH resolves the same canonical stroke on the active layout.
use crate::native_menu::{self, SHELL_SHORTCUTS, ZEN_COMMAND};
use crate::toolbox_catalog::{self, Group, Needs, Tool};
use nsh_core::{
    keymap::{Key, Keystroke},
    platform::Os,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

pub type Map = BTreeMap<&'static str, Vec<String>>;
pub const MODE: &str = "texzi.markdown.toggleSource";
pub const RICH: &[(&str, &str)] = &[
    ("mod+shift+m", "texzi.markdown.copyMarkdown"),
    ("mod+shift+c", "texzi.markdown.inlineCode"),
    ("mod+b", "texzi.markdown.bold"),
    ("mod+i", "texzi.markdown.italic"),
];
/// Source-editor shortcuts with stable commands exposed by the workbench.
/// Default dispatch stays with the editor so hold/repeat semantics are intact.
pub const SOURCE: &[(&str, &str)] = &[
    ("alt+up", "texzi.edit.moveLineUp"),
    ("alt+down", "texzi.edit.moveLineDown"),
    ("alt+shift+up", "texzi.edit.copyLineUp"),
    ("mod+shift+k", "texzi.edit.deleteLine"),
    ("mod+l", "texzi.selection.line"),
    ("ctrl+alt+up", "texzi.multicursor.above"),
    ("ctrl+alt+down", "texzi.multicursor.below"),
    ("ctrl+u", "texzi.multicursor.undo"),
    ("shift+alt+i", "texzi.multicursor.lineEnds"),
    ("mod+]", "texzi.edit.indent"),
    ("mod+shift+enter", "texzi.edit.insertLineAbove"),
    ("mod+enter", "texzi.edit.insertLineBelow"),
    ("mod+shift+v", "texzi.edit.pastePlain"),
];
pub const FIND: &[(&str, &str)] = &[
    ("alt+enter", "texzi.find.selectAllMatches"),
    ("alt+c", "texzi.find.toggleCase"),
    ("alt+w", "texzi.find.toggleWholeWord"),
    ("alt+r", "texzi.find.toggleRegex"),
    ("alt+l", "texzi.find.toggleSelection"),
    ("mod+shift+1", "texzi.find.replaceOne"),
    ("mod+alt+enter", "texzi.find.replaceAll"),
];
/// Toolbox commands that act on the focused text, so their keys must not fire
/// while a panel or list has the focus. Find commands and whole-document tools
/// answer from anywhere in the window.
pub fn body_tool(id: &str) -> Option<&'static Tool> {
    toolbox_catalog::tool_by_id(id).filter(|tool| {
        tool.group != Group::Find
            && tool.needs != Needs::DataFile
            && !SHELL_SHORTCUTS.iter().any(|(_, owner)| *owner == id)
    })
}

pub const GROUPS: [&str; 8] = [
    "texzi.group.focus1",
    "texzi.group.focus2",
    "texzi.group.focus3",
    "texzi.group.focus4",
    "texzi.group.focus5",
    "texzi.group.focus6",
    "texzi.group.focus7",
    "texzi.group.focus8",
];

pub fn defaults() -> &'static Map {
    static ALL: OnceLock<Map> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut map = Map::new();
        for &(key, id) in SHELL_SHORTCUTS
            .iter()
            .chain(FIND)
            .chain(RICH)
            .chain(SOURCE)
            .chain(&[("mod+e", MODE), ("f11", ZEN_COMMAND)])
        {
            map.entry(id).or_default().push(canonical(key).unwrap());
        }
        for (i, id) in GROUPS.iter().enumerate() {
            map.insert(id, vec![format!("ctrl+{}", i + 1)]);
        }
        for id in [
            "texzi.file.saveAll",
            "texzi.folder.close",
            "texzi.group.joinAll",
            "texzi.view.toggleFullScreen",
            native_menu::OUTLINE_COMMAND,
            native_menu::TYPEWRITER_COMMAND,
            native_menu::WRITING_SPOTLIGHT_COMMAND,
            "texzi.text.transform",
            "texzi.compare.open",
            "texzi.find.openResultsAsDocument",
            "texzi.tools.formatDocument",
            "texzi.updates.open",
            "texzi.help.guide",
            "texzi.help.about",
            "texzi.appearance.light",
            "texzi.appearance.dark",
        ] {
            map.entry(id).or_default();
        }
        for tool in toolbox_catalog::TOOLS {
            map.entry(tool.id).or_default();
        }
        map
    })
}

pub fn canonical(text: &str) -> Option<String> {
    let key = Keystroke::parse_with(text, false).ok()?;
    Some(key.to_string())
}

pub fn allowed(id: &str, text: &str) -> bool {
    let Ok(k) = Keystroke::parse_with(text, false) else {
        return false;
    };
    if text == "f11" {
        return id == ZEN_COMMAND;
    }
    // Reserved editor strokes stay with the one command that ships with them.
    if let Some(&(_, owner)) = SOURCE
        .iter()
        .find(|(stroke, _)| canonical(stroke).as_deref() == Some(text))
        && matches!(text, "ctrl+enter" | "ctrl+shift+enter" | "ctrl+shift+v")
    {
        return id == owner;
    }
    let m = k.modifiers;
    if k.reserved(Os::Windows).is_some()
        || m.cmd
        || k.key.virtual_key().is_none()
        || matches!(k.key, Key::Escape | Key::Backspace)
        || (!m.ctrl && !m.alt && !matches!(k.key, Key::F(_)))
    {
        return false;
    }
    // Keep system navigation, access keys and native text input available.
    !matches!(
        text,
        "alt+tab"
            | "alt+shift+tab"
            | "alt+space"
            | "ctrl+space"
            | "ctrl+shift+space"
            | "alt+f"
            | "alt+v"
            | "alt+m"
            | "f10"
            | "shift+f10"
            | "ctrl+alt+delete"
            | "ctrl+z"
            | "ctrl+shift+z"
            | "ctrl+y"
            | "ctrl+c"
            | "ctrl+x"
            | "ctrl+v"
            | "ctrl+shift+v"
            | "ctrl+a"
            | "ctrl+insert"
            | "ctrl+delete"
            | "ctrl+enter"
            | "ctrl+shift+enter"
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcuts(pub Map);
impl Default for Shortcuts {
    fn default() -> Self {
        Self(defaults().clone())
    }
}
impl Shortcuts {
    pub fn read(data: &serde_json::Value) -> Self {
        let mut result = Self::default();
        let Some(changes) = data["appShortcuts"].as_object() else {
            return result;
        };
        for (id, bound) in &mut result.0 {
            let Some(item) = changes.get(*id) else {
                continue;
            };
            let Some(keys) = item.as_array() else {
                return Self::default();
            };
            if keys.len() > defaults()[id].len().max(1) {
                return Self::default();
            }
            bound.clear();
            for raw in keys {
                let Some(key) = raw.as_str().and_then(canonical) else {
                    return Self::default();
                };
                if !allowed(id, &key) {
                    return Self::default();
                }
                bound.push(key);
            }
        }
        let mut seen = BTreeSet::new();
        if result.0.values().flatten().all(|k| seen.insert(k)) {
            result
        } else {
            Self::default()
        }
    }

    pub fn overrides(&self) -> serde_json::Value {
        serde_json::json!(
            self.0
                .iter()
                .filter(|(id, keys)| defaults()[*id] != **keys)
                .collect::<BTreeMap<_, _>>()
        )
    }
    pub fn labels(&self, id: &str) -> Vec<String> {
        self.0
            .get(id)
            .into_iter()
            .flatten()
            .map(|k| native_menu::shortcut_label(k))
            .collect()
    }
    pub fn apply(&self, commands: &mut [native_menu::Command]) {
        for command in commands {
            if self.0.contains_key(command.id.as_str()) {
                command.keys = self.labels(&command.id);
            } else if command.id == "texzi.group.focusIndex" {
                command.keys = GROUPS[..2].iter().flat_map(|id| self.labels(id)).collect();
            }
        }
    }
    pub fn commands(&self) -> Vec<native_menu::Command> {
        let mut commands = native_menu::commands();
        self.apply(&mut commands);
        commands
    }
    pub fn assign(
        &self,
        id: &'static str,
        keys: Vec<String>,
    ) -> (Self, Vec<(&'static str, String)>) {
        let mut updated = self.clone();
        let mut conflicts = vec![];
        for (&owner, current) in &mut updated.0 {
            if owner != id {
                current.retain(|k| {
                    if keys.contains(k) {
                        conflicts.push((owner, k.clone()));
                        false
                    } else {
                        true
                    }
                });
            }
        }
        updated.0.insert(id, keys);
        (updated, conflicts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{BLITZ_SHORTCUT, Settings};
    #[test]
    fn custom_shortcuts_disk_roundtrip_failure_and_concurrent_settings() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let root =
            std::env::temp_dir().join(format!("texzi-shortcut-prefs-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let first = Settings::update_fixture(path.clone());
        assert!(first.apply(BLITZ_SHORTCUT, None, Some("Ctrl+Alt+F9".into())));
        let old = first.app_shortcuts();
        let (new, conflicts) = old.assign("texzi.navigation.gotoLine", vec!["ctrl+k".into()]);
        assert_eq!(conflicts.len(), 1);
        assert!(first.save_shortcuts(&old, &new));
        let second = Settings::update_fixture(path.clone());
        assert_eq!(second.app_shortcuts(), new);
        assert_eq!(second.effective(BLITZ_SHORTCUT, None).0, "Ctrl+Alt+F9");
        assert!(!second.save_shortcuts(&old, &old));
        assert_eq!(second.app_shortcuts(), new);
        assert!(second.save_shortcuts(&new, &old));
        assert_eq!(Settings::update_fixture(path.clone()).app_shortcuts(), old);
        assert_eq!(second.effective(BLITZ_SHORTCUT, None).0, "Ctrl+Alt+F9");
        std::fs::write(&path, "{bad").unwrap();
        assert!(!second.save_shortcuts(&old, &new));
        assert_eq!(second.app_shortcuts(), old);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "{bad");
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn custom_shortcuts_replacing_a_secondary_binding_keeps_the_other_owner_key() {
        let original = Shortcuts::default();
        let (next, conflicts) = original.assign("texzi.file.new", vec!["ctrl+w".to_owned()]);
        assert_eq!(conflicts, [("texzi.tab.close", "ctrl+w".to_owned())]);
        assert_eq!(next.0["texzi.tab.close"], ["ctrl+f4"]);
        assert_eq!(next.0["texzi.file.new"], ["ctrl+w"]);
        assert_eq!(
            Shortcuts::read(&serde_json::json!({"appShortcuts":next.overrides()})),
            next
        );
        let (restored, conflicts) =
            next.assign("texzi.tab.close", defaults()["texzi.tab.close"].clone());
        assert_eq!(conflicts, [("texzi.file.new", "ctrl+w".to_owned())]);
        assert_eq!(restored.0["texzi.tab.close"], ["ctrl+f4", "ctrl+w"]);
        assert!(restored.0["texzi.file.new"].is_empty());
    }
    #[test]
    fn custom_shortcuts_reject_invalid_duplicates_and_ignore_removed_commands() {
        let upgraded = Shortcuts::read(&serde_json::json!({"appShortcuts": {
            "texzi.blitz.collect": ["ctrl+s"],
            "texzi.compare.open": ["ctrl+alt+f8"]
        }}));
        assert!(!upgraded.0.contains_key("texzi.blitz.collect"));
        assert_eq!(upgraded.0["texzi.compare.open"], ["ctrl+alt+f8"]);
        assert!(
            upgraded
                .commands()
                .iter()
                .all(|c| c.id != "texzi.blitz.collect")
        );
        use serde_json::json;
        for key in [
            "q",
            "shift+b",
            "alt+f4",
            "ctrl+q",
            "ctrl+v",
            "ctrl+k",
            "win+b",
            "escape",
            "ctrl+p ctrl+f",
            "mod+space",
        ] {
            let data = json!({"appShortcuts":{"texzi.navigation.gotoLine":[key]}});
            assert_eq!(Shortcuts::read(&data), Shortcuts::default());
        }
        let data = json!({"appShortcuts":{"texzi.navigation.gotoLine":["Shift+Ctrl+J"],"texzi.tab.closeAll":["ctrl+p"]}});
        let bound = Shortcuts::read(&data);
        assert_eq!(bound.labels("texzi.navigation.gotoLine"), ["Ctrl+Shift+J"]);
        assert!(!bound.0.contains_key("texzi.tab.closeAll"));
        for (id, keys) in defaults() {
            for key in keys {
                assert!(allowed(id, key), "{id} {key}");
            }
        }
    }
}
