use super::*;
use nsh_core::desktop::WindowPlacement;

pub(super) const ESC_HINT: &str = "再按一次 Esc 退出全屏 Zen";

pub(super) struct WindowSession {
    pub(super) changing: Signal<bool>,
    previous: Signal<Option<WindowPlacement>>,
    queued_toggle: Cell<bool>,
    scroll_before: RefCell<Vec<PaneScroll>>,
    #[cfg(not(test))]
    native: Cell<Option<nsh_platform_windows::ZenFullScreen>>,
}

struct PaneScroll {
    document: std::rc::Weak<Document>,
    rich: bool,
    x: f32,
    y: f32,
}

impl WindowSession {
    pub(super) fn new() -> Self {
        Self {
            changing: signal(false),
            previous: signal(None),
            queued_toggle: Cell::new(false),
            scroll_before: RefCell::new(Vec::new()),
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

        if enter {
            let scrolls = [self.primary(), self.split.get()]
                .into_iter()
                .flatten()
                .filter_map(|document| {
                    let (x, y) = session_recovery::scroll_position(&document)?;
                    Some(PaneScroll {
                        document: Rc::downgrade(&document),
                        rich: document.displayed_rich(),
                        x,
                        y,
                    })
                })
                .collect();
            self.zen_window.scroll_before.replace(scrolls);
        }

        // Core tests exercise the product's shortcut routing without an AppWindow.
        #[cfg(test)]
        self.apply_zen_view(enter);

        #[cfg(not(test))]
        {
            let Some(host) = self.draft_dialog_host.node() else {
                if enter {
                    self.zen_window.scroll_before.take();
                }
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
                            shell.zen_window.queued_toggle.set(false);
                            if enter {
                                shell.zen_window.previous.set(None);
                                shell.zen_window.scroll_before.take();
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

    pub(super) fn toggle_zen(self: &Rc<Self>) {
        if self.zen_window.changing.get_untracked() {
            self.zen_window
                .queued_toggle
                .set(!self.zen_window.queued_toggle.get());
        } else {
            self.set_zen(!self.zen.get_untracked());
        }
    }

    fn apply_zen_view(self: &Rc<Self>, enter: bool) {
        // The in-document panel is mounted under the editor and survives a
        // Zen layout change. Leave focus with its current owner.
        let keep_find = find_panel::owns_open_panel(self);
        if enter && !keep_find && !self.panel.get_untracked().is_empty() {
            self.close_panel();
        }
        self.zen_exit.reset();
        self.zen.set(enter);
        if self.notice.get_untracked() == ESC_HINT {
            self.notice.set(String::new());
        }
        let refocus = (!keep_find
            && !self.modal.get()
            && self.window.state().is_none_or(|state| state.focused))
        .then(|| {
            self.focus_active_page();
            (
                self.current(),
                self.second_active.get(),
                self.panel.get(),
                self.goto_line.focus_epoch(),
            )
        });
        let queued = self.zen_window.queued_toggle.replace(false);
        let scrolls = if enter {
            Vec::new()
        } else {
            self.zen_window.scroll_before.take()
        };
        let shell = Rc::downgrade(self);
        self.owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                let Some(shell) = shell.upgrade() else {
                    return;
                };
                if let Some((doc, second, panel, focus_epoch)) = refocus
                    && shell.zen.get() == enter
                    && !shell.modal.get()
                    && shell.panel.get() == panel
                    && shell.second_active.get() == second
                    && shell.current().as_ref().map(Rc::as_ptr) == doc.as_ref().map(Rc::as_ptr)
                    && shell.goto_line.focus_epoch() == focus_epoch
                    && shell.window.state().is_none_or(|state| state.focused)
                {
                    shell.focus_active_page();
                }
                if !shell.zen.get() {
                    for scroll in scrolls {
                        if let Some(document) = scroll.document.upgrade()
                            && shell.contains_view(&document)
                            && document.displayed_rich() == scroll.rich
                        {
                            document
                                .retained_scroll
                                .set(Some((scroll.rich, scroll.x, scroll.y)));
                            session_recovery::apply_scroll(&document, scroll.rich);
                        }
                    }
                }
                if queued {
                    shell.run(crate::native_menu::ZEN_COMMAND);
                }
            });
        });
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
