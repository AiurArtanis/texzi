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
        .child(text("Windows 的 Win+B 设置").font_weight(FontWeight::SEMIBOLD))
        .child(
            text("允许 Texzi 尝试使用 Win+B。此设置可能影响资源管理器的其它 B 组合，修改后通常需要注销并重新登录。")
                .text_color(secondary_foreground),
        )
        .child(dynamic(move || match status.get() {
            Ok(Status::Off) if props.exact_chord => action("为闪写启用 Win+B 设置", move || {
                status.set(win_b::enable().map_err(|error| error.to_string()));
            }).into_element(),
            Ok(Status::Off) => text("将闪写快捷键设为 Win+B 后可启用。")
                .text_color(secondary_foreground).into_element(),
            Ok(Status::Existing) => text("Windows 已有 B 项，保留原设置。")
                .text_color(secondary_foreground).into_element(),
            Ok(Status::Managed) => view()
                .gap(px(5.0))
                .child(text("Texzi 已写入并读回 Windows 的 B 项。").text_color(secondary_foreground))
                .child(action("恢复之前的 Windows 设置", move || {
                    status.set(win_b::restore().map_err(|error| error.to_string()));
                }))
                .into_element(),
            Err(error) => view()
                .gap(px(5.0))
                .child(text(error).text_color(|| color("warning-fg")))
                .child(action("重试读取", move || {
                    status.set(win_b::status().map_err(|error| error.to_string()));
                }))
                .into_element(),
        }))
}
