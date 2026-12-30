//! Only user preferences cross machines. This module never serializes a Settings root.
use super::*;
use crate::shortcuts::{self, Shortcuts, Waiting};
use std::io::Read;

const FORMAT: &str = "texzi.preferences";
const LIMIT: usize = 256 * 1024;
const BACKUP: &str = "previousPreferences";
const KEYS: &str = "appShortcuts";
/// The saved shortcut entries in the local backup. `KEYS` only has the keys in
/// force, which cannot tell a choice from a default or a waiting entry.
/// Exported packages do not contain it.
const STORED: &str = "storedShortcuts";
// Deliberately independent of ENABLED. Adding a setting never makes it portable.
const IDS: &[&str] = &[
    UI_LANGUAGE,
    THEME,
    PALETTE,
    ICON_EDITION,
    UI_FONT,
    BODY_FONT,
    FONT_FAMILY,
    FONT_SIZE,
    LINE_NUMBERS,
    TAB_DISPLAY_WIDTH,
    WRAP_TEXT,
    WRAP_MARKDOWN,
    WRAP_CODE,
    DEFAULT_ENCODING,
    DEFAULT_EOL,
    MARKDOWN_VIEW,
    LIST_SPACING,
    OUTLINE_RANGE,
    HEADING_NUMBERS,
    FIT_TABLES,
    ORDERED_STYLE,
    MARKDOWN_AUTO_CJK_SPACING,
    MARKDOWN_COMMAND_TRIGGER,
    MARKDOWN_CONTENT_WIDTH,
    WORKBENCH_LAYOUT,
    SPLIT_DIRECTION,
    TAB_CLOSE,
    MINIMAP,
];

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "prefs.invalid";
const IO: &str = "prefs.io";
const STALE: &str = "prefs.changed";

fn font(id: &str) -> bool {
    matches!(id, UI_FONT | BODY_FONT | FONT_FAMILY)
}

fn safe(id: &str, value: &Value) -> bool {
    validate(id, value)
        && (!font(id)
            || value.as_str().is_some_and(|s| {
                s.len() <= 512 && !s.contains(['/', '\\', ':']) && !s.contains("..")
            }))
}

fn package(data: &Value) -> Result<Value> {
    let mut fields = json!({});
    for &id in IDS {
        let value = effective(data, id, None).0;
        if !safe(id, &value) {
            return Err(INVALID);
        }
        fields[id] = value;
    }
    Ok(json!({"format": FORMAT, "version": 1, "settings": fields,
        "appShortcuts": Shortcuts::read(data).0}))
}

// Reject duplicate setting, command, and envelope keys. A conflicting earlier
// value must never disappear silently between file selection and preview.
fn decode(buf: &[u8]) -> Result<Value> {
    use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, Visitor};
    struct Object(bool);
    impl<'de> DeserializeSeed<'de> for Object {
        type Value = Value;
        fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
            d.deserialize_map(self)
        }
    }
    impl<'de> Visitor<'de> for Object {
        type Value = Value;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("preference object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
            let mut object = serde_json::Map::new();
            while let Some(key) = map.next_key::<String>()? {
                if object.contains_key(&key) || object.len() >= 512 {
                    return Err(A::Error::custom(INVALID));
                }
                let value = if self.0 && matches!(key.as_str(), "settings" | KEYS) {
                    map.next_value_seed(Object(false))?
                } else {
                    map.next_value::<Value>()?
                };
                object.insert(key, value);
            }
            Ok(Value::Object(object))
        }
    }
    let mut de = serde_json::Deserializer::from_slice(buf);
    let value = Object(true).deserialize(&mut de).map_err(|_| INVALID)?;
    de.end().map_err(|_| INVALID)?;
    Ok(value)
}

pub(crate) fn load(path: PathBuf) -> Result<Value> {
    let mut buf = Vec::new();
    let file = fs::File::open(path).map_err(|_| IO)?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(IO);
    }
    file.take(LIMIT as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| IO)?;
    if buf.len() > LIMIT {
        return Err(INVALID);
    }
    decode(&buf)
}

pub(crate) fn export(path: PathBuf, package: Value) -> Result<()> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        || path
            .file_name()
            .is_none_or(|s| s.to_string_lossy().contains(':'))
    {
        return Err("prefs.newFile");
    }
    let bytes = serde_json::to_vec_pretty(&package).map_err(|_| INVALID)?;
    if bytes.len() > LIMIT {
        return Err(INVALID);
    }
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                "prefs.newFile"
            } else {
                IO
            }
        })?;
    out.write_all(&bytes)
        .and_then(|_| out.sync_all())
        .map_err(|_| IO)
}

#[derive(Clone, PartialEq)]
pub(crate) struct Preview {
    before: Value,
    prior_backup: Option<Value>,
    global: Value,
    after: Value,
    pub(crate) changes: Vec<(&'static str, Value, Value)>,
    pub(crate) skipped: Vec<String>,
    pub(crate) missing: Vec<String>,
    pub(crate) conflict: Vec<String>,
    /// Keys that stop waiting, and keys that will wait from now on.
    pub(crate) cleared: Vec<Waiting>,
    pub(crate) waiting: Vec<Waiting>,
    pub(crate) restore: bool,
}

impl Preview {
    /// Entries that only wait count as well, and so does the way they are saved.
    pub(crate) fn changes_anything(&self) -> bool {
        !self.changes.is_empty() || self.before[STORED] != self.after[STORED]
    }

    pub(crate) fn can_apply(&self) -> bool {
        self.conflict.is_empty() && self.changes_anything()
    }
}

fn local(data: &Value) -> Value {
    let mut fields = json!({});
    for &id in IDS {
        if let Some(value) = scoped_value(&data["user"], id) {
            fields[id] = value;
        }
    }
    // Preserve explicit defaults vs absent entries across a restore.
    json!({"format": FORMAT,"version":1,"settings": fields,
        KEYS: Shortcuts::read(data).0, STORED: Shortcuts::stored(data)})
}

fn plan(
    data: &Value,
    input: &Value,
    restore: bool,
    available: impl Fn(&str) -> bool,
) -> Result<Preview> {
    if input["format"] != FORMAT || input["version"].as_u64() != Some(1) {
        return Err("prefs.version");
    }
    let fields = input["settings"].as_object().ok_or(INVALID)?;
    let keys = input[KEYS].as_object().ok_or(INVALID)?;
    if fields.len() + keys.len() > 512 || input.as_object().ok_or(INVALID)?.len() > 64 {
        return Err(INVALID);
    }
    let before = local(data);
    let mut plan = Preview {
        after: before.clone(),
        prior_backup: data.get(BACKUP).cloned(),
        global: effective(data, BLITZ_SHORTCUT, None).0,
        before,
        restore,
        changes: Vec::new(),
        skipped: Vec::new(),
        missing: Vec::new(),
        conflict: Vec::new(),
        cleared: Vec::new(),
        waiting: Vec::new(),
    };
    for name in input.as_object().unwrap().keys() {
        if !matches!(name.as_str(), "format" | "version" | "settings" | KEYS)
            && !(restore && name == STORED)
        {
            plan.skipped.push(name.clone());
        }
    }
    for name in fields.keys() {
        if !IDS.contains(&name.as_str()) {
            plan.skipped.push(name.clone());
        }
    }
    for &id in IDS {
        let old = effective(data, id, None).0;
        let next = match fields.get(id) {
            None if !restore => continue,
            None => {
                plan.after["settings"].as_object_mut().unwrap().remove(id);
                definition(id)["default"].clone()
            }
            Some(value) => {
                if !safe(id, value) {
                    return Err(INVALID);
                }
                let mut value = value.clone();
                if font(id) {
                    let stack = value.as_str().ok_or(INVALID)?;
                    let missing = |name: &str| name != "system" && !available(name);
                    let names = stack.split(',').map(str::trim).collect::<Vec<_>>();
                    let absent = names
                        .iter()
                        .filter(|name| missing(name))
                        .collect::<Vec<_>>();
                    if !absent.is_empty() {
                        plan.missing
                            .extend(absent.iter().map(|name| name.to_string()));
                        if !restore && absent.len() == names.len() {
                            value = definition(id)["default"].clone();
                        }
                    }
                }
                if restore || value != old {
                    plan.after["settings"][id] = value.clone();
                }
                value
            }
        };
        if plan.before["settings"].get(id) != plan.after["settings"].get(id) {
            plan.changes.push((id, old, next));
        }
    }
    let mut wanted = shortcuts::Map::new();
    for (id, raw) in keys {
        let Some((&command, defaults)) = shortcuts::defaults().get_key_value(id.as_str()) else {
            plan.skipped.push(id.clone());
            continue;
        };
        let raw = raw.as_array().ok_or(INVALID)?;
        if raw.len() > defaults.len().max(1) {
            return Err(INVALID);
        }
        let mut bindings = Vec::new();
        for item in raw {
            let chord = item
                .as_str()
                .and_then(shortcuts::canonical)
                .ok_or(INVALID)?;
            if !shortcuts::allowed(command, &chord) {
                plan.conflict.push(format!("{command} · {chord}"));
            }
            bindings.push(chord);
        }
        wanted.insert(command, bindings);
    }
    // Applying writes `stored` as it is, so the preview reads it the same way.
    let stored = match input.get(STORED).filter(|_| restore) {
        Some(backup) => Shortcuts::restore(data, backup),
        None => {
            let (stored, clashes) = Shortcuts::import(data, &wanted);
            for (chord, owner, id) in clashes {
                plan.conflict.push(format!("{chord} · {owner} / {id}"));
            }
            stored
        }
    };
    let (current, next) = (Shortcuts::read(data), Shortcuts::read(&stored));
    let global = plan.global.as_str().and_then(shortcuts::canonical);
    for (&id, chords) in &next.0 {
        let old = &current.0[id];
        if old != chords {
            plan.changes.push((id, json!(old), json!(chords)));
        }
        for chord in chords {
            if global.as_ref() == Some(chord) && !old.contains(chord) {
                plan.conflict
                    .push(format!("{chord} · {id} / {BLITZ_SHORTCUT}"));
            }
        }
    }
    let (old, new) = (current.waiting(), next.waiting());
    plan.cleared = old.difference(&new).cloned().collect();
    plan.waiting = new.difference(&old).cloned().collect();
    plan.after[KEYS] = json!(next.0);
    plan.after[STORED] = stored;
    Ok(plan)
}

impl Settings {
    pub(crate) fn export_preferences(&self) -> Result<Value> {
        package(&self.data.get_untracked())
    }

    pub(crate) fn has_backup(&self) -> bool {
        self.data.with(|data| data.get(BACKUP).is_some())
    }

    pub(crate) fn preview_preferences(&self, file: Option<Value>) -> Result<Preview> {
        let current = self.data.get_untracked();
        let source = file
            .as_ref()
            .or_else(|| current.get(BACKUP))
            .ok_or(INVALID)?;
        plan(&current, source, file.is_none(), |family| {
            nsh_platform_windows::installed_font_family(family).is_some()
        })
    }

    pub(crate) fn apply_preferences(&self, preview: &Preview) -> Result<()> {
        if !self.pending.get_untracked().is_empty() || !preview.can_apply() {
            return Err(STALE);
        }
        let path = self.path.as_deref().ok_or(IO)?;
        let mut stale = false;
        let data = write_locked(path, false, |data| {
            if local(data) != preview.before
                || effective(data, BLITZ_SHORTCUT, None).0 != preview.global
                || data.get(BACKUP) != preview.prior_backup.as_ref()
            {
                stale = true;
                return Err(io::Error::other(STALE));
            }
            for &id in IDS {
                if preview.before["settings"].get(id) != preview.after["settings"].get(id) {
                    change(data, id, None, preview.after["settings"].get(id).cloned())?;
                }
            }
            if preview.before[STORED] != preview.after[STORED] {
                Shortcuts::store(data, &preview.after[STORED]);
            }
            if json!(Shortcuts::read(data).0) != preview.after[KEYS] {
                return Err(io::Error::other(INVALID));
            }
            data[BACKUP] = preview.before.clone();
            Ok(())
        })
        .map_err(|_| if stale { STALE } else { IO })?;
        self.data.set(data);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MODE: &str = shortcuts::MODE;

    #[test]
    fn preferences_export_uses_a_closed_list_and_rejects_paths_in_fonts() {
        let mut data = empty();
        data["user"] = json!({
            BLITZ_SHORTCUT:"Ctrl+Alt+F9", UPDATE_CHECK_ON_STARTUP:false, RESTORE:true,
            "device":"private","extra":"private", BODY_FONT:"My Font"
        });
        data["folders"] = json!({"C:/private":{"work":"private"}});
        data["updatePreferences"] = json!({"stagingDirectory":"private"});
        data["appShortcuts"] = json!({MODE:[],"unknown":"private"});
        let result = package(&data).unwrap();
        for secret in [
            "private",
            BLITZ_SHORTCUT,
            UPDATE_CHECK_ON_STARTUP,
            RESTORE,
            "Ctrl+Alt+F9",
        ] {
            assert!(!result.to_string().contains(secret));
        }
        assert_eq!(result[KEYS][MODE], json!([]));
        assert_eq!(result["settings"][BODY_FONT], "My Font");
        let round = plan(&data, &result, false, |_| true).unwrap();
        assert!(round.changes.is_empty() && round.conflict.is_empty());
        data["user"][BODY_FONT] = json!(r"C:\private\font");
        assert!(package(&data).is_err());
    }

    #[test]
    fn preferences_preview_reports_unknowns_fallback_and_conflicts_without_mutation() {
        for invalid in [
            r#"{"version":2,"version":1}"#,
            r#"{"settings":{"editor.fontSize":14,"editor.fontSize":20}}"#,
            r#"{"appShortcuts":{"id":[],"id":[]}}"#,
            r#"{} {}"#,
        ] {
            assert!(decode(invalid.as_bytes()).is_err());
        }
        let data = empty();
        let mut input = package(&data).unwrap();
        input["unknown"] = json!(1);
        input["settings"][BLITZ_SHORTCUT] = json!("Ctrl+Alt+F9");
        input["settings"][BODY_FONT] = json!("Absent Family");
        input[KEYS]["future"] = json!([]);
        input[KEYS][MODE] = json!(["ctrl+w"]);
        let p = plan(&data, &input, false, |family| family != "Absent Family").unwrap();
        let none_installed = plan(&data, &input, false, |_| false).unwrap();
        assert_eq!(
            none_installed.missing,
            ["Absent Family", "Cascadia Mono", "Consolas"]
        );
        assert_eq!(p.skipped.len(), 3);
        assert_eq!(p.missing, ["Absent Family"]);
        assert!(!p.conflict.is_empty());
        assert_eq!(p.after["settings"].get(BODY_FONT), None);
        assert_eq!(data, empty());
        let mut custom = empty();
        custom["user"][BLITZ_SHORTCUT] = json!("Ctrl+Alt+F9");
        input[KEYS][MODE] = json!(["Ctrl+Alt+F9"]);
        assert!(
            !plan(&custom, &input, false, |_| true)
                .unwrap()
                .conflict
                .is_empty()
        );
        input["version"] = json!(2);
        assert!(plan(&data, &input, false, |_| true).is_err());
        input["version"] = json!(1);
        input["settings"][FONT_SIZE] = json!("16");
        assert!(plan(&data, &input, false, |_| true).is_err());
    }

    /// Applies `keys` to `data`, checks that the file reads back as the preview
    /// showed and that a restore returns every entry, and gives both states.
    fn import(name: &str, data: &Value, keys: Value) -> (Preview, Value) {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let root = std::env::temp_dir().join(format!("texzi-pref-{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        fs::write(&path, serde_json::to_vec(data).unwrap()).unwrap();
        let settings = Settings::update_fixture(path.clone());
        let mut input = package(data).unwrap();
        input[KEYS] = keys;
        let preview = settings.preview_preferences(Some(input)).unwrap();
        assert!(preview.conflict.is_empty(), "{:?}", preview.conflict);
        let mut shown = Shortcuts::read(data).0;
        for (id, old, new) in &preview.changes {
            assert_eq!(json!(shown[id]), *old);
            shown.insert(id, serde_json::from_value(new.clone()).unwrap());
        }
        settings.apply_preferences(&preview).unwrap();
        let applied = read(&path).unwrap();
        assert_eq!(Shortcuts::read(&applied).0, shown);
        assert_eq!(settings.app_shortcuts().0, shown);
        let mut waiting = Shortcuts::read(data).waiting();
        waiting.retain(|key| !preview.cleared.contains(key));
        waiting.extend(preview.waiting.iter().cloned());
        assert_eq!(Shortcuts::read(&applied).waiting(), waiting);

        let restore = settings.preview_preferences(None).unwrap();
        settings.apply_preferences(&restore).unwrap();
        let restored = read(&path).unwrap();
        assert_eq!(Shortcuts::stored(&restored), Shortcuts::stored(data));
        fs::remove_dir_all(root).unwrap();
        (preview, applied)
    }

    /// The bindings of a package that lists every command.
    fn all(data: &Value, keys: Value) -> Value {
        let mut table = package(data).unwrap()[KEYS].take();
        for (id, value) in keys.as_object().unwrap() {
            table[id] = value.clone();
        }
        table
    }

    const OPEN: &str = "texzi.file.open";
    const SAVE_ALL: &str = "texzi.file.saveAll";
    const WAITING: &str = "appShortcutsUnresolved";

    #[test]
    fn preferences_import_keeps_entries_that_wait_for_a_decision() {
        // Not saved since the upgrade, so the entry is still where it was.
        let mut data = empty();
        data[KEYS] = json!({OPEN: ["ctrl+tab"], "future": ["ctrl+k"]});
        let keys = json!({SAVE_ALL: ["ctrl+alt+s"]});
        let (preview, applied) = import("part", &data, keys.clone());
        assert_eq!(preview.changes.len(), 1);
        assert!(preview.cleared.is_empty() && preview.waiting.is_empty());
        assert_eq!(applied[KEYS][OPEN], json!(["ctrl+tab"]));
        assert_eq!(applied[KEYS]["future"], json!(["ctrl+k"]));
        let conflicts = Shortcuts::read(&applied).conflicts();
        assert!(conflicts.iter().any(|conflict| conflict.id == OPEN));

        // A package that lists the command with the same keys replaces it.
        let (preview, applied) = import("all", &data, all(&data, keys));
        assert_eq!(preview.changes.len(), 1);
        assert_eq!(preview.cleared, [(OPEN, "ctrl+tab".to_owned(), true)]);
        assert!(applied[KEYS].get(OPEN).is_none());
        assert_eq!(applied[KEYS]["future"], json!(["ctrl+k"]));

        // The package decides about a command that it changes.
        let (_, applied) = import("decided", &data, json!({OPEN: ["ctrl+alt+o"]}));
        assert_eq!(applied[KEYS][OPEN], json!(["ctrl+alt+o"]));
        assert!(Shortcuts::read(&applied).conflicts().is_empty());
    }

    #[test]
    fn preferences_import_shows_an_entry_that_takes_a_freed_key() {
        let mut data = empty();
        data[KEYS] = json!({SAVE_ALL: ["ctrl+alt+s"]});
        data[WAITING] = json!({OPEN: ["ctrl+alt+s"]});
        assert_eq!(Shortcuts::read(&data).0[OPEN], ["ctrl+o"]);
        let (preview, applied) = import("freed", &data, json!({SAVE_ALL: []}));
        let shown = |id| preview.changes.iter().find(|change| change.0 == id);
        assert_eq!(shown(OPEN).unwrap().2, json!(["ctrl+alt+s"]));
        assert_eq!(shown(SAVE_ALL).unwrap().2, json!([]));
        assert_eq!(Shortcuts::read(&applied).0[OPEN], ["ctrl+alt+s"]);

        // A package that lists the waiting command decides about it as well.
        let keys = all(&data, json!({SAVE_ALL: []}));
        let (preview, applied) = import("listed", &data, keys);
        assert_eq!(preview.changes.len(), 1);
        assert_eq!(Shortcuts::read(&applied).0[OPEN], ["ctrl+o"]);
        assert!(
            applied
                .get(WAITING)
                .is_none_or(|map| map.get(OPEN).is_none())
        );
    }

    /// The key of another command keeps `OPEN` waiting behind its default.
    fn blocked() -> Value {
        let mut data = empty();
        data[KEYS] = json!({SAVE_ALL: ["ctrl+alt+s"]});
        data[WAITING] = json!({OPEN: ["ctrl+alt+s"], "future": ["ctrl+k"]});
        data
    }

    #[test]
    fn preferences_import_of_the_same_keys_still_ends_the_waiting() {
        let data = blocked();
        // Nothing but the waiting entry changes, and the preview says so.
        let (preview, applied) = import("same", &data, all(&data, json!({})));
        assert!(preview.changes.is_empty() && preview.waiting.is_empty());
        assert_eq!(preview.cleared, [(OPEN, "ctrl+alt+s".to_owned(), true)]);
        assert_eq!(applied[WAITING], json!({"future": ["ctrl+k"]}));

        // Freeing the key later does not bring the old entry back.
        let (freed, _) = Shortcuts::read(&applied).assign(SAVE_ALL, vec![]);
        assert_eq!(freed.0[OPEN], ["ctrl+o"]);
        let again = package(&applied).unwrap();
        let again = plan(&applied, &again, false, |_| true).unwrap();
        assert!(!again.changes_anything());
    }

    #[test]
    fn preferences_restore_an_entry_that_only_waits() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let root = std::env::temp_dir().join(format!("texzi-pref-only-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let data = blocked();
        fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        let settings = Settings::update_fixture(path.clone());
        let mut input = package(&data).unwrap();
        input[KEYS] = json!({OPEN: ["ctrl+alt+o"]});
        let preview = settings.preview_preferences(Some(input)).unwrap();
        settings.apply_preferences(&preview).unwrap();

        // The user goes back to the key that was in force before the import.
        let old = settings.app_shortcuts();
        let (new, _) = old.assign(OPEN, vec!["ctrl+o".into()]);
        assert!(settings.save_shortcuts(&old, &new));
        assert_eq!(settings.app_shortcuts().0, Shortcuts::read(&data).0);

        let restore = settings.preview_preferences(None).unwrap();
        assert!(restore.changes.is_empty() && restore.cleared.is_empty());
        assert_eq!(restore.waiting, [(OPEN, "ctrl+alt+s".to_owned(), true)]);
        settings.apply_preferences(&restore).unwrap();
        let restored = read(&path).unwrap();
        assert_eq!(Shortcuts::stored(&restored), Shortcuts::stored(&data));
        // Restoring once more goes back again.
        assert!(settings.preview_preferences(None).unwrap().can_apply());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preferences_go_stale_when_a_waiting_entry_changes() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let root = std::env::temp_dir().join(format!("texzi-pref-stale-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let mut data = empty();
        fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        let settings = Settings::update_fixture(path.clone());
        let mut input = package(&data).unwrap();
        input[KEYS] = json!({SAVE_ALL: ["ctrl+alt+s"]});
        let preview = settings.preview_preferences(Some(input)).unwrap();
        // The keys in force stay the same, so only the raw entries tell.
        data[KEYS] = json!({OPEN: ["ctrl+tab"]});
        assert_eq!(Shortcuts::read(&data).0, Shortcuts::read(&empty()).0);
        fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(settings.apply_preferences(&preview).is_err());
        assert_eq!(read(&path).unwrap(), data);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preferences_import_leaves_a_suppressed_default_a_default() {
        let ends = "texzi.multicursor.lineEnds";
        let key = shortcuts::defaults()[ends][0].clone();
        let (preview, applied) = import(
            "default",
            &empty(),
            all(&empty(), json!({OPEN: [key.clone()], ends: []})),
        );
        assert_eq!(preview.changes.len(), 2);
        assert!(applied[KEYS].get(ends).is_none());
        let (freed, _) = Shortcuts::read(&applied).assign(OPEN, vec!["ctrl+o".into()]);
        assert_eq!(freed.0[ends], [key]);
    }

    #[test]
    fn preferences_import_refuses_a_key_of_another_saved_binding() {
        let mut data = empty();
        data[KEYS] = json!({OPEN: ["ctrl+alt+s"]});
        let mut input = package(&data).unwrap();
        input[KEYS] = json!({SAVE_ALL: ["ctrl+alt+s"]});
        let clash = plan(&data, &input, false, |_| true).unwrap();
        assert!(!clash.conflict.is_empty());
        // A package made elsewhere cannot smuggle in the raw entries.
        input[KEYS] = json!({});
        input[STORED] = json!({KEYS: {OPEN: ["ctrl+alt+p"]}});
        let ignored = plan(&data, &input, false, |_| true).unwrap();
        assert!(ignored.changes.is_empty());
        assert_eq!(ignored.skipped, [STORED]);
        assert!(package(&data).unwrap().get(STORED).is_none());
    }

    #[test]
    fn preferences_import_and_restore_one_transaction_preserving_local_data_and_cleared_hotkey() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let root = std::env::temp_dir().join(format!("texzi-pref-transfer-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let mut data = empty();
        data["user"] = json!({FONT_SIZE:16,BLITZ_SHORTCUT:"","deviceOnly":true});
        data["folders"] = json!({"private":{FONT_SIZE:19}});
        data[KEYS] = json!({"future":["ctrl+k"]});
        fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        let settings = Settings::update_fixture(path.clone());
        let mut input = package(&data).unwrap();
        input["settings"][FONT_SIZE] = json!(21);
        input["settings"][BLITZ_SHORTCUT] = json!("Ctrl+Win+B");
        input[KEYS][MODE] = json!([]);
        let file = root.join("prefs.json");
        export(file.clone(), input.clone()).unwrap();
        assert!(export(file.clone(), json!({})).is_err());
        assert_eq!(load(file.clone()).unwrap(), input);
        let preview = plan(&data, &input, false, |_| true).unwrap();
        assert!(preview.conflict.is_empty());
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("settings.lock"))
            .unwrap();
        lock.lock().unwrap();
        assert!(settings.apply_preferences(&preview).is_err());
        drop(lock);
        assert_eq!(read(&path).unwrap(), data);
        assert_eq!(settings.effective(FONT_SIZE, None).0, 16);
        assert!(!settings.has_backup());
        settings.apply_preferences(&preview).unwrap();
        let applied = read(&path).unwrap();
        assert_eq!(applied["user"][BLITZ_SHORTCUT], "");
        assert_eq!(applied["user"][FONT_SIZE], 21);
        assert_eq!(applied[KEYS][MODE], json!([]));
        assert_eq!(applied[KEYS]["future"], json!(["ctrl+k"]));
        assert_eq!(applied["folders"], data["folders"]);
        assert!(settings.has_backup());
        assert!(settings.apply_preferences(&preview).is_err());
        let reopened = Settings::update_fixture(path.clone());
        let restore = reopened.preview_preferences(None).unwrap();
        write(&path, |d| {
            d["user"][FONT_SIZE] = json!(20);
            Ok(())
        })
        .unwrap();
        assert!(reopened.apply_preferences(&restore).is_err());
        assert_eq!(read(&path).unwrap()["user"][FONT_SIZE], 20);
        reopened.refresh();
        let restore = reopened.preview_preferences(None).unwrap();
        reopened.apply_preferences(&restore).unwrap();
        let restored = read(&path).unwrap();
        assert_eq!(restored["user"], data["user"]);
        assert_eq!(restored[KEYS], data[KEYS]);
        fs::write(&file, b"{").unwrap();
        assert!(load(file.clone()).is_err());
        fs::write(&file, vec![b' '; LIMIT + 1]).unwrap();
        assert!(load(file.clone()).is_err());
        for item in [file, path, root.join("settings.lock")] {
            fs::remove_file(item).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }
}
