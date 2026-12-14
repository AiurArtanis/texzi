use super::*;
use nsh_core::{AccessibilityActionDef, AccessibilityState, ContextMenuEvent, overlay::Align};

const SPLIT_DOWN_ICON: &str = "split-vertical";
const SPLIT_RIGHT: &str = "texzi.group.splitRight";
const SPLIT_DOWN: &str = "texzi.group.splitDown";
pub(super) const OMNIBAR_DIVIDER: f32 = 1.0;
pub(super) const OMNIBAR_HEIGHT: f32 = 29.0 + OMNIBAR_DIVIDER;
pub(super) const OMNIBAR_ID: &str = "texzi.workbench.omnibar";
pub(super) const OMNIBAR_SPLIT_ID: &str = "texzi.workbench.omnibar.split";
const OMNIBAR_SPLIT_SIZE: f32 = 24.0;
pub(super) const SPLIT_CONTROL_WIDTH: f32 = 48.0;

fn direction(down: bool) -> (&'static str, &'static str, &'static str) {
    if down {
        (
            SPLIT_DOWN,
            SPLIT_DOWN_ICON,
            crate::i18n::text("workbenchchrome.splitEditorDown"),
        )
    } else {
        (
            SPLIT_RIGHT,
            SPLIT_ICON,
            crate::i18n::text("framecontext.splitEditorRight"),
        )
    }
}

pub(super) fn split_control(shell: Rc<Shell>) -> View {
    split_control_with_layout(shell, false)
}

pub(super) fn omnibar_split_control(shell: Rc<Shell>) -> View {
    split_control_with_layout(shell, true).test_id(OMNIBAR_SPLIT_ID)
}

fn split_control_with_layout(shell: Rc<Shell>, compact: bool) -> View {
    let open = signal(false);
    let window = shell.window.clone();
    let was_focused = Cell::new(false);
    effect(move || {
        if let Some(state) = window.state()
            && was_focused.replace(state.focused)
            && !state.focused
        {
            open.set(false);
        }
    });
    let preferred = shell.preferred_split;
    let second_active = shell.second_active;
    let split = shell.split;
    let settings_pane = shell.settings_pane;
    let handoff = shell.handoff_pending;
    let disabled =
        move || split.with(Option::is_some) || settings_pane.with(Option::is_some) || handoff.get();
    let click = shell.clone();
    let held = shell.clone();
    let can_choose_direction = move || {
        let command = direction(preferred.get_untracked()).0;
        !disabled() && !held.modal.get() && held.blocked(command).is_none()
    };
    let can_hold = can_choose_direction.clone();
    let choose_direction = move || {
        if can_hold() {
            open.set(true);
        }
    };
    let hold_direction = choose_direction.clone();
    let primary = view()
        .h(px(if compact { OMNIBAR_SPLIT_SIZE } else { 30.0 }))
        .w(px(if compact { OMNIBAR_SPLIT_SIZE } else { 28.0 }))
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .app_class(CONTROL_STATES)
        .role(AccessibilityRole::Button)
        .focusable(true)
        .label(move || direction(preferred.get()).2)
        .child(hints::content(
            hints::Group::Title,
            SPLIT_ICON,
            || true,
            move || SharedString::from(direction(preferred.get()).2),
            {
                let settings = shell.settings.clone();
                move || {
                    settings
                        .shortcut_hint(direction(preferred.get()).0)
                        .map(SharedString::from)
                }
            },
            || None,
        ))
        .disabled(disabled)
        .on_long_press(hold_direction)
        .on_press(move || {
            if !open.get_untracked() && !click.modal.get() {
                click.run(direction(preferred.get_untracked()).0);
            }
        })
        .child(dynamic(move || {
            crate::origami_icons::state_glyph(
                direction(preferred.get()).1,
                if compact { 15.0 } else { 16.0 },
                move || second_active.get(),
            )
            .into_element()
        }));
    let items = dynamic(move || {
        view().p(px(4.0)).children([false, true].map(|down| {
            let selected = shell.clone();
            let is_preferred = computed(move || preferred.get() == down);
            let (command, icon, action) = direction(down);
            nsh_base::menu_item()
                .w_full()
                .h(px(30.0))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(7.0))
                .app_class(CONTROL_STATES)
                .checked(move || Some(is_preferred.get()))
                .role(AccessibilityRole::MenuItemRadio)
                .accessibility_label(action)
                .indicator(
                    view()
                        .w(px(12.0))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .child(when(is_preferred, || {
                            text("✓").text_color(|| color("iris"))
                        })),
                )
                .child(shell_glyph(icon, 16.0))
                .child(text(if down {
                    crate::i18n::text("workbenchchrome.stackVertically")
                } else {
                    crate::i18n::text("workbenchchrome.sideBySide")
                }))
                .on_select(move |_: &()| {
                    if !selected.modal.get() && selected.blocked(command).is_none() {
                        selected.remember_split_axis(down);
                        selected.run(command);
                    }
                })
        }))
    });
    if compact {
        let choose_accessible_direction = choose_direction.clone();
        let menu = nsh_base::context_menu()
            .open(move || Some(open.get()))
            .disabled(move || !can_choose_direction())
            .margin(px(5.0))
            .offset(px(5.0))
            .popup_class("w-[172px] rounded-xl")
            .popup_decoration(|_| local_glass_surface(px(12.0)))
            .trigger(
                primary
                    .window_drag(false)
                    .accessibility_state(move || AccessibilityState {
                        disabled: disabled(),
                        expanded: Some(open.get()),
                        has_popup: true,
                        ..Default::default()
                    })
                    .accessibility_actions(
                        ["expand", "collapse"]
                            .map(|name| AccessibilityActionDef {
                                name: name.into(),
                                label: None,
                            })
                            .to_vec(),
                    )
                    .on_accessibility_action(move |name: &str| match name {
                        "expand" => choose_accessible_direction(),
                        "collapse" => open.set(false),
                        _ => {}
                    })
                    .hint(move || {
                        SharedString::from(crate::i18n::format(
                            "split.direction",
                            &[("label", &direction(preferred.get()).2)],
                        ))
                    }),
            )
            .on_open_change(move |event: &nsh_base::ContextMenuEvents| {
                if let nsh_base::ContextMenuEvents::OpenChange(shown, _) = event {
                    open.set(*shown && !disabled());
                }
            })
            .child(items);
        return view()
            .w(px(OMNIBAR_SPLIT_SIZE))
            .h(px(OMNIBAR_SPLIT_SIZE))
            .flex_shrink_0()
            .child(menu);
    }
    let menu = nsh_base::menu()
        .open(move || Some(open.get()))
        .focus_first_on_programmatic_open(true)
        .align(Align::End)
        .margin(px(5.0))
        .offset(px(5.0))
        .popup_class("w-[172px] rounded-xl")
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .trigger(
            view()
                .w(px(20.0))
                .h(px(30.0))
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .app_class(CONTROL_STATES)
                .role(AccessibilityRole::Button)
                .label(|| crate::i18n::text("workbenchchrome.chooseSplitDirection"))
                .child(hints::with_label(
                    hints::Group::Title,
                    CHEVRON_DOWN_ICON,
                    || crate::i18n::text("workbenchchrome.chooseSplitDirection"),
                    "",
                    || true,
                ))
                .disabled(disabled)
                .child(crate::origami_icons::state_glyph(
                    CHEVRON_DOWN_ICON,
                    10.0,
                    move || open.get(),
                )),
        )
        .on_open_change(move |event: &nsh_base::MenuEvent| {
            if let nsh_base::MenuEvent::OpenChange(shown, _) = event {
                open.set(*shown && !disabled());
            }
        })
        .child(items);
    view()
        .w(px(SPLIT_CONTROL_WIDTH))
        .h(px(30.0))
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .child(primary.on_context_menu(move |_: &ContextMenuEvent| choose_direction()))
        .child(menu)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Checked, Core, EventKind, EventMask, EventPayload, MountItem, NodeId,
        PressEvent,
        desktop::{WindowMode, WindowPlacement, WindowState},
        element::JsEvent,
        input::{Press, context_menu_anchor, opens_context_menu},
        keymap::{Key, Modifiers},
    };
    use std::collections::{HashMap, HashSet};

    thread_local! {
        static AXIS: Cell<(Option<bool>, bool)> = const { Cell::new((None, false)) };
        static COMPACT_SPLIT: Cell<bool> = const { Cell::new(false) };
    }

    #[component]
    fn SplitControls() -> impl IntoElement {
        let shell = Shell::new();
        let document = shell.add_with_mode(NativeView::fixture("fixture"), None, Some(false));
        let state = shell.clone();
        effect(move || {
            assert!(Rc::ptr_eq(&state.primary().unwrap(), &document));
            let split = state.visible_split().map(|second| {
                assert_eq!(document.id, second.id);
                assert!(!Rc::ptr_eq(&document, &second));
                state.split_down.get()
            });
            AXIS.set((split, state.preferred_split.get()));
        });
        let close = shell.clone();
        let controls = if COMPACT_SPLIT.get() {
            omnibar_split_control(shell)
        } else {
            split_control(shell)
        };
        view().child(controls).child(
            nsh_base::button()
                .accessibility_label("结束测试分屏")
                .on_press(move |_: &()| close.leave_second_group()),
        )
    }

    #[derive(Default)]
    struct MountedControl {
        label: Option<Arc<str>>,
        role: AccessibilityRole,
        state: AccessibilityState,
        actions: Vec<AccessibilityActionDef>,
        events: EventMask,
    }

    #[derive(Default)]
    struct Controls {
        nodes: HashMap<NodeId, MountedControl>,
        check_marks: HashSet<NodeId>,
    }

    impl Controls {
        fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
            for _ in 0..6 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::ViewProps { id, props } => {
                                let control = self.nodes.entry(id).or_default();
                                control.label = props.accessibility.label;
                                control.role = props.accessibility.role;
                                control.state = props.accessibility.state;
                                control.actions = props.accessibility.actions;
                            }
                            MountItem::AccessibilityLabel { id, label } => {
                                self.nodes.entry(id).or_default().label = label;
                            }
                            MountItem::Events { id, events } => {
                                self.nodes.entry(id).or_default().events = events;
                            }
                            MountItem::Text { id, text, .. } => {
                                if text.visible_text() == "✓" {
                                    self.check_marks.insert(id);
                                } else {
                                    self.check_marks.remove(&id);
                                }
                            }
                            MountItem::Delete { id } => {
                                self.nodes.remove(&id);
                                self.check_marks.remove(&id);
                            }
                            _ => {}
                        }
                    }
                }
                let mut pending = Vec::new();
                core.take_events(&mut pending);
                for event in pending {
                    match event {
                        JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } => core.component_layout(host, id, &listener, frame),
                        JsEvent::Event(id, EventKind::Layout, payload) => {
                            core.component_event(id, EventKind::Layout, &payload);
                        }
                        _ => (),
                    }
                }
            }
        }

        fn named(&self, role: AccessibilityRole, label: &str) -> NodeId {
            self.nodes
                .iter()
                .find_map(|(&id, control)| {
                    (control.role == role && control.label.as_deref() == Some(label)).then_some(id)
                })
                .unwrap_or_else(|| panic!("{role:?} {label} is not mounted"))
        }

        fn expanded(&self) -> bool {
            let mut triggers = self.nodes.values().filter_map(|control| {
                (control.role == AccessibilityRole::Button && control.state.has_popup)
                    .then_some(control.state.expanded)
                    .flatten()
            });
            let expanded = triggers
                .next()
                .expect("split direction menu trigger mounted");
            assert!(triggers.next().is_none());
            expanded
        }

        fn radio(&self, down: bool) -> NodeId {
            self.named(AccessibilityRole::MenuItemRadio, direction(down).2)
        }

        fn assert_preferred_direction(&self, core: &Core<ApproxTextEngine>, preferred: bool) {
            assert!(self.expanded());
            for down in [false, true] {
                let radio = self.radio(down);
                let selected = down == preferred;
                assert_eq!(
                    self.nodes[&radio].state.checked,
                    Some(if selected {
                        Checked::True
                    } else {
                        Checked::False
                    })
                );
                let row = core.measure(radio).expect("mounted direction row");
                let marks = self
                    .check_marks
                    .iter()
                    .filter_map(|&id| core.measure(id))
                    .filter(|mark| {
                        let center_x = mark.page.x + mark.frame.size.width * 0.5;
                        let center_y = mark.page.y + mark.frame.size.height * 0.5;
                        mark.frame.size.width.0 > 0.0
                            && mark.frame.size.height.0 > 0.0
                            && center_x >= row.page.x
                            && center_x < row.page.x + row.frame.size.width
                            && center_y >= row.page.y
                            && center_y < row.page.y + row.frame.size.height
                    })
                    .count();
                assert_eq!(marks, usize::from(selected), "{:?}", direction(down).2);
            }
        }

        fn start_press(&self, core: &mut Core<ApproxTextEngine>, node: NodeId) -> Press<()> {
            let mut press = Press::new((), node, self.nodes[&node].events, None, 1);
            if let Some(kind) = press.press_in() {
                dispatch_press(core, node, kind);
            }
            press
        }

        fn hold(&self, core: &mut Core<ApproxTextEngine>, node: NodeId) -> Press<()> {
            let mut press = self.start_press(core, node);
            assert!(press.events.contains(EventKind::LongPress));
            press.long = true;
            dispatch_press(core, node, EventKind::LongPress);
            press
        }

        fn click(&self, core: &mut Core<ApproxTextEngine>, node: NodeId) {
            let press = self.start_press(core, node);
            release(core, press, true, 1);
        }
    }

    fn dispatch_press(core: &mut Core<ApproxTextEngine>, node: NodeId, kind: EventKind) {
        let target = core.measure(node).expect("mounted press target");
        let position = Point::new(
            target.frame.size.width * 0.5,
            target.frame.size.height * 0.5,
        );
        let event = EventPayload::Press(PressEvent {
            position,
            page_position: target.page + position,
            modifiers: Modifiers::default(),
            clicks: 1,
        });
        let heard = core.component_event(node, kind, &event);
        if matches!(kind, EventKind::Press | EventKind::LongPress) {
            assert!(heard);
        }
    }

    fn release(
        core: &mut Core<ApproxTextEngine>,
        mut press: Press<()>,
        inside: bool,
        expected: usize,
    ) {
        let node = press.node;
        let mut delivered = 0;
        for kind in press.press_out(inside) {
            dispatch_press(core, node, kind);
            delivered += usize::from(kind == EventKind::Press);
        }
        assert_eq!(delivered, expected);
    }

    #[test]
    fn split_hold_opens_menu_without_splitting_and_choice_sets_the_axis() {
        for compact in [false, true] {
            check_split_controls(compact);
        }
    }

    #[test]
    fn compact_split_accessibility_expands_and_collapses_without_splitting() {
        COMPACT_SPLIT.set(true);
        let size = Size::new(px(700.0), px(520.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let bounds = Bounds::new(Point::default(), size);
        let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        window.focused = true;
        core.set_environment(nsh_core::element::Environment {
            os: nsh_core::platform::Os::Windows,
            window: size,
            window_state: Some(window),
            ..Default::default()
        });
        core.mount_root(&nsh_core::element::Root::new::<SplitControls>(|| ()));
        let mut mounted = Controls::default();
        mounted.settle(&mut core);
        let trigger = mounted.named(AccessibilityRole::Button, direction(false).2);
        let trigger_props = &mounted.nodes[&trigger];
        assert!(
            trigger_props
                .events
                .contains(EventKind::AccessibilityAction)
        );
        for name in ["expand", "collapse"] {
            assert!(
                trigger_props
                    .actions
                    .iter()
                    .any(|action| action.name.as_ref() == name)
            );
        }
        assert!(!mounted.expanded());
        assert_eq!(AXIS.get(), (None, false));

        for (name, expanded) in [("expand", true), ("collapse", false), ("expand", true)] {
            assert!(core.component_event(
                trigger,
                EventKind::AccessibilityAction,
                &EventPayload::Map(vec![(
                    "actionName",
                    nsh_core::PayloadValue::Str(name.into()),
                )]),
            ));
            mounted.settle(&mut core);
            assert_eq!(mounted.expanded(), expanded);
            assert_eq!(AXIS.get(), (None, false));
            if expanded {
                mounted.assert_preferred_direction(&core, false);
            }
        }

        mounted.click(&mut core, mounted.radio(true));
        mounted.settle(&mut core);
        assert!(!mounted.expanded());
        assert_eq!(AXIS.get(), (Some(true), true));

        mounted.click(
            &mut core,
            mounted.named(AccessibilityRole::Button, "结束测试分屏"),
        );
        mounted.settle(&mut core);
        assert_eq!(AXIS.get(), (None, true));
        mounted.click(&mut core, trigger);
        mounted.settle(&mut core);
        assert!(!mounted.expanded());
        assert_eq!(AXIS.get(), (Some(true), true));
    }

    fn check_split_controls(compact: bool) {
        COMPACT_SPLIT.set(compact);
        let size = Size::new(px(700.0), px(520.0));
        let mut core = Core::new(ApproxTextEngine, size);
        let bounds = Bounds::new(Point::default(), size);
        let mut window = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        window.focused = true;
        let mut environment = nsh_core::element::Environment {
            os: nsh_core::platform::Os::Windows,
            window: size,
            window_state: Some(window.clone()),
            ..Default::default()
        };
        core.set_environment(environment.clone());
        core.mount_root(&nsh_core::element::Root::new::<SplitControls>(|| ()));
        let mut mounted = Controls::default();
        mounted.settle(&mut core);
        assert_eq!(AXIS.get(), (None, false));
        assert!(!mounted.expanded());
        let primary = mounted.named(AccessibilityRole::Button, direction(false).2);
        let target = core.measure(primary).unwrap();
        let width = if compact { 24.0 } else { 28.0 };
        let height = if compact { 24.0 } else { 30.0 };
        assert_eq!(target.frame.size, Size::new(px(width), px(height)));
        assert_eq!(
            mounted.nodes.values().any(|control| {
                control.role == AccessibilityRole::Button
                    && control.label.as_deref() == Some("选择拆分方向")
            }),
            !compact
        );
        let anchor = context_menu_anchor(target.frame.size, false);
        let keyboard =
            ContextMenuEvent::new(anchor, target.page + anchor, Modifiers::default(), None);
        let shift_f10 = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        for (menu_key, key, modifiers) in [
            (true, None, Modifiers::default()),
            (false, Some(Key::F(10)), shift_f10),
        ] {
            assert!(opens_context_menu(menu_key, key, modifiers));
            assert!(core.component_event(
                primary,
                EventKind::ContextMenu,
                &EventPayload::ContextMenu(keyboard),
            ));
            mounted.settle(&mut core);
            mounted.assert_preferred_direction(&core, false);
            assert_eq!(AXIS.get(), (None, false));
            let cancel = mounted
                .nodes
                .iter()
                .find_map(|(&node, control)| {
                    (control.role == AccessibilityRole::Menu
                        && control.events.contains(EventKind::Cancel))
                    .then_some(node)
                })
                .expect("split direction popup accepts Esc");
            assert!(core.component_event(cancel, EventKind::Cancel, &EventPayload::None));
            mounted.settle(&mut core);
            assert!(!mounted.expanded());
            assert_eq!(AXIS.get(), (None, false));
        }

        let held = mounted.hold(&mut core, primary);
        mounted.settle(&mut core);
        assert!(mounted.expanded());
        assert_eq!(AXIS.get(), (None, false));
        window.focused = false;
        environment.window_state = Some(window.clone());
        core.set_environment(environment.clone());
        mounted.settle(&mut core);
        assert!(!mounted.expanded());
        release(&mut core, held, false, 0);
        assert_eq!(AXIS.get(), (None, false));
        window.focused = true;
        environment.window_state = Some(window);
        core.set_environment(environment);
        mounted.settle(&mut core);
        assert!(!mounted.expanded());

        for down in [true, false] {
            let held = mounted.hold(&mut core, primary);
            mounted.settle(&mut core);
            release(&mut core, held, true, 0);
            mounted.settle(&mut core);
            assert_eq!(AXIS.get(), (None, !down));
            mounted.assert_preferred_direction(&core, !down);
            let target = mounted.radio(down);
            if down {
                assert!(
                    mounted.nodes[&target]
                        .events
                        .contains(EventKind::AccessibilityAction)
                );
                assert!(core.component_event(
                    target,
                    EventKind::AccessibilityAction,
                    &EventPayload::Map(vec![(
                        "actionName",
                        nsh_core::PayloadValue::Str("activate".into()),
                    )]),
                ));
            } else {
                mounted.click(&mut core, target);
            }
            mounted.settle(&mut core);
            assert!(!mounted.expanded());
            assert_eq!(AXIS.get(), (Some(down), down));

            let close = mounted.named(AccessibilityRole::Button, "结束测试分屏");
            mounted.click(&mut core, close);
            mounted.settle(&mut core);
            assert_eq!(AXIS.get(), (None, down));
            // The radio item can still be mounted during the exit transition.
            // A short press must target the toolbar button with the new label.
            assert_eq!(
                mounted.named(AccessibilityRole::Button, direction(down).2),
                primary
            );
            mounted.click(&mut core, primary);
            mounted.settle(&mut core);
            assert_eq!(AXIS.get(), (Some(down), down));
            assert!(!mounted.expanded());

            mounted.click(&mut core, close);
            mounted.settle(&mut core);
            assert_eq!(AXIS.get(), (None, down));
        }
        if compact {
            let secondary_click = ContextMenuEvent::new(
                anchor,
                target.page + anchor,
                Modifiers::default(),
                Some(nsh_core::PointerType::Mouse),
            );
            assert!(core.component_event(
                primary,
                EventKind::ContextMenu,
                &EventPayload::ContextMenu(secondary_click),
            ));
        } else {
            mounted.click(
                &mut core,
                mounted.named(AccessibilityRole::Button, "选择拆分方向"),
            );
        }
        mounted.settle(&mut core);
        mounted.assert_preferred_direction(&core, false);
        assert_eq!(AXIS.get(), (None, false));
    }
}

pub(super) fn active_pane_marker(shell: Rc<Shell>, second: bool) -> impl IntoElement {
    when(
        move || {
            shell.visible_split().is_some()
                && shell.second_active.get() == second
                && !shell.settings_active()
        },
        || {
            view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .h(px(2.0))
                .bg(|| color("iris"))
                .pointer_events(PointerEvents::None)
        },
    )
}
