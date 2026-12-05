use super::{
    CONTROL_STATES, Document, Shell, center_action, color, form_input, local_glass_surface,
};
use crate::rich_owner::{EquationToken, ModeGate};
use nsh_base::rich_editor::view::{EditorSession, RichEditorApi};
use nsh_core::{
    KeyCapture, KeyEvent, LiveRegion, PointerEvents, SubmitBehavior,
    keymap::{Keystroke, When},
    prelude::*,
};
use std::rc::Rc;

#[cfg(test)]
mod entry_tests;

const CARD_WIDTH: f32 = 448.0;
const CARD_MIN_WIDTH: f32 = 148.0;
const PANE_INSET: f32 = 2.0;
const CARD_GAP: f32 = 4.0;
const ENTRY_WIDTH: f32 = 76.0;
const ENTRY_MIN_WIDTH: f32 = 54.0;
const COMPACT_ENTRY_WIDTH: f32 = 12.0;
const ENTRY_HEIGHT: f32 = 20.0;

fn formula_bounds(session: &EditorSession, pos: usize) -> Option<Bounds<Points>> {
    let start = session.coords_at_pos(pos)?;
    let end = session.coords_at_pos(pos + 1)?;
    Some(Bounds::new(
        start.origin,
        Size::new(
            px((end.origin.x - start.origin.x).0.max(0.0)),
            end.origin.y + end.size.height - start.origin.y,
        ),
    ))
}

fn card_frame(viewport: Size<Points>, formula: Bounds<Points>, height: f32) -> Bounds<Points> {
    let right = (viewport.width.0 - PANE_INSET).max(PANE_INSET);
    let available = right - PANE_INSET;
    let min_width = available.min(CARD_MIN_WIDTH);
    let left = formula.origin.x.0.clamp(PANE_INSET, right - min_width);
    let width = (right - left).min(CARD_WIDTH);

    let bottom = (viewport.height.0 - PANE_INSET).max(PANE_INSET);
    let height = height.min(bottom - PANE_INSET);
    let latest_top = bottom - height;
    let below = (formula.origin.y + formula.size.height).0 + CARD_GAP;
    let above = formula.origin.y.0 - height - CARD_GAP;
    let preferred = if below <= latest_top { below } else { above };

    Bounds::new(
        Point::new(px(left), px(preferred.clamp(PANE_INSET, latest_top))),
        Size::new(px(width), px(height)),
    )
}

fn following_text_band(session: &EditorSession, pos: usize) -> Option<Bounds<Points>> {
    let state = session.state();
    // An isolated formula paragraph has one atom. The next content position
    // follows the atom, the paragraph close and the next block open.
    let next = pos + 3;
    let resolved = state.doc().resolve(next).ok()?;
    if !resolved.parent().is_textblock() {
        return None;
    }
    let first = session.coords_at_pos(next)?;
    let last = session.coords_at_pos(resolved.end(resolved.depth))?;
    // A wrapped following paragraph occupies the rest of the first row.
    let end_x = if first.origin.y == last.origin.y {
        last.origin.x
    } else {
        px(f32::INFINITY)
    };
    Some(Bounds::new(
        first.origin,
        Size::new(end_x - first.origin.x, first.size.height),
    ))
}

fn entry_frame(
    pane_width: Points,
    formula: Bounds<Points>,
    next: Option<Bounds<Points>>,
) -> Bounds<Points> {
    let right = pane_width.0.max(0.0);
    let width = right.min(ENTRY_WIDTH);
    let mut left = formula.origin.x.0.clamp(0.0, right - width);
    let top = (formula.origin.y + formula.size.height).0;
    let mut width = width;
    if let Some(next) = next.filter(|next| {
        next.origin.y > formula.origin.y
            && next.origin.y.0 < top + ENTRY_HEIGHT
            && next.origin.x.0 < left + width
            && (next.origin.x + next.size.width).0 > left
    }) {
        // Keep the entry below the formula even when it shares the
        // following row's height. Use the unoccupied side of that row.
        let beside = (next.origin.x + next.size.width).0 + CARD_GAP;
        let free_before = (next.origin.x.0 - CARD_GAP).max(0.0);
        if beside + ENTRY_MIN_WIDTH <= right {
            left = beside;
            width = (right - beside).min(ENTRY_WIDTH);
        } else if free_before >= ENTRY_MIN_WIDTH {
            width = free_before.min(ENTRY_WIDTH);
            left = free_before - width;
        } else if beside + COMPACT_ENTRY_WIDTH <= right {
            left = beside;
            width = (right - beside).min(24.0);
        } else if free_before >= COMPACT_ENTRY_WIDTH {
            width = free_before.min(24.0);
            left = free_before - width;
        }
    }
    Bounds::new(
        Point::new(px(left), px(top)),
        Size::new(px(width), px(ENTRY_HEIGHT)),
    )
}

fn finish(
    gate: &ModeGate,
    token: EquationToken,
    draft: Option<&str>,
    error: Signal<Option<String>>,
) {
    let result = draft
        .map_or(Ok(()), |text| gate.update_equation(token, text))
        .and_then(|()| gate.close_equation(token, true));
    match result {
        Ok(()) => gate.session().focus(),
        Err(message) => error.set(Some(message)),
    }
}

fn active_editor(shell: &Shell, doc: &Rc<Document>, second: bool) -> bool {
    shell.second_active.get() == second
        && shell
            .current()
            .is_some_and(|current| Rc::ptr_eq(doc, &current))
        && !shell.modal.get()
        && shell.panel.with(|panel| panel.is_empty())
        && doc.pending_mode.get().is_none()
        && doc.gate.session().is_editable()
}

pub(super) fn edit_entries(shell: Rc<Shell>, doc: Rc<Document>, second: bool) -> impl IntoElement {
    let width = signal(px(0.0));
    let mounted = signal(false);
    // The slot is built before RichEditor registers its non-reactive component API.
    // Retry at the first mounted frame, then follow its reactive geometry.
    spawn(async move {
        let _ = next_frame().await;
        let _ = mounted.try_set(true);
    });
    let anchors = {
        let shell = shell.clone();
        let doc = doc.clone();
        computed(move || {
            let width = width.get();
            if (!mounted.get() && width.0 <= 0.0)
                || !active_editor(&shell, &doc, second)
                || doc.controls.open()
                || doc.gate.equation_editor().is_some()
            {
                return Vec::new();
            }
            let Some(api) = doc.rich_reference.api::<RichEditorApi>() else {
                return Vec::new();
            };
            let Some(visible) = api.visible_document_range() else {
                return Vec::new();
            };
            let session = doc.gate.session();
            doc.gate
                .visible_display_equations(visible)
                .into_iter()
                .filter_map(|entry| {
                    let formula = formula_bounds(&session, entry.pos)?;
                    let next = following_text_band(&session, entry.pos);
                    Some((entry, entry_frame(width, formula, next)))
                })
                .collect::<Vec<_>>()
        })
    };
    view()
        .absolute()
        .inset(px(0.0))
        .pointer_events(PointerEvents::BoxNone)
        .on_layout(move |bounds: &Bounds<Points>| {
            if width.get_untracked() != bounds.size.width {
                width.set(bounds.size.width);
            }
        })
        .child(dynamic(move || {
            anchors
                .get()
                .into_iter()
                .map(|(entry, frame)| {
                    let shell = shell.clone();
                    let doc = doc.clone();
                    center_action(nsh_base::button())
                        .test_id("texzi.rich.equation-edit")
                        .absolute()
                        .top(frame.origin.y)
                        .left(frame.origin.x)
                        .w(frame.size.width)
                        .h(frame.size.height)
                        .rounded(px(10.0))
                        .bg(|| color("pill-hover"))
                        .app_class(CONTROL_STATES)
                        .accessibility_label("编辑公式")
                        .child(
                            text(if frame.size.width.0 < ENTRY_MIN_WIDTH {
                                "✎"
                            } else {
                                "编辑公式"
                            })
                            .text_size(px(11.0)),
                        )
                        .on_press(move |_: &()| {
                            if active_editor(&shell, &doc, second)
                                && !doc.controls.open()
                                && let Err(error) = doc.gate.open_equation_entry(entry)
                            {
                                doc.gate.status.set(error);
                            }
                        })
                })
                .collect::<Vec<_>>()
        }))
}

pub(super) fn layer(shell: Rc<Shell>, doc: Rc<Document>, second: bool) -> impl IntoElement {
    let viewport = signal(Size::<Points>::default());
    view()
        .absolute()
        .inset(px(0.0))
        .pointer_events(PointerEvents::BoxNone)
        .on_layout(move |bounds: &Bounds<Points>| {
            if viewport.get_untracked() != bounds.size {
                viewport.set(bounds.size);
            }
        })
        .child(form(shell, doc, second, viewport))
}

fn form(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    viewport: Signal<Size<Points>>,
) -> impl IntoElement {
    let active_pane = {
        let shell = shell.clone();
        let doc = doc.clone();
        computed(move || active_editor(&shell, &doc, second))
    };
    let active = {
        let gate = doc.gate.clone();
        computed(move || {
            active_pane
                .get()
                .then(|| gate.equation_editor())
                .flatten()
                .map(|form| form.token)
        })
    };
    {
        let gate = doc.gate.clone();
        effect(move || {
            if !active_pane.get()
                && let Some(form) = gate.equation_editor()
            {
                gate.dismiss_equation(form.token);
            }
        });
    }
    dynamic(move || {
        let token = active.get()?;
        let form = untracked(|| doc.gate.equation_editor())?;
        if form.token != token {
            return None;
        }
        let draft = signal(form.latex);
        let error = signal(None::<String>);
        let composing = doc.controls.equation_composing;
        cleanup(move || {
            let _ = composing.try_set(false);
        });
        let submit = doc.gate.clone();
        let done = doc.gate.clone();
        let form_focus = element_ref();
        let focused = signal(false);
        form_focus.on_focus_in(move || focused.set(true));
        let unfocused = doc.gate.clone();
        form_focus.on_focus_out(move || {
            if focused.try_set(false) {
                let unfocused = unfocused.clone();
                spawn(async move {
                    let _ = next_frame().await;
                    if focused.try_get() == Some(false) && active.get_untracked() == Some(token) {
                        unfocused.dismiss_equation(token);
                    }
                });
            }
        });
        effect(move || {
            if !focused.get() || composing.get() || active.get() != Some(token) {
                return;
            }
            let submit = submit.clone();
            on_key_with(
                "ctrl+enter",
                KeyOptions {
                    when: When::Always,
                    over_focused: true,
                    repeat: false,
                    ..Default::default()
                },
                move |_| {
                    if focused.get_untracked()
                        && !composing.get_untracked()
                        && active.get_untracked() == Some(token)
                    {
                        finish(&submit, token, Some(&draft.get_untracked()), error);
                    }
                },
            );
        });
        let escape = doc.gate.clone();
        let cancel = move || {
            if !composing.get_untracked() && active.get_untracked() == Some(token) {
                finish(&escape, token, None, error);
            }
        };
        let field_cancel = cancel.clone();
        let pos = doc.gate.session().state().selection().from();
        let field_height = computed(move || {
            let pane = viewport.get();
            let normal = 34.0;
            let rows = if form.block {
                let wrapped = usize::from((0.0..250.0).contains(&pane.width.0));
                draft.with(|value| (value.matches('\n').count() + wrapped).min(2))
            } else {
                0
            };
            let preferred = normal + rows as f32 * 18.0;
            if pane.height.0 > 0.0 {
                preferred.min((pane.height.0 - 51.0).max(22.0))
            } else {
                preferred
            }
        });
        let measured_height = signal(0.0_f32);
        let frame_doc = doc.clone();
        let panel_frame = computed(move || {
            let pane = viewport.get();
            let api = frame_doc.rich_reference.api::<RichEditorApi>()?;
            api.visible_document_range()?;
            if pane.width.0 <= 2.0 * PANE_INSET || pane.height.0 <= 2.0 * PANE_INSET {
                return None;
            }
            let mut anchor = formula_bounds(&frame_doc.gate.session(), pos)?;
            anchor.origin.y = anchor.origin.y - px(api.scroll_top());
            // 26 DIP header + 5 DIP gap + two 8 DIP insets.
            let needed = (47.0 + field_height.get()).max(measured_height.get());
            Some(card_frame(pane, anchor, needed))
        });
        Some(
            view()
                .element_ref(&form_focus)
                .test_id("texzi.rich.equation-form")
                .absolute()
                .left(move || panel_frame.get().map_or(px(0.0), |frame| frame.origin.x))
                .top(move || panel_frame.get().map_or(px(0.0), |frame| frame.origin.y))
                .w(move || panel_frame.get().map_or(px(0.0), |frame| frame.size.width))
                .opacity(move || {
                    if panel_frame.get().is_some() {
                        1.0
                    } else {
                        0.0
                    }
                })
                .z_index(2)
                .on_layout(move |bounds: &Bounds<Points>| {
                    if measured_height.get_untracked() != bounds.size.height.0 {
                        measured_height.set(bounds.size.height.0);
                    }
                })
                .label("公式编辑")
                .p(px(8.0))
                .gap(px(5.0))
                .child(local_glass_surface(px(8.0)))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .h(px(26.0))
                        .gap(px(4.0))
                        .capture_keys(KeyCapture::keys([
                            Keystroke::parse_with("escape", false).unwrap()
                        ]))
                        .on_key_down(move |event: &KeyEvent| {
                            if event.default_prevented
                                && !event.repeat
                                && event.key.as_ref() == "Escape"
                            {
                                cancel();
                            }
                        })
                        .child(
                            text("编辑公式")
                                .min_w(px(0.0))
                                .text_size(px(12.0))
                                .text_color(|| color("muted-readable")),
                        )
                        .child(
                            center_action(nsh_base::button())
                                .flex_shrink_0()
                                .w(px(48.0))
                                .h(px(26.0))
                                .rounded(px(5.0))
                                .app_class(CONTROL_STATES)
                                .accessibility_label("完成公式编辑")
                                .disabled(move || composing.get())
                                .child(text("完成"))
                                .on_press(move |_: &()| {
                                    if !composing.get() && active.get_untracked() == Some(token) {
                                        finish(&done, token, Some(&draft.get_untracked()), error);
                                    }
                                }),
                        ),
                )
                .child(
                    form_input()
                        .label("编辑 LaTeX 公式")
                        .on_key_press(move |key: &str| {
                            if key == "Escape" {
                                field_cancel();
                            }
                        })
                        .auto_focus(true)
                        .select_text_on_focus(true)
                        .multiline(form.block)
                        .submit_behavior(if form.block {
                            SubmitBehavior::Newline
                        } else {
                            SubmitBehavior::Submit
                        })
                        .font_family("Cascadia Mono, Consolas, monospace")
                        .h(move || px(field_height.get()))
                        .value(move || draft.get())
                        .on_composition_change(move |phase: &Composition| {
                            composing.set(phase.composing)
                        })
                        .on_change(move |text: &str| {
                            if active.get_untracked() == Some(token) {
                                batch(|| {
                                    draft.set(text.to_owned());
                                    error.set(None);
                                });
                            }
                        }),
                )
                .child(when(
                    move || error.with(Option::is_some),
                    move || {
                        text(move || error.get().unwrap_or_default())
                            .text_color(|| color("error-fg"))
                            .accessibility_live_region(|| LiveRegion::Polite)
                    },
                ))
                .into_element(),
        )
    })
}
