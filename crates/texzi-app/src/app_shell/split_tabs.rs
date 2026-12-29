use super::*;

const OPEN_PAIR: &str = "打开成对编辑组";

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
    let activate = shell.clone();
    view()
        .relative()
        .h(move || {
            px(if shelf {
                if down.get() { bookshelf::ROW_HEIGHT * 2.0 + 2.0 } else { bookshelf::ROW_HEIGHT }
            } else {
                metric("tab")
            })
        })
        .when(!shelf, |pair| {
            pair.w(move || {
                px(if width.compact_menu() {
                    220.0
                } else {
                    1.7 * metric("tabLimit")
                })
            })
        })
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .when(shelf, |pair| {
            pair.w_full()
                .min_w(px(0.0))
                .max_w(relative(1.0))
                .focusable(true)
                .role(AccessibilityRole::Group)
                .label(crate::i18n::registry_text("splittabs.openPairedEditorGroups", OPEN_PAIR))
                .app_class("focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring")
                .on_press(move || {
                    if activate.handoff_pending.get() || activate.modal.get() {
                        return;
                    }
                    let Some(pair) = activate.shelf_pair.get_untracked().filter(|pair| pair.primary == primary) else {
                        return;
                    };
                    let second = if pair.suspended {
                        pair.second_active
                    } else {
                        activate.second_active.get_untracked()
                    };
                    activate.activate_shelf_pair(primary, second);
                })
        })
        .style_when(move || shelf && down.get(), |pair| pair.flex_col())
        .px(px(2.0))
        .when(shelf, super::bookshelf::clear_corners)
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
        .transition_colors()
        .duration(workbench_switch_motion::tab_duration)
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
        .child((!shelf).then(|| tab_ribbon(move || settings_tab.get() != SettingsTab::Active)))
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
    let half_width = signal(f32::INFINITY);
    let icon = move || {
        // Keep the 22 DIP close target and room for two label glyphs before
        // spending space on the optional file chip, gaps and dirty marker.
        if shelf && !down.get() && half_width.get() < 22.0 + 16.0 + 12.0 + 2.0 * font_size("label")
        {
            return None;
        }
        Some(
            if let Some(kind) = path.with(|path| path.as_deref().and_then(file_kind)) {
                file_type_chip(kind).into_element()
            } else {
                view()
                    .flex_shrink_0()
                    .text_color(secondary_foreground)
                    .child(shell_glyph(FILES_ICON, 12.0))
                    .into_element()
            },
        )
    };
    let word = tab_actions::document_tab_title(shell.clone(), doc.clone(), shelf);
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
        // In a horizontal shelf pair the chip and close target are fixed.
        // Spend less on spacing so the title still has room beside them.
        .style_when(
            move || shelf && !down.get(),
            |style| style.gap(px(2.0)).px(px(1.0)),
        )
        .min_w(px(0.0))
        .rounded(px(metric("tabRadius") - 2.0))
        .app_class(CONTROL_STATES)
        .bg(move || {
            if shelf && selected() {
                color("selected-bg")
            } else {
                rgba(0).into()
            }
        })
        .text_color(move || {
            let foreground = if shelf {
                if selected() { "selected-text" } else { "ink-1" }
            } else if settings_tab.get() != SettingsTab::Active
                && tokens().number("workbench-high-contrast") == Some(1.0)
            {
                // Both titles sit on the shared system Highlight background.
                "selected-text"
            } else if selected() {
                "ink-1"
            } else {
                "ink-2"
            };
            color(foreground)
        })
        .transition_colors()
        .duration(workbench_switch_motion::tab_duration)
        .style_when(
            move || !shelf && selected(),
            |part| part.font_weight(FontWeight::MEDIUM),
        )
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
        .when(shelf, |half| {
            half.on_layout(move |b: &Bounds<Points>| half_width.set(b.size.width.0))
        })
        .group_named(TAB_CLOSE_GROUP)
        .w_full()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_row()
        .items_center()
        .style_when(
            move || shelf && down.get(),
            |half| half.w_full().h(px(bookshelf::ROW_HEIGHT - 2.0)),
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
                    crate::i18n::text("splittabs.closeEditorGroup2")
                } else {
                    crate::i18n::text("splittabs.closeTabInEditorGroup1")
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
            |style| style.w_full().h(px(bookshelf::ROW_HEIGHT - 2.0)),
        )
        .child(tab_actions::decorate(shell, target, half))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_shell::reading_column_tests::settle_layout;
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, Size, ViewKind,
    };
    use nsh_core::{element::Root, platform::Os};
    use std::collections::{BTreeMap, BTreeSet};

    const FIRST: &str = "编辑组 1：C:\\fixture\\left\\report.md（已保存）";
    const SECOND: &str = "编辑组 2：C:\\fixture\\right\\report.md（已保存）";
    const REPLACED: &str = "编辑组 1：C:\\fixture\\left\\replaced.md（已保存）";
    const REPLACE_DOCUMENT: &str = "replace fixture document";
    const OTHER: &str = "测试独立文档";
    const SETTINGS: &str = "测试依次进入设置";
    const NEXT: &str = "测试轮换到下一纸面";
    const LONG_STEM: &str = "有一段需要截断但可访问名称仍完整保留的编辑资料";
    const SHORT_STEM: &str = "右半";
    const SHELF_LONG: &str = "有一段需要截断但可访问名称仍完整保留的编辑资料.md";
    const SHELF_SHORT: &str = "右半.md";
    const MODERN_LONG_STEM: &str = "QA109 reverse and wrap";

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
        static SHELF_DOWN: Cell<bool> = const { Cell::new(false) };
        static SHELF_ACTIVE: Cell<Option<u64>> = const { Cell::new(None) };
        static SHELF_IDS: Cell<[u64; 3]> = const { Cell::new([0; 3]) };
    }

    #[component]
    fn ShelfPairGeometryFixture() -> impl IntoElement {
        let shell = Shell::new();
        let startup = shell.primary().expect("the starter tab").id;
        assert!(
            shell
                .settings
                .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()))
        );
        let [first, second] = [LONG_STEM, SHORT_STEM].map(|stem| {
            shell.add_with_mode(
                NativeView::fixture("unchanged"),
                Some(Path::new(r"C:\fixture").join(format!("{stem}.md"))),
                Some(false),
            )
        });
        shell.remove_tab(startup, CloseHistory::Forget);
        shell.activate_primary(first.id);
        let edge = if SHELF_DOWN.get() {
            tab_drag::Edge::Bottom
        } else {
            tab_drag::Edge::Right
        };
        shell.request_tab_split(tab_actions::Target::Document(second.id), edge);

        let responsive = shell.clone();
        let inline = shell.clone();
        view().relative().size_full().flex_row().child(
            when(
                move || !window_metrics::sidebar_is_drawer(responsive.content_width()),
                move || file_sidebar(inline.clone(), false),
            )
            .otherwise(move || file_sidebar(shell.clone(), true)),
        )
    }

    #[component]
    fn ShelfPairFixture() -> impl IntoElement {
        let shell = Shell::new();
        assert!(
            shell
                .settings
                .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()))
        );
        let first = shell.add_with_mode(
            NativeView::fixture("left"),
            Some(r"C:\fixture\left\report.md".into()),
            Some(false),
        );
        let second = shell.add_with_mode(
            NativeView::fixture("right"),
            Some(r"C:\fixture\right\report.md".into()),
            Some(false),
        );
        let other = shell.add_with_mode(NativeView::fixture("other"), None, Some(false));
        SHELF_IDS.set([first.id, second.id, other.id]);
        shell.activate_primary(first.id);
        let edge = if SHELF_DOWN.get() {
            tab_drag::Edge::Bottom
        } else {
            tab_drag::Edge::Right
        };
        shell.request_tab_split(tab_actions::Target::Document(second.id), edge);
        assert_eq!(shell.split_down.get(), SHELF_DOWN.get());
        let watched = shell.clone();
        effect(move || SHELF_ACTIVE.set(watched.current().map(|doc| doc.id)));
        let pick_other = shell.clone();
        let preferences = shell.clone();
        let cycle = shell.clone();
        view()
            .child(render_shelf(shell, first, second))
            .child(
                nsh_base::button()
                    .accessibility_label(OTHER)
                    .on_press(move |_: &()| {
                        pick_other.activate_primary(other.id);
                    }),
            )
            .child(
                nsh_base::button()
                    .accessibility_label(SETTINGS)
                    .on_press(move |_: &()| {
                        preferences.show_settings();
                    }),
            )
            .child(
                nsh_base::button()
                    .accessibility_label(NEXT)
                    .on_press(move |_: &()| {
                        cycle.step_document_tab(true);
                    }),
            )
    }

    #[component]
    fn ModernPairGeometryFixture() -> impl IntoElement {
        let shell = Shell::new();
        assert!(
            shell
                .settings
                .apply(settings::WORKBENCH_LAYOUT, None, Some("modern".into()))
        );
        shell.add_with_mode(
            NativeView::fixture("right"),
            Some(Path::new(r"C:\fixture").join(format!("{MODERN_LONG_STEM}.md"))),
            Some(false),
        );
        shell.split_editor(false);
        shell.add_with_mode(
            NativeView::fixture("left"),
            Some(Path::new(r"C:\fixture").join(format!("{SHORT_STEM}.md"))),
            Some(false),
        );
        shell.focus_group(2);
        view().size_full().child(tab_bar(shell))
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
        settle_geometry(core, labels, None);
    }

    #[derive(Default)]
    struct ShelfGeometry {
        intrinsic: BTreeSet<NodeId>,
        parents: BTreeMap<NodeId, NodeId>,
        stems: BTreeMap<NodeId, &'static str>,
        scrolls: BTreeSet<NodeId>,
        selected: BTreeSet<NodeId>,
    }

    impl ShelfGeometry {
        fn observe(&mut self, item: &MountItem) {
            match item {
                MountItem::Create {
                    id,
                    kind: ViewKind::Scroll,
                } => {
                    self.scrolls.insert(*id);
                }
                MountItem::Insert { parent, child, .. } => {
                    self.parents.insert(*child, *parent);
                }
                MountItem::Remove { id } => {
                    self.parents.remove(id);
                }
                MountItem::Delete { id } => {
                    self.parents.remove(id);
                    self.stems.remove(id);
                    self.intrinsic.remove(id);
                    self.scrolls.remove(id);
                    self.selected.remove(id);
                }
                MountItem::ViewProps { id, props } => {
                    if props.test_id.as_deref() == Some("texzi.tab.intrinsic") {
                        self.intrinsic.insert(*id);
                    }
                    if props.accessibility.state.selected {
                        self.selected.insert(*id);
                    } else {
                        self.selected.remove(id);
                    }
                }
                MountItem::Text { id, text, .. } => {
                    if let Some(stem) =
                        [SHELF_LONG, SHELF_SHORT, SHORT_STEM, MODERN_LONG_STEM, "MD"]
                            .into_iter()
                            .find(|stem| text.text.as_str() == *stem)
                    {
                        self.stems.insert(*id, stem);
                    } else {
                        self.stems.remove(id);
                    }
                }
                _ => {}
            }
        }

        fn ancestors(&self, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
            std::iter::successors(self.parents.get(&node).copied(), |parent| {
                self.parents.get(parent).copied()
            })
        }

        fn scroll_for_pair(&self, pair: NodeId) -> Option<NodeId> {
            self.ancestors(pair)
                .find(|parent| self.scrolls.contains(parent))
        }

        fn text_in_button(&self, button: NodeId, stem: &str) -> NodeId {
            let matching = |(&node, &name): (&NodeId, &&str)| {
                name == stem
                    && !self.ancestors(node).any(|p| self.intrinsic.contains(&p))
                    && self.ancestors(node).any(|parent| parent == button)
            };
            let mut matches = self.stems.iter().filter(|entry| matching(*entry));
            let (&node, _) = matches
                .next()
                .unwrap_or_else(|| panic!("stem {stem:?} under button {button}"));
            assert!(
                matches.next().is_none(),
                "duplicate stem under button {button}"
            );
            node
        }
    }

    fn settle_geometry<E: nsh_core::TextEngine>(
        core: &mut Core<E>,
        labels: &mut BTreeMap<String, NodeId>,
        mut geometry: Option<&mut ShelfGeometry>,
    ) {
        settle_layout(core, |item| {
            if let Some(geometry) = geometry.as_deref_mut() {
                geometry.observe(&item);
            }
            match item {
                MountItem::ViewProps { id, props } => {
                    if let Some(label) = props.accessibility.label {
                        if label.as_ref() == OPEN_PAIR {
                            assert_eq!(props.focusable, Some(true));
                        }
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
        });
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
        use tab_actions::tab_stem as file_stem;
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
    fn focusable_bookshelf_pair_resumes_its_last_half_on_both_axes() {
        for down in [false, true] {
            SHELF_DOWN.set(down);
            let size = Size::new(px(720.0), px(520.0));
            let mut core = Core::new(ApproxTextEngine, size);
            core.set_environment(nsh_core::element::Environment {
                os: Os::Windows,
                window: size,
                ..Default::default()
            });
            core.mount_root(&Root::new::<ShelfPairFixture>(|| ()));
            let mut labels = BTreeMap::new();
            settle(&mut core, &mut labels);
            let [first, second, other] = SHELF_IDS.get();
            let mut press = |name, expected| {
                assert!(core.component_event(labels[name], EventKind::Press, &EventPayload::None));
                settle(&mut core, &mut labels);
                assert_eq!(SHELF_ACTIVE.get(), expected, "axis={down} target={name}");
            };
            press(SECOND, Some(second));
            press(OTHER, Some(other));
            press(OPEN_PAIR, Some(second));
            press(FIRST, Some(first));
            press(OTHER, Some(other));
            press(SETTINGS, None);
            press(OPEN_PAIR, Some(first));
            press(NEXT, Some(second));
            press(SETTINGS, None);
            press(OPEN_PAIR, Some(second));
        }
    }

    #[test]
    fn bookshelf_pair_and_its_controls_stay_inside_the_live_sidebar_scroll_slot() {
        check_shelf_geometry(|| ApproxTextEngine, 14.0);
    }

    #[cfg(windows)]
    #[test]
    fn bookshelf_pair_titles_remain_readable_with_directwrite() {
        check_shelf_geometry(nsh_platform_windows::DWriteTextEngine::default, 24.0);
    }

    fn check_shelf_geometry<E: nsh_core::TextEngine + 'static>(
        engine: impl Fn() -> E,
        short_width: f32,
    ) {
        fn contains(container: nsh_core::Measurement, item: nsh_core::Measurement) -> bool {
            let tolerance = px(1.0);
            item.frame.size.width.0 > 0.0
                && item.frame.size.height.0 > 0.0
                && item.page.x >= container.page.x - tolerance
                && item.page.y >= container.page.y - tolerance
                && item.page.x + item.frame.size.width
                    <= container.page.x + container.frame.size.width + tolerance
                && item.page.y + item.frame.size.height
                    <= container.page.y + container.frame.size.height + tolerance
        }

        for down in [false, true] {
            SHELF_DOWN.set(down);
            let size = Size::new(px(960.0), px(640.0));
            let mut core = Core::new(engine(), size);
            core.set_environment(nsh_core::element::Environment {
                os: Os::Windows,
                window: size,
                ..Default::default()
            });
            core.mount_root(&Root::new::<ShelfPairGeometryFixture>(|| ()));
            let mut labels = BTreeMap::new();
            let mut geometry = ShelfGeometry::default();
            let mut widths = Vec::new();
            let mut list_starts = Vec::new();
            for (width, height) in [
                (960.0, 640.0),
                (601.0, 640.0),
                (335.0, 240.0),
                (960.0, 640.0),
            ] {
                core.set_viewport(Size::new(px(width), px(height)));
                settle_geometry(&mut core, &mut labels, Some(&mut geometry));
                let case = format!("axis={down} client={width}x{height}");
                let pair_id = *labels
                    .get(OPEN_PAIR)
                    .unwrap_or_else(|| panic!("{case}: missing pair"));
                let slot_id = geometry
                    .scroll_for_pair(pair_id)
                    .unwrap_or_else(|| panic!("{case}: pair {pair_id} has no scroll ancestor"));
                let slot = core
                    .measure(slot_id)
                    .unwrap_or_else(|| panic!("{case}: scroll {slot_id} was not laid out"));
                let pair = core
                    .measure(pair_id)
                    .unwrap_or_else(|| panic!("{case}: pair {pair_id} was not laid out"));
                assert!(contains(slot, pair), "{case} slot={slot:?} pair={pair:?}");
                // The shelf gives the contents of this scroll slot a 1 DIP inset.
                assert!(
                    (pair.page.x.0 - slot.page.x.0 - 1.0).abs() <= 0.5
                        && (slot.frame.size.width.0 - pair.frame.size.width.0 - 2.0).abs() <= 0.5,
                    "{case} slot={slot:?} pair={pair:?}"
                );
                widths.push(slot.frame.size.width.0);
                list_starts.push(slot.page.x.0);

                let mut halves = [pair; 2];
                for (i, stem) in [SHELF_LONG, SHELF_SHORT].into_iter().enumerate() {
                    let group = format!("编辑组 {}：", i + 1);
                    let label = labels
                        .iter()
                        .find(|(label, _)| label.starts_with(&group) && label.contains(stem))
                        .map(|(_, id)| *id)
                        .expect("both independently named halves remain mounted");
                    let button = core
                        .measure(label)
                        .unwrap_or_else(|| panic!("{case}: button {label} was not laid out"));
                    let text_id = geometry.text_in_button(label, stem);
                    let text = core
                        .measure(text_id)
                        .unwrap_or_else(|| panic!("{case}: tab text {text_id} was not laid out"));
                    assert!(
                        contains(pair, button),
                        "axis={down} client={width} button={button:?}"
                    );
                    assert!(
                        contains(button, text),
                        "axis={down} client={width} stem={stem:?} button={button:?} text={text:?}"
                    );
                    eprintln!(
                        "{case} group={i} title={} button={} slot={}",
                        text.frame.size.width.0, button.frame.size.width.0, slot.frame.size.width.0
                    );
                    // ApproxTextEngine assigns 7 DIP per character to the
                    // complete two-character short title. DirectWrite uses CJK advances.
                    let minimum = if stem == SHELF_SHORT {
                        short_width
                    } else {
                        24.0
                    };
                    assert!(text.frame.size.width.0 >= minimum, "{case} {stem} {text:?}");
                    halves[i] = button;
                }
                if down {
                    assert!(
                        halves[0].page.y + halves[0].frame.size.height
                            <= halves[1].page.y + px(1.0)
                    );
                } else {
                    assert!(
                        halves[0].page.x + halves[0].frame.size.width <= halves[1].page.x + px(1.0)
                    );
                }
                // The pair can use the full width away from the floating controls.
                let top = pair.page.y.0 - slot.page.y.0;
                let bottom = top + pair.frame.size.height.0;
                let clear = bottom <= slot.frame.size.height.0 - 34.
                    && (!window_metrics::sidebar_is_drawer(width) || top >= 28.);
                let corner_left =
                    slot.page.x + slot.frame.size.width - px(if clear { 7. } else { 44. });
                for half in halves {
                    assert!(half.page.x + half.frame.size.width < corner_left, "{case}");
                }
                for close in ["关闭编辑组 1 的标签", "关闭编辑组 2"] {
                    let button = core.measure(labels[close]).unwrap();
                    assert!(
                        button.page.x + button.frame.size.width < corner_left,
                        "{case}"
                    );
                    assert!(
                        contains(pair, button),
                        "axis={down} client={width} close={close}"
                    );
                }
            }
            assert!(widths[0] > widths[1] + 20.0);
            assert!((widths[0] - widths[3]).abs() <= 1.0);
            assert!(list_starts[2] > list_starts[0] + 20.0);
        }
    }

    #[test]
    fn modern_pair_ellipsizes_inside_each_half_and_keeps_both_close_controls() {
        fn left(item: nsh_core::Measurement) -> f32 {
            item.page.x.0
        }
        fn right(item: nsh_core::Measurement) -> f32 {
            item.page.x.0 + item.frame.size.width.0
        }
        let mut widths = Vec::new();
        for client_width in [960.0, 420.0] {
            let size = Size::new(px(client_width), px(640.0));
            let mut core = Core::new(ApproxTextEngine, size);
            core.set_environment(nsh_core::element::Environment {
                os: Os::Windows,
                window: size,
                ..Default::default()
            });
            core.mount_root(&Root::new::<ModernPairGeometryFixture>(|| ()));
            let mut labels = BTreeMap::new();
            let mut geometry = ShelfGeometry::default();
            settle_geometry(&mut core, &mut labels, Some(&mut geometry));
            let mut text_widths = [0.0; 2];
            for (i, (stem, close_name)) in [
                (SHORT_STEM, "关闭编辑组 1 的标签"),
                (MODERN_LONG_STEM, "关闭编辑组 2"),
            ]
            .into_iter()
            .enumerate()
            {
                let full_name = format!("{stem}.md");
                let group = format!("编辑组 {}：", i + 1);
                let button_id = labels
                    .iter()
                    .find(|(label, _)| label.starts_with(&group) && label.contains(&full_name))
                    .map(|(_, id)| *id)
                    .expect("full file name remains in the accessible label");
                assert_eq!(geometry.selected.contains(&button_id), i == 1);
                let close_id = labels[close_name];
                let half_id = geometry.parents[&button_id];
                assert!(geometry.ancestors(close_id).any(|id| id == half_id));
                let half = core.measure(half_id).unwrap();
                let button = core.measure(button_id).unwrap();
                let close = core.measure(close_id).unwrap();
                let text = core
                    .measure(geometry.text_in_button(button_id, stem))
                    .unwrap();
                let md = geometry.text_in_button(button_id, "MD");
                let chip = core.measure(geometry.parents[&md]).unwrap();
                let chip_text = core.measure(md).unwrap();
                eprintln!(
                    "client={client_width} group={} half={half:?} button={button:?} text={text:?} chip={chip:?} close={close:?}",
                    i + 1
                );
                for child in [button, text, chip, close] {
                    assert!(child.frame.size.width.0 > 0.0);
                    assert!(left(child) >= left(half) - 0.5);
                    assert!(right(child) <= right(half) + 0.5);
                }
                for content in [text, chip] {
                    assert!(left(content) >= left(button) - 0.5);
                    assert!(right(content) <= right(button) + 0.5);
                }
                assert!(left(chip_text) >= left(chip) - 0.5);
                assert!(right(chip_text) <= right(chip) + 0.5);
                assert!((close.frame.size.width.0 - 22.0).abs() <= 0.5);
                if i == 0 {
                    assert!(right(close) <= left(chip) + 0.5);
                    assert!(right(chip) <= left(text) + 0.5);
                } else {
                    assert!(right(text) <= left(chip) + 0.5);
                    assert!(right(chip) <= left(close) + 0.5);
                }
                text_widths[i] = text.frame.size.width.0;
            }
            widths.push(text_widths);
        }
        assert!((widths[0][0] - widths[1][0]).abs() <= 0.5);
        assert!(widths[0][1] > widths[1][1] + 12.0);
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
