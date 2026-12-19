use super::*;
use std::sync::OnceLock;
use windows::{
    Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_WEIGHT_NORMAL, DWriteCreateFactory, IDWriteFactory, IDWriteFont1,
    },
    core::Interface,
};

struct Family {
    title: String,
    mono: bool,
}

// Listbox matches its title. Keep DirectWrite's original index-zero name as
// the sole setting value and search the other localized spelling in the same row.
fn family_title(name: &str, aliases: impl Iterator<Item = String>) -> String {
    let mut title = name.to_owned();
    let mut english = name.is_ascii();
    let mut han = name.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c));
    for alias in aliases {
        if english && han {
            break;
        }
        if alias.trim().is_empty() || alias.chars().any(char::is_control) {
            continue;
        }
        let translated = alias
            .chars()
            .any(|c| ('\u{3400}'..='\u{9fff}').contains(&c));
        if (!english && alias.is_ascii()) || (!han && translated) {
            title.push_str(" · ");
            title.push_str(&alias);
            english |= alias.is_ascii();
            han |= translated;
        }
    }
    title
}

// Keep only family names, never share apartment-bound objects between windows.
fn installed() -> &'static BTreeMap<String, Family> {
    static FAMILIES: OnceLock<BTreeMap<String, Family>> = OnceLock::new();
    FAMILIES.get_or_init(|| enumerate().unwrap_or_default())
}

#[cfg(test)]
pub(super) fn family_for_option(id: &str, title: &str) -> String {
    // Resolve the complete accessible label against the DirectWrite catalog.
    // A middle dot may itself be part of a registered family name.
    let mut entries = installed().iter().filter(|(_, family)| {
        family.title == title && (id != settings::FONT_FAMILY || family.mono)
    });
    let (key, _) = entries
        .next()
        .expect("an installed font for the UIA option");
    assert!(entries.next().is_none(), "ambiguous font title: {title}");
    key.clone()
}

fn enumerate() -> Option<BTreeMap<String, Family>> {
    // SAFETY: DirectWrite owns the collection. Family indices come from that collection,
    // and GetString takes a buffer sized for its UTF-16 result including the terminator.
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let mut collection = None;
        factory
            .GetSystemFontCollection(&mut collection, true)
            .ok()?;
        let collection = collection?;
        let mut families = BTreeMap::new();
        for index in 0..collection.GetFontFamilyCount() {
            let Ok(family) = collection.GetFontFamily(index) else {
                continue;
            };
            let Ok(names) = family.GetFamilyNames() else {
                continue;
            };
            let Ok(len) = names.GetStringLength(0) else {
                continue;
            };
            let mut buf = vec![0; len as usize + 1];
            if names.GetString(0, &mut buf).is_err() {
                continue;
            }
            let Ok(name) = String::from_utf16(&buf[..len as usize]) else {
                continue;
            };
            // Family settings accept comma-delimited stacks. Do not offer a name
            // that would be reinterpreted as multiple families on reopen.
            if name.trim().is_empty() || name.contains(',') || name.chars().any(char::is_control) {
                continue;
            }
            let mono = family
                .GetFirstMatchingFont(
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                )
                .and_then(|face| face.cast::<IDWriteFont1>())
                .is_ok_and(|face| face.IsMonospacedFont().as_bool());
            let title = family_title(
                &name,
                (1..names.GetCount()).filter_map(|index| {
                    let len = names.GetStringLength(index).ok()?;
                    let mut buf = vec![0; len as usize + 1];
                    names.GetString(index, &mut buf).ok()?;
                    String::from_utf16(&buf[..len as usize]).ok()
                }),
            );
            families.insert(name, Family { title, mono });
        }
        Some(families)
    }
}

pub(super) const IDS: [&str; 3] = [
    settings::UI_FONT,
    settings::BODY_FONT,
    settings::FONT_FAMILY,
];

pub(super) fn preview(
    prefs: Rc<settings::Settings>,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
) -> impl IntoElement {
    let stack = move |id: &'static str| {
        let prefs = prefs.clone();
        let state = state.clone();
        move || {
            let value = prefs
                .effective(id, selected_root(&state, root).as_deref())
                .0;
            let value = value.as_str().unwrap();
            match id {
                settings::FONT_FAMILY => settings::source_font_stack(value),
                settings::UI_FONT => nsh_core::element::tokens().font("font-sans").map_or_else(
                    || settings::body_font_stack(value),
                    |family| family.to_string(),
                ),
                _ => settings::body_font_stack(value),
            }
        }
    };
    let sample = |id: &'static str, label: &'static str, size: f32| {
        let family = stack(id);
        text(i18n::text(label))
            .font_family(move || SharedString::from(family()))
            .text_size(px(size))
            .line_height(px(21.0))
    };
    let report = stack(settings::FONT_FAMILY);
    view()
        .test_id("texzi.settings.font-preview")
        .w_full()
        .py(px(14.0))
        .gap(px(6.0))
        .child(
            view()
                .rounded(px(8.0))
                .p(px(10.0))
                .gap(px(5.0))
                .bg(recessed_surface)
                .text_color(|| color("ink-1"))
                .child(sample(settings::UI_FONT, "settings.preview.ui", 13.5))
                .child(sample(settings::BODY_FONT, "settings.preview.prose", 15.0))
                .child(sample(settings::FONT_FAMILY, "settings.preview.mono", 13.0)),
        )
        .child(
            text(move || {
                let resolved = nsh_platform_windows::installed_font_family(&report());
                i18n::format(
                    "settings.currentFont",
                    &[(
                        "font",
                        &resolved
                            .as_deref()
                            .unwrap_or(i18n::text("settings.windowsGlyphFallback")),
                    )],
                )
            })
            .text_size(px(12.5))
            .line_height(px(19.0))
            .text_color(|| color("ink-2")),
        )
        .child(
            text(i18n::text("settings.preview.fallback"))
                .text_size(px(12.5))
                .line_height(px(19.0))
                .text_color(|| color("ink-2")),
        )
}

pub(super) fn control(
    prefs: Rc<settings::Settings>,
    id: &'static str,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
) -> AnyElement {
    dynamic(move || {
        let scope = selected_root(&state, root);
        Some(picker(prefs.clone(), id, state.clone(), root, scope))
    })
    .into_element()
}

fn picker(
    prefs: Rc<settings::Settings>,
    id: &'static str,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
    scope: Option<PathBuf>,
) -> impl IntoElement {
    let read = prefs.clone();
    let read_scope = scope.clone();
    let selected = computed(move || {
        let value = read.effective(id, read_scope.as_deref()).0;
        SharedString::from(value.as_str().unwrap().to_owned())
    });
    let default = settings::definition(id)["default"].as_str().unwrap();
    let default_label = i18n::text("settings.defaultFont");
    let mut items = vec![nsh_base::SelectItem::new(default, default_label)];
    for (name, family) in installed() {
        if name != default && (id != settings::FONT_FAMILY || family.mono) {
            items.push(nsh_base::SelectItem::new(
                name.clone(),
                family.title.clone(),
            ));
        }
    }
    nsh_base::select()
        .items(items)
        .searchable(true)
        .search_accessibility_label(setting_name(id))
        .accessibility_label(setting_name(id))
        .value(move || nsh_base::SelectValue::from(selected.get()))
        .offset(px(4.0))
        .margin(px(8.0))
        .popup_class("rounded-[10px] border border-(--chrome-edge) bg-(--glass-solid) text-(--glass-label)")
        .search_test_id(format!("texzi.settings.fontSearch.{id}"))
        .search_class("h-[30px] shrink-0 pl-[14px] pr-2 text-xs border-b border-(--chrome-edge)")
        .search_placeholder(i18n::text("settings.fontFilter"))
        .empty(view().px(px(14.0)).py(px(8.0)).child(text(i18n::text("settings.fontEmpty"))))
        .list_class("max-h-64 pl-1 pr-[14px] py-1")
        .render_item(|entry: &nsh_base::SelectEntry| {
            view().w_full().min_w(px(0.0)).overflow_hidden()
                .tooltip(nsh_base::tooltip().child(text(entry.title.clone()).max_w(px(320.0))))
                .child(text(entry.title.clone()).number_of_lines(1).text_overflow(nsh_core::EllipsizeMode::Tail).line_height(px(20.0)).text_size(px(12.0)))
        })
        .item_class("h-[30px] items-center rounded-md px-2 text-xs selected:bg-sidebar-accent selected:text-sidebar-accent-foreground focus:bg-sidebar-accent focus:text-sidebar-accent-foreground")
        .trigger(view()
            .h(px(32.0))
            .min_w(px(128.0))
            .max_w(relative(1.0))
            .px(px(10.0))
            .flex_row().items_center().justify_between().gap(px(8.0))
            .app_class(CONTROL_STATES)
            .rounded(px(8.0))
            .border(border_width)
            .border_color(quiet_control_edge)
            .bg(recessed_surface)
            .child(text(move || {
                let value = selected.get();
                if value.as_ref() == default {
                    SharedString::from(default_label)
                } else if installed().contains_key::<str>(&value) {
                    value
                } else {
                    SharedString::from(i18n::format("settings.fontUnavailable", &[("font", &value.to_string())]))
                }
            }).number_of_lines(1).text_overflow(nsh_core::EllipsizeMode::Tail).flex_shrink(1.0).min_w(px(0.0)).text_size(px(12.0)))
            .child(shell_glyph(CHEVRON_DOWN_ICON, 12.0)))
        .on_change(move |value: &Option<SharedString>| {
            let Some(value) = value else { return };
            if !state.can_apply(root) { return; }
            if selected_root(&state, root) != scope {
                prefs.error.set(Some(i18n::text("settings.choiceChanged").into()));
                return;
            }
            prefs.apply(id, scope.as_deref(), Some(Value::String(value.to_string())));
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{editor_owner::NativeView, rich_owner::ModeGate};
    use nsh_core::{ApproxTextEngine, Core, MountItem, element::Root};

    #[test]
    fn localized_font_search_shares_one_candidate_without_changing_the_setting_value() {
        for (primary, alternative) in [
            ("Microsoft YaHei", "微软雅黑"),
            ("微软雅黑", "Microsoft YaHei"),
        ] {
            let title = family_title(
                primary,
                [
                    "".to_owned(),
                    primary.to_owned(),
                    alternative.to_owned(),
                    alternative.to_owned(),
                ]
                .into_iter(),
            );
            let row = nsh_base::SelectItem::new(primary, title);
            assert_eq!(row.value.to_string(), primary);
            assert!(row.title.to_lowercase().contains("ya"));
            assert_eq!(row.title.matches("微软雅黑").count(), 1);
        }
    }

    #[component]
    fn MixedFonts() -> impl IntoElement {
        let source = NativeView::fixture("Body `inline`\n\n```\nfenced\n```");
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        assert!(gate.rich_mode.get());
        view().size_full().child(text("Chrome")).child(
            nsh_base::rich_editor::view::rich_editor()
                .editor(gate.session())
                .classes(crate::app::rich_classes())
                .size_full(),
        )
    }

    #[test]
    fn mounted_ui_body_inline_and_fenced_code_resolve_distinct_families() {
        let mut tokens = crate::origami::initial_tokens();
        tokens.set_font("font-sans", "Segoe UI");
        tokens.set_font("font-body", "Georgia");
        tokens.set_font("font-mono", "Consolas");
        let mut core = Core::new(ApproxTextEngine, size(px(640.0), px(450.0)));
        // mount_root alone does not install the window engine’s initial tokens.
        core.set_tokens(tokens);
        core.mount_root(&Root::of::<MixedFonts>());
        let mut families = BTreeMap::new();
        for _ in 0..8 {
            core.run_component_tasks();
            let Some(batch) = core.commit() else { continue };
            for item in batch.items {
                let MountItem::Text { text, .. } = item else {
                    continue;
                };
                for word in ["Chrome", "Body", "inline", "fenced"] {
                    let Some(pos) = text.text.find(word) else {
                        continue;
                    };
                    let offset = text.text[..pos].encode_utf16().count() as u32;
                    let run = text
                        .spans
                        .iter()
                        .find(|run| (run.start..run.end).contains(&offset))
                        .unwrap();
                    families.insert(
                        word,
                        run.style
                            .font_family
                            .map(|family| family.name().to_string()),
                    );
                }
            }
        }
        for (word, expected) in [
            ("Chrome", "Segoe UI"),
            ("Body", "Georgia"),
            ("inline", "Consolas"),
            ("fenced", "Consolas"),
        ] {
            assert_eq!(
                families.get(word).and_then(|family| family.as_deref()),
                Some(expected),
                "{word}: {families:?}"
            );
        }
    }
}
