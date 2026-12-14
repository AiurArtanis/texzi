use super::*;
use nsh_core::element::{Easing, reduce_motion};

pub(super) const WIDTH: f32 = 56.0;
const OPEN: f32 = 158.0;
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

pub(super) fn toggle(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    available: Memo<f32>,
) -> View {
    let hovered = signal(false);
    let focused = signal(false);
    let pending = doc.pending_mode;
    let control = doc
        .auto_save
        .control_focus(move || pending.get_untracked().is_some());
    let group = element_ref();
    group.on_focus_in(move || focused.set(true));
    group.on_focus_out(move || focused.set(false));
    let expanded = computed(move || hovered.get() || focused.get());
    let t = progress(expanded, 160);
    let width = computed(move || WIDTH + (available.get().clamp(WIDTH, OPEN) - WIDTH) * t.get());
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
            text(caption)
                .number_of_lines(1)
                .text_size(px(11.0))
                .min_w(px(0.0))
                .text_color(move || {
                    if active.get() {
                        color("ink-1")
                    } else {
                        color("ink-2")
                    }
                })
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
                move || width.get() < 112.0,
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
            .border(border_width)
            .border_color(move || {
                if active.get() {
                    color("iris-border")
                } else {
                    rgba(0).into()
                }
            })
            .bg(move || {
                if active.get() {
                    selected_surface()
                } else {
                    rgba(0).into()
                }
            })
            .gap(move || px(4.0 * t.get()))
            .child(when(move || rich && width.get() >= 112.0, label))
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
            .child(when(move || !rich && width.get() >= 112.0, label))
    });
    view()
        .element_ref(&control)
        .test_id("texzi.editor.mode-toggle")
        .w(move || px(width.get()))
        .h(px(HEIGHT))
        .flex_shrink_0()
        .relative()
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .child(local_glass_surface_when(px(8.0), move || {
            material.mode_glass_allowed()
        }))
        .child(
            view().element_ref(&group).size_full().child(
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
