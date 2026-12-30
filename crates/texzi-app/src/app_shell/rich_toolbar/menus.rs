//! In-window format menus. The native Zen fallback and grip context menu
//! remain independent of the sticky toolbar.
use super::*;
use crate::rich_owner::RichBlockAction;
use nsh_base::rich_editor::view::RichEditorBlockMenu;
use nsh_core::overlay::Placement;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    More,
    Paragraph,
    Block,
}

struct Menu {
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    page: Signal<Option<Page>>,
    request: Signal<Option<RichEditorBlockMenu>>,
    target: RefCell<Option<SelectionTarget>>,
}

pub(super) fn more(shell: Rc<Shell>, doc: Rc<Document>, second: bool) -> impl IntoElement {
    menu(shell, doc, second, None)
}
pub(super) fn dropdown(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    tool: Tool,
) -> impl IntoElement {
    menu(shell, doc, second, Some(tool))
}

fn menu(shell: Rc<Shell>, doc: Rc<Document>, second: bool, tool: Option<Tool>) -> impl IntoElement {
    let page = signal(None);
    let state = Rc::new(Menu {
        shell,
        doc,
        second,
        page,
        request: signal(None),
        target: RefCell::new(None),
    });
    let (first, glyph, key) = match tool {
        None => (Page::More, "context-menu", "shell.formattingCommands"),
        Some(t) => (
            if matches!(t.action, FormatAction::Paragraph) {
                Page::Paragraph
            } else {
                Page::Block
            },
            t.glyph,
            t.label,
        ),
    };
    let guard = state.clone();
    let layout = state.clone();
    let change = state.clone();
    let label = move || crate::i18n::text(key);
    let trigger = view()
        .role(AccessibilityRole::Button)
        .focusable(true)
        .label(label)
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .app_class(CONTROL_STATES)
        .w(px(if tool.is_none() { 28.0 } else { 34.0 }))
        .h(px(28.0))
        .disabled(move || guard.blocked())
        .child(hints::with_label(
            hints::Group::Format,
            glyph,
            move || {
                if tool.is_none() {
                    crate::i18n::text("richtoolbar.moreFormatting")
                } else {
                    label()
                }
            },
            "",
            || true,
        ))
        .child(shell_glyph(glyph, 17.0))
        .child(tool.map(|_| shell_glyph(CHEVRON_DOWN_ICON, 10.0)));
    nsh_base::menu()
        .open(move || Some(page.get().is_some()))
        .placement(Placement::Bottom)
        .align(if tool.is_none() {
            Align::End
        } else {
            Align::Start
        })
        .offset(px(4.0))
        .margin(px(6.0))
        .popup_class(move || {
            Some(SharedString::from(format!(
                "w-[{}px] rounded-[10px]",
                (layout.shell.content_width() - 12.)
                    .clamp(96., if first == Page::More { 316. } else { 240. })
                    as u16
            )))
        })
        .popup_decoration(|_| local_glass_surface(px(10.0)))
        .trigger(trigger)
        .on_open_change(move |event: &nsh_base::MenuEvent| {
            if let nsh_base::MenuEvent::OpenChange(open, reason) = event {
                if *open {
                    change.show(first)
                } else {
                    page.set(None);
                    if matches!(reason, nsh_base::OpenChangeReason::Cancel)
                        && change.valid()
                        && change.shell.window.state().is_some_and(|w| w.focused)
                        && let Some(api) = change.doc.rich_reference.api::<RichEditorApi>()
                    {
                        api.focus();
                    }
                }
            }
        })
        .child(dynamic(move || match page.get()? {
            Page::More => Some(state.more()),
            Page::Paragraph => Some(state.paragraph()),
            Page::Block => state.request.get().map(|request| state.block(request)),
        }))
}

impl Menu {
    fn blocked(&self) -> bool {
        self.shell.modal.get()
            || self.shell.handoff_pending.get()
            || self.shell.panel_composing()
            || self.doc.pending_mode.get().is_some()
            || self.doc.gate.busy()
            || self.doc.controls.open()
    }
    fn current(&self) -> bool {
        !self.blocked()
            && self.doc.displayed_rich()
            && !self.shell.settings_active()
            && self.shell.second_active.get() == self.second
            && self
                .shell
                .current()
                .is_some_and(|d| Rc::ptr_eq(&d, &self.doc))
    }
    fn valid(&self) -> bool {
        self.current()
            && self
                .target
                .borrow()
                .as_ref()
                .is_some_and(|t| t.still_matches(&self.doc))
    }
    fn show(&self, page: Page) {
        if self.blocked() {
            return;
        }
        if self.shell.second_active.get() != self.second {
            self.shell.focus_group(if self.second { 2 } else { 1 });
        }
        if !self.current() {
            return;
        }
        if page == Page::Block {
            let Some(api) = self.doc.rich_reference.api::<RichEditorApi>() else {
                return;
            };
            self.request.set(None);
            self.doc.toolbar_request.set(Some(self.request));
            api.request_current_block_menu();
            // Scope::emit queues the accepted node selection and request.
            // Expire only our pending request when no block handle existed.
            let doc = self.doc.clone();
            let request = self.request;
            let opened = self.page;
            spawn(async move {
                let _ = next_frame().await;
                if doc.toolbar_request.get() == Some(request) {
                    doc.toolbar_request.take();
                    opened.try_set(None);
                }
            });
        }
        self.target
            .replace(Some(SelectionTarget::capture(&self.doc)));
        self.page.set(Some(page));
    }
    fn shortcut(&self, id: Option<&str>) -> String {
        id.and_then(|id| {
            self.shell
                .settings
                .app_shortcuts()
                .commands()
                .iter()
                .find(|cmd| cmd.id == id)
                .and_then(|cmd| crate::native_menu::displayed_key(cmd))
                .map(str::to_owned)
        })
        .unwrap_or_default()
    }
    fn more(self: &Rc<Self>) -> View {
        let code = self.doc.controls.code.can_indent_here();
        let ids: Vec<_> = FORMAT_ACTIONS
            .iter()
            .filter_map(|(_, a)| a.resolve_indent(code).command_id())
            .collect();
        let available = format_availability(&self.shell, &self.doc, &ids);
        let mut rows = surface();
        for (i, &(label, raw)) in FORMAT_ACTIONS.iter().enumerate() {
            if matches!(i, 4 | 6 | 9 | 11 | 13 | 14 | 16) {
                rows = rows.child(separator());
            }
            let action = raw.resolve_indent(code);
            let id = action.command_id();
            let reason = id
                .and_then(|id| available.get(id))
                .and_then(|s| s.as_ref().err());
            let disabled = reason.is_some()
                || matches!(action, FormatAction::Image)
                    && !self.doc.controls.resources.image_target();
            let next = match action {
                FormatAction::Paragraph => Some(Page::Paragraph),
                FormatAction::BlockActions => Some(Page::Block),
                _ => None,
            };
            let icon = TOOLS
                .iter()
                .chain(SECONDARY.iter().map(|(_, t)| t))
                .find(|t| t.label == label)
                .map(|t| t.glyph)
                .or_else(|| id.and_then(crate::origami_icons::command_icon))
                .unwrap_or("context-menu");
            let menu = self.clone();
            let suffix = if next.is_some() {
                "›".to_owned()
            } else {
                self.shortcut(id)
            };
            rows = rows.child(row(
                shell_glyph(icon, 16.),
                crate::i18n::text(label).into(),
                suffix,
                disabled,
                reason.cloned(),
                (i < TOOLS.len()).then(|| selected_format(&self.doc.gate, &self.doc.source, icon)),
                next.is_none(),
                move || {
                    if !menu.valid()
                        || id.is_some_and(|i| {
                            format_unavailable(&menu.shell, &menu.doc, i).is_some()
                        })
                    {
                        return;
                    }
                    if let Some(page) = next {
                        menu.show(page)
                    } else {
                        menu.shell.format_action(&menu.doc, action);
                    }
                },
            ));
        }
        rows
    }
    fn paragraph(self: &Rc<Self>) -> View {
        let state = self.doc.gate.session().state();
        let from = state.selection().resolved_from();
        let current = match from.parent().ty().name() {
            "paragraph" => Some(0),
            "heading" => from.parent().attrs().get("level").and_then(|v| v.as_u64()),
            _ => None,
        };
        let mut rows = surface();
        for level in 0u8..=6 {
            let menu = self.clone();
            let name = if level == 0 {
                crate::i18n::text("block.paragraph").to_owned()
            } else {
                crate::i18n::format("block.heading", &[("level", &level)])
            };
            let invoke = move || {
                if !menu.valid() {
                    return;
                }
                menu.page.set(None);
                let blocks = &menu.doc.controls.blocks;
                if let Err(error) = blocks
                    .begin()
                    .and_then(|_| blocks.apply_level((level > 0).then_some(level)))
                {
                    blocks.cancel();
                    menu.shell.notice.set(error);
                }
            };
            let key = invoke.clone();
            let page = self.page;
            on_key_with(
                [
                    "ctrl+0", "ctrl+1", "ctrl+2", "ctrl+3", "ctrl+4", "ctrl+5", "ctrl+6",
                ][level as usize],
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    // These seven shortcuts are local to the open style menu;
                    // e.g. Ctrl+2 must not change the active document group.
                    for_focus: true,
                    repeat: false,
                    ..Default::default()
                },
                move |_| {
                    if page.get_untracked() == Some(Page::Paragraph) {
                        key()
                    }
                },
            );
            // The current style keeps its icon and level ink. The check goes to
            // the end of the row, as in the block menu.
            let icon = if level == 0 {
                shell_glyph("markdown-doc", 16.)
            } else {
                crate::origami_icons::heading_glyph(level, 16.)
            };
            rows = rows.child(row(
                icon,
                name,
                format!("Ctrl+{level}"),
                false,
                None,
                Some(current == Some(u64::from(level))),
                true,
                invoke,
            ));
        }
        rows
    }
    fn block(self: &Rc<Self>, request: RichEditorBlockMenu) -> View {
        use RichBlockAction::*;
        // A grip selects the paragraph node, so the list style lives on
        // the nearest enclosing list. Nested lists need the innermost one.
        let state = self.doc.gate.session().state();
        let from = state.selection().resolved_from();
        let current = state
            .doc()
            .node_at(request.pos as usize)
            .and_then(|node| block_kind(node.ty().name()))
            .or_else(|| {
                (1..=from.depth)
                    .rev()
                    .find_map(|depth| block_kind(from.node(depth).ty().name()))
            });
        let mut rows = surface();
        for (icon, label, kind) in [
            ("list-ordered", "block.numberedList", Ordered),
            ("list-unordered", "block.bulletedList", Bullet),
            ("task-checkbox", "block.taskList", Todo),
            ("quote", "block.quote", Quote),
            ("code-block", "block.codeBlock", Code),
        ] {
            if kind == Quote {
                rows = rows.child(separator());
            }
            let menu = self.clone();
            let action = if request.insert_only {
                use crate::rich_owner::SlashKind;
                AddBelow(match kind {
                    Ordered => SlashKind::Ordered,
                    Bullet => SlashKind::Bullet,
                    Todo => SlashKind::Todo,
                    Quote => SlashKind::Quote,
                    _ => SlashKind::Code,
                })
            } else {
                kind
            };
            rows = rows.child(row(
                shell_glyph(icon, 16.),
                crate::i18n::text(label).into(),
                String::new(),
                !self.doc.gate.can_block_action(&request, action),
                None,
                (!request.insert_only).then_some(current == Some(kind)),
                true,
                move || {
                    if menu.valid()
                        && let Err(error) = menu.doc.gate.run_block_action(&request, action)
                    {
                        menu.shell.notice.set(error);
                    }
                },
            ));
        }
        rows = rows.child(separator());
        for i in [14, 15] {
            let (label, action) = FORMAT_ACTIONS[i];
            let id = action.command_id().unwrap();
            let menu = self.clone();
            rows = rows.child(row(
                shell_glyph(
                    if i == 14 {
                        "move-line-up"
                    } else {
                        "move-line-down"
                    },
                    16.,
                ),
                crate::i18n::text(label).into(),
                self.shortcut(Some(id)),
                format_unavailable(&self.shell, &self.doc, id).is_some(),
                None,
                None,
                true,
                move || {
                    if menu.valid() && format_unavailable(&menu.shell, &menu.doc, id).is_none() {
                        menu.shell.format_action(&menu.doc, action);
                    }
                },
            ));
        }
        rows
    }
}
fn block_kind(name: &str) -> Option<RichBlockAction> {
    use RichBlockAction::*;
    match name {
        "orderedList" => Some(Ordered),
        "bulletList" => Some(Bullet),
        "taskList" => Some(Todo),
        "blockquote" => Some(Quote),
        "codeBlock" => Some(Code),
        _ => None,
    }
}

fn surface() -> View {
    view().w_full().p(px(6.)).gap(px(2.))
}
fn separator() -> impl IntoElement {
    nsh_base::menu_separator().h(px(1.)).my(px(3.)).bg(divider)
}
#[allow(clippy::too_many_arguments)]
fn row(
    icon: Svg,
    name: String,
    key: String,
    disabled: bool,
    reason: Option<String>,
    checked: Option<bool>,
    close: bool,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    nsh_base::menu_item()
        .accessibility_label(name.clone())
        .disabled(disabled)
        .close_on_select(close)
        .checked(checked)
        .rounded(px(6.))
        .app_class(Some(SharedString::from(format!(
            "{CONTROL_STATES} checked:bg-(--selected-bg) checked:text-(--iris)"
        ))))
        .child(
            view()
                .flex_row()
                .w_full()
                .items_center()
                .px(px(6.))
                .gap(px(6.))
                .min_h(px(28.))
                .text_size(px(12.))
                .child(view().w(px(16.)).flex_shrink_0().child(icon))
                .child(text(name).flex_1().min_w(px(0.)))
                .child(reason.map(|why| {
                    text(why)
                        .text_size(px(10.))
                        .text_color(secondary_foreground)
                        .flex_1()
                }))
                .child((checked == Some(true)).then(|| shell_glyph("check-confirm", 13.)))
                .child(
                    text(key)
                        .text_size(px(11.))
                        .text_color(secondary_foreground)
                        .flex_shrink_0(),
                ),
        )
        .on_select(move |_: &()| run())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Core, MountItem, NodeId, Size,
        element::{Environment, Os, Root},
    };
    use std::collections::HashMap;

    #[component]
    fn ParagraphFixture() -> impl IntoElement {
        let shell = Shell::new();
        let doc = shell.add_with_mode(
            crate::editor_owner::NativeView::fixture("### 小节\n"),
            Some(r"C:\texzi-test\paragraph-menu.md".into()),
            Some(true),
        );
        let menu = Rc::new(Menu {
            shell,
            doc,
            second: false,
            page: signal(Some(Page::Paragraph)),
            request: signal(None),
            target: RefCell::new(None),
        });
        nsh_base::menu()
            .open(|| Some(true))
            .trigger(view())
            .child(dynamic(move || Some(menu.paragraph())))
    }

    #[test]
    fn every_heading_level_keeps_its_ink_in_the_paragraph_menu() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let size = Size::new(px(600.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.mount_root(
            &Root::new::<ParagraphFixture>(|| ()).tokens(crate::origami::initial_tokens()),
        );
        let mut labels: HashMap<NodeId, String> = HashMap::new();
        let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
        let mut icons: Vec<(NodeId, String)> = Vec::new();
        for _ in 0..8 {
            core.run_component_tasks();
            for item in core.commit().into_iter().flat_map(|batch| batch.items) {
                match item {
                    MountItem::ViewProps { id, props } => {
                        if let Some(label) = props.accessibility.label {
                            labels.insert(id, label.to_string());
                        }
                    }
                    MountItem::Insert { parent, child, .. } => {
                        parents.insert(child, parent);
                    }
                    MountItem::Canvas { id, drawing } => {
                        icons.retain(|(old, _)| *old != id);
                        icons.push((id, format!("{drawing:?}")));
                    }
                    _ => {}
                }
            }
        }
        let tokens = crate::origami::initial_tokens();
        for level in 1..=6 {
            let name = crate::i18n::format("block.heading", &[("level", &level)]);
            let row = *labels.iter().find(|(_, label)| **label == name).unwrap().0;
            let drawn: Vec<_> = icons
                .iter()
                .filter(|(id, _)| {
                    std::iter::successors(Some(*id), |id| parents.get(id).copied())
                        .any(|id| id == row)
                })
                .collect();
            // The current level also has its check, and still its own icon.
            assert_eq!(drawn.len(), if level == 3 { 2 } else { 1 }, "H{level}");
            let ink = tokens.color(&format!("outline-h{level}")).unwrap().light;
            let ink = format!("{:?}", nsh_core::Color::from(ink));
            let tinted = drawn.iter().filter(|(_, art)| art.contains(&ink)).count();
            assert_eq!(tinted, 1, "H{level} {ink}");
        }
    }
}
