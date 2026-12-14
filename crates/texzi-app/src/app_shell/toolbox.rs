//! The former Edit menu's commands, scoped to the active workbench editor.
use super::*;
use crate::native_menu::{TOOLBOX_GROUPS, displayed_key, role};
use crate::origami_icons::glyph;
use crate::table_controls::{ActiveTableCell, TableAction, active_table_cell};
use nsh_base::rich_editor::{tables::find_table, view::RichEditorApi};

#[cfg(test)]
mod code_scroll_tests;
mod header;
#[cfg(test)]
mod tests;

pub(super) use header::sidebar_header;

const TOOLBOX_CONTROL_STATES: &str = "hover:bg-accent hover:text-accent-foreground active:bg-sidebar-accent active:text-sidebar-accent-foreground disabled:text-(--control-disabled) focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-ring";

const FULL_WIDTH: f32 = 220.0;
const LABEL_WIDTH: f32 = 164.0;
const HYSTERESIS: f32 = 4.0;
const TILE: f32 = 32.0;
const COLUMN_GAP: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolboxTier {
    Full,
    Labels,
    Tiles,
}

impl ToolboxTier {
    fn measure(width: f32, previous: Option<Self>) -> Self {
        // Do not hold a tier when its rows no longer fit. Re-enter a wider
        // tier only after another 4 DIP become available.
        let full = FULL_WIDTH
            + if matches!(previous, Some(Self::Labels | Self::Tiles)) {
                HYSTERESIS
            } else {
                0.0
            };
        let labels = LABEL_WIDTH
            + if previous == Some(Self::Tiles) {
                HYSTERESIS
            } else {
                0.0
            };
        if width >= full {
            Self::Full
        } else if width >= labels {
            Self::Labels
        } else {
            Self::Tiles
        }
    }
}

fn command_icon(id: &str) -> &'static str {
    match id {
        "texzi.edit.undo" => "undo",
        "texzi.edit.redo" => "redo",
        "texzi.edit.cut" => "cut",
        "texzi.edit.copy" => "copy",
        "texzi.edit.paste" => "paste",
        "texzi.edit.selectAll" => "select-all",
        "texzi.find.open" => "search",
        _ => unreachable!("toolbox command {id} has no icon"),
    }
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
            return Some(crate::i18n::text("shell.noActiveDocument").into());
        };
        if self.modal.get() || self.panel_composing() {
            return Some(crate::i18n::text("toolbox.completeTheCurrentActionFirst").into());
        }
        if let Some(reason) = self.blocked(id) {
            return Some(reason);
        }
        if doc
            .large
            .as_ref()
            .is_some_and(|page| !page.has_visible_preview())
        {
            return Some(crate::i18n::text("toolbox.openAReadablePageFirst").into());
        }
        // The source editor deliberately copies or cuts the line at a caret.
        // Rich text's existing clipboard actions require an actual selection.
        if doc.displayed_rich() && matches!(id, "texzi.edit.cut" | "texzi.edit.copy") {
            let _ = doc.gate.selection_view().has_selection();
            if doc.gate.session().state().selection().empty() {
                return Some(crate::i18n::text("toolbox.selectTextInTheEditorFirst").into());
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
    let registry = shell.settings.app_shortcuts().commands();
    let focused = signal(None::<usize>);
    let measurement = Cell::new(None::<ToolboxTier>);
    let tier = signal(ToolboxTier::Full);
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
                .w_full()
                .px(px(8.0))
                .pb(px(8.0))
                .gap(px(8.0))
                .role(AccessibilityRole::Group)
                .label(crate::i18n::text("titlemenu.textToolbox"))
                .on_layout(move |bounds: &Bounds<Points>| {
                    let measured = ToolboxTier::measure(bounds.size.width.0, measurement.get());
                    if measurement.get() != Some(measured) {
                        measurement.set(Some(measured));
                        tier.set(measured);
                    }
                })
                .child(
                    text(move || {
                        caption.current().map_or_else(
                            || crate::i18n::text("toolbox.noActiveDocument").into(),
                            |doc| {
                                let group = if caption.second_active.get() { 2 } else { 1 };
                                let view = if !doc.editable_body_ready() {
                                    crate::i18n::text("toolbox.readOnly")
                                } else if doc.displayed_rich() {
                                    crate::i18n::text("shell.richText")
                                } else {
                                    crate::i18n::text("toolbox.source")
                                };
                                crate::i18n::format(
                                    "toolbox.scope",
                                    &[("group", &group), ("doc", &doc.name()), ("view", &view)],
                                )
                            },
                        )
                    })
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(|| color("paper-subtle"))
                    .text_size(px(font_size("meta"))),
                )
                .children(
                    TOOLBOX_GROUPS
                        .iter()
                        .zip([
                            crate::i18n::text("toolbox.edit"),
                            crate::i18n::text("toolbox.clipboard"),
                            crate::i18n::text("toolbox.find"),
                        ])
                        .map(|((label, ids), short)| {
                            let two_columns = ids.len() == 4;
                            toolbox_group(
                                match *label {
                                    "撤销与重做" => crate::i18n::text("toolbox.undoRedo"),
                                    "剪贴板与选区" => {
                                        crate::i18n::text("toolbox.clipboardSelection")
                                    }
                                    "文内查找替换" => {
                                        crate::i18n::text("toolbox.findReplace")
                                    }
                                    _ => *label,
                                },
                                short,
                                tier,
                            )
                            .child(
                                toolbox_grid(tier, two_columns).children(ids.iter().map(|&id| {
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
                                    let hint = shell.clone();
                                    let run = shell.clone();
                                    let blocked = computed(move || {
                                        hint.toolbox_blocked(id).map(SharedString::from)
                                    });
                                    let key = displayed_key(command);
                                    let accelerator = toolbox_accelerator(node, key.map(Arc::from));
                                    toolbox_button(
                                        command.name.clone(),
                                        command_icon(id),
                                        key,
                                        tier,
                                        blocked,
                                    )
                                    .element_ref(&node)
                                    .on_layout(accelerator)
                                    .disabled(move || blocked.get().is_some())
                                    .on_press(move |_: &()| run.run_toolbox(id))
                                })),
                            )
                        }),
                )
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
                    let blocked = computed(move || {
                        let Some(doc) = writable.as_ref() else {
                            return Some(SharedString::from(crate::i18n::text(
                                "shell.noActiveDocument",
                            )));
                        };
                        if !table_editable(&enabled, doc) {
                            return Some(SharedString::from(crate::i18n::text(
                                "toolbox.theCurrentTextCannotBeBeEdited",
                            )));
                        }
                        current_cell(doc).is_some().then(|| {
                            SharedString::from(crate::i18n::text(
                                "toolbox.exitTheCurrentTableFirst",
                            ))
                        })
                    });
                    toolbox_group(
                        crate::i18n::text("toolbox.insertIntoDocument"),
                        crate::i18n::text("toolbox.insert"),
                        tier,
                    )
                    .element_ref(&focus)
                    .child(
                        toolbox_grid(tier, false).child(
                            toolbox_button(
                                crate::i18n::text("toolbox.insert33Table"),
                                "table-grid",
                                None,
                                tier,
                                blocked,
                            )
                            .disabled(move || blocked.get().is_some())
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
                        ),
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
                        tier,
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

fn toolbox_group(
    label: impl Into<SharedString>,
    short: impl Into<SharedString>,
    tier: Signal<ToolboxTier>,
) -> View {
    let label = label.into();
    let short = short.into();
    view()
        .role(AccessibilityRole::Group)
        .label(label.clone())
        .gap(px(4.0))
        .child(
            text(move || {
                if tier.get() == ToolboxTier::Tiles {
                    short.clone()
                } else {
                    label.clone()
                }
            })
            .accessible(false)
            .px(px(6.0))
            .text_color(secondary_foreground)
            .text_size(px(font_size("meta"))),
        )
}

fn toolbox_grid(tier: Signal<ToolboxTier>, two_columns: bool) -> View {
    view()
        .grid()
        .gap(px(COLUMN_GAP))
        .self_center()
        .w(move || -> Length {
            if tier.get() == ToolboxTier::Tiles {
                px(2.0 * TILE + COLUMN_GAP).into()
            } else {
                relative(1.0).into()
            }
        })
        .grid_template_columns(move || {
            SharedString::from(if tier.get() == ToolboxTier::Tiles {
                "repeat(2, 32px)"
            } else if two_columns {
                "repeat(2, minmax(0, 1fr))"
            } else {
                "minmax(0, 1fr)"
            })
        })
}

fn toolbox_accelerator(reference: ElementRef, key: Option<Arc<str>>) -> impl Fn(&Bounds<Points>) {
    let submitted = Rc::new(Cell::new(None));
    move |_: &Bounds<Points>| {
        let Some(node) = reference.node() else { return };
        if submitted.replace(Some(node)) == Some(node) {
            return;
        }
        let key = key.clone();
        let submitted = submitted.clone();
        spawn(async move {
            if !matches!(
                run_on_main_thread(move || {
                    nsh_platform_windows::set_node_accelerator_key(node, key)
                })
                .await,
                Ok(true)
            ) && submitted.get() == Some(node)
            {
                submitted.set(None);
            }
        });
    }
}

fn toolbox_button(
    label: impl Into<SharedString>,
    icon: &'static str,
    key: Option<&str>,
    tier: Signal<ToolboxTier>,
    blocked: Memo<Option<SharedString>>,
) -> nsh_base::ButtonElement {
    let label = label.into();
    let button_label = label.clone();
    let key = key.map(|key| SharedString::from(key.to_owned()));
    let hint = key.as_ref().map_or_else(
        || label.clone(),
        |key| SharedString::from(format!("{label} ({key})")),
    );
    let accessible_key = key.clone();
    nsh_base::button()
        .w_full()
        .h(px(TILE))
        .px(move || match tier.get() {
            ToolboxTier::Full => px(4.0),
            ToolboxTier::Labels => px(2.0),
            ToolboxTier::Tiles => px(0.0),
        })
        .rounded(px(5.0))
        .flex_row()
        .gap(px(3.0))
        .items_center()
        .app_class(TOOLBOX_CONTROL_STATES)
        .accessibility_label(label)
        .accessibility_hint(move || match (blocked.get(), accessible_key.as_ref()) {
            (Some(reason), Some(key)) => Some(SharedString::from(format!("{key} · {reason}"))),
            (reason, None) => reason,
            (None, Some(key)) => Some(key.clone()),
        })
        .child(
            view()
                .min_w(px(0.0))
                .flex_1()
                .flex_row()
                // The tooltip lives on this view. In icon-only mode its hit
                // box fills the tile, with the original padding inside it.
                .style_when(
                    move || tier.get() == ToolboxTier::Tiles,
                    |style| style.h_full().px(px(4.0)),
                )
                .gap(move || {
                    px(if tier.get() == ToolboxTier::Labels {
                        2.0
                    } else {
                        4.0
                    })
                })
                .items_center()
                .justify_center()
                .tooltip(
                    nsh_base::tooltip()
                        .disabled(move || tier.get() != ToolboxTier::Tiles)
                        .child(
                            view()
                                .max_w(px(240.0))
                                .px(px(8.0))
                                .py(px(6.0))
                                .gap(px(3.0))
                                .child(local_glass_surface(px(8.0)))
                                .child(text(hint))
                                .child(dynamic(move || {
                                    blocked
                                        .get()
                                        .map(|reason| text(reason).text_color(secondary_foreground))
                                })),
                        ),
                )
                .child(glyph(icon, 14.0))
                .child(when(
                    move || tier.get() != ToolboxTier::Tiles,
                    move || {
                        text(button_label.clone())
                            .accessible(false)
                            .number_of_lines(1)
                            .text_overflow(EllipsizeMode::Tail)
                            .text_size(px(font_size("label")))
                    },
                )),
        )
        .child(key.map(|key| {
            when(
                move || tier.get() == ToolboxTier::Full,
                move || {
                    text(key.clone())
                        .accessible(false)
                        .flex_shrink_0()
                        .number_of_lines(1)
                        .text_color(secondary_foreground)
                        .text_size(px(10.0))
                },
            )
        }))
}

const TABLE_ROWS: [(&str, &str, TableAction); 3] = [
    (
        "table.rowBefore",
        "row-insert-above",
        TableAction::RowBefore,
    ),
    ("table.rowAfter", "row-insert-below", TableAction::RowAfter),
    ("table.deleteRow", "row-delete", TableAction::DeleteRow),
];
const TABLE_COLUMNS: [(&str, &str, TableAction); 3] = [
    (
        "table.columnBefore",
        "col-insert-left",
        TableAction::ColumnBefore,
    ),
    (
        "table.columnAfter",
        "col-insert-right",
        TableAction::ColumnAfter,
    ),
    (
        "table.deleteColumn",
        "col-delete",
        TableAction::DeleteColumn,
    ),
];

fn last_dimension(action: TableAction, cell: ActiveTableCell) -> Option<&'static str> {
    match action {
        TableAction::DeleteRow if cell.rows == 1 && cell.nested => Some(crate::i18n::text(
            "toolbox.nestedTablesRequireAtLeastOneRow",
        )),
        TableAction::DeleteColumn if cell.columns == 1 && cell.nested => Some(crate::i18n::text(
            "toolbox.nestedTablesRequireAtLeastOneColumn",
        )),
        TableAction::DeleteRow if cell.rows == 1 => {
            Some(crate::i18n::text("toolbox.oneRowLeftDeleteTheMoreActions"))
        }
        TableAction::DeleteColumn if cell.columns == 1 => Some(crate::i18n::text(
            "toolbox.oneColumnLeftDeleteTheMoreActions",
        )),
        _ => None,
    }
}

fn applicable_table_controls(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    active: ActiveTableCell,
    tier: Signal<ToolboxTier>,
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
        .unwrap_or_else(|| Err(crate::i18n::text("toolbox.tableContentsAreStillSyncing").into()));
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
    let action_button = |(name, icon, action): (&'static str, &'static str, TableAction)| {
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
                (needs_all_rows && source == Ok(false)).then(|| {
                    crate::i18n::text("toolbox.thisActionMightLoseOmittedCells").to_owned()
                })
            });
        let blocked = hint.is_some();
        let enabled = ready.clone();
        let pressed = ready.clone();
        let shell = shell.clone();
        let writable = doc.clone();
        let doc = doc.clone();
        let reason = computed(move || {
            hint.as_ref()
                .cloned()
                .or_else(|| {
                    (writable.displayed_rich()
                        && (!writable.editable_body_ready()
                            || !writable.gate.session().is_editable()))
                    .then(|| crate::i18n::text("toolbox.thisDocumentIsReadOnly").to_owned())
                })
                .or_else(|| {
                    writable.gate.busy().then(|| {
                        crate::i18n::text("draftclose.finishOrCancelCompositionFirst").to_owned()
                    })
                })
                .map(SharedString::from)
        });
        toolbox_button(crate::i18n::text(name), icon, None, tier, reason)
            .disabled(move || blocked || !enabled())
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
    let group = |name, [before, after, delete]: [(&'static str, &'static str, TableAction); 3]| {
        toolbox_group(name, name, tier).child(
            toolbox_grid(tier, true)
                .child(action_button(before))
                .child(action_button(after))
                .child(action_button(delete).col_span(move || -> u16 {
                    if tier.get() == ToolboxTier::Tiles {
                        1
                    } else {
                        2
                    }
                })),
        )
    };
    let ready_for_more = ready.clone();
    let controls = doc.controls.table.clone();
    let focus = doc.auto_save.control_focus(move || controls.is_open());
    toolbox_group(
        crate::i18n::format(
            "toolbox.tableAt",
            &[("row", &(active.row + 1)), ("column", &(active.column + 1))],
        ),
        crate::i18n::format(
            "toolbox.shortAt",
            &[("row", &(active.row + 1)), ("column", &(active.column + 1))],
        ),
        tier,
    )
    .element_ref(&focus)
    .child(group(crate::i18n::text("toolbox.rows"), TABLE_ROWS))
    .child(group(crate::i18n::text("toolbox.columns"), TABLE_COLUMNS))
    .child((!active.nested).then(|| {
        let more_reason = ready.clone();
        let reason = computed(move || {
            (!more_reason()).then(|| crate::i18n::text("toolbox.tableActionsUnavailable").into())
        });
        toolbox_grid(tier, false).child(
            toolbox_button(
                crate::i18n::text("toolbox.moreTableActions"),
                "context-menu",
                None,
                tier,
                reason,
            )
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
            }),
        )
    }))
}
