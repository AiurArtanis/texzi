use super::{
    CONTROL_STATES, Document, STATUS_INSET, Shell, center_action, color, form_input,
    local_glass_surface,
};
use crate::rich_owner::{EquationToken, ModeGate};
use nsh_base::rich_editor::view::RichEditorApi;
use nsh_core::{
    KeyCapture, KeyEvent, LiveRegion, PointerEvents, SubmitBehavior,
    keymap::{Keystroke, When},
    prelude::*,
};
use std::rc::Rc;

#[cfg(test)]
mod entry_tests;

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
    const HEIGHT: Points = px(20.0);
    const WIDTH: Points = px(76.0);
    let width = signal(px(0.0));
    let mounted = signal(false);
    // The slot is built before RichEditor registers its non-reactive component API.
    // Retry at the first mounted frame, then follow its reactive geometry.
    spawn(async move {
        if next_frame().await.is_ok() {
            let _ = mounted.try_set(true);
        }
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
                    let begin = session.coords_at_pos(entry.pos)?;
                    let end = session.coords_at_pos(entry.pos + 1)?;
                    let bottom = end.origin.y + end.size.height;
                    let below = Point::new(px(begin.origin.x.0.max(0.0)), bottom);
                    // In crowded prose, keep the button clear of the next
                    // block when it fits at the end of the formula line.
                    let right = end.origin.x + px(6.0);
                    let crowded = session.coords_at_pos(entry.pos + 3).is_some_and(|next| {
                        next.origin.y > end.origin.y && next.origin.y < bottom + HEIGHT
                    });
                    let origin = if crowded && right + WIDTH <= width {
                        Point::new(right, px((bottom - HEIGHT).0.max(0.0)))
                    } else {
                        below
                    };
                    Some((entry, origin))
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
                .map(|(entry, point)| {
                    let shell = shell.clone();
                    let doc = doc.clone();
                    center_action(nsh_base::button())
                        .test_id("texzi.rich.equation-edit")
                        .absolute()
                        .top(point.y)
                        .left(point.x)
                        .w(WIDTH)
                        .h(HEIGHT)
                        .rounded(px(10.0))
                        .bg(|| color("pill-hover"))
                        .app_class(CONTROL_STATES)
                        .accessibility_label("编辑公式")
                        .child(text("编辑公式").text_size(px(11.0)))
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
        let width_shell = shell.clone();
        Some(
            view()
                .element_ref(&form_focus)
                .relative()
                .label("公式编辑")
                .w(move || px((width_shell.content_width() - 2.0 * STATUS_INSET).clamp(0.0, 360.0)))
                .p(px(6.0))
                .pt(px(36.0))
                .gap(px(4.0))
                .child(local_glass_surface(px(8.0)))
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
                        .h(px(if form.block { 88.0 } else { 30.0 }))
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
                .child(
                    view()
                        .absolute()
                        .top(px(6.0))
                        .right(px(6.0))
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
                            center_action(nsh_base::button())
                                .h(px(26.0))
                                .px(px(10.0))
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
