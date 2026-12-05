use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Placement {
    Single,
    Combined,
    RepresentedInCombined,
}

/// The bookshelf keeps the original pair while showing an independent file.
/// Its two documents and the secondary view stay owned by `Shell`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ShelfPair {
    pub(super) primary: u64,
    pub(super) secondary: u64,
    pub(super) second_active: bool,
    pub(super) suspended: bool,
}

impl ShelfPair {
    pub(super) fn new(primary: u64, secondary: u64, second_active: bool) -> Self {
        Self {
            primary,
            secondary,
            second_active,
            suspended: false,
        }
    }

    pub(super) fn placement(self, id: u64) -> Placement {
        placement(id, self.primary, Some(self.secondary))
    }
}

pub(super) fn placement(id: u64, primary: u64, secondary: Option<u64>) -> Placement {
    match secondary {
        Some(_) if id == primary => Placement::Combined,
        Some(secondary) if id == secondary => Placement::RepresentedInCombined,
        _ => Placement::Single,
    }
}

fn file_stem(path: &Path) -> Option<String> {
    path.file_stem()
        .filter(|name| !name.is_empty())
        .map(|name| name.to_string_lossy().into_owned())
}

pub(super) fn render(
    shell: Rc<Shell>,
    first: Rc<Document>,
    second: Rc<Document>,
) -> impl IntoElement {
    paired(shell, first, second, false)
}

pub(super) fn render_shelf(
    shell: Rc<Shell>,
    first: Rc<Document>,
    second: Rc<Document>,
) -> impl IntoElement {
    paired(shell, first, second, true)
}

fn paired(shell: Rc<Shell>, first: Rc<Document>, second: Rc<Document>, shelf: bool) -> View {
    let width = shell.clone();
    let settings_tab = shell.settings_tab;
    let down = shell.split_down;
    let primary = first.id;
    let selected_shell = shell.clone();
    view()
        .relative()
        .h(move || {
            px(if shelf && down.get() {
                metric("tab") * 2.0
            } else {
                metric("tab")
            })
        })
        .w(move || {
            px(if width.compact_menu() {
                220.0
            } else {
                1.7 * metric("tabLimit")
            })
        })
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .when(shelf, |pair| pair.w_full())
        .style_when(move || shelf && down.get(), |pair| pair.flex_col())
        .px(px(2.0))
        .gap(px(2.0))
        .rounded(px(metric("tabRadius")))
        .border(border_width)
        .border_color(divider)
        .bg(move || {
            if settings_tab.get() == SettingsTab::Active
                || shelf
                    && selected_shell
                        .shelf_pair
                        .get()
                        .is_some_and(|pair| pair.suspended)
            {
                rgba(0).into()
            } else {
                current_color("tab-active-bg")
            }
        })
        .child(side(shell.clone(), first, false, shelf, primary))
        .child(
            view()
                .w(move || px(if shelf && down.get() { 24.0 } else { 1.0 }))
                .h(move || px(if shelf && down.get() { 1.0 } else { 14.0 }))
                .flex_shrink_0()
                .bg(divider)
                .pointer_events(PointerEvents::None),
        )
        .child(side(shell, second, true, shelf, primary))
}

fn side(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    shelf: bool,
    primary: u64,
) -> impl IntoElement {
    let activate = shell.clone();
    let close = shell.clone();
    let locking = shell.clone();
    let naming_doc = doc.clone();
    let path = doc.path;
    let group = if second { 2 } else { 1 };
    let id = doc.id;
    let target = if second {
        tab_actions::Target::Secondary(id)
    } else {
        tab_actions::Target::Document(id)
    };
    let settings_tab = shell.settings_tab;
    let second_active = shell.second_active;
    let down = shell.split_down;
    let pair = shell.shelf_pair;
    let selected = move || {
        settings_tab.get() != SettingsTab::Active
            && second_active.get() == second
            && !(shelf && pair.get().is_some_and(|pair| pair.suspended))
    };
    let icon = move || {
        if let Some(kind) = path.with(|path| path.as_deref().and_then(file_kind)) {
            file_type_chip(kind).into_element()
        } else {
            view()
                .flex_shrink_0()
                .text_color(secondary_foreground)
                .child(shell_glyph(FILES_ICON, 12.0))
                .into_element()
        }
    };
    let word = text(move || {
        path.with(|path| path.as_deref().and_then(file_stem))
            .unwrap_or_else(|| format!("未命名-{id}"))
    })
    .min_w(px(0.0))
    .text_size(px(font_size("label")))
    .number_of_lines(1)
    .text_overflow(EllipsizeMode::Tail);
    let badge = when(
        move || save_status::is_dirty(&doc),
        || {
            view()
                .w(px(6.0))
                .h(px(6.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(|| color("apricot"))
        },
    );
    let button = nsh_base::button()
        .h_full()
        .flex_1()
        .flex_row()
        .justify_center()
        .items_center()
        .gap(px(5.0))
        .px(px(6.0))
        .min_w(px(0.0))
        .rounded(px(metric("tabRadius") - 2.0))
        .app_class(CONTROL_STATES)
        .bg(move || {
            if selected() {
                color("selected-bg")
            } else {
                rgba(0).into()
            }
        })
        .text_color(move || color(if selected() { "selected-text" } else { "ink-1" }))
        .accessibility_label(move || {
            Some(SharedString::from(
                save_status::split_tab_accessibility_label(&naming_doc, group),
            ))
        })
        .selected(selected)
        .on_press(move |_: &()| {
            if activate.handoff_pending.get() {
                return;
            }
            if shelf {
                activate.activate_shelf_pair(primary, second);
                return;
            }
            let from_settings = activate.settings_active();
            activate.focus_group(group);
            if from_settings {
                activate.restore_editor_focus();
            }
        });
    let button = if second {
        button.child(badge).child(word).child(dynamic(icon))
    } else {
        button.child(dynamic(icon)).child(word).child(badge)
    };
    let half = view()
        .group_named(TAB_CLOSE_GROUP)
        .w_full()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .style_when(
            move || shelf && down.get(),
            |half| half.w_full().h(px(metric("tab") - 2.0)),
        );
    let close_button = when(
        move || locking.tab_actions.locked(target),
        tab_actions::lock_badge,
    )
    .otherwise({
        let shell = shell.clone();
        move || {
            let close = close.clone();
            tab_close_button(
                shell.clone(),
                if second {
                    "关闭编辑组 2"
                } else {
                    "关闭编辑组 1 的标签"
                },
                selected,
                move || tab_actions::request_close(&close, target),
            )
        }
    });
    let half = if second {
        half.child(button).child(close_button)
    } else {
        half.child(close_button).child(button)
    };
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .style_when(
            move || shelf && down.get(),
            |style| style.w_full().h(px(metric("tab") - 2.0)),
        )
        .child(tab_actions::decorate(shell, target, half))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, Size};
    use nsh_core::{element::Root, platform::Os};
    use std::collections::BTreeMap;

    const FIRST: &str = "编辑组 1：C:\\fixture\\left\\report.md（已保存）";
    const SECOND: &str = "编辑组 2：C:\\fixture\\right\\report.md（已保存）";
    const REPLACED: &str = "编辑组 1：C:\\fixture\\left\\replaced.md（已保存）";
    const REPLACE_DOCUMENT: &str = "replace fixture document";

    #[derive(Clone, Copy)]
    struct ShownTabs {
        active: u64,
        primary: u64,
        secondary: Option<u64>,
        secondary_still_open: bool,
    }

    thread_local! {
        static SHOWN_TABS: Cell<ShownTabs> = const { Cell::new(ShownTabs {
            active: 0, primary: 0, secondary: None, secondary_still_open: false,
        }) };
    }

    #[component]
    fn PairedTabFixture() -> impl IntoElement {
        let shell = Shell::new();
        shell.add_with_mode(
            NativeView::fixture("right"),
            Some(r"C:\fixture\right\report.md".into()),
            Some(false),
        );
        shell.split_editor(false);
        shell.add_with_mode(
            NativeView::fixture("left"),
            Some(r"C:\fixture\left\report.md".into()),
            Some(false),
        );
        let secondary_id = shell.split.get().unwrap().id;
        let watched = shell.clone();
        effect(move || {
            SHOWN_TABS.set(ShownTabs {
                active: watched.current().unwrap().id,
                primary: watched.primary().unwrap().id,
                secondary: watched.split.get().map(|doc| doc.id),
                secondary_still_open: watched
                    .docs
                    .with(|docs| docs.iter().any(|doc| doc.id == secondary_id)),
            });
        });
        let replace = shell.clone();
        view().child(tab_bar(shell)).child(
            nsh_base::button()
                .accessibility_label(REPLACE_DOCUMENT)
                .on_press(move |_: &()| {
                    let id = replace.active.get();
                    let replacement = replace.make_document(
                        id,
                        NativeView::fixture("new left"),
                        Some(r"C:\fixture\left\replaced.md".into()),
                        None,
                        false,
                    );
                    replace.docs.update(|docs| {
                        *docs.iter_mut().find(|doc| doc.id == id).unwrap() = replacement;
                    });
                }),
        )
    }

    fn settle(core: &mut Core<ApproxTextEngine>, labels: &mut BTreeMap<String, NodeId>) {
        for _ in 0..4 {
            core.run_component_tasks();
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props } => {
                            if let Some(label) = props.accessibility.label {
                                labels.insert(label.to_string(), id);
                            }
                        }
                        MountItem::AccessibilityLabel {
                            id,
                            label: Some(label),
                        } => {
                            labels.retain(|_, node| *node != id);
                            labels.insert(label.to_string(), id);
                        }
                        MountItem::Delete { id } => labels.retain(|_, node| *node != id),
                        _ => {}
                    }
                }
            }
        }
    }

    #[test]
    fn paired_labels_identify_each_visible_document_once() {
        use Placement::*;

        assert_eq!(placement(1, 1, None), Single);
        assert_eq!(placement(1, 1, Some(1)), Combined);
        assert_eq!(placement(1, 1, Some(2)), Combined);
        assert_eq!(placement(2, 1, Some(2)), RepresentedInCombined);
        assert_eq!(placement(3, 1, Some(2)), Single);
        assert_eq!(placement(1, 3, Some(2)), Single);
        assert_eq!(placement(2, 2, Some(2)), Combined);
    }

    #[test]
    fn paired_labels_strip_only_the_final_extension() {
        assert_eq!(
            file_stem(Path::new("report.v2.md")).as_deref(),
            Some("report.v2")
        );
        assert_eq!(file_stem(Path::new(".env")).as_deref(), Some(".env"));
        assert_eq!(file_stem(Path::new("README")).as_deref(), Some("README"));
        assert_eq!(
            file_stem(Path::new("未命名-2")).as_deref(),
            Some("未命名-2")
        );
    }

    #[test]
    fn suspended_shelf_preserves_the_two_original_document_identities() {
        let pair = ShelfPair {
            suspended: true,
            ..ShelfPair::new(7, 11, true)
        };
        assert_eq!(pair.placement(7), Placement::Combined);
        assert_eq!(pair.placement(11), Placement::RepresentedInCombined);
        assert_eq!(pair.placement(19), Placement::Single);
        assert!(pair.second_active);
    }

    #[test]
    fn paired_buttons_activate_the_visible_documents_and_close_only_their_own_side() {
        let size = Size::new(px(333.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(nsh_core::element::Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.mount_root(&Root::new::<PairedTabFixture>(|| ()));
        let mut labels = BTreeMap::new();
        settle(&mut core, &mut labels);
        let shown = SHOWN_TABS.get();
        let left = shown.primary;
        let right = shown.secondary.unwrap();
        assert_ne!(left, right);
        assert_eq!(shown.active, left);
        assert!(core.component_event(labels[SECOND], EventKind::Press, &EventPayload::None));
        settle(&mut core, &mut labels);
        assert_eq!(SHOWN_TABS.get().active, right);
        assert!(core.component_event(labels[FIRST], EventKind::Press, &EventPayload::None));
        settle(&mut core, &mut labels);
        assert_eq!(SHOWN_TABS.get().active, left);
        assert!(core.component_event(
            labels[REPLACE_DOCUMENT],
            EventKind::Press,
            &EventPayload::None
        ));
        settle(&mut core, &mut labels);
        assert!(labels.contains_key(REPLACED));
        assert!(!labels.contains_key(FIRST));
        assert_eq!(SHOWN_TABS.get().active, left);
        assert!(core.component_event(
            labels["关闭编辑组 2"],
            EventKind::Press,
            &EventPayload::None
        ));
        settle(&mut core, &mut labels);
        let shown = SHOWN_TABS.get();
        assert!(shown.secondary.is_none());
        assert!(shown.secondary_still_open);
        assert_eq!(shown.active, left);
        assert!(!labels.contains_key(SECOND));
    }
}
