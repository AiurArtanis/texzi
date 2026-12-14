use super::{color, explorer_card::action, secondary_foreground};
use crate::explorer_menu::win_b::{self, Status};
use nsh_core::prelude::*;

#[derive(Clone, PartialEq, Props)]
pub(super) struct WinBOverrideProps {
    pub(super) exact_chord: bool,
}

#[component]
pub(super) fn WinBOverrideCard(props: WinBOverrideProps) -> impl IntoElement {
    let status = signal(win_b::status().map_err(|error| error.to_string()));
    view()
        .gap(px(6.0))
        .py(px(8.0))
        .child(
            text(crate::i18n::text("winB.windowsWinBSettings")).font_weight(FontWeight::SEMIBOLD),
        )
        .child(
            text(crate::i18n::text("winB.letTexziTryWinBThisSetting"))
                .text_color(secondary_foreground),
        )
        .child(dynamic(move || match status.get() {
            Ok(Status::Off) if props.exact_chord => {
                action(crate::i18n::text("winB.enableWinBForBlitz"), move || {
                    let updated = win_b::enable().or_else(|error| match win_b::status() {
                        Ok(Status::Interrupted) => Ok(Status::Interrupted),
                        _ => Err(error),
                    });
                    status.set(updated.map_err(|error| error.to_string()));
                })
                .into_element()
            }
            Ok(Status::Off) => text(crate::i18n::text("winB.setTheBlitzShortcutToBFirst"))
                .text_color(secondary_foreground)
                .into_element(),
            Ok(Status::Existing) => text(crate::i18n::text("winB.windowsAlreadyHasABWasPreserved"))
                .text_color(secondary_foreground)
                .into_element(),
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
        }))
}
