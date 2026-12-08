use super::*;
use nsh_core::desktop::WindowPlacement;

#[cfg(test)]
mod timing_tests;

const FRAME_SWITCH: f32 = 0.70;
const ENTER_CHROME_MS: f32 = 188.0;
const ENTER_PROSE_MS: f32 = 140.0;
const EXIT_MS: f32 = 326.0;

type NativeSwitch = (
    Option<nsh_platform_windows::TextMenuTarget>,
    Result<Option<nsh_platform_windows::ZenFullScreen>, &'static str>,
);
#[cfg(test)]
type NativeProbe = std::sync::Arc<dyn Fn(bool) -> NativeSwitch + Send + Sync>;

#[derive(Clone, Copy)]
pub(super) enum Chrome {
    Title,
    Activity,
    Sidebar,
    Status,
    Prose,
    Exit,
}

fn damped(progress: f32, start: f32, end: f32) -> f32 {
    let t = ((progress - start) / (end - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Chrome {
    fn hidden(self, progress: f32) -> f32 {
        let (start, end) = match self {
            Self::Title => (0.0, 0.56),
            Self::Activity => (0.07, 0.61),
            Self::Sidebar => (0.14, FRAME_SWITCH),
            Self::Status => (0.10, 0.62),
            Self::Prose | Self::Exit => (FRAME_SWITCH, 1.0),
        };
        damped(progress, start, end)
    }
}

pub(super) struct WindowSession {
    pub(super) changing: Signal<bool>,
    previous: Signal<Option<WindowPlacement>>,
    queued_toggle: Cell<bool>,
    motion: Signal<Option<f32>>,
    native: Cell<Option<nsh_platform_windows::ZenFullScreen>>,
    #[cfg(test)]
    native_probe: RefCell<Option<NativeProbe>>,
}

pub(super) struct PaneScroll {
    document: std::rc::Weak<Document>,
    rich: bool,
    x: f32,
    y: f32,
}

pub(super) fn capture_panes(shell: &Shell) -> Vec<PaneScroll> {
    [shell.primary(), shell.split.get()]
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
        .collect()
}

pub(super) fn restore_panes(shell: &Shell, scrolls: Vec<PaneScroll>) {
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

impl WindowSession {
    pub(super) fn new() -> Self {
        Self {
            changing: signal(false),
            previous: signal(None),
            queued_toggle: Cell::new(false),
            motion: signal(None),
            native: Cell::new(None),
            #[cfg(test)]
            native_probe: RefCell::new(None),
        }
    }
}

pub(super) fn visible_fraction(shell: &Shell, chrome: Chrome) -> impl Fn() -> f32 + Copy + 'static {
    let motion = shell.zen_window.motion;
    move || {
        motion
            .get()
            .map_or(1.0, |progress| 1.0 - chrome.hidden(progress))
    }
}

pub(super) fn animate_chrome<S: Styled>(style: S, shell: &Shell, chrome: Chrome) -> S {
    let motion = shell.zen_window.motion;
    let open = visible_fraction(shell, chrome);
    style.style_when(
        move || motion.with(Option::is_some),
        move |style| match chrome {
            Chrome::Title | Chrome::Activity | Chrome::Sidebar | Chrome::Status => {
                let style = style.opacity(open).pointer_events(PointerEvents::None);
                match chrome {
                    Chrome::Title => style
                        .max_h(move || px(metric("title") * open()))
                        .overflow_hidden()
                        .translate_y(move || DefiniteLength::from(px(-8.0 * (1.0 - open())))),
                    Chrome::Activity => style
                        .w(move || px(metric("rail") * open()))
                        .overflow_hidden()
                        .translate_x(move || DefiniteLength::from(px(-18.0 * (1.0 - open())))),
                    Chrome::Sidebar => style
                        .overflow_hidden()
                        .translate_x(move || DefiniteLength::from(px(-22.0 * (1.0 - open())))),
                    Chrome::Status => style
                        .max_h(move || px(metric("status") * open()))
                        .overflow_hidden()
                        .translate_y(move || DefiniteLength::from(px(8.0 * (1.0 - open())))),
                    _ => unreachable!(),
                }
            }
            Chrome::Prose => {
                let breath = move || {
                    let t = motion.get().map_or(1.0, |p| (p - 0.62) / 0.38);
                    let t = t.clamp(0.0, 1.0);
                    (t * std::f32::consts::TAU).sin() * (1.0 - t)
                };
                style
                    .scale(move || 1.0 - 0.018 * breath())
                    .translate_y(move || DefiniteLength::from(px(6.0 * breath())))
            }
            Chrome::Exit => {
                let reveal = move || 1.0 - open();
                let spring = move || {
                    let t = reveal();
                    t + 0.23 * (t * std::f32::consts::PI).sin() * t
                };
                style
                    .opacity(reveal)
                    .scale(move || 0.92 + 0.08 * spring())
                    .translate_y(move || DefiniteLength::from(px(-12.0 * (1.0 - spring()))))
            }
        },
    )
}

pub(super) fn exit_pill(shell: Rc<Shell>) -> impl IntoElement {
    let material = shell.clone();
    animate_chrome(
        view()
            .absolute()
            .top(px(14.0))
            .right(px(18.0))
            .z_index(5)
            .group_named("zen-exit-pill")
            .child(super::local_glass_surface_when(px(15.0), move || {
                material.mode_glass_allowed()
            }))
            .child(
                nsh_base::button()
                    .accessibility_label("退出禅模式")
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .h(px(30.0))
                    .rounded_full()
                    .app_class(CONTROL_STATES)
                    .child(text("退出禅模式").text_size(px(font_size("meta"))))
                    .child(shortcut_cap("F11"))
                    .on_press({
                        let shell = shell.clone();
                        move |_: &()| shell.run("texzi.view.exitZen")
                    }),
            ),
        &shell,
        Chrome::Exit,
    )
}

async fn move_motion(
    shell: &std::rc::Weak<Shell>,
    epoch: u64,
    from: f32,
    to: f32,
    millis: f32,
) -> bool {
    let initial = nsh_core::time::now();
    loop {
        let frame = next_frame().await;
        let Some(shell) = shell.upgrade() else {
            return false;
        };
        if !shell.writing_transition_is_current(epoch) {
            return false;
        }
        let elapsed = frame.saturating_duration_since(initial).as_secs_f32() * 1000.0;
        let progress = (elapsed / millis).clamp(0.0, 1.0);
        shell
            .zen_window
            .motion
            .set(Some(from + (to - from) * progress));
        if progress == 1.0 {
            return true;
        }
    }
}

impl Shell {
    pub(super) fn zen_inactive_pane_concealment(&self) -> f32 {
        self.zen_window.motion.get().map_or_else(
            || if self.zen.get() { 1.0 } else { 0.0 },
            |progress| damped(progress, 0.19, FRAME_SWITCH),
        )
    }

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
        let Some(epoch) = self.begin_writing_transition() else {
            return;
        };
        let created = enter && self.capture_writing_origin();

        // Core tests exercise the product's shortcut routing without an AppWindow.
        #[cfg(test)]
        {
            if let Some(probe) = self.zen_window.native_probe.borrow().clone() {
                self.animate_zen(enter, epoch, created, move || probe(enter));
            } else {
                self.apply_zen_view(enter, epoch, false);
            }
        }

        #[cfg(not(test))]
        {
            let Some(host) = self.draft_dialog_host.node() else {
                self.abort_writing_origin(created);
                self.finish_writing_transition(epoch);
                self.notice.set("当前窗口尚未就绪，无法切换禅模式。".into());
                return;
            };
            let current_session = self.zen_window.native.get();
            self.animate_zen(enter, epoch, created, move || {
                let focus = created
                    .then(|| nsh_platform_windows::focused_text_menu_target(host))
                    .flatten();
                let result = if enter {
                    nsh_platform_windows::enter_zen_full_screen(host).map(Some)
                } else if let Some(session) = current_session {
                    nsh_platform_windows::exit_zen_full_screen(host, session).map(|()| None)
                } else {
                    Err("全屏会话已失效")
                };
                (focus, result)
            });
        }
    }

    fn animate_zen(
        self: &Rc<Self>,
        enter: bool,
        epoch: u64,
        created: bool,
        switch_window: impl FnOnce() -> NativeSwitch + Send + 'static,
    ) {
        if enter {
            self.zen_window
                .previous
                .set(self.window.state().map(|state| state.placement));
        }
        self.zen_window.changing.set(true);
        let animated = !nsh_core::element::reduce_motion();
        if animated {
            self.zen_window
                .motion
                .set(Some(if enter { 0.0 } else { 1.0 }));
        }
        let weak = Rc::downgrade(self);
        self.owner.run(|| {
            spawn(async move {
                if animated
                    && enter
                    && !move_motion(&weak, epoch, 0.0, FRAME_SWITCH, ENTER_CHROME_MS).await
                {
                    return;
                }
                if let Some(shell) = weak.upgrade()
                    && (shell.modal.get()
                        || shell.panel_composing()
                        || shell.current().is_some_and(|doc| doc.gate.busy()))
                {
                    shell.zen_window.queued_toggle.set(false);
                    shell.zen_window.motion.set(None);
                    shell.abort_writing_origin(created);
                    shell.finish_writing_transition(epoch);
                    shell.zen_window.changing.set(false);
                    if enter {
                        shell.zen_window.previous.set(None);
                    }
                    return;
                }
                let (focus, result) = run_on_main_thread(switch_window)
                    .await
                    .unwrap_or((None, Err("窗口线程未响应")));
                let Some(shell) = weak.upgrade() else {
                    return;
                };
                match result {
                    Ok(native) => {
                        shell.zen_window.native.set(native);
                        shell.capture_writing_focus(epoch, focus);
                        shell.apply_zen_view(enter, epoch, animated);
                    }
                    Err(reason) => {
                        shell.zen_window.queued_toggle.set(false);
                        shell.zen_window.motion.set(None);
                        shell.abort_writing_origin(created);
                        shell.finish_writing_transition(epoch);
                        if enter {
                            shell.zen_window.previous.set(None);
                        }
                        let action = if enter { "进入" } else { "退出" };
                        shell.notice.set(format!("未能{action}禅模式（{reason}）"));
                    }
                }
                shell.zen_window.changing.set(false);
            });
        });
    }

    pub(super) fn toggle_zen(self: &Rc<Self>) {
        if self.zen_window.changing.get_untracked()
            || self.writing_modes.changing_layout.get_untracked()
        {
            self.zen_window
                .queued_toggle
                .set(!self.zen_window.queued_toggle.get());
        } else {
            self.set_zen(!self.zen.get_untracked());
        }
    }

    pub(super) fn resume_queued_zen(self: &Rc<Self>) {
        if !self.writing_modes.changing_layout.get_untracked()
            && self.zen_window.queued_toggle.replace(false)
        {
            self.run(crate::native_menu::ZEN_COMMAND);
        }
    }

    fn apply_zen_view(self: &Rc<Self>, enter: bool, epoch: u64, animated: bool) {
        // The in-document panel is mounted under the editor and survives a
        // Zen layout change. Leave focus with its current owner.
        let keep_find = find_panel::owns_open_panel(self);
        let panel = self.panel.get_untracked();
        if enter && !keep_find && !matches!(panel.as_str(), "" | "folder" | "outline") {
            self.close_panel();
        }
        self.zen.set(enter);
        let refocus = (enter
            && !keep_find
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
        let focus_epoch = self.goto_line.focus_epoch();
        #[cfg(test)]
        if enter && self.zen_window.native_probe.borrow().is_none() {
            self.finish_writing_transition(epoch);
        }
        let shell = Rc::downgrade(self);
        self.owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                if animated {
                    let (from, to, duration) = if enter {
                        (FRAME_SWITCH, 1.0, ENTER_PROSE_MS)
                    } else {
                        (1.0, 0.0, EXIT_MS)
                    };
                    if !move_motion(&shell, epoch, from, to, duration).await {
                        return;
                    }
                    let _ = next_frame().await;
                }
                let Some(shell) = shell.upgrade() else {
                    return;
                };
                shell.zen_window.motion.set(None);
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
                if enter {
                    shell.finish_writing_transition(epoch);
                } else {
                    // The first new layout is in place before restoring the
                    // pre-session focus receiver and per-view scroll.
                    shell.complete_writing_transition(epoch, focus_epoch).await;
                }
                shell.resume_queued_zen();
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
