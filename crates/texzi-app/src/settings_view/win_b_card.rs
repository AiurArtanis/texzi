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
                let updated = win_b::enable().or_else(|error| match win_b::status() {
                    Ok(Status::Interrupted) => Ok(Status::Interrupted),
                    _ => Err(error),
                });
                status.set(updated.map_err(|error| error.to_string()));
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
            Ok(Status::Interrupted) => view()
                .gap(px(5.0))
                .child(text("上次更新未完成。当前值与恢复记录中的预期值相同，也可能由其它程序写入。确认要恢复更新前的 Windows 设置后，再进行恢复。")
                    .text_color(|| color("warning-fg")))
                .child(action("按恢复记录还原 Windows 设置", move || {
                    status.set(win_b::restore_interrupted().map_err(|error| error.to_string()));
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
