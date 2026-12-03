//! The former Edit menu's commands, scoped to the active workbench editor.
use super::*;
use crate::native_menu::{TOOLBOX_GROUPS, displayed_key, role};

impl Shell {
    pub(super) fn toggle_toolbox(self: &Rc<Self>) {
        if self.zen.get() || self.escape_blocked() {
            return;
        }
        if self.toolbox_visible() {
            self.dismiss_toolbox();
            return;
        }
        self.show_documents();
        self.zen_exit.reset();
        self.find_panel.close();
        self.cancel_quick(false);
        self.panel.set(String::new());
        self.drawer().set(false);
        self.toolbox_open.set(true);
    }

    pub(super) fn dismiss_toolbox(self: &Rc<Self>) {
        self.toolbox_open.set(false);
        self.restore_editor_focus();
    }

    fn toolbox_blocked(&self, id: &str) -> Option<String> {
        let Some(doc) = self.current() else {
            return Some("没有活动文档".into());
        };
        if self.modal.get() || self.panel_composing() {
            return Some("请先完成当前操作".into());
        }
        if let Some(reason) = self.blocked(id) {
            return Some(reason);
        }
        if doc
            .large
            .as_ref()
            .is_some_and(|page| !page.has_visible_preview())
        {
            return Some("请先打开可阅读的当前页".into());
        }
        // The source editor deliberately copies or cuts the line at a caret.
        // Rich text's existing clipboard actions require an actual selection.
        if doc.displayed_rich() && matches!(id, "texzi.edit.cut" | "texzi.edit.copy") {
            let _ = doc.gate.selection_view().has_selection();
            if doc.gate.session().state().selection().empty() {
                return Some("请先在正文选择文字".into());
            }
        }
        None
    }

    fn run_toolbox(self: &Rc<Self>, id: &'static str) {
        if !self.toolbox_visible() || self.toolbox_blocked(id).is_some() {
            return;
        }
        let doc = self
            .current()
            .expect("enabled toolbox command has a document");
        let second = self.second_active.get();
        let rich = doc.displayed_rich();
        if self.compact_menu() {
            self.toolbox_open.set(false);
        }
        if matches!(id, "texzi.edit.undo" | "texzi.edit.redo") {
            // Use the existing document history command even when the native
            // key receiver has not regained focus after a semantic press.
            self.run(id);
            self.focus_active_page();
            return;
        }
        let Some(role) = role(id) else {
            // The Find/Replace editor owns its own initial focus.
            self.run(id);
            return;
        };
        self.focus_active_page();
        let shell = Rc::downgrade(self);
        self.owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                let Some(shell) = shell.upgrade() else { return };
                if shell.second_active.get() != second
                    || doc.displayed_rich() != rich
                    || shell
                        .current()
                        .is_none_or(|current| !Rc::ptr_eq(&current, &doc))
                    || shell.toolbox_blocked(id).is_some()
                {
                    return;
                }
                let (Some(host), Some(editor)) = (shell.draft_dialog_host.node(), doc.body.node())
                else {
                    return;
                };
                let _ = run_on_main_thread(move || {
                    if let Some(target) =
                        nsh_platform_windows::focused_text_menu_target_in(host, editor)
                    {
                        nsh_platform_windows::finish_text_menu(target, Some(role));
                    }
                })
                .await;
            })
        });
    }
}

pub(super) fn panel(shell: Rc<Shell>) -> AnyElement {
    let registry = crate::native_menu::commands();
    let focused = signal(None::<usize>);
    let rows: Rc<Vec<_>> = Rc::new(
        TOOLBOX_GROUPS
            .iter()
            .flat_map(|(_, commands)| commands.iter())
            .map(|&id| (id, element_ref()))
            .collect(),
    );
    let focus_shell = shell.clone();
    let focus_rows = rows.clone();
    spawn(async move {
        let _ = next_frame().await;
        if focus_shell.toolbox_visible()
            && focus_shell.panel.get_untracked().is_empty()
            && let Some((_, node)) = focus_rows
                .iter()
                .find(|(id, _)| focus_shell.toolbox_blocked(id).is_none())
        {
            node.focus();
        }
    });
    let keys_shell = shell.clone();
    let keys_rows = rows.clone();
    effect(move || {
        let Some(index) = focused.get() else { return };
        for (key, step) in [("down", 1), ("up", keys_rows.len() - 1)] {
            let shell = keys_shell.clone();
            let rows = keys_rows.clone();
            on_key_with(
                key,
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    ..Default::default()
                },
                move |_| {
                    let len = rows.len();
                    if let Some((_, node)) = (1..len)
                        .map(|distance| &rows[(index + distance * step) % len])
                        .find(|(id, _)| shell.toolbox_blocked(id).is_none())
                    {
                        node.focus();
                    }
                },
            );
        }
        let shell = keys_shell.clone();
        on_key_with(
            "escape",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                ..Default::default()
            },
            move |_| {
                if !shell.escape_blocked() {
                    shell.dismiss_toolbox();
                }
            },
        );
    });

    let caption = shell.clone();
    let mut row_index = 0;
    nsh_core::element::scroll()
        .flex_1()
        .min_h(px(0.0))
        .child(
            view()
                .px(px(8.0))
                .pb(px(8.0))
                .gap(px(8.0))
                .role(AccessibilityRole::Group)
                .label("文字工具箱")
                .child(
                    text(move || {
                        caption.current().map_or_else(
                            || "当前无活动文档".into(),
                            |doc| {
                                let group = if caption.second_active.get() { 2 } else { 1 };
                                let view = if !doc.editable_body_ready() {
                                    "只读"
                                } else if doc.displayed_rich() {
                                    "富文本"
                                } else {
                                    "源码"
                                };
                                format!("作用于：组 {group} · {}（{view}）", doc.name())
                            },
                        )
                    })
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(|| color("paper-subtle"))
                    .text_size(px(font_size("meta"))),
                )
                .children(TOOLBOX_GROUPS.iter().map(|(label, ids)| {
                    view()
                        .gap(px(2.0))
                        .child(
                            text(*label)
                                .px(px(6.0))
                                .text_color(secondary_foreground)
                                .text_size(px(font_size("meta"))),
                        )
                        .children(ids.iter().map(|&id| {
                            let index = row_index;
                            row_index += 1;
                            let node = rows[index].1;
                            node.on_focus_in(move || focused.set(Some(index)));
                            node.on_focus_out(move || {
                                if focused.get_untracked() == Some(index) {
                                    focused.set(None);
                                }
                            });
                            let command = registry
                                .iter()
                                .find(|c| c.id == id)
                                .expect("toolbox registry");
                            let enabled = shell.clone();
                            let hint = shell.clone();
                            let run = shell.clone();
                            nsh_base::button()
                                .element_ref(&node)
                                .w_full()
                                .h(px(28.0))
                                .px(px(6.0))
                                .rounded(px(6.0))
                                .flex_row()
                                .gap(px(4.0))
                                .items_center()
                                .justify_between()
                                .app_class(CONTROL_STATES)
                                .accessibility_label(command.name.clone())
                                .accessibility_hint(move || {
                                    hint.toolbox_blocked(id).map(SharedString::from)
                                })
                                .disabled(move || enabled.toolbox_blocked(id).is_some())
                                .child(text(command.name.clone()).text_size(px(font_size("label"))))
                                .child(displayed_key(command).map(|key| {
                                    text(key.to_owned())
                                        .flex_shrink_0()
                                        .text_color(secondary_foreground)
                                        .text_size(px(font_size("meta")))
                                }))
                                .on_press(move |_: &()| run.run_toolbox(id))
                        }))
                })),
        )
        .into_element()
}
