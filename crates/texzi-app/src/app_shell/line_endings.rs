use super::{Shell, center_action, frame};
use nsh_core::prelude::*;
use std::rc::Rc;
use texzi_document::Eol;

pub(super) const COMMAND: &str = "texzi.file.changeEol";
pub(super) const PANEL: &str = "line-endings";

fn label(ending: Option<Eol>) -> &'static str {
    match ending {
        Some(Eol::Lf) => "LF",
        Some(Eol::CrLf) => "CRLF",
        Some(Eol::Cr) => "CR",
        None => crate::i18n::text("eol.mixedLineEndings"),
    }
}

pub(super) fn status_button(shell: Rc<Shell>, ending: Option<Eol>) -> impl IntoElement {
    center_action(nsh_base::button())
        .flex_shrink_0()
        .disabled(shell.settings_active())
        .accessibility_label(crate::i18n::format(
            "eol.change",
            &[("current", &label(ending))],
        ))
        .child(text(label(ending)).number_of_lines(1))
        .on_press(move |_: &()| shell.run(COMMAND))
}

pub(super) fn open(shell: &Rc<Shell>) {
    if let Some(doc) = shell.current() {
        let target = (doc.id, shell.second_active.get());
        shell.line_endings_target.set(Some(target));
        shell.panel.set(PANEL.into());
        let shell = Rc::downgrade(shell);
        spawn(async move {
            let _ = next_frame().await;
            if let Some(shell) = shell.upgrade()
                && shell.panel.get() == PANEL
                && shell.line_endings_target.get() == Some(target)
            {
                shell.line_endings_cancel.focus();
            }
        });
    }
}

fn confirm(shell: &Rc<Shell>, target: (u64, bool), ending: Eol) {
    if shell.panel.get() != PANEL || shell.line_endings_target.get() != Some(target) {
        return;
    }
    let doc = shell
        .current()
        .filter(|doc| (doc.id, shell.second_active.get()) == target);
    if let Some(reason) = shell.blocked(COMMAND) {
        shell.notice.set(reason);
        return;
    }
    if shell.modal.get() || shell.panel_composing() {
        return;
    }
    let Some(doc) = doc else {
        shell.close_panel();
        shell
            .notice
            .set(crate::i18n::text("eol.activeDocumentChangedChooseLineEndingsAgain").into());
        return;
    };
    match doc.source.convert_line_endings(ending) {
        Ok(changed) => {
            shell.close_panel();
            if changed {
                shell.notice.set(String::new());
            }
        }
        Err(error) => shell.notice.set(error),
    }
}

pub(super) fn panel(shell: Rc<Shell>) -> AnyElement {
    let target = shell.line_endings_target.get();
    let active = shell
        .current()
        .filter(|doc| Some((doc.id, shell.second_active.get())) == target);
    let cancel = shell.clone();
    let mut content = view()
        .p(px(8.0))
        .gap(px(8.0))
        .bg(frame)
        .child(text(crate::i18n::text("eol.convertLineEndings")));
    if let Some((doc, target)) = active.zip(target)
        && let Some(body) = doc.source.current_body()
    {
        let ending = body.uniform_eol();
        let choices = [Eol::Lf, Eol::CrLf].into_iter().map(|choice| {
            let shell = shell.clone();
            center_action(nsh_base::button())
                .disabled(ending == Some(choice))
                .child(text(crate::i18n::format(
                    "eol.convert",
                    &[("choice", &label(Some(choice)))],
                )))
                .on_press(move |_: &()| confirm(&shell, target, choice))
        });
        content = content
            .child(text(crate::i18n::format(
                "eol.current",
                &[("name", &doc.name()), ("current", &label(ending))],
            )))
            .child(view().flex_row().flex_wrap().gap(px(8.0)).children(choices));
    } else {
        content = content.child(text(crate::i18n::text(
            "eol.activeDocumentChangedChooseLineEndingsAgain",
        )));
    }
    content
        .child(
            center_action(nsh_base::button())
                .element_ref(&shell.line_endings_cancel)
                .child(text(crate::i18n::text("common.cancel")))
                .on_press(move |_: &()| cancel.close_panel()),
        )
        .into_element()
}
