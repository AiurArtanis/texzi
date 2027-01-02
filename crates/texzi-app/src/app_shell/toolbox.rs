//! The former Edit menu's commands, scoped to the active workbench editor.
use super::*;
use crate::native_menu::{displayed_key, role};
use crate::origami_icons::glyph;
use crate::table_controls::{ActiveTableCell, TableAction, active_table_cell};
use nsh_base::rich_editor::{tables::find_table, view::RichEditorApi};

#[cfg(test)]
mod code_scroll_tests;
mod commands;
mod header;
#[cfg(test)]
mod tests;

use commands::{BASE_SECTION, Commands, Rows};
pub(super) use header::sidebar_header;

const TOOLBOX_CONTROL_STATES: &str = "border border-(--seam) hover:border-(--seam-strong) active:border-(--iris-border) disabled:border-(--seam) hover:bg-accent hover:text-accent-foreground active:bg-sidebar-accent active:text-sidebar-accent-foreground disabled:text-(--control-disabled) focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-ring";

const LIST_ROW_STATES: &str = "border border-transparent hover:border-(--seam) active:border-(--iris-border) hover:bg-accent hover:text-accent-foreground active:bg-sidebar-accent active:text-sidebar-accent-foreground focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-ring";

const FULL_WIDTH: f32 = 220.0;
const LABEL_WIDTH: f32 = 164.0;
const HYSTERESIS: f32 = 4.0;
const TILE: f32 = 34.0;
const BUTTON: f32 = 32.0;
const COLUMN_GAP: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolboxTier {
    Full,
    Labels,
    Tiles,
}

impl ToolboxTier {
    /// The held tier gives way 4 DIP below its limit and a wider one takes
    /// over 4 DIP above it, so a drag along a limit does not flicker.
    fn measure(width: f32, previous: Option<Self>) -> Self {
        let limit = |limit: f32, wide: &[Self]| match previous {
            None => limit,
            Some(tier) if wide.contains(&tier) => limit - HYSTERESIS,
            Some(_) => limit + HYSTERESIS,
        };
        if width >= limit(FULL_WIDTH, &[Self::Full]) {
            Self::Full
        } else if width >= limit(LABEL_WIDTH, &[Self::Full, Self::Labels]) {
            Self::Labels
        } else {
            Self::Tiles
        }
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
        // The native paste role would keep the clipboard's formatting.
        let plain = rich && id == text_tools::PASTE_PLAIN;
        let Some(role) = role(id).filter(|_| !plain) else {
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
    let measurement = Cell::new(None::<ToolboxTier>);
    let tier = signal(ToolboxTier::Full);
    let rows = Rows::new();
    let commands = Commands::new(shell.clone(), rows.clone(), tier);
    let (focus_shell, focus_rows) = (shell.clone(), rows.clone());
    spawn(async move {
        let _ = next_frame().await;
        if focus_shell.toolbox_visible() && focus_shell.panel.get_untracked().is_empty() {
            focus_rows.focus_first();
        }
    });
    install_keys(&commands);
    let recorder = shell.settings_view.clone();
    cleanup(move || {
        if recorder.recording_at().is_some() {
            recorder.cancel_recording();
        }
    });

    let filter = commands.filter;
    let searching = computed(move || filter.with(|query| !query.trim().is_empty()));
    let results = commands.clone();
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
                    form_input()
                        .w_full()
                        .label(crate::i18n::text("toolbox.filter"))
                        .placeholder(crate::i18n::text("toolbox.filter"))
                        .value(move || filter.get())
                        .on_change(move |value: &str| filter.set(value.into())),
                )
                .child(scope_caption(shell))
                .child(
                    when(move || searching.get(), move || results.results())
                        .otherwise(move || sections(&commands)),
                ),
        )
        .into_element()
}

fn install_keys(commands: &Commands) {
    let commands = commands.clone();
    let focused = commands.rows.focused;
    effect(move || {
        let Some(slot) = focused.get() else { return };
        let options = || KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        };
        for (key, down) in [("down", true), ("up", false)] {
            let rows = commands.rows.clone();
            on_key_with(key, options(), move |_| rows.step(slot, down));
            let moving = commands.clone();
            on_key_with(
                &format!("shift+alt+{key}"),
                KeyOptions {
                    over_focused: true,
                    ..options()
                },
                move |_| moving.move_focused(slot, down),
            );
        }
        let shell = commands.shell.clone();
        on_key_with("escape", options(), move |_| {
            if !shell.escape_blocked() {
                shell.dismiss_toolbox();
            }
        });
    });
}

fn scope_caption(shell: Rc<Shell>) -> impl IntoElement {
    text(move || {
        shell.current().map_or_else(
            || crate::i18n::text("toolbox.noActiveDocument").into(),
            |doc| {
                let group = if shell.second_active.get() { 2 } else { 1 };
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
    .text_size(px(font_size("meta")))
}

fn sections(commands: &Commands) -> View {
    let tier = commands.tier;
    let base = commands.clone();
    let table = commands.shell.clone();
    let insert = commands.shell.clone();
    view()
        .gap(px(8.0))
        .child(dynamic(move || {
            let registry = base.shell.settings.app_shortcuts().commands();
            let (history, clipboard) = crate::toolbox_catalog::BASE.split_at(2);
            let group = |title, short, ids: &'static [(&'static str, &'static str)], first: u16| {
                toolbox_group(crate::i18n::text(title), crate::i18n::text(short), tier).child(
                    toolbox_grid(tier, true).children(ids.iter().zip(first..).map(
                        |(&(id, icon), index)| {
                            base.base(id, icon, (BASE_SECTION, index), &registry)
                        },
                    )),
                )
            };
            view()
                .gap(px(8.0))
                .child(group("toolbox.undoRedo", "toolbox.edit", history, 0))
                .child(group(
                    "toolbox.clipboardSelection",
                    "toolbox.clipboard",
                    clipboard,
                    2,
                ))
        }))
        .child(commands.pinned())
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
        }))
        .child(commands.groups())
        .child(dynamic(move || insert_table(&insert, tier)))
}

fn insert_table(shell: &Rc<Shell>, tier: Signal<ToolboxTier>) -> View {
    let doc = shell.current();
    let focus = doc
        .as_ref()
        .map(|doc| {
            let pending = doc.pending_mode;
            doc.auto_save
                .control_focus(move || pending.get_untracked().is_some())
        })
        .unwrap_or_else(element_ref);
    let writable = doc.clone();
    let enabled = shell.clone();
    let pressed = shell.clone();
    let blocked = computed(move || {
        let reason = |key| Some(SharedString::from(crate::i18n::text(key)));
        let Some(doc) = writable.as_ref() else {
            return reason("shell.noActiveDocument");
        };
        if !table_editable(&enabled, doc) {
            return reason("toolbox.theCurrentTextCannotBeBeEdited");
        }
        current_cell(doc).and_then(|_| reason("toolbox.exitTheCurrentTableFirst"))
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
                "repeat(2, 34px)"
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

/// The heading commands share one icon, told apart by the ink of their level.
#[derive(Clone, Copy)]
enum Art {
    Icon(&'static str),
    Heading(u8),
}

impl Art {
    fn of(tool: &crate::toolbox_catalog::Tool) -> Self {
        crate::toolbox_catalog::heading_level(tool.id).map_or(Self::Icon(tool.icon), Self::Heading)
    }

    fn name(self) -> &'static str {
        match self {
            Self::Icon(name) => name,
            Self::Heading(_) => "heading",
        }
    }

    fn draw(self, size: f32) -> Svg {
        match self {
            Self::Icon(name) => glyph(name, size),
            Self::Heading(level) => crate::origami_icons::heading_glyph(level, size),
        }
    }
}

fn toolbox_button(
    label: impl Into<SharedString>,
    icon: &'static str,
    key: Option<&str>,
    tier: Signal<ToolboxTier>,
    blocked: Memo<Option<SharedString>>,
) -> nsh_base::ButtonElement {
    command_button(label, Art::Icon(icon), key, tier, blocked, false)
}

/// `list` rows line their names up and stay flat until hovered.
fn command_button(
    label: impl Into<SharedString>,
    art: Art,
    key: Option<&str>,
    tier: Signal<ToolboxTier>,
    blocked: Memo<Option<SharedString>>,
    list: bool,
) -> nsh_base::ButtonElement {
    let label = label.into();
    let button_label = label.clone();
    let key = key.map(|key| SharedString::from(key.to_owned()));
    let hint = label.clone();
    let hint_key = key.clone();
    let accessible_key = key.clone();
    nsh_base::button()
        .w_full()
        .h(move || {
            px(if tier.get() == ToolboxTier::Tiles {
                TILE
            } else {
                BUTTON
            })
        })
        .px(move || match tier.get() {
            ToolboxTier::Full => px(4.0),
            ToolboxTier::Labels => px(2.0),
            ToolboxTier::Tiles => px(0.0),
        })
        .rounded(px(5.0))
        .flex_row()
        .gap(px(3.0))
        .items_center()
        .app_class(if list {
            LIST_ROW_STATES
        } else {
            TOOLBOX_CONTROL_STATES
        })
        .accessibility_label(label)
        .child(hints::content(
            hints::Group::Toolbox,
            art.name(),
            move || tier.get() == ToolboxTier::Tiles,
            move || hint.clone(),
            move || hint_key.clone(),
            move || blocked.get(),
        ))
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
                .style_when(
                    move || !list || tier.get() == ToolboxTier::Tiles,
                    |style| style.justify_center(),
                )
                .child(art.draw(14.0))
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
        // One row's source cannot be edited alone yet: `#330` has to provide
        // that transaction. The entry stays and says so. Switching the whole
        // document to plain text is a different command, never a substitute.
        let row_source = toolbox_button(
            crate::i18n::text("toolbox.editRowSource"),
            "source-mode",
            None,
            tier,
            computed(|| Some(crate::i18n::text("toolbox.rowSourceWaits").into())),
        )
        .disabled(true);
        toolbox_grid(tier, false).child(row_source).child(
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
