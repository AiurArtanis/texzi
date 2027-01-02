//! Application shortcuts belong to commands, never translated labels or physical
//! characters. NSH resolves the same canonical stroke on the active layout.
use crate::native_menu::{self, SHELL_SHORTCUTS, ZEN_COMMAND};
use crate::toolbox_catalog::{self, Group, Needs, Tool};
use nsh_core::{
    keymap::{Key, Keystroke},
    platform::Os,
};
use serde_json::Value;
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
        for tool in toolbox_catalog::TOOLS.iter().filter(|t| t.registered()) {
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
    let Some(default) = defaults().get(id) else {
        return false;
    };
    let Ok(k) = Keystroke::parse_with(text, false) else {
        return false;
    };
    if text == "f11" {
        return id == ZEN_COMMAND;
    }
    // Reserved strokes, Ctrl+Tab among them, stay with the command that ships
    // with them.
    if k.key == Key::Tab || matches!(text, "ctrl+enter" | "ctrl+shift+enter" | "ctrl+shift+v") {
        return default.iter().any(|key| key == text);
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
        "alt+space"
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

const BINDINGS: &str = "appShortcuts";
const UNRESOLVED: &str = "appShortcutsUnresolved";

/// What could not be bound. Nothing here is dropped until the user decides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Unresolved {
    /// Default keys that a binding chosen by the user already uses.
    defaults: Map,
    /// Saved entries with a key that is taken or not allowed, as written.
    saved: BTreeMap<&'static str, Value>,
}

/// One key that its command does not have, and the command that has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub id: &'static str,
    pub key: String,
    pub owner: Option<&'static str>,
    /// The user chose this key. Otherwise it is a default.
    pub saved: bool,
}

/// A key, the command that has it and the one that also wants it.
pub type Clash = (String, &'static str, &'static str);

/// A command, a key that it cannot have yet, and whether the user saved it. It
/// is a default otherwise.
pub type Waiting = (&'static str, String, bool);

/// The bindings in force, and what still waits for a decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcuts(pub Map, Unresolved);
impl Default for Shortcuts {
    fn default() -> Self {
        Self(defaults().clone(), Unresolved::default())
    }
}

/// Adds entries of commands that this version does not know.
fn with_unknown(old: &Value, mut new: Value) -> Value {
    for (id, value) in old.as_object().into_iter().flatten() {
        if !defaults().contains_key(id.as_str()) {
            new[id] = value.clone();
        }
    }
    new
}

fn forget(entries: &mut Value, id: &str) {
    if let Some(entries) = entries.as_object_mut() {
        entries.remove(id);
    }
}

/// Binds the keys of one saved entry that are valid and still free. Returns
/// false when any of them had to be left out.
fn bind(id: &'static str, saved: &Value, table: &mut Map, taken: &mut BTreeSet<String>) -> bool {
    let room = defaults()[id].len().max(1);
    let mut complete = saved.is_array();
    let mut bound: Vec<String> = Vec::new();
    for item in saved.as_array().into_iter().flatten() {
        match item.as_str().and_then(canonical) {
            Some(key) if bound.len() < room && allowed(id, &key) && !taken.contains(&key) => {
                taken.insert(key.clone());
                bound.push(key);
            }
            _ => complete = false,
        }
    }
    if complete || !bound.is_empty() {
        table.insert(id, bound);
    }
    complete
}

impl Shortcuts {
    /// Reads what the user chose first. The defaults of this version then fill
    /// the keys that are left, so a new default never costs a saved binding.
    pub fn read(data: &Value) -> Self {
        let saved = |key: &str| {
            data[key]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(id, value)| Some((*defaults().get_key_value(id.as_str())?.0, value)))
        };
        let mut table = Map::new();
        let mut taken = BTreeSet::new();
        let mut unresolved = Unresolved::default();
        for (id, value) in saved(BINDINGS) {
            if !bind(id, value, &mut table, &mut taken) {
                unresolved.saved.insert(id, value.clone());
            }
        }
        // An entry that had to wait takes effect once its keys are free.
        for (id, value) in saved(UNRESOLVED) {
            if table.contains_key(id) || !bind(id, value, &mut table, &mut taken) {
                unresolved.saved.entry(id).or_insert_with(|| value.clone());
            }
        }
        for (&id, keys) in defaults() {
            if table.contains_key(id) {
                continue;
            }
            let (lost, free): (Vec<_>, Vec<_>) =
                keys.iter().cloned().partition(|key| taken.contains(key));
            if !lost.is_empty() {
                unresolved.defaults.insert(id, lost);
            }
            table.insert(id, free);
        }
        Self(table, unresolved)
    }

    /// Commands that differ from their defaults by the user's choice. A default
    /// that only lost its key is not a choice, so it comes back with the key.
    pub fn overrides(&self) -> Value {
        let chosen = |id: &str, keys: &[String]| {
            // A command that nothing registered has no binding to save.
            let Some(default) = defaults().get(id) else {
                return false;
            };
            let lost = self.1.defaults.get(id);
            !default
                .iter()
                .filter(|key| lost.is_none_or(|lost| !lost.contains(key)))
                .eq(keys)
        };
        serde_json::json!(
            self.0
                .iter()
                .filter(|(id, keys)| chosen(id, keys))
                .collect::<BTreeMap<_, _>>()
        )
    }

    /// Saves the user's choices beside the entries of other versions.
    pub fn write(&self, data: &mut Value) {
        data[BINDINGS] = with_unknown(&data[BINDINGS], self.overrides());
        let waiting = with_unknown(&data[UNRESOLVED], serde_json::json!(self.1.saved));
        if waiting.as_object().is_some_and(|map| !map.is_empty()) {
            data[UNRESOLVED] = waiting;
        } else if let Some(map) = data.as_object_mut() {
            map.remove(UNRESOLVED);
        }
    }

    /// The entries exactly as saved, for a backup or a later comparison.
    pub fn stored(data: &Value) -> Value {
        serde_json::json!({BINDINGS: data[BINDINGS], UNRESOLVED: data[UNRESOLVED]})
    }

    /// Writes entries from [`Self::stored`], [`Self::import`] or
    /// [`Self::restore`]. Reading `data` then gives what `stored` gives.
    pub fn store(data: &mut Value, stored: &Value) {
        for key in [BINDINGS, UNRESOLVED] {
            if !stored[key].is_null() {
                data[key] = stored[key].clone();
            } else if let Some(map) = data.as_object_mut() {
                map.remove(key);
            }
        }
    }

    /// The entries of a backup, beside the current ones of other versions.
    pub fn restore(data: &Value, backup: &Value) -> Value {
        let mut stored = serde_json::json!({});
        for key in [BINDINGS, UNRESOLVED] {
            let known: BTreeMap<_, _> = backup[key]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(id, _)| defaults().contains_key(id.as_str()))
                .collect();
            let empty = known.is_empty() && backup[key].is_null();
            let entries = with_unknown(&data[key], serde_json::json!(known));
            stored[key] = if empty && entries == serde_json::json!({}) {
                Value::Null
            } else {
                entries
            };
        }
        stored
    }

    /// The entries after an import of `wanted`, and the keys that two commands
    /// would share. `wanted` decides about each command in it: nothing that the
    /// command had saved stays behind to wait, even when its keys are the same.
    /// All other entries stay, waiting ones included, and take freed keys as
    /// after any other edit.
    pub fn import(data: &Value, wanted: &Map) -> (Value, Vec<Clash>) {
        let current = Self::read(data);
        let mut stored = Self::stored(data);
        let mut result = current.clone();
        let mut decided = BTreeSet::new();
        loop {
            let open: Vec<_> = wanted
                .iter()
                .filter(|&(id, keys)| {
                    let waits =
                        result.1.saved.contains_key(id) || stored[UNRESOLVED].get(id).is_some();
                    (waits || result.0.get(id) != Some(keys)) && decided.insert(*id)
                })
                .collect();
            if open.is_empty() {
                break;
            }
            for (id, keys) in open {
                if !stored[BINDINGS].is_object() {
                    stored[BINDINGS] = serde_json::json!({});
                }
                stored[BINDINGS][*id] = serde_json::json!(keys);
                forget(&mut stored[UNRESOLVED], id);
            }
            if stored[UNRESOLVED] == serde_json::json!({}) {
                stored[UNRESOLVED] = Value::Null;
            }
            result = Self::read(&stored);
        }

        // What only repeats a default, or a default that lost its key, stays a
        // default. Otherwise it would not come back with the key.
        for id in decided {
            let free = |key: &&String| result.owner(key).is_none_or(|owner| owner == id);
            if defaults()[id].iter().filter(free).eq(&wanted[id]) {
                let mut lean = stored.clone();
                forget(&mut lean[BINDINGS], id);
                if Self::read(&lean).0 == result.0 {
                    stored = lean;
                }
            }
        }

        let mut clashes = Vec::new();
        for (&id, bound) in &result.0 {
            let expected = wanted.get(id).unwrap_or(&current.0[id]);
            for (at, key) in expected.iter().enumerate() {
                let owner = result.owner(key);
                if expected[..at].contains(key) {
                    clashes.push((key.clone(), id, id));
                } else if let Some(owner) = owner.filter(|_| !bound.contains(key)) {
                    clashes.push((key.clone(), owner, id));
                }
            }
        }
        (stored, clashes)
    }

    fn owner(&self, key: &str) -> Option<&'static str> {
        self.0
            .iter()
            .find(|(_, keys)| keys.iter().any(|bound| bound == key))
            .map(|(&owner, _)| owner)
    }

    /// Every key that waits for a decision, for the settings page.
    pub fn conflicts(&self) -> Vec<Conflict> {
        let conflict = |id, key: &str, saved| Conflict {
            id,
            key: key.to_owned(),
            owner: self.owner(key),
            saved,
        };
        let defaults = self
            .1
            .defaults
            .iter()
            .flat_map(|(&id, keys)| keys.iter().map(move |key| conflict(id, key, false)));
        let saved = self.1.saved.iter().flat_map(|(&id, value)| {
            let one = std::slice::from_ref(value);
            let keys = value.as_array().map_or(one, Vec::as_slice);
            keys.iter().map(move |key| {
                let raw = key.as_str().map_or_else(|| key.to_string(), str::to_owned);
                conflict(id, &canonical(&raw).unwrap_or(raw), true)
            })
        });
        defaults
            .chain(saved)
            .filter(|conflict| conflict.owner != Some(conflict.id))
            .collect()
    }

    pub fn waiting(&self) -> BTreeSet<Waiting> {
        self.conflicts()
            .into_iter()
            .map(|conflict| (conflict.id, conflict.key, conflict.saved))
            .collect()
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
    /// Unknown commands leave everything as it is.
    pub fn assign(
        &self,
        id: &'static str,
        keys: Vec<String>,
    ) -> (Self, Vec<(&'static str, String)>) {
        let mut updated = self.clone();
        let mut conflicts = vec![];
        if !defaults().contains_key(id) {
            return (updated, conflicts);
        }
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
        updated.1.saved.remove(id);
        updated.1.defaults.remove(id);
        // Freed keys go back to the commands that were waiting for them.
        let mut data = serde_json::json!({});
        updated.write(&mut data);
        (Self::read(&data), conflicts)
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
            "ctrl+tab",
            "ctrl+shift+tab",
            "alt+tab",
            "win+b",
            "escape",
            "ctrl+p ctrl+f",
            "mod+space",
        ] {
            let data = json!({"appShortcuts":{"texzi.navigation.gotoLine":[key]}});
            let read = Shortcuts::read(&data);
            assert_eq!(read.0, *defaults(), "{key}");
            let mut kept = json!({});
            read.write(&mut kept);
            assert_eq!(kept["appShortcuts"], json!({}), "{key}");
            assert_eq!(
                kept["appShortcutsUnresolved"],
                json!({"texzi.navigation.gotoLine":[key]})
            );
            assert_eq!(read.conflicts().len(), 1);
            let owner = canonical(key).and_then(|key| {
                let holds = |keys: &Vec<String>| keys.contains(&key);
                Some(*defaults().iter().find(|(_, keys)| holds(keys))?.0)
            });
            assert_eq!(read.conflicts()[0].owner, owner, "{key}");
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

    #[test]
    fn upgrades_keep_every_saved_binding_and_report_the_defaults_that_lost() {
        use serde_json::json;
        const TAKEN: &str = "shift+alt+i";
        let ends = "texzi.multicursor.lineEnds";
        let key = canonical(TAKEN).unwrap();
        assert_eq!(defaults()[ends], [key.as_str()]);
        // Saved before the toolbox gave the same key to a new command.
        let mut data = json!({"appShortcuts": {
            "texzi.file.open": [TAKEN],
            "texzi.file.saveAll": ["ctrl+alt+s"],
            "texzi.navigation.gotoLine": ["ctrl+k"],
            "texzi.compare.open": ["ctrl+alt+s"],
            "texzi.future.command": ["ctrl+alt+u"]
        }});
        let read = Shortcuts::read(&data);
        assert_eq!(read.0["texzi.file.open"], [key.as_str()]);
        assert!(read.0[ends].is_empty());
        assert_eq!(read.0["texzi.navigation.gotoLine"], ["ctrl+k"]);
        // Two saved bindings share a key: one stays, the other is reported.
        assert_eq!(read.0["texzi.compare.open"], ["ctrl+alt+s"]);
        assert!(read.0["texzi.file.saveAll"].is_empty());
        let conflicts = read.conflicts();
        let conflict = |id, key: &str, owner, saved| Conflict {
            id,
            key: key.into(),
            owner: Some(owner),
            saved,
        };
        for expected in [
            conflict(ends, &key, "texzi.file.open", false),
            conflict(
                "texzi.file.saveAll",
                "ctrl+alt+s",
                "texzi.compare.open",
                true,
            ),
        ] {
            assert!(conflicts.contains(&expected), "{conflicts:?}");
        }

        // Saving keeps the lost default out of the file and the raw entry in it.
        read.write(&mut data);
        let overrides = &data["appShortcuts"];
        assert!(overrides.get(ends).is_none());
        assert_eq!(overrides["texzi.future.command"], json!(["ctrl+alt+u"]));
        assert_eq!(
            data["appShortcutsUnresolved"],
            json!({"texzi.file.saveAll": ["ctrl+alt+s"]})
        );
        assert_eq!(Shortcuts::read(&data), read);

        // Both come back as soon as their keys are free.
        let (freed, _) = read.assign("texzi.file.open", vec!["ctrl+o".into()]);
        assert_eq!(freed.0[ends], [key.as_str()]);
        let (freed, _) = freed.assign("texzi.compare.open", Vec::new());
        assert_eq!(freed.0["texzi.file.saveAll"], ["ctrl+alt+s"]);
        assert!(freed.conflicts().iter().all(|conflict| !conflict.saved));
    }

    #[test]
    fn unknown_commands_never_get_a_binding() {
        const UNKNOWN: &str = "texzi.test.unregistered";
        let headings = crate::toolbox_catalog::TOOLS
            .iter()
            .filter(|tool| !tool.registered())
            .map(|tool| tool.id);
        let saved = Shortcuts::default();
        for id in headings.chain([UNKNOWN]) {
            assert!(!allowed(id, "ctrl+alt+f8"), "{id}");
            for keys in [vec![], vec!["ctrl+k".to_owned()]] {
                assert_eq!(saved.assign(id, keys), (saved.clone(), vec![]), "{id}");
            }
        }
        // Even a table that already holds one is saved without it.
        let mut table = saved.clone();
        table.0.insert(UNKNOWN, vec!["ctrl+alt+f8".into()]);
        assert_eq!(table.overrides(), serde_json::json!({}));
    }

    #[test]
    fn tab_navigation_keys_stay_with_the_tab_commands() {
        for (key, owner) in [
            ("ctrl+tab", "texzi.tab.next"),
            ("ctrl+shift+tab", "texzi.tab.previous"),
        ] {
            let holders: Vec<_> = defaults()
                .keys()
                .copied()
                .filter(|id| allowed(id, key))
                .collect();
            assert_eq!(holders, [owner]);
        }
    }
}
