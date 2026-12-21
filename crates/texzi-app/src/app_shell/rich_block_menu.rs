use super::{
    Document, MenuItem, RichEditorApi, Shell, point, popup_menu_at, rich_slash::SlashPicker,
};
use crate::rich_owner::{RichBlockAction, SlashKind};
use nsh_base::{
    editor::ExternalDocument,
    rich_editor::view::{EditorSession, RichEditorBlockMenu},
};
use nsh_core::prelude::*;
use std::rc::Rc;

pub(super) fn handler(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    slash: Rc<SlashPicker>,
) -> impl Fn(&RichEditorBlockMenu) {
    move |request| {
        let session = doc.gate.session();
        let Ok(source) = doc.source.snapshot() else {
            return;
        };
        let context = Rc::new(Context {
            shell: shell.clone(),
            doc: doc.clone(),
            second,
            session,
            request: *request,
            source_revision: source.revision,
            slash: slash.clone(),
        });
        if !context.valid() {
            return;
        }
        if let Some(reply) = doc.toolbar_request.take() {
            reply.try_set(Some(*request));
            return;
        }
        let at = point(px(request.page_x), px(request.page_y));
        spawn(async move {
            if !context.valid() {
                return;
            }
            let focus_epoch = context.shell.goto_line.focus_epoch();
            popup_menu_at(context.items(), at).await;
            if context.active()
                && !context.doc.controls.open()
                && context.shell.goto_line.focus_epoch() == focus_epoch
                && context
                    .shell
                    .window
                    .state()
                    .is_some_and(|state| state.focused)
                && let Some(editor) = context.doc.rich_reference.api::<RichEditorApi>()
            {
                editor.focus();
            }
        });
    }
}

struct Context {
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    session: EditorSession,
    request: RichEditorBlockMenu,
    source_revision: u64,
    slash: Rc<SlashPicker>,
}

impl Context {
    fn active(&self) -> bool {
        !self.shell.settings_active()
            && !self.shell.modal.get()
            && self.shell.open_title_menu.with(Option::is_none)
            && self
                .shell
                .panel
                .with(|panel| panel.is_empty() || panel == "folder")
            && self.shell.second_active.get() == self.second
            && self
                .shell
                .current()
                .is_some_and(|doc| Rc::ptr_eq(&doc, &self.doc))
            && self.doc.displayed_rich()
            && self.doc.pending_mode.get().is_none()
            && !self.doc.gate.busy()
            && !self.shell.panel_composing()
            && self.doc.gate.session() == self.session
            && !self.session.composing()
    }

    fn valid(&self) -> bool {
        if !self.active() || self.doc.controls.open() || !self.session.is_editable() {
            return false;
        }
        let state = self.session.state();
        let selection = state.selection();
        let position = self.request.pos as usize;
        let at_target = if self.request.insert_only {
            selection
                .cursor()
                .is_some_and(|cursor| cursor.pos == position + 1)
        } else {
            selection.from() == position && selection.as_node().is_some()
        };
        state.revision() == self.request.revision
            && at_target
            && self
                .doc
                .source
                .snapshot()
                .is_ok_and(|source| source.revision == self.source_revision)
    }

    fn item(self: &Rc<Self>, title: &str, action: RichBlockAction) -> MenuItem {
        let context = self.clone();
        MenuItem::new(title)
            .disabled(!self.doc.gate.can_block_action(&self.request, action))
            .on_select(move || {
                if context.valid()
                    && let Err(error) = context
                        .doc
                        .gate
                        .run_block_action(&context.request, action)
                        .and_then(|outcome| context.slash.apply_outcome(outcome, true))
                {
                    context.doc.gate.status.set(error.clone());
                    context.shell.notice.set(error);
                }
            })
    }

    fn items(self: &Rc<Self>) -> Vec<MenuItem> {
        use RichBlockAction::*;
        let insert = self.insert_items();
        if self.request.insert_only {
            return insert;
        }
        let turn_into = std::iter::once(self.item(crate::i18n::text("block.paragraph"), Paragraph))
            .chain((1..=6).map(|level| {
                self.item(
                    &crate::i18n::format("block.heading", &[("level", &level)]),
                    Heading(level),
                )
            }))
            .chain([
                self.item(crate::i18n::text("block.numberedList"), Ordered),
                self.item(crate::i18n::text("block.bulletedList"), Bullet),
                self.item(crate::i18n::text("block.taskList"), Todo),
                self.item(crate::i18n::text("block.quote"), Quote),
                self.item(crate::i18n::text("block.codeBlock"), Code),
            ]);
        vec![
            MenuItem::submenu(crate::i18n::text("block.turnInto"), turn_into),
            MenuItem::submenu(crate::i18n::text("block.insertBelow"), insert),
            self.item(crate::i18n::text("shell.indent"), Indent),
            self.item(crate::i18n::text("shell.outdent"), Outdent),
            MenuItem::separator(),
            self.item(crate::i18n::text("block.cut"), Cut),
            self.item(crate::i18n::text("blitz.copy"), Copy),
            self.item(crate::i18n::text("block.delete"), Delete),
        ]
    }

    fn insert_items(self: &Rc<Self>) -> Vec<MenuItem> {
        use RichBlockAction::AddBelow;
        (!self.request.insert_only)
            .then(|| {
                self.item(
                    crate::i18n::text("block.paragraph"),
                    AddBelow(SlashKind::Text),
                )
            })
            .into_iter()
            .chain((1..=6).map(|level| {
                self.item(
                    &crate::i18n::format("block.heading", &[("level", &level)]),
                    AddBelow(SlashKind::Heading(level)),
                )
            }))
            .chain([
                self.item(
                    crate::i18n::text("block.numberedList"),
                    AddBelow(SlashKind::Ordered),
                ),
                self.item(
                    crate::i18n::text("block.bulletedList"),
                    AddBelow(SlashKind::Bullet),
                ),
                self.item(
                    crate::i18n::text("block.taskList"),
                    AddBelow(SlashKind::Todo),
                ),
                self.item(crate::i18n::text("block.quote"), AddBelow(SlashKind::Quote)),
                self.item(
                    crate::i18n::text("block.codeBlock"),
                    AddBelow(SlashKind::Code),
                ),
                self.item(
                    crate::i18n::text("block.divider"),
                    AddBelow(SlashKind::Divider),
                ),
                self.item(crate::i18n::text("block.table"), AddBelow(SlashKind::Table)),
                self.item(crate::i18n::text("block.image"), AddBelow(SlashKind::Image)),
                self.item(crate::i18n::text("block.link"), AddBelow(SlashKind::Link)),
            ])
            .collect()
    }
}
