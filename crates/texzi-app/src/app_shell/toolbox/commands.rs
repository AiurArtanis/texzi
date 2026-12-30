//! Catalog commands in the toolbox: search, pinned commands and the groups.
use super::*;
use crate::app_shell::text_tools::{self, Block, Context};
use crate::native_menu::Command;
use crate::settings::toolbox::Section;
use crate::toolbox_catalog::{BASE, Group, TOOLS, Tier, Tool, tool_by_id};
use nsh_core::{
    ContextMenuEvent,
    element::{ClaimRequest, ResponderEvent, TouchClaim},
};
use std::collections::BTreeMap;

const ROW: f32 = 28.0;
const ROW_GAP: f32 = 2.0;
const DRAG_DISTANCE: f32 = 6.0;

/// Reading order of a focusable row: its section, then its place in it.
type Slot = (u8, u16);
pub(super) const BASE_SECTION: u8 = 0;
const PINNED: u8 = 1;
const FIRST_GROUP: u8 = 2;
const RESULTS: u8 = 20;

/// Places in a group: its header, then its commands, then the "more" row.
const HEADER: u16 = 0;
const MORE: u16 = u16::MAX;

type Enabled = Rc<dyn Fn() -> bool>;

/// Mounted rows for arrow keys. Sections mount and retire independently.
#[derive(Clone)]
pub(super) struct Rows {
    nodes: Rc<RefCell<BTreeMap<Slot, (ElementRef, Enabled)>>>,
    pub(super) focused: Signal<Option<Slot>>,
}

impl Rows {
    pub(super) fn new() -> Self {
        Self {
            nodes: Rc::default(),
            focused: signal(None),
        }
    }

    pub(super) fn register(
        &self,
        slot: Slot,
        node: ElementRef,
        enabled: impl Fn() -> bool + 'static,
    ) {
        self.nodes
            .borrow_mut()
            .insert(slot, (node, Rc::new(enabled)));
        let focused = self.focused;
        node.on_focus_in(move || focused.set(Some(slot)));
        node.on_focus_out(move || {
            if focused.get_untracked() == Some(slot) {
                focused.set(None);
            }
        });
        let nodes = self.nodes.clone();
        cleanup(move || {
            let mut nodes = nodes.borrow_mut();
            if nodes
                .get(&slot)
                .is_some_and(|(current, _)| *current == node)
            {
                nodes.remove(&slot);
                if untracked(|| focused.try_get()) == Some(Some(slot)) {
                    focused.try_set(None);
                }
            }
        });
    }

    fn enabled(&self) -> Vec<(Slot, ElementRef)> {
        let nodes: Vec<_> = self
            .nodes
            .borrow()
            .iter()
            .map(|(slot, (node, enabled))| (*slot, *node, enabled.clone()))
            .collect();
        nodes
            .into_iter()
            .filter(|(_, _, enabled)| enabled())
            .map(|(slot, node, _)| (slot, node))
            .collect()
    }

    pub(super) fn focus_first(&self) {
        if let Some((_, node)) = self.enabled().first() {
            node.focus();
        }
    }

    pub(super) fn step(&self, from: Slot, down: bool) {
        let rows = self.enabled();
        let next = if down {
            rows.iter().find(|(slot, _)| *slot > from).or(rows.first())
        } else {
            rows.iter()
                .rev()
                .find(|(slot, _)| *slot < from)
                .or(rows.last())
        };
        if let Some((_, node)) = next {
            node.focus();
        }
    }
}

#[derive(Clone)]
pub(super) struct Commands {
    pub(super) shell: Rc<Shell>,
    pub(super) rows: Rows,
    pub(super) tier: Signal<ToolboxTier>,
    pub(super) filter: Signal<String>,
    context: Memo<Context>,
    /// The unavailable row that currently shows its reason.
    explained: Signal<Option<Slot>>,
    expanded: Signal<Vec<Section>>,
    drag: Signal<Option<Drag>>,
}

#[derive(Clone, Copy, PartialEq)]
struct Drag {
    id: &'static str,
    offset: Point<Points>,
}

impl Commands {
    pub(super) fn new(shell: Rc<Shell>, rows: Rows, tier: Signal<ToolboxTier>) -> Self {
        let source = shell.clone();
        let expanded = signal(untracked(|| shell.settings.toolbox_expanded()));
        Self {
            shell,
            rows,
            tier,
            filter: signal(String::new()),
            context: computed(move || Context::read(&source)),
            explained: signal(None),
            expanded,
            drag: signal(None),
        }
    }

    fn block(&self, tool: &'static Tool) -> Option<Block> {
        let shell = &self.shell;
        let plain = |reason| {
            Some(Block {
                reason,
                switch: false,
            })
        };
        if shell.modal.get() || shell.panel_composing() {
            return plain(crate::i18n::text("toolbox.completeTheCurrentActionFirst").into());
        }
        // A page of a large file has its own short list of edits.
        let paged = shell.current().is_some_and(|doc| {
            doc.large
                .as_ref()
                .is_some_and(|file| file.page_command(tool.id))
        });
        if !paged
            && let Some(block) = self
                .context
                .with(|context| text_tools::block(tool, context))
        {
            return Some(block);
        }
        if text_tools::handles(tool.id) || shell.routes_rich_command(tool.id) {
            return None;
        }
        shell.toolbox_blocked(tool.id).and_then(plain)
    }

    fn press(&self, tool: &'static Tool, slot: Slot) {
        if self.block(tool).is_some() {
            let shown = self.explained.get_untracked() == Some(slot);
            self.explained.set((!shown).then_some(slot));
            return;
        }
        self.explained.set(None);
        self.shell.run_toolbox(tool.id);
    }

    fn grid(&self) -> View {
        let tier = self.tier;
        toolbox_grid(tier, false).gap(move || {
            px(if tier.get() == ToolboxTier::Tiles {
                COLUMN_GAP
            } else {
                ROW_GAP
            })
        })
    }

    /// The row and, below it, either the reason or the shortcut recorder.
    fn row(&self, tool: &'static Tool, slot: Slot, registry: &[Command]) -> [AnyElement; 2] {
        let node = element_ref();
        self.rows.register(slot, node, || true);
        let key = registry
            .iter()
            .find(|command| command.id == tool.id)
            .and_then(displayed_key)
            .map(str::to_owned);
        let checks = self.clone();
        let block = computed(move || checks.block(tool));
        let context = self.context;
        let reason = computed(move || {
            block
                .with(|block| block.as_ref().map(|b| b.reason.clone().into()))
                .or_else(|| {
                    let note = context.with(|context| text_tools::note(tool, context))?;
                    Some(note.into())
                })
        });
        let (press, menu) = (self.clone(), self.clone());
        let tier = self.tier;
        let mut button =
            command_button(tool.title(), tool.icon, key.as_deref(), tier, reason, true)
                .element_ref(&node)
                .h(move || {
                    px(if tier.get() == ToolboxTier::Tiles {
                        TILE
                    } else {
                        ROW
                    })
                })
                .opacity(move || {
                    if block.with(Option::is_some) {
                        0.6_f32
                    } else {
                        1.0
                    }
                })
                .on_press(move |_: &()| press.press(tool, slot))
                .on_context_menu(move |event: &ContextMenuEvent| {
                    menu.open_menu(tool, slot, event.page_position)
                });
        if let Some(key) = key {
            button = button.on_layout(toolbox_accelerator(node, Some(Arc::from(key))));
        }
        [
            button.into_element(),
            self.details(tool, slot, block).into_element(),
        ]
    }

    fn details(
        &self,
        tool: &'static Tool,
        slot: Slot,
        block: Memo<Option<Block>>,
    ) -> impl IntoElement {
        let (shell, tier) = (self.shell.clone(), self.tier);
        let explained = self.explained;
        dynamic(move || {
            let card = || {
                view()
                    .w_full()
                    .col_span(move || -> u16 {
                        if tier.get() == ToolboxTier::Tiles {
                            2
                        } else {
                            1
                        }
                    })
                    .gap(px(4.0))
                    .p(px(6.0))
                    .rounded(px(6.0))
                    .bg(|| color("paper-subtle"))
            };
            if shell.settings_view.recording_at() == Some((tool.id, slot)) {
                let state = shell.settings_view.clone();
                return Some(card().child(state.recorder_prompt(&shell.settings, tool.id)));
            }
            if explained.get() != Some(slot) {
                return None;
            }
            let block = block.get()?;
            let run = shell.clone();
            Some(
                card()
                    .child(
                        text(block.reason)
                            .text_size(px(font_size("meta")))
                            .accessibility_live_region(|| nsh_core::LiveRegion::Polite),
                    )
                    .child(block.switch.then(|| {
                        action(crate::i18n::text("tool.useSource")).on_press(move |_: &()| {
                            explained.set(None);
                            text_tools::switch_and_run(&run, tool.id);
                        })
                    })),
            )
        })
    }

    fn open_menu(&self, tool: &'static Tool, slot: Slot, at: Point<Points>) {
        let shell = &self.shell;
        if shell.modal.get() {
            return;
        }
        let pins = shell.settings.toolbox_pins();
        let index = pins.iter().position(|id| *id == tool.id);
        let edit = |label, change: fn(&mut Vec<&'static str>, &'static str)| {
            let settings = shell.settings.clone();
            MenuItem::new(crate::i18n::text(label)).on_select(move || {
                settings.edit_toolbox_pins(|pins| change(pins, tool.id));
            })
        };
        let record = shell.clone();
        let mut entries = vec![
            MenuItem::new(crate::i18n::text("toolbox.setShortcut"))
                .on_select(move || record.settings_view.record_at(tool.id, slot)),
            MenuItem::separator(),
        ];
        match index {
            Some(index) => {
                entries.push(edit("toolbox.unpin", |pins, id| {
                    pins.retain(|pin| *pin != id)
                }));
                entries.push(
                    edit("toolbox.moveUp", |pins, id| shift_pin(pins, id, false))
                        .disabled(index == 0),
                );
                entries.push(
                    edit("toolbox.moveDown", |pins, id| shift_pin(pins, id, true))
                        .disabled(index + 1 == pins.len()),
                );
            }
            None => entries.push(edit("toolbox.pin", pin)),
        }
        shell.owner.run(|| {
            let _ = popup_menu_at(entries, at);
        });
    }

    /// Moves the focused pinned command, which keeps the focus.
    pub(super) fn move_focused(&self, slot: Slot, down: bool) {
        let pins = self.shell.settings.toolbox_pins();
        let Some(&id) = (slot.0 == PINNED)
            .then(|| pins.get(slot.1 as usize))
            .flatten()
        else {
            return;
        };
        if !self
            .shell
            .settings
            .edit_toolbox_pins(|pins| shift_pin(pins, id, down))
        {
            return;
        }
        let moved = self.shell.settings.toolbox_pins();
        let (nodes, index) = (
            self.rows.nodes.clone(),
            moved.iter().position(|pin| *pin == id),
        );
        spawn(async move {
            let _ = next_frame().await;
            if let Some(index) = index {
                let node = nodes.borrow().get(&(PINNED, index as u16)).map(|row| row.0);
                if let Some(node) = node {
                    node.focus();
                }
            }
        });
    }

    pub(super) fn pinned(&self) -> impl IntoElement + use<> {
        let commands = self.clone();
        dynamic(move || {
            let settings = &commands.shell.settings;
            let pins = settings.toolbox_pins();
            if pins.is_empty() {
                return None;
            }
            let registry = settings.app_shortcuts().commands();
            let title = crate::i18n::text("toolbox.pinned");
            let rows = pins.iter().enumerate().flat_map(|(index, id)| {
                let tool = tool_by_id(id).expect("saved pins are catalog commands");
                let [row, details] = commands.row(tool, (PINNED, index as u16), &registry);
                [
                    commands
                        .draggable(id, index, pins.len(), row)
                        .into_element(),
                    details,
                ]
            });
            Some(toolbox_group(title, title, commands.tier).child(commands.grid().children(rows)))
        })
    }

    fn draggable(
        &self,
        id: &'static str,
        index: usize,
        count: usize,
        row: AnyElement,
    ) -> impl IntoElement + use<> {
        let (drag, tier) = (self.drag, self.tier);
        let settings = self.shell.settings.clone();
        let offset = computed(move || {
            drag.get()
                .filter(|drag| drag.id == id)
                .map_or(point(px(0.0), px(0.0)), |drag| drag.offset)
        });
        view()
            .w_full()
            .translate_x(move || DefiniteLength::from(offset.get().x))
            .translate_y(move || DefiniteLength::from(offset.get().y))
            .z_index(move || i32::from(drag.with(|drag| drag.is_some_and(|d| d.id == id))))
            .claim_touches(TouchClaim::on_move().ask(move |request: &ClaimRequest| {
                let delta = request.event.gesture.delta;
                if delta.x.0.hypot(delta.y.0) >= DRAG_DISTANCE {
                    request.claim();
                }
            }))
            .keep_touches(true)
            .on_responder_move(move |event: &ResponderEvent| {
                drag.set(Some(Drag {
                    id,
                    offset: event.gesture.delta,
                }));
            })
            .on_responder_release(move |event: &ResponderEvent| {
                drag.set(None);
                let to = drop_index(index, count, event.gesture.delta, tier.get_untracked());
                if to != index {
                    settings.edit_toolbox_pins(|pins| {
                        if let Some(from) = pins.iter().position(|pin| *pin == id) {
                            let moved = pins.remove(from);
                            pins.insert(to.min(pins.len()), moved);
                        }
                    });
                }
            })
            .on_responder_terminate(move |_: &ResponderEvent| drag.set(None))
            .child(row)
    }

    pub(super) fn groups(&self) -> impl IntoElement + use<> {
        let commands = self.clone();
        dynamic(move || {
            let registry = Rc::new(commands.shell.settings.app_shortcuts().commands());
            Some(
                view()
                    .gap(px(8.0))
                    .children(Group::ALL.iter().enumerate().map(|(index, &group)| {
                        commands.group(group, FIRST_GROUP + index as u8, registry.clone())
                    })),
            )
        })
    }

    /// Shows or hides a section now, then remembers it.
    fn toggle(&self, section: Section) {
        self.shell.settings_view.cancel_recording();
        self.explained.set(None);
        let open = !self
            .expanded
            .with_untracked(|sections| sections.contains(&section));
        let change = |sections: &mut Vec<Section>| {
            sections.retain(|other| *other != section);
            if open {
                sections.push(section);
            }
        };
        self.expanded.update(change);
        self.shell.settings.edit_toolbox_expanded(change);
    }

    /// The whole header folds the group and keeps the focus while it does.
    fn header(&self, group: Group, slot: Slot, count: usize, open: Memo<bool>) -> View {
        let (tier, node, commands) = (self.tier, element_ref(), self.clone());
        self.rows.register(slot, node, || true);
        let tiles = move || tier.get() == ToolboxTier::Tiles;
        view().child(
            view()
                .role(AccessibilityRole::Button)
                .element_ref(&node)
                .w_full()
                .h(px(ROW))
                .px(px(4.0))
                .rounded(px(5.0))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .app_class(LIST_ROW_STATES)
                .label(format!("{} · {count}", group.title()))
                .focusable(true)
                .accessibility_state(move || nsh_core::AccessibilityState {
                    expanded: Some(open.get()),
                    ..Default::default()
                })
                .on_press(move |_: &()| commands.toggle(Section::Group(group)))
                .child(dynamic(move || {
                    glyph(
                        if open.get() {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        12.0,
                    )
                }))
                .child(
                    text(move || {
                        if tiles() {
                            group.short()
                        } else {
                            group.title()
                        }
                    })
                    .accessible(false)
                    .flex_1()
                    .min_w(px(0.0))
                    .number_of_lines(1)
                    .text_color(secondary_foreground)
                    .text_size(px(font_size("meta"))),
                )
                .child(when(
                    move || !tiles(),
                    move || {
                        text(count.to_string())
                            .accessible(false)
                            .flex_shrink_0()
                            .text_color(secondary_foreground)
                            .text_size(px(10.0))
                    },
                )),
        )
    }

    fn group(&self, group: Group, section: u8, registry: Rc<Vec<Command>>) -> View {
        let tools = move |tier| {
            TOOLS
                .iter()
                .zip(HEADER + 1..)
                .filter(move |(tool, _)| tool.group == group && tool.tier == tier)
        };
        let more = tools(Tier::More).count();
        let count = more + tools(Tier::Core).count();
        let expanded = self.expanded;
        let shown =
            move |section| computed(move || expanded.with(|sections| sections.contains(&section)));
        let open = shown(Section::Group(group));
        let commands = self.clone();
        view()
            .role(AccessibilityRole::Group)
            .label(group.title())
            .gap(px(4.0))
            .child(self.header(group, (section, HEADER), count, open))
            .child(when(
                move || open.get(),
                move || {
                    let rows = move |tier, commands: &Self, registry: &[Command]| {
                        let rows = tools(tier).flat_map(|(tool, place)| {
                            commands.row(tool, (section, place), registry)
                        });
                        commands.grid().children(rows)
                    };
                    let all = shown(Section::More(group));
                    let (nested, registry) = (commands.clone(), registry.clone());
                    view()
                        .gap(px(4.0))
                        .child(rows(Tier::Core, &commands, &registry))
                        .child(when(
                            move || all.get(),
                            move || rows(Tier::More, &nested, &registry),
                        ))
                        .child((more > 0).then(|| commands.more(group, (section, MORE), more, all)))
                },
            ))
    }

    fn more(&self, group: Group, slot: Slot, count: usize, open: Memo<bool>) -> View {
        let (tier, node, commands) = (self.tier, element_ref(), self.clone());
        self.rows.register(slot, node, || true);
        self.grid().child(dynamic(move || {
            let label = if open.get() {
                crate::i18n::text("toolbox.less").to_owned()
            } else {
                crate::i18n::format("toolbox.more", &[("count", &count)])
            };
            let commands = commands.clone();
            command_button(
                label.clone(),
                if open.get() {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                None,
                tier,
                computed(|| None),
                true,
            )
            .element_ref(&node)
            .accessibility_label(format!("{label} · {}", group.title()))
            .on_press(move |_: &()| {
                commands.toggle(Section::More(group));
                // The label changes with a new row, which takes the focus back.
                spawn(async move {
                    let _ = next_frame().await;
                    node.focus();
                });
            })
        }))
    }

    /// Matches in catalog order, without repeating a pinned command.
    pub(super) fn results(&self) -> impl IntoElement + use<> {
        let commands = self.clone();
        dynamic(move || {
            let query = commands.filter.get().trim().to_lowercase();
            let registry = commands.shell.settings.app_shortcuts().commands();
            let found = |id: &str| {
                registry
                    .iter()
                    .any(|command| command.id == id && command.matches(&query))
            };
            let base: Vec<_> = BASE.iter().filter(|(id, _)| found(id)).collect();
            let tools: Vec<_> = TOOLS.iter().filter(|tool| found(tool.id)).collect();
            if base.is_empty() && tools.is_empty() {
                return text(crate::i18n::text("toolbox.noResults"))
                    .px(px(8.0))
                    .text_color(secondary_foreground)
                    .text_size(px(font_size("label")))
                    .accessibility_live_region(|| nsh_core::LiveRegion::Polite)
                    .into_element();
            }
            let mut place = 0;
            let mut slot = || {
                place += 1;
                (RESULTS, place)
            };
            let base: Vec<_> = base
                .into_iter()
                .map(|&(id, icon)| commands.base(id, icon, slot(), &registry).into_element())
                .collect();
            let tools: Vec<_> = tools
                .into_iter()
                .flat_map(|tool| commands.row(tool, slot(), &registry))
                .collect();
            commands
                .grid()
                .children(base)
                .children(tools)
                .into_element()
        })
    }

    pub(super) fn base(
        &self,
        id: &'static str,
        icon: &'static str,
        slot: Slot,
        registry: &[Command],
    ) -> nsh_base::ButtonElement {
        let command = registry
            .iter()
            .find(|command| command.id == id)
            .expect("registered base command");
        let node = element_ref();
        let (enabled, hint, run) = (self.shell.clone(), self.shell.clone(), self.shell.clone());
        self.rows
            .register(slot, node, move || enabled.toolbox_blocked(id).is_none());
        let blocked = computed(move || hint.toolbox_blocked(id).map(SharedString::from));
        let key = displayed_key(command);
        let accelerator = toolbox_accelerator(node, key.map(Arc::from));
        toolbox_button(command.name.clone(), icon, key, self.tier, blocked)
            .element_ref(&node)
            .on_layout(accelerator)
            .disabled(move || blocked.get().is_some())
            .on_press(move |_: &()| run.run_toolbox(id))
    }
}

fn action(label: &'static str) -> nsh_base::ButtonElement {
    center_action(nsh_base::button())
        .self_start()
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .app_class(crate::origami::CONTROL_STATES)
        .child(text(label).text_size(px(font_size("label"))))
}

fn pin(pins: &mut Vec<&'static str>, id: &'static str) {
    if !pins.contains(&id) {
        pins.push(id);
    }
}

fn shift_pin(pins: &mut [&'static str], id: &'static str, down: bool) {
    let Some(from) = pins.iter().position(|pin| *pin == id) else {
        return;
    };
    let to = if down {
        (from + 1).min(pins.len() - 1)
    } else {
        from.saturating_sub(1)
    };
    pins.swap(from, to);
}

/// Every pinned row has one size, so the distance alone gives the new place.
fn drop_index(from: usize, count: usize, delta: Point<Points>, tier: ToolboxTier) -> usize {
    let steps = |distance: f32, stride: f32| (distance / stride).round() as isize;
    let moved = if tier == ToolboxTier::Tiles {
        let stride = TILE + COLUMN_GAP;
        let columns = steps(delta.x.0, stride).clamp(-1, 1);
        columns + 2 * steps(delta.y.0, stride)
    } else {
        steps(delta.y.0, ROW + ROW_GAP)
    };
    from.saturating_add_signed(moved)
        .min(count.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_move_by_menu_keyboard_and_drag_distance() {
        let mut pins = vec!["a", "b", "c"];
        shift_pin(&mut pins, "c", false);
        shift_pin(&mut pins, "a", false);
        assert_eq!(pins, ["a", "c", "b"]);
        shift_pin(&mut pins, "a", true);
        shift_pin(&mut pins, "b", true);
        assert_eq!(pins, ["c", "a", "b"]);
        pin(&mut pins, "a");
        assert_eq!(pins.len(), 3);

        let by = |x: f32, y: f32| point(px(x), px(y));
        let list = |from, delta| drop_index(from, 6, delta, ToolboxTier::Full);
        assert_eq!(list(1, by(90.0, 14.0)), 1);
        assert_eq!(list(1, by(0.0, 61.0)), 3);
        assert_eq!(list(1, by(0.0, -200.0)), 0);
        assert_eq!(list(4, by(0.0, 900.0)), 5);
        let tiles = |from, delta| drop_index(from, 6, delta, ToolboxTier::Tiles);
        assert_eq!(tiles(0, by(38.0, 41.0)), 3);
        assert_eq!(tiles(3, by(-40.0, 0.0)), 2);
    }
}
