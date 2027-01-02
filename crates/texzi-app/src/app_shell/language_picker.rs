//! An editor language override belongs to the live document and is shared by its panes.
use super::{
    CONTROL_STATES, Document, INPUT_FOCUS_WITHIN, STATUS_INSET, Shell, center_action, color,
    font_size, local_glass_description, local_glass_surface, metric,
    source_highlight::LanguageMode, wait_for_editor_frame,
};
use nsh_base::{CommandItem, editor::EditorApi};
use nsh_core::{
    AccessibilityRole, LiveRegion,
    overlay::{Align, Placement},
    prelude::*,
};
use std::rc::{Rc, Weak};

pub(super) const PANEL: &str = "language-mode";
const PANEL_GAP: f32 = 6.0;
const HEADER_HEIGHT: f32 = 28.0;
const FILTER_HEIGHT: f32 = 32.0;
const PANEL_PADDING_BOTTOM: f32 = 6.0;
const EMPTY_ROW_HEIGHT: f32 = 30.0;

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
    query: Signal<SharedString>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            target: signal_with(None, SignalEquals::Never),
            composing: signal(false),
            query: signal(SharedString::from("")),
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
        return crate::i18n::text("language.markdownRichText").to_owned();
    }
    match doc.source_language() {
        Some(language) if language == super::source_highlight::MARKDOWN => {
            crate::i18n::text("language.markdownPlainText").to_owned()
        }
        Some(language) => language.choice_label().to_owned(),
        None => crate::i18n::text("shell.plainText").to_owned(),
    }
}

pub(super) fn status_button(shell: Rc<Shell>, doc: Rc<Document>) -> impl IntoElement {
    let name = label(&doc);
    let description = crate::i18n::format("language.choose", &[("name", &name)]);
    let compact = shell.compact_menu();
    let active_panel = shell.panel;
    let focus = doc
        .auto_save
        .control_focus(move || active_panel.get_untracked() == PANEL);
    let chooser = panel(shell.clone(), focus);
    let button = center_action(nsh_base::button())
        .element_ref(&focus)
        .h(px(20.0))
        .px(px(if compact { 3.0 } else { 5.0 }))
        .flex_shrink_0()
        .app_class(CONTROL_STATES)
        .rounded_full()
        .disabled(shell.settings_active() || !doc.editable_body_ready())
        .accessibility_label(description.clone())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .text_color(|| color("iris"))
                .tooltip(nsh_base::tooltip().child(text(description)))
                .child(super::shell_glyph("language-code", 14.0))
                .child((!compact).then(|| text(name).number_of_lines(1))),
        )
        .on_press(move |_: &()| open(&shell, &doc));
    view()
        .key("document-language")
        .flex_row()
        .flex_shrink_0()
        .child(button)
        .child(chooser)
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
        shell.language_picker.query.set(SharedString::from(""));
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
    let primary = shell.primary();
    let split = shell.split.get();
    let mut related = shell.docs.with(|docs| {
        docs.iter()
            .filter(|view| view.id == doc.id)
            .cloned()
            .collect::<Vec<_>>()
    });
    if let Some(view) = split.as_ref().filter(|view| view.id == doc.id)
        && !related.iter().any(|other| Rc::ptr_eq(view, other))
    {
        related.push(view.clone());
    }
    let markdown = doc.path.with(|path| mode.effective(path.as_deref()))
        == Some(super::source_highlight::MARKDOWN);
    if related
        .iter()
        .any(|pane| pane.gate.busy() || pane.pending_mode.get().is_some())
    {
        shell
            .notice
            .set(crate::i18n::text("language.finishEditingOrSwitchingModesFirst").into());
        return;
    }

    // Transfer each pane's selection before disabling its rich view, including
    // tabs kept in the background while a sibling is active.
    batch(|| {
        for pane in related
            .into_iter()
            .filter(|pane| !markdown && pane.displayed_rich())
        {
            let visible = primary
                .iter()
                .chain(&split)
                .any(|view| Rc::ptr_eq(view, &pane));
            let top = visible.then(|| pane.viewport_caret_top());
            pane.gate.to_source();
            if pane.displayed_rich() {
                shell.notice.set(pane.gate.status.get());
                return;
            }
            if let Some(top) = top {
                spawn(async move {
                    wait_for_editor_frame(pane.body).await;
                    if !pane.displayed_rich()
                        && let Some(editor) = pane.reference.api::<EditorApi>()
                    {
                        editor.reveal_primary_caret(top);
                    }
                });
            }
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
                LanguageMode::Automatic => crate::i18n::format(
                    "syntax.automatic",
                    &[(
                        "language",
                        &automatic.map_or(crate::i18n::text("shell.plainText"), |language| {
                            language.choice_label()
                        }),
                    )],
                ),
                LanguageMode::PlainText => crate::i18n::text("shell.plainText").to_owned(),
                LanguageMode::Override(language) => language.choice_label().to_owned(),
            };
            CommandItem::new(mode.id(), label)
                .keywords([mode.id()])
                .checked(mode == choice)
        })
        .collect()
}

fn panel(shell: Rc<Shell>, trigger: ElementRef) -> impl IntoElement {
    dynamic(move || {
        if shell.panel.get() != PANEL {
            return None;
        }
        let target = shell.language_picker.target.get()?;
        let doc = target.active_document(&shell)?;
        let panel = shell.panel;
        let focus = doc
            .auto_save
            .control_focus(move || panel.get_untracked() == PANEL);
        let cancel = shell.clone();
        let close = shell.clone();
        let outside = shell.clone();
        let composing = shell.language_picker.composing;
        let query = shell.language_picker.query;
        let choose = shell.clone();
        let layout = shell.clone();
        let window_shell = shell.clone();
        let bottom = metric("status") + PANEL_GAP;
        let top = metric("title") + PANEL_GAP;
        let room = computed(move || window_shell.content_height() - bottom - top);
        let compact = move || {
            room.get() < HEADER_HEIGHT + FILTER_HEIGHT + PANEL_PADDING_BOTTOM + EMPTY_ROW_HEIGHT
        };
        let header = move || if compact() { 20.0 } else { HEADER_HEIGHT };
        let filter = move || if compact() { 22.0 } else { FILTER_HEIGHT };
        let padding = move || if compact() { 2.0 } else { PANEL_PADDING_BOTTOM };
        let result_height =
            move || (room.get() - header() - filter() - padding()).clamp(0.0, 256.0);
        let command = component_ref::<nsh_base::Command>();
        let initial = doc.language_mode.get_untracked().id();
        let highlighted = stored(false);
        let description = local_glass_description("muted-readable");
        Some(
            overlay()
                .anchor(&trigger)
                .placement(Placement::Top)
                .align(Align::End)
                .offset(px(PANEL_GAP))
                .margin(px(STATUS_INSET))
                .w(move || px((layout.content_width() - 2.0 * STATUS_INSET).clamp(0.0, 340.0)))
                .z_index(3)
                .window_drag(false)
                .on_press_outside(move |_: &Point<Points>| escape(&outside))
                .child(
                    view()
                        .element_ref(&focus)
                        .relative()
                        .role(AccessibilityRole::Group)
                        .label(crate::i18n::text("language.currentLanguageMode"))
                        .pb(move || px(padding()))
                        .child(local_glass_surface(px(12.0)))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .h(move || px(header()))
                                .px(px(10.0))
                                .pt(move || px(if compact() { 0.0 } else { 6.0 }))
                                .child(
                                    text(crate::i18n::text("language.selectLanguageMode"))
                                        .text_size(px(font_size("label")))
                                        .text_color(description),
                                )
                                .child(
                                    center_action(nsh_base::button())
                                        .h(move || px(if compact() { 20.0 } else { 22.0 }))
                                        .px(px(6.0))
                                        .app_class(CONTROL_STATES)
                                        .accessibility_label(crate::i18n::text(
                                            "language.cancelLanguageSelection",
                                        ))
                                        .child(
                                            text(crate::i18n::text("common.cancel"))
                                                .text_color(description),
                                        )
                                        .on_press(move |_: &()| escape(&close)),
                                ),
                        )
                        .child(
                            nsh_base::command()
                                .component_ref(&command)
                                .items(move || items(&doc))
                                .query(move || Some(query.get()))
                                .auto_focus(true)
                                .clear_query_on_escape(false)
                                .placeholder(crate::i18n::text("language.filterLanguageModes"))
                                .search_accessibility_label(crate::i18n::text(
                                    "language.filterLanguageModesLabel",
                                ))
                                .accessibility_label(crate::i18n::text("language.languageMode"))
                                .search_class("h-full flex-1 min-w-0 p-0 border-0 bg-transparent")
                                .search_style(move |style| style.placeholder_color(description))
                                .search_bar_class(INPUT_FOCUS_WITHIN)
                                .search_bar_style(move |style| {
                                    style
                                        .h(px(filter()))
                                        .flex_row()
                                        .items_center()
                                        .mx(px(6.0))
                                        .px(px(8.0))
                                        .rounded(px(7.0))
                                })
                                .list_style(move |style| style.max_h(px(result_height())))
                                .item_class(
                                    "focus:bg-sidebar-accent focus:text-sidebar-accent-foreground",
                                )
                                .item_style(|style| {
                                    style.mx(px(6.0)).px(px(8.0)).py(px(6.0)).rounded(px(8.0))
                                })
                                .render_item(|entry: &nsh_base::CommandEntry| {
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .w_full()
                                        .child(text(entry.label.clone()))
                                        .child(entry.checked.then(|| {
                                            text("✓").text_color(|| color("iris")).accessible(false)
                                        }))
                                })
                                .on_query_focus(move |focused: &bool| {
                                    if *focused
                                        && !highlighted.get()
                                        && let Some(api) = command.api::<nsh_base::CommandApi>()
                                    {
                                        highlighted.replace(true);
                                        api.highlight(initial.into());
                                    }
                                })
                                .on_query_change(move |value: &SharedString| {
                                    query.set(value.clone())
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
                                    view()
                                        .h(move || px(result_height().min(EMPTY_ROW_HEIGHT)))
                                        .flex_row()
                                        .items_center()
                                        .overflow_hidden()
                                        .px(px(14.0))
                                        .child(
                                            text(crate::i18n::text(
                                                "language.noMatchingLanguageModes",
                                            ))
                                            .text_size(px(font_size("meta")))
                                            .text_color(description)
                                            .accessibility_live_region(|| LiveRegion::Polite),
                                        ),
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
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, PayloadValue, ROOT_ID, Size,
        element::{Environment, Root},
        keymap::Keystroke,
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
        shell.activate_primary(other.id);
        assert!(Rc::ptr_eq(&shell.primary().unwrap(), &other));
        shell.focus_group(2);
        select_mode(&shell, &right, LanguageMode::PlainText);
        shell.activate_primary(doc.id);
        assert!(Rc::ptr_eq(&shell.current().unwrap(), &doc));
        assert_eq!(doc.language_mode.get(), LanguageMode::PlainText);
        assert_eq!(doc.source_syntax(), "plaintext");
        assert_eq!(right.source_syntax(), "plaintext");
        assert!(!doc.displayed_rich() && !right.displayed_rich());
        assert_eq!(doc.source.snapshot().unwrap().selections.ranges, [(5, 7)]);
        assert!(doc.source.is_dirty().unwrap());
        let (after, _) = right.source.search_snapshot().unwrap();
        assert_eq!(edited.revision, after.revision);
        assert_eq!(edited.body.to_utf8(), after.body.to_utf8());
        assert_eq!(file_status, right.source.file_status());

        shell.focus_group(2);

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
        // The disk check in between has its own tests with real files.
        let Some(super::super::ClosedTab::Document(closed)) = shell.closed.borrow_mut().pop()
        else {
            panic!("the closed tab keeps its document");
        };
        shell.publish_reopened(&closed);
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

    #[component]
    fn LanguagePanelLayoutFixture() -> impl IntoElement {
        let shell = Shell::new();
        shell.add_with_mode(
            NativeView::fixture("sample\n"),
            Some(r"C:\texzi-test\layout.txt".into()),
            Some(false),
        );
        view()
            .relative()
            .size_full()
            .flex_col()
            .justify_end()
            .child(super::super::status_bar(shell))
    }

    #[test]
    fn language_panel_and_field_stay_in_the_client_area() {
        use nsh_core::{
            desktop::{WindowMode, WindowPlacement, WindowState},
            geometry::point,
        };
        const PIXEL_RATIO: f32 = 1.25;

        for (width, height, no_results) in [
            (958.4, 638.4, false),
            (333.6, 298.4, false),
            (335.0, 210.0, false),
            (333.6, 143.2, true),
        ] {
            let size = Size::new(px(width), px(height));
            let bounds = Bounds::new(point(px(0.0), px(0.0)), size);
            let mut core = Core::new(ApproxTextEngine, size);
            core.set_environment(Environment {
                os: Os::Windows,
                pixel_ratio: PIXEL_RATIO,
                window: size,
                window_state: Some(WindowState::new(
                    bounds,
                    WindowPlacement::new(WindowMode::Normal, bounds),
                )),
                ..Default::default()
            });
            core.mount_root(&Root::new::<LanguagePanelLayoutFixture>(|| ()));
            let (mut trigger, mut popup, mut filter, mut empty) = (None, None, None, None);
            let mut portal = None;
            let (mut opened, mut typed) = (false, false);
            for _ in 0..9 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::ViewProps { id, props, .. } => {
                                if let Some(anchor) = props.overlay_anchor {
                                    portal = Some((id, anchor));
                                }
                                match props.accessibility.label.as_deref() {
                                    Some("选择语言模式（当前：纯文本）") => {
                                        trigger = Some(id)
                                    }
                                    Some("当前文档语言模式") => popup = Some(id),
                                    _ => {}
                                }
                            }
                            MountItem::Input { id, config }
                                if config.placeholder == "筛选语言模式…" =>
                            {
                                assert!(config.auto_focus);
                                assert!(config.placeholder_color.is_some());
                                filter = Some(id);
                            }
                            MountItem::Text { id, text, .. }
                                if text.visible_text() == "没有匹配的语言模式" =>
                            {
                                empty = Some(id);
                            }
                            _ => {}
                        }
                    }
                }
                if !opened && let Some(id) = trigger {
                    assert!(core.component_event(id, EventKind::Press, &EventPayload::None));
                    opened = true;
                }
                if no_results
                    && !typed
                    && let Some(id) = filter
                {
                    assert!(core.component_event(
                        id,
                        EventKind::ChangeText,
                        &EventPayload::Text {
                            text: "no-matching-language".into(),
                            count: 1,
                        },
                    ));
                    typed = true;
                }
            }
            let trigger_id = trigger.expect("language trigger");
            let trigger = core.measure(trigger_id).unwrap();
            let popup = core.measure(popup.expect("language popup")).unwrap();
            let filter = core.measure(filter.expect("language filter")).unwrap();
            let (portal_id, anchor) = portal.expect("placed language overlay");
            let portal = core.measure(portal_id).expect("language overlay frame");
            assert_eq!(anchor.node, Some(trigger_id));
            assert_eq!(anchor.bounds.origin, trigger.page);
            let popup_right = popup.page.x.0 + popup.frame.size.width.0;
            let trigger_right = trigger.page.x.0 + trigger.frame.size.width.0;
            let outer_right = portal.page.x.0 + portal.frame.size.width.0;
            assert!((outer_right - popup_right).abs() < 0.1);
            assert!(
                (popup_right - trigger_right).abs() < 0.1,
                "group {popup:?}, overlay {portal:?}, trigger {trigger:?}, anchor {anchor:?}"
            );
            assert!(
                popup.page.y.0 >= metric("title") + PANEL_GAP - 0.1,
                "{popup:?}"
            );
            assert!(popup.page.y.0 + popup.frame.size.height.0 < trigger.page.y.0);
            assert!(
                (filter.page.x.0 - popup.page.x.0 - 14.0).abs() <= PIXEL_RATIO.recip(),
                "{popup:?} {filter:?}"
            );
            if no_results {
                let empty = core.measure(empty.expect("the no-results text")).unwrap();
                assert!(
                    empty.page.y >= filter.page.y + filter.frame.size.height,
                    "empty {empty:?}, filter {filter:?}, popup {popup:?}"
                );
                assert!(
                    empty.page.y + empty.frame.size.height
                        <= popup.page.y + popup.frame.size.height
                );
            }
        }
    }

    #[component]
    fn ModeKeyFixture() -> impl IntoElement {
        let shell = Shell::new();
        let doc = shell.add_with_mode(
            NativeView::fixture("# heading\n"),
            Some(r"C:\texzi-test\key.md".into()),
            Some(false),
        );
        shell.body_focused(&doc, false, false);
        view().label(move || {
            if doc.pending_mode.get() == Some(true) || doc.displayed_rich() {
                "富文本已请求"
            } else {
                "纯文本活动"
            }
        })
    }

    #[test]
    fn source_body_ctrl_e_dispatches_once_and_ctrl_b_has_no_shell_binding() {
        let mut core = Core::new(ApproxTextEngine, Size::new(px(900.0), px(600.0)));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            ..Default::default()
        });
        core.mount_root(&Root::new::<ModeKeyFixture>(|| ()));
        core.run_component_tasks();
        let keys = core
            .commit()
            .unwrap()
            .items
            .into_iter()
            .find_map(|item| match item {
                MountItem::Keymap(keys) => Some(keys),
                _ => None,
            })
            .expect("Shell registers the focused Markdown keymap");
        let ctrl_b = Keystroke::parse_with("ctrl+b", false).unwrap();
        assert!(!keys.find(ctrl_b, false, false).consumed());
        assert!(!keys.find(ctrl_b, true, false).consumed());
        let ctrl_e = Keystroke::parse_with("ctrl+e", false).unwrap();
        let mode = keys.find(ctrl_e, true, false).fired().unwrap();
        assert!(keys.find(ctrl_e, true, true).fired().is_none());
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(mode as f64)),
        ));
        core.run_component_tasks();
        assert!(
            core.commit()
                .unwrap()
                .items
                .into_iter()
                .any(|item| match item {
                    MountItem::ViewProps { props, .. } =>
                        props.accessibility.label.as_deref() == Some("富文本已请求"),
                    MountItem::AccessibilityLabel { label, .. } =>
                        label.as_deref() == Some("富文本已请求"),
                    _ => false,
                })
        );
    }
}
