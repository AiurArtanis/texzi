use super::*;
use crate::origami::sticky_toolbar_paint;
use nsh_base::rich_editor::{state::Selection, view::EditorSession};
use nsh_core::{color::rgb, element::tokens};
use std::{cell::RefCell, collections::BTreeMap};

mod menus;
#[cfg(test)]
mod press_tests;

pub(super) const HEIGHT: f32 = 39.0;

type FormatAvailability = BTreeMap<&'static str, Result<(), String>>;

// The toolbar and the native overflow menu share labels, command ids and
// executors. Overflow keeps the complete list for Zen and accessibility.
#[derive(Clone, Copy)]
struct Tool {
    label: &'static str,
    action: FormatAction,
    glyph: &'static str,
}

const fn slot(index: usize, glyph: &'static str) -> Tool {
    let (label, action) = FORMAT_ACTIONS[index];
    Tool {
        label,
        action,
        glyph,
    }
}

const TOOLS: [Tool; 4] = [
    slot(0, "bold"),
    slot(1, "italic"),
    slot(2, "strikethrough"),
    slot(3, "inline-code"),
];
const LINK_GLYPH: &str = "link";
const SECONDARY: [(f32, Tool); 7] = [
    (360.0, slot(4, "heading")),
    (360.0, slot(5, "list-unordered")),
    (360.0, slot(6, LINK_GLYPH)),
    (420.0, slot(7, "image")),
    (420.0, slot(8, "table-grid")),
    (480.0, slot(11, "indent-increase")),
    (480.0, slot(12, "indent-decrease")),
];

impl Tool {
    fn command(self) -> Option<&'static str> {
        match self.action {
            FormatAction::Indent(false) => Some(crate::rich_commands::INDENT_LIST),
            FormatAction::Indent(true) => Some(crate::rich_commands::OUTDENT_LIST),
            other => other.command_id(),
        }
    }
}

pub(super) fn toolbar(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    reveal: mode_switch::Reveal,
) -> impl IntoElement {
    let visible = doc.clone();
    when(
        move || can_show_mode_button(&visible),
        move || {
            let rich = doc.gate.rich_mode;
            let show_tools = signal(false);
            let width = signal(0.0_f32);
            let tools_shell = shell.clone();
            let tools_doc = doc.clone();
            let format_shell = shell.clone();
            let format_doc = doc.clone();
            let paint = computed(sticky_toolbar_paint);
            view()
                .role(AccessibilityRole::Group)
                .label(|| crate::i18n::text("richtoolbar.editingToolbar"))
                .test_id("texzi.rich.sticky-toolbar")
                .bg(move || {
                    if rich.get() {
                        paint.get().paper
                    } else {
                        color("paper")
                    }
                })
                .app_class(move || {
                    Some(SharedString::from(if rich.get() && !paint.get().shadow {
                        "rounded-b-[8px]"
                    } else {
                        "rounded-b-[8px] shadow-sm"
                    }))
                })
                .relative()
                .min_w(px(0.0))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .h(px(HEIGHT))
                .px(px(8.0))
                .on_layout(move |bounds: &Bounds<Points>| {
                    let show = bounds.size.width.0 >= 236.0;
                    let available = [480.0, 420.0, 360.0]
                        .into_iter()
                        .find(|&limit| bounds.size.width.0 >= limit)
                        .unwrap_or(0.0);
                    if show_tools.get_untracked() != show {
                        show_tools.set(show);
                    }
                    if width.get_untracked() != available {
                        width.set(available);
                    }
                })
                .child(when(
                    move || rich.get(),
                    move || {
                        // The seam belongs to the surface; its width must not
                        // move the controls inside the fixed-height toolbar.
                        view()
                            .absolute()
                            .inset(px(0.0))
                            .pointer_events(PointerEvents::None)
                            .accessible(false)
                            .app_class("rounded-b-[8px]")
                            .border_b(move || paint.get().edge_width)
                            .border_color(move || paint.get().edge)
                    },
                ))
                .child(when(
                    move || rich.get() && show_tools.get(),
                    move || {
                        let active_shell = tools_shell.clone();
                        let active_doc = tools_doc.clone();
                        let availability = computed(move || {
                            let mut ids: Vec<_> =
                                TOOLS.into_iter().filter_map(Tool::command).collect();
                            if width.get() >= 360.0 {
                                ids.push("texzi.markdown.insertLink");
                            }
                            const EXIT_CODE: &str = "texzi.markdown.exitCodeBlock";
                            if width.get() >= 480.0 {
                                ids.extend([
                                    crate::rich_commands::INDENT_LIST,
                                    crate::rich_commands::OUTDENT_LIST,
                                    EXIT_CODE,
                                ]);
                            }
                            let mut actions = format_availability(&active_shell, &active_doc, &ids);
                            // Use the current mounted code target. Re-parsing the whole
                            // Markdown file on each caret move would stall the toolbar.
                            if actions.get(EXIT_CODE).is_some_and(Result::is_ok) {
                                actions.insert(crate::rich_commands::INDENT_LIST, Ok(()));
                                actions.insert(crate::rich_commands::OUTDENT_LIST, Ok(()));
                            }
                            actions
                        });
                        let held = tools_doc.clone();
                        let focus = tools_doc
                            .auto_save
                            .control_focus(move || held.controls.open());
                        view()
                            .element_ref(&focus)
                            .flex_row()
                            .items_center()
                            .gap(px(1.0))
                            .min_w(px(0.0))
                            .children(TOOLS.into_iter().map(|tool| {
                                toolbar_action(
                                    tools_shell.clone(),
                                    tools_doc.clone(),
                                    second,
                                    tool,
                                    availability,
                                )
                            }))
                            .children(SECONDARY.into_iter().map(|(minimum, tool)| {
                                let owner = tools_shell.clone();
                                let document = tools_doc.clone();
                                when(
                                    move || width.get() >= minimum,
                                    move || {
                                        let group = matches!(
                                            tool.action,
                                            FormatAction::Paragraph
                                                | FormatAction::Link
                                                | FormatAction::Indent(false)
                                        );
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .child(group.then(|| {
                                                view()
                                                    .mx(px(2.0))
                                                    .w(px(1.0))
                                                    .h(px(16.0))
                                                    .bg(divider)
                                                    .accessible(false)
                                            }))
                                            .child(match tool.action {
                                                FormatAction::Paragraph
                                                | FormatAction::BlockActions => menus::dropdown(
                                                    owner.clone(),
                                                    document.clone(),
                                                    second,
                                                    tool,
                                                )
                                                .into_element(),
                                                _ => toolbar_action(
                                                    owner.clone(),
                                                    document.clone(),
                                                    second,
                                                    tool,
                                                    availability,
                                                )
                                                .into_element(),
                                            })
                                    },
                                )
                            }))
                    },
                ))
                .child(view().flex_1().min_w(px(0.0)))
                .child(when(
                    move || rich.get(),
                    move || {
                        let held = format_doc.clone();
                        cleanup(move || reveal.over_more.set(false));
                        let focus = format_doc
                            .auto_save
                            .control_focus(move || held.controls.open());
                        view()
                            .element_ref(&focus)
                            .flex_shrink_0()
                            .relative()
                            .right(move || px(reveal.offset.get()))
                            .pr(px(4.))
                            .mr(px(-4.))
                            .style_when(
                                move || reveal.offset.get() > 0.,
                                |v| v.bg(|| color("paper")),
                            )
                            .on_mouse_enter(move |_: &MouseEvent| {
                                if reveal.offset.get_untracked() > 0. {
                                    reveal.over_more.set(true);
                                }
                            })
                            .on_mouse_leave(move |_: &MouseEvent| reveal.over_more.set(false))
                            .child(menus::more(
                                format_shell.clone(),
                                format_doc.clone(),
                                second,
                            ))
                    },
                ))
                .child(view().w(px(mode_switch::WIDTH)).flex_shrink_0())
        },
    )
}

pub(super) struct SelectionTarget {
    session: EditorSession,
    revision: u64,
    store_revision: Option<u64>,
    selection: Selection,
}

impl SelectionTarget {
    // An external edit can rebuild EditorState at revision zero in the same
    // session. Bind a delayed action to the Store version actually on screen.
    fn store_revision(doc: &Document) -> Option<u64> {
        let revision = doc.source.body_snapshot()?.revision.0;
        doc.gate.with_visible_projection(revision, |_| revision)
    }

    pub(super) fn capture(doc: &Document) -> Self {
        let session = doc.gate.session();
        let state = session.state();
        Self {
            session,
            revision: state.revision(),
            store_revision: Self::store_revision(doc),
            selection: state.selection().clone(),
        }
    }

    pub(super) fn still_matches(&self, doc: &Document) -> bool {
        // A native menu selection can arrive after Source retired the Rich owner.
        let Some(session) = doc.gate.visible_session() else {
            return false;
        };
        let state = session.state();
        self.session == session
            && self.revision == state.revision()
            && &self.selection == state.selection()
            && self
                .store_revision
                .is_some_and(|revision| Self::store_revision(doc) == Some(revision))
    }
}

struct ToolbarPress {
    selection: SelectionTarget,
    document: Option<u64>,
    second: bool,
    focus_epoch: u64,
}

impl ToolbarPress {
    fn capture(shell: &Shell, doc: &Document) -> Self {
        Self {
            selection: SelectionTarget::capture(doc),
            document: shell.current().map(|current| current.id),
            second: shell.second_active.get(),
            focus_epoch: shell.goto_line.focus_epoch(),
        }
    }

    fn same_origin(&self, shell: &Shell) -> bool {
        self.second == shell.second_active.get()
            && self.document == shell.current().map(|current| current.id)
            && self.focus_epoch == shell.goto_line.focus_epoch()
    }
}

fn toolbar_icon_button(
    tool: Tool,
    active: impl Fn() -> bool + Clone + 'static,
    disabled: impl Fn() -> bool + Clone + 'static,
) -> nsh_base::ButtonElement {
    let selected = active.clone();
    let unavailable = disabled.clone();
    let hint_disabled = disabled.clone();
    let label = move || crate::i18n::text(tool.label);
    let dropdown = matches!(
        tool.action,
        FormatAction::Paragraph | FormatAction::BlockActions
    );
    icon_button_base(29.0)
        .when(matches!(tool.action, FormatAction::Image), |button| {
            button.test_id("texzi.rich.image-properties")
        })
        .w(px(if dropdown { 35.0 } else { 29.0 }))
        .disabled(disabled)
        .app_class("group")
        .accessibility_label(move || Some(SharedString::from(label())))
        .child(hints::with_label(
            hints::Group::Format,
            tool.glyph,
            label,
            tool.command().unwrap_or(""),
            move || !matches!(tool.action, FormatAction::Image) || !hint_disabled(),
        ))
        .selected(active.clone())
        .child(
            // The painted face scales without changing the button's hit area.
            view()
                .test_id("texzi.rich.toolbar-action-face")
                .accessible(false)
                .size_full()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .app_class(concat!(
                    "group-hover:bg-(--pill-hover) group-selected:bg-(--selected-bg) ",
                    "group-selected:ring-1 group-selected:ring-(--iris-border) ",
                    "group-focus-visible:ring-2 group-focus-visible:ring-(--iris) ring-inset ",
                    "group-disabled:bg-(--control-face) ",
                    "motion-safe:group-active:scale-95 motion-safe:transition-transform ",
                    "motion-safe:duration-60",
                ))
                .group_active(|style| style.bg(toolbar_pressed_fill))
                // System Highlight is shared by hover and press, even with motion disabled.
                .style_when(
                    || tokens().number("workbench-high-contrast") == Some(1.0),
                    |style| {
                        style.group_active(|s| {
                            s.inset_ring(px(3.0))
                                .inset_ring_color(|| color("selected-text"))
                        })
                    },
                )
                // Tint the animated SVG through its inherited currentColor.
                .style_with(move |style| {
                    if matches!(tool.action, FormatAction::Image) && unavailable() {
                        return style.opacity(0.34);
                    }
                    if tool.glyph == LINK_GLYPH || unavailable() {
                        return style;
                    }
                    if tokens().number("workbench-high-contrast") == Some(1.0) {
                        let highlight = color("selected-text");
                        return style
                            .text_color(if selected() {
                                highlight
                            } else {
                                color("ink-1")
                            })
                            .group_hover(|s| s.text_color(highlight))
                            .group_active(|s| s.text_color(highlight));
                    }
                    style
                        .text_color(color(if selected() { "iris" } else { "ink-1" }))
                        .group_active(|s| s.text_color(color("ink-1")))
                })
                .flex_row()
                .child(crate::origami_icons::state_glyph(tool.glyph, 16.0, active))
                .child(dropdown.then(|| shell_glyph(CHEVRON_DOWN_ICON, 10.0))),
        )
}

fn toolbar_pressed_fill() -> AdaptiveColor {
    if tokens().number("workbench-high-contrast") == Some(1.0) {
        color("sidebar-accent")
    } else {
        AdaptiveColor::new(
            rgb(0x5b50e6).to_hsla().alpha(0.16),
            rgb(0x9b92ff).to_hsla().alpha(0.22),
        )
    }
}

fn selected_format(gate: &ModeGate, source: &NativeView, glyph: &str) -> bool {
    let mark = match glyph {
        "bold" => "bold",
        "italic" => "italic",
        "strikethrough" => "strike",
        "inline-code" => "code",
        _ => return false,
    };
    let Some(session) = gate.visible_session() else {
        return false;
    };
    gate.selection_view().track_selection();
    let _ = source.body_snapshot();
    session.is_active(Some(mark), None)
}

fn toolbar_action(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    tool: Tool,
    availability: Memo<FormatAvailability>,
) -> impl IntoElement {
    let unavailable = computed(move || {
        let id = tool.command()?;
        availability.with(|items| {
            items
                .get(id)?
                .as_ref()
                .err()
                .cloned()
                .map(SharedString::from)
        })
    });
    let target = Rc::new(RefCell::new(None::<Rc<ToolbarPress>>));
    let pressed = target.clone();
    let down_shell = shell.clone();
    let down = doc.clone();
    let released = target.clone();
    let state = doc.clone();
    let active = computed(move || {
        state.is_markdown() && selected_format(&state.gate, &state.source, tool.glyph)
    });
    let enabled_doc = doc.clone();
    let enabled_shell = shell.clone();
    let disabled = move || {
        unavailable.get().is_some()
            || (matches!(tool.action, FormatAction::Image)
                && !enabled_doc.controls.resources.image_target())
            || enabled_shell.modal.get()
            || enabled_shell.handoff_pending.get()
            || enabled_shell.panel_composing()
            || enabled_doc.controls.open()
            || enabled_doc.pending_mode.get().is_some()
            || enabled_doc.gate.busy()
    };
    toolbar_icon_button(tool, move || active.get(), disabled.clone())
        .accessibility_hint(move || unavailable.get())
        .on_press_down(move |_: &()| {
            pressed.replace(Some(Rc::new(ToolbarPress::capture(&down_shell, &down))));
        })
        .on_press_up(move |_: &()| {
            let Some(anchor) = released.borrow().clone() else {
                return;
            };
            let released = released.clone();
            spawn(async move {
                let _ = next_frame().await;
                if released
                    .borrow()
                    .as_ref()
                    .is_some_and(|next| Rc::ptr_eq(next, &anchor))
                {
                    released.take();
                }
            });
        })
        .on_press(move |_: &()| {
            let press = target
                .take()
                .unwrap_or_else(|| Rc::new(ToolbarPress::capture(&shell, &doc)));
            let pane = if second {
                shell.visible_split()
            } else {
                shell.primary()
            };
            if !press.same_origin(&shell)
                || pane.is_none_or(|mounted| !Rc::ptr_eq(&mounted, &doc))
                || !press.selection.still_matches(&doc)
                || disabled()
            {
                return;
            }
            let action = tool.action.resolve_indent(
                matches!(tool.action, FormatAction::Indent(_))
                    && doc.controls.code.can_indent_here(),
            );
            if action
                .command_id()
                .is_some_and(|id| format_unavailable(&shell, &doc, id).is_some())
            {
                return;
            }
            if shell.second_active.get() != second {
                shell.focus_group(if second { 2 } else { 1 });
            }
            if press.selection.still_matches(&doc) {
                shell.format_action(&doc, action);
            }
        })
}

pub(super) fn format_unavailable(shell: &Shell, doc: &Document, command: &str) -> Option<String> {
    format_availability(shell, doc, &[command])
        .remove(command)
        .and_then(Result::err)
}

pub(super) fn format_availability<'a>(
    shell: &Shell,
    doc: &Document,
    ids: &[&'a str],
) -> BTreeMap<&'a str, Result<(), String>> {
    if shell.modal.get()
        || shell.handoff_pending.get()
        || shell.panel_composing()
        || doc.controls.open()
        || doc.pending_mode.get().is_some()
    {
        return ids
            .iter()
            .map(|&id| {
                (
                    id,
                    Err(crate::i18n::text("richtoolbar.finishTheCurrentEditFirst").into()),
                )
            })
            .collect();
    }
    let _ = doc.gate.selection_view().has_selection();
    crate::rich_commands::availability_all(&doc.gate, &doc.source, doc.editable_body_ready(), ids)
}

#[cfg(test)]
mod mode_tests {
    use super::*;

    #[test]
    fn selected_format_binding_survives_source_mount_and_rich_reentry() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let source = NativeView::fixture("**bold** plain\n");
        source.go_to_line_column(1, 5).unwrap();
        let gate = ModeGate::new(source.clone(), source.sibling().unwrap());
        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        let bound_gate = gate.clone();
        let selection = computed(move || selected_format(&bound_gate, &source, TOOLS[0].glyph));
        assert!(selection.get());

        gate.to_source();
        assert!(!gate.rich_mode.get(), "{}", gate.status.get());
        gate.source_mounted();
        // A pending binding may still read once before the rich toolbar is removed.
        assert!(!selection.get());

        gate.to_rich();
        assert!(gate.rich_mode.get(), "{}", gate.status.get());
        assert!(selection.get());
    }
}
