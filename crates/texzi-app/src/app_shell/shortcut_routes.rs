//! Bind per-window effects so a settings commit retires the previous keymap
//! together with its callbacks. Native F11 is handled by the application menu.
use super::*;
use crate::shortcuts::{FIND, GROUPS, MODE, RICH, SOURCE, Shortcuts, body_tool, defaults};
use crate::toolbox_catalog::View;

/// The view that owns the key also decides whether the rich editor must give
/// up its own binding for the same command.
fn works_in(id: &str, rich: bool) -> bool {
    body_tool(id).is_none_or(|tool| match tool.view {
        View::Plain => !rich,
        View::Rich => rich,
        View::Leaf | View::Semantic | View::Any => true,
    })
}

pub(super) fn rich_keys(table: &Shortcuts) -> Vec<SharedString> {
    let mut keys = crate::native_menu::application_shortcuts();
    keys.push("mod+e".into());
    for (&id, strokes) in &table.0 {
        let source = SOURCE.iter().any(|&(_, command)| id == command);
        if FIND.iter().any(|&(_, command)| id == command) || (source && !works_in(id, true)) {
            continue;
        }
        if id != "texzi.selection.line"
            && (source || RICH.iter().any(|&(_, command)| id == command))
            && defaults()[id] == *strokes
        {
            continue;
        }
        keys.extend(strokes.iter().cloned().map(Into::into));
        keys.extend(defaults()[id].iter().cloned().map(Into::into));
    }
    keys
}

pub(super) fn retired_editor_keys(table: &Shortcuts) -> Vec<SharedString> {
    SHELL_SHORTCUTS
        .iter()
        .chain(SOURCE)
        .filter(|(_, id)| table.0[id] != defaults()[id])
        .filter_map(|(stroke, _)| crate::shortcuts::canonical(stroke).map(Into::into))
        .collect()
}

fn accepts_body_key(shell: &Shell, id: &str) -> bool {
    if shell.current().is_some_and(|d| d.displayed_rich()) {
        return works_in(id, true)
            && !shell.settings_active()
            && shell.markdown_body_accepts_mode_key();
    }
    works_in(id, false)
        && !shell.settings_active()
        && !shell.modal.get()
        && shell.panel.with(String::is_empty)
        && shell.open_title_menu.with(Option::is_none)
        && shell.current().is_some_and(|doc| {
            doc.editable_body_ready()
                && !doc.displayed_rich()
                && doc.editing_focus.get() == Some(false)
                && doc.pending_mode.get().is_none()
                && !doc.gate.busy()
                && !doc.controls.open()
        })
}

// A consumed command stops Windows' menu accelerator fallback. Body
// shortcuts apply only while their corresponding editor owns the focus.
pub(super) fn binding_options(id: &str, changed: bool, body_only: bool) -> KeyOptions {
    KeyOptions {
        when: if GROUPS.contains(&id) && !changed {
            Default::default()
        } else {
            nsh_core::keymap::When::Always
        },
        for_focus: body_only,
        over_focused: changed
            || id == MODE
            || id == "texzi.selection.line"
            || matches!(
                id,
                "texzi.find.next"
                    | "texzi.find.previous"
                    | "texzi.navigation.spotlight"
                    | "texzi.settings.open"
                    | "texzi.view.openPagedPreview"
                    | "texzi.folder.open"
                    | "texzi.sidebar.toggle"
                    | "texzi.group.splitDown"
            ),
        ..Default::default()
    }
}

pub(super) fn install(shell: &Rc<Shell>) {
    let settings = shell.settings.clone();
    let table = computed(move || settings.app_shortcuts());
    // A body focus transition must not reorder unrelated window commands.
    for body_only in [false, true] {
        let target = shell.clone();
        effect(move || {
            if target.settings_view.recording().is_some() {
                return;
            }
            let keys = table.get();
            for (&id, strokes) in &keys.0 {
                if FIND.iter().any(|&(_, owner)| owner == id) {
                    continue;
                }
                let changed = *strokes != defaults()[id];
                let rich = RICH.iter().any(|&(_, owner)| owner == id);
                let source = SOURCE.iter().any(|&(_, owner)| owner == id);
                let transfer = id == "texzi.selection.line"
                    && target.current().is_some_and(|doc| doc.displayed_rich());
                // A command with a rich owner keeps that owner's checks.
                let source = source || (!rich && body_tool(id).is_some());
                if (rich || source || id == MODE) != body_only
                    || ((rich || source) && !changed && !transfer)
                {
                    continue;
                }
                if source && !accepts_body_key(&target, id) {
                    continue;
                }
                if (rich || id == MODE)
                    && (!target.markdown_body_accepts_mode_key()
                        || (rich && !target.current().is_some_and(|d| d.displayed_rich())))
                {
                    continue;
                }
                for key in strokes {
                    if key == "f11" {
                        continue;
                    }
                    let run = target.clone();
                    let group = GROUPS.iter().position(|&group| group == id);
                    on_key_with(key, binding_options(id, changed, body_only), move |_| {
                        if run.settings_view.recording().is_some() || run.panel_composing() {
                            return;
                        }
                        if let Some(index) = group {
                            if !run.modal.get() && !run.current().is_some_and(|d| d.gate.busy()) {
                                run.focus_group(index as u8 + 1);
                            }
                        } else if (id != "texzi.navigation.spotlight"
                            || run.open_title_menu.with(Option::is_none))
                            && (!(rich || id == MODE) || run.markdown_body_accepts_mode_key())
                            && (!source || accepts_body_key(&run, id))
                        {
                            run.run(id);
                        }
                    });
                }
            }
        });
    }
    let recorder = shell.clone();
    effect(move || {
        if recorder.settings_view.recording().is_none() {
            return;
        }
        // Listen via the actual NSH keymap, not the character reported by
        // a raw text event. AltGr, composition and modifiers are not strokes.
        for key in recording_keys() {
            let shell = recorder.clone();
            on_key_with(
                &key,
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    over_focused: true,
                    for_focus: true,
                    ..Default::default()
                },
                move |key| {
                    if !shell.escape_blocked() {
                        shell.settings_view.record(&shell.settings, key);
                    }
                },
            );
        }
    });
}

fn recording_keys() -> std::collections::BTreeSet<String> {
    use nsh_core::keymap::{Key, Keystroke, Modifiers};
    let mut keys = std::collections::BTreeSet::new();
    for vk in 0..=255 {
        let Some(key) = Key::from_virtual_key(vk) else {
            continue;
        };
        for flags in 0..8 {
            let stroke = Keystroke {
                key,
                modifiers: Modifiers {
                    ctrl: flags & 1 != 0,
                    shift: flags & 2 != 0,
                    alt: flags & 4 != 0,
                    ..Default::default()
                },
            };
            if stroke.reserved(nsh_core::platform::Os::Windows).is_none()
                && stroke.reserved(nsh_core::platform::Os::MacOs).is_none()
            {
                keys.insert(stroke.to_string());
            }
        }
    }
    keys
}

pub(super) fn guide(settings: &crate::settings::Settings) -> String {
    let hint = |id: &str| {
        settings
            .shortcut_hint(id)
            .unwrap_or_else(|| crate::i18n::text("shortcuts.unbound").to_owned())
    };
    crate::i18n::format(
        "shell.guide",
        &[
            ("spotlight", &hint("texzi.navigation.spotlight")),
            ("folder", &hint("texzi.folder.open")),
            ("sidebar", &hint("texzi.sidebar.toggle")),
            ("split", &hint("texzi.group.splitDown")),
            ("settings", &hint("texzi.settings.open")),
            ("mode", &hint("texzi.markdown.toggleSource")),
            ("zen", &hint("texzi.view.toggleZen")),
            ("find", &hint("texzi.find.open")),
            ("next", &hint("texzi.find.next")),
            ("previous", &hint("texzi.find.previous")),
        ],
    )
}
