use super::{
    CONTROL_STATES, Document, STATUS_INSET, Shell, center_action, color, form_input,
    local_glass_surface,
};
use crate::rich_owner::{EquationToken, ModeGate};
use nsh_core::{
    KeyCapture, KeyEvent, LiveRegion, SubmitBehavior,
    keymap::{Keystroke, When},
    prelude::*,
};
use std::rc::Rc;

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

pub(super) fn layer(shell: Rc<Shell>, doc: Rc<Document>, second: bool) -> impl IntoElement {
    let active_pane = {
        let shell = shell.clone();
        let doc = doc.clone();
        computed(move || {
            shell.second_active.get() == second
                && shell
                    .current()
                    .is_some_and(|current| Rc::ptr_eq(&doc, &current))
                && !shell.modal.get()
                && shell.panel.with(|panel| panel.is_empty())
                && doc.pending_mode.get().is_none()
                && doc.gate.session().is_editable()
        })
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
