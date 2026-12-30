use super::*;
use std::collections::VecDeque;

const CHEVRON_RIGHT: &str = "chevron-right";
const TAB_SCROLLBAR_LABEL: &str = "横向滚动打开的标签";
const TAB_SCROLLBAR_HEIGHT: f32 = 5.0;

pub(super) fn tab_stem(path: &Path) -> Option<String> {
    path.file_stem()
        .filter(|stem| !stem.is_empty())
        .map(|stem| stem.to_string_lossy().into_owned())
}

fn short_path(path: &Path, paths: &[PathBuf]) -> (String, bool) {
    let stem = tab_stem(path).unwrap_or_default();
    let filename = path.file_name().unwrap_or_default().to_string_lossy();
    let mut label = stem.clone();
    let mut depth = 0;
    let mut duplicate = false;
    for peer in paths {
        if save_status::same_path(path, peer)
            || !tab_stem(peer).is_some_and(|name| name.eq_ignore_ascii_case(&stem))
        {
            continue;
        }
        duplicate = true;
        if path
            .file_name()
            .unwrap_or_default()
            .eq_ignore_ascii_case(peer.file_name().unwrap_or_default())
        {
            let common = path
                .components()
                .rev()
                .skip(1)
                .zip(peer.components().rev().skip(1))
                .take_while(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
                .count();
            depth = depth.max(common + 1);
        }
    }
    if duplicate {
        label = filename.into_owned();
    }
    if depth != 0 {
        let mut dirs: Vec<_> = path
            .components()
            .rev()
            .skip(1)
            .take(depth)
            .map(|p| p.as_os_str().to_string_lossy())
            .collect();
        dirs.reverse();
        label.push_str("  ");
        label.push_str(&dirs.join("/"));
    }
    (label, duplicate)
}

pub(super) fn short_title(shell: &Shell, doc: &Document) -> (String, bool) {
    let Some(path) = doc.path.get() else {
        return (doc.name(), false);
    };
    let mut paths = shell
        .docs
        .with(|docs| docs.iter().filter_map(|d| d.path.get()).collect::<Vec<_>>());
    paths.extend(shell.split.get().and_then(|doc| doc.path.get()));
    short_path(&path, &paths)
}

// The open-files menu and the accessible command option identify a file by
// name, including its extension. Only collisions require a directory suffix.
pub(super) fn file_list_title(shell: &Shell, doc: &Document) -> String {
    let (title, collision) = short_title(shell, doc);
    if collision { title } else { doc.name() }
}

#[test]
fn shortest_distinct_tab_titles_follow_open_peers() {
    let paths = ["A/资料/纪要.md", "B/资料/纪要.md", "纪要.txt", "C/纪要.md"].map(PathBuf::from);
    assert_eq!(short_path(&paths[0], &paths).0, "纪要.md  A/资料");
    assert_eq!(short_path(&paths[3], &paths).0, "纪要.md  C");
    assert_eq!(short_path(&paths[2], &paths).0, "纪要.txt");
    assert_eq!(short_path(&paths[0], &paths[..1]), ("纪要".into(), false));
}

pub(super) fn document_tab_title(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    shelf: bool,
) -> impl IntoElement {
    let full = doc.clone();
    let title = computed(move || {
        if shelf {
            (file_list_title(&shell, &doc), false)
        } else {
            short_title(&shell, &doc)
        }
    });
    measured_title(
        move || title.get().0,
        move || title.get().1,
        move || {
            if title.get().1 {
                full.path
                    .get()
                    .as_deref()
                    .map(display_path)
                    .unwrap_or_else(|| full.name())
            } else if shelf {
                title.get().0
            } else {
                full.name()
            }
        },
    )
}

pub(super) fn measured_title(
    label: impl Fn() -> String + Clone + 'static,
    always_hint: impl Fn() -> bool + 'static,
    hint: impl Fn() -> String + 'static,
) -> View {
    let available = signal(0.0f32);
    let natural = signal(0.0f32);
    // Middle trimming maps both ends back to the original UTF-16 range.
    // Measure an unconstrained copy with the same inherited font instead.
    view()
        .relative()
        .min_w(px(0.0))
        .flex_shrink(1.0)
        .overflow_hidden()
        .on_layout(move |b: &Bounds<Points>| available.set(b.size.width.0))
        .child(
            view()
                .test_id("texzi.tab.intrinsic")
                .absolute()
                .left(px(0.0))
                .top(px(0.0))
                .flex_row()
                .pointer_events(PointerEvents::None)
                .opacity(0.0)
                .accessibility_elements_hidden(true)
                .child(
                    text(label.clone())
                        .flex_shrink_0()
                        .text_size(px(font_size("label")))
                        .whitespace_nowrap()
                        .on_text_layout(move |g| {
                            natural.set(g.lines().first().map_or(0.0, |line| line.width.0))
                        }),
                ),
        )
        .child(
            text(label)
                .text_size(px(font_size("label")))
                .whitespace_nowrap()
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Middle)
                .tooltip(
                    nsh_base::tooltip()
                        .disabled(move || !always_hint() && natural.get() <= available.get())
                        .child(text(hint).max_w(px(340.0))),
                ),
        )
}

/// Reports where a tab lies among the others, for the selection indicator.
pub(super) fn strip_slot(tab: selection_motion::Tab) -> Option<View> {
    let tabs = use_context::<selection_motion::Tabs>()?;
    cleanup(move || tabs.forget(tab));
    Some(
        view()
            .flex_shrink_0()
            .pointer_events(PointerEvents::BoxNone)
            .on_layout(move |b: &Bounds<Points>| {
                tabs.report(tab, b.origin.x.0, b.size.width.0);
            }),
    )
}

pub(super) fn modern_tab_strip(shell: Rc<Shell>) -> impl IntoElement {
    let strip = shell.tab_drag.strip;
    let strip_width = shell.tab_drag.strip_width;
    let scrolled = signal(0.0_f32);
    let frames = selection_motion::Tabs::new();
    provide_context(frames);
    let selection = frames.indicator(&shell, 10.0, move || {
        let left = scrolled.get();
        Some((left, left + strip_width.get().0))
    });
    let tabs = workbench_tabs(shell.clone(), false);
    let viewer_shell = shell.clone();
    let layout = shell.clone();
    view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .pointer_events(PointerEvents::BoxNone)
        // In the title row, empty track space belongs to the caption
        // underneath (including its right-click menu). Only the second
        // row needs a separate backdrop. Keep tabs mounted across resizes.
        .child(when(
            move || layout.modern_tabs_second_row(),
            move || {
                view()
                    .absolute()
                    .inset(px(0.0))
                    .child(frame_context::region(
                        shell.clone(),
                        view().size_full().test_id("texzi.frame.tabs"),
                    ))
            },
        ))
        .child(
            scroll()
                .element_ref(&strip)
                .on_layout(move |frame: &Bounds<Points>| {
                    if strip_width.get_untracked() != frame.size.width {
                        strip_width.set(frame.size.width);
                    }
                })
                .on_scroll(move |event: &nsh_core::element::ScrollEvent| {
                    scrolled.set(event.offset.x.0);
                })
                .horizontal()
                .scrollbar(false)
                .size_full()
                .pointer_events(PointerEvents::BoxNone)
                .child(
                    view()
                        .relative()
                        .pointer_events(PointerEvents::BoxNone)
                        .flex_row()
                        .items_center()
                        .h(px(metric("tabTrack")))
                        .gap(px(4.0))
                        .pl(px(metric("splitGap")))
                        .child(tabs)
                        .child(viewer::tab(viewer_shell, false))
                        .child(
                            selection.horizontal(
                                crate::origami::ribbon(view())
                                    .test_id("texzi.tab.selection")
                                    // The bottom of the tabs, inside their border.
                                    .bottom(px((metric("tabTrack") - metric("tab")) / 2.0
                                        + shell_border().0))
                                    .h(px(metric("tabMark")))
                                    .rounded_full(),
                            ),
                        ),
                ),
        )
        .child(
            nsh_base::scrollbar()
                .scroll(nsh_base::ScrollbarTarget::Ref(strip))
                .axis(nsh_core::geometry::Axis::Horizontal)
                .mode(nsh_base::ScrollbarMode::Always)
                .accessibility_label(crate::i18n::registry_text(
                    "tabactions.scrollOpenTabsHorizontally",
                    TAB_SCROLLBAR_LABEL,
                ))
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(TAB_SCROLLBAR_HEIGHT))
                .pt(px(2.0))
                .z_index(2)
                .thumb_class(
                    "rounded-full bg-(--muted-readable) hover:bg-(--ink-1) active:bg-(--ink-1)",
                ),
        )
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) enum Row {
    Results(u64),
    Document(u64),
    Settings,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Target {
    Document(u64),
    Secondary(u64),
    Settings,
}

impl Target {
    fn lock_key(self) -> Row {
        match self {
            Self::Document(id) | Self::Secondary(id) => Row::Document(id),
            Self::Settings => Row::Settings,
        }
    }
}

struct CloseBatch {
    current: Target,
    remaining: VecDeque<Target>,
}

pub(super) struct State {
    order: Signal<Vec<Row>>,
    locked: Signal<Vec<Row>>,
    batch: RefCell<Option<CloseBatch>>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            order: signal(Vec::new()),
            locked: signal(Vec::new()),
            batch: RefCell::new(None),
        }
    }

    pub(super) fn locked(&self, tab: Target) -> bool {
        self.locked.with(|keys| keys.contains(&tab.lock_key()))
    }

    pub(super) fn toggle_lock(&self, tab: Target) {
        let key = tab.lock_key();
        self.locked.update(|keys| {
            if let Some(index) = keys.iter().position(|other| *other == key) {
                keys.remove(index);
            } else {
                keys.push(key);
            }
        });
    }
}

fn live_pair(shell: &Shell) -> Option<(u64, u64)> {
    if shell.is_bookshelf() {
        shell
            .shelf_pair
            .get()
            .map(|pair| (pair.primary, pair.secondary))
    } else {
        shell
            .visible_split()
            .map(|doc| (shell.active.get(), doc.id))
    }
}

fn keep_order(saved: &[Row], live: &[Row]) -> Vec<Row> {
    let mut out = Vec::with_capacity(live.len());
    out.extend(saved.iter().copied().filter(|row| live.contains(row)));
    for row in live {
        if !out.contains(row) {
            out.push(*row);
        }
    }
    out
}

pub(super) fn rows(shell: &Shell) -> Vec<Row> {
    let pair = live_pair(shell);
    let mut keys = shell.docs.with(|docs| {
        docs.iter()
            .filter(|doc| !pair.is_some_and(|(first, second)| first != second && doc.id == second))
            .map(|doc| Row::Document(doc.id))
            .collect::<Vec<_>>()
    });
    if shell.settings_tab.get() != SettingsTab::Closed {
        keys.push(Row::Settings);
    }
    keys.extend(shell.results.ids().into_iter().map(Row::Results));
    shell
        .tab_actions
        .order
        .with(|saved| keep_order(saved, &keys))
}

pub(super) fn visual_row(shell: &Shell, target: Target) -> Row {
    match target {
        Target::Secondary(id) => live_pair(shell)
            .filter(|(_, second)| *second == id)
            .map_or(Row::Document(id), |(first, _)| Row::Document(first)),
        _ => target.lock_key(),
    }
}

pub(super) fn targets(shell: &Shell) -> Vec<Target> {
    let pair = live_pair(shell);
    let mut targets = Vec::new();
    for row in rows(shell) {
        match row {
            Row::Document(id) => {
                targets.push(Target::Document(id));
                if let Some((first, second)) = pair
                    && id == first
                {
                    targets.push(Target::Secondary(second));
                }
            }
            Row::Settings => targets.push(Target::Settings),
            Row::Results(_) => (),
        }
    }
    targets
}

pub(super) fn exists(shell: &Shell, target: Target) -> bool {
    match target {
        Target::Document(id) => shell.docs.with(|docs| docs.iter().any(|doc| doc.id == id)),
        Target::Secondary(id) => shell
            .split
            .with(|doc| doc.as_ref().is_some_and(|d| d.id == id)),
        Target::Settings => shell.settings_tab.get() != SettingsTab::Closed,
    }
}

pub(super) fn interactions_blocked(shell: &Shell) -> bool {
    shell.modal.get() || workbench_blocked(shell)
}

// A native modal blocks the window and is checked again on dispatch. It
// uses a Cell, so do not let it short-circuit persistent reactive bindings.
pub(super) fn workbench_blocked(shell: &Shell) -> bool {
    shell.handoff_pending.get()
        || shell.zen.get()
        || shell
            .panel
            .with(|panel| !matches!(panel.as_str(), "" | "folder"))
        || shell.panel_composing()
        || shell.current().is_some_and(|doc| doc.gate.busy())
}

pub(super) fn step(shell: &Rc<Shell>, forward: bool) -> bool {
    if shell.modal.get()
        || shell.handoff_pending.get()
        || shell
            .panel
            .with(|panel| !matches!(panel.as_str(), "" | "folder"))
        || shell.panel_composing()
        || shell.current().is_some_and(|doc| doc.gate.busy())
    {
        return false;
    }
    let current = if shell.settings_active() {
        Target::Settings
    } else if let Some(doc) = shell.visible_split().filter(|_| shell.second_active.get()) {
        Target::Secondary(doc.id)
    } else {
        Target::Document(shell.active.get())
    };
    let list = if shell.zen.get() {
        // A hidden second paper is not a tab stop in Focus mode.
        if shell.second_active.get() {
            return false;
        }
        shell
            .docs
            .with(|docs| docs.iter().map(|doc| Target::Document(doc.id)).collect())
    } else {
        targets(shell)
    };
    let Some(next) = cycle(&list, current, forward) else {
        return false;
    };
    activate(shell, next);
    true
}

fn cycle(list: &[Target], current: Target, forward: bool) -> Option<Target> {
    if list.is_empty() {
        return None;
    }
    let index = list.iter().position(|item| *item == current);
    let next = match (index, forward) {
        (Some(index), true) => (index + 1) % list.len(),
        (Some(index), false) => (index + list.len() - 1) % list.len(),
        (None, true) => 0,
        (None, false) => list.len() - 1,
    };
    Some(list[next])
}

fn activate(shell: &Rc<Shell>, target: Target) {
    match target {
        Target::Settings => shell.show_settings(),
        Target::Document(id) => {
            if shell.is_bookshelf()
                && shell
                    .shelf_pair
                    .get()
                    .is_some_and(|pair| pair.primary == id)
            {
                shell.activate_shelf_pair(id, false);
            } else {
                shell.activate_primary(id);
                shell.restore_editor_focus();
            }
        }
        Target::Secondary(id) => {
            if let Some((first, second)) = live_pair(shell)
                && id == second
            {
                if shell.is_bookshelf() {
                    shell.activate_shelf_pair(first, true);
                } else {
                    shell.focus_group(2);
                    shell.restore_editor_focus();
                }
            }
        }
    }
}

pub(super) fn move_before(shell: &Shell, tab: Target, before: Option<Row>) {
    let row = visual_row(shell, tab);
    let mut current = rows(shell);
    if reorder(&mut current, row, before) {
        shell.tab_actions.order.set(current);
    }
}

fn reorder(rows: &mut Vec<Row>, row: Row, before: Option<Row>) -> bool {
    if before == Some(row) {
        return false;
    }
    let Some(from) = rows.iter().position(|item| *item == row) else {
        return false;
    };
    let to = if let Some(before) = before {
        let Some(index) = rows.iter().position(|item| *item == before) else {
            return false;
        };
        index
    } else {
        rows.len()
    };
    let to = if to > from { to - 1 } else { to };
    if from == to {
        return false;
    }
    let row = rows.remove(from);
    rows.insert(to, row);
    true
}

pub(super) fn request_close(shell: &Rc<Shell>, target: Target) {
    if !shell.handoff_pending.get() && exists(shell, target) && !shell.tab_actions.locked(target) {
        shell.request_close_target(target);
    } else {
        close_finished(shell, target, false);
    }
}

fn bulk_close(shell: &Rc<Shell>, keep: Option<Target>) {
    if interactions_blocked(shell) || shell.tab_actions.batch.borrow().is_some() {
        return;
    }
    let pair = live_pair(shell);
    let mut remaining: VecDeque<_> = targets(shell)
        .into_iter()
        .rev()
        .flat_map(|target| {
            // Collapsing the second pane retains its distinct document as
            // an ordinary tab. A bulk close must still close that tab via
            // its usual dirty confirmation.
            let retained_tab = match target {
                Target::Secondary(id)
                    if pair.is_some_and(|(first, second)| first != second && second == id) =>
                {
                    Some(Target::Document(id))
                }
                _ => None,
            };
            [Some(target), retained_tab].into_iter().flatten()
        })
        .filter(|target| {
            !keep.is_some_and(|keep| target.lock_key() == keep.lock_key())
                && !shell.tab_actions.locked(*target)
        })
        .collect();
    if let Some(current) = remaining.pop_front() {
        shell
            .tab_actions
            .batch
            .replace(Some(CloseBatch { current, remaining }));
        request_close(shell, current);
    }
}

pub(super) fn close_finished(shell: &Rc<Shell>, target: Target, closed: bool) {
    let Some(mut batch) = shell
        .tab_actions
        .batch
        .borrow_mut()
        .take_if(|batch| batch.current == target)
    else {
        return;
    };
    if !closed {
        return;
    }
    if let Some(current) = batch.remaining.pop_front() {
        batch.current = current;
        shell.tab_actions.batch.replace(Some(batch));
        let shell = shell.clone();
        let owner = shell.owner;
        owner.run(|| {
            spawn(async move {
                let _ = next_frame().await;
                if shell
                    .tab_actions
                    .batch
                    .borrow()
                    .as_ref()
                    .is_some_and(|batch| batch.current == current)
                {
                    if exists(&shell, current) && !shell.tab_actions.locked(current) {
                        request_close(&shell, current);
                    } else {
                        close_finished(&shell, current, true);
                    }
                }
            });
        });
    }
}

pub(super) fn cancel_close(shell: &Shell) -> bool {
    shell.tab_actions.batch.borrow_mut().take().is_some()
}

fn item(
    command: &'static str,
    label: &'static str,
    disabled: impl Fn() -> bool + 'static,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    nsh_base::menu_item()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .app_class(CONTROL_STATES)
        .accessibility_label(label)
        .disabled(disabled)
        .child(
            view()
                .flex_1()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    (command == "texzi.compare.open")
                        .then(|| crate::origami_icons::glyph("compare-docs", 15.)),
                )
                .child(text(label).text_size(px(12.0)))
                .child(hints::binding(command)().map(|keys| {
                    text(keys)
                        .text_size(px(11.0))
                        .text_color(secondary_foreground)
                })),
        )
        .on_select(move |_: &()| run())
}

fn menu(shell: Rc<Shell>, target: Target, opened: Signal<bool>) -> View {
    let lock_state = shell.clone();
    let lock = shell.clone();
    let doc = shell.clone();
    let split_right = shell.clone();
    let lower = shell.clone();
    let split_down = shell.clone();
    let closable = shell.clone();
    let close = shell.clone();
    let others = shell.clone();
    let compare = shell.clone();
    view()
        .child(item(
            "texzi.compare.open",
            crate::i18n::text("command.texzi.compare.open"),
            move || matches!(target, Target::Settings),
            move || {
                let doc = match target {
                    Target::Document(id) => compare
                        .docs
                        .with(|ds| ds.iter().find(|d| d.id == id).cloned()),
                    Target::Secondary(id) => compare.visible_split().filter(|d| d.id == id),
                    Target::Settings => None,
                };
                if let Some(doc) = doc {
                    compare_docs::open_for(&compare, doc);
                }
            },
        ))
        .p(px(5.0))
        .child(dynamic(move || {
            let shell = lock.clone();
            item(
                "",
                if lock_state.tab_actions.locked(target) {
                    crate::i18n::text("tabactions.unlockTab")
                } else {
                    crate::i18n::text("tabactions.lockTab")
                },
                || false,
                move || {
                    if exists(&shell, target) {
                        shell.tab_actions.toggle_lock(target);
                    }
                },
            )
        }))
        .child(item(
            "texzi.group.splitRight",
            crate::i18n::text("tabactions.splitRight"),
            move || !split_available(&doc, target),
            move || {
                split_right.request_tab_split(target, tab_drag::Edge::Right);
            },
        ))
        .child(item(
            "texzi.group.splitDown",
            crate::i18n::text("tabactions.splitDown"),
            move || !split_available(&lower, target),
            move || {
                split_down.request_tab_split(target, tab_drag::Edge::Bottom);
            },
        ))
        .child(
            nsh_base::menu_separator()
                .h(px(1.0))
                .my(px(4.0))
                .bg(divider),
        )
        .child(
            shell
                .is_bookshelf()
                .then(|| file_actions::tab(shell.clone(), target, opened)),
        )
        .child(item(
            "texzi.tab.close",
            crate::i18n::text("tabactions.closeTab"),
            move || closable.tab_actions.locked(target),
            move || request_close(&close, target),
        ))
        .child(
            nsh_base::submenu()
                .offset(px(4.0))
                .popup_class("w-[186px] rounded-xl")
                .trigger(
                    view()
                        .h(px(28.0))
                        .px(px(8.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .rounded(px(6.0))
                        .label(crate::i18n::text("files.more"))
                        .app_class(CONTROL_STATES)
                        .child(text(crate::i18n::text("files.more")).text_size(px(12.0)))
                        .child(shell_glyph(CHEVRON_RIGHT, 10.0)),
                )
                .child(item(
                    "",
                    crate::i18n::text("tabactions.closeOtherTabs"),
                    || false,
                    move || bulk_close(&others, Some(target)),
                ))
                .child(item(
                    "",
                    crate::i18n::text("tabactions.closeAllTabs"),
                    || false,
                    move || bulk_close(&shell, None),
                )),
        )
}

pub(super) fn split_available(shell: &Shell, target: Target) -> bool {
    if shell.split.get().is_some()
        || shell.settings_pane.get().is_some()
        || interactions_blocked(shell)
        || !shell
            .primary()
            .is_some_and(|doc| doc.editable_body_ready() && !doc.gate.busy())
    {
        return false;
    }
    let supports_split = |doc: &Rc<Document>| doc.editable_body_ready() && !doc.gate.busy();
    match target {
        Target::Document(id) => shell.docs.with(|docs| {
            docs.iter()
                .find(|doc| doc.id == id)
                .is_some_and(supports_split)
        }),
        Target::Settings => exists(shell, target),
        Target::Secondary(_) => false,
    }
}

pub(super) fn decorate(shell: Rc<Shell>, target: Target, trigger: View) -> impl IntoElement {
    let disabled = shell.clone();
    let middle = shell.clone();
    let trigger = tab_drag::decorate(shell.clone(), target, trigger)
        .test_id("texzi.tab.middle-close")
        .on(nsh_core::EventKind::NativeEvent,move |event: &nsh_core::EventPayload| {
            if matches!(event,nsh_core::EventPayload::Native{name,..} if name.as_ref()=="texziMiddleClose")
                && !interactions_blocked(&middle) {
                request_close(&middle,target);
            }
        });
    let opened = signal(false);
    nsh_base::context_menu()
        .open(move || Some(opened.get()))
        .on_open_change(move |event: &nsh_base::ContextMenuEvents| {
            if let nsh_base::ContextMenuEvents::OpenChange(next, _) = event {
                opened.set(*next)
            }
        })
        .margin(px(5.0))
        .popup_class("w-[242px] rounded-xl")
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .disabled(move || interactions_blocked(&disabled))
        .trigger(trigger)
        .child(dynamic(move || menu(shell.clone(), target, opened)))
}

pub(super) fn lock_badge() -> View {
    view()
        .w(px(24.0))
        .h(px(24.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .role(AccessibilityRole::Text)
        .label(crate::i18n::text("tabactions.tabLocked"))
        .text_color(secondary_foreground)
        .child(shell_glyph("lock-readonly", 12.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Command, Core, EventKind, EventPayload, MountItem, NodeId, PressEvent,
        ROOT_ID, TouchEvent, TouchPhase, TouchPoint,
        element::{Environment, JsEvent, Root, ScrollEvent},
        platform::Os,
    };
    use std::collections::HashSet;

    const TAB_NAMES: [&str; 4] = ["archive.txt", "多语言文档.md", "draft.v2.txt", "last.txt"];
    thread_local! {
        static TAB_SCROLL: Cell<Option<(NodeId, ScrollEvent)>> = const { Cell::new(None) };
        static ACTIVE_TAB: RefCell<String> = const { RefCell::new(String::new()) };
    }

    #[component]
    fn OverflowingTabs() -> impl IntoElement {
        let shell = Shell::new();
        let preferences = shell.settings.clone();
        crate::origami::install(move || preferences.palette());
        shell.sidebar.set(false);
        shell.compact_drawer.set(false);
        let strip = shell.tab_drag.strip;
        watch_scroll(
            move || strip.node(),
            move |event| {
                TAB_SCROLL.set(strip.node().map(|node| (node, *event)));
            },
        );
        let blank = shell.primary().unwrap();
        let [first, ..] = TAB_NAMES.map(|name| {
            shell.add_with_mode(
                NativeView::fixture("unchanged"),
                Some(Path::new(r"C:\texzi-fixture").join(name)),
                Some(false),
            )
        });
        shell.remove(blank.id);
        shell.activate_primary(first.id);
        let observed = shell.clone();
        effect(move || {
            ACTIVE_TAB.with(|name| {
                *name.borrow_mut() = observed
                    .current()
                    .map_or_else(String::new, |doc| doc.name());
            });
        });
        tab_bar(shell)
    }

    #[derive(Default)]
    struct MountedStrip {
        track: Option<NodeId>,
        track_takes_input: bool,
        parents: HashMap<NodeId, NodeId>,
        filled: HashSet<NodeId>,
        tabs: HashMap<&'static str, NodeId>,
        texts: Vec<String>,
        last_scroll: Option<(NodeId, Point<Points>)>,
    }

    impl MountedStrip {
        fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
            for _ in 0..8 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::ViewProps { id, props } => {
                                if let Some(label) = props.accessibility.label {
                                    if label.as_ref() == TAB_SCROLLBAR_LABEL {
                                        self.track = Some(id);
                                        self.track_takes_input =
                                            props.pointer_events == PointerEvents::Auto;
                                    } else if let Some(name) =
                                        TAB_NAMES.into_iter().find(|name| label.contains(name))
                                    {
                                        self.tabs.insert(name, id);
                                    }
                                }
                            }
                            MountItem::Insert { parent, child, .. } => {
                                self.parents.insert(child, parent);
                            }
                            MountItem::Remove { id } | MountItem::Delete { id } => {
                                self.parents.remove(&id);
                                self.filled.remove(&id);
                                self.tabs.retain(|_, tab| *tab != id);
                            }
                            MountItem::ViewStyle { id, style } => {
                                if style.background_color.is_transparent() {
                                    self.filled.remove(&id);
                                } else {
                                    self.filled.insert(id);
                                }
                            }
                            MountItem::Text { text, .. } => self.texts.push(text.text.clone()),
                            MountItem::Command {
                                id,
                                command: Command::ScrollTo { x, y, .. },
                            } => {
                                self.last_scroll = Some((id, Point::new(x, y)));
                            }
                            _ => {}
                        }
                    }
                }
                let mut events = Vec::new();
                core.take_events(&mut events);
                for event in events {
                    match event {
                        JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } => {
                            core.component_layout(host, id, &listener, frame);
                        }
                        JsEvent::Event(id, EventKind::Layout, payload) => {
                            core.component_event(id, EventKind::Layout, &payload);
                        }
                        _ => {}
                    }
                }
            }
        }

        fn has_visible_thumb(&self, core: &Core<ApproxTextEngine>) -> bool {
            self.filled.iter().any(|id| {
                if !core.measure(*id).is_some_and(|bounds| {
                    bounds.frame.size.width.0 > 0.0 && bounds.frame.size.height.0 > 0.0
                }) {
                    return false;
                }
                let mut node = *id;
                while let Some(&parent) = self.parents.get(&node) {
                    if self.track == Some(parent) {
                        return true;
                    }
                    node = parent;
                }
                false
            })
        }

        fn press_end(&mut self, core: &mut Core<ApproxTextEngine>, right: bool) {
            let target = self.track.unwrap();
            let track = core.measure(target).expect("mounted scrollbar track");
            let size = track.frame.size;
            assert!(size.width.0 > 48.0 && size.height.0 >= TAB_SCROLLBAR_HEIGHT);
            let x = if right { size.width.0 - 1.0 } else { 1.0 };
            let location = Point::new(px(x), size.height * 0.7);
            for (phase, timestamp) in [(TouchPhase::Start, 0.0), (TouchPhase::End, 16.0)] {
                let touch = TouchEvent {
                    phase,
                    timestamp,
                    points: vec![TouchPoint {
                        id: 1,
                        target,
                        path: vec![target],
                        page: track.page + location,
                        location,
                        changed: true,
                        pointer_type: PointerType::Mouse,
                        pressure: 0.5,
                        tilt_x: 0.0,
                        tilt_y: 0.0,
                    }],
                    modifiers: Default::default(),
                    activated: None,
                };
                core.component_event(
                    ROOT_ID,
                    EventKind::Touch,
                    &EventPayload::Touch(Box::new(touch)),
                );
                self.settle(core);
            }
        }
    }

    #[test]
    fn collapsed_modern_strip_shows_stems_and_track_reaches_both_real_end_tabs() {
        let window = Size::new(px(335.0), px(240.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_environment(Environment {
            os: Os::Windows,
            window,
            ..Default::default()
        });
        core.mount_root(&Root::new::<OverflowingTabs>(|| ()));
        let mut mounted = MountedStrip::default();
        mounted.settle(&mut core);
        assert!(mounted.texts.iter().any(|text| text == "archive"));
        assert!(mounted.track_takes_input);
        assert!(
            mounted.has_visible_thumb(&core),
            "the scroll thumb must be painted"
        );
        let (target, metrics) = TAB_SCROLL.get().unwrap();
        let maximum = metrics.content_size.width.0 - metrics.size.width.0;
        assert!(maximum > 48.0);
        assert_eq!(mounted.tabs.len(), TAB_NAMES.len());
        let viewport = core.measure(target).unwrap();
        let left = viewport.page.x;
        let right_edge = left + viewport.frame.size.width;
        assert!(core.measure(mounted.tabs[TAB_NAMES[3]]).unwrap().page.x >= right_edge);
        ACTIVE_TAB.with(|active| assert_eq!(active.borrow().as_str(), TAB_NAMES[0]));
        for (right, expected, label) in [(true, maximum, TAB_NAMES[3]), (false, 0.0, TAB_NAMES[0])]
        {
            mounted.last_scroll = None;
            mounted.press_end(&mut core, right);
            let (scrolled, offset) = mounted.last_scroll.expect("track issued a scroll command");
            assert_eq!(scrolled, target);
            assert!((offset.x.0 - expected).abs() < 0.5);
            core.set_scroll_offset(target, offset, u32::MAX);
            mounted.settle(&mut core);
            let chosen = mounted.tabs[label];
            let tab = core.measure(chosen).unwrap();
            let size = tab.frame.size;
            assert!(tab.page.x.0 >= left.0 - 0.5);
            assert!((tab.page.x + size.width).0 <= right_edge.0 + 0.5);
            let position = Point::new(size.width * 0.5, size.height * 0.5);
            let event = EventPayload::Press(PressEvent {
                position,
                page_position: tab.page + position,
                modifiers: Default::default(),
                clicks: 1,
            });
            core.component_event(chosen, EventKind::PressDown, &event);
            core.component_event(chosen, EventKind::PressUp, &event);
            assert!(core.component_event(chosen, EventKind::Press, &event));
            mounted.settle(&mut core);
            ACTIVE_TAB.with(|active| assert_eq!(active.borrow().as_str(), label));
        }
    }

    #[test]
    fn retained_settings_and_pair_use_the_same_visual_cycle_as_the_tabs() {
        let first = Target::Document(1);
        let second = Target::Secondary(1);
        let other = Target::Document(2);
        let list = [first, second, Target::Settings, other];
        assert_eq!(cycle(&list, first, true), Some(second));
        assert_eq!(cycle(&list, second, true), Some(Target::Settings));
        assert_eq!(cycle(&list, other, true), Some(first));
        assert_eq!(cycle(&list, first, false), Some(other));
        assert_eq!(first.lock_key(), second.lock_key());
        assert_ne!(other.lock_key(), second.lock_key());
    }

    #[test]
    fn reorder_preserves_open_documents_and_insertions_after_settings() {
        let (a, b, c, d) = (
            Row::Document(1),
            Row::Document(2),
            Row::Document(3),
            Row::Document(4),
        );
        let mut rows = vec![a, b, c, Row::Settings];
        assert!(reorder(&mut rows, Row::Settings, Some(b)));
        assert_eq!(rows, [a, Row::Settings, b, c]);
        assert!(!reorder(&mut rows, b, Some(c)));
        assert!(reorder(&mut rows, a, None));
        assert_eq!(rows, [Row::Settings, b, c, a]);
        assert_eq!(
            keep_order(&rows, &[a, d, c, Row::Settings]),
            [Row::Settings, c, a, d]
        );
    }
}
