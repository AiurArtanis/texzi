//! What one table cell cannot hold is written into its row. After a paste whose
//! bars became text this offers to take it back first, and after an edit that
//! would have moved the border of the cell, the source of the row.
//!
//! The card belongs to the window, but the offer only to the editor it came
//! from. It is withdrawn as soon as that editor is not the active one, and a
//! press checks this again before anything changes.
use super::{Document, Shell, notifications};
use crate::{i18n::Message, rich_owner::RowOffer};
use nsh_core::prelude::*;
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

#[cfg(test)]
mod tests;

const KEY: &str = "table.row-source";

/// The editor of one document in one pane, for as long as it is mounted.
struct Pane {
    shell: Weak<Shell>,
    document: Weak<Document>,
    second: bool,
    /// What the card on show is about. An older card was replaced.
    offered: Cell<Option<RowOffer>>,
}

impl Pane {
    /// The window and the document, if this is the editor the user works in.
    fn active(&self) -> Option<(Rc<Shell>, Rc<Document>)> {
        let (shell, document) = (self.shell.upgrade()?, self.document.upgrade()?);
        let here = shell.second_active.get() == self.second
            && shell
                .current()
                .is_some_and(|current| Rc::ptr_eq(&current, &document))
            && document.displayed_rich();
        here.then_some((shell, document))
    }

    fn withdraw(&self) {
        if self.offered.take().is_some()
            && let Some(shell) = self.shell.upgrade()
            && shell.owner.is_live()
        {
            shell.notifications.dismiss_source(KEY);
        }
    }

    /// The press on the card. Nothing may change, neither the text nor the
    /// focus, before all of this holds. The gate compares the revision.
    fn accept(&self, offer: RowOffer) {
        let asked = self.offered.take() == Some(offer);
        let ready = self.active().filter(|(shell, document)| {
            asked
                && !shell.modal.get()
                && !shell.handoff_pending.get()
                && !shell.panel_composing()
                && document.editable_body_ready()
                && document.pending_mode.get().is_none()
                && !document.controls.open()
                && !document.gate.busy()
                && document
                    .gate
                    .visible_session()
                    .is_some_and(|session| session.is_editable())
        });
        if let Some((shell, document)) = ready {
            match document.gate.accept_row_offer(offer) {
                Ok(()) => shell.restore_editor_focus(),
                Err(error) => shell.notice.set(error),
            }
        } else if let Some(shell) = self.shell.upgrade() {
            let expired = crate::i18n::text("table.rowOfferExpired");
            shell.notice.set(expired.into());
        }
    }
}

pub(super) fn bind(shell: &Rc<Shell>, document: &Rc<Document>, second: bool) {
    let pane = Rc::new(Pane {
        shell: Rc::downgrade(shell),
        document: Rc::downgrade(document),
        second,
        offered: Cell::new(None),
    });
    let left = pane.clone();
    effect(move || {
        if left.active().is_none() {
            left.withdraw();
        }
    });
    let unmounted = pane.clone();
    cleanup(move || unmounted.withdraw());
    effect(move || {
        let Some(document) = pane.document.upgrade() else {
            return;
        };
        let Some(offer) = document.gate.take_row_offer() else {
            return;
        };
        pane.withdraw();
        let Some((shell, _)) = untracked(|| pane.active()) else {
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
        pane.offered.set(Some(offer));
        let pressed = pane.clone();
        let open = notifications::Action::new(Message::Resource(action), move || {
            pressed.accept(offer);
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
