use super::*;
use crate::origami::{accessibility_solid_surface, sticky_toolbar_paper};
use nsh_base::rich_editor::{state::Selection, view::EditorSession};
use std::{cell::RefCell, collections::BTreeMap};

pub(super) const HEIGHT: f32 = 39.0;

type FormatAvailability = BTreeMap<&'static str, Result<(), String>>;

#[derive(Clone, Copy)]
struct Tool {
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
}

const TOOLS: [Tool; 4] = [
    Tool {
        id: "texzi.markdown.bold",
        label: "粗体",
        glyph: "M7 5h6a3.5 3.5 0 0 1 0 7H7m0 0h7a3.5 3.5 0 0 1 0 7H7V5",
    },
    Tool {
        id: "texzi.markdown.italic",
        label: "斜体",
        glyph: "M11 5h8M5 19h8M15 5l-6 14",
    },
    Tool {
        id: "texzi.markdown.strikethrough",
        label: "删除线",
        glyph: "M17 7a6 6 0 0 0-5-2C7 5 6 9 10 11m4 2c5 1 4 6-2 6a6 6 0 0 1-5-2M4 12h16",
    },
    Tool {
        id: "texzi.markdown.inlineCode",
        label: "行内代码",
        glyph: "M8 7l-5 5 5 5m8-10 5 5-5 5M14 4l-4 16",
    },
];
const LINK_GLYPH: &str =
    "M10 13a4 4 0 0 0 6 .4l3-3a4 4 0 0 0-6-6l-1 1m2 5a4 4 0 0 0-6-.4l-3 3a4 4 0 0 0 6 6l1-1";
const LINK_COMMAND: &str = "texzi.markdown.insertLink";

pub(super) fn toolbar(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    wide: Memo<bool>,
) -> impl IntoElement {
    let visible = doc.clone();
    when(
        move || can_show_mode_button(&visible),
        move || {
            let rich = doc.gate.rich_mode;
            let show_tools = signal(false);
            let show_link = signal(false);
            let tools_shell = shell.clone();
            let tools_doc = doc.clone();
            let format_shell = shell.clone();
            let format_doc = doc.clone();
            view()
                .role(AccessibilityRole::Group)
                .label("编辑工具栏")
                .test_id("texzi.rich.sticky-toolbar")
                .bg(move || {
                    if rich.get() {
                        sticky_toolbar_paper()
                    } else {
                        color("paper")
                    }
                })
                .app_class(move || {
                    if rich.get() && accessibility_solid_surface() {
                        "rounded-b-[8px]"
                    } else {
                        "rounded-b-[8px] shadow-sm"
                    }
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
                    let link = bounds.size.width.0 >= 280.0;
                    if show_tools.get_untracked() != show {
                        show_tools.set(show);
                    }
                    if show_link.get_untracked() != link {
                        show_link.set(link);
                    }
                })
                .child(when(
                    move || rich.get(),
                    || {
                        // The seam belongs to the surface; its width must not
                        // move the controls inside the fixed-height toolbar.
                        view()
                            .absolute()
                            .inset(px(0.0))
                            .pointer_events(PointerEvents::None)
                            .accessible(false)
                            .app_class("rounded-b-[8px]")
                            .border_b(|| {
                                px(if accessibility_solid_surface() {
                                    1.5
                                } else {
                                    1.0
                                })
                            })
                            .border_color(|| {
                                color(if accessibility_solid_surface() {
                                    "chrome-edge"
                                } else {
                                    "seam"
                                })
                            })
                    },
                ))
                .child(when(
                    move || rich.get() && show_tools.get(),
                    move || {
                        let link_shell = tools_shell.clone();
                        let link_doc = tools_doc.clone();
                        let active_shell = tools_shell.clone();
                        let active_doc = tools_doc.clone();
                        let availability = computed(move || {
                            let ids = [
                                TOOLS[0].id,
                                TOOLS[1].id,
                                TOOLS[2].id,
                                TOOLS[3].id,
                                LINK_COMMAND,
                            ];
                            format_availability(&active_shell, &active_doc, &ids)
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
                                format_tool(
                                    tools_shell.clone(),
                                    tools_doc.clone(),
                                    second,
                                    tool,
                                    availability,
                                )
                            }))
                            .child(when(
                                move || show_link.get(),
                                move || {
                                    link_tool(
                                        link_shell.clone(),
                                        link_doc.clone(),
                                        second,
                                        availability,
                                    )
                                },
                            ))
                    },
                ))
                .child(view().flex_1().min_w(px(0.0)))
                .child(when(
                    move || rich.get(),
                    move || {
                        let held = format_doc.clone();
                        let focus = format_doc
                            .auto_save
                            .control_focus(move || held.controls.open());
                        view()
                            .element_ref(&focus)
                            .flex_shrink_0()
                            .child(format_button(
                                format_shell.clone(),
                                format_doc.clone(),
                                second,
                            ))
                    },
                ))
                .child(mode_button(shell.clone(), doc.clone(), second, Some(wide)))
        },
    )
}

fn link_tool(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    availability: Memo<FormatAvailability>,
) -> impl IntoElement {
    toolbar_action(
        shell,
        doc,
        second,
        Tool {
            id: LINK_COMMAND,
            label: "插入或编辑链接",
            glyph: LINK_GLYPH,
        },
        FormatAction::Link,
        availability,
    )
}

fn tool_hint(
    availability: Memo<FormatAvailability>,
    id: &'static str,
) -> Memo<Option<SharedString>> {
    computed(move || {
        availability.with(|items| {
            items
                .get(id)?
                .as_ref()
                .err()
                .cloned()
                .map(SharedString::from)
        })
    })
}

fn format_tool(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    tool: Tool,
    availability: Memo<FormatAvailability>,
) -> impl IntoElement {
    toolbar_action(
        shell,
        doc,
        second,
        tool,
        FormatAction::Command(tool.id),
        availability,
    )
}

pub(super) struct SelectionTarget {
    session: EditorSession,
    revision: u64,
    selection: Selection,
}

impl SelectionTarget {
    pub(super) fn capture(doc: &Document) -> Self {
        let session = doc.gate.session();
        let state = session.state();
        Self {
            session,
            revision: state.revision(),
            selection: state.selection().clone(),
        }
    }

    pub(super) fn still_matches(&self, doc: &Document) -> bool {
        let session = doc.gate.session();
        let state = session.state();
        self.session == session
            && self.revision == state.revision()
            && &self.selection == state.selection()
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

fn toolbar_action(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    tool: Tool,
    action: FormatAction,
    availability: Memo<FormatAvailability>,
) -> impl IntoElement {
    let unavailable = tool_hint(availability, tool.id);
    let target = Rc::new(RefCell::new(None::<Rc<ToolbarPress>>));
    let pressed = target.clone();
    let down_shell = shell.clone();
    let down = doc.clone();
    let released = target.clone();
    icon_button(tool.glyph, tool.label, 29.0, 16.0)
        .disabled(move || unavailable.get().is_some())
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
                || format_unavailable(&shell, &doc, tool.id).is_some()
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
            .map(|&id| (id, Err("请先完成当前编辑操作。".into())))
            .collect();
    }
    let _ = doc.gate.selection_view().has_selection();
    crate::rich_commands::availability_all(&doc.gate, &doc.source, doc.editable_body_ready(), ids)
}
