//! Window-owned update requests. Cancelled and superseded replies cannot
//! reopen an earlier offer.

use super::{Shell, notifications, update_release};
use crate::origami::{CONTROL_STATES, color, font_size};
use nsh_core::{element::blocking, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use update_release::{CheckError, Distribution, Offer, RELEASE_PAGE};

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Idle,
    Checking,
    Current,
    Available(Offer),
    Failed(CheckError),
}

pub(super) struct Controller {
    distribution: Distribution,
    state: Signal<State>,
    request: Cell<u64>,
    hidden_version: RefCell<Option<semver::Version>>,
}

impl Controller {
    pub(super) fn new() -> Rc<Self> {
        Rc::new(Self {
            distribution: Distribution::running(),
            state: signal(State::Idle),
            request: Cell::new(0),
            hidden_version: RefCell::new(None),
        })
    }

    pub(super) fn check(self: &Rc<Self>, shell: &Rc<Shell>, automatic: bool) {
        if self.state.get_untracked() == State::Checking {
            return;
        }
        let ticket = self.next_request();
        let distribution = self.distribution;
        let controller = self.clone();
        let shell = Rc::downgrade(shell);
        self.state.set(State::Checking);
        spawn(async move {
            let result = blocking(move || update_release::check(distribution))
                .await
                .unwrap_or(Err(CheckError::Network));
            if controller.request.get() != ticket {
                return;
            }
            let next = match result {
                Ok(Some(offer))
                    if automatic
                        && controller.hidden_version.borrow().as_ref() == Some(&offer.version) =>
                {
                    State::Idle
                }
                Ok(Some(offer)) => {
                    if let Some(active) = shell.upgrade() {
                        let goto = shell.clone();
                        active.notifications.post(
                            "updates.available",
                            notifications::Severity::Info,
                            format!("发现更新 v{}", offer.version),
                            "打开关于与更新可查看下载方式。",
                            Some(notifications::Action::new("查看更新", move || {
                                if let Some(shell) = goto.upgrade() {
                                    shell.settings_view.open_updates();
                                    shell.open_settings(true);
                                }
                            })),
                        );
                    }
                    State::Available(offer)
                }
                Ok(None) => State::Current,
                Err(_) if automatic => State::Idle,
                Err(error) => {
                    if let Some(active) = shell.upgrade() {
                        let retry = shell.clone();
                        active.notifications.post(
                            "updates.check-failed",
                            notifications::Severity::Error,
                            "无法检查更新",
                            error.message(),
                            Some(notifications::Action::new("重试", move || {
                                if let Some(shell) = retry.upgrade() {
                                    shell.updates.check(&shell, false);
                                }
                            })),
                        );
                    }
                    State::Failed(error)
                }
            };
            let _ = controller.state.try_set(next);
        });
    }

    fn next_request(&self) -> u64 {
        let ticket = self.request.get().wrapping_add(1);
        self.request.set(ticket);
        ticket
    }

    fn cancel(&self) {
        self.next_request();
        self.state.set(State::Idle);
    }

    fn dismiss(&self, version: Option<semver::Version>) {
        if let Some(version) = version {
            self.hidden_version.replace(Some(version));
        }
        self.state.set(State::Idle);
    }
}

fn action(label: &'static str, press: impl Fn() + 'static) -> nsh_base::ButtonElement {
    nsh_base::button()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .app_class(CONTROL_STATES)
        .accessibility_label(label)
        .child(text(label))
        .on_press(move |_: &()| press())
}

fn open_release(url: SharedString) {
    let _ = nsh_core::element::open_url(url.to_string());
}

pub(super) fn card(shell: Rc<Shell>) -> impl IntoElement {
    let controller = shell.updates.clone();
    let distribution = controller.distribution;
    view()
        .test_id("texzi.settings.update")
        .w_full()
        .p(px(16.0))
        .gap(px(9.0))
        .rounded(px(11.0))
        .border(px(1.0))
        .border_color(|| color("divider-hairline"))
        .child(text("关于与更新").font_weight(FontWeight::SEMIBOLD))
        .child(text(format!(
            "Texzi v{} · {}",
            env!("CARGO_PKG_VERSION"),
            match distribution {
                Distribution::Portable => "便携版（手动更新）",
                Distribution::Installed => "安装版",
            }
        )))
        .child(dynamic(move || {
            let model = controller.clone();
            let check_shell = shell.clone();
            let check = action("检查更新", move || model.check(&check_shell, false));
            match controller.state.get() {
                State::Idle => check.into_element(),
                State::Checking => {
                    let cancel = controller.clone();
                    view()
                        .gap(px(8.0))
                        .child(text("正在检查更新…"))
                        .child(action("取消", move || cancel.cancel()))
                        .into_element()
                }
                State::Current => view()
                    .gap(px(8.0))
                    .child(text("已是最新版本").text_color(|| color("success-fg")))
                    .child(check)
                    .into_element(),
                State::Available(offer) => {
                    let skip = controller.clone();
                    let later = controller.clone();
                    let version = offer.version.clone();
                    let url: SharedString = offer.source.into();
                    let sha = offer.sha256[..8]
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect::<String>();
                    view()
                        .gap(px(8.0))
                        .child(
                            text(format!("发现新版本 v{}", offer.version))
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            text(format!(
                                "{:.1} MiB · SHA-256 {sha}…",
                                offer.bytes as f64 / 1_048_576.0
                            ))
                            .text_size(px(font_size("meta"))),
                        )
                        .child((!offer.notes.is_empty()).then(|| text(offer.notes)))
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(action(
                                    match distribution {
                                        Distribution::Portable => "前往下载压缩包",
                                        Distribution::Installed => "查看安装包",
                                    },
                                    move || open_release(url.clone()),
                                ))
                                .child(action("跳过此版本", move || {
                                    skip.dismiss(Some(version.clone()))
                                }))
                                .child(action("稍后提醒", move || later.dismiss(None))),
                        )
                        .into_element()
                }
                State::Failed(error) => {
                    let model = controller.clone();
                    let retry_shell = shell.clone();
                    view()
                        .gap(px(8.0))
                        .child(text(error.message()).text_color(|| color("error-fg")))
                        .child(text("当前版本可继续使用，文件没有改动。"))
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(action("重试", move || model.check(&retry_shell, false)))
                                .child(action("手动下载", || {
                                    open_release(RELEASE_PAGE.into())
                                })),
                        )
                        .into_element()
                }
            }
        }))
}
