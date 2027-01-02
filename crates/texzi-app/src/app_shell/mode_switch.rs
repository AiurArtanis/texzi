use super::*;
use nsh_core::element::{Easing, reduce_motion};

pub(super) const WIDTH: f32 = 56.0;
// The seam between the two icons is fixed. Each caption opens one wing away
// from it, whatever the length of the label.
pub(super) const WING: f32 = 48.0;
/// The room a row keeps for the closed switch and its trailing wing.
pub(super) const SLOT: f32 = WIDTH + WING;
const HEIGHT: f32 = 24.0;

// Layout widths are not compositor properties. Keep each transition local
// to its clipped overlay and restart at the current width on reversal.
pub(super) fn progress(open: Memo<bool>, millis: u64) -> Signal<f32> {
    let amount = signal(if open.get_untracked() { 1.0_f32 } else { 0.0 });
    let ticket = stored(0_u64);
    effect(move || {
        let end = if open.get() { 1.0_f32 } else { 0.0 };
        let start = amount.get_untracked();
        let id = ticket.get().wrapping_add(1);
        ticket.replace(id);
        if reduce_motion() || start == end {
            amount.set(end);
            return;
        }
        let curve = nsh_core::animation::sample_easing(
            Easing::Bezier(0.22, 1.0, 0.36, 1.0),
            millis as usize + 1,
        );
        let began = nsh_core::time::now();
        spawn(async move {
            loop {
                let _ = next_frame().await;
                if ticket.try_with(|current| *current) != Some(id) {
                    break;
                }
                let elapsed = nsh_core::time::now()
                    .saturating_duration_since(began)
                    .as_millis();
                if elapsed >= millis as u128 {
                    amount.set(end);
                    break;
                }
                amount.set(start + (end - start) * curve[elapsed as usize]);
            }
        });
    });
    amount
}

// `offset` is the open width of one wing. Only the neighbouring More button
// travels with the leading edge.
// Keep the reveal alive when crossing the gap to that button, but don't
// expand on a direct approach to More in the closed state.
#[derive(Clone, Copy)]
pub(super) struct Reveal {
    pub offset: Signal<f32>,
    pub over_more: Signal<bool>,
}

impl Reveal {
    pub fn new() -> Self {
        Self {
            offset: signal(0.),
            over_more: signal(false),
        }
    }
}

pub(super) fn toggle(shell: Rc<Shell>, doc: Rc<Document>, second: bool, reveal: Reveal) -> View {
    let pending = doc.pending_mode;
    let control = doc
        .auto_save
        .control_focus(move || pending.get_untracked().is_some());
    let model = doc.clone();
    let source = computed(move || !model.displayed_rich());
    let slide = progress(source, 150);
    let hovered = signal(false);
    let focused = signal(false);
    let focus = element_ref();
    focus.on_focus_in(move || focused.set(true));
    focus.on_focus_out(move || focused.set(false));
    let expand = progress(
        computed(move || hovered.get() || focused.get() || reveal.over_more.get()),
        160,
    );
    effect(move || reveal.offset.set(WING * expand.get()));
    cleanup(move || {
        reveal.offset.set(0.);
        reveal.over_more.set(false);
    });
    let wing = move || reveal.offset.get();
    let material = shell.clone();
    let options = [true, false].into_iter().map(|rich| {
        let owner = doc.clone();
        let active = computed(move || owner.displayed_rich() == rich);
        let enabled = doc.clone();
        let shell = shell.clone();
        let doc = doc.clone();
        let caption = move || {
            crate::i18n::text(if rich {
                "shell.richText"
            } else {
                "shell.plainText"
            })
        };
        let label = move || {
            view()
                .w(move || px(wing()))
                .overflow_hidden()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .accessible(false)
                .pointer_events(PointerEvents::None)
                .child(when(
                    move || expand.get() > 0.,
                    move || {
                        text(caption)
                            .text_size(px(10.))
                            .whitespace_nowrap()
                            .number_of_lines(1)
                            .text_color(|| color("ink-1"))
                    },
                ))
        };
        nsh_base::radio()
            .accessibility_label(move || {
                Some(SharedString::from(match (rich, active.get()) {
                    (true, true) => crate::i18n::text("shell.richTextMode"),
                    (true, false) => crate::i18n::text("shell.switchToRichText"),
                    (false, true) => crate::i18n::text("shell.plainTextMode"),
                    (false, false) => crate::i18n::text("shell.switchToPlainText"),
                }))
            })
            .checked(move || active.get())
            .child(hints::with_label(
                hints::Group::Mode,
                if rich { "rich-mode" } else { "source-mode" },
                caption,
                "texzi.markdown.toggleSource",
                move || !hovered.get() && !focused.get(),
            ))
            .disabled(move || {
                pending.get().is_some()
                    || (rich
                        && !enabled.displayed_rich()
                        && enabled.source.disk_len() > large_file::SOURCE_ONLY_BYTES)
            })
            .on_change(move |_: &bool| {
                if doc.displayed_rich() != rich {
                    shell.leave_editor_document(Some(doc.id));
                    shell.second_active.set(second);
                    shell.choose_editor_mode(doc.clone(), rich);
                }
            })
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex_row()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded(px(7.0))
            .app_class("hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring")
            .child(rich.then(label))
            .child(
                crate::origami_icons::state_glyph(
                    if rich { "rich-mode" } else { "source-mode" },
                    15.0,
                    move || active.get(),
                )
                .flex_shrink_0()
                .text_color(move || {
                    if active.get() {
                        color("iris")
                    } else {
                        color("ink-2")
                    }
                }),
            )
            .child((!rich).then(label))
    });
    view()
        .element_ref(&control)
        .test_id("texzi.editor.mode-toggle")
        .w(px(WIDTH))
        .h(px(HEIGHT))
        .flex_shrink_0()
        .relative()
        .child(
            view()
                .element_ref(&focus)
                .test_id("texzi.editor.mode-pill")
                .absolute()
                .top(px(0.))
                .right(move || px(-wing()))
                .w(move || px(WIDTH + 2. * wing()))
                .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
                .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
                .overflow_hidden()
                .rounded(px(8.))
                .style_when(move || expand.get() > 0., |v| v.bg(|| color("paper")))
                .h(px(HEIGHT))
                .child(local_glass_surface_when(px(8.0), move || {
                    material.mode_glass_allowed()
                }))
                .child(
                    view()
                        .test_id("texzi.editor.mode-thumb")
                        .absolute()
                        .pointer_events(PointerEvents::None)
                        .accessible(false)
                        .top(px(0.0))
                        .right(move || px((WIDTH * 0.5 + wing()) * (1. - slide.get())))
                        .w(move || px(WIDTH * 0.5 + wing()))
                        .h(px(HEIGHT))
                        .rounded(px(7.0))
                        .border(px(1.))
                        .border_color(|| color("iris-border"))
                        .bg(selected_surface),
                )
                .child(
                    nsh_base::radio_group()
                        .size_full()
                        .flex_row()
                        .accessibility_label(move || {
                            Some(SharedString::from(crate::i18n::text("shell.editorMode")))
                        })
                        .children(options),
                ),
        )
}
