//! What one table cell cannot hold is written into its row. After a paste whose
//! bars became text this offers to take it back first, and after an edit that
//! would have moved the border of the cell, the source of the row.
use super::{Document, Shell, notifications};
use crate::{i18n::Message, rich_owner::RowOffer};
use nsh_core::prelude::*;
use std::rc::Rc;

const KEY: &str = "table.row-source";

pub(super) fn bind(shell: &Rc<Shell>, document: &Rc<Document>) {
    let (shell, document) = (Rc::downgrade(shell), Rc::downgrade(document));
    effect(move || {
        let (Some(shell), Some(document)) = (shell.upgrade(), document.upgrade()) else {
            return;
        };
        let Some(offer) = document.gate.take_row_offer() else {
            return;
        };
        let [title, detail, action] = match offer {
            RowOffer::Escaped(_) => [
                "table.barsWrittenAsText",
                "table.barsStayInTheCell",
                "table.undoAndEditRowSource",
            ],
            RowOffer::Refused(..) => [
                "table.cellKeptAsItWas",
                "table.cellBordersWouldMove",
                "table.editRowSource",
            ],
        };
        let (window, target) = (Rc::downgrade(&shell), Rc::downgrade(&document));
        let open = notifications::Action::new(Message::Resource(action), move || {
            let (Some(shell), Some(document)) = (window.upgrade(), target.upgrade()) else {
                return;
            };
            match document.gate.accept_row_offer(offer) {
                Ok(()) => shell.restore_editor_focus(),
                Err(error) => shell.notice.set(error),
            }
        });
        shell.notifications.post(
            KEY,
            notifications::Severity::Info,
            Message::Resource(title),
            Message::Resource(detail),
            Some(open),
        );
    });
}
