use super::fullscreen_zen::{PaneScroll, capture_panes, restore_panes};
use super::*;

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
            Self::Typewriter => "打字机模式",
            Self::Spotlight => "聚光灯模式",
            Self::Zen => "禅模式",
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
        .gap(px(6.0))
        .rounded(px(8.0))
        .child(
            text("写作模式")
                .text_size(px(font_size("label")))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .children(Mode::ALL.map(|mode| {
            let state = shell.clone();
            let run = shell.clone();
            let selected = move || state.writing_mode_active(mode);
            let marked = selected.clone();
            let name = mode.label();
            let detail = match mode {
                Mode::Typewriter => "保持当前行居中",
                Mode::Spotlight => "突出当前段落",
                Mode::Zen => "全屏写作 · F11",
            };
            nsh_base::button()
                .accessibility_label(name)
                .accessibility_hint(detail)
                .selected(selected)
                .app_class(CONTROL_STATES)
                .flex_row()
                .items_center()
                .min_h(px(30.0))
                .gap(px(8.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .child(crate::origami_icons::glyph(mode.icon(), 16.0))
                .child(text(name).flex_shrink_0())
                .child(
                    text(detail)
                        .flex_1()
                        .min_w(px(0.0))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_color(|| color("muted-readable")),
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
    typewriter: Signal<bool>,
    spotlight: Signal<bool>,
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
            Mode::Typewriter => modes.typewriter.update(|enabled| *enabled = !*enabled),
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
        if !self.writing_transition_is_current(epoch) || self.zen.get() {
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

pub(super) fn editor_layer(shell: Rc<Shell>, doc: Rc<Document>, second: bool) -> impl IntoElement {
    let viewport = signal((0.0, 0.0));
    let target = doc.clone();
    let typing_shell = shell.clone();
    let typewriter_target = computed(move || {
        if !typing_shell.writing_modes.typewriter.get()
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
    let last_band = Cell::new(None);
    let spotlight_band = computed(move || {
        if !shell.writing_modes.spotlight.get() || !active_pane(&shell, &doc, second) {
            last_band.set(None);
            return None;
        }
        let composing = doc.gate.busy();
        let band = if doc.displayed_rich() {
            doc.rich_reference
                .api::<RichEditorApi>()
                .and_then(|api| api.paragraph_viewport())
        } else {
            doc.reference
                .api::<EditorApi>()
                .and_then(|api| api.paragraph_viewport())
        };
        // The native input can briefly replace its selection before the
        // composed layout is available. Keep the visible band through it.
        keep_composing_band(&last_band, composing, band)
    });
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
        .child(when(
            move || spotlight_band.with(Option::is_some),
            move || {
                let data = move || spotlight_band.get().unwrap_or_default();
                let top = move || data().0;
                let bottom = move || data().1;
                let after = move || data().2 - bottom();
                let material = || tokens().number("shell-wash") != Some(0.0);
                view()
                    .absolute()
                    .inset(px(0.0))
                    .pointer_events(PointerEvents::None)
                    .child(when(
                        move || material() && top() > 0.0,
                        move || veil(|| 0.0, top, false),
                    ))
                    .child(when(
                        move || material() && after() > 0.0,
                        move || veil(bottom, after, true),
                    ))
                    .child(spotlight_accent(top, bottom, material))
            },
        ))
}

type ParagraphBand = (f32, f32, f32);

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
    material: impl Fn() -> bool + Copy + 'static,
) -> View {
    let height = move || bottom() - top();
    let inset = move || (height() / 4.0).min(6.0);
    view()
        .test_id("texzi.writing.spotlight-active-paragraph")
        .absolute()
        .top(move || px(top()))
        .left(px(0.0))
        .right(px(0.0))
        .h(move || px(height()))
        .pointer_events(PointerEvents::None)
        .style_when(material, |style| {
            style
                .bg_linear(deg(90.0))
                .gradient_from(|| color("iris").opacity(0.065))
                .gradient_via(|| color("iris").opacity(0.015))
                .gradient_via_position(nsh_core::geometry::percentage(0.65))
                .gradient_to(|| AdaptiveColor::TRANSPARENT)
        })
        .child(
            view()
                .absolute()
                .top(move || px(inset()))
                .bottom(move || px(inset()))
                .left(px(0.0))
                .w(px(2.5))
                .rounded_full()
                .bg(|| color("iris"))
                .style_when(material, |style| {
                    style
                        .bg_linear(deg(180.0))
                        .gradient_from(|| color("iris").opacity(0.35))
                        .gradient_via(|| color("iris"))
                        .gradient_via_position(nsh_core::geometry::percentage(0.22))
                        .gradient_to(|| color("iris").opacity(0.35))
                }),
        )
}

fn veil(
    top: impl Fn() -> f32 + 'static,
    height: impl Fn() -> f32 + 'static,
    below_paragraph: bool,
) -> View {
    let tint = || {
        let paper = color("paper");
        AdaptiveColor::new(paper.light.alpha(0.44), paper.dark.alpha(0.46))
    };
    view()
        .absolute()
        .top(move || px(top()))
        .left(px(0.0))
        .right(px(0.0))
        .h(move || px(height()))
        .backdrop_blur(px(1.05))
        .backdrop_saturate(1.06)
        .bg_linear(deg(if below_paragraph { 0.0 } else { 180.0 }))
        .gradient_from(tint)
        .gradient_via(tint)
        .gradient_via_position(nsh_core::geometry::percentage(0.8))
        .gradient_to(|| color("paper").opacity(0.02))
        .pointer_events(PointerEvents::None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_shell::reading_column_tests::{inspect, settle_layout};
    use nsh_core::{
        ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
        Size, element::Root, tailwind::state::FOCUSED,
    };

    const PARAGRAPHS: &str = "First paragraph.\r\n\r\nSecond paragraph.\n\nThird paragraph.\n";

    thread_local! {
        static SPOTLIGHT: RefCell<Option<(Rc<Shell>, Rc<Document>, Rc<Document>)>> =
            const { RefCell::new(None) };
    }

    #[component]
    fn SpotlightWorkbench() -> impl IntoElement {
        let shell = Shell::new();
        let left = shell.add_with_mode(
            NativeView::fixture(PARAGRAPHS),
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
                MountItem::Delete { id } => {
                    bands.remove(&id);
                    inputs.remove(&id);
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
            (bounds[0], inputs.iter().copied().collect::<Vec<NodeId>>())
        };
        let (initial, _) = settle_band(&mut core);
        let (shell, left, right) = SPOTLIGHT.with(|slot| slot.take().unwrap());
        assert!(initial.page.x.0 >= 480.0, "{initial:?}");
        let view = right.clone();
        inspect(&mut core, move || {
            let api = view.rich_reference.api::<RichEditorApi>().unwrap();
            let right_of_break = api.selection_state().doc().child(0).node_size() as u32 + 3;
            api.set_selection(2, right_of_break);
        });
        let (selected, inputs) = settle_band(&mut core);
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
        for composing in [true, false] {
            assert!(core.component_event(
                input,
                EventKind::CompositionChange,
                &EventPayload::Map(vec![
                    ("composing", PayloadValue::Bool(composing)),
                    (
                        "text",
                        PayloadValue::Str(if composing {
                            "ni".into()
                        } else {
                            String::new()
                        })
                    ),
                ]),
            ));
            let (composed, _) = settle_band(&mut core);
            assert!(
                (composed.page.y - initial.page.y).0.abs() <= 1.0,
                "{composed:?}"
            );
            assert_eq!(
                inspect(&mut core, {
                    let view = right.clone();
                    move || view.gate.busy()
                }),
                composing,
            );
        }
        inspect(&mut core, move || shell.focus_group(1));
        let (other, _) = settle_band(&mut core);
        assert!(other.page.x.0 < 480.0, "{other:?}");
        assert!(inspect(&mut core, move || {
            [left, right]
                .iter()
                .all(|doc| doc.source.current_body().unwrap().to_utf8() == PARAGRAPHS.as_bytes())
        }));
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
