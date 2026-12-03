use super::{Document, STATUS_INSET, Shell, color, form_input, local_glass_surface};
use nsh_core::{LiveRegion, prelude::*};
use std::rc::Rc;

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
        cleanup(move || composing.set(false));
        let update = doc.gate.clone();
        let close = doc.gate.clone();
        let dismiss = doc.gate.clone();
        let width_shell = shell.clone();
        Some(
            view()
                .relative()
                .w(move || px((width_shell.content_width() - 2.0 * STATUS_INSET).clamp(0.0, 360.0)))
                .p(px(6.0))
                .gap(px(4.0))
                .child(local_glass_surface(px(8.0)))
                .child(
                    form_input()
                        .label("编辑 LaTeX 公式")
                        .auto_focus(true)
                        .select_text_on_focus(true)
                        .multiline(form.block)
                        .h(px(if form.block { 88.0 } else { 30.0 }))
                        .value(move || draft.get())
                        .on_composition_change(move |phase: &Composition| {
                            composing.set(phase.composing)
                        })
                        .on_blur(move |_: &()| {
                            dismiss.dismiss_equation(token);
                        })
                        // The native field sends ChangeText for committed input only.
                        .on_change(move |text: &str| {
                            if active.get_untracked() == Some(token) {
                                batch(|| {
                                    draft.set(text.to_owned());
                                    error.set(update.update_equation(token, text).err());
                                });
                            }
                        })
                        .on_key_press(move |key: &str| {
                            if key == "Escape"
                                && !composing.get()
                                && active.get_untracked() == Some(token)
                            {
                                match close.close_equation(token, true) {
                                    Ok(()) => close.session().focus(),
                                    Err(message) => error.set(Some(message)),
                                }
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
