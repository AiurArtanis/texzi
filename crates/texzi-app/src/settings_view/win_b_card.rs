use super::{color, explorer_card::action, secondary_foreground};
use crate::explorer_menu::win_b::{self, Status};
use nsh_core::prelude::*;

use super::{SettingsView, selected_root, settings};
use std::{path::PathBuf, rc::Rc};

pub(super) fn shortcut_control(
    prefs: Rc<settings::Settings>,
    state: Rc<SettingsView>,
    root: Signal<Option<PathBuf>>,
) -> AnyElement {
    dynamic(move || {
        let (value, _) = prefs.effective(settings::BLITZ_SHORTCUT, None);
        let key = value.as_str().unwrap_or_default().trim();
        if key.is_empty() {
            return view().h(px(26.0)).px(px(8.0)).justify_center().rounded(px(6.0))
                .app_class("border-dashed").border(px(1.0)).border_color(super::quiet_divider_color)
                .child(text(crate::i18n::text("shortcuts.unbound")).app_class("italic")
                .text_color(secondary_foreground))
                .text_color(secondary_foreground)
                .into_element();
        }
        let settings = prefs.clone();
        let scope = state.clone();
        view()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0))
            .items_center()
            .child(view().h(px(26.0)).px(px(8.0)).justify_center().rounded(px(6.0))
                .focusable(true)
                .app_class("focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring")
                .bg(|| color("surface-recessed"))
                .hover(|style| style.bg(|| color("selected-bg")).text_color(||color("selected-text")))
                .child(text(key.to_owned()).text_size(px(super::font_size("label")))))
            .child(action(
                crate::i18n::text("blitz.clearShortcut"),
                move || {
                    if scope.can_apply(root) && selected_root(&scope, root).is_none() {
                        settings.apply(settings::BLITZ_SHORTCUT, None, Some("".into()));
                    }
                },
            ))
            .into_element()
    })
    .into_element()
}

// A previous version could have modified Explorer's shared Win+B preference.
// Only expose its verified recovery paths, never offer a new override.
#[component]
pub(super) fn WinBRecoveryCard() -> impl IntoElement {
    let status = signal(win_b::status().map_err(|error| error.to_string()));
    dynamic(move || match status.get() {
        Ok(Status::Off | Status::Existing) => view().into_element(),
        Ok(Status::Managed) => view()
            .gap(px(5.0))
            .child(
                text(crate::i18n::text("winB.texziWroteAndVerifiedTheBEntry"))
                    .text_color(secondary_foreground),
            )
            .child(action(
                crate::i18n::text("winB.restorePreviousWindowsSettings"),
                move || {
                    status.set(win_b::restore().map_err(|error| error.to_string()));
                },
            ))
            .into_element(),
        Ok(Status::Interrupted) => view()
            .gap(px(5.0))
            .child(
                text(crate::i18n::text("winB.theLastUpdateDidNotWindowsSettings"))
                    .text_color(|| color("warning-fg")),
            )
            .child(action(
                crate::i18n::text("winB.restoreWindowsSettingsFromRecord"),
                move || {
                    status.set(win_b::restore_interrupted().map_err(|error| error.to_string()));
                },
            ))
            .into_element(),
        Err(error) => view()
            .gap(px(5.0))
            .child(text(error).text_color(|| color("warning-fg")))
            .child(action(crate::i18n::text("shell.retryReading"), move || {
                status.set(win_b::status().map_err(|error| error.to_string()));
            }))
            .into_element(),
    })
}
