use super::*;
use nsh_core::{ContextMenuEvent, overlay::Align};

const SPLIT_DOWN_ICON: &str = "M3 5h18v14H3zM3 12h18";
const SPLIT_RIGHT: &str = "texzi.group.splitRight";
const SPLIT_DOWN: &str = "texzi.group.splitDown";

fn direction(down: bool) -> (&'static str, &'static str, &'static str) {
    if down {
        (SPLIT_DOWN, SPLIT_DOWN_ICON, "向下拆分编辑组")
    } else {
        (SPLIT_RIGHT, SPLIT_ICON, "向右拆分编辑组")
    }
}

pub(super) fn split_control(shell: Rc<Shell>) -> impl IntoElement {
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
    let split = shell.split;
    let settings_pane = shell.settings_pane;
    let handoff = shell.handoff_pending;
    let disabled =
        move || split.with(Option::is_some) || settings_pane.with(Option::is_some) || handoff.get();
    let click = shell.clone();
    let held = shell.clone();
    let choose_direction = move || {
        let command = direction(preferred.get_untracked()).0;
        if !disabled() && !held.modal.get() && held.blocked(command).is_none() {
            open.set(true);
        }
    };
    let context_direction = choose_direction.clone();
    let primary = view()
        .h(px(30.0))
        .w(px(28.0))
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .app_class(CONTROL_STATES)
        .role(AccessibilityRole::Button)
        .focusable(true)
        .label(move || direction(preferred.get()).2)
        .disabled(disabled)
        .on_long_press(choose_direction)
        .on_context_menu(move |_: &ContextMenuEvent| context_direction())
        .on_press(move || {
            if !open.get_untracked() && !click.modal.get() {
                click.run(direction(preferred.get_untracked()).0);
            }
        })
        .child(dynamic(move || {
            shell_glyph(direction(preferred.get()).1, 16.0).into_element()
        }));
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
                .label("选择拆分方向")
                .disabled(disabled)
                .child(shell_glyph(CHEVRON_DOWN_ICON, 10.0)),
        )
        .on_open_change(move |event: &nsh_base::MenuEvent| {
            if let nsh_base::MenuEvent::OpenChange(shown, _) = event {
                open.set(*shown && !disabled());
            }
        })
        .child(dynamic(move || {
            view().p(px(4.0)).children([false, true].map(|down| {
                let selected = shell.clone();
                let (command, icon, action) = direction(down);
                nsh_base::menu_item()
                    .w_full()
                    .h(px(30.0))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(7.0))
                    .app_class(CONTROL_STATES)
                    .checked(move || Some(preferred.get() == down))
                    .role(AccessibilityRole::MenuItemRadio)
                    .accessibility_label(action)
                    .indicator(text("✓").text_color(|| color("iris")))
                    .child(shell_glyph(icon, 16.0))
                    .child(text(if down { "上下堆叠" } else { "左右并列" }))
                    .on_select(move |_: &()| {
                        if !selected.modal.get() && selected.blocked(command).is_none() {
                            selected.remember_split_axis(down);
                            selected.run(command);
                        }
                    })
            }))
        }));
    view()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .mr(px(4.0))
        .child(primary)
        .child(menu)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId,
        desktop::{WindowMode, WindowPlacement, WindowState},
    };
    use std::collections::HashMap;

    thread_local! {
        static AXIS: Cell<(Option<bool>, bool)> = const { Cell::new((None, false)) };
        static MENU_SHOWN: Cell<Option<bool>> = const { Cell::new(None) };
    }

    #[component]
    fn SplitControls() -> impl IntoElement {
        let shell = Shell::new();
        shell.add_with_mode(NativeView::fixture("fixture"), None, Some(false));
        let state = shell.clone();
        effect(move || {
            AXIS.set((
                state.visible_split().map(|_| state.split_down.get()),
                state.preferred_split.get(),
            ));
        });
        let close = shell.clone();
        view().child(split_control(shell)).child(
            nsh_base::button()
                .accessibility_label("结束测试分屏")
                .on_press(move |_: &()| close.leave_second_group()),
        )
    }

    fn settle(
        core: &mut Core<ApproxTextEngine>,
        labels: &mut HashMap<String, NodeId>,
    ) -> Option<NodeId> {
        let mut cancel = None;
        for _ in 0..6 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props } => {
                            if let Some(label) = props.accessibility.label {
                                if label.as_ref() == "选择拆分方向" {
                                    MENU_SHOWN.set(props.accessibility.state.expanded);
                                }
                                labels.insert(label.to_string(), id);
                            }
                        }
                        MountItem::AccessibilityLabel {
                            id,
                            label: Some(label),
                        } => {
                            labels.retain(|_, target| *target != id);
                            labels.insert(label.to_string(), id);
                        }
                        MountItem::Delete { id } => labels.retain(|_, target| *target != id),
                        MountItem::Events { id, events } if events.contains(EventKind::Cancel) => {
                            cancel = Some(id);
                        }
                        _ => {}
                    }
                }
            }
        }
        cancel
    }

    #[test]
    fn split_hold_opens_menu_without_splitting_and_choice_sets_the_axis() {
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
        MENU_SHOWN.set(None);
        core.set_environment(environment.clone());
        core.mount_root(&nsh_core::element::Root::new::<SplitControls>(|| ()));
        let mut labels = HashMap::new();
        settle(&mut core, &mut labels);
        assert_eq!(AXIS.get(), (None, false));
        let primary = labels["向右拆分编辑组"];
        let mut menu_cancel = None;
        for shift in [false, true] {
            let mut gesture = ContextMenuEvent::default();
            gesture.modifiers.shift = shift;
            assert!(core.component_event(
                primary,
                EventKind::ContextMenu,
                &EventPayload::ContextMenu(gesture),
            ));
            menu_cancel = settle(&mut core, &mut labels).or(menu_cancel);
            let cancel = menu_cancel.expect("split direction popup accepts Esc");
            assert!(labels.contains_key("向下拆分编辑组"));
            assert_eq!(AXIS.get(), (None, false));
            assert!(core.component_event(cancel, EventKind::Cancel, &EventPayload::None));
            settle(&mut core, &mut labels);
            assert_eq!(AXIS.get(), (None, false));
        }
        assert!(core.component_event(primary, EventKind::LongPress, &EventPayload::None));
        settle(&mut core, &mut labels);
        assert_eq!(MENU_SHOWN.get(), Some(true));
        window.focused = false;
        environment.window_state = Some(window.clone());
        core.set_environment(environment.clone());
        settle(&mut core, &mut labels);
        assert_eq!(MENU_SHOWN.get(), Some(false));
        assert_eq!(AXIS.get(), (None, false));
        window.focused = true;
        environment.window_state = Some(window);
        core.set_environment(environment);
        settle(&mut core, &mut labels);
        assert_eq!(MENU_SHOWN.get(), Some(false));
        assert!(core.component_event(primary, EventKind::LongPress, &EventPayload::None));
        settle(&mut core, &mut labels);
        assert_eq!(AXIS.get(), (None, false));
        assert!(core.component_event(
            labels["向下拆分编辑组"],
            EventKind::Press,
            &EventPayload::None
        ));
        settle(&mut core, &mut labels);
        assert_eq!(AXIS.get(), (Some(true), true));
        assert!(core.component_event(
            labels["结束测试分屏"],
            EventKind::Press,
            &EventPayload::None
        ));
        settle(&mut core, &mut labels);
        assert_eq!(AXIS.get(), (None, true));
        assert!(core.component_event(
            labels["向下拆分编辑组"],
            EventKind::Press,
            &EventPayload::None
        ));
        settle(&mut core, &mut labels);
        assert_eq!(AXIS.get(), (Some(true), true));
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
