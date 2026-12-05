use super::fullscreen_zen::{PaneScroll, capture_panes, restore_panes};
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Typewriter,
    Spotlight,
    Focus,
    Quiet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Layout {
    Normal,
    Quiet,
}

pub(super) struct State {
    typewriter: Signal<bool>,
    spotlight: Signal<bool>,
    pub(super) layout: Signal<Layout>,
    pub(super) entering_quiet: Cell<bool>,
    pub(super) changing_layout: Signal<bool>,
    transition_epoch: Cell<u64>,
    restored_layout: Signal<Option<(u64, u64, bool)>>,
    origin: RefCell<Option<LayoutOrigin>>,
    focus_anchor: Rc<RefCell<Option<(Rc<()>, ElementRef)>>>,
}

struct LayoutOrigin {
    scrolls: Vec<PaneScroll>,
    focus: Option<nsh_platform_windows::TextMenuTarget>,
    anchor: Option<ElementRef>,
    document: Option<std::rc::Weak<Document>>,
    second: bool,
    rich: Option<bool>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            typewriter: signal(false),
            spotlight: signal(false),
            layout: signal(Layout::Normal),
            entering_quiet: Cell::new(false),
            changing_layout: signal(false),
            transition_epoch: Cell::new(0),
            restored_layout: signal(None),
            origin: RefCell::new(None),
            focus_anchor: Rc::new(RefCell::new(None)),
        }
    }
}

impl Shell {
    pub(super) fn writing_mode_active(&self, mode: Mode) -> bool {
        match mode {
            Mode::Typewriter => self.writing_modes.typewriter.get(),
            Mode::Spotlight => self.writing_modes.spotlight.get(),
            Mode::Focus => self.zen.get(),
            Mode::Quiet => self.writing_modes.layout.get() == Layout::Quiet,
        }
    }

    pub(super) fn toggle_writing_mode(self: &Rc<Self>, mode: Mode) {
        if self.modal.get()
            || self.panel_composing()
            || self
                .current()
                .is_some_and(|doc| doc.gate.busy() || doc.controls.open())
        {
            return;
        }
        let modes = &self.writing_modes;
        match mode {
            Mode::Typewriter => modes.typewriter.update(|enabled| *enabled = !*enabled),
            Mode::Spotlight => modes.spotlight.update(|enabled| *enabled = !*enabled),
            Mode::Focus => self.toggle_zen(),
            Mode::Quiet if self.zen_window.changing.get() || modes.changing_layout.get() => {}
            Mode::Quiet if self.zen.get() => {
                modes.entering_quiet.set(true);
                self.set_zen(false);
            }
            Mode::Quiet if modes.layout.get() == Layout::Normal => {
                self.enter_quiet_writing();
            }
            Mode::Quiet => {
                self.dismiss_quiet_writing();
            }
        }
    }

    pub(super) fn begin_writing_transition(&self) -> Option<u64> {
        let modes = &self.writing_modes;
        if modes.changing_layout.get_untracked() {
            return None;
        }
        modes.changing_layout.set(true);
        let epoch = modes.transition_epoch.get().wrapping_add(1);
        modes.transition_epoch.set(epoch);
        Some(epoch)
    }

    pub(super) fn writing_transition_is_current(&self, epoch: u64) -> bool {
        self.writing_modes.transition_epoch.get() == epoch
            && self.writing_modes.changing_layout.get_untracked()
    }

    pub(super) fn finish_writing_transition(&self, epoch: u64) {
        if self.writing_transition_is_current(epoch) {
            self.writing_modes.changing_layout.set(false);
        }
    }

    /// The one normal-layout origin shared by both temporary layouts.
    pub(super) fn capture_writing_origin(&self) -> bool {
        let mut origin = self.writing_modes.origin.borrow_mut();
        if origin.is_some() {
            return false;
        }
        let document = self.current();
        *origin = Some(LayoutOrigin {
            scrolls: capture_panes(self),
            focus: self.title_menu_target.get_untracked(),
            anchor: self
                .writing_modes
                .focus_anchor
                .borrow()
                .as_ref()
                .map(|&(_, anchor)| anchor),
            second: self.second_active.get(),
            rich: document.as_ref().map(|doc| doc.displayed_rich()),
            document: document.as_ref().map(Rc::downgrade),
        });
        true
    }

    pub(super) fn bind_writing_focus_anchor(&self, anchor: ElementRef) {
        let token = Rc::new(());
        let enter = self.writing_modes.focus_anchor.clone();
        let active = token.clone();
        anchor.on_focus_in(move || {
            enter.replace(Some((active.clone(), anchor)));
        });
        let leave = self.writing_modes.focus_anchor.clone();
        anchor.on_focus_out(move || {
            if leave
                .borrow()
                .as_ref()
                .is_some_and(|(owner, _)| Rc::ptr_eq(owner, &token))
            {
                leave.take();
            }
        });
    }

    pub(super) fn abort_writing_origin(&self, created: bool) {
        if created {
            self.writing_modes.origin.take();
        }
    }

    #[cfg(not(test))]
    pub(super) fn capture_writing_focus(
        &self,
        epoch: u64,
        focus: Option<nsh_platform_windows::TextMenuTarget>,
    ) {
        if self.writing_transition_is_current(epoch)
            && let Some(origin) = &mut *self.writing_modes.origin.borrow_mut()
            && origin.focus.is_none()
        {
            origin.focus = focus;
        }
    }

    async fn restore_writing_origin(self: &Rc<Self>, epoch: u64, focus_epoch: u64) {
        if !self.writing_transition_is_current(epoch)
            || self.zen.get()
            || self.writing_modes.layout.get() != Layout::Normal
        {
            return;
        }
        let Some(origin) = self.writing_modes.origin.take() else {
            return;
        };
        // A live search owns its focus, including a search opened while
        // writing. Otherwise restore the captured receiver if still owned
        // by this editor group, or use that group's normal focus target.
        let same_view = || {
            self.second_active.get() == origin.second
                && self.current().as_ref().map(Rc::as_ptr)
                    == origin.document.as_ref().map(std::rc::Weak::as_ptr)
                && self.current().as_ref().map(|doc| doc.displayed_rich()) == origin.rich
        };
        if same_view()
            && self.goto_line.focus_epoch() == focus_epoch
            && !find_panel::owns_open_panel(self)
            && !self.modal.get()
            && self.window.state().is_none_or(|window| window.focused)
        {
            let restored = if let Some(focus) = origin.focus {
                run_on_main_thread(move || nsh_platform_windows::finish_text_menu(focus, None))
                    .await
                    .unwrap_or(false)
            } else {
                false
            };
            if !restored
                && self.writing_transition_is_current(epoch)
                && self.goto_line.focus_epoch() == focus_epoch
                && same_view()
            {
                if let Some(anchor) = origin.anchor.filter(|anchor| anchor.node().is_some()) {
                    anchor.focus();
                } else {
                    self.focus_active_page();
                }
            }
        }
        if self.writing_transition_is_current(epoch) {
            let restored = same_view()
                .then(|| self.current().map(|doc| (epoch, doc.id, origin.second)))
                .flatten();
            restore_panes(self, origin.scrolls);
            self.writing_modes.restored_layout.set(restored);
        }
    }

    async fn settle_writing_transition(self: &Rc<Self>, epoch: u64, focus_epoch: u64) {
        let _ = next_frame().await;
        self.complete_writing_transition(epoch, focus_epoch).await;
        self.resume_queued_zen();
    }

    pub(super) async fn complete_writing_transition(self: &Rc<Self>, epoch: u64, focus_epoch: u64) {
        if self.writing_transition_is_current(epoch) {
            self.restore_writing_origin(epoch, focus_epoch).await;
            self.finish_writing_transition(epoch);
        }
    }

    fn enter_quiet_writing(self: &Rc<Self>) {
        let Some(epoch) = self.begin_writing_transition() else {
            return;
        };
        self.capture_writing_origin();
        #[cfg(test)]
        {
            self.writing_modes.layout.set(Layout::Quiet);
            self.finish_writing_transition(epoch);
        }
        #[cfg(not(test))]
        {
            let target = self.draft_dialog_host.node();
            let weak = Rc::downgrade(self);
            self.owner.run(|| {
                spawn(async move {
                    let focus = if let Some(host) = target {
                        run_on_main_thread(move || {
                            nsh_platform_windows::focused_text_menu_target(host)
                        })
                        .await
                        .ok()
                        .flatten()
                    } else {
                        None
                    };
                    let Some(shell) = weak.upgrade() else { return };
                    if !shell.writing_transition_is_current(epoch) {
                        return;
                    }
                    shell.capture_writing_focus(epoch, focus);
                    shell.writing_modes.layout.set(Layout::Quiet);
                    shell
                        .settle_writing_transition(epoch, shell.goto_line.focus_epoch())
                        .await;
                });
            });
        }
    }

    pub(super) fn dismiss_quiet_writing(self: &Rc<Self>) -> bool {
        let modes = &self.writing_modes;
        if modes.layout.get() != Layout::Quiet || self.zen_window.changing.get() {
            return false;
        }
        let Some(epoch) = self.begin_writing_transition() else {
            return false;
        };
        modes.layout.set(Layout::Normal);
        let focus_epoch = self.goto_line.focus_epoch();
        let shell = Rc::downgrade(self);
        self.owner.run(|| {
            spawn(async move {
                let Some(shell) = shell.upgrade() else { return };
                shell.settle_writing_transition(epoch, focus_epoch).await;
            });
        });
        true
    }
}

fn active_pane(shell: &Shell, doc: &Rc<Document>, second: bool) -> bool {
    !shell.modal.get()
        && shell.second_active.get() == second
        && !shell.panel_composing()
        && !doc.gate.busy()
        && doc.large.is_none()
        && shell
            .current()
            .is_some_and(|current| Rc::ptr_eq(&current, doc))
}

pub(super) fn editor_layer(shell: Rc<Shell>, doc: Rc<Document>, second: bool) -> impl IntoElement {
    let viewport = signal((0.0, 0.0));
    let target = doc.clone();
    let typing_shell = shell.clone();
    let typewriter_target = computed(move || {
        if !typing_shell.writing_modes.typewriter.get()
            || typing_shell.writing_modes.changing_layout.get()
            || typing_shell.zen_window.changing.get()
            || !active_pane(&typing_shell, &target, second)
            || target.editing_focus.get() != Some(target.displayed_rich())
        {
            return None;
        }
        let native = target.gate.selection_view();
        let _ = native.has_selection();
        let snapshot = native.snapshot().ok()?;
        let footprint = viewport.get();
        (footprint.1 > 0.0).then_some((
            snapshot.revision,
            snapshot.view_epoch,
            target.displayed_rich(),
            footprint,
        ))
    });
    let target = doc.clone();
    let enabled = shell.writing_modes.typewriter;
    let restored_layout = shell.writing_modes.restored_layout;
    let id = doc.id;
    let ignored_restore = Rc::new(Cell::new(restored_layout.get_untracked()));
    let centered = Rc::new(Cell::new(None));
    effect(move || {
        if !enabled.get() {
            ignored_restore.set(restored_layout.get());
            centered.set(None);
            return;
        }
        let Some(request) = typewriter_target.get() else {
            centered.set(None);
            return;
        };
        let restored = restored_layout.get();
        if restored != ignored_restore.replace(restored)
            && restored.is_some_and(|(_, target, group)| target == id && group == second)
        {
            centered.set(Some(request));
            return;
        }
        if centered.get() == Some(request) {
            return;
        }
        let centered = centered.clone();
        let doc = target.clone();
        spawn(async move {
            let _ = next_frame().await;
            if typewriter_target.get() != Some(request) {
                return;
            }
            if request.2 {
                if let Some(api) = doc.rich_reference.api::<RichEditorApi>() {
                    api.reveal_primary_caret(None);
                    centered.set(Some(request));
                }
            } else if let Some(api) = doc.reference.api::<EditorApi>() {
                api.reveal_primary_caret(None);
                centered.set(Some(request));
            }
        });
    });
    let follow = doc.body;
    view()
        .absolute()
        .inset(px(0.0))
        .follow(Some(follow))
        .overflow_hidden()
        .pointer_events(PointerEvents::None)
        .accessible(false)
        .on_layout(move |bounds: &Bounds<Points>| {
            let size = (bounds.size.width.0, bounds.size.height.0);
            if size != viewport.get_untracked() {
                viewport.set(size);
            }
        })
        .child(dynamic(move || {
            if !shell.writing_modes.spotlight.get()
                || !active_pane(&shell, &doc, second)
                || doc.gate.selection_view().has_selection()
                || doc
                    .gate
                    .recovery_selection()
                    .is_none_or(|selection| selection.ranges.len() != 1)
            {
                return None;
            }
            let (top, bottom, height) = if doc.displayed_rich() {
                doc.rich_reference
                    .api::<RichEditorApi>()?
                    .paragraph_viewport()
            } else {
                doc.reference.api::<EditorApi>()?.paragraph_viewport()
            }?;
            let high_contrast = tokens().number("workbench-high-contrast") == Some(1.0);
            Some(
                view()
                    .absolute()
                    .inset(px(0.0))
                    .pointer_events(PointerEvents::None)
                    .child(when(
                        move || !high_contrast && top > 0.0,
                        move || veil(0.0, top),
                    ))
                    .child(when(
                        move || !high_contrast && bottom < height,
                        move || veil(bottom, height - bottom),
                    ))
                    .child(
                        view()
                            .test_id("texzi.writing.spotlight-active-paragraph")
                            .absolute()
                            .top(px(top))
                            .left(px(0.0))
                            .w(px(2.0))
                            .h(px(bottom - top))
                            .bg(|| color("ring"))
                            .pointer_events(PointerEvents::None),
                    ),
            )
        }))
}

fn veil(top: f32, height: f32) -> View {
    view()
        .absolute()
        .top(px(top))
        .left(px(0.0))
        .right(px(0.0))
        .h(px(height))
        .bg(|| color("paper").opacity(0.16))
        .pointer_events(PointerEvents::None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, Size, element::Root,
        tailwind::state::FOCUSED,
    };

    #[component]
    fn WritingModesFixture() -> impl IntoElement {
        let shell = Shell::new();
        let original = "第一段  \r\n\r\n第二段原字节\n";
        let left = shell.add_with_mode(
            NativeView::fixture(original),
            Some(PathBuf::from("writing.md")),
            Some(false),
        );
        let right = shell.mount_split(&left, false).unwrap();
        right.gate.to_rich();
        shell.focus_group(2);
        let anchor = element_ref();
        shell.bind_writing_focus_anchor(anchor);
        view()
            .child(
                nsh_base::button()
                    .element_ref(&anchor)
                    .accessibility_label("writing original library")
                    .on_press(|_: &()| {}),
            )
            .child(
                nsh_base::button()
                    .accessibility_label("writing mode test")
                    .on_press(move |_: &()| {
                        let before = right.source.snapshot().unwrap();
                        let rich_before = right.gate.recovery_selection();
                        assert!(!shell.writing_mode_active(Mode::Typewriter));
                        assert!(!shell.writing_mode_active(Mode::Spotlight));
                        shell.toggle_writing_mode(Mode::Typewriter);
                        shell.toggle_writing_mode(Mode::Spotlight);
                        shell.toggle_writing_mode(Mode::Quiet);
                        assert!(shell.writing_mode_active(Mode::Quiet));
                        assert_eq!(
                            shell
                                .writing_modes
                                .origin
                                .borrow()
                                .as_ref()
                                .and_then(|origin| origin.anchor)
                                .and_then(|anchor| anchor.node()),
                            anchor.node(),
                        );
                        shell.toggle_writing_mode(Mode::Focus);
                        assert!(shell.writing_mode_active(Mode::Focus));
                        assert!(!shell.writing_mode_active(Mode::Quiet));
                        shell.toggle_writing_mode(Mode::Quiet);
                        assert!(!shell.writing_mode_active(Mode::Focus));
                        assert!(shell.writing_mode_active(Mode::Quiet));
                        assert!(shell.dismiss_quiet_writing());
                        let original_epoch = shell.writing_modes.transition_epoch.get();
                        shell.toggle_writing_mode(Mode::Quiet);
                        assert_eq!(shell.writing_modes.transition_epoch.get(), original_epoch);
                        assert!(shell.writing_modes.origin.borrow().is_some());
                        assert!(shell.writing_mode_active(Mode::Typewriter));
                        assert!(shell.writing_mode_active(Mode::Spotlight));
                        assert!(!shell.writing_mode_active(Mode::Quiet));
                        assert!(Rc::ptr_eq(&shell.primary().unwrap(), &left));
                        assert!(Rc::ptr_eq(&shell.current().unwrap(), &right));
                        assert_eq!(
                            before.selections,
                            right.source.snapshot().unwrap().selections
                        );
                        assert_eq!(right.gate.recovery_selection(), rich_before);
                        assert_eq!(
                            right.source.current_body().unwrap().to_utf8(),
                            original.as_bytes()
                        );
                    }),
            )
    }

    #[test]
    fn writing_layouts_keep_the_active_split_and_preserve_source() {
        let size = Size::new(px(800.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(nsh_core::element::Environment {
            os: nsh_core::platform::Os::Windows,
            window: size,
            ..Default::default()
        });
        core.mount_root(&Root::new::<WritingModesFixture>(|| ()));
        let labels: std::collections::HashMap<_, _> = (0..8)
            .filter_map(|_| core.commit())
            .flat_map(|batch| batch.items)
            .filter_map(|item| match item {
                MountItem::ViewProps { id, props } => props
                    .accessibility
                    .label
                    .as_ref()
                    .map(|label| (label.to_string(), id)),
                _ => None,
            })
            .collect();
        let original = labels["writing original library"];
        core.set_states(original, FOCUSED);
        core.component_event(original, EventKind::Focus, &EventPayload::None);
        // Core publishes focus-within observers on the native commit.
        let _ = core.commit();
        core.run_component_tasks();
        let button = labels["writing mode test"];
        assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
        let mut restored = false;
        for _ in 0..8 {
            if core.wants_frame() {
                core.run_frame(nsh_core::time::now());
            }
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                restored |= batch.items.into_iter().any(|item|
                    matches!(item, MountItem::Command { id, command: Command::Focus } if id == original)
                );
            }
        }
        assert!(
            restored,
            "the non-body control receives the focus command after settling"
        );
    }
}
