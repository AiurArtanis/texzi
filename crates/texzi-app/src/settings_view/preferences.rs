use super::super::Shell;
use super::*;
use nsh_core::file_dialog::{OpenDialog, SaveDialog};
use settings::portable::{self, Preview};

#[derive(Clone, PartialEq)]
pub(super) enum State {
    Idle,
    Busy,
    Notice(&'static str),
    Preview(Rc<Preview>),
}

fn button(key: &'static str, action: impl Fn() + 'static) -> nsh_base::ButtonElement {
    let label = i18n::text(key);
    center_action(nsh_base::button())
        .app_class(CONTROL_STATES)
        .min_h(px(32.0))
        .px(px(10.0))
        .rounded(px(6.0))
        .bg(|| color("control-face"))
        .accessibility_label(label)
        .child(text(label).text_size(px(font_size("label"))))
        .on_press(move |_: &()| action())
}

fn ready(state: &SettingsView) -> bool {
    !state.transfer_pending.get_untracked()
        && !state.folder_scope.get_untracked()
        && !state.composing()
        && state
            .drafts
            .values()
            .all(|d| d.draft.get_untracked().is_none())
}

fn choose(shell: &Rc<Shell>, state: &Rc<SettingsView>, export: bool) {
    let status = state.preferences;
    if shell.modal.get() || status.get_untracked() == State::Busy {
        return;
    }
    if !ready(state) {
        status.set(State::Notice("prefs.changed"));
        return;
    }
    status.set(State::Busy);
    let owner = shell.owner.clone();
    let shell = shell.clone();
    let state = state.clone();
    owner.run(|| {
        spawn(async move {
            let result = choose_inner(&shell, export).await;
            if status.get_untracked() == State::Busy {
                status.set(if ready(&state) {
                    result.unwrap_or_else(State::Notice)
                } else {
                    State::Notice("prefs.changed")
                });
            }
        })
    });
}

async fn choose_inner(shell: &Shell, export: bool) -> Result<State, &'static str> {
    if export {
        let data = shell.settings.export_preferences()?;
        let dialog = SaveDialog::new()
            .title(i18n::text("prefs.export"))
            .file_name("texzi-preferences.json");
        let Some(path) = shell
            .save_dialog(|| {
                nsh_platform_windows::pick_workbench_save_path(&shell.draft_dialog_host, dialog)
            })
            .await
            .map_err(|_| "prefs.io")?
        else {
            return Ok(State::Idle);
        };
        blocking(move || portable::export(path, data))
            .await
            .map_err(|_| "prefs.io")??;
        Ok(State::Notice("prefs.exported"))
    } else {
        let Some(mut paths) = shell
            .save_dialog(|| {
                nsh_platform_windows::pick_workbench_paths(
                    &shell.draft_dialog_host,
                    OpenDialog::files(),
                )
            })
            .await
            .map_err(|_| "prefs.io")?
        else {
            return Ok(State::Idle);
        };
        if paths.len() != 1 {
            return Err("prefs.invalid");
        }
        let path = paths.remove(0);
        let input = blocking(move || portable::load(path))
            .await
            .map_err(|_| "prefs.io")??;
        shell
            .settings
            .preview_preferences(Some(input))
            .map(|p| State::Preview(Rc::new(p)))
    }
}

fn value_label(id: &str, value: &Value) -> String {
    if settings::ENABLED.contains(&id) {
        if let Some(option) = settings::definition(id)["options"]
            .as_array()
            .and_then(|options| {
                options
                    .iter()
                    .find(|option| &option["value"] == value && option["label"].is_string())
            })
        {
            return option_label(id, option).into();
        }
        if let Some(value) = value.as_bool() {
            return i18n::text(if value {
                "common.enabled"
            } else {
                "common.disabled"
            })
            .into();
        }
    }
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

fn preview(settings: Rc<settings::Settings>, state: Rc<SettingsView>, data: Rc<Preview>) -> View {
    let status = state.preferences;
    let mut panel = view().gap(px(6.0)).child(text(i18n::text(if data.restore {
        "prefs.restorePreview"
    } else {
        "prefs.preview"
    })));
    let waits = !data.cleared.is_empty() || !data.waiting.is_empty();
    if !data.changes_anything() {
        panel = panel.child(text(i18n::text("prefs.noChanges")))
    } else if data.changes.is_empty() && !waits {
        panel = panel.child(text(i18n::text("prefs.recordOnly")))
    }
    let commands = native_menu::commands();
    let name = |id: &str| {
        commands
            .iter()
            .find(|item| item.id == id)
            .map_or_else(|| id.to_owned(), |item| item.name.clone())
    };
    for &(id, ref old, ref new) in &data.changes {
        let name = if settings::ENABLED.contains(&id) {
            setting_name(id).to_owned()
        } else {
            name(id)
        };
        panel = panel.child(
            text(format!(
                "{name} · {} → {}",
                value_label(id, old),
                value_label(id, new)
            ))
            .text_size(px(font_size("meta"))),
        );
    }
    for (label, items) in [
        ("prefs.waitingCleared", &data.cleared),
        ("prefs.waitingAdded", &data.waiting),
    ] {
        if !items.is_empty() {
            panel = panel.child(text(i18n::text(label)));
            for (id, key, saved) in items {
                let key = native_menu::shortcut_label(key);
                let item = if *saved {
                    format!("{} · {key}", name(id))
                } else {
                    i18n::format(
                        "prefs.waitingDefault",
                        &[("name", &name(id)), ("key", &key)],
                    )
                };
                panel = panel.child(
                    text(item.escape_debug().take(120).collect::<String>())
                        .text_size(px(font_size("meta"))),
                );
            }
        }
    }
    for (label, items) in [
        ("prefs.skipped", &data.skipped),
        ("prefs.missing", &data.missing),
        ("prefs.conflict", &data.conflict),
    ] {
        if !items.is_empty() {
            panel = panel.child(text(i18n::text(label)).text_color(|| color("warning-fg")));
            for item in items {
                panel = panel.child(
                    text(item.escape_debug().take(120).collect::<String>())
                        .text_size(px(font_size("meta"))),
                );
            }
        }
    }
    if data.can_apply() {
        panel = panel.child(button("prefs.apply", move || {
            let current = status.get_untracked();
            if !matches!(current, State::Preview(active) if Rc::ptr_eq(&active, &data)) {
                return;
            }
            let message = if !ready(&state) {
                "prefs.changed"
            } else {
                match settings.apply_preferences(&data) {
                    Ok(()) => "prefs.applied",
                    Err(error) => error,
                }
            };
            status.set(State::Notice(message));
        }));
    }
    panel.child(button("common.cancel", move || status.set(State::Idle)))
}

pub(super) fn panel(shell: &Rc<Shell>, state: Rc<SettingsView>) -> impl IntoElement + use<> {
    let shell = shell.clone();
    let status = state.preferences;
    view()
        .gap(px(8.0))
        .py(px(16.0))
        .child(text(i18n::text("prefs.title")).font_weight(FontWeight::SEMIBOLD))
        .child(text(i18n::text("prefs.info")).text_color(secondary_foreground))
        .child(dynamic(move || {
            let message = match status.get() {
                State::Preview(data) => {
                    return preview(shell.settings.clone(), state.clone(), data).into_element();
                }
                State::Busy => return text(i18n::text("prefs.busy")).into_element(),
                State::Idle => None,
                State::Notice(key) => Some(text(i18n::text(key))),
            };
            let mut buttons = view().gap(px(6.0)).child(message);
            for (label, export) in [("prefs.export", true), ("prefs.import", false)] {
                let shell = shell.clone();
                let state = state.clone();
                buttons = buttons.child(button(label, move || choose(&shell, &state, export)));
            }
            if shell.settings.has_backup() {
                let settings = shell.settings.clone();
                let state = state.clone();
                buttons = buttons.child(button("prefs.restore", move || {
                    if !ready(&state) {
                        status.set(State::Notice("prefs.changed"));
                        return;
                    }
                    status.set(match settings.preview_preferences(None) {
                        Ok(data) => State::Preview(Rc::new(data)),
                        Err(e) => State::Notice(e),
                    });
                }))
            }
            buttons.into_element()
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_shell::reading_column_tests::settle_layout;
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, Size,
        element::{Environment, Root},
    };
    use serde_json::json;

    #[derive(Clone, PartialEq, Props)]
    struct RestoreProps {
        path: String,
    }

    #[component]
    fn RestorePreview(props: RestoreProps) -> impl IntoElement {
        let settings = Rc::new(settings::Settings::update_fixture(props.path.into()));
        let state = Rc::new(SettingsView::new());
        let data = Rc::new(settings.preview_preferences(None).unwrap());
        state.preferences.set(State::Preview(data.clone()));
        preview(settings, state, data)
    }

    #[test]
    fn a_backup_that_only_differs_in_a_waiting_key_can_be_restored() {
        const OPEN: &str = "texzi.file.open";
        const WAITING: &str = "appShortcutsUnresolved";
        let root = std::env::temp_dir().join(format!("texzi-pref-view-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("settings.json");
        let keys = json!({"texzi.file.saveAll": ["ctrl+alt+s"]});
        let waiting = json!({OPEN: ["ctrl+alt+s"]});
        let data = json!({
            "schemaVersion": 1,
            "user": {},
            "workspaces": {},
            "appShortcuts": keys,
            "previousPreferences": {
                "format": "texzi.preferences",
                "version": 1,
                "settings": {},
                "appShortcuts": {},
                "storedShortcuts": {"appShortcuts": keys, WAITING: waiting},
            },
        });
        std::fs::write(&path, data.to_string()).unwrap();
        let window = Size::new(px(600.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_environment(Environment {
            window,
            ..Default::default()
        });
        let props = RestoreProps {
            path: path.to_string_lossy().into_owned(),
        };
        core.mount_root(&Root::new::<RestorePreview>(move || props.clone()));
        let (mut shown, mut apply) = (Vec::new(), None);
        settle_layout(&mut core, |item| match item {
            MountItem::Text { text, .. } => shown.push(text.visible_text().to_string()),
            MountItem::ViewProps { id, props }
                if props.accessibility.label.as_deref() == Some(i18n::text("prefs.apply")) =>
            {
                apply = Some(id)
            }
            _ => {}
        });
        let shows = |text: &str| shown.iter().any(|line| line == text);
        assert!(shows(i18n::text("prefs.waitingAdded")), "{shown:?}");
        assert!(shown.iter().any(|line| line.ends_with(" · Ctrl+Alt+S")));
        assert!(!shows(i18n::text("prefs.noChanges")));
        let apply = apply.expect("the apply button");
        assert!(core.component_event(apply, EventKind::Press, &EventPayload::None));
        settle_layout(&mut core, |_| {});
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved[WAITING], waiting);
        std::fs::remove_dir_all(root).unwrap();
    }
}
