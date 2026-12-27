use super::{
    CARD_RADIUS, CONTROL_STATES, border_width, center_action, color, quiet_control_edge,
    quiet_divider_color, recessed_surface,
};
use crate::explorer_menu::{self, MenuEntry, MenuEntryState, MenuStatus};
use nsh_core::{element::desktop::current_window, prelude::*};

struct Presentation {
    status: &'static str,
    tone: &'static str,
    install: Option<&'static str>,
    remove: Option<&'static str>,
}

fn presentation(state: explorer_menu::MenuState) -> Presentation {
    use explorer_menu::MenuState::{Healthy, NotInstalled, Partial, PathMismatch};
    let (status, tone, install, remove) = match state {
        NotInstalled => (
            crate::i18n::text("explorer.off"),
            "muted-readable",
            Some(crate::i18n::text("explorer.enableContextMenu")),
            None,
        ),
        Healthy => (
            crate::i18n::text("explorer.on"),
            "success-fg",
            None,
            Some(crate::i18n::text("explorer.removeContextMenu")),
        ),
        Partial => (
            crate::i18n::text("explorer.incompleteRepairRequired"),
            "warning-fg",
            Some(crate::i18n::text("explorer.repairContextMenu")),
            Some(crate::i18n::text("explorer.remove")),
        ),
        PathMismatch => (
            crate::i18n::text("explorer.pathChangedUpdateRequired"),
            "warning-fg",
            Some(crate::i18n::text("explorer.useCurrentPath")),
            Some(crate::i18n::text("explorer.remove")),
        ),
    };
    Presentation {
        status,
        tone,
        install,
        remove,
    }
}

fn entry_details(label: &str, entry: &MenuEntry) -> Option<String> {
    let reason = match entry.state {
        MenuEntryState::Healthy => return None,
        MenuEntryState::Missing => crate::i18n::text("explorer.missing").into(),
        MenuEntryState::Invalid if !entry.invalid_values.is_empty() => {
            let values = entry
                .invalid_values
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            crate::i18n::format(
                "explorer.corruptRegistration",
                &[("entries", &values.join("；"))],
            )
        }
        MenuEntryState::Invalid => crate::i18n::text("explorer.invalidRegistryEntry").into(),
        MenuEntryState::PathMismatch => crate::i18n::text("explorer.previousPath").into(),
    };
    Some(match &entry.registered_exe {
        Some(path) => format!("{label} · {reason} · {path}"),
        None => format!("{label} · {reason}"),
    })
}

pub(super) fn action(
    label: &'static str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .app_class(CONTROL_STATES)
        .min_h(px(28.0))
        .px(px(9.0))
        .rounded(px(6.0))
        .border(border_width)
        .border_color(quiet_control_edge)
        .bg(recessed_surface)
        .child(text(label))
        .on_press(move |_: &()| on_press())
}

fn refresh(current: Signal<Option<MenuStatus>>, error: Signal<Option<String>>) {
    match explorer_menu::status() {
        Ok(status) => {
            current.set(Some(status));
            error.set(None);
        }
        Err(failure) => {
            current.set(None);
            error.set(Some(crate::i18n::format(
                "explorer.readFailed",
                &[("failure", &failure)],
            )));
        }
    }
}

fn change(current: Signal<Option<MenuStatus>>, error: Signal<Option<String>>, install: bool) {
    let result = if install {
        explorer_menu::install()
    } else {
        explorer_menu::uninstall()
    };
    match result {
        Ok(status) => {
            current.set(Some(status));
            error.set(None);
        }
        Err(failure) => {
            refresh(current, error);
            error.set(Some(crate::i18n::format(
                "explorer.updateFailed",
                &[("failure", &failure)],
            )));
        }
    }
}

#[component]
pub(super) fn ExplorerMenuCard() -> impl IntoElement {
    let current = signal(None::<MenuStatus>);
    let error = signal(None::<String>);
    let window = current_window();
    let focused = computed(move || window.state().is_none_or(|state| state.focused));
    refresh(current, error);
    effect(move || {
        if focused.get() {
            refresh(current, error);
        }
    });
    view()
        .py(px(14.0))
        .gap(px(7.0))
        .border_b(border_width)
        .border_color(quiet_divider_color)
        .style_when(
            || border_width().0 > 1.0,
            |style| style.rounded(px(CARD_RADIUS)).bg(recessed_surface),
        )
        .child(
            text(crate::i18n::text("explorer.explorerContextMenu"))
                .text_size(px(13.5))
                .line_height(px(20.0))
                .font_weight(FontWeight::MEDIUM),
        )
        .child(
            text(crate::i18n::text("explorer.addOpenInTexziToWindowsUser"))
                .text_size(px(12.5))
                .line_height(px(19.0))
                .text_color(super::secondary_foreground),
        )
        .child(dynamic(move || {
            error
                .get()
                .map(|message| text(message).text_color(|| color("error-fg")))
        }))
        .child(dynamic(move || {
            let Some(status) = current.get() else {
                return action(crate::i18n::text("shell.retryReading"), move || {
                    refresh(current, error)
                })
                .into_element();
            };
            let state = presentation(status.state);
            let mut details = view()
                .gap(px(7.0))
                .child(text(state.status).text_color(move || color(state.tone)));
            if state.remove.is_some() && state.tone == "warning-fg" {
                for (label, entry) in [
                    (crate::i18n::text("explorer.folder"), &status.folder),
                    (
                        crate::i18n::text("explorer.folderBackground"),
                        &status.background,
                    ),
                ] {
                    if let Some(description) = entry_details(label, entry) {
                        details = details
                            .child(text(description).text_color(super::secondary_foreground));
                    }
                }
            }
            details
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(7.0))
                        .child(
                            state
                                .install
                                .map(|label| action(label, move || change(current, error, true))),
                        )
                        .child(status.healthy.then(|| {
                            action(crate::i18n::text("explorer.refresh"), move || {
                                explorer_menu::notify_explorer();
                                refresh(current, error);
                            })
                        }))
                        .child(
                            state
                                .remove
                                .map(|label| action(label, move || change(current, error, false))),
                        ),
                )
                .into_element()
        }))
}
