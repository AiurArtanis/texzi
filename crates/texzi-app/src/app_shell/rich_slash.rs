use super::{
    CONTROL_STATES, Document, Shell, color, font_size, local_glass_surface, secondary_foreground,
};
use crate::{
    origami_icons::{glyph, state_glyph},
    rich_commands::FormRequest,
    rich_owner::{SlashKind, SlashMenu, SlashOutcome},
};
use nsh_core::{AccessibilityRole, AccessibilityState, LiveRegion, RevealOptions, prelude::*};
use std::{cell::Cell, rc::Rc};

const ROW_HEIGHT: f32 = 28.0;
const MAX_WIDTH: f32 = 260.0;
const MAX_ROWS: f32 = 7.0;

pub(super) struct SlashPicker {
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    last_request: Cell<Option<u64>>,
}

impl SlashPicker {
    pub(super) fn new(shell: Rc<Shell>, doc: Rc<Document>, second: bool) -> Rc<Self> {
        let picker = Rc::new(Self {
            shell,
            doc,
            second,
            last_request: Cell::new(None),
        });
        let owner = Rc::downgrade(&picker);
        effect(move || {
            let Some(picker) = owner.upgrade() else {
                return;
            };
            if !picker.active() {
                picker.doc.controls.slash_insert.cancel();
                if let Some(menu) = picker.doc.gate.slash_menu() {
                    picker.doc.gate.dismiss_slash(&menu);
                }
                return;
            }
            let Some(menu) = picker.menu() else { return };
            let Some(request) = menu.request else { return };
            let Some(item) = menu.items.get(menu.selected) else {
                return;
            };
            if picker.last_request.replace(Some(request)) == Some(request) {
                return;
            }
            let kind = item.kind;
            let choose_table_size = menu.choose_table_size;
            spawn(async move { picker.choose(&menu, kind, choose_table_size) });
        });
        picker
    }

    pub(super) fn active(&self) -> bool {
        self.shell.second_active.get() == self.second
            && self
                .shell
                .current()
                .is_some_and(|doc| Rc::ptr_eq(&doc, &self.doc))
            && self.doc.displayed_rich()
            && self.doc.editable_body_ready()
            && self.doc.gate.session().is_editable()
            && self.doc.pending_mode.get().is_none()
            && !self.shell.modal.get()
            && self.shell.panel.with(|panel| panel.is_empty())
    }

    fn menu(&self) -> Option<SlashMenu> {
        if self.active() && self.doc.editing_focus.get() == Some(true) && !self.doc.controls.open()
        {
            self.doc.gate.slash_menu()
        } else {
            None
        }
    }

    fn choose(&self, menu: &SlashMenu, kind: SlashKind, choose_table_size: bool) {
        if self.menu().is_none() {
            return;
        }
        let result = self
            .doc
            .gate
            .accept_slash(menu, kind)
            .and_then(|outcome| self.apply_outcome(outcome, choose_table_size));
        if let Err(error) = result {
            self.doc.gate.status.set(error.clone());
            self.shell.notice.set(error);
        }
    }

    pub(super) fn apply_outcome(
        &self,
        outcome: SlashOutcome,
        choose_table_size: bool,
    ) -> Result<(), String> {
        match outcome {
            SlashOutcome::Applied => Ok(()),
            SlashOutcome::Link => self.doc.controls.begin(FormRequest::Link),
            SlashOutcome::Table(target) if !choose_table_size => {
                self.doc.gate.insert_slash_table(&target, 3, 3)
            }
            SlashOutcome::Table(target) => {
                self.doc.controls.slash_insert.begin_table(target);
                Ok(())
            }
            SlashOutcome::Image(target) => {
                self.doc.controls.slash_insert.begin_image(target);
                Ok(())
            }
        }
    }

    pub(super) fn dialog(self: &Rc<Self>) -> impl IntoElement + use<> {
        super::rich_slash_insert::dialog(
            self.clone(),
            self.doc.clone(),
            self.doc.controls.slash_insert.clone(),
        )
    }

    pub(super) fn layer(self: &Rc<Self>, paper: Signal<Size<Points>>) -> impl IntoElement + use<> {
        let picker = self.clone();
        dynamic(move || {
            let menu = Rc::new(picker.menu()?);
            let paper = paper.get();
            let width = (paper.width.0 - 16.0).clamp(0.0, MAX_WIDTH);
            let max_rows = ((paper.height.0 / 2.0 - 12.0) / ROW_HEIGHT)
                .floor()
                .clamp(1.0, MAX_ROWS);
            let rows = menu
                .items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let selected = index == menu.selected;
                    let row = element_ref();
                    if selected {
                        spawn(async move {
                            let _ = next_frame().await;
                            row.reveal(RevealOptions::default());
                        });
                    }
                    let picker = picker.clone();
                    let menu = menu.clone();
                    let label = item.label;
                    let kind = item.kind;
                    let icon = kind.origami_icon();
                    let icon = if kind == SlashKind::Todo {
                        // The catalog's alternate task-checkbox art is Unchecked.
                        state_glyph(icon, 16.0, || true)
                    } else if let SlashKind::Heading(level) = kind {
                        crate::origami_icons::heading_glyph(level, 16.0)
                    } else {
                        glyph(icon, 16.0)
                    };
                    let item = view()
                        .element_ref(&row)
                        .h(px(ROW_HEIGHT))
                        .px(px(8.0))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .rounded(px(5.0))
                        .focusable(false)
                        .role(AccessibilityRole::Option)
                        .label(label)
                        .accessibility_state(AccessibilityState {
                            selected,
                            ..AccessibilityState::default()
                        })
                        .app_class(CONTROL_STATES)
                        .child(icon)
                        .child(text(label).accessible(false))
                        .on_press(move |_: &()| picker.choose(&menu, kind, true));
                    if selected {
                        item.bg(|| color("sidebar-accent"))
                            .text_color(|| color("sidebar-accent-foreground"))
                    } else {
                        item
                    }
                })
                .collect::<Vec<_>>();
            let list = scroll()
                .min_h(px(0.0))
                .max_h(px(ROW_HEIGHT * max_rows))
                .role(AccessibilityRole::Listbox)
                .label(crate::i18n::text("slash.markdownInsertCommands"))
                .children(rows);
            Some(
                view()
                    .relative()
                    .w(px(width))
                    .p(px(4.0))
                    .text_size(px(font_size("label")))
                    .child(local_glass_surface(px(8.0)))
                    .child(when(menu.items.is_empty(), || {
                        text(crate::i18n::text("slash.noMatchingCommands"))
                            .px(px(8.0))
                            .py(px(5.0))
                            .text_color(secondary_foreground)
                            .accessibility_live_region(|| LiveRegion::Polite)
                    }))
                    .child(list)
                    .into_element(),
            )
        })
    }
}
