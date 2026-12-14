use super::{
    Document, background, center_action, color, foreground, form_input, rich_slash::SlashPicker,
};
use crate::rich_owner::SlashTarget;
use nsh_core::{LiveRegion, prelude::*};
use std::rc::Rc;

#[derive(Clone)]
enum Draft {
    Table(SlashTarget),
    Image(SlashTarget),
}

pub(super) struct Insertion {
    draft: Signal<Option<Draft>>,
    rows: Signal<String>,
    columns: Signal<String>,
    address: Signal<String>,
    alt: Signal<String>,
    title: Signal<String>,
    error: Signal<String>,
    composing: Signal<bool>,
}

impl Insertion {
    pub(super) fn new() -> Self {
        Self {
            draft: signal_with(None, SignalEquals::Never),
            rows: signal(String::new()),
            columns: signal(String::new()),
            address: signal(String::new()),
            alt: signal(String::new()),
            title: signal(String::new()),
            error: signal(String::new()),
            composing: signal(false),
        }
    }

    pub(super) fn open(&self) -> bool {
        self.draft.with(Option::is_some)
    }

    pub(super) fn begin_table(&self, target: SlashTarget) {
        batch(|| {
            self.rows.set("3".into());
            self.columns.set("3".into());
            self.error.set(String::new());
            self.composing.set(false);
            self.draft.set(Some(Draft::Table(target)));
        });
    }

    pub(super) fn begin_image(&self, target: SlashTarget) {
        batch(|| {
            self.address.set(String::new());
            self.alt.set(String::new());
            self.title.set(String::new());
            self.error.set(String::new());
            self.composing.set(false);
            self.draft.set(Some(Draft::Image(target)));
        });
    }

    pub(super) fn cancel(&self) {
        if self.draft.with_untracked(Option::is_some) {
            self.draft.set(None);
            self.composing.set(false);
        }
    }

    fn finish(&self, picker: &SlashPicker, doc: &Document) {
        if !self.composing.get() && picker.active() {
            self.cancel();
            doc.gate.session().focus();
        }
    }

    fn apply(&self, picker: &SlashPicker, doc: &Document) {
        if !picker.active() || self.composing.get() {
            return;
        }
        let Some(draft) = self.draft.get() else {
            return;
        };
        let result = match draft {
            Draft::Table(target) => {
                let shape = self
                    .rows
                    .get()
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .zip(self.columns.get().trim().parse::<usize>().ok());
                if let Some((rows, columns)) =
                    shape.filter(|&(r, c)| (1..=9).contains(&r) && (1..=9).contains(&c))
                {
                    doc.gate.insert_slash_table(&target, rows, columns)
                } else {
                    Err(crate::i18n::text("insert.enterAWholeNumberFromAndColumns").into())
                }
            }
            Draft::Image(target) => {
                let address = self.address.get();
                let alt = self.alt.get();
                let title = self.title.get();
                if address.trim().is_empty() {
                    Err(crate::i18n::text("insert.enterAnImageUrl").into())
                } else {
                    doc.gate.insert_slash_image(
                        &target,
                        address.trim(),
                        &alt,
                        (!title.is_empty()).then_some(title.as_str()),
                    )
                }
            }
        };
        match result {
            Ok(()) => self.finish(picker, doc),
            Err(error) => self.error.set(error),
        }
    }
}

fn field<F: Fn() + 'static>(
    label: &'static str,
    value: Signal<String>,
    insertion: &Insertion,
    autofocus: bool,
    submit: F,
) -> impl IntoElement + use<F> {
    let error = insertion.error;
    let composing = insertion.composing;
    view()
        .gap(px(4.0))
        .child(text(label).accessible(false))
        .child(
            form_input()
                .label(label)
                .auto_focus(autofocus)
                .value(move || value.get())
                .on_change(move |text: &str| {
                    value.set(text.to_owned());
                    error.set(String::new());
                })
                .on_submit(move |_: &str| submit())
                .on_composition_change(move |event: &Composition| composing.set(event.composing)),
        )
}

pub(super) fn dialog(
    picker: Rc<SlashPicker>,
    doc: Rc<Document>,
    insertion: Rc<Insertion>,
) -> impl IntoElement {
    dynamic(move || {
        let draft = insertion.draft.get()?;
        if !picker.active() {
            return None;
        }
        let error = insertion.error;
        let composing = insertion.composing;
        let apply = {
            let insertion = insertion.clone();
            let picker = picker.clone();
            let doc = doc.clone();
            move || insertion.apply(&picker, &doc)
        };
        let (label, fields) = match draft {
            Draft::Table(_) => (
                crate::i18n::text("insert.insertTable"),
                vec![
                    field(
                        crate::i18n::text("insert.rows"),
                        insertion.rows,
                        &insertion,
                        true,
                        apply.clone(),
                    )
                    .into_element(),
                    field(
                        crate::i18n::text("insert.columns"),
                        insertion.columns,
                        &insertion,
                        false,
                        apply.clone(),
                    )
                    .into_element(),
                ],
            ),
            Draft::Image(_) => (
                crate::i18n::text("insert.insertImage"),
                vec![
                    field(
                        crate::i18n::text("insert.imageUrl"),
                        insertion.address,
                        &insertion,
                        true,
                        apply.clone(),
                    )
                    .into_element(),
                    field(
                        crate::i18n::text("insert.altText"),
                        insertion.alt,
                        &insertion,
                        false,
                        apply.clone(),
                    )
                    .into_element(),
                    field(
                        crate::i18n::text("insert.titleOptional"),
                        insertion.title,
                        &insertion,
                        false,
                        apply.clone(),
                    )
                    .into_element(),
                ],
            ),
        };
        let finish = {
            let insertion = insertion.clone();
            let picker = picker.clone();
            let doc = doc.clone();
            move |_: &()| insertion.finish(&picker, &doc)
        };
        Some(
            nsh_base::dialog()
                .label(label)
                .on_cancel(finish.clone())
                .child(
                    view()
                        .w(relative(1.0))
                        .max_w(px(400.0))
                        .p(px(16.0))
                        .gap(px(8.0))
                        .bg(background)
                        .text_color(foreground)
                        .child(text(label))
                        .children(fields)
                        .child(when(
                            move || error.with(|e| !e.is_empty()),
                            move || {
                                text(move || error.get())
                                    .text_color(|| color("error-fg"))
                                    .accessibility_live_region(|| LiveRegion::Polite)
                            },
                        ))
                        .child(
                            view()
                                .flex_row()
                                .gap(px(8.0))
                                .child(
                                    center_action(nsh_base::button())
                                        .child(text(crate::i18n::text("common.cancel")))
                                        .on_press(finish),
                                )
                                .child(
                                    center_action(nsh_base::button())
                                        .accessibility_label(crate::i18n::text("toolbox.insert"))
                                        .disabled(move || composing.get())
                                        .child(text(crate::i18n::text("toolbox.insert")))
                                        .on_press(move |_: &()| apply()),
                                ),
                        ),
                )
                .into_element(),
        )
    })
}
