//! Application frame commands. Only explicitly mounted chrome hit areas
//! get this context menu.

use super::*;

#[derive(Clone, Copy)]
enum Action {
    Command(&'static str),
    Blitz,
    Layout(&'static str),
}

impl Action {
    fn blocked(self, shell: &Shell) -> Option<String> {
        match self {
            Self::Command("texzi.folder.close") if shell.root.with(Option::is_none) => {
                Some(crate::i18n::text("framecontext.noWorkspaceOpen").into())
            }
            Self::Command(command) => shell.blocked(command),
            _ => None,
        }
    }

    fn select(self, shell: &Rc<Shell>) {
        if shell.modal.get() || self.blocked(shell).is_some() {
            return;
        }
        match self {
            Self::Command(command) => shell.run(command),
            Self::Blitz => shell.blitz.open_internal(),
            Self::Layout(layout) => {
                if !shell
                    .settings
                    .apply(settings::WORKBENCH_LAYOUT, None, Some(layout.into()))
                {
                    shell
                        .notice
                        .set(shell.settings.error.get().unwrap_or_default());
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Entry {
    title: &'static str,
    key: &'static str,
    icon: &'static str,
    action: Action,
}

use Action::{Blitz, Command, Layout};

const fn entry(
    title: &'static str,
    key: &'static str,
    icon: &'static str,
    action: Action,
) -> Entry {
    Entry {
        title,
        key,
        icon,
        action,
    }
}

const SECTIONS: &[&[Entry]] = &[
    &[
        entry(
            "framecontext.newFile",
            "Ctrl+N",
            "file-plus",
            Command("texzi.file.new"),
        ),
        entry(
            "framecontext.openFile",
            "Ctrl+O",
            "markdown-doc",
            Command("texzi.file.open"),
        ),
        entry(
            "framecontext.openFolder",
            "Ctrl+Shift+O",
            "folder-open",
            Command("texzi.folder.open"),
        ),
    ],
    &[
        entry("framecontext.blitz", "", "blitz-bolt", Blitz),
        entry(
            "spotlight.title",
            "Ctrl+K",
            "command",
            Command("texzi.navigation.spotlight"),
        ),
        entry(
            "framecontext.splitEditorRight",
            "Ctrl+\\",
            "split-view",
            Command("texzi.group.splitRight"),
        ),
    ],
    &[
        entry(
            "framecontext.modernLayout",
            "",
            "layout-modern",
            Layout("modern"),
        ),
        entry(
            "framecontext.bookshelfLayout",
            "",
            "layout-bookshelf",
            Layout("bookshelf"),
        ),
        entry(
            "framecontext.toggleSidebar",
            "Ctrl+[",
            "sidebar-toggle",
            Command("texzi.sidebar.toggle"),
        ),
        entry(
            "framecontext.zenMode",
            "F11",
            "zen-focus",
            Command("texzi.view.toggleZen"),
        ),
    ],
    &[
        entry(
            "framecontext.appearanceAndSettings",
            "Ctrl+,",
            "settings",
            Command("texzi.settings.open"),
        ),
        entry(
            "framecontext.closeWorkspace",
            "",
            "close",
            Command("texzi.folder.close"),
        ),
    ],
];

pub(super) fn region(shell: Rc<Shell>, trigger: View) -> impl IntoElement {
    let blocked = shell.clone();
    let restore = shell.clone();
    let focus_epoch = stored(None::<u64>);
    let description = crate::origami::local_glass_description("muted-readable");
    nsh_base::context_menu()
        .disabled(move || blocked.zen.get() || blocked.escape_blocked())
        .popup_class("w-[224px] rounded-[12px]")
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .margin(px(6.0))
        .trigger(trigger)
        .on_open_change(move |event: &nsh_base::ContextMenuEvents| {
            if let nsh_base::ContextMenuEvents::OpenChange(open, reason) = event {
                let epoch = restore.goto_line.focus_epoch();
                if *open {
                    focus_epoch.replace(Some(epoch));
                } else if focus_epoch.replace(None) == Some(epoch)
                    && matches!(
                        reason,
                        nsh_base::OpenChangeReason::Cancel
                            | nsh_base::OpenChangeReason::BackdropPress
                    )
                {
                    // An outside press owns its new target. Keyboard dismissal
                    // restores the page once, while this menu still owns the focus intent.
                    restore.focus_active_page();
                }
            }
        })
        .child(dynamic(move || {
            let height = shell.content_height();
            let mut list = view().p(px(5.0));
            for (index, section) in SECTIONS.iter().enumerate() {
                if index != 0 {
                    list = list.child(
                        view()
                            .h(px(1.0))
                            .my(px(3.0))
                            .bg(|| color("divider-hairline")),
                    );
                }
                for Entry {
                    title,
                    key,
                    icon,
                    action,
                } in section.iter().copied()
                {
                    let title = crate::i18n::text(title);
                    let shell = shell.clone();
                    let available = shell.clone();
                    let icon_shell = shell.clone();
                    let modifier = if matches!(action, Blitz) {
                        shell
                            .preference(settings::BLITZ_SHORTCUT)
                            .as_str()
                            .map(crate::native_menu::shortcut_label)
                            .unwrap_or_default()
                    } else {
                        key.into()
                    };
                    let checked = match action {
                        Layout(layout) => {
                            Some(shell.preference(settings::WORKBENCH_LAYOUT) == layout)
                        }
                        _ => None,
                    };
                    let reason = action.blocked(&shell);
                    let accessible = reason
                        .as_ref()
                        .map_or_else(|| title.to_owned(), |reason| format!("{title} · {reason}"));
                    let row = nsh_base::menu_item()
                        .accessibility_label(accessible)
                        .disabled(move || action.blocked(&available).is_some())
                        .h(px(30.0))
                        .px(px(6.0))
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .rounded(px(5.0))
                        .app_class(CONTROL_STATES)
                        .when(checked.is_some(), |item| {
                            item.role(AccessibilityRole::MenuItemRadio).checked(checked)
                        })
                        .indicator(view().w(px(11.0)).flex_shrink_0().child(
                            (checked == Some(true)).then(|| text("✓").text_color(|| color("iris"))),
                        ))
                        .child(crate::origami_icons::state_glyph(
                            icon,
                            16.0,
                            move || match action {
                                Command("texzi.sidebar.toggle") => !icon_shell.drawer().get(),
                                Command("texzi.view.toggleZen") => icon_shell.zen.get(),
                                Command("texzi.group.splitRight") => icon_shell.second_active.get(),
                                _ => false,
                            },
                        ))
                        .child(text(title).flex_1().number_of_lines(1))
                        .child(
                            matches!(action, Command("texzi.folder.close"))
                                .then(|| {
                                    reason.map(|reason| {
                                        text(reason).text_size(px(10.0)).text_color(description)
                                    })
                                })
                                .flatten(),
                        )
                        .child(
                            (!modifier.is_empty()).then(|| {
                                text(modifier).text_size(px(10.0)).text_color(description)
                            }),
                        )
                        .on_select(move |_: &()| action.select(&shell));
                    list = list.child(row);
                }
            }
            scroll()
                .max_h(px((height - 14.0).clamp(70.0, 394.0)))
                .child(list)
        }))
}
