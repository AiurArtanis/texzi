//! The compact workbench's application menu, anchored below its title button.
use super::*;

const CHEVRON_RIGHT: &str = "M10 6l6 6-6 6";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Selection {
    Root,
    Group(MenuGroup),
}

pub(super) fn open(shell: &Rc<Shell>, selection: Selection) {
    if shell.compact_title_menu.with(Option::is_some) {
        shell.compact_title_menu.set(Some(selection));
        return;
    }
    let generation = shell.compact_menu_generation.get().wrapping_add(1);
    shell.compact_menu_generation.set(generation);
    let host = shell.draft_dialog_host.node();
    let owner = shell.owner.clone();
    let shell = shell.clone();
    owner.run(|| {
        spawn(async move {
            let target = match host {
                Some(host) => {
                    run_on_main_thread(move || nsh_platform_windows::focused_text_menu_target(host))
                        .await
                        .ok()
                        .flatten()
                }
                None => None,
            };
            if shell.compact_menu_generation.get() == generation
                && shell.compact_menu()
                && !shell.zen.get()
                && !shell.modal.get()
                && !shell.current().is_some_and(|doc| doc.gate.busy())
            {
                shell.compact_menu_target.set(target);
                shell.compact_title_menu.set(Some(selection));
            }
        });
    });
}

pub(super) fn close(shell: &Shell) -> (u64, Option<nsh_platform_windows::TextMenuTarget>) {
    let target = shell.compact_menu_target.get_untracked();
    let generation = shell.compact_menu_generation.get().wrapping_add(1);
    shell.compact_menu_generation.set(generation);
    shell.compact_title_menu.set(None);
    shell.compact_menu_target.set(None);
    (generation, target)
}

fn finish(
    shell: &Rc<Shell>,
    generation: u64,
    target: nsh_platform_windows::TextMenuTarget,
    role: Option<nsh_core::desktop::MenuRole>,
) {
    let owner = shell.owner.clone();
    let shell = shell.clone();
    owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            let current = || {
                shell.compact_menu_generation.get() == generation
                    && shell.compact_title_menu.with(Option::is_none)
                    && !shell.modal.get()
            };
            if !current() {
                return;
            }
            let restored =
                run_on_main_thread(move || nsh_platform_windows::finish_text_menu(target, None))
                    .await
                    .unwrap_or(false);
            if restored && let Some(role) = role {
                // Focusing the editor makes Core mount its focused bindings.
                let _ = next_frame().await;
                if current() {
                    let _ = run_on_main_thread(move || {
                        nsh_platform_windows::finish_text_menu(target, Some(role))
                    })
                    .await;
                }
            }
        });
    });
}

pub(super) fn compact(shell: Rc<Shell>) -> impl IntoElement {
    let selection = shell.compact_title_menu;
    let trigger = view()
        .w(px(TITLE_MENU_WIDTH))
        .h(px(27.0))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(3.0))
        .app_class(CONTROL_STATES)
        .rounded(px(7.0))
        .bg(move || {
            color(if selection.with(Option::is_some) {
                "selected-bg"
            } else {
                "paper-subtle"
            })
        })
        .text_color(|| color("control-text"))
        // Pointer users keep the editor focus until the menu records it.
        .focusable(false)
        .window_drag(false)
        .role(AccessibilityRole::Button)
        .label("菜单")
        .child(text("菜单").text_size(px(font_size("label"))))
        .child(shell_glyph(CHEVRON_DOWN_ICON, 10.0));
    let toggle = shell.clone();
    nsh_base::menu()
        .open(move || Some(selection.with(Option::is_some)))
        .focus_first_on_programmatic_open(true)
        .offset(px(5.0))
        .margin(px(5.0))
        .popup_class("w-[176px] rounded-xl")
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .trigger(trigger)
        .on_open_change(move |event: &nsh_base::MenuEvent| {
            if let nsh_base::MenuEvent::OpenChange(open, reason) = event {
                if *open {
                    toggle.show_title_menu(None);
                } else {
                    let (generation, target) = close(&toggle);
                    if matches!(
                        reason,
                        nsh_base::OpenChangeReason::Cancel
                            | nsh_base::OpenChangeReason::TriggerPress
                    ) && let Some(target) = target
                    {
                        finish(&toggle, generation, target, None);
                    }
                }
            }
        })
        .child(dynamic(move || match selection.get()? {
            Selection::Root => Some(root_items(shell.clone())),
            Selection::Group(group) => Some(group_items(shell.clone(), group)),
        }))
}

fn menu_surface() -> View {
    view().w_full().p(px(6.0)).gap(px(2.0))
}

fn row() -> View {
    view()
        .h(px(27.0))
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(6.0))
        .text_size(px(font_size("meta")))
}

fn row_label(label: impl Into<SharedString>) -> impl IntoElement {
    text(label.into())
        .flex_1()
        .min_w(px(0.0))
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
}

fn item(
    name: impl Into<SharedString>,
    shortcut: Option<String>,
    disabled: bool,
    close_on_select: bool,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    let name = name.into();
    nsh_base::menu_item()
        .accessibility_label(name.clone())
        .disabled(disabled)
        .close_on_select(close_on_select)
        .rounded(px(7.0))
        .app_class(CONTROL_STATES)
        .child(row().child(row_label(name)).child(shortcut.map(|key| {
            text(key)
                .flex_shrink_0()
                .text_color(secondary_foreground)
                .text_size(px(10.0))
        })))
        .on_select(move |_: &()| run())
}

fn separator() -> impl IntoElement {
    nsh_base::menu_separator()
        .h(px(1.0))
        .mx(px(6.0))
        .my(px(3.0))
        .bg(divider)
}

fn root_items(shell: Rc<Shell>) -> AnyElement {
    let files = shell.clone();
    let search = shell.clone();
    let settings = shell.clone();
    menu_surface()
        .children(MenuGroup::ALL.into_iter().map(|group| {
            let shell = shell.clone();
            let label = group.label().split_once('(').unwrap().0;
            nsh_base::submenu()
                .offset(px(4.0))
                .trigger(
                    row()
                        .label(label)
                        .rounded(px(7.0))
                        .app_class(CONTROL_STATES)
                        .child(row_label(label))
                        .child(shell_glyph(CHEVRON_RIGHT, 10.0)),
                )
                .child(dynamic(move || group_items(shell.clone(), group)))
        }))
        .child(separator())
        .child(item("资源管理器", None, false, true, move || {
            files.toggle_files()
        }))
        .child(shell.blocked("texzi.find.inFolder").is_none().then(|| {
            item("文件夹搜索", None, false, true, move || {
                search.run("texzi.find.inFolder")
            })
        }))
        .child(item("设置", None, false, true, move || {
            settings.show_settings()
        }))
        .into_element()
}

fn group_items(shell: Rc<Shell>, group: MenuGroup) -> AnyElement {
    let commands = crate::native_menu::commands();
    let mut items = Vec::new();
    let mut separator_pending = false;
    for &id in group.commands() {
        if id.is_empty() {
            separator_pending = !items.is_empty();
        } else if shell.blocked(id).is_none() {
            if std::mem::take(&mut separator_pending) {
                items.push(separator().into_element());
            }
            let command = commands
                .iter()
                .find(|command| command.id == id)
                .expect("known command");
            let shortcut = crate::native_menu::displayed_key(command).map(str::to_owned);
            let run = shell.clone();
            let role = crate::native_menu::role(id);
            let disabled = role.is_some() && shell.compact_menu_target.with(Option::is_none);
            items.push(
                item(
                    command.name.clone(),
                    shortcut,
                    disabled,
                    role.is_none(),
                    move || {
                        if let Some(role) = role {
                            let (generation, target) = close(&run);
                            if let Some(target) = target {
                                finish(&run, generation, target, Some(role));
                            }
                        } else {
                            run.run(id);
                        }
                    },
                )
                .into_element(),
            );
        }
    }
    menu_surface().children(items).into_element()
}
