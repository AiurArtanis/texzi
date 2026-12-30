//! A paste into one table cell writes its bars as text. This offers the other
//! reading: take the paste back and edit the row with its bars.
use super::{Document, Shell, notifications};
use crate::i18n::Message;
use nsh_core::prelude::*;
use std::rc::Rc;

const KEY: &str = "table.bars-as-text";

pub(super) fn bind(shell: &Rc<Shell>, document: &Rc<Document>) {
    let (shell, document) = (Rc::downgrade(shell), Rc::downgrade(document));
    effect(move || {
        let (Some(shell), Some(document)) = (shell.upgrade(), document.upgrade()) else {
            return;
        };
        let Some(revision) = document.gate.take_escaped_paste() else {
            return;
        };
        let (window, target) = (Rc::downgrade(&shell), Rc::downgrade(&document));
        let open = notifications::Action::new(
            Message::Resource("table.undoAndEditRowSource"),
            move || {
                let (Some(shell), Some(document)) = (window.upgrade(), target.upgrade()) else {
                    return;
                };
                match document.gate.undo_into_row_source(revision) {
                    Ok(()) => shell.restore_editor_focus(),
                    Err(error) => shell.notice.set(error),
                }
            },
        );
        shell.notifications.post(
            KEY,
            notifications::Severity::Info,
            Message::Resource("table.barsWrittenAsText"),
            Message::Resource("table.barsStayInTheCell"),
            Some(open),
        );
    });
}
