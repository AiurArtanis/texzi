use super::fullscreen_zen::{PaneScroll, capture_panes, restore_panes};
use super::*;

#[cfg(test)]
mod spotlight_column_tests;
#[cfg(test)]
mod typewriter_eof_tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Typewriter,
    Spotlight,
    Zen,
}

impl Mode {
    pub(super) const ALL: [Self; 3] = [Self::Typewriter, Self::Spotlight, Self::Zen];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Typewriter => crate::i18n::text("writingmodes.typewriterMode"),
            Self::Spotlight => crate::i18n::text("writingmodes.spotlightMode"),
            Self::Zen => crate::i18n::text("framecontext.zenMode"),
        }
    }

    pub(super) fn command(self) -> &'static str {
        match self {
            Self::Typewriter => crate::native_menu::TYPEWRITER_COMMAND,
            Self::Spotlight => crate::native_menu::WRITING_SPOTLIGHT_COMMAND,
            Self::Zen => crate::native_menu::ZEN_COMMAND,
        }
    }

    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Typewriter => "typewriter-mode",
            Self::Spotlight => "spotlight-writing",
            Self::Zen => "zen-focus",
        }
    }
}

pub(super) fn settings_card(shell: Rc<Shell>) -> impl IntoElement {
    view()
        .test_id("texzi.settings.writing-modes")
        .w_full()
        .child(
            text(crate::i18n::text("writingmodes.writingModes"))
                .pt(px(14.0))
                .pb(px(8.0))
                .border_b(px(1.0))
                .border_color(|| color("seam-strong"))
                .text_size(px(14.0))
                .line_height(px(20.0))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .children(Mode::ALL.map(|mode| {
            let state = shell.clone();
            let run = shell.clone();
            let selected = move || state.writing_mode_active(mode);
            let marked = selected.clone();
            let icon_state = selected.clone();
            let name = mode.label();
            let detail = match mode {
                Mode::Typewriter => {
                    crate::i18n::text("writingmodes.keepTheCurrentLineCentered").to_owned()
                }
                Mode::Spotlight => {
                    crate::i18n::text("writingmodes.highlightTheCurrentParagraph").to_owned()
                }
                Mode::Zen => crate::i18n::text("writingmodes.fullScreenWritingF11").to_owned(),
            };
            let detail = shell
                .settings
                .shortcut_hint(mode.command())
                .map_or_else(|| detail.clone(), |key| format!("{detail} · {key}"));
            nsh_base::button()
                .accessibility_label(name)
                .accessibility_hint(detail.clone())
                .selected(selected)
                .app_class(CONTROL_STATES)
                .flex_row()
                .items_center()
                .py(px(14.0))
                .gap(px(8.0))
                .border_b(px(1.0))
                .border_color(quiet_divider_color)
                .child(crate::origami_icons::state_glyph(
                    mode.icon(),
                    18.0,
                    icon_state,
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(4.0))
                        .child(
                            text(name)
                                .text_size(px(13.5))
                                .line_height(px(20.0))
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .child(
                            text(detail)
                                .text_size(px(12.5))
                                .line_height(px(19.0))
                                .text_color(|| color("ink-2")),
                        ),
                )
                .child(
                    view()
                        .w(px(14.0))
                        .flex_shrink_0()
                        .child(when(marked, || text("✓").text_color(|| color("iris")))),
                )
                .on_press(move |_: &()| {
                    if mode == Mode::Zen && run.settings_active() {
                        run.show_documents();
                    }
                    run.run(mode.command());
                })
        }))
}

pub(super) struct State {
    typewriter: Signal<TypewriterState>,
    spotlight: Signal<bool>,
    pub(super) changing_layout: Signal<bool>,
    transition_epoch: Cell<u64>,
    restored_layout: Signal<Option<LayoutRestore>>,
    origin: RefCell<Option<LayoutOrigin>>,
    focus_anchor: Rc<RefCell<Option<(Rc<()>, ElementRef)>>>,
    #[cfg(test)]
    pub(super) native_focus_reply: RefCell<Option<tokio::sync::oneshot::Receiver<bool>>>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct TypewriterState {
    enabled: bool,
    generation: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TypewriterOrigin {
    generation: u64,
    revision: u64,
    view_epoch: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LayoutRestore {
    epoch: u64,
    document: u64,
    second: bool,
    caret: Option<TypewriterOrigin>,
}

struct LayoutOrigin {
    scrolls: Vec<PaneScroll>,
    focus: Option<nsh_platform_windows::TextMenuTarget>,
    anchor: Option<ElementRef>,
    document: Option<std::rc::Weak<Document>>,
    second: bool,
    rich: Option<bool>,
    typewriter: Option<TypewriterOrigin>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            typewriter: signal(TypewriterState::default()),
            spotlight: signal(false),
            changing_layout: signal(false),
            transition_epoch: Cell::new(0),
            restored_layout: signal(None),
            origin: RefCell::new(None),
            focus_anchor: Rc::new(RefCell::new(None)),
            #[cfg(test)]
            native_focus_reply: RefCell::new(None),
        }
    }
}

impl Shell {
    pub(super) fn active_typewriter_generation(&self) -> Option<u64> {
        let state = self.writing_modes.typewriter.get();
        state.enabled.then_some(state.generation)
    }

    pub(super) fn writing_mode_checks(&self) -> [(&'static str, bool); 3] {
        Mode::ALL.map(|mode| (mode.command(), self.writing_mode_active(mode)))
    }

    pub(super) fn writing_mode_active(&self, mode: Mode) -> bool {
        match mode {
            Mode::Typewriter => self.writing_modes.typewriter.get().enabled,
            Mode::Spotlight => self.writing_modes.spotlight.get(),
            Mode::Zen => self.zen.get(),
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
            Mode::Typewriter => batch(|| {
                if !modes.typewriter.get_untracked().enabled
                    && let Some(doc) = self.current()
                {
                    doc.gate.selection_view().clear_pointer_selection();
                }
                modes.typewriter.update(|state| {
                    state.enabled = !state.enabled;
                    state.generation = state.generation.wrapping_add(1);
                });
            }),
            Mode::Spotlight => {
                if !nsh_core::element::reduce_motion() {
                    let fade =
                        nsh_core::LayoutTransition::new(nsh_core::LayoutCurve::EaseOut, 180.0);
                    nsh_core::element::animate_layout(nsh_core::LayoutAnimation {
                        create: Some(fade),
                        delete: Some(fade),
                        ..Default::default()
                    });
                }
                modes.spotlight.update(|enabled| *enabled = !*enabled);
            }
            Mode::Zen => self.toggle_zen(),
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

    /// Keep the original normal-layout focus and per-pane scroll throughout Zen.
    pub(super) fn capture_writing_origin(&self) -> bool {
        let mut origin = self.writing_modes.origin.borrow_mut();
        if origin.is_some() {
            return false;
        }
        let document = self.current();
        let typewriter = self.writing_modes.typewriter.get_untracked();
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
            typewriter: document
                .as_ref()
                .filter(|_| typewriter.enabled)
                .and_then(|doc| {
                    let caret = doc.gate.selection_view().snapshot().ok()?;
                    Some(TypewriterOrigin {
                        generation: typewriter.generation,
                        revision: caret.revision,
                        view_epoch: caret.view_epoch,
                    })
                }),
        });
        true
    }

    pub(super) fn preserve_typewriter_on_zen_entry(&self, epoch: u64) {
        if !self.writing_transition_is_current(epoch) {
            return;
        }
        let origin = self.writing_modes.origin.borrow();
        let (Some(origin), Some(doc)) = (origin.as_ref(), self.current()) else {
            return;
        };
        if let Some(caret) = origin.typewriter
            && self.writing_modes.typewriter.get_untracked().generation == caret.generation
            && origin.second == self.second_active.get()
            && origin.document.as_ref().map(std::rc::Weak::as_ptr) == Some(Rc::as_ptr(&doc))
            && origin.rich == Some(doc.displayed_rich())
        {
            // The existing caret did not move. Leave the newly laid-out viewport
            // where it is until the user moves the caret or the document changes.
            self.writing_modes.restored_layout.set(Some(LayoutRestore {
                epoch,
                document: doc.id,
                second: origin.second,
                caret: Some(caret),
            }));
        }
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
        if !self.writing_transition_is_current(epoch) || self.zen.get() {
            return;
        }
        let Some(origin) = self.writing_modes.origin.take() else {
            return;
        };
        // The normal layout has committed. Restore scroll while native focus is pending.
        restore_panes(self, origin.scrolls);
        // A live search owns its focus, including a search opened while
        // writing. Otherwise restore the captured receiver if still owned
        // by this editor group, or use that group's normal focus target.
        let same_view = || {
            self.second_active.get() == origin.second
                && self.current().as_ref().map(Rc::as_ptr)
                    == origin.document.as_ref().map(std::rc::Weak::as_ptr)
                && self.current().as_ref().map(|doc| doc.displayed_rich()) == origin.rich
        };
        let can_restore_focus = || {
            self.writing_transition_is_current(epoch)
                && same_view()
                && self.goto_line.focus_epoch() == focus_epoch
                && !find_panel::owns_open_panel(self)
                && !self.modal.get()
                && self.window.state().is_none_or(|window| window.focused)
        };
        if can_restore_focus() {
            let restored = self.finish_writing_focus(origin.focus).await;
            if !restored && can_restore_focus() {
                if let Some(anchor) = origin.anchor.filter(|anchor| anchor.node().is_some()) {
                    anchor.focus();
                } else {
                    self.focus_active_page();
                }
            }
        }
        if self.writing_transition_is_current(epoch) {
            let restored = same_view()
                .then(|| self.current())
                .flatten()
                .map(|doc| LayoutRestore {
                    epoch,
                    document: doc.id,
                    second: origin.second,
                    caret: None,
                });
            self.writing_modes.restored_layout.set(restored);
        }
    }

    async fn finish_writing_focus(
        &self,
        focus: Option<nsh_platform_windows::TextMenuTarget>,
    ) -> bool {
        #[cfg(test)]
        {
            let reply = self.writing_modes.native_focus_reply.take();
            if let Some(reply) = reply {
                return reply.await.expect("mounted workbench focus reply");
            }
        }
        if let Some(focus) = focus {
            run_on_main_thread(move || nsh_platform_windows::finish_text_menu(focus, None))
                .await
                .unwrap_or(false)
        } else {
            false
        }
    }

    pub(super) async fn complete_writing_transition(self: &Rc<Self>, epoch: u64, focus_epoch: u64) {
        if self.writing_transition_is_current(epoch) {
            self.restore_writing_origin(epoch, focus_epoch).await;
            self.finish_writing_transition(epoch);
        }
    }
}

fn active_pane(shell: &Shell, doc: &Rc<Document>, second: bool) -> bool {
    !shell.modal.get()
        && shell.second_active.get() == second
        && !shell.panel_composing()
        && doc.large.is_none()
        && shell
            .current()
            .is_some_and(|current| Rc::ptr_eq(&current, doc))
}

pub(super) fn editor_layer(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    rich_insets: impl Fn() -> (f32, f32) + 'static,
) -> [nsh_core::element::AnyElement; 2] {
    let viewport = signal((0.0, 0.0));
    let target = doc.clone();
    let typing_shell = shell.clone();
    let typewriter_target = computed(move || {
        if !typing_shell.writing_modes.typewriter.get().enabled
            || typing_shell.writing_modes.changing_layout.get()
            || typing_shell.zen_window.changing.get()
            || !active_pane(&typing_shell, &target, second)
            || target.gate.busy()
            || target.editing_focus.get() != Some(target.displayed_rich())
        {
            return None;
        }
        let native = target.gate.selection_view();
        let _ = native.has_selection();
        let snapshot = native.snapshot().ok()?;
        if native.selection_from_pointer(snapshot.revision) {
            return None;
        }
        let footprint = viewport.get();
        (footprint.1 > 0.0).then_some((
            snapshot.revision,
            snapshot.view_epoch,
            target.displayed_rich(),
            footprint,
        ))
    });
    let target = doc.clone();
    let typewriter = shell.writing_modes.typewriter;
    let restored_layout = shell.writing_modes.restored_layout;
    let id = doc.id;
    let ignored_restore = Rc::new(Cell::new(restored_layout.get_untracked()));
    let centered = Rc::new(Cell::new(None));
    effect(move || {
        let state = typewriter.get();
        if !state.enabled {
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
            && restored.is_some_and(|restore| {
                restore.document == id
                    && restore.second == second
                    && restore.caret.is_none_or(|caret| {
                        (caret.generation, caret.revision, caret.view_epoch)
                            == (state.generation, request.0, request.1)
                    })
            })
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
                    // This same selection is already being placed at the heading
                    // inset. Consume only its automatic follow, not the next edit.
                    if !api.outline_navigation_active() {
                        api.reveal_primary_caret(None);
                    }
                    centered.set(Some(request));
                }
            } else if let Some(api) = doc.reference.api::<EditorApi>() {
                api.reveal_primary_caret(None);
                centered.set(Some(request));
            }
        });
    });
    let follow = doc.body;
    let last_band = Cell::new(None);
    let spotlight = shell.writing_modes.spotlight;
    let rich = doc.gate.rich_mode;
    let mount_epoch = signal(0_u64);
    effect(move || {
        if spotlight.get() {
            let _ = rich.get();
            // A component ref's node is not reactive. When this editor
            // replaces its rich/source view, read the new API after commit
            // even if its viewport has the same dimensions as before.
            nsh_core::element::after_answer(move || {
                if let Some(epoch) = untracked(|| mount_epoch.try_get()) {
                    mount_epoch.try_set(epoch.wrapping_add(1));
                }
            });
        }
    });
    let spotlight_band = computed(move || {
        if !spotlight.get() || !active_pane(&shell, &doc, second) {
            last_band.set(None);
            return None;
        }
        let (width, _) = viewport.get();
        let _ = mount_epoch.get();
        let composing = doc.gate.busy();
        let retain_edge = composing || doc.gate.selection_view().has_selection();
        let (paragraph, span, slot) = if doc.displayed_rich() {
            let (left, right) = rich_insets();
            let api = doc.rich_reference.api::<RichEditorApi>()?;
            (
                api.paragraph_viewport(),
                Some((left, width - right)),
                api.paragraph_number_slot(),
            )
        } else if let Some(api) = doc.reference.api::<EditorApi>() {
            let slot = (shell.preference(settings::LINE_NUMBERS) == true).then_some(0.0);
            (api.paragraph_viewport(), api.text_viewport_span(), slot)
        } else {
            (None, None, None)
        };
        let band = paragraph.and_then(|band| clip_anchor(band, retain_edge));
        // The native input can briefly replace its selection before the
        // composed layout is available. Keep the visible band through it.
        let band = keep_composing_band(&last_band, composing, band)?;
        let (left, right) = span?;
        let (left, right) = (left.clamp(0.0, width), right.clamp(0.0, width));
        // A fold button or an unmeasured column never authorizes a marker.
        let marker = slot
            .map(|x| x + 3.0)
            .filter(|&x| x >= 3.0 && x + 3.0 <= left);
        (left < right).then_some((band, (left, width - right), marker))
    });
    let layer = move || {
        // Follow the editor vertically below its breadcrumb. The computed
        // paragraph insets keep both layers inside the same reading column.
        view()
            .absolute()
            .inset(px(0.0))
            .follow(Some(follow))
            .overflow_hidden()
            .pointer_events(PointerEvents::None)
            .accessible(false)
    };
    let layout = move || spotlight_band.get().unwrap_or_default();
    let data = move || layout().0;
    let insets = move || layout().1;
    let top = move || data().0;
    let bottom = move || data().1;
    let after = move || data().2 - bottom();
    let column = move || {
        view()
            .absolute()
            .top_0()
            .bottom_0()
            .left(move || px(insets().0))
            .right(move || px(insets().1))
            .pointer_events(PointerEvents::None)
    };
    let veils = move |glass| {
        column()
            .test_id("texzi.writing.spotlight-context")
            .child(when(
                move || top() > 0.0,
                move || veil(|| 0.0, top, false, glass),
            ))
            .child(when(
                move || after() > 0.0,
                move || veil(bottom, after, true, glass),
            ))
    };
    let has_band = move || spotlight_band.with(Option::is_some);
    // The text column receives only the veils; the number rail is a sibling.
    let underlay = when(
        move || has_band() && !spotlight_glass(),
        move || layer().z_index(-1).child(veils(false)),
    );
    let overlay = layer()
        .on_layout(move |bounds: &Bounds<Points>| {
            let size = (bounds.size.width.0, bounds.size.height.0);
            if size != viewport.get_untracked() {
                viewport.set(size);
            }
        })
        .child(when(
            move || has_band() && spotlight_glass(),
            move || veils(true),
        ))
        .child(when(has_band, move || {
            column().child(
                view()
                    .test_id("texzi.writing.spotlight-active-paragraph")
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(move || px(top()))
                    .h(move || px(bottom() - top()))
                    .pointer_events(PointerEvents::None),
            )
        }))
        .child(when(
            move || layout().2.is_some(),
            move || spotlight_accent(top, bottom, move || layout().2.unwrap_or_default()),
        ));
    [underlay.into_element(), overlay.into_element()]
}

fn spotlight_glass() -> bool {
    tokens().number("shell-wash") != Some(0.0)
}

type ParagraphBand = (f32, f32, f32);

fn clip_anchor((top, bottom, viewport): ParagraphBand, retain_edge: bool) -> Option<ParagraphBand> {
    let edge = 8.0_f32.min(viewport);
    if retain_edge {
        if bottom <= 0.0 {
            return Some((0.0, edge, viewport));
        }
        if top >= viewport {
            return Some((viewport - edge, viewport, viewport));
        }
    }
    let top = top.clamp(0.0, viewport);
    let bottom = bottom.clamp(0.0, viewport);
    (top < bottom).then_some((top, bottom, viewport))
}

fn keep_composing_band(
    previous: &Cell<Option<ParagraphBand>>,
    composing: bool,
    band: Option<ParagraphBand>,
) -> Option<ParagraphBand> {
    if composing && band.is_none() {
        return previous.get();
    }
    previous.set(band);
    band
}

fn spotlight_accent(
    top: impl Fn() -> f32 + Copy + 'static,
    bottom: impl Fn() -> f32 + Copy + 'static,
    left: impl Fn() -> f32 + Copy + 'static,
) -> View {
    use nsh_core::{
        Gradient, GradientKind, PropertyValue, StyleKey, element::Style, geometry::percentage,
    };

    let height = move || bottom() - top();
    let inset = move || (height() / 4.0).min(6.0);
    view()
        .test_id("texzi.writing.spotlight-number-marker")
        .absolute()
        .pointer_events(PointerEvents::None)
        .top(move || px(top() + inset()))
        .h(move || px(height() - 2.0 * inset()))
        .left(move || px(left()))
        .w(px(3.0))
        .rounded_full()
        .bg(|| {
            if spotlight_glass() {
                AdaptiveColor::TRANSPARENT
            } else {
                color("iris")
            }
        })
        .inline_style(|| {
            let gradients = if spotlight_glass() {
                let iris = current_color("iris");
                let faded = iris.opacity(0.35);
                vec![Gradient {
                    kind: GradientKind::Linear { angle: deg(180.0) },
                    stops: vec![
                        (faded, percentage(0.0)).into(),
                        (iris, percentage(0.22)).into(),
                        (iris, percentage(0.78)).into(),
                        (faded, percentage(1.0)).into(),
                    ],
                    repeating: false,
                }]
            } else {
                Vec::new()
            };
            Style::default().with(
                StyleKey::BackgroundImage,
                PropertyValue::Gradients(gradients.into()),
            )
        })
}

fn veil(
    top: impl Fn() -> f32 + 'static,
    height: impl Fn() -> f32 + 'static,
    below_paragraph: bool,
    glass: bool,
) -> View {
    let tint = || {
        let paper = color("paper");
        AdaptiveColor::new(paper.light.alpha(0.44), paper.dark.alpha(0.46))
    };
    let region = view()
        .absolute()
        .top(move || px(top()))
        .left(px(0.0))
        .right(px(0.0))
        .h(move || px(height()))
        .pointer_events(PointerEvents::None);
    if glass {
        region
            .backdrop_blur(px(1.05))
            .backdrop_saturate(1.06)
            .bg_linear(deg(if below_paragraph { 0.0 } else { 180.0 }))
            .gradient_from(tint)
            .gradient_via(tint)
            .gradient_via_position(nsh_core::geometry::percentage(0.8))
            .gradient_to(|| color("paper").opacity(0.02))
    } else {
        region.bg(|| {
            let paper = color("paper");
            if tokens().number("workbench-high-contrast") == Some(1.0) {
                return paper;
            }
            let tint = color("paper-subtle").opacity(0.72);
            AdaptiveColor::new(paper.light.blend(tint.light), paper.dark.blend(tint.dark))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_shell::reading_column_tests::{inspect, settle_layout};
    use nsh_core::{
        ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
        Size, element::Root, tailwind::state::FOCUSED,
    };

    const PARAGRAPHS: &str =
        "First paragraph.\r\n\r\nSecond paragraph.\n\nThird paragraph.\n\n> Quoted paragraph.\n";

    fn spotlight_source() -> String {
        let rest = (4..=80)
            .map(|number| format!("\nParagraph {number:02} retains its exact source.\n"))
            .collect::<String>();
        format!("{PARAGRAPHS}{rest}")
    }

    thread_local! {
        static SPOTLIGHT: RefCell<Option<(Rc<Shell>, Rc<Document>, Rc<Document>)>> =
            const { RefCell::new(None) };
        static SPOTLIGHT_VISUALS: RefCell<Option<Box<dyn Fn(Option<bool>, bool, Option<[u32; 4]>)>>> =
            const { RefCell::new(None) };
    }

    #[component]
    fn SpotlightWorkbench() -> impl IntoElement {
        SPOTLIGHT_VISUALS.with(|slot| {
            slot.replace(Some(Box::new(
                crate::origami::VisualPreferences::install_spotlight_fixture(),
            )));
        });
        let shell = Shell::new();
        let left = shell.add_with_mode(
            NativeView::fixture(&spotlight_source()),
            Some("spotlight-writing.md".into()),
            Some(true),
        );
        let right = shell.mount_split(&left, false).unwrap();
        right.gate.to_rich();
        shell.focus_group(2);
        shell.toggle_writing_mode(Mode::Spotlight);
        SPOTLIGHT.with(|slot| slot.replace(Some((shell.clone(), left, right))));
        render_shell(shell)
    }

    #[test]
    fn spotlight_mounts_both_fallback_regions_and_keeps_system_highlight() {
        use nsh_core::{Color, Filter, GradientKind, Points, ViewStyle, geometry::percentage};
        use std::collections::HashMap;

        let size = Size::new(px(960.0), px(640.0));
        let mut core = Core::new(nsh_platform_windows::DWriteTextEngine::default(), size);
        let environment = nsh_core::element::Environment {
            os: nsh_core::platform::Os::Windows,
            window: size,
            ..Default::default()
        };
        core.set_environment(environment);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<SpotlightWorkbench>(|| ()));

        let mut bands = HashMap::new();
        let mut contexts = std::collections::HashSet::new();
        let mut markers = std::collections::HashSet::new();
        let mut parents = HashMap::new();
        let mut stacks = HashMap::<NodeId, Vec<NodeId>>::new();
        let mut styles = HashMap::<NodeId, Box<ViewStyle>>::new();
        let mut painted_ink = HashMap::<NodeId, (Color, bool)>::new();
        let mut pointer = HashMap::new();
        let mut settle = |core: &mut Core<_>, quote: bool| {
            settle_layout(core, |item| match item {
                MountItem::Insert {
                    child,
                    parent,
                    before,
                } => {
                    parents.insert(child, parent);
                    let stack = stacks.entry(parent).or_default();
                    stack.retain(|&sibling| sibling != child);
                    let position = before
                        .and_then(|target| stack.iter().position(|&sibling| sibling == target))
                        .unwrap_or(stack.len());
                    stack.insert(position, child);
                }
                MountItem::ViewProps { id, props } => {
                    if props.test_id.as_deref() == Some("texzi.writing.spotlight-active-paragraph")
                    {
                        bands.insert(id, ());
                    }
                    if props.test_id.as_deref() == Some("texzi.writing.spotlight-context") {
                        contexts.insert(id);
                    }
                    if props.test_id.as_deref() == Some("texzi.writing.spotlight-number-marker") {
                        markers.insert(id);
                    }
                    pointer.insert(id, props.pointer_events);
                }
                MountItem::ViewStyle { id, style } => {
                    styles.insert(id, style);
                }
                MountItem::Text { id, text, .. } => {
                    let quoted = text.text == "Quoted paragraph.";
                    if quoted
                        || text.text == "First paragraph."
                        || (text.text.starts_with("Paragraph ")
                            && text.text.ends_with(" retains its exact source."))
                    {
                        painted_ink.insert(id, (text.spans[0].style.color, quoted));
                    } else {
                        painted_ink.remove(&id);
                    }
                }
                MountItem::Delete { id } => {
                    bands.remove(&id);
                    contexts.remove(&id);
                    if let Some(parent) = parents.remove(&id) {
                        stacks
                            .get_mut(&parent)
                            .unwrap()
                            .retain(|&child| child != id);
                    }
                    styles.remove(&id);
                    painted_ink.remove(&id);
                    markers.remove(&id);
                    pointer.remove(&id);
                }
                MountItem::Remove { id } => {
                    if let Some(parent) = parents.remove(&id) {
                        stacks
                            .get_mut(&parent)
                            .unwrap()
                            .retain(|&child| child != id);
                    }
                }
                _ => {}
            });
            let mut visible = bands
                .keys()
                .filter_map(|&id| core.measure(id).map(|bounds| (id, bounds)));
            let (id, band) = visible.next().expect("laid-out active Spotlight");
            assert!(
                visible.next().is_none(),
                "only one active group draws Spotlight"
            );
            let accent_column = parents[&id];
            let accent_layer = parents[&accent_column];
            let column = contexts
                .iter()
                .copied()
                .find(|node| core.measure(*node).is_some())
                .unwrap_or(accent_column);
            let veil_layer = parents[&column];
            let pane = parents[&veil_layer];
            assert_eq!(parents[&accent_layer], pane);
            let stack = &stacks[&pane];
            let (text_branch, ink, quote_frame) = painted_ink
                .iter()
                .find_map(|(&id, &(ink, quoted))| {
                    if quoted != quote {
                        return None;
                    }
                    let mut branch = id;
                    let mut quote_frame = None;
                    while let Some(&parent) = parents.get(&branch) {
                        if quote
                            && styles.get(&branch).is_some_and(|style| {
                                style.borders.widths.left == px(3.0)
                                    && !style.borders.colors[3].is_transparent()
                                    && !style.background_color.is_transparent()
                            })
                        {
                            quote_frame = core.measure(branch);
                        }
                        if parent == pane {
                            return Some((branch, ink, quote_frame));
                        }
                        branch = parent;
                    }
                    None
                })
                .expect("body text is painted in the active pane");
            let stack_position = |id| stack.iter().position(|&child| child == id).unwrap();
            let beneath_text = stack_position(veil_layer) < stack_position(text_branch);
            let mut active = markers.iter().filter(|&&id| core.measure(id).is_some());
            let marker = active.next().expect("one source gutter marker");
            assert!(active.next().is_none());
            let marker_style = &styles[marker];
            let marker_color = marker_style.background_color;
            let active_mark = core.measure(*marker).expect("laid-out active accent");
            let width = active_mark.frame.size.width;
            assert_eq!(width, px(3.0));
            assert!(active_mark.page.x + width <= band.page.x);
            assert!(
                marker_style
                    .corner_radius
                    .to_array()
                    .into_iter()
                    .all(|radius| {
                        radius.unwrap_or(marker_style.border_radius).0 >= width.0 / 2.0
                    })
            );
            if quote {
                let quote =
                    quote_frame.expect("the current quote has its 3 DIP border and filled box");
                assert!(active_mark.page.x + width <= quote.page.x);
                assert!(active_mark.page.y >= quote.page.y);
                assert!(
                    active_mark.page.y + active_mark.frame.size.height
                        <= quote.page.y + quote.frame.size.height
                );
                eprintln!("quote border={quote:?}, marker={active_mark:?}, order={stack:?}");
                assert!(
                    stack_position(accent_layer) > stack_position(text_branch),
                    "system Highlight uses the gutter overlay, not the quote border"
                );
                assert_eq!(marker_color, Color::from(nsh_core::color::rgb(SYSTEM[2])));
            }
            let mut regions: Vec<_> =
                parents
                    .iter()
                    .filter(|(child, parent)| **parent == column && **child != id)
                    .filter_map(|(&id, _)| {
                        let bounds = core.measure(id)?;
                        if bounds.frame.size.height <= Points::ZERO {
                            return None;
                        }
                        let style = &styles[&id];
                        // The platform can elide a redundant props update on a
                        // descendant of an already pointer-transparent layer.
                        assert!([id, column, veil_layer].into_iter().any(|node| {
                            matches!(pointer.get(&node), Some(PointerEvents::None))
                        }));
                        let filters = style
                            .effects
                            .as_ref()
                            .map_or_else(Vec::new, |effects| effects.backdrop_filters.clone());
                        Some((bounds, filters, style.background_color))
                    })
                    .collect();
            regions.sort_by(|(a, ..), (b, ..)| a.page.y.0.total_cmp(&b.page.y.0));
            let images = marker_style
                .effects
                .as_ref()
                .map_or_else(Vec::new, |effects| effects.background_images.clone());
            (
                band,
                (marker_color, active_mark.frame.size, images),
                regions,
                beneath_text,
                ink,
            )
        };
        let _ = settle(&mut core, false);
        let (_, _, right) = SPOTLIGHT.with(|slot| slot.take().unwrap());
        let visual = SPOTLIGHT_VISUALS.with(|slot| slot.take().unwrap());
        inspect(&mut core, {
            let right = right.clone();
            move || {
                let api = right.rich_reference.api::<RichEditorApi>().unwrap();
                let middle = api.selection_state().doc().child(0).node_size() as u32 + 3;
                api.set_selection(middle, middle);
            }
        });

        const SYSTEM: [u32; 4] = [0x172c41, 0xffecc1, 0x78e5ae, 0x102318];
        let visual = Rc::new(visual);
        let mut samples = Vec::new();
        let mut marker_samples = Vec::new();
        for (label, transparency, mica, contrast, dark) in [
            ("ordinary", Some(true), true, None, false),
            ("ordinary dark", Some(true), true, None, true),
            ("no Mica", None, false, None, false),
            ("reduced light", Some(false), false, None, false),
            ("reduced dark", Some(false), false, None, true),
            ("system contrast", Some(true), false, Some(SYSTEM), false),
            (
                "contrast and reduced",
                Some(false),
                false,
                Some(SYSTEM),
                true,
            ),
            ("restored", Some(true), true, None, false),
        ] {
            core.set_appearance(if dark {
                Appearance::Dark
            } else {
                Appearance::Light
            });
            inspect(&mut core, {
                let visual = visual.clone();
                move || visual(transparency, mica, contrast)
            });
            let (band, marker, regions, beneath_text, ink) = settle(&mut core, false);
            let (paper, tint, selection, selected_ink, iris) = inspect(&mut core, || {
                (
                    current_color("paper"),
                    current_color("paper-subtle"),
                    current_color("selected-bg"),
                    current_color("selected-text"),
                    current_color("iris"),
                )
            });
            if contrast.is_none() {
                let paper_color = crate::origami::sample_color("paper");
                assert_eq!(
                    paper,
                    if dark {
                        paper_color.dark
                    } else {
                        paper_color.light
                    }
                );
            }
            let paper_mix = paper.to_rgb().blend(tint.opacity(0.72).to_rgb());
            eprintln!(
                "{label}: band={band:?}, marker={marker:?}, regions={regions:?}, beneath_text={beneath_text}, ink={ink:?}"
            );
            if contrast.is_some() {
                assert_eq!(marker.0, Color::from(nsh_core::color::rgb(SYSTEM[2])));
                assert_eq!(ink, Color::from(nsh_core::color::rgb(SYSTEM[1])));
                assert_eq!(Color::from(selection), marker.0);
                assert_eq!(
                    Color::from(selected_ink),
                    Color::from(nsh_core::color::rgb(SYSTEM[3]))
                );
                assert!(selected_ink.contrast_ratio(selection) >= 4.5);
            }
            marker_samples.push((
                label,
                transparency != Some(false) && contrast.is_none(),
                marker,
                iris,
            ));
            samples.push((
                label,
                transparency,
                contrast,
                band,
                regions,
                beneath_text,
                ink,
                paper_mix,
            ));
        }

        for (label, transparency, contrast, band, regions, beneath_text, ink, paper_mix) in samples
        {
            assert!(band.page.x.0 >= 480.0, "{label}: only the active group");
            assert_eq!(regions.len(), 2, "{label}: both non-active regions");
            let [(above, _, _), (below, _, _)] = regions.as_slice() else {
                unreachable!()
            };
            assert_eq!(above.page.y + above.frame.size.height, band.page.y);
            assert_eq!(below.page.y, band.page.y + band.frame.size.height);
            for (region, filters, fill) in &regions {
                assert_eq!(
                    (region.page.x, region.frame.size.width),
                    (band.page.x, band.frame.size.width)
                );
                if transparency == Some(false) || contrast.is_some() {
                    assert!(filters.is_empty(), "{label}: fallback is unfiltered");
                    assert!(
                        beneath_text,
                        "{label}: fill must be beneath real editor text"
                    );
                    let expected = if contrast.is_some() {
                        nsh_core::color::rgb(SYSTEM[0])
                    } else {
                        paper_mix
                    };
                    assert_eq!(*fill, Color::from(expected), "{label}: painted background");
                    let ratio = Hsla::from(ink).contrast_ratio(Hsla::from(*fill));
                    eprintln!("{label}: mounted ink/background contrast {ratio:.3}:1");
                    assert!(ratio >= 4.5, "{label}: text must remain readable");
                } else {
                    assert!(
                        !beneath_text,
                        "{label}: blur samples the editor above its paper"
                    );
                    assert_eq!(
                        filters.as_slice(),
                        &[Filter::Blur(px(1.05)), Filter::Saturate(1.06)],
                        "{label}: ordinary blur and saturation"
                    );
                }
            }
        }

        for (label, glass, (base, size, images), iris) in marker_samples {
            if glass {
                let [gradient] = images.as_slice() else {
                    panic!("{label}: expected one active accent gradient, got {images:?}");
                };
                assert_eq!(gradient.kind, GradientKind::Linear { angle: deg(180.0) });
                assert!(!gradient.repeating);
                let mut stops = Vec::new();
                gradient.resolve_stops(size, &mut stops);
                let solid = Color::from(iris);
                let faded = Color::from(iris.opacity(0.35));
                eprintln!("{label}: accent base={base:?}, resolved stops={stops:?}");
                assert_eq!(
                    (base, stops.as_slice()),
                    (
                        Color::TRANSPARENT,
                        [
                            (faded, percentage(0.0)),
                            (solid, percentage(0.22)),
                            (solid, percentage(0.78)),
                            (faded, percentage(1.0)),
                        ]
                        .as_slice()
                    ),
                    "{label}: the background painter must receive one untinted base and both 22–78% plateaus"
                );
            } else {
                assert_eq!(base, Color::from(iris), "{label}: solid accent");
                assert!(images.is_empty(), "{label}: no gradient overlay");
            }
        }

        inspect(&mut core, {
            let visual = visual.clone();
            move || visual(Some(false), false, None)
        });
        for reverse in [false, true] {
            inspect(&mut core, {
                let right = right.clone();
                move || {
                    let api = right.rich_reference.api::<RichEditorApi>().unwrap();
                    let last = api.selection_state().doc().content().size() as u32 - 2;
                    let (anchor, head) = if reverse { (last, 2) } else { (2, last) };
                    api.set_selection(anchor, head);
                }
            });
            let _ = settle(&mut core, false);
            inspect(&mut core, {
                let right = right.clone();
                move || {
                    right
                        .rich_reference
                        .api::<RichEditorApi>()
                        .unwrap()
                        .set_scroll_top(850.0)
                }
            });
            let (band, _, regions, beneath_text, _) = settle(&mut core, false);
            let [(veil, filters, _)] = regions.as_slice() else {
                panic!("only the non-zero side is painted, reverse={reverse}: {regions:?}")
            };
            assert!(beneath_text && filters.is_empty());
            assert_eq!(band.frame.size.height, px(8.0));
            if reverse {
                assert_eq!(veil.page.y + veil.frame.size.height, band.page.y);
            } else {
                assert_eq!(veil.page.y, band.page.y + band.frame.size.height);
            }
            eprintln!("reduced edge reverse={reverse}: band={band:?}, veil={veil:?}");
        }

        inspect(&mut core, move || {
            visual(Some(false), false, Some(SYSTEM));
            let api = right.rich_reference.api::<RichEditorApi>().unwrap();
            let state = api.selection_state();
            let quoted = (0..3)
                .map(|index| state.doc().child(index).node_size() as u32)
                .sum::<u32>()
                + 3;
            api.set_selection(quoted, quoted);
            api.set_scroll_top(0.0);
        });
        let (_, _, regions, beneath_text, _) = settle(&mut core, true);
        assert!(beneath_text && regions.len() == 2);
    }

    #[test]
    fn spotlight_keeps_its_anchor_through_rich_selection_ime_and_group_change() {
        let size = Size::new(px(960.0), px(640.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(nsh_core::element::Environment {
            os: nsh_core::platform::Os::Windows,
            window: size,
            ..Default::default()
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<SpotlightWorkbench>(|| ()));
        let mut bands = std::collections::HashSet::new();
        let mut inputs = std::collections::HashSet::new();
        let mut preedit = std::collections::HashSet::new();
        let mut settle_band = |core: &mut Core<ApproxTextEngine>| {
            settle_layout(core, |item| match item {
                MountItem::ViewProps { id, props }
                    if props.test_id.as_deref()
                        == Some("texzi.writing.spotlight-active-paragraph") =>
                {
                    bands.insert(id);
                }
                MountItem::Input { id, config } if config.multiline => {
                    inputs.insert(id);
                }
                MountItem::Text { id, text, .. } => {
                    if text.text.contains("pinyin pinyin") {
                        preedit.insert(id);
                    } else {
                        preedit.remove(&id);
                    }
                }
                MountItem::Delete { id } => {
                    bands.remove(&id);
                    inputs.remove(&id);
                    preedit.remove(&id);
                }
                _ => {}
            });
            let bounds = bands
                .iter()
                .filter_map(|&id| core.measure(id))
                .collect::<Vec<_>>();
            assert_eq!(
                bounds.len(),
                1,
                "only the active group's Spotlight is laid out"
            );
            let composing = preedit
                .iter()
                .find_map(|&id| core.measure(id).filter(|rect| rect.page.x.0 >= 480.0));
            (
                bounds[0],
                inputs.iter().copied().collect::<Vec<NodeId>>(),
                composing,
            )
        };
        let (initial, _, _) = settle_band(&mut core);
        let (shell, left, right) = SPOTLIGHT.with(|slot| slot.take().unwrap());
        assert!(initial.page.x.0 >= 480.0, "{initial:?}");
        let view = right.clone();
        inspect(&mut core, move || {
            let api = view.rich_reference.api::<RichEditorApi>().unwrap();
            let right_of_break = api.selection_state().doc().child(0).node_size() as u32 + 3;
            api.set_selection(2, right_of_break);
        });
        let (selected, inputs, _) = settle_band(&mut core);
        assert!(
            (selected.page.y - initial.page.y).0.abs() <= 1.0,
            "{selected:?}"
        );
        assert!(inspect(&mut core, {
            let right = right.clone();
            move || right.gate.selection_view().has_selection()
        }));
        let input = inputs
            .into_iter()
            .find(|&id| {
                core.measure(id)
                    .is_some_and(|bounds| bounds.page.x.0 >= 480.0)
            })
            .expect("the active rich native input");
        assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));

        // A manual scroll away from both endpoints should retain the writing
        // anchor at the appropriate viewport edge, in either selection direction.
        let mut clipped = Vec::new();
        for reverse in [false, true] {
            inspect(&mut core, {
                let doc = right.clone();
                move || {
                    let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
                    let last = api.selection_state().doc().content().size() as u32 - 2;
                    let (anchor, head) = if reverse { (last, 2) } else { (2, last) };
                    api.set_selection(anchor, head);
                }
            });
            let _ = settle_band(&mut core);
            assert!(inspect(&mut core, {
                let doc = right.clone();
                move || {
                    let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
                    api.set_scroll_top(850.0);
                    api.scroll_top() >= 849.0
                }
            }));
            let (band, _, _) = settle_band(&mut core);
            assert!(
                (band.frame.size.height.0 - 8.0).abs() <= 1.0,
                "the remote anchor is an edge marker: {band:?}"
            );
            clipped.push(band.page.y.0);
        }
        assert!(
            clipped[1] - clipped[0] > 300.0,
            "forward and reverse anchors must identify opposite edges: {clipped:?}"
        );

        inspect(&mut core, {
            let doc = right.clone();
            move || {
                let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
                api.set_selection(2, 2);
                api.set_scroll_top(0.0);
            }
        });
        let (caret, _, _) = settle_band(&mut core);
        assert!((caret.frame.size.height.0 - 24.0).abs() <= 1.0, "{caret:?}");
        let compose = |core: &mut Core<ApproxTextEngine>, composing, text: &str| {
            assert!(core.component_event(
                input,
                EventKind::CompositionChange,
                &EventPayload::Map(vec![
                    ("composing", PayloadValue::Bool(composing)),
                    ("text", PayloadValue::Str(text.into())),
                ]),
            ));
        };
        let selection = |core: &mut Core<ApproxTextEngine>| {
            let doc = right.clone();
            inspect(core, move || {
                let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
                let state = api.selection_state();
                (state.selection().anchor(), state.selection().head())
            })
        };
        let source = spotlight_source();
        let source_bytes = |core: &mut Core<ApproxTextEngine>| {
            let doc = right.clone();
            inspect(core, move || doc.source.current_body().unwrap().to_utf8())
        };
        for trailing in [false, true] {
            inspect(&mut core, {
                let doc = right.clone();
                move || {
                    let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
                    let first = api.selection_state().doc().child(0).node_size() as u32;
                    let caret = if trailing { first - 1 } else { 2 };
                    api.set_selection(caret, caret);
                }
            });
            let _ = settle_band(&mut core);
            let anchor = selection(&mut core);
            assert_eq!(anchor.0, anchor.1);
            assert_eq!(anchor.0 == 2, !trailing);
            compose(&mut core, true, &"pinyin ".repeat(60));
            let (wrapped, _, paint) = settle_band(&mut core);
            assert!(inspect(&mut core, {
                let doc = right.clone();
                move || doc.gate.busy()
            }));
            let paint = paint.expect("the right rich paragraph emitted the actual preedit text");
            assert!(
                paint.frame.size.height.0 > caret.frame.size.height.0 + 16.0,
                "the rich editor's own text layout must wrap: {caret:?} -> {paint:?}"
            );
            assert!(
                (wrapped.page.y - caret.page.y).0.abs() <= 1.0,
                "{wrapped:?}"
            );
            assert!(
                (wrapped.frame.size.height - paint.frame.size.height)
                    .0
                    .abs()
                    <= 1.0,
                "Spotlight must cover every painted preedit line: {wrapped:?} vs {paint:?}"
            );
            assert_eq!(source_bytes(&mut core), source.as_bytes());
            assert_eq!(selection(&mut core), anchor);
            compose(&mut core, false, "");
            let (cancelled, _, paint) = settle_band(&mut core);
            assert!(paint.is_none(), "the canceled preedit no longer renders");
            assert_eq!(cancelled.frame.size.height, caret.frame.size.height);
            assert_eq!(source_bytes(&mut core), source.as_bytes());
            assert_eq!(selection(&mut core), anchor);
        }
        inspect(&mut core, {
            let doc = right.clone();
            move || {
                doc.rich_reference
                    .api::<RichEditorApi>()
                    .unwrap()
                    .set_selection(2, 2)
            }
        });
        let _ = settle_band(&mut core);

        compose(&mut core, true, "ni");
        assert!(core.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                count: 1,
                text: "你".into(),
            },
        ));
        let _ = settle_band(&mut core);
        assert_eq!(source_bytes(&mut core), source.as_bytes());
        assert!(inspect(&mut core, {
            let doc = right.clone();
            move || doc.gate.busy()
        }));
        assert_eq!(selection(&mut core), (2, 2));
        compose(&mut core, false, "");
        let _ = settle_band(&mut core);
        assert_eq!(selection(&mut core), (3, 3));
        assert_eq!(
            source_bytes(&mut core),
            source.replacen("First", "F你irst", 1).as_bytes()
        );
        assert!(!inspect(&mut core, {
            let doc = right.clone();
            move || doc.gate.busy()
        }));

        inspect(&mut core, move || shell.focus_group(1));
        let (other, _, _) = settle_band(&mut core);
        assert!(other.page.x.0 < 480.0, "{other:?}");
        assert_eq!(
            inspect(&mut core, move || left
                .source
                .current_body()
                .unwrap()
                .to_utf8()),
            source.replacen("First", "F你irst", 1).as_bytes()
        );
        drop(core);
        runtime.block_on(tokio::task::yield_now());
    }

    #[cfg(windows)]
    fn zen_probe_source() -> String {
        format!("{}\n", "000000 ".repeat(9).trim_end())
    }

    #[cfg(windows)]
    #[component]
    fn ZenReadingWorkbench() -> impl IntoElement {
        let shell = Shell::new();
        let doc = shell.add_with_mode(
            NativeView::fixture(&zen_probe_source()),
            Some("zen-reading-width.md".into()),
            Some(true),
        );
        ZEN_READING.with(|slot| slot.replace(Some((shell.clone(), doc))));
        render_shell(shell)
    }

    #[cfg(windows)]
    thread_local! {
        static ZEN_READING: RefCell<Option<(Rc<Shell>, Rc<Document>)>> =
            const { RefCell::new(None) };
    }

    #[cfg(windows)]
    #[test]
    fn zen_68ch_reflows_the_real_dwrite_paragraph_at_page_zoom() {
        use super::super::workspace_motion::{Zoom, page_zoom};
        use nsh_core::element::Environment;
        use nsh_core::platform::Os;
        use nsh_platform_windows::DWriteTextEngine;

        let large = Size::new(px(1600.0), px(900.0));
        let mut core = Core::new(DWriteTextEngine::default(), large);
        core.set_environment(Environment {
            os: Os::Windows,
            window: large,
            ..Default::default()
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<ZenReadingWorkbench>(|| ()));
        let mut column = None;
        let mut settle = |core: &mut Core<DWriteTextEngine>| {
            settle_layout(core, |item| match item {
                MountItem::ViewProps { id, props }
                    if props.test_id.as_deref() == Some("texzi.editor.reading-column") =>
                {
                    column = Some(id);
                }
                MountItem::Delete { id } if column == Some(id) => column = None,
                _ => {}
            });
            core.measure(column.expect("the active reading column"))
                .unwrap()
        };
        let _ = settle(&mut core);
        let (shell, doc) = ZEN_READING.with(|slot| slot.take().unwrap());
        inspect(&mut core, {
            let shell = shell.clone();
            move || shell.zen.set(true)
        });
        let normal = settle(&mut core);
        for _ in 0..3 {
            let shell = shell.clone();
            assert!(inspect(&mut core, move || page_zoom(&shell, Zoom::In)));
            let _ = settle(&mut core);
        }
        let large_zen = settle(&mut core);
        let (zoom, expected_width) = inspect(&mut core, {
            let doc = doc.clone();
            move || {
                let zoom = doc.page_zoom.scale();
                let font = shell.rich_body_font_size() * zoom * nsh_core::element::font_scale();
                let family = nsh_core::css_font_families("system-ui");
                let glyph_width =
                    nsh_core::element::measure_text(&format!("{font}px {family}"), &"0".repeat(68));
                let lines = if shell.preference(settings::LINE_NUMBERS) == true {
                    doc.gate.source_line_marks().0
                } else {
                    0
                };
                let gutter = nsh_base::rich_editor::view::source_gutter_width(lines);
                (zoom, glyph_width + px(gutter))
            }
        });
        assert!(zoom >= 1.3, "actual zoom: {zoom}");
        assert!(large_zen.frame.size.width.0 > 620.0, "{large_zen:?}");
        assert!(large_zen.frame.size.width.0 > normal.frame.size.width.0 + 40.0);
        assert!(
            (large_zen.frame.size.width - expected_width).0.abs() <= 1.0,
            "{large_zen:?}, DWrite expected {expected_width:?}"
        );
        let paragraph_height = |core: &mut Core<DWriteTextEngine>| {
            let doc = doc.clone();
            inspect(core, move || {
                let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
                let (top, bottom, _) = api.paragraph_viewport().expect("real DWrite geometry");
                bottom - top
            })
        };
        let single_line = paragraph_height(&mut core);
        let small = Size::new(px(420.0), px(680.0));
        core.set_viewport(small);
        core.set_environment(Environment {
            os: Os::Windows,
            window: small,
            ..Default::default()
        });
        let clipped = settle(&mut core);
        assert!(clipped.frame.size.width <= small.width, "{clipped:?}");
        let wrapped = paragraph_height(&mut core);
        assert!(
            wrapped >= single_line * 1.8,
            "the same actual paragraph must wrap: {single_line} -> {wrapped}"
        );
        assert_eq!(
            inspect(&mut core, move || doc
                .source
                .current_body()
                .unwrap()
                .to_utf8()),
            zen_probe_source().as_bytes()
        );
    }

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
                        shell.toggle_writing_mode(Mode::Zen);
                        assert!(shell.writing_mode_active(Mode::Zen));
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
                        shell.toggle_writing_mode(Mode::Zen);
                        assert!(!shell.writing_mode_active(Mode::Zen));
                        let original_epoch = shell.writing_modes.transition_epoch.get();
                        assert_eq!(original_epoch, 2);
                        assert!(shell.writing_modes.origin.borrow().is_some());
                        assert!(shell.writing_mode_active(Mode::Typewriter));
                        assert!(shell.writing_mode_active(Mode::Spotlight));
                        assert!(!shell.writing_mode_active(Mode::Zen));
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
