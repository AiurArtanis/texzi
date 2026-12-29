//! Texzi chrome strings. A locale belongs to the window's reactive owner.
use nsh_core::prelude::{Memo, effect, global, try_global};
use std::{collections::BTreeMap, fmt::Display, sync::OnceLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Language {
    #[default]
    Chinese,
    English,
}

impl Language {
    pub(crate) fn from_setting(value: Option<&str>) -> Self {
        match value {
            Some("en") => Self::English,
            _ => Self::Chinese,
        }
    }
}

pub(crate) fn provide(language: Memo<Language>) {
    // NSH globals are engine-local. Detached menus and child windows
    // participate in the same preference, without a process-wide singleton.
    let active = global::<Language>();
    active.set(language.get_untracked());
    effect(move || {
        let next = language.get();
        if active.get_untracked() != next {
            active.set(next);
        }
    });
}

pub(crate) fn current() -> Language {
    try_global::<Language>().map_or_else(Language::default, |locale| locale.get())
}

type Catalog = BTreeMap<String, String>;

fn catalog(language: Language) -> &'static Catalog {
    static CHINESE: OnceLock<Catalog> = OnceLock::new();
    static ENGLISH: OnceLock<Catalog> = OnceLock::new();
    let (cell, source) = match language {
        Language::Chinese => (&CHINESE, include_str!("../assets/locales/zh-CN.json")),
        Language::English => (&ENGLISH, include_str!("../assets/locales/en.json")),
    };
    cell.get_or_init(|| serde_json::from_str(source).expect("bundled Texzi UI language resource"))
}

fn lookup(language: Language, key: &str) -> Option<&'static str> {
    translated(catalog(language), key)
}

fn translated<'a>(translations: &'a Catalog, key: &str) -> Option<&'a str> {
    translations
        .get(key)
        .filter(|value| !value.is_empty())
        .or_else(|| catalog(Language::Chinese).get(key))
        .map(String::as_str)
}

pub(crate) fn text(key: &str) -> &'static str {
    lookup(current(), key).unwrap_or("未提供翻译")
}

/// The owning design registry provides the Chinese value for its stable IDs.
pub(crate) fn registry_text<'a>(key: &str, chinese: &'a str) -> &'a str {
    lookup(current(), key).unwrap_or(chinese)
}

pub(crate) fn format(key: &str, values: &[(&str, &dyn Display)]) -> String {
    interpolate(text(key), values)
}

fn interpolate(template: &str, values: &[(&str, &dyn Display)]) -> String {
    use std::fmt::Write as _;
    let mut result = String::new();
    let mut rest = template;
    while let Some((before, opening)) = rest.split_once('{') {
        result.push_str(before);
        let Some((name, following)) = opening.split_once('}') else {
            result.push('{');
            result.push_str(opening);
            return result;
        };
        if let Some((_, value)) = values.iter().find(|(parameter, _)| *parameter == name) {
            let _ = write!(result, "{value}");
        } else {
            result.push('{');
            result.push_str(name);
            result.push('}');
        }
        rest = following;
    }
    result.push_str(rest);
    result
}

/// A queued message keeps its semantic key and data separate so an already
/// visible card can change language without parsing filenames or losing state.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Message {
    Literal(String),
    Resource(&'static str),
    Template(&'static str, Vec<(&'static str, String)>),
}

impl<T: Into<String>> From<T> for Message {
    fn from(value: T) -> Self {
        Self::Literal(value.into())
    }
}

impl Message {
    pub(crate) fn template(key: &'static str, args: &[(&'static str, &dyn Display)]) -> Self {
        Self::Template(
            key,
            args.iter()
                .map(|(name, v)| (*name, v.to_string()))
                .collect(),
        )
    }

    pub(crate) fn render(&self) -> String {
        match self {
            Self::Literal(value) => value.clone(),
            Self::Resource(key) => text(key).to_owned(),
            Self::Template(key, params) => format(
                key,
                &params
                    .iter()
                    .map(|(name, value)| (*name, value as &dyn Display))
                    .collect::<Vec<_>>(),
            ),
        }
    }
}

/// Rebuild only chrome that captures labels during construction.
pub(crate) fn chrome<E: nsh_core::prelude::IntoElement + 'static>(
    build: impl Fn() -> E + 'static,
) -> impl nsh_core::prelude::IntoElement {
    use nsh_core::prelude::{dynamic, untracked};
    dynamic(move || {
        let _ = current();
        untracked(&build)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_language_catalogs_reject_duplicate_keys_before_map_collection() {
        use serde::de::{Deserializer, Error, MapAccess, Visitor};
        struct Unique;
        impl<'de> Visitor<'de> for Unique {
            type Value = ();
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a translation catalog with unique keys")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
                let mut keys = std::collections::HashSet::new();
                while let Some((key, _)) = map.next_entry::<String, String>()? {
                    if !keys.insert(key.clone()) {
                        return Err(M::Error::custom(format!("duplicate key {key}")));
                    }
                }
                Ok(())
            }
        }
        for (locale, json) in [
            ("zh-CN", include_str!("../assets/locales/zh-CN.json")),
            ("en", include_str!("../assets/locales/en.json")),
        ] {
            serde_json::Deserializer::from_str(json)
                .deserialize_map(Unique)
                .unwrap_or_else(|e| panic!("{locale}: {e}"));
        }
    }

    #[test]
    fn ui_language_catalogs_cover_the_registry_and_fall_back_per_key() {
        let chinese = catalog(Language::Chinese);
        let english = catalog(Language::English);
        for key in chinese.keys() {
            let source = &chinese[key];
            let translated = &english[key];
            assert!(
                !source.trim().is_empty() && !translated.trim().is_empty(),
                "{key}"
            );
            let params = |template: &str| {
                let mut params = template
                    .split('{')
                    .skip(1)
                    .map(|s| s.split_once('}').unwrap().0.to_owned())
                    .collect::<Vec<_>>();
                params.sort();
                params
            };
            assert_eq!(params(source), params(translated), "{key}");
        }
        for command in crate::native_menu::commands() {
            let key = format!("command.{}", command.id);
            assert!(english.contains_key(&key), "{key}");
        }
        for id in crate::settings::ENABLED {
            for field in ["name", "description"] {
                let key = format!("setting.{id}.{field}");
                assert!(english.contains_key(&key), "{key}");
            }
        }
        let partial = Catalog::from([
            ("common.save".into(), "Save".into()),
            ("common.cancel".into(), String::new()),
        ]);
        assert_eq!(translated(&partial, "common.save"), Some("Save"));
        assert_eq!(translated(&partial, "common.cancel"), Some("取消"));
        assert_eq!(translated(&partial, "common.settings"), Some("设置"));
        let input = r"C:\稿件\{state}\设置.md";
        assert_eq!(
            interpolate("{name} ({state})", &[("name", &input), ("state", &"Saved")]),
            r"C:\稿件\{state}\设置.md (Saved)"
        );
    }

    #[test]
    fn ui_language_changes_menu_labels_without_rebinding_keys_or_mutating_notice_data() {
        use crate::native_menu::{MenuGroup, commands, displayed_key};
        let runtime = nsh_core::element::Runtime::default();
        let _guard = runtime.enter();
        let locale = global::<Language>();
        let bindings = || {
            commands()
                .into_iter()
                .map(|c| (c.id.clone(), displayed_key(&c).map(str::to_owned)))
                .collect::<Vec<_>>()
        };
        let check_palette = |title: &str, open: &str, writing: &str, mode: &str| {
            let registry = commands();
            let name = |id: &str| registry.iter().find(|c| c.id == id).unwrap().name.as_str();
            assert_eq!(text("spotlight.title"), title);
            assert_eq!(name("texzi.navigation.spotlight"), open);
            assert_eq!(name("texzi.view.toggleWritingSpotlight"), writing);
            assert_eq!(text("writingmodes.spotlightMode"), mode);
        };
        let initial = bindings();
        let path = r"D:\简体中文\{name}·设置.md";
        let notice = Message::template("notice.dismiss", &[("title", &path)]);
        let before = notice.render();
        locale.set(Language::English);
        check_palette(
            "Command Palette",
            "Open Command Palette",
            "Spotlight Writing Mode",
            "Spotlight Mode",
        );
        assert_eq!(
            MenuGroup::ALL.map(|g| (g.title(), g.label(), g.shortcut())),
            [
                ("File", "&File", "alt+f"),
                ("View", "&View", "alt+v"),
                ("Mode", "&Mode", "alt+m")
            ]
        );
        assert_eq!(bindings(), initial);
        assert_ne!(before, notice.render());
        assert!(notice.render().contains(path));
        assert_eq!(Message::from("打开").render(), "打开");
        locale.set(Language::Chinese);
        check_palette("命令面板", "打开命令面板", "聚光灯模式", "聚光灯模式");
        assert_eq!(notice.render(), before);
        assert_eq!(bindings(), initial);
    }
}
