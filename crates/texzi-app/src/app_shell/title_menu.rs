//! The workbench's application menus, anchored below their title buttons.
use super::*;

const CHEVRON_RIGHT: &str = "chevron-right";
const POPUP_WIDTH: f32 = 176.0;
const COMPACT_SUBMENU_WIDTH: f32 = 160.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Selection {
    Root,
    Group(MenuGroup),
}

pub(super) fn bind_group_navigation(shell: Rc<Shell>) {
    effect(move || {
        if shell.compact_menu() || shell.zen.get() || shell.modal.get() {
            return;
        }
        let Some(Selection::Group(group)) = shell.open_title_menu.get() else {
            return;
        };
        let groups = MenuGroup::ALL;
        let index = groups
            .iter()
            .position(|candidate| *candidate == group)
            .unwrap();
        for (key, step) in [("left", groups.len() - 1), ("right", 1)] {
            let shell = shell.clone();
            let next = groups[(index + step) % groups.len()];
            on_key_with(
                key,
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    repeat: false,
                    ..Default::default()
                },
                move |_| shell.show_title_menu(Some(next)),
            );
        }
    });
}

pub(super) fn open(shell: &Rc<Shell>, selection: Selection) {
    let previous = shell.open_title_menu.get_untracked();
    if previous == Some(selection) {
        return;
    }
    let from_quick = is_quick_panel(&shell.panel.get_untracked());
    let quick_generation = shell.quick_generation.get();
    if from_quick {
        shell.close_panel();
    }
    let compact = shell.compact_menu();
    let previous_target = shell.title_menu_target.get_untracked();
    if previous.is_some() {
        // Even File → F10 uses the same trigger. Close that popup before
        // presenting different items so the new level receives fresh focus.
        shell.open_title_menu.set(None);
    }
    let generation = shell.title_menu_generation.get().wrapping_add(1);
    shell.title_menu_generation.set(generation);
    let host = shell.draft_dialog_host.node();
    let owner = shell.owner.clone();
    let shell = shell.clone();
    owner.run(|| {
        spawn(async move {
            if previous.is_some() || from_quick {
                let _ = next_frame().await;
            }
            let target = match (previous_target, host) {
                (Some(target), _) => Some(target),
                (None, Some(host)) => {
                    run_on_main_thread(move || nsh_platform_windows::focused_text_menu_target(host))
                        .await
                        .ok()
                        .flatten()
                }
                (None, None) => None,
            };
            if shell.title_menu_generation.get() == generation
                && (!from_quick || shell.quick_generation.get() == quick_generation)
                && shell.compact_menu() == compact
                && !shell.zen.get()
                && !shell.modal.get()
                && !shell.current().is_some_and(|doc| doc.gate.busy())
            {
                shell.title_menu_target.set(target);
                shell.open_title_menu.set(Some(selection));
            }
        });
    });
}

fn close(shell: &Shell) -> (u64, Option<nsh_platform_windows::TextMenuTarget>) {
    let target = shell.title_menu_target.get_untracked();
    let generation = shell.title_menu_generation.get().wrapping_add(1);
    shell.title_menu_generation.set(generation);
    shell.open_title_menu.set(None);
    shell.title_menu_target.set(None);
    (generation, target)
}

pub(super) fn dismiss(shell: &Rc<Shell>) {
    let (generation, target) = close(shell);
    if let Some(target) = target {
        finish(shell, generation, target, None);
    }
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
                shell.title_menu_generation.get() == generation
                    && shell.open_title_menu.with(Option::is_none)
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

pub(super) fn anchored(shell: Rc<Shell>, icon: impl IntoElement) -> impl IntoElement {
    let selection = shell.open_title_menu;
    let open = move || selection.with(Option::is_some);
    let trigger = view()
        .w(px(TITLE_ICON_WIDTH))
        .h(px(27.0))
        .items_center()
        .justify_center()
        .app_class(CONTROL_STATES)
        .rounded(px(7.0))
        .style_when(open, |style| style.bg(|| color("selected-bg")))
        // Pointer users keep the editor focus until the menu records it.
        .focusable(false)
        .window_drag(false)
        .role(AccessibilityRole::Button)
        .label(crate::i18n::text("titlemenu.menu"))
        .child(icon);
    let toggle = shell.clone();
    let layout = shell.clone();
    nsh_base::menu()
        .open(move || Some(open()))
        .focus_first_on_programmatic_open(true)
        .offset(px(5.0))
        .margin(px(5.0))
        .popup_class(move || {
            let width = if selection.get() == Some(Selection::Root) {
                // Keep the next level inside the same workbench without
                // covering the parent rows or their right-pointing arrows.
                (layout.content_width() - TITLE_ICON_WIDTH - COMPACT_SUBMENU_WIDTH - 12.0)
                    .clamp(96.0, POPUP_WIDTH)
            } else {
                POPUP_WIDTH
            };
            Some(SharedString::from(format!(
                "w-[{}px] rounded-xl",
                width.floor() as u16
            )))
        })
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .trigger(trigger)
        .on_open_change(move |event: &nsh_base::MenuEvent| {
            if let nsh_base::MenuEvent::OpenChange(requested, reason) = event {
                if *requested {
                    toggle.show_title_menu(None);
                } else if open() {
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
            Selection::Root => Some(root_items(shell.clone(), shell.compact_menu())),
            Selection::Group(group) => Some(group_items(shell.clone(), group)),
        }))
}

// The native receiver is opaque. A mounted test without an HWND can supply
// its own editor body instead, and observe the resulting Core focus command.
#[cfg(test)]
thread_local! {
    pub(super) static TEST_SAVE_BODY: Cell<Option<nsh_core::NodeId>> = const { Cell::new(None) };
}

enum EditorReceiver {
    Native(nsh_platform_windows::TextMenuTarget),
    #[cfg(test)]
    Mounted,
}

fn select_editor_command(shell: &Rc<Shell>, id: &str) {
    let save = id == "texzi.file.save";
    debug_assert!(save || id == crate::native_menu::TYPEWRITER_COMMAND);
    let (generation, target) = close(shell);
    shell.run_checked(id, |shell| {
        let was_saving = shell.saving_explicitly.get();
        shell.run_ready(id);
        let Some(doc) = shell.current() else { return };
        let Some(body) = doc.body.node() else { return };
        let path = doc.path.get();
        // Folder search can remain beside a focused document. Preserve that
        // exact layout, but never reclaim focus over a newly opened panel.
        let panel = shell.panel.get();
        if (save && (was_saving || path.is_none()))
            || !matches!(panel.as_str(), "" | "folder")
            || doc.pending_mode.get().is_some()
        {
            return;
        }
        let receiver = match target {
            Some(target) => EditorReceiver::Native(target),
            #[cfg(test)]
            None if TEST_SAVE_BODY.take() == Some(body) => EditorReceiver::Mounted,
            None => return,
        };
        let rich = doc.displayed_rich();
        let second = shell.second_active.get();
        let quick = shell.quick_generation.get();
        let shell = Rc::clone(shell);
        spawn(async move {
            let _ = next_frame().await;
            if shell.title_menu_generation.get() != generation
                || shell.open_title_menu.get().is_some()
                || shell.quick_generation.get() != quick
                || shell.panel.get() != panel
                || shell.modal.get()
                || shell.handoff_pending.get()
                || shell.window.state().is_some_and(|w| !w.focused)
                || shell.second_active.get() != second
                || shell
                    .current()
                    .is_none_or(|current| !Rc::ptr_eq(&doc, &current))
                || doc.body.node() != Some(body)
                || doc.pending_mode.get().is_some()
                || doc.displayed_rich() != rich
                || doc.gate.busy()
                || doc.controls.open()
                || doc.path.get() != path
            {
                return;
            }
            match receiver {
                EditorReceiver::Native(target) => {
                    let _ = run_on_main_thread(move || target.restore_saved_editor(body)).await;
                }
                #[cfg(test)]
                EditorReceiver::Mounted if !rich => {
                    doc.reference.api::<EditorApi>().unwrap().focus()
                }
                #[cfg(test)]
                EditorReceiver::Mounted => doc
                    .rich_reference
                    .api::<nsh_base::rich_editor::view::RichEditorApi>()
                    .unwrap()
                    .focus(),
            }
        });
    });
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

fn root_items(shell: Rc<Shell>, compact: bool) -> AnyElement {
    let files = shell.clone();
    let search = shell.clone();
    let toolbox = shell.clone();
    let outline = shell.clone();
    let settings = shell.clone();
    menu_surface()
        .children(MenuGroup::ALL.into_iter().map(|group| {
            let shell = shell.clone();
            let label = group.title();
            nsh_base::submenu()
                .offset(px(4.0))
                .when(compact, |menu| menu.popup_class("w-[160px] rounded-xl"))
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
        .child(compact.then(separator))
        .child(compact.then(|| {
            item(
                crate::i18n::text("titlemenu.explorer"),
                None,
                false,
                true,
                move || files.toggle_files(),
            )
        }))
        .child(
            (compact && shell.blocked("texzi.find.inFolder").is_none()).then(|| {
                item(
                    crate::i18n::text("titlemenu.folderSearch"),
                    None,
                    false,
                    true,
                    move || search.run("texzi.find.inFolder"),
                )
            }),
        )
        .child(compact.then(|| {
            item(
                crate::i18n::text("titlemenu.textToolbox"),
                None,
                false,
                true,
                move || toolbox.toggle_toolbox(),
            )
        }))
        .child(
            (compact && shell.blocked(crate::native_menu::OUTLINE_COMMAND).is_none()).then(|| {
                item(
                    crate::i18n::text("titlemenu.toggleOutlineOrMinimap"),
                    None,
                    false,
                    true,
                    move || outline.run(crate::native_menu::OUTLINE_COMMAND),
                )
            }),
        )
        .child(compact.then(|| {
            item(
                crate::i18n::text("common.settings"),
                None,
                false,
                true,
                move || settings.show_settings(),
            )
        }))
        .into_element()
}

fn group_items(shell: Rc<Shell>, group: MenuGroup) -> AnyElement {
    let commands = shell.settings.app_shortcuts().commands();
    if group == MenuGroup::Mode {
        use super::writing_modes::Mode;
        return menu_surface()
            .children(Mode::ALL.map(|mode| {
                let id = mode.command();
                let command = commands
                    .iter()
                    .find(|command| command.id == id)
                    .expect("writing mode command");
                let status = shell.clone();
                let run = shell.clone();
                let selected = move || status.writing_mode_active(mode);
                let mark = selected.clone();
                let icon_state = selected.clone();
                let unavailable = shell.blocked(id);
                let name = mode.label();
                nsh_base::menu_item()
                    .accessibility_label(name)
                    .accessibility_description(unavailable.clone().map(SharedString::from))
                    .checked(move || Some(selected()))
                    .disabled(unavailable.is_some())
                    .rounded(px(7.0))
                    .app_class(CONTROL_STATES)
                    .child(
                        row()
                            .child(crate::origami_icons::state_glyph(
                                mode.icon(),
                                16.0,
                                icon_state,
                            ))
                            .child(row_label(name))
                            .child(
                                view()
                                    .w(px(14.0))
                                    .items_center()
                                    .child(when(mark, || text("✓"))),
                            )
                            .child(
                                text(
                                    crate::native_menu::displayed_key(command)
                                        .unwrap_or_default()
                                        .to_owned(),
                                )
                                .text_size(px(10.0)),
                            ),
                    )
                    // Only this toggle leaves the original editor in place.
                    // Take its receiver before normal Select dismissal clears it.
                    .close_on_select(mode != Mode::Typewriter)
                    .on_select(move |_: &()| {
                        if mode == Mode::Typewriter {
                            select_editor_command(&run, id);
                        } else {
                            run.run(id);
                        }
                    })
            }))
            .into_element();
    }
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
            let disabled = role.is_some() && shell.title_menu_target.with(Option::is_none);
            items.push(
                item(
                    command.name.clone(),
                    shortcut,
                    disabled,
                    role.is_none() && id != "texzi.file.save",
                    move || {
                        if let Some(role) = role {
                            let (generation, target) = close(&run);
                            if let Some(target) = target {
                                finish(&run, generation, target, Some(role));
                            }
                        } else if id == "texzi.file.save" {
                            select_editor_command(&run, id);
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
