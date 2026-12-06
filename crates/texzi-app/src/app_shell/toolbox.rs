//! The former Edit menu's commands, scoped to the active workbench editor.
use super::*;
use crate::native_menu::{TOOLBOX_GROUPS, displayed_key, role};
use crate::table_controls::{ActiveTableCell, TableAction, active_table_cell};
use nsh_base::rich_editor::{tables::find_table, view::RichEditorApi};

#[cfg(test)]
mod code_scroll_tests;
#[cfg(test)]
mod tests;

const TOOLBOX_CONTROL_STATES: &str = "hover:bg-accent hover:text-accent-foreground active:bg-sidebar-accent active:text-sidebar-accent-foreground disabled:text-(--control-disabled) focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-ring";

fn command_icon(id: &str) -> Option<&'static str> {
    Some(match id {
        "texzi.edit.undo" => "m9 14-5-5 5-5M4 9h10a5 5 0 0 1 0 10h-2",
        "texzi.edit.redo" => "m15 14 5-5-5-5m5 5H10a5 5 0 0 0 0 10h2",
        "texzi.edit.cut" => {
            "M6 6l12 12M6 18 18 6M6 8a2 2 0 1 0 0-4 2 2 0 0 0 0 4zm0 12a2 2 0 1 0 0-4 2 2 0 0 0 0 4z"
        }
        "texzi.edit.copy" => "M9 9h11v11H9zM15 6V4H4v11h2",
        "texzi.edit.paste" => "M8 5H5v15h14V5h-3M8 4h8v4H8z",
        "texzi.edit.selectAll" => "M8 4H4v4m12-4h4v4m-4 12h4v-4m-12 4H4v-4M8 8h8v8H8z",
        "texzi.find.open" => "M15 15l5 5M17 11a6 6 0 1 1-12 0 6 6 0 0 1 12 0z",
        _ => return None,
    })
}

impl Shell {
    pub(super) fn toggle_toolbox(self: &Rc<Self>) {
        if self.zen.get() || self.escape_blocked() {
            return;
        }
        if self.toolbox_visible() {
            self.dismiss_toolbox();
            return;
        }
        self.show_toolbox();
    }

    fn show_toolbox(&self) {
        self.show_documents();
        self.zen_exit.reset();
        self.find_panel.close();
        self.cancel_quick(false);
        self.panel.set(String::new());
        self.drawer().set(false);
        self.toolbox_open.set(true);
    }

    pub(super) fn open_table_toolbox(self: &Rc<Self>, doc: &Rc<Document>) {
        if self
            .current()
            .is_none_or(|active| !Rc::ptr_eq(&active, doc))
            || self.escape_blocked()
        {
            return;
        }
        if !self.toolbox_visible() {
            self.show_toolbox();
        }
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
    let table = shell.clone();
    let insert = shell.clone();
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
                    let two_columns = *label == "剪贴板与选区";
                    toolbox_group(*label).child(view().when(two_columns, toolbox_grid).children(
                        ids.iter().map(|&id| {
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
                            toolbox_button(
                                command.name.clone(),
                                command_icon(id),
                                displayed_key(command),
                                two_columns,
                            )
                            .element_ref(&node)
                            .accessibility_hint(move || {
                                hint.toolbox_blocked(id).map(SharedString::from)
                            })
                            .disabled(move || enabled.toolbox_blocked(id).is_some())
                            .on_press(move |_: &()| run.run_toolbox(id))
                        }),
                    ))
                }))
                .child(dynamic(move || {
                    let doc = insert.current();
                    let focus = doc
                        .as_ref()
                        .map(|doc| {
                            let pending = doc.pending_mode;
                            doc.auto_save
                                .control_focus(move || pending.get_untracked().is_some())
                        })
                        .unwrap_or_else(element_ref);
                    let writable = doc.clone();
                    let enabled = insert.clone();
                    let pressed = insert.clone();
                    toolbox_group("文档插入").element_ref(&focus).child(
                        toolbox_button("插入 3×3 表格", Some(ADD_ICON), None, false)
                            .disabled(move || {
                                writable.as_ref().is_none_or(|doc| {
                                    !table_editable(&enabled, doc) || current_cell(doc).is_some()
                                })
                            })
                            .on_press(move |_: &()| {
                                let Some(doc) = &doc else { return };
                                if pressed
                                    .current()
                                    .is_some_and(|shown| Rc::ptr_eq(&shown, doc))
                                    && table_editable(&pressed, doc)
                                    && current_cell(doc).is_none()
                                {
                                    report_table(&pressed, doc, doc.gate.insert_toolbox_table());
                                }
                            }),
                    )
                }))
                .child(dynamic(move || {
                    let doc = table.current()?;
                    let second = table.second_active.get();
                    let active = current_cell(&doc)?;
                    Some(applicable_table_controls(
                        table.clone(),
                        doc,
                        second,
                        active,
                    ))
                })),
        )
        .into_element()
}

pub(super) fn current_cell(doc: &Document) -> Option<ActiveTableCell> {
    if !doc.displayed_rich() {
        return None;
    }
    doc.gate.selection_view().track_selection();
    let state = doc
        .rich_reference
        .api::<RichEditorApi>()
        .map_or_else(|| doc.gate.session().state(), |api| api.selection_state());
    // Table commands may resolve a nearby cell for explicit table selections.
    // The toolbox follows the live selection head inside the table itself.
    find_table(state.selection().resolved_head())?;
    active_table_cell(&state)
}

fn table_editable(shell: &Shell, doc: &Document) -> bool {
    doc.displayed_rich()
        && doc.editable_body_ready()
        && doc.gate.session().is_editable()
        && !doc.gate.busy()
        && !doc.controls.open()
        && !shell.modal.get()
        && !shell.handoff_pending.get()
        && !shell.panel_composing()
}

fn report_table(shell: &Rc<Shell>, doc: &Document, result: Result<(), String>) {
    if let Err(error) = result {
        doc.gate.status.set(error.clone());
        shell.notice.set(error);
    }
    if shell.compact_menu() {
        shell.toolbox_open.set(false);
    }
    shell.restore_editor_focus();
}

fn toolbox_group(label: impl Into<SharedString>) -> View {
    let label = label.into();
    view()
        .role(AccessibilityRole::Group)
        .label(label.clone())
        .gap(px(4.0))
        .child(toolbox_label(label))
}

fn toolbox_label(label: impl Into<SharedString>) -> impl IntoElement {
    text(label.into())
        .accessible(false)
        .px(px(6.0))
        .text_color(secondary_foreground)
        .text_size(px(font_size("meta")))
}

fn toolbox_grid(view: View) -> View {
    view.grid()
        .gap(px(6.0))
        .grid_template_columns("repeat(2, minmax(0, 1fr))")
}

fn toolbox_button(
    label: impl Into<SharedString>,
    icon: Option<&'static str>,
    key: Option<&str>,
    two_columns: bool,
) -> nsh_base::ButtonElement {
    let label = label.into();
    nsh_base::button()
        .w_full()
        .h(px(32.0))
        .px(px(4.0))
        .rounded(px(5.0))
        .flex_row()
        .gap(px(3.0))
        .items_center()
        .app_class(TOOLBOX_CONTROL_STATES)
        .accessibility_label(label.clone())
        .child(
            view()
                .min_w(px(0.0))
                .flex_1()
                .flex_row()
                .gap(px(4.0))
                .items_center()
                .justify_center()
                .child(icon.map(|icon| shell_glyph(icon, 13.0)))
                .child(
                    text(label)
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_size(px(font_size("label"))),
                ),
        )
        .child(key.map(|key| {
            view()
                .w(px(if two_columns { 34.0 } else { 70.0 }))
                .flex_shrink_0()
                .items_end()
                .child(
                    text(key.to_owned())
                        .number_of_lines(1)
                        .text_color(secondary_foreground)
                        .text_size(px(10.0)),
                )
        }))
}

const TABLE_ROWS: &[(&str, TableAction)] = &[
    ("前插一行", TableAction::RowBefore),
    ("后插一行", TableAction::RowAfter),
    ("删除当前行", TableAction::DeleteRow),
];
const TABLE_COLUMNS: &[(&str, TableAction)] = &[
    ("前插一列", TableAction::ColumnBefore),
    ("后插一列", TableAction::ColumnAfter),
    ("删除当前列", TableAction::DeleteColumn),
];

fn last_dimension(action: TableAction, cell: ActiveTableCell) -> Option<&'static str> {
    match action {
        TableAction::DeleteRow if cell.rows == 1 && cell.nested => Some("嵌套表格须保留一行。"),
        TableAction::DeleteColumn if cell.columns == 1 && cell.nested => {
            Some("嵌套表格须保留一列。")
        }
        TableAction::DeleteRow if cell.rows == 1 => Some("只有一行。可在更多操作中删除整个表格。"),
        TableAction::DeleteColumn if cell.columns == 1 => {
            Some("只有一列。可在更多操作中删除整个表格。")
        }
        _ => None,
    }
}

fn applicable_table_controls(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    active: ActiveTableCell,
) -> View {
    let source = doc
        .source
        .search_snapshot()
        .ok()
        .and_then(|(snapshot, _)| {
            doc.gate
                .with_visible_projection(snapshot.revision.0, |projection| {
                    projection.table_dimensions_supported(active.anchor.table, active.row)
                })
        })
        .unwrap_or_else(|| Err("表格正文暂未同步。".into()));
    let action_shell = shell.clone();
    let action_doc = doc.clone();
    let ready = move || {
        table_editable(&action_shell, &action_doc)
            && action_shell.second_active.get() == second
            && action_shell
                .current()
                .is_some_and(|shown| Rc::ptr_eq(&shown, &action_doc))
            && current_cell(&action_doc) == Some(active)
    };
    let action_button = |(name, action): (&'static str, TableAction)| {
        let hint = last_dimension(action, active)
            .map(str::to_owned)
            .or_else(|| source.as_ref().err().cloned())
            .or_else(|| {
                let needs_all_rows = matches!(
                    action,
                    TableAction::ColumnBefore
                        | TableAction::ColumnAfter
                        | TableAction::DeleteColumn
                ) || active.row == 0
                    && matches!(action, TableAction::RowBefore | TableAction::DeleteRow);
                (needs_all_rows && source == Ok(false))
                    .then(|| "表格有省略单元格，无法保真完成此操作。".to_owned())
            });
        let blocked = hint.is_some();
        let enabled = ready.clone();
        let pressed = ready.clone();
        let shell = shell.clone();
        let writable = doc.clone();
        let doc = doc.clone();
        toolbox_button(name, None, None, false)
            .disabled(move || blocked || !enabled())
            .accessibility_hint(move || {
                hint.as_ref()
                    .cloned()
                    .or_else(|| {
                        (writable.displayed_rich()
                            && (!writable.editable_body_ready()
                                || !writable.gate.session().is_editable()))
                        .then(|| "当前正文为只读。".to_owned())
                    })
                    .map(SharedString::from)
            })
            .on_press(move |_: &()| {
                if blocked || !pressed() {
                    return;
                }
                let controls = &doc.controls.table;
                let result = controls
                    .begin_at_active()
                    .and_then(|()| controls.apply(action));
                controls.cancel();
                report_table(&shell, &doc, result);
            })
    };
    let group = |name, actions: &[(&'static str, TableAction)]| {
        toolbox_group(name)
            .child(toolbox_grid(view()).children(actions[..2].iter().copied().map(&action_button)))
            .child(action_button(actions[2]))
    };
    let ready_for_more = ready.clone();
    let controls = doc.controls.table.clone();
    let focus = doc.auto_save.control_focus(move || controls.is_open());
    toolbox_group(format!(
        "表格操作 [R{} · C{}]",
        active.row + 1,
        active.column + 1
    ))
    .element_ref(&focus)
    .child(group("行", TABLE_ROWS))
    .child(group("列", TABLE_COLUMNS))
    .child((!active.nested).then(|| {
        toolbox_button("更多表格操作", None, None, false)
            .disabled(move || !ready_for_more())
            .on_press(move |_: &()| {
                if !ready() {
                    return;
                }
                if let Err(error) = doc.controls.table.begin_at_active() {
                    report_table(&shell, &doc, Err(error));
                } else if shell.compact_menu() {
                    shell.toolbox_open.set(false);
                }
            })
    }))
}
