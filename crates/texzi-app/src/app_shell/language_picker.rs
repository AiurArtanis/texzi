//! An editor language override belongs to the live document and is shared by its panes.
use super::{
    CONTROL_STATES, Document, INPUT_FOCUS_WITHIN, Shell, center_action, color, font_size,
    local_glass_surface, source_highlight::LanguageMode, wait_for_editor_frame,
};
use nsh_base::{CommandItem, editor::EditorApi};
use nsh_core::{AccessibilityRole, prelude::*};
use std::rc::{Rc, Weak};

pub(super) const PANEL: &str = "language-mode";

struct Target {
    document: Weak<Document>,
    second: bool,
}

impl Target {
    fn active_document(&self, shell: &Shell) -> Option<Rc<Document>> {
        let current = shell.current()?;
        (self.second == shell.second_active.get()
            && Weak::ptr_eq(&self.document, &Rc::downgrade(&current)))
        .then_some(current)
    }
}

pub(super) struct State {
    target: Signal<Option<Rc<Target>>>,
    composing: Signal<bool>,
    trigger: Signal<Option<Bounds<Points>>>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            target: signal_with(None, SignalEquals::Never),
            composing: signal(false),
            trigger: signal(None),
        }
    }

    pub(super) fn composing(&self) -> bool {
        self.composing.get()
    }

    fn owns(&self, target: &Rc<Target>) -> bool {
        self.target
            .with_untracked(|open| open.as_ref().is_some_and(|open| Rc::ptr_eq(open, target)))
    }
}

pub(super) fn install(shell: &Rc<Shell>) {
    let shell = Rc::downgrade(shell);
    effect(move || {
        let Some(shell) = shell.upgrade() else { return };
        if shell.panel.get() != PANEL {
            if shell.language_picker.target.get_untracked().is_some() {
                shell.language_picker.target.set(None);
                shell.language_picker.composing.set(false);
            }
        } else if shell
            .language_picker
            .target
            .get()
            .is_some_and(|target| target.active_document(&shell).is_none())
        {
            shell.panel.set(String::new());
        }
    });
}

fn label(doc: &Document) -> String {
    if doc.displayed_rich() {
        return "Markdown · 富文本".to_owned();
    }
    match doc.source_language() {
        Some(language) if language == super::source_highlight::MARKDOWN => {
            "Markdown · 纯文本".to_owned()
        }
        Some(language) => language.choice_label().to_owned(),
        None => "纯文本".to_owned(),
    }
}

pub(super) fn status_button(shell: Rc<Shell>, doc: Rc<Document>) -> impl IntoElement {
    let name = label(&doc);
    let compact = shell.compact_menu();
    let trigger = shell.language_picker.trigger;
    center_action(nsh_base::button())
        .h(px(20.0))
        .px(px(if compact { 3.0 } else { 5.0 }))
        .flex_shrink_0()
        .app_class(CONTROL_STATES)
        .rounded(px(4.0))
        .disabled(shell.settings_active() || !doc.editable_body_ready())
        .accessibility_label(format!("选择语言模式（当前：{name}）"))
        .on_layout(move |bounds: &Bounds<Points>| trigger.set(Some(*bounds)))
        .child(
            text(if compact { "Aa".to_owned() } else { name })
                .number_of_lines(1)
                .text_color(|| color("iris")),
        )
        .on_press(move |_: &()| open(&shell, &doc))
}

fn open(shell: &Rc<Shell>, doc: &Rc<Document>) {
    if shell.panel.get() == PANEL {
        escape(shell);
        return;
    }
    if shell.modal.get()
        || shell.panel_composing()
        || !doc.editable_body_ready()
        || doc.pending_mode.get().is_some()
        || doc.gate.busy()
        || !shell
            .current()
            .is_some_and(|current| Rc::ptr_eq(&current, doc))
    {
        return;
    }
    let target = Rc::new(Target {
        document: Rc::downgrade(doc),
        second: shell.second_active.get(),
    });
    batch(|| {
        shell.cancel_quick(false);
        shell.find_panel.close();
        shell.zen_exit.reset();
        shell.language_picker.target.set(Some(target));
        shell.panel.set(PANEL.into());
    });
}

pub(super) fn escape(shell: &Rc<Shell>) {
    if !shell.language_picker.composing() && shell.panel.get_untracked() == PANEL {
        shell.close_panel();
    }
}

fn apply(shell: &Rc<Shell>, target: &Rc<Target>, mode: LanguageMode) {
    if shell.panel.get_untracked() != PANEL
        || !shell.language_picker.owns(target)
        || shell.language_picker.composing()
        || shell.modal.get()
    {
        return;
    }
    let Some(doc) = target.active_document(shell) else {
        return;
    };
    let views = [shell.primary(), shell.split.get()];
    let siblings = views.into_iter().flatten().filter(|view| view.id == doc.id);
    let markdown = doc.path.with(|path| mode.effective(path.as_deref()))
        == Some(super::source_highlight::MARKDOWN);
    let related: Vec<_> = siblings.collect();
    if related
        .iter()
        .any(|pane| pane.gate.busy() || pane.pending_mode.get().is_some())
    {
        shell.notice.set("请先完成当前编辑或模式切换".into());
        return;
    }

    // The rich editor already writes through the same source model. Transfer
    // each visible selection before publishing a mode without a rich view.
    batch(|| {
        for pane in related
            .into_iter()
            .filter(|pane| !markdown && pane.displayed_rich())
        {
            let top = pane.viewport_caret_top();
            pane.gate.to_source();
            if pane.displayed_rich() {
                shell.notice.set(pane.gate.status.get());
                return;
            }
            spawn(async move {
                wait_for_editor_frame(pane.body).await;
                if !pane.displayed_rich()
                    && let Some(editor) = pane.reference.api::<EditorApi>()
                {
                    editor.reveal_primary_caret(top);
                }
            });
        }
        doc.language_mode.set(mode);
        shell.close_panel();
    });
}

fn items(doc: &Document) -> Vec<CommandItem> {
    let choice = doc.language_mode.get();
    let automatic = doc
        .path
        .with(|path| LanguageMode::Automatic.effective(path.as_deref()));
    LanguageMode::choices()
        .map(|mode| {
            let label = match mode {
                LanguageMode::Automatic => format!(
                    "自动识别 · {}",
                    automatic.map_or("纯文本", |language| language.choice_label())
                ),
                LanguageMode::PlainText => "纯文本".to_owned(),
                LanguageMode::Override(language) => language.choice_label().to_owned(),
            };
            CommandItem::new(mode.id(), label)
                .keywords([mode.id()])
                .checked(mode == choice)
        })
        .collect()
}

pub(super) fn panel(shell: Rc<Shell>) -> impl IntoElement {
    dynamic(move || {
        if shell.panel.get() != PANEL {
            return None;
        }
        let target = shell.language_picker.target.get()?;
        let doc = target.active_document(&shell)?;
        let cancel = shell.clone();
        let close = shell.clone();
        let outside = shell.clone();
        let composing = shell.language_picker.composing;
        let trigger = shell.language_picker.trigger;
        let choose = shell.clone();
        let width = shell.clone();
        let command = component_ref::<nsh_base::Command>();
        let initial = doc.language_mode.get_untracked().id();
        let highlighted = stored(false);
        Some(
            overlay()
                .absolute()
                .bottom(px(34.0))
                .right(px(12.0))
                .w(move || px((width.content_width() - 24.0).clamp(0.0, 340.0)))
                .z_index(3)
                .window_drag(false)
                .on_press_outside(move |point: &Point<Points>| {
                    if !trigger.with(|bounds| bounds.is_some_and(|bounds| bounds.contains(point))) {
                        escape(&outside);
                    }
                })
                .child(
                    view()
                        .relative()
                        .role(AccessibilityRole::Group)
                        .label("当前文档语言模式")
                        .accessible(true)
                        .child(local_glass_surface(px(12.0)))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .px(px(10.0))
                                .pt(px(6.0))
                                .child(text("选择语言模式").text_size(px(font_size("label"))))
                                .child(
                                    center_action(nsh_base::button())
                                        .h(px(22.0))
                                        .px(px(6.0))
                                        .app_class(CONTROL_STATES)
                                        .accessibility_label("取消语言选择")
                                        .child(text("取消"))
                                        .on_press(move |_: &()| escape(&close)),
                                ),
                        )
                        .child(
                            nsh_base::command()
                                .component_ref(&command)
                                .items(move || items(&doc))
                                .auto_focus(true)
                                .clear_query_on_escape(false)
                                .placeholder("筛选语言模式…")
                                .search_accessibility_label("筛选语言模式")
                                .accessibility_label("语言模式")
                                .search_class("h-8 flex-1 min-w-0")
                                .search_bar_class(INPUT_FOCUS_WITHIN)
                                .list_class("max-h-64")
                                .on_query_focus(move |focused: &bool| {
                                    if *focused
                                        && !highlighted.replace(true)
                                        && let Some(api) = command.api::<nsh_base::CommandApi>()
                                    {
                                        api.highlight(initial.into());
                                    }
                                })
                                .on_query_composition(move |active: &bool| composing.set(*active))
                                .on_cancel(move |_: &()| escape(&cancel))
                                .on_select(move |id: &SharedString| {
                                    if let Some(mode) =
                                        LanguageMode::choices().find(|m| m.id() == id.as_str())
                                    {
                                        apply(&choose, &target, mode);
                                    }
                                })
                                .empty(
                                    text("没有匹配的语言模式")
                                        .p(px(8.0))
                                        .text_size(px(font_size("meta"))),
                                ),
                        ),
                )
                .into_element(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_owner::NativeView;
    use nsh_base::editor::{ExternalDocument, ExternalEditKind, ExternalSelections};
    use nsh_core::{
        ApproxTextEngine, Core, Size,
        element::{Environment, Root},
        platform::Os,
    };
    use std::{cell::Cell, path::Path};

    use super::super::source_highlight::MARKDOWN;

    thread_local! {
        static COMPLETED: Cell<bool> = const { Cell::new(false) };
    }

    fn select_mode(shell: &Rc<Shell>, doc: &Rc<Document>, mode: LanguageMode) {
        open(shell, doc);
        let target = shell.language_picker.target.get().unwrap();
        apply(shell, &target, mode);
    }

    #[component]
    fn LanguageFixture() -> impl IntoElement {
        let shell = Shell::new();
        let other = shell.add_with_mode(NativeView::fixture("neighbor"), None, Some(false));
        let doc = shell.add_with_mode(
            NativeView::fixture("alpha\r\n"),
            Some(r"C:\texzi-test\notes.unknown".into()),
            Some(false),
        );
        let before = doc.source.snapshot().unwrap();
        doc.source
            .edit(
                before.revision,
                before.view_epoch,
                vec![(5..5, "β".into())],
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(5, 7)],
                },
                ExternalEditKind::Typing,
            )
            .unwrap();
        let (edited, _) = doc.source.search_snapshot().unwrap();
        let file_status = doc.source.file_status();
        assert_eq!(edited.body.to_utf8(), "alphaβ\r\n".as_bytes());
        select_mode(&shell, &doc, LanguageMode::Override(MARKDOWN));
        assert!(doc.is_markdown());
        assert!(
            !doc.displayed_rich(),
            "language selection keeps a source view in source"
        );
        assert_eq!(doc.source_syntax(), "markdown");
        assert_eq!(other.language_mode.get(), LanguageMode::Automatic);
        assert_eq!(
            doc.path.get().unwrap(),
            Path::new(r"C:\texzi-test\notes.unknown")
        );

        shell.body_focused(&doc, false, false);
        assert!(shell.markdown_body_accepts_mode_key());
        shell.panel.set("find".into());
        assert!(!shell.markdown_body_accepts_mode_key());
        shell.panel.set(String::new());
        doc.source.set_composing(true);
        assert!(!shell.markdown_body_accepts_mode_key());
        doc.source.set_composing(false);
        shell.show_settings();
        assert!(!shell.markdown_body_accepts_mode_key());
        shell.dismiss_settings(false);

        let right = shell.mount_split(&doc, false).unwrap();
        assert!(right.is_markdown());
        doc.gate.to_rich();
        right.gate.to_rich();
        assert!(doc.displayed_rich() && right.displayed_rich());
        shell.focus_group(2);
        select_mode(&shell, &right, LanguageMode::PlainText);
        assert_eq!(doc.language_mode.get(), LanguageMode::PlainText);
        assert_eq!(right.source_syntax(), "plaintext");
        assert!(!doc.displayed_rich() && !right.displayed_rich());
        assert_eq!(doc.source.snapshot().unwrap().selections.ranges, [(5, 7)]);
        assert!(doc.source.is_dirty().unwrap());
        let (after, _) = right.source.search_snapshot().unwrap();
        assert_eq!(edited.revision, after.revision);
        assert_eq!(edited.body.to_utf8(), after.body.to_utf8());
        assert_eq!(file_status, right.source.file_status());

        assert!(
            shell
                .settings
                .apply(crate::settings::WRAP_TEXT, None, Some("off".into()))
        );
        assert!(
            shell
                .settings
                .apply(crate::settings::WRAP_CODE, None, Some("on".into()))
        );
        let rust = LanguageMode::choices()
            .find(|mode| mode.id() == "rust")
            .unwrap();
        select_mode(&shell, &right, rust);
        assert!(shell.source_wrap_preference(&right));
        select_mode(&shell, &right, LanguageMode::PlainText);
        assert!(!shell.source_wrap_preference(&right));
        right.wrap.set(Some(true));
        assert!(shell.source_wrap_preference(&right));

        shell.bind_saved_path(&right, Path::new(r"C:\texzi-test\notes.md"));
        assert!(!doc.is_markdown());
        select_mode(&shell, &right, LanguageMode::Automatic);
        assert!(doc.is_markdown());
        select_mode(&shell, &right, LanguageMode::Override(MARKDOWN));
        shell.bind_saved_path(&right, Path::new(r"C:\texzi-test\notes.txt"));
        assert!(doc.is_markdown() && right.is_markdown());

        open(&shell, &right);
        let stale = shell.language_picker.target.get().unwrap();
        shell.focus_group(1);
        apply(&shell, &stale, LanguageMode::PlainText);
        assert!(
            doc.is_markdown(),
            "a stale group selection must not change the document"
        );
        shell.panel.set(String::new());

        shell.close_tab(doc.id);
        assert!(
            shell.current().unwrap().is_markdown(),
            "closing one pane keeps the shared mode"
        );
        shell.remove(doc.id);
        shell.reopen_closed_tab();
        let reopened = shell.current().unwrap();
        assert_eq!(reopened.language_mode.get(), LanguageMode::Automatic);
        assert!(!reopened.is_markdown());
        assert_eq!(
            reopened.source.search_snapshot().unwrap().0.body.to_utf8(),
            edited.body.to_utf8()
        );
        COMPLETED.set(true);
        view()
    }

    #[test]
    fn language_override_is_live_document_only_and_preserves_bytes_and_selection() {
        let mut core = Core::new(ApproxTextEngine, Size::new(px(900.0), px(600.0)));
        core.set_environment(Environment {
            os: Os::Windows,
            ..Default::default()
        });
        core.mount_root(&Root::new::<LanguageFixture>(|| ()));
        core.run_component_tasks();
        let _ = core.commit();
        assert!(
            COMPLETED.replace(false),
            "the language fixture must execute every assertion"
        );
    }
}
