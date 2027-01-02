//! Only user preferences cross machines. This module never serializes a Settings root.
use super::*;
use crate::shortcuts::{self, Shortcuts};
use std::{collections::BTreeMap, io::Read};

const FORMAT: &str = "texzi.preferences";
const LIMIT: usize = 256 * 1024;
const BACKUP: &str = "previousPreferences";
const KEYS: &str = "appShortcuts";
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
    pub(crate) restore: bool,
}

fn local(data: &Value) -> Value {
    let mut fields = json!({});
    for &id in IDS {
        if let Some(value) = scoped_value(&data["user"], id) {
            fields[id] = value;
        }
    }
    // Preserve explicit defaults vs absent entries across a restore.
    json!({"format": FORMAT,"version":1,"settings": fields,"appShortcuts": Shortcuts::read(data).0})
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
    };
    for name in input.as_object().unwrap().keys() {
        if !matches!(name.as_str(), "format" | "version" | "settings" | KEYS) {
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
                let mut value = legacy_outline_range(id, value).unwrap_or_else(|| value.clone());
                if !safe(id, &value) {
                    return Err(INVALID);
                }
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
    let mut next = Shortcuts::read(data);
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
        if next.0[command] != bindings {
            plan.changes
                .push((command, json!(next.0[command]), json!(bindings)));
            next.0.insert(command, bindings);
        }
    }
    let mut seen = BTreeMap::new();
    let global = plan.global.as_str().and_then(shortcuts::canonical);
    let current = Shortcuts::read(data);
    for (id, chords) in &next.0 {
        for chord in chords {
            if global.as_ref() == Some(chord) && !current.0[*id].contains(chord) {
                plan.conflict
                    .push(format!("{chord} · {id} / {BLITZ_SHORTCUT}"));
            }
            if let Some(other) = seen.insert(chord, id) {
                plan.conflict.push(format!("{chord} · {other} / {id}"));
            }
        }
    }
    plan.after[KEYS] = json!(next.0);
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
        if !self.pending.get_untracked().is_empty()
            || !preview.conflict.is_empty()
            || preview.changes.is_empty()
        {
            return Err(STALE);
        }
        let path = self.path.as_deref().ok_or(IO)?;
        let mut stale = false;
        let data = write_locked(path, false, |data| {
            if local(data) != preview.before
                || effective(data, BLITZ_SHORTCUT, None).0 != preview.global
                || data.get(BACKUP) != preview.prior_backup.as_ref()
                || (preview.restore && data.get(BACKUP) != Some(&preview.after))
            {
                stale = true;
                return Err(io::Error::other(STALE));
            }
            for &id in IDS {
                if preview.before["settings"].get(id) != preview.after["settings"].get(id) {
                    change(data, id, None, preview.after["settings"].get(id).cloned())?;
                }
            }
            if preview.before[KEYS] != preview.after[KEYS] {
                let next = Shortcuts::read(&preview.after);
                if json!(next.0) != preview.after[KEYS] {
                    return Err(io::Error::other(INVALID));
                }
                let mut overrides = next.overrides();
                if let Some(old) = data[KEYS].as_object() {
                    for (id, value) in old {
                        if !shortcuts::defaults().contains_key(id.as_str()) {
                            overrides[id] = value.clone();
                        }
                    }
                }
                data[KEYS] = overrides;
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
