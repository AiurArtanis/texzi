use super::*;
use nsh_core::desktop::WindowPlacement;

pub(super) const ESC_HINT: &str = "再按一次 Esc 退出全屏 Zen";

pub(super) struct WindowSession {
    pub(super) changing: Signal<bool>,
    previous: Signal<Option<WindowPlacement>>,
    #[cfg(not(test))]
    native: Cell<Option<nsh_platform_windows::ZenFullScreen>>,
}

impl WindowSession {
    pub(super) fn new() -> Self {
        Self {
            changing: signal(false),
            previous: signal(None),
            #[cfg(not(test))]
            native: Cell::new(None),
        }
    }
}

impl Shell {
    pub(super) fn window_placement_for_recovery(&self) -> Option<WindowPlacement> {
        self.zen_window
            .previous
            .get()
            .or_else(|| self.window.state().map(|state| state.placement))
    }

    pub(super) fn track_zen_window_placement(self: &Rc<Self>) {
        let shell = Rc::downgrade(self);
        effect(move || {
            if let Some(shell) = shell.upgrade()
                && !shell.zen.get()
                && !shell.zen_window.changing.get()
                && let Some(previous) = shell.zen_window.previous.get()
                && shell
                    .window
                    .state()
                    .is_some_and(|state| state.mode == previous.mode)
            {
                shell.zen_window.previous.set(None);
            }
        });
    }

    pub(super) fn set_zen(self: &Rc<Self>, enter: bool) {
        if self.zen.get_untracked() == enter || self.zen_window.changing.get_untracked() {
            return;
        }

        // Core tests exercise the product's shortcut routing without an AppWindow.
        #[cfg(test)]
        self.apply_zen_view(enter);

        #[cfg(not(test))]
        {
            let Some(host) = self.draft_dialog_host.node() else {
                self.notice
                    .set("当前窗口尚未就绪，无法切换全屏 Zen。".into());
                return;
            };
            let current_session = self.zen_window.native.get();
            if enter {
                self.zen_window
                    .previous
                    .set(self.window.state().map(|state| state.placement));
            }
            self.zen_window.changing.set(true);
            let weak = Rc::downgrade(self);
            self.owner.run(|| {
                spawn(async move {
                    let result = run_on_main_thread(move || {
                        if enter {
                            nsh_platform_windows::enter_zen_full_screen(host).map(Some)
                        } else if let Some(session) = current_session {
                            nsh_platform_windows::exit_zen_full_screen(host, session).map(|()| None)
                        } else {
                            Err("全屏会话已失效")
                        }
                    })
                    .await
                    .unwrap_or(Err("窗口线程未响应"));
                    let Some(shell) = weak.upgrade() else {
                        return;
                    };
                    match result {
                        Ok(native) => {
                            shell.zen_window.native.set(native);
                            shell.apply_zen_view(enter);
                        }
                        Err(reason) => {
                            if enter {
                                shell.zen_window.previous.set(None);
                            }
                            let action = if enter { "进入" } else { "退出" };
                            shell
                                .notice
                                .set(format!("未能{action}全屏 Zen（{reason}）"));
                        }
                    }
                    shell.zen_window.changing.set(false);
                });
            });
        }
    }

    fn apply_zen_view(self: &Rc<Self>, enter: bool) {
        if enter && !self.panel.get_untracked().is_empty() {
            self.close_panel();
        }
        self.zen_exit.reset();
        self.zen.set(enter);
        if self.notice.get_untracked() == ESC_HINT {
            self.notice.set(String::new());
        }
        self.restore_editor_focus();
    }

    pub(super) fn toggle_plain_full_screen(&self) {
        if self.zen.get_untracked() || self.zen_window.changing.get_untracked() {
            return;
        }
        let mode = if self
            .window
            .state()
            .is_some_and(|state| state.mode == WindowMode::FullScreen)
        {
            WindowMode::Normal
        } else {
            WindowMode::FullScreen
        };
        self.window.set_mode(mode);
    }
}
