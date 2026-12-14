use super::*;
use nsh_core::desktop::WindowPlacement;
use nsh_core::time::{Instant, now};
use std::time::Duration;

#[cfg(test)]
mod timing_tests;

const FRAME_SWITCH: f32 = 0.70;
const ENTER_HANDOFF: Duration = Duration::from_millis(188);
const ENTER_DURATION: Duration = Duration::from_millis(328);
const EXIT_HANDOFF: Duration = Duration::from_millis(140);
const EXIT_DURATION: Duration = Duration::from_millis(326);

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
    transition_target: Cell<Option<bool>>,
    queued_target: Cell<Option<bool>>,
    motion: Signal<Option<f32>>,
    folder_before_zen: Cell<Option<bool>>,
    folder_suspended: Signal<bool>,
    restoring_folder: Cell<bool>,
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
            transition_target: Cell::new(None),
            queued_target: Cell::new(None),
            motion: signal(None),
            folder_before_zen: Cell::new(None),
            folder_suspended: signal(false),
            restoring_folder: Cell::new(false),
            native: Cell::new(None),
            #[cfg(test)]
            native_probe: RefCell::new(None),
        }
    }

    pub(super) fn folder_search_suspended(&self) -> bool {
        self.folder_suspended.get()
    }

    pub(super) fn reveal_folder_search(&self) {
        self.folder_suspended.set(false);
    }

    pub(super) fn restoring_folder_search(&self) -> bool {
        self.restoring_folder.get()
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

pub(super) fn reading_progress(shell: &Shell) -> impl Fn() -> f32 + Copy + 'static {
    let motion = shell.zen_window.motion;
    let zen = shell.zen;
    move || {
        motion.get().map_or_else(
            || if zen.get() { 1.0 } else { 0.0 },
            |progress| Chrome::Prose.hidden(progress),
        )
    }
}

pub(super) fn document_chrome_fraction(shell: &Shell) -> impl Fn() -> f32 + Copy + 'static {
    let motion = shell.zen_window.motion;
    let zen = shell.zen;
    // The breadcrumb and toolbar switch at the native handoff, where their height is zero.
    move || {
        motion.get().map_or_else(
            || if zen.get() { 0.0 } else { 1.0 },
            |progress| 1.0 - damped(progress, 0.32, FRAME_SWITCH),
        )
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
            .accessibility_elements_hidden(super::spotlight_covers_controls(shell.panel))
            .group_named("zen-exit-pill")
            .child(super::local_glass_surface_when(px(15.0), move || {
                material.mode_glass_allowed()
            }))
            .child(
                nsh_base::button()
                    .accessibility_label(crate::i18n::text("zen.exitZenMode"))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .h(px(30.0))
                    .rounded_full()
                    .app_class(CONTROL_STATES)
                    .child(
                        text(crate::i18n::text("zen.exitZenMode")).text_size(px(font_size("meta"))),
                    )
                    .child(dynamic({
                        let settings = shell.settings.clone();
                        move || {
                            settings
                                .shortcut_hint(crate::native_menu::ZEN_COMMAND)
                                .map(shortcut_cap)
                        }
                    }))
                    .on_press({
                        let shell = shell.clone();
                        move |_: &()| shell.run("texzi.view.exitZen")
                    }),
            ),
        &shell,
        Chrome::Exit,
    )
}

enum MotionEnd {
    Deadline,
    Reduced,
}

async fn move_motion(
    shell: &std::rc::Weak<Shell>,
    epoch: u64,
    from: f32,
    to: f32,
    deadline: Instant,
) -> Option<MotionEnd> {
    let initial = now();
    let duration = deadline.saturating_duration_since(initial);
    let mut frame = if duration.is_zero() || nsh_core::element::reduce_motion() {
        initial
    } else {
        next_frame().await
    };
    loop {
        let shell = shell.upgrade()?;
        if !shell.writing_transition_is_current(epoch) {
            return None;
        }
        let end = if nsh_core::element::reduce_motion() {
            Some(MotionEnd::Reduced)
        } else if frame >= deadline {
            Some(MotionEnd::Deadline)
        } else {
            None
        };
        let progress = if end.is_some() {
            1.0
        } else {
            frame.saturating_duration_since(initial).as_secs_f32() / duration.as_secs_f32()
        };
        shell
            .zen_window
            .motion
            .set(Some(from + (to - from) * progress));
        if progress == 1.0 {
            return Some(end.unwrap_or(MotionEnd::Deadline));
        }
        drop(shell);
        frame = next_frame().await;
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

    pub(super) fn zen_layout_is_transient(&self) -> bool {
        self.zen.get() || self.writing_modes.changing_layout.get()
    }

    pub(super) fn keep_normal_navigation_drawer(&self) -> bool {
        // The search sidebar already restores its drawer after the normal
        // layout commits. In other cases keep the last normal breakpoint.
        self.zen_layout_is_transient() && self.zen_window.folder_before_zen.get().is_none()
    }

    pub(super) fn set_zen(self: &Rc<Self>, enter: bool) {
        if let Some(target) = self.zen_window.transition_target.get() {
            self.zen_window
                .queued_target
                .set((target != enter).then_some(enter));
            return;
        }
        if self.zen.get_untracked() == enter {
            return;
        }
        let Some(epoch) = self.begin_writing_transition() else {
            return;
        };
        let created = enter && self.capture_writing_origin();
        if enter {
            self.zen_window.folder_before_zen.set(
                (self.panel.get_untracked() == "folder")
                    .then(|| self.compact_drawer.get_untracked()),
            );
        }

        // Core tests exercise the product's shortcut routing without an AppWindow.
        #[cfg(test)]
        {
            if let Some(probe) = self.zen_window.native_probe.borrow().clone() {
                self.animate_zen(enter, epoch, created, move || probe(enter));
            } else {
                self.apply_zen_view(enter, epoch, None);
            }
        }

        #[cfg(not(test))]
        {
            let Some(host) = self.draft_dialog_host.node() else {
                if enter {
                    self.zen_window.folder_before_zen.set(None);
                }
                self.abort_writing_origin(created);
                self.finish_writing_transition(epoch);
                self.notice
                    .set(crate::i18n::text("zen.windowIsNotReadyForZenMode").into());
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
                    Err(crate::i18n::text("zen.fullScreenSessionExpired"))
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
        let timing = (!nsh_core::element::reduce_motion()).then(|| {
            let start = now();
            let (handoff, duration) = if enter {
                (ENTER_HANDOFF, ENTER_DURATION)
            } else {
                (EXIT_HANDOFF, EXIT_DURATION)
            };
            (start + handoff, start + duration)
        });
        self.zen_window.transition_target.set(Some(enter));
        if enter {
            self.zen_window
                .previous
                .set(self.window.state().map(|state| state.placement));
        }
        self.zen_window.changing.set(true);
        let from = if enter { 0.0 } else { 1.0 };
        if timing.is_some() {
            self.zen_window.motion.set(Some(from));
        }
        let weak = Rc::downgrade(self);
        self.owner.run(|| {
            spawn(async move {
                let deadline = if let Some((handoff, deadline)) = timing {
                    match move_motion(&weak, epoch, from, FRAME_SWITCH, handoff).await {
                        Some(MotionEnd::Deadline) => Some(deadline),
                        // Keep the rest of this transition instant even if the preference
                        // changes again while the native window switch is pending.
                        Some(MotionEnd::Reduced) => None,
                        None => return,
                    }
                } else {
                    None
                };
                if let Some(shell) = weak.upgrade()
                    && (shell.modal.get()
                        || shell.panel_composing()
                        || shell.current().is_some_and(|doc| doc.gate.busy()))
                {
                    shell.abort_zen_transition(enter, epoch, created);
                    return;
                }
                let (focus, result) = run_on_main_thread(switch_window).await.unwrap_or((
                    None,
                    Err(crate::i18n::text("zen.windowThreadDidNotRespond")),
                ));
                let Some(shell) = weak.upgrade() else {
                    return;
                };
                match result {
                    Ok(native) => {
                        shell.zen_window.native.set(native);
                        shell.capture_writing_focus(epoch, focus);
                        shell.apply_zen_view(enter, epoch, deadline);
                        shell.zen_window.changing.set(false);
                    }
                    Err(reason) => {
                        shell.abort_zen_transition(enter, epoch, created);
                        let action = if enter {
                            crate::i18n::text("zen.enter")
                        } else {
                            crate::i18n::text("zen.exit")
                        };
                        shell.notice.set(crate::i18n::format(
                            "zen.transition",
                            &[("action", &action), ("reason", &reason)],
                        ));
                    }
                }
            });
        });
    }

    fn abort_zen_transition(&self, enter: bool, epoch: u64, created: bool) {
        self.zen_window.queued_target.set(None);
        self.zen_window.transition_target.set(None);
        self.zen_window.motion.set(None);
        self.abort_writing_origin(created);
        self.finish_writing_transition(epoch);
        if enter {
            self.zen_window.previous.set(None);
            self.zen_window.folder_before_zen.set(None);
        }
        self.zen_window.changing.set(false);
    }

    pub(super) fn toggle_zen(self: &Rc<Self>) {
        let requested = self
            .zen_window
            .queued_target
            .get()
            .or(self.zen_window.transition_target.get())
            .unwrap_or_else(|| self.zen.get_untracked());
        self.set_zen(!requested);
    }

    fn apply_zen_view(self: &Rc<Self>, enter: bool, epoch: u64, deadline: Option<Instant>) {
        let deadline = deadline.filter(|_| !nsh_core::element::reduce_motion());
        // The in-document panel is mounted under the editor and survives a
        // Zen layout change. Leave focus with its current owner.
        let keep_find = find_panel::owns_open_panel(self);
        let panel = self.panel.get_untracked();
        let restore_drawer = if enter {
            if panel == "folder" {
                // At handoff the sidebar has finished folding. Suspend its
                // active panel without closing the shared search state.
                let drawer = self
                    .zen_window
                    .folder_before_zen
                    .get()
                    .unwrap_or_else(|| self.compact_drawer.get_untracked());
                self.zen_window.folder_before_zen.set(Some(drawer));
                self.zen_window.folder_suspended.set(true);
            } else {
                self.zen_window.folder_before_zen.set(None);
                if !keep_find && !matches!(panel.as_str(), "" | "outline") {
                    self.close_panel();
                }
            }
            None
        } else {
            let drawer = self.zen_window.folder_before_zen.take();
            if panel == "folder" && self.zen_window.folder_search_suspended() {
                self.zen_window.restoring_folder.set(true);
            }
            self.zen_window.reveal_folder_search();
            drawer
        };
        self.zen.set(enter);
        if deadline.is_none() {
            self.zen_window.motion.set(None);
        }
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
                if let Some(deadline) = deadline {
                    // The native handoff and the new layout share one time budget.
                    let to = if enter { 1.0 } else { 0.0 };
                    match move_motion(&shell, epoch, FRAME_SWITCH, to, deadline).await {
                        Some(MotionEnd::Deadline) if enter => {
                            let _ = next_frame().await;
                        }
                        Some(_) => {}
                        None => return,
                    }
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
                    shell.preserve_typewriter_on_zen_entry(epoch);
                    shell.finish_writing_transition(epoch);
                } else {
                    if deadline.is_some() {
                        // Restore against the settled normal layout. A measurement
                        // waits for its commit without requesting another display frame.
                        let _ = shell.draft_dialog_host.measure().await;
                    }
                    if let Some(drawer) = restore_drawer
                        && shell.panel.get_untracked() == "folder"
                    {
                        shell.compact_drawer.set(drawer);
                    }
                    shell.complete_writing_transition(epoch, focus_epoch).await;
                    shell.zen_window.restoring_folder.set(false);
                }
                shell.zen_window.transition_target.set(None);
                if shell
                    .zen_window
                    .queued_target
                    .take()
                    .is_some_and(|target| target != shell.zen.get_untracked())
                {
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
