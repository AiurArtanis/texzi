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
        NotInstalled => ("未启用", "muted-readable", Some("启用右键入口"), None),
        Healthy => ("已启用", "success-fg", None, Some("移除右键入口")),
        Partial => (
            "部分缺失 · 需修复",
            "warning-fg",
            Some("修复右键入口"),
            Some("移除"),
        ),
        PathMismatch => (
            "路径已变更 · 需更新",
            "warning-fg",
            Some("更新为当前路径"),
            Some("移除"),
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
        MenuEntryState::Missing => "缺失".into(),
        MenuEntryState::Invalid if !entry.invalid_values.is_empty() => {
            let values = entry
                .invalid_values
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            format!("注册记录损坏 · {}", values.join("；"))
        }
        MenuEntryState::Invalid => "注册记录损坏".into(),
        MenuEntryState::PathMismatch => "旧路径".into(),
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
            error.set(Some(format!("未能读取右键入口 · {failure}")));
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
            error.set(Some(format!("未能更新右键入口 · {failure}")));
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
        .px(px(12.0))
        .py(px(20.0))
        .gap(px(7.0))
        .border(border_width)
        .border_color(quiet_control_edge)
        .border_b_color(quiet_divider_color)
        .style_when(
            || border_width().0 > 1.0,
            |style| style.rounded(px(CARD_RADIUS)).bg(recessed_surface),
        )
        .child(text("资源管理器右键入口").font_weight(FontWeight::SEMIBOLD))
        .child(
            text("为当前 Windows 用户添加「在 Texzi 中打开」，支持文件夹和文件夹空白处。")
                .text_color(super::secondary_foreground),
        )
        .child(dynamic(move || {
            error
                .get()
                .map(|message| text(message).text_color(|| color("error-fg")))
        }))
        .child(dynamic(move || {
            let Some(status) = current.get() else {
                return action("重试读取", move || refresh(current, error)).into_element();
            };
            let state = presentation(status.state);
            let mut details = view()
                .gap(px(7.0))
                .child(text(state.status).text_color(move || color(state.tone)));
            if state.remove.is_some() && state.tone == "warning-fg" {
                for (label, entry) in [
                    ("文件夹右键", &status.folder),
                    ("文件夹空白处右键", &status.background),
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
                        .child(
                            state
                                .remove
                                .map(|label| action(label, move || change(current, error, false))),
                        ),
                )
                .into_element()
        }))
}
