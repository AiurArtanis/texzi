use super::*;
use crate::editor_owner::SearchScope;
use markdown::{ParseOptions, mdast};
use std::{collections::BTreeSet, ops::Range, time::Duration};

const MAX_BYTES: usize = 256 * 1024;
const MAX_ITEMS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    title: String,
    span: Range<usize>,
    content: usize,
    level: u8,
    parent: Option<usize>,
    depth: usize,
    branch: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Outline {
    Loading,
    Limited,
    Unavailable,
    Ready(u64, Vec<Entry>, bool),
}

fn walk(root: &mdast::Node, mut visit: impl FnMut(&mdast::Node) -> bool) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if !visit(node) {
            break;
        }
        if let Some(children) = node.children() {
            stack.extend(children.iter().rev());
        }
    }
}

fn heading_text(heading: &mdast::Heading, source: &str) -> (String, Option<usize>) {
    let mut title = String::new();
    let mut first = None;
    for child in &heading.children {
        walk(child, |node| {
            let (label, skip) = match node {
                mdast::Node::Text(node) => (node.value.as_str(), 0),
                mdast::Node::InlineCode(node) => {
                    let start = node.position.as_ref().map(|p| p.start.offset);
                    let skip = start
                        .and_then(|start| source.get(start..))
                        .map_or(0, |raw| raw.bytes().take_while(|&ch| ch == b'`').count());
                    (node.value.as_str(), skip)
                }
                mdast::Node::Image(node) => (node.alt.as_str(), 0),
                mdast::Node::Break(_) => (" ", 0),
                _ => return true,
            };
            if first.is_none() && !label.trim().is_empty() {
                first = node.position().map(|position| position.start.offset + skip);
            }
            title.push_str(label);
            true
        });
    }
    let caption = title
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (caption, first)
}

fn extract(source: &str) -> Result<(Vec<Entry>, bool), Outline> {
    if source.len() > MAX_BYTES {
        return Err(Outline::Limited);
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut truncated = false;
    let mut options = ParseOptions::gfm();
    options.constructs.frontmatter = true;
    options.constructs.math_flow = true;
    let ast = markdown::to_mdast(source, &options).map_err(|_| Outline::Unavailable)?;
    let mut ancestors = Vec::<(u8, usize)>::new();
    walk(&ast, |node| {
        let mdast::Node::Heading(heading) = node else {
            return true;
        };
        let Some(pos) = &heading.position else {
            return true;
        };
        if entries.len() >= MAX_ITEMS {
            truncated = true;
            return false;
        }
        let (title, first) = heading_text(heading, source);
        while ancestors
            .last()
            .is_some_and(|(level, _)| *level >= heading.depth)
        {
            ancestors.pop();
        }
        let parent = ancestors.last().map(|(_, index)| *index);
        if let Some(index) = parent {
            entries[index].branch = true;
        }
        let span = pos.start.offset..pos.end.offset;
        let content = first.unwrap_or(span.start);
        ancestors.push((heading.depth, entries.len()));
        entries.push(Entry {
            title,
            span,
            content,
            level: heading.depth,
            parent,
            depth: ancestors.len() - 1,
            branch: false,
        });
        true
    });
    Ok((entries, truncated))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Outline,
    Minimap,
}

impl Kind {
    fn width(self) -> f32 {
        match self {
            Self::Outline => 168.0,
            Self::Minimap => 64.0,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Outline => "文档大纲",
            Self::Minimap => "代码缩略图",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy)]
pub(super) struct PaneState {
    width: Signal<f32>,
    collapsed: Signal<bool>,
    drawer: Signal<bool>,
    pub(super) viewport: Signal<(u32, u32)>,
}

impl PaneState {
    pub(super) fn new() -> Self {
        Self {
            width: signal(0.0),
            collapsed: signal(false),
            drawer: signal(false),
            viewport: signal((0, 0)),
        }
    }

    fn narrow(self, kind: Kind) -> bool {
        self.width.get() < 240.0 + kind.width()
    }

    fn open(self, kind: Kind) -> bool {
        if self.narrow(kind) {
            self.drawer.get()
        } else {
            !self.collapsed.get()
        }
    }
}

fn kind(doc: &Document) -> Option<Kind> {
    if !doc.editable_body_ready() {
        return None;
    }
    let language = doc.source_language()?;
    match (language == source_highlight::MARKDOWN, doc.displayed_rich()) {
        (true, true) => Some(Kind::Outline),
        (false, false) => Some(Kind::Minimap),
        _ => None,
    }
}

fn configured(shell: &Shell, doc: &Document) -> Option<(Side, Kind)> {
    if shell.zen.get() {
        return None;
    }
    configured_accessory(shell, doc)
}

fn configured_accessory(shell: &Shell, doc: &Document) -> Option<(Side, Kind)> {
    let side = match shell.preference(settings::MINIMAP).as_str() {
        Some("left") => Side::Left,
        Some("right") => Side::Right,
        _ => return None,
    };
    Some((side, kind(doc)?))
}

pub(super) fn minimap_visible(shell: &Shell, doc: &Document) -> bool {
    configured(shell, doc)
        .is_some_and(|(_, kind)| kind == Kind::Minimap && doc.auxiliary.open(kind))
}

pub(super) fn command_available(shell: &Shell) -> bool {
    !shell.zen.get() && shell.current().is_some_and(|doc| kind(&doc).is_some())
}

pub(super) fn dismiss_drawer(shell: &Shell) -> bool {
    let Some(doc) = shell.current() else {
        return false;
    };
    if !visible_drawer(shell, &doc) {
        return false;
    }
    doc.auxiliary.drawer.set(false);
    shell.focus_active_page();
    true
}

pub(super) fn visible_drawer(shell: &Shell, doc: &Document) -> bool {
    configured(shell, doc)
        .is_some_and(|(_, kind)| doc.auxiliary.narrow(kind) && doc.auxiliary.drawer.get())
}

#[cfg(test)]
pub(super) fn drawer_open(doc: &Document) -> bool {
    doc.auxiliary.drawer.get()
}

pub(super) fn toggle(shell: &Rc<Shell>) {
    if shell.escape_blocked() || !command_available(shell) {
        return;
    }
    let Some(doc) = shell.current() else { return };
    let Some(kind) = kind(&doc) else { return };
    let pane = doc.auxiliary;
    if configured(shell, &doc).is_none() {
        let root = shell.root.get();
        let (_, source) = shell.settings.effective(settings::MINIMAP, root.as_deref());
        let scope = root.as_deref().filter(|_| source == "当前文件夹");
        if !shell
            .settings
            .apply(settings::MINIMAP, scope, Some("right".into()))
        {
            return;
        }
        pane.collapsed.set(false);
        pane.drawer.set(pane.narrow(kind));
    } else if pane.narrow(kind) {
        pane.drawer.update(|open| *open = !*open);
        if !pane.drawer.get_untracked() {
            shell.focus_active_page();
        }
    } else {
        pane.collapsed.update(|collapsed| *collapsed = !*collapsed);
    }
}

#[derive(Clone)]
struct Scope {
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
}

impl Scope {
    fn live(&self) -> bool {
        let shell = &self.shell;
        let document = if self.second {
            shell.visible_split()
        } else {
            shell.primary()
        };
        !shell.settings_active()
            && !shell.modal.get()
            && self.doc.pending_mode.get_untracked().is_none()
            && document.is_some_and(|doc| Rc::ptr_eq(&doc, &self.doc))
    }

    fn activate(&self) -> bool {
        if !self.live() || self.shell.escape_blocked() || self.doc.gate.busy() {
            return false;
        }
        self.shell.leave_editor_document(Some(self.doc.id));
        self.shell.second_active.set(self.second);
        true
    }

    fn focus_editor(&self) {
        if self.live() && self.shell.second_active.get_untracked() == self.second {
            self.shell.focus_group(if self.second { 2 } else { 1 });
        }
    }

    fn visible(&self, kind: Kind) -> bool {
        configured(&self.shell, &self.doc)
            .is_some_and(|(_, active)| active == kind && self.doc.auxiliary.open(kind))
    }

    fn scroll_code(&self, line: u32) {
        if self.visible(Kind::Minimap)
            && self.activate()
            && let Some(api) = self.doc.reference.api::<EditorApi>()
        {
            api.scroll_to_line(line);
        }
    }
}

pub(super) fn layout(
    shell: Rc<Shell>,
    doc: Rc<Document>,
    second: bool,
    content: impl IntoElement,
) -> impl IntoElement {
    let pane = doc.auxiliary;
    let scope = Scope { shell, doc, second };
    let config_scope = scope.clone();
    let config = computed(move || configured(&config_scope.shell, &config_scope.doc));
    let side = computed(move || config.get().map(|(side, _)| side));
    let narrow = computed(move || config.get().is_some_and(|(_, kind)| pane.narrow(kind)));
    let is_open = computed(move || config.get().is_some_and(|(_, kind)| pane.open(kind)));
    let drawer_scope = scope.clone();
    effect(move || {
        let shell = &drawer_scope.shell;
        let usable = configured_accessory(shell, &drawer_scope.doc)
            .is_some_and(|(_, kind)| shell.zen_layout_is_transient() || pane.narrow(kind));
        if !usable
            || shell.second_active.get() != second
            || shell.modal.get()
            || shell.settings_active()
        {
            pane.drawer.set(false);
        }
    });
    let trigger_scope = scope.clone();
    view()
        .relative()
        .test_id("texzi.editor.accessory.group")
        .flex_row()
        .style_when(
            move || side.get() == Some(Side::Left),
            |row| row.flex_row_reverse(),
        )
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .on_layout(move |bounds: &Bounds<Points>| {
            let width = bounds.size.width.0;
            if width.is_finite() && pane.width.get_untracked() != width {
                pane.width.set(width);
            }
        })
        .child(content)
        .child(dynamic(move || {
            let (_, kind) = config.get()?;
            if is_open.get() {
                return Some(surface(scope.clone(), pane, kind, side, narrow).into_element());
            }
            let open = trigger_scope.clone();
            Some(
                view()
                    .test_id("texzi.editor.accessory.trigger")
                    .absolute()
                    .top(px(4.0))
                    .z_index(2)
                    .style_when(move || side.get() == Some(Side::Left), |v| v.left(px(4.0)))
                    .style_when(
                        move || side.get() == Some(Side::Right),
                        |v| v.right(px(4.0)),
                    )
                    .child(
                        icon_button(OUTLINE_ICON, kind.title(), 26.0, 14.0).on_press(
                            move |_: &()| {
                                if open.activate() {
                                    if pane.narrow(kind) {
                                        pane.drawer.set(true);
                                    } else {
                                        pane.collapsed.set(false);
                                    }
                                }
                            },
                        ),
                    )
                    .into_element(),
            )
        }))
}

fn surface(
    scope: Scope,
    pane: PaneState,
    kind: Kind,
    side: Memo<Option<Side>>,
    narrow: Memo<bool>,
) -> impl IntoElement {
    let close = scope.clone();
    let dismiss = element_ref();
    let pending_focus = Cell::new(narrow.get_untracked());
    let drawer_focus = scope.clone();
    let focus_epoch = scope.shell.goto_line.focus_epoch();
    let scroll = scope.clone();
    view()
        .test_id("texzi.editor.accessory.surface")
        .role(AccessibilityRole::Group)
        .label(kind.title())
        .w(px(kind.width()))
        .max_w(relative(1.0))
        .h_full()
        .flex_shrink_0()
        .overflow_hidden()
        .bg(|| color("paper-subtle"))
        .border_color(shell_divider)
        .style_when(
            move || side.get() == Some(Side::Left),
            |v| v.border_r(shell_border),
        )
        .style_when(
            move || side.get() == Some(Side::Right),
            |v| v.border_l(shell_border),
        )
        .style_when(
            move || narrow.get(),
            |v| v.absolute().top_0().bottom_0().z_index(3),
        )
        .style_when(
            move || narrow.get() && side.get() == Some(Side::Left),
            |v| v.left_0(),
        )
        .style_when(
            move || narrow.get() && side.get() == Some(Side::Right),
            |v| v.right_0(),
        )
        .on_layout(move |_: &Bounds<Points>| {
            if dismiss.node().is_some()
                && pending_focus.replace(false)
                && drawer_focus.live()
                && drawer_focus.shell.second_active.get_untracked() == drawer_focus.second
                && drawer_focus.shell.goto_line.focus_epoch() == focus_epoch
            {
                dismiss.focus();
            }
        })
        .child(
            view()
                .h(px(28.0))
                .flex_shrink_0()
                .px(px(4.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child((kind == Kind::Outline).then(|| description(kind.title())))
                .child(
                    icon_button(CLOSE_ICON, "收起编辑器辅助区", 24.0, 12.0)
                        .element_ref(&dismiss)
                        .on_press(move |_: &()| {
                            if close.activate() {
                                if pane.narrow(kind) {
                                    pane.drawer.set(false);
                                } else {
                                    pane.collapsed.set(true);
                                }
                                close.focus_editor();
                            }
                        }),
                ),
        )
        .child(match kind {
            Kind::Outline => document_outline(scope).into_element(),
            Kind::Minimap => {
                minimap::render(scope.doc.source.clone(), pane.viewport, move |line| {
                    scroll.scroll_code(line);
                })
                .into_element()
            }
        })
}

fn description(label: &'static str) -> impl IntoElement {
    text(label)
        .text_size(px(font_size("meta")))
        .text_color(secondary_foreground)
        .px(px(10.0))
        .py(px(5.0))
}

struct ClosedBranch {
    level: u8,
    source: Rc<RefCell<SearchScope>>,
}

impl ClosedBranch {
    fn entry(&self, entries: &[Entry], revision: u64) -> Option<usize> {
        let ranges = self
            .source
            .borrow()
            .ranges(texzi_document::Revision(revision))
            .ok()?;
        let last_author_byte = ranges.first()?.end.checked_sub(1)?;
        entries.iter().position(|entry| {
            entry.branch && entry.level == self.level && entry.span.contains(&last_author_byte)
        })
    }
}

fn document_outline(scope: Scope) -> impl IntoElement {
    let doc = scope.doc.clone();
    let target = doc.clone();
    let revision = computed(move || {
        let _ = target.source.has_selection();
        target
            .source
            .search_snapshot()
            .ok()
            .map(|(snap, _)| snap.revision.0)
    });
    let target = doc.clone();
    let outline = signal(Outline::Loading);
    let request_id = Rc::new(Cell::new(0_u64));
    let retired = request_id.clone();
    cleanup(move || retired.set(retired.get().wrapping_add(1)));
    effect(move || {
        let id = request_id.get().wrapping_add(1);
        request_id.set(id);
        let Some(revision) = revision.get() else {
            outline.set(Outline::Unavailable);
            return;
        };
        let Ok((snapshot, _)) = target.source.search_snapshot() else {
            outline.set(Outline::Unavailable);
            return;
        };
        if snapshot.body.source().len_bytes() > MAX_BYTES {
            outline.set(Outline::Limited);
            return;
        }
        if !matches!(outline.get_untracked(), Outline::Ready(..)) {
            outline.set(Outline::Loading);
        }
        let text = snapshot.body.source().clone();
        let current = request_id.clone();
        spawn(async move {
            timer(Duration::from_millis(90)).await;
            if current.get() != id {
                return;
            }
            let result = blocking(move || extract(&text.to_string())).await;
            if current.get() == id {
                outline.set(match result {
                    Ok(Ok((entries, truncated))) => Outline::Ready(revision, entries, truncated),
                    Ok(Err(state)) => state,
                    Err(error) => {
                        log::warn!("文档大纲任务失败：{error}");
                        Outline::Unavailable
                    }
                });
            }
        });
    });
    let target = doc.clone();
    let active_byte = computed(move || {
        let native = target.gate.selection_view();
        native.track_selection();
        let state = native.snapshot().ok()?;
        state
            .selections
            .ranges
            .get(state.selections.primary)
            .map(|&(_, head)| head)
    });
    let branches = Rc::new(RefCell::new(Vec::<ClosedBranch>::new()));
    let pending = doc.pending_mode;
    let focus_scope = doc
        .auto_save
        .control_focus(move || pending.get_untracked().is_some());
    nsh_core::element::scroll()
        .element_ref(&focus_scope)
        .flex_1()
        .min_h(px(0.0))
        .child(dynamic(move || match outline.get() {
            Outline::Loading => description("正在生成大纲…").into_element(),
            Outline::Limited => description("此文档超出大纲分析范围。").into_element(),
            Outline::Unavailable => description("暂时无法生成大纲。").into_element(),
            Outline::Ready(_, entries, _) if entries.is_empty() => {
                description("没有可显示的大纲条目。").into_element()
            }
            Outline::Ready(revision, entries, truncated) => outline_rows(
                scope.clone(),
                revision,
                entries,
                active_byte,
                branches.clone(),
                truncated,
            )
            .into_element(),
        }))
}

fn outline_rows(
    scope: Scope,
    revision: u64,
    entries: Vec<Entry>,
    active_byte: Memo<Option<usize>>,
    branches: Rc<RefCell<Vec<ClosedBranch>>>,
    truncated: bool,
) -> impl IntoElement {
    let collapsed = signal(
        branches
            .borrow()
            .iter()
            .filter_map(|branch| branch.entry(&entries, revision))
            .collect::<BTreeSet<_>>(),
    );
    let entries = Rc::new(entries);
    let tree = entries.clone();
    let active = computed(move || {
        let byte = active_byte.get()?;
        let index = active_entry(&tree, byte)?;
        Some(collapsed.with(|set| nearest_visible(&tree, index, set)))
    });
    let controls = Rc::new(
        (0..entries.len())
            .map(|_| element_ref())
            .collect::<Vec<_>>(),
    );
    let focused = signal(None::<usize>);
    let edit_tree = entries.clone();
    let native = scope.doc.source.clone();
    let fold: Rc<dyn Fn(usize, bool)> = Rc::new(move |index, close| {
        if !native
            .search_snapshot()
            .is_ok_and(|(snapshot, _)| snapshot.revision.0 == revision)
        {
            return;
        }
        let mut branches = branches.borrow_mut();
        branches.retain(|mark| {
            mark.entry(&edit_tree, revision)
                .is_some_and(|marked| marked != index)
        });
        if close {
            let entry = &edit_tree[index];
            let start = entry
                .content
                .min(entry.span.end.saturating_sub(1))
                .max(entry.span.start);
            let Ok(source) = native.freeze_search_scope(&[(start, entry.span.end)]) else {
                return;
            };
            branches.push(ClosedBranch {
                level: entry.level,
                source,
            });
        }
        collapsed.set(
            branches
                .iter()
                .filter_map(|mark| mark.entry(&edit_tree, revision))
                .collect(),
        );
    });
    let tree = entries.clone();
    let keys = controls.clone();
    let by_key = fold.clone();
    effect(move || {
        let Some(index) = focused.get() else { return };
        for key in ["up", "down", "left", "right"] {
            let entries = tree.clone();
            let controls = keys.clone();
            let fold = by_key.clone();
            on_key_with(
                key,
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    ..Default::default()
                },
                move |_| {
                    let target = match key {
                        "left"
                            if entries[index].branch
                                && !collapsed.with(|set| set.contains(&index)) =>
                        {
                            fold(index, true);
                            None
                        }
                        "left" => entries[index].parent,
                        "right"
                            if entries[index].branch
                                && collapsed.with(|set| set.contains(&index)) =>
                        {
                            fold(index, false);
                            None
                        }
                        "right" if entries[index].branch => Some(index + 1),
                        "up" => collapsed
                            .with(|set| (0..index).rev().find(|&i| visible(&entries, i, set))),
                        "down" => collapsed.with(|set| {
                            (index + 1..entries.len()).find(|&i| visible(&entries, i, set))
                        }),
                        _ => None,
                    };
                    if let Some(target) = target {
                        controls[target].focus();
                    }
                },
            );
        }
    });
    let rows = entries
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, entry)| {
            let tree = entries.clone();
            let scope = scope.clone();
            let control = controls[index];
            let fold = fold.clone();
            when(
                move || collapsed.with(|set| visible(&tree, index, set)),
                move || {
                    outline_row(
                        scope.clone(),
                        revision,
                        index,
                        entry.clone(),
                        active,
                        collapsed,
                        focused,
                        control,
                        fold.clone(),
                    )
                },
            )
        })
        .collect::<Vec<_>>();
    view()
        .px(px(5.0))
        .gap(px(2.0))
        .children(rows)
        .child(when(move || truncated, || description("仅显示前 512 项。")))
}

fn active_entry(entries: &[Entry], byte: usize) -> Option<usize> {
    entries
        .partition_point(|entry| entry.span.start <= byte)
        .checked_sub(1)
}

fn visible(entries: &[Entry], index: usize, collapsed: &BTreeSet<usize>) -> bool {
    nearest_visible(entries, index, collapsed) == index
}

fn nearest_visible(entries: &[Entry], mut visible: usize, collapsed: &BTreeSet<usize>) -> usize {
    let index = visible;
    let mut parent = entries[index].parent;
    while let Some(index) = parent {
        if collapsed.contains(&index) {
            visible = index;
        }
        parent = entries[index].parent;
    }
    visible
}

fn outline_row(
    scope: Scope,
    revision: u64,
    index: usize,
    entry: Entry,
    active: Memo<Option<usize>>,
    collapsed: Signal<BTreeSet<usize>>,
    focused: Signal<Option<usize>>,
    control: ElementRef,
    fold: Rc<dyn Fn(usize, bool)>,
) -> impl IntoElement {
    let level = format!("H{}", entry.level);
    let title = if entry.title.is_empty() {
        "空标题".into()
    } else {
        entry.title.clone()
    };
    let name = format!("{level} {title}");
    let toggle_name = format!("折叠或展开 {title}");
    view()
        .flex_row()
        .items_center()
        .pl(px(2.0 + entry.depth.min(4) as f32 * 10.0))
        .style_when(
            move || active.get() == Some(index),
            |v| v.bg(|| color("pill-active")).rounded(px(6.0)),
        )
        .child(when(
            move || entry.branch,
            move || {
                let fold = fold.clone();
                view()
                    .role(AccessibilityRole::Button)
                    .label(toggle_name.clone())
                    .accessibility_state(move || nsh_core::AccessibilityState {
                        expanded: Some(collapsed.with(|set| !set.contains(&index))),
                        ..Default::default()
                    })
                    .w(px(23.0))
                    .h(px(27.0))
                    .items_center()
                    .justify_center()
                    .app_class(CONTROL_STATES)
                    .child(text(move || {
                        if collapsed.with(|set| set.contains(&index)) {
                            "›"
                        } else {
                            "⌄"
                        }
                    }))
                    .on_press(move |_: &()| {
                        fold(index, !collapsed.with(|set| set.contains(&index)));
                        control.focus();
                    })
            },
        ))
        .child(when(
            move || !entry.branch,
            || view().w(px(23.0)).flex_shrink_0(),
        ))
        .child(
            view()
                .role(AccessibilityRole::Button)
                .element_ref(&control)
                .label(name)
                .accessibility_state(move || nsh_core::AccessibilityState {
                    selected: active.get() == Some(index),
                    ..Default::default()
                })
                .flex_1()
                .min_w(px(0.0))
                .h(px(28.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(3.0))
                .rounded(px(6.0))
                .app_class(CONTROL_STATES)
                .child(
                    text(level)
                        .text_color(secondary_foreground)
                        .text_size(px(font_size("meta"))),
                )
                .child(
                    text(title)
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail),
                )
                .on_focus(move |_: &()| focused.set(Some(index)))
                .on_blur(move |_: &()| {
                    if focused.get_untracked() == Some(index) {
                        focused.set(None);
                    }
                })
                .on_press(move |_: &()| {
                    jump(&scope, revision, &entry);
                }),
        )
}

fn jump(scope: &Scope, revision: u64, entry: &Entry) {
    let doc = &scope.doc;
    if !scope.visible(Kind::Outline) || !scope.activate() {
        return;
    }
    let result = doc
        .gate
        .with_visible_projection(revision, |projection| {
            projection.nearest_rich_position(entry.content)
        })
        .flatten()
        .ok_or_else(|| "大纲条目当前没有可编辑位置。".to_owned())
        .and_then(|pos| doc.gate.find_rich_select(revision, pos..pos));
    if result.is_err() {
        scope
            .shell
            .notice
            .set("大纲条目已变化或当前无法定位。".into());
        return;
    }
    doc.auxiliary.drawer.set(false);
    scope.focus_editor();
    let owner = scope.shell.owner.clone();
    let scope = scope.clone();
    owner.run(|| {
        spawn(async move {
            let _ = next_frame().await;
            if scope.live()
                && scope.shell.second_active.get_untracked() == scope.second
                && scope.doc.displayed_rich()
                && let Some(api) = scope.doc.rich_reference.api::<RichEditorApi>()
            {
                api.reveal_primary_caret(None);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, PressEvent,
        element::{Environment, JsEvent, Root},
    };
    use std::collections::BTreeMap;

    thread_local! {
        static VIEWPORTS: Cell<Option<(u32, usize)>> = const { Cell::new(None) };
    }

    #[component]
    fn AccessoryFixture() -> impl IntoElement {
        let shell = Shell::new();
        let markdown = shell.add_with_mode(
            NativeView::fixture("# 真实标题\n\n正文\n\n## 第二段\n\n内容\n"),
            Some("大纲.md".into()),
            Some(true),
        );
        let code = (0..220)
            .map(|n| format!("    let line_{n} = {n};\n"))
            .collect::<String>();
        let code = shell.unlisted_document(
            NativeView::fixture(&code),
            Some("缩略图.rs".into()),
            Some(false),
        );
        let code = shell.mount_split(&code, false).unwrap();
        let left = shell.clone();
        let right = shell.clone();
        let source = markdown.gate.clone();
        let map_view = code.reference;
        let outline_view = markdown.gate.clone();
        view()
            .size_full()
            .child(
                view().h(px(25.0)).flex_row().children([
                    nsh_base::button()
                        .accessibility_label("测试开启辅助区")
                        .on_press(move |_: &()| toggle(&left)),
                    nsh_base::button()
                        .accessibility_label("测试将辅助区移左")
                        .on_press(move |_: &()| {
                            assert!(right.settings.apply(
                                settings::MINIMAP,
                                None,
                                Some("left".into())
                            ));
                        }),
                    nsh_base::button()
                        .accessibility_label("测试切换 Markdown 纯文本")
                        .on_press(move |_: &()| source.to_source()),
                    nsh_base::button()
                        .accessibility_label("测试读取两组位置")
                        .on_press(move |_: &()| {
                            let code = map_view
                                .api::<EditorApi>()
                                .unwrap()
                                .visible_range()
                                .start
                                .line;
                            let outline =
                                outline_view.selection_view().snapshot().unwrap().selections;
                            VIEWPORTS.set(Some((code, outline.ranges[outline.primary].1)));
                        }),
                ]),
            )
            .child(super::super::groups(shell))
    }

    #[derive(Default)]
    struct Mounted {
        labels: BTreeMap<NodeId, String>,
        anchors: BTreeMap<NodeId, String>,
    }

    impl Mounted {
        fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
            for _ in 0..12 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::ViewProps { id, props } => {
                                if let Some(label) = props.accessibility.label {
                                    self.labels.insert(id, label.to_string());
                                } else {
                                    self.labels.remove(&id);
                                }
                                if let Some(anchor) = props.test_id {
                                    self.anchors.insert(id, anchor.to_string());
                                } else {
                                    self.anchors.remove(&id);
                                }
                            }
                            MountItem::AccessibilityLabel { id, label } => {
                                if let Some(label) = label {
                                    self.labels.insert(id, label.to_string());
                                } else {
                                    self.labels.remove(&id);
                                }
                            }
                            MountItem::Delete { id } => {
                                self.labels.remove(&id);
                                self.anchors.remove(&id);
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
                        } => core.component_layout(host, id, &listener, frame),
                        JsEvent::Event(id, EventKind::Layout, payload) => {
                            core.component_event(id, EventKind::Layout, &payload);
                        }
                        _ => {}
                    }
                }
            }
            self.labels.retain(|id, _| core.measure(*id).is_some());
            self.anchors.retain(|id, _| core.measure(*id).is_some());
        }

        fn press(&mut self, core: &mut Core<ApproxTextEngine>, label: &str) {
            let node = self
                .labels
                .iter()
                .find_map(|(&id, name)| (name == label).then_some(id))
                .unwrap();
            let target = core.measure(node).unwrap();
            let position = Point::new(
                target.frame.size.width * 0.5,
                target.frame.size.height * 0.5,
            );
            assert!(core.component_event(
                node,
                EventKind::Press,
                &EventPayload::Press(PressEvent {
                    position,
                    page_position: target.page + position,
                    modifiers: Default::default(),
                    clicks: 1,
                })
            ));
            self.settle(core);
        }

        fn wait_for_label(&mut self, core: &mut Core<ApproxTextEngine>, label: &str) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !self.labels.values().any(|name| name == label) {
                assert!(std::time::Instant::now() < deadline, "missing {label:?}");
                self.settle(core);
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn count(&self, anchor: &str) -> usize {
            self.anchors.values().filter(|name| *name == anchor).count()
        }

        fn left_edges(&self, core: &Core<ApproxTextEngine>, anchor: &str) -> Vec<f32> {
            let mut edges = self
                .anchors
                .iter()
                .filter_map(|(&id, name)| {
                    (name == anchor).then(|| core.measure(id).unwrap().page.x.0)
                })
                .collect::<Vec<_>>();
            edges.sort_by(f32::total_cmp);
            edges
        }

        fn widths(&self, core: &Core<ApproxTextEngine>, anchor: &str) -> Vec<f32> {
            self.anchors
                .iter()
                .filter_map(|(&id, name)| {
                    (name == anchor).then(|| core.measure(id).unwrap().frame.size.width.0)
                })
                .collect()
        }
    }

    #[test]
    fn mounted_accessories_follow_each_group_and_dock_preference() {
        const GROUP: &str = "texzi.editor.accessory.group";
        const SURFACE: &str = "texzi.editor.accessory.surface";
        const TRIGGER: &str = "texzi.editor.accessory.trigger";
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let wide = Size::new(px(1100.0), px(420.0));
        let mut core = Core::new(ApproxTextEngine, wide);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window: wide,
            ..Default::default()
        });
        core.mount_root(&Root::new::<AccessoryFixture>(|| ()));
        let mut mounted = Mounted::default();
        mounted.settle(&mut core);
        assert_eq!(mounted.count(GROUP), 2);
        assert_eq!(mounted.count(SURFACE), 0, "old preferences default off");
        assert_eq!(mounted.count(TRIGGER), 0);

        mounted.press(&mut core, "测试开启辅助区");
        let groups = mounted.left_edges(&core, GROUP);
        let panels = mounted.left_edges(&core, SURFACE);
        assert_eq!(panels.len(), 2);
        assert!(
            groups
                .iter()
                .zip(panels)
                .all(|(&group, panel)| panel > group)
        );
        mounted.press(&mut core, "测试将辅助区移左");
        assert_eq!(mounted.left_edges(&core, SURFACE), groups);
        assert!(mounted.labels.values().any(|name| name == "缩略图滚动位置"));
        mounted.press(&mut core, "测试读取两组位置");
        let (old_top, outline_head) = VIEWPORTS.take().unwrap();
        mounted.press(&mut core, "缩略图滚动位置");
        mounted.press(&mut core, "测试读取两组位置");
        let (new_top, new_outline_head) = VIEWPORTS.take().unwrap();
        assert!(new_top > old_top + 60, "代码实际滚动 {old_top}→{new_top}");
        assert_eq!(outline_head, new_outline_head);
        mounted.wait_for_label(&mut core, "H2 第二段");
        mounted.press(&mut core, "H2 第二段");
        mounted.press(&mut core, "测试读取两组位置");
        let (after_jump, heading_byte) = VIEWPORTS.take().unwrap();
        assert_eq!(new_top, after_jump);
        assert_eq!(heading_byte, "# 真实标题\n\n正文\n\n## ".len());

        core.set_viewport(Size::new(px(335.0), px(420.0)));
        mounted.settle(&mut core);
        let narrow_groups = mounted.widths(&core, GROUP);
        assert_eq!(narrow_groups.len(), 2, "{narrow_groups:?}");
        assert!(
            narrow_groups
                .iter()
                .all(|&width| width > 0.0 && width < 220.0),
            "{narrow_groups:?}"
        );
        assert_eq!(mounted.count(SURFACE), 0, "at widths {narrow_groups:?}");
        assert_eq!(mounted.widths(&core, TRIGGER), [26.0, 26.0]);
        assert!(
            !mounted
                .labels
                .values()
                .any(|name| name == "收起编辑器辅助区")
        );
        let reading_widths = mounted.widths(&core, "texzi.editor.reading-column");
        mounted.press(&mut core, "文档大纲");
        assert_eq!(mounted.count(SURFACE), 1);
        assert_eq!(
            mounted.count(TRIGGER),
            1,
            "leave the code group's trigger alone"
        );
        assert_eq!(
            mounted.left_edges(&core, SURFACE)[0],
            mounted.left_edges(&core, GROUP)[0]
        );
        assert_eq!(
            mounted.widths(&core, "texzi.editor.reading-column"),
            reading_widths
        );
        mounted.press(&mut core, "收起编辑器辅助区");
        assert_eq!(mounted.count(SURFACE), 0);
        assert_eq!(mounted.widths(&core, TRIGGER), [26.0, 26.0]);

        core.set_viewport(wide);
        mounted.settle(&mut core);
        mounted.press(&mut core, "测试切换 Markdown 纯文本");
        assert_eq!(mounted.count(SURFACE), 1);
        assert_eq!(mounted.left_edges(&core, SURFACE), [groups[1]]);
    }

    #[test]
    fn markdown_outline_uses_ast_headings_and_source_offsets() {
        let input = "---\ntitle: note\n---\n\n# 同名\n\n### *内层*\n\n```md\n# 不是标题\n```\n\n同名\n====\n\n###### 第六级\n";
        let (entries, truncated) = extract(input).unwrap();
        assert!(!truncated);
        assert_eq!(
            entries
                .iter()
                .map(|e| (e.level, e.title.as_str(), e.parent))
                .collect::<Vec<_>>(),
            [
                (1, "同名", None),
                (3, "内层", Some(0)),
                (1, "同名", None),
                (6, "第六级", Some(2))
            ]
        );
        assert_eq!(&input[entries[1].content..][.."内层".len()], "内层");
        assert_ne!(entries[0].span.start, entries[2].span.start);
    }

    #[test]
    fn collapsed_outline_branch_tracks_real_source_receipts_before_it() {
        use nsh_base::editor::{ExternalEditKind, ExternalSelections};

        let runtime = nsh_core::element::Runtime::default();
        let _enter = runtime.enter();
        let old = "# A\n\n# B\n\n### 子标题\n";
        let (entries, _) = extract(old).unwrap();
        let branch = &entries[1];
        let source = NativeView::fixture(old);
        let mark = ClosedBranch {
            level: branch.level,
            source: source
                .freeze_search_scope(&[(branch.content, branch.span.end)])
                .unwrap(),
        };
        let before = source.snapshot().unwrap();
        assert_eq!(mark.entry(&entries, before.revision), Some(1));
        let insert = branch.span.start;
        let after = source
            .edit(
                before.revision,
                before.view_epoch,
                vec![(insert..insert, "# New\n\n".into())],
                ExternalSelections {
                    ranges: vec![(0, 0)],
                    primary: 0,
                },
                ExternalEditKind::Other,
            )
            .unwrap()
            .snapshot;
        let (entries, _) = extract(&after.rope.to_string()).unwrap();
        let index = mark.entry(&entries, after.revision).unwrap();
        assert_eq!(entries[index].title, "B");
        assert_eq!(index, 2);
        assert_eq!(
            nearest_visible(&entries, 3, &BTreeSet::from([index])),
            index
        );
    }

    #[test]
    fn setext_captions_keep_distinct_suffixes() {
        let markdown = "同名\r\n第一段尾\n====\r\n\r\n同名\n第二段尾\r\n====";
        let (headings, _) = extract(markdown).unwrap();
        assert_eq!(
            headings
                .iter()
                .map(|entry| &entry.title[..])
                .collect::<Vec<_>>(),
            ["同名 第一段尾", "同名 第二段尾"]
        );
        assert_eq!(
            &markdown[headings[1].span.clone()],
            "同名\n第二段尾\r\n===="
        );
    }
}
