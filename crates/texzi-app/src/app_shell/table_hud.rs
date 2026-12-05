//! Active-cell feedback in the editor viewport. Common operations live in the
//! left toolbox; the optional full table dialog is opened explicitly.
use super::*;
use crate::table_controls::{self, active_table_cell};
use nsh_base::rich_editor::view::{RichEditorApi, TableAnchorGeometry};

pub(super) struct TableHud {
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
}

impl TableHud {
    pub(super) fn new(shell: Rc<Shell>, doc: Rc<Document>, second: bool) -> Rc<Self> {
        let controls = doc.controls.table.clone();
        cleanup(move || controls.cancel());
        Rc::new(Self { shell, doc, second })
    }

    fn current(&self) -> bool {
        self.shell.second_active.get() == self.second
            && self.doc.displayed_rich()
            && self
                .shell
                .current()
                .is_some_and(|shown| Rc::ptr_eq(&shown, &self.doc))
    }

    pub(super) fn escape_from_body(&self) -> bool {
        let controls = &self.doc.controls.table;
        if !self.current() || !controls.is_open() {
            return false;
        }
        controls.cancel();
        true
    }

    pub(super) fn layer(self: &Rc<Self>, focus: Rc<dyn Fn()>) -> View {
        let ring = self.clone();
        let dialog = self.clone();
        view()
            .absolute()
            .inset(px(0.0))
            .pointer_events(PointerEvents::BoxNone)
            .child(dynamic(move || {
                if !ring.current() {
                    return None;
                }
                // This signal covers caret changes as well as marked ranges.
                let _ = ring.doc.gate.selection_view().has_selection();
                let active = active_table_cell(&ring.doc.gate.session().state())?;
                let api = ring.doc.rich_reference.api::<RichEditorApi>()?;
                let TableAnchorGeometry::Visible { cell, .. } =
                    api.table_anchor_geometry(active.anchor)
                else {
                    return None;
                };
                Some(
                    view()
                        .test_id("texzi.table-tools.active-cell")
                        .absolute()
                        .left(Length::from(cell.origin.x))
                        .top(Length::from(cell.origin.y))
                        .w(Length::from(cell.size.width))
                        .h(Length::from(cell.size.height))
                        .border(px(2.0))
                        .border_color(|| color("ring"))
                        .pointer_events(PointerEvents::None)
                        .accessible(false),
                )
            }))
            .child(table_controls::dialog(
                self.doc.controls.table.clone(),
                move || dialog.current(),
                focus,
            ))
    }
}
