use super::*;
use std::{
    fs,
    path::{Component, Prefix},
};
use texzi_search::Rope;
use unicode_segmentation::UnicodeSegmentation;

const MENU_ENTRY_LIMIT: usize = 128;
const MENU_SCAN_LIMIT: usize = 512;
const COLLAPSE_BELOW: f32 = 760.0;
const FOLDER_WIDTH: f32 = 140.0;
const LEAF_WIDTH: f32 = 240.0;
const EXTERNAL_LEAF_MIN: f32 = 96.0;
const CHEVRON_WIDTH: f32 = 9.0;
const DRAFT_TITLE_LEN: usize = 28;
const SLOT_ID: &str = "texzi.breadcrumbs.slot";
const CHEVRON_RIGHT: &str = "chevron-right";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Segment {
    label: String,
    browse: PathBuf,
}

#[derive(Clone, PartialEq, Eq)]
enum PathDisplay {
    Path(BrowseScope, Vec<Segment>),
    Literal(String),
    Draft(String),
}

#[derive(Clone, PartialEq, Eq)]
enum BrowseScope {
    Workspace(PathBuf),
    External {
        anchor: PathBuf,
        document: u64,
        origin: PathBuf,
    },
}

impl BrowseScope {
    fn current_root(&self, shell: &Shell) -> Option<PathBuf> {
        match self {
            Self::Workspace(root) => {
                let current = shell.root.get_untracked()?.canonicalize().ok()?;
                (current == *root).then_some(current)
            }
            Self::External {
                anchor,
                document,
                origin,
            } => {
                let visible = !shell.settings_active()
                    && shell
                        .primary()
                        .into_iter()
                        .chain(shell.visible_split())
                        .any(|doc| {
                            doc.id == *document
                                && doc.path.get_untracked().as_deref() == Some(origin.as_path())
                        });
                visible.then(|| anchor.canonicalize().ok()).flatten()
            }
        }
    }

    fn is_external(&self) -> bool {
        matches!(self, Self::External { .. })
    }
}

fn segments(root: &Path, document: &Path) -> Option<Vec<Segment>> {
    let relative = document.strip_prefix(root).ok()?;
    let mut parts = relative.components().peekable();
    parts.peek()?;
    let mut directory = root.to_path_buf();
    let mut segments = vec![Segment {
        label: root
            .file_name()
            .unwrap_or_else(|| root.as_os_str())
            .to_string_lossy()
            .into_owned(),
        browse: directory.clone(),
    }];
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return None;
        };
        if parts.peek().is_some() {
            directory.push(name);
        }
        segments.push(Segment {
            label: name.to_string_lossy().into_owned(),
            browse: directory.clone(),
        });
    }
    Some(segments)
}

struct Entry {
    name: String,
    path: PathBuf,
    directory: bool,
}

fn scoped_path(root: &Path, candidate: &Path) -> Option<PathBuf> {
    let exact = candidate.canonicalize().ok()?;
    exact.starts_with(root).then_some(exact)
}

fn resolved_segments(root: &Path, document: &Path) -> Option<(PathBuf, Vec<Segment>)> {
    if !root.is_absolute()
        || !document.is_absolute()
        || document
            .components()
            .any(|part| part == Component::ParentDir)
    {
        return None;
    }
    let exact_root = root.canonicalize().ok()?;
    let exact_document = scoped_path(&exact_root, document)?;
    if !exact_document.is_file() {
        return None;
    }
    let mut trail = segments(&exact_root, &exact_document)?;
    trail.last_mut()?.label = document.file_name()?.to_string_lossy().into_owned();
    Some((exact_root, trail))
}

fn absolute_segments(document: &Path) -> Option<(PathBuf, Vec<Segment>)> {
    if !document.is_absolute() {
        return None;
    }
    let anchor = document.ancestors().last()?;
    let Component::Prefix(prefix) = anchor.components().next()? else {
        return None;
    };
    if !matches!(
        prefix.kind(),
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _)
    ) {
        return None;
    }
    let mut trail = segments(anchor, document)?;
    trail.first_mut()?.label = display_path(anchor)
        .trim_end_matches(['\\', '/'])
        .to_owned();
    Some((anchor.to_path_buf(), trail))
}

fn first_draft_line(source: &Rope) -> Option<String> {
    let line = source.lines().find_map(|line| {
        let start = line.chars().position(|ch| !ch.is_whitespace())?;
        let line = line.slice(start..);
        let hashes = line.chars().take(7).take_while(|ch| *ch == '#').count();
        if !(1..=6).contains(&hashes)
            || !matches!(line.get_char(hashes), None | Some(' ' | '\t' | '\n' | '\r'))
        {
            return Some(line);
        }
        let line = line.slice(hashes..);
        let start = line.chars().position(|ch| !ch.is_whitespace())?;
        Some(line.slice(start..))
    })?;
    let mut prefix = String::new();
    for chunk in line.chunks() {
        prefix.push_str(chunk);
        let mut graphemes = prefix.trim_end().grapheme_indices(true);
        if let Some((end, _)) = graphemes.nth(DRAFT_TITLE_LEN - 1)
            && graphemes.next().is_some()
        {
            prefix.truncate(end);
            return Some(format!("{}…", prefix.trim_end()));
        }
    }
    Some(prefix.trim_end().to_owned())
}

fn draft_title(document: &Document) -> String {
    document
        .source
        .body_snapshot()
        .and_then(|snapshot| first_draft_line(snapshot.body.source()))
        .unwrap_or_else(|| document.untitled_name())
}

fn directory_entries(root: &Path, directory: &Path) -> Result<(Vec<Entry>, bool), &'static str> {
    let canonical = scoped_path(root, directory).ok_or(crate::i18n::text(
        "breadcrumbs.folderMovedOrOutsideThisWorkspace",
    ))?;
    let items =
        fs::read_dir(canonical).map_err(|_| crate::i18n::text("breadcrumbs.cannotReadFolder"))?;
    let mut iter = items.take(MENU_SCAN_LIMIT + 1);
    let mut found = Vec::new();
    for raw in iter.by_ref().take(MENU_SCAN_LIMIT).flatten() {
        if let Ok(kind) = raw.file_type()
            && (kind.is_dir() || kind.is_file())
        {
            found.push(Entry {
                name: raw.file_name().to_string_lossy().into_owned(),
                path: raw.path(),
                directory: kind.is_dir(),
            });
        }
    }
    let clipped = iter.next().is_some() || found.len() > MENU_ENTRY_LIMIT;
    found.sort_by_cached_key(|item| (!item.directory, item.name.to_lowercase(), item.name.clone()));
    found.truncate(MENU_ENTRY_LIMIT);
    Ok((found, clipped))
}

pub(super) const MENU_PADDING: f32 = 4.0;
const MENU_ROW_HEIGHT: f32 = 30.0;
const MENU_ROW_INSET: f32 = 10.0;
const MENU_ICON: f32 = 16.0;
const MENU_GAP: f32 = 8.0;

pub(super) fn file_icon(path: &Path) -> &'static str {
    file_kind(path)
        .and_then(|kind| kind.tree_icon)
        .unwrap_or("open-docs")
}

fn menu_icon(icon: &'static str) -> View {
    view()
        .size(px(MENU_ICON))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(shell_glyph(icon, MENU_ICON))
}

// Both menus reserve the same icon column, even for unknown file types and settings.
pub(super) fn file_row(
    icon: &'static str,
    label: String,
    active: bool,
) -> nsh_base::MenuItemElement {
    nsh_base::menu_item()
        .h(px(MENU_ROW_HEIGHT))
        .w_full()
        .px(px(MENU_ROW_INSET))
        .gap(px(MENU_GAP))
        .flex_row()
        .items_center()
        .rounded(px(6.0))
        .app_class(CONTROL_STATES)
        .style_when(active, |style| {
            style
                .bg(selected_surface)
                .text_color(|| color("selected-text"))
        })
        .child(menu_icon(icon))
        .child(view().flex_1().min_w(px(0.0)).child(menu_label(label)))
}

fn menu_label(label: String) -> impl IntoElement {
    text(label)
        .min_w(px(0.0))
        .text_size(px(12.5))
        .line_height(px(18.0))
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
}

fn note(label: impl Into<SharedString>) -> impl IntoElement {
    nsh_base::menu_item()
        .h(px(MENU_ROW_HEIGHT))
        .w_full()
        .px(px(MENU_ROW_INSET))
        .flex_row()
        .items_center()
        .disabled(true)
        .child(text(label.into()).text_color(secondary_foreground))
}

fn directory_menu(shell: Rc<Shell>, scope: BrowseScope, directory: PathBuf) -> View {
    let rows = view().w_full().p(px(MENU_PADDING));
    let Some(root) = scope.current_root(&shell) else {
        return rows.child(note(crate::i18n::text("breadcrumbs.browsingScopeChanged")));
    };
    match directory_entries(&root, &directory) {
        Err(error) => rows.child(note(error)),
        Ok((entries, false)) if entries.is_empty() => {
            rows.child(note(crate::i18n::text("breadcrumbs.noFilesOrSubfolders")))
        }
        Ok((entries, clipped)) => rows
            .children(entries.into_iter().map(|item| {
                if item.directory {
                    directory_submenu(shell.clone(), scope.clone(), item.name, item.path)
                } else {
                    let open = shell.clone();
                    let scope = scope.clone();
                    file_row(file_icon(&item.path), item.name.clone(), false)
                        .accessibility_label(item.name)
                        .on_select(move |_: &()| {
                            let Some(root) = scope.current_root(&open) else {
                                return;
                            };
                            let Some(path) = scoped_path(&root, &item.path).filter(|p| p.is_file())
                            else {
                                open.notice.set(
                                    crate::i18n::text("breadcrumbs.fileMovedOrOutsideThisScope")
                                        .into(),
                                );
                                return;
                            };
                            open.open(&path);
                            open.restore_editor_focus();
                        })
                        .into_element()
                }
            }))
            .child(clipped.then(|| {
                note(
                    shell
                        .settings
                        .shortcut_hint("texzi.navigation.spotlight")
                        .map_or_else(
                            || crate::i18n::text("breadcrumbs.tooManyItemsPalette").to_owned(),
                            |key| {
                                crate::i18n::format(
                                    "breadcrumbs.tooManyItemsContinueSearchingCtrlK",
                                    &[("key", &key)],
                                )
                            },
                        ),
                )
            })),
    }
}

fn directory_submenu(
    shell: Rc<Shell>,
    scope: BrowseScope,
    name: String,
    directory: PathBuf,
) -> AnyElement {
    nsh_base::submenu()
        .offset(px(4.0))
        .trigger(
            view()
                .h(px(MENU_ROW_HEIGHT))
                .w_full()
                .px(px(MENU_ROW_INSET))
                .gap(px(MENU_GAP))
                .flex_row()
                .items_center()
                .rounded(px(6.0))
                .app_class(CONTROL_STATES)
                .label(name.clone())
                .child(menu_icon("folder"))
                .child(view().flex_1().min_w(px(0.0)).child(menu_label(name)))
                .child(shell_glyph(CHEVRON_RIGHT, 10.0)),
        )
        .child(dynamic(move || {
            directory_menu(shell.clone(), scope.clone(), directory.clone())
        }))
        .into_element()
}

fn crumb_button(label: String, accessibility_label: String, leaf: bool) -> View {
    view()
        .h(px(26.0))
        .max_w(px(if leaf { LEAF_WIDTH } else { FOLDER_WIDTH }))
        .min_w(px(0.0))
        .flex_shrink(1.0)
        .px(px(5.0))
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .app_class(CONTROL_STATES)
        .role(AccessibilityRole::Button)
        .label(accessibility_label)
        .window_drag(false)
        .child(
            view().flex_shrink(1.0).min_w(px(0.0)).child(
                text(label)
                    .min_w(px(0.0))
                    .text_size(px(font_size("meta")))
                    .text_color(move || color(if leaf { "ink-1" } else { "muted-readable" }))
                    .number_of_lines(1)
                    .text_overflow(if leaf {
                        EllipsizeMode::Middle
                    } else {
                        EllipsizeMode::Tail
                    })
                    .when(leaf, |name| name.font_weight(FontWeight::SEMIBOLD)),
            ),
        )
}

fn crumb(shell: Rc<Shell>, scope: BrowseScope, segment: Segment, leaf: bool) -> AnyElement {
    let directory = segment.browse;
    nsh_base::menu()
        .offset(px(4.0))
        .margin(px(5.0))
        .popup_class("w-[208px] rounded-xl")
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .trigger(crumb_button(
            segment.label.clone(),
            crate::i18n::format("breadcrumbs.browse", &[("segment", &segment.label)]),
            leaf,
        ))
        .child(dynamic(move || {
            directory_menu(shell.clone(), scope.clone(), directory.clone())
        }))
        .into_element()
}

fn collapsed(shell: Rc<Shell>, scope: BrowseScope, middle: Vec<Segment>) -> AnyElement {
    nsh_base::menu()
        .offset(px(4.0))
        .margin(px(5.0))
        .popup_class("w-[208px] rounded-xl")
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .trigger(
            crumb_button(
                "…".into(),
                crate::i18n::text("breadcrumbs.showIntermediateFolders").into(),
                false,
            )
            .flex_shrink_0(),
        )
        .child(dynamic(move || {
            view()
                .p(px(MENU_PADDING))
                .children(middle.iter().cloned().map(|segment| {
                    directory_submenu(shell.clone(), scope.clone(), segment.label, segment.browse)
                }))
        }))
        .into_element()
}

enum Badge {
    External,
    Draft,
}

fn path_badge(badge: Badge) -> impl IntoElement {
    let (label, background, foreground) = match badge {
        Badge::External => (
            crate::i18n::text("breadcrumbs.external"),
            "apricot-soft",
            "warning-fg",
        ),
        Badge::Draft => (
            crate::i18n::text("breadcrumbs.draft"),
            "selected-bg",
            "iris",
        ),
    };
    view()
        .h(px(18.0))
        .px(px(6.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .bg(move || color(background))
        .accessible(true)
        .role(AccessibilityRole::Text)
        .label(label)
        .child(
            text(label)
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || color(foreground)),
        )
}

fn static_path(label: String, badge: Badge, hit: PointerEvents) -> View {
    view()
        .pointer_events(hit)
        .h(px(29.0))
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .overflow_hidden()
        .child(path_badge(badge))
        .child(
            text(label.clone())
                .role(AccessibilityRole::Text)
                .accessible(true)
                .label(label.clone())
                .min_w(px(0.0))
                .flex_shrink(1.0)
                .text_size(px(font_size("meta")))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Middle)
                .tooltip(nsh_base::tooltip().child(text(label).max_w(px(440.0)))),
        )
}

pub(super) fn render(shell: Rc<Shell>) -> impl IntoElement {
    render_for(shell, None, PointerEvents::Auto)
}

pub(super) fn render_title(shell: Rc<Shell>) -> impl IntoElement {
    // Spare width belongs to the caption underneath. Keep child links and tooltips interactive.
    let panel = shell.panel;
    render_for(shell, None, PointerEvents::BoxNone)
        .accessibility_elements_hidden(super::spotlight_covers_controls(panel))
}

pub(super) fn render_document(shell: Rc<Shell>, doc: Rc<Document>) -> View {
    render_for(shell, Some(doc), PointerEvents::Auto)
}

fn render_for(shell: Rc<Shell>, document: Option<Rc<Document>>, hit: PointerEvents) -> View {
    let source = shell.clone();
    let resolved = computed(move || {
        let doc = document.clone().or_else(|| source.current())?;
        let Some(path) = doc.path.get() else {
            return Some(PathDisplay::Draft(draft_title(&doc)));
        };
        if let Some((root, trail)) = source.root.with(|root| {
            root.as_deref()
                .and_then(|root| resolved_segments(root, &path))
        }) {
            return Some(PathDisplay::Path(BrowseScope::Workspace(root), trail));
        }
        match absolute_segments(&path) {
            Some((anchor, trail)) => Some(PathDisplay::Path(
                BrowseScope::External {
                    anchor,
                    document: doc.id,
                    origin: path,
                },
                trail,
            )),
            None => Some(PathDisplay::Literal(display_path(&path))),
        }
    });
    let width = signal(0.0_f32);
    // Fold the drive or share into the same browsable menu when even the root
    // would take room from the filename, including in a short window with a rail.
    let fold_root = computed(move || width.get() < 260.0);
    let narrow = computed(move || {
        let Some(PathDisplay::Path(scope, trail)) = resolved.get() else {
            return false;
        };
        let badge = if scope.is_external() { 38.0 } else { 0.0 };
        let full = ((trail.len() - 1) as f32 * (FOLDER_WIDTH + 9.0) + LEAF_WIDTH + badge)
            .max(COLLAPSE_BELOW);
        trail.len() > 2 && width.get() < full
    });
    let content = dynamic(move || {
        let (scope, mut trail) = match resolved.get()? {
            PathDisplay::Path(scope, trail) => (scope, trail),
            PathDisplay::Literal(path) => return Some(static_path(path, Badge::External, hit)),
            PathDisplay::Draft(title) => return Some(static_path(title, Badge::Draft, hit)),
        };
        let full_path = match &scope {
            BrowseScope::External { origin, .. } => display_path(origin),
            BrowseScope::Workspace(_) => trail
                .iter()
                .map(|segment| segment.label.as_str())
                .collect::<Vec<_>>()
                .join(" › "),
        };
        let last = trail.pop()?;
        let mut children = Vec::new();
        let external = scope.is_external();
        if narrow.get() || (external && fold_root.get() && !trail.is_empty()) {
            if !external || !fold_root.get() {
                children.push((
                    crumb(shell.clone(), scope.clone(), trail.remove(0), false),
                    1.0,
                ));
            }
            children.push((collapsed(shell.clone(), scope.clone(), trail), 0.0));
        } else {
            children.extend(
                trail
                    .into_iter()
                    .map(|segment| (crumb(shell.clone(), scope.clone(), segment, false), 1.0)),
            );
        }
        let leaf_index = children.len();
        // When the root is folded, the badge and overflow button cannot
        // shrink. A lone 0.5 shrink factor would absorb only half the
        // deficit, leaving the filename hit target outside the path slot.
        let shrink = if children.iter().any(|(_, factor)| *factor > 0.0) {
            0.5
        } else {
            1.0
        };
        children.push((crumb(shell.clone(), scope.clone(), last, true), shrink));
        Some(
            view()
                .pointer_events(hit)
                .h(px(29.0))
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .overflow_hidden()
                .role(AccessibilityRole::Group)
                .label(full_path)
                .child(scope.is_external().then(|| {
                    view()
                        .flex_shrink_0()
                        .mr(px(4.0))
                        .child(path_badge(Badge::External))
                }))
                .children(
                    children
                        .into_iter()
                        .enumerate()
                        .map(|(index, (crumb, shrink))| {
                            view()
                                .flex_row()
                                .min_w(px(if external && index == leaf_index {
                                    EXTERNAL_LEAF_MIN + if index > 0 { CHEVRON_WIDTH } else { 0.0 }
                                } else {
                                    0.0
                                }))
                                .flex_shrink(shrink)
                                .items_center()
                                .child((index > 0).then(|| {
                                    view()
                                        .flex_shrink_0()
                                        .accessible(false)
                                        .text_color(secondary_foreground)
                                        .child(shell_glyph(CHEVRON_RIGHT, CHEVRON_WIDTH))
                                }))
                                .child(view().flex_shrink(1.0).min_w(px(0.0)).child(crumb))
                        }),
                ),
        )
    });
    // The parent assigns this width independently of the path's content.
    // Only a breakpoint change remounts menus while the slot resizes.
    view()
        .test_id(SLOT_ID)
        .pointer_events(hit)
        .w_full()
        .min_w(px(0.0))
        .on_layout(move |bounds: &Bounds<Points>| {
            let measured = bounds.size.width.0;
            if measured.is_finite() && measured > 0.0 && width.get_untracked() != measured {
                width.set(measured);
            }
        })
        .child(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId,
        element::{Environment, JsEvent, Root},
    };
    use std::collections::BTreeMap;

    thread_local! {
        static SLOT_FIXTURE: RefCell<Option<(PathBuf, PathBuf, bool)>> = const { RefCell::new(None) };
        static OMNIBAR_FIXTURE: RefCell<Option<(Option<PathBuf>, Option<PathBuf>)>> = const { RefCell::new(None) };
        static WING: Cell<Option<Signal<f32>>> = const { Cell::new(None) };
        static DRAFT_SHELL: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
    }

    #[component]
    fn MeasuredBreadcrumbs() -> impl IntoElement {
        let (root, path, bookshelf) =
            SLOT_FIXTURE.with(|fixture| fixture.borrow_mut().take().unwrap());
        let shell = Shell::new();
        shell.root.set(Some(root));
        let doc = shell.add_with_mode(NativeView::fixture("fixture"), Some(path), Some(false));
        let reserved = |width| view().w(px(width)).flex_shrink_0();
        view()
            .size_full()
            .flex_row()
            .child((!bookshelf).then(|| reserved(110.0)))
            .child(view().min_w(px(0.0)).flex_1().child(if bookshelf {
                render(shell).into_element()
            } else {
                view()
                    .px(px(10.0))
                    .child(render_document(shell, doc))
                    .into_element()
            }))
            .child(bookshelf.then(|| reserved(64.0)))
    }

    #[component]
    fn MeasuredOmnibar() -> impl IntoElement {
        let (root, path) = OMNIBAR_FIXTURE.with(|fixture| fixture.borrow_mut().take().unwrap());
        let shell = Shell::new();
        shell.root.set(root);
        let doc = match path {
            Some(path) => {
                shell.add_with_mode(NativeView::fixture("fixture"), Some(path), Some(false))
            }
            None => shell
                .primary()
                .expect("the normal startup scratch document"),
        };
        let reveal = mode_switch::Reveal::new();
        WING.set(Some(reveal.offset));
        view()
            .size_full()
            .child(document_path_row(shell, doc, Some(reveal)))
    }

    #[component]
    fn BookshelfDraft() -> impl IntoElement {
        let shell = Shell::new();
        DRAFT_SHELL.with(|fixture| *fixture.borrow_mut() = Some(shell.clone()));
        view().size_full().child(render(shell))
    }

    #[derive(Default)]
    struct MountedSlot {
        node: Option<NodeId>,
        width: Option<f32>,
        labels: BTreeMap<NodeId, String>,
        text: BTreeMap<NodeId, String>,
        anchors: BTreeMap<String, NodeId>,
        pointer: BTreeMap<NodeId, PointerEvents>,
        parents: BTreeMap<NodeId, NodeId>,
    }

    impl MountedSlot {
        fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
            for _ in 0..8 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::Text { id, text, .. } => {
                                self.text.insert(id, text.visible_text().to_string());
                            }
                            MountItem::Insert { parent, child, .. } => {
                                self.parents.insert(child, parent);
                            }
                            MountItem::Remove { id } => {
                                self.parents.remove(&id);
                            }
                            MountItem::ViewProps { id, props } => {
                                self.pointer.insert(id, props.pointer_events);
                                if props.test_id.as_deref() == Some(SLOT_ID) {
                                    self.node = Some(id);
                                }
                                if let Some(anchor) = props.test_id {
                                    self.anchors.insert(anchor.to_string(), id);
                                }
                                if let Some(label) = props.accessibility.label {
                                    self.labels.insert(id, label.to_string());
                                } else {
                                    self.labels.remove(&id);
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
                                self.parents.remove(&id);
                                self.pointer.remove(&id);
                                self.labels.remove(&id);
                                self.text.remove(&id);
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
                            if self.node == Some(id) {
                                self.width = Some(frame.size.width.0);
                            }
                            core.component_layout(host, id, &listener, frame);
                        }
                        JsEvent::Event(id, EventKind::Layout, payload) => {
                            if self.node == Some(id)
                                && let EventPayload::Layout(frame) = &payload
                            {
                                self.width = Some(frame.size.width.0);
                            }
                            core.component_event(id, EventKind::Layout, &payload);
                        }
                        _ => {}
                    }
                }
            }
        }

        fn sees(&self, label: &str) -> bool {
            self.labels.values().any(|name| name == label)
        }

        fn find(&self, label: &str) -> Option<NodeId> {
            self.labels
                .iter()
                .find_map(|(id, name)| (label == name).then_some(*id))
        }

        fn sees_laid_out(&self, core: &Core<ApproxTextEngine>, label: &str) -> bool {
            // A detached branch can keep props until Core releases its elements.
            self.labels
                .iter()
                .any(|(&id, name)| name == label && core.measure(id).is_some())
        }

        fn press(&self, core: &mut Core<ApproxTextEngine>, label: &str) {
            let id = self.find(label).unwrap();
            assert!(
                core.component_event(id, EventKind::Press, &EventPayload::None),
                "{label}"
            );
        }
    }

    #[component]
    fn OpenFileList() -> impl IntoElement {
        let shell = Shell::new();
        for file in ["山城写作稿.md", "highlight.rs", "plain.unknown"] {
            shell.add_with_mode(
                NativeView::fixture("fixture"),
                Some(file.into()),
                Some(false),
            );
        }
        shell.settings_tab.set(SettingsTab::Inactive);
        view()
            .size_full()
            .items_center()
            .child(open_files_popup(shell))
    }

    #[test]
    fn open_file_list_aligns_settings_and_all_file_types_on_the_same_rail() {
        let window = Size::new(px(335.0), px(480.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window,
            ..Default::default()
        });
        core.mount_root(&Root::new::<OpenFileList>(|| ()));
        let mut mounted = MountedSlot::default();
        mounted.settle(&mut core);
        mounted.press(&mut core, "打开的文件");
        mounted.settle(&mut core);
        let mut hit_area = None;
        for label in ["山城写作稿.md", "highlight.rs", "plain.unknown", "设置"] {
            let (&id, _) = mounted
                .text
                .iter()
                .find(|(_, name)| name.as_str() == label)
                .unwrap_or_else(|| panic!("missing menu text: {label}"));
            let text = core.measure(id).unwrap();
            let mut row = mounted.parents[&id];
            while !mounted.labels.contains_key(&row) {
                row = mounted.parents[&row];
            }
            let item = core.measure(row).unwrap();
            let content = core.measure(mounted.parents[&row]).unwrap();
            assert_eq!(item.frame.size.height, px(30.0));
            let bounds = (item.page.x, item.frame.size.width);
            assert_eq!(*hit_area.get_or_insert(bounds), bounds);
            assert!(
                (text.page.x.0 - content.page.x.0 - 38.0).abs() <= 1.0,
                "{label}"
            );
            let dy = text.page.y.0 - item.page.y.0;
            assert!(
                (2.0 * dy + text.frame.size.height.0 - 30.0).abs() <= 1.0,
                "{label}"
            );
        }
    }

    #[component]
    fn BookshelfCaption() -> impl IntoElement {
        let shell = Shell::new();
        assert!(
            shell
                .settings
                .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()))
        );
        DRAFT_SHELL.set(Some(shell.clone()));
        render_shell(shell)
    }

    #[test]
    fn bookshelf_caption_spare_width_exposes_the_title_but_keeps_path_controls() {
        use super::super::reading_column_tests::inspect;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let window = Size::new(px(1100.0), px(640.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window,
            ..Default::default()
        });
        core.mount_root(&Root::new::<BookshelfCaption>(|| ()));
        let mut mounted = MountedSlot::default();
        mounted.settle(&mut core);
        let shell = DRAFT_SHELL.take().unwrap();
        for name in ["未命名-1", "浏览：a.md"] {
            if name == "浏览：a.md" {
                let shell = shell.clone();
                inspect(&mut core, move || {
                    shell.owner.run(|| {
                        shell.add_with_mode(
                            NativeView::fixture("short"),
                            Some(PathBuf::from(r"D:\a.md")),
                            Some(false),
                        );
                    });
                });
                mounted.settle(&mut core);
            }
            let slot = mounted.node.unwrap();
            let title = mounted.anchors["texzi.frame.title"];
            let frame = |id| {
                let m = core.measure(id).unwrap();
                Bounds::new(m.page, m.frame.size)
            };
            let path = mounted.find(name).unwrap();
            let files = mounted.find("打开的文件").unwrap();
            let slot_frame = frame(slot);
            let blank = point(
                slot_frame.origin.x + slot_frame.size.width - px(12.0),
                slot_frame.origin.y + slot_frame.size.height * 0.5,
            );
            eprintln!(
                "caption {name} title={:?} slot={slot_frame:?} path={:?} files={:?} blank={blank:?}",
                frame(title),
                frame(path),
                frame(files)
            );
            assert!(frame(title).contains(&blank));
            assert!(frame(path).origin.x + frame(path).size.width < blank.x);
            assert!(frame(files).origin.x > blank.x);
            assert!(
                core.listens(title, EventKind::ContextMenu)
                    && core.listens(title, EventKind::Touch)
            );
            assert!(core.listens(files, EventKind::Press));
            assert_eq!(mounted.pointer[&files], PointerEvents::Auto);
            assert_eq!(mounted.pointer[&path], PointerEvents::Auto);
            if name == "浏览：a.md" {
                assert!(core.listens(path, EventKind::Press));
            }
            let mut covers = Vec::new();
            for &id in mounted.parents.keys() {
                if std::iter::successors(Some(id), |n| mounted.parents.get(n).copied())
                    .any(|n| n == slot)
                    && core.measure(id).is_some()
                    && frame(id).contains(&blank)
                {
                    covers.push(id);
                    assert_eq!(
                        mounted.pointer.get(&id),
                        Some(&PointerEvents::BoxNone),
                        "blocking node {id:?}"
                    );
                }
            }
            assert_eq!(covers.len(), 2, "slot and row");
        }
    }

    #[test]
    fn modern_omnibar_keeps_split_at_its_own_trailing_edge_for_every_path() {
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch =
            std::env::temp_dir().join(format!("texzi-路径右槽-{}-{epoch}", std::process::id()));
        let root = scratch.join("工作区");
        let first = root.join("短.md");
        let deep = root.join("这是较长路径的第一层目录").join("第二层目录");
        let long = deep.join("文档名称较长时右端仍留有固定拆分控件.md");
        let outside = scratch.join("同级目录的外部文件.md");
        let outside_sibling = scratch.join("外部同级浏览目录");
        fs::create_dir_all(&deep).unwrap();
        fs::create_dir(&outside_sibling).unwrap();
        for path in [&first, &long, &outside] {
            fs::write(path, "fixture").unwrap();
        }
        let cases = [
            (
                Some(root.clone()),
                Some(first.clone()),
                "工作区 › 短.md".into(),
            ),
            (
                Some(root.clone()),
                Some(long.clone()),
                "工作区 › 这是较长路径的第一层目录 › 第二层目录 › 文档名称较长时右端仍留有固定拆分控件.md"
                    .into(),
            ),
            (Some(root), Some(outside.clone()), display_path(&outside)),
            (None, Some(long.clone()), display_path(&long)),
            (None, None, "未命名-1".into()),
        ];
        for pixel_ratio in [1.0_f32, 1.25] {
            for (root, path, expected) in &cases {
                OMNIBAR_FIXTURE
                    .with(|fixture| *fixture.borrow_mut() = Some((root.clone(), path.clone())));
                let window = Size::new(px(960.0), px(410.0));
                let mut core = Core::new(ApproxTextEngine, window);
                core.set_environment(Environment {
                    os: nsh_core::platform::Os::Windows,
                    window,
                    pixel_ratio,
                    ..Default::default()
                });
                core.mount_root(&Root::new::<MeasuredOmnibar>(|| ()));
                let mut mounted = MountedSlot::default();
                for width in [960.0, 335.0, 960.0] {
                    core.set_viewport(Size::new(px(width), px(410.0)));
                    mounted.settle(&mut core);
                    let case = format!("{expected:?} at {width} DIP, {pixel_ratio} px/DIP");
                    assert!(mounted.sees(expected), "{case}");
                    let workspace_file = root.is_some() && path.as_ref() != Some(&outside);
                    assert_eq!(mounted.sees("浏览：工作区"), workspace_file, "{case}");
                    let row = core
                        .measure(mounted.anchors[workbench_chrome::OMNIBAR_ID])
                        .unwrap();
                    let slot = core.measure(mounted.anchors[SLOT_ID]).unwrap();
                    if let Some(document) = path {
                        assert_eq!(mounted.sees("外部"), !workspace_file, "{case}");
                        let leaf =
                            format!("浏览：{}", document.file_name().unwrap().to_string_lossy());
                        let leaf = core.measure(mounted.find(&leaf).unwrap()).unwrap();
                        assert!(leaf.frame.size.width.0 > 0.0, "{case} leaf={leaf:?}");
                        assert!(
                            leaf.page.x.0 + leaf.frame.size.width.0
                                <= slot.page.x.0 + slot.frame.size.width.0 + 0.5,
                            "{case} slot={slot:?} leaf={leaf:?}"
                        );
                    }
                    let split = core
                        .measure(mounted.anchors[workbench_chrome::OMNIBAR_SPLIT_ID])
                        .unwrap();
                    let row_right = row.page.x.0 + row.frame.size.width.0;
                    let path_right = slot.page.x.0 + slot.frame.size.width.0;
                    let split_right = split.page.x.0 + split.frame.size.width.0;
                    let row_pixels = row.frame.size.width.0 * pixel_ratio;
                    assert!(
                        (row_pixels - (width * pixel_ratio).round()).abs() < 0.01,
                        "{case} {row:?}"
                    );
                    let row_height_pixels = row.frame.size.height.0 * pixel_ratio;
                    let expected_height = (29.0 + 1.0) * pixel_ratio;
                    assert!(
                        (row_height_pixels - expected_height.floor()).abs() < 0.01
                            || (row_height_pixels - expected_height.ceil()).abs() < 0.01,
                        "{case} {row:?}"
                    );
                    assert!(
                        (split.frame.size.width.0 - 24.0).abs() < 0.25
                            && (split.frame.size.height.0 - 24.0).abs() < 0.25,
                        "{case} {split:?}"
                    );
                    let split_center = split.page.y.0 + split.frame.size.height.0 / 2.0;
                    let inner_center = row.page.y.0 + (row.frame.size.height.0 - 1.0) / 2.0;
                    assert!(
                        (split_center - inner_center).abs() * pixel_ratio <= 1.0,
                        "{case} {row:?} {split:?}"
                    );
                    assert!(
                        (row_right - split_right - 8.0).abs() < 0.25,
                        "{case} {row:?} {split:?}"
                    );
                    // Core rounds each end of the gap to a device pixel. At 120 DPI
                    // a 6 DIP gap is 7.5 pixels, so either adjacent integer is valid.
                    // Plain Markdown has a fixed mode slot with a gap on each side.
                    let mode = mounted
                        .anchors
                        .get("texzi.path.mode-slot")
                        .and_then(|&id| core.measure(id));
                    if path.is_some() {
                        assert!(mode.is_some(), "{case} missing mode slot");
                    }
                    let right = if let Some(mode) = mode {
                        assert!(
                            (mode.frame.size.width.0 - mode_switch::SLOT).abs() * pixel_ratio
                                < 0.01
                        );
                        let gap = (mode.page.x.0 - path_right) * pixel_ratio;
                        let expected = 6.0 * pixel_ratio;
                        assert!(
                            (gap - expected.floor()).abs() < 0.01
                                || (gap - expected.ceil()).abs() < 0.01,
                            "{case} gap={gap}"
                        );
                        mode.page.x.0 + mode.frame.size.width.0
                    } else {
                        path_right
                    };
                    let physical_gap = (split.page.x.0 - right) * pixel_ratio;
                    let target = 6.0 * pixel_ratio;
                    assert!(
                        (physical_gap - target.floor()).abs() < 0.01
                            || (physical_gap - target.ceil()).abs() < 0.01,
                        "{case} gap={physical_gap} px path={slot:?} split={split:?}"
                    );
                }
                // The switch opens a wing of up to 48 DIP over the path's end.
                // Only the path makes room, down to its last segment.
                let width = |id| core.measure(id).unwrap();
                let (slot, split) = (
                    mounted.anchors[SLOT_ID],
                    mounted.anchors[workbench_chrome::OMNIBAR_SPLIT_ID],
                );
                let before = (width(slot), width(split));
                let wing = WING.get().unwrap();
                use super::super::reading_column_tests::inspect;
                inspect(&mut core, move || wing.set(mode_switch::WING));
                mounted.settle(&mut core);
                if let Some(document) = path {
                    let leaf = format!("浏览：{}", document.file_name().unwrap().to_string_lossy());
                    let leaf = core.measure(mounted.find(&leaf).unwrap()).unwrap();
                    let slot = core.measure(slot).unwrap();
                    let free = slot.page.x.0 + slot.frame.size.width.0 - mode_switch::WING;
                    assert!(leaf.frame.size.width.0 > 0.0);
                    assert!(
                        leaf.page.x.0 + leaf.frame.size.width.0 <= free + 1.0,
                        "{slot:?} {leaf:?}"
                    );
                }
                assert_eq!(
                    before,
                    (core.measure(slot).unwrap(), core.measure(split).unwrap())
                );
                inspect(&mut core, move || wing.set(0.0));
                mounted.settle(&mut core);
                if path.as_ref() == Some(&outside) {
                    mounted.press(&mut core, "浏览：同级目录的外部文件.md");
                    mounted.settle(&mut core);
                    assert!(mounted.sees("外部同级浏览目录"));
                    assert!(mounted.sees("同级目录的外部文件.md"));
                }
            }
        }
        for path in [first, long, outside] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(&deep).unwrap();
        fs::remove_dir(deep.parent().unwrap()).unwrap();
        fs::remove_dir(scratch.join("工作区")).unwrap();
        fs::remove_dir(outside_sibling).unwrap();
        fs::remove_dir(scratch).unwrap();
    }

    #[test]
    fn bookshelf_draft_numbers_survive_switch_close_reopen_and_first_save() {
        use super::super::reading_column_tests::inspect;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _runtime = runtime.enter();
        let window = Size::new(px(420.0), px(330.0));
        let mut core = Core::new(ApproxTextEngine, window);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: nsh_core::platform::Os::Windows,
            window,
            ..Default::default()
        });
        core.mount_root(&Root::new::<BookshelfDraft>(|| ()));
        let mut mounted = MountedSlot::default();
        mounted.settle(&mut core);
        assert!(mounted.sees_laid_out(&core, "草稿"));
        assert!(mounted.sees("未命名-1"));
        let shell = DRAFT_SHELL.with(|fixture| fixture.borrow_mut().take().unwrap());
        let saved_path = PathBuf::from(r"D:\Archive\Saved draft.md");
        let (first, second, third) = inspect(&mut core, {
            let shell = shell.clone();
            move || {
                let first = shell.primary().unwrap();
                shell.owner.run(|| {
                    shell.add_with_mode(
                        NativeView::fixture("saved"),
                        Some(PathBuf::from(r"D:\Archive\Already open.md")),
                        Some(false),
                    );
                    let second = shell.add_with_mode(NativeView::fixture(""), None, Some(false));
                    let third = shell.add_with_mode(
                        NativeView::fixture("\n## 真实标题\n\n剩余正文"),
                        None,
                        Some(false),
                    );
                    (first, second, third)
                })
            }
        });
        mounted.settle(&mut core);
        assert!(mounted.sees("真实标题"));
        assert_eq!(third.untitled_number.get(), Some(3));
        assert!(inspect(&mut core, move || third
            .path
            .get_untracked()
            .is_none()));

        let number = inspect(&mut core, {
            let (shell, second) = (shell.clone(), second.clone());
            move || {
                shell.owner.run(|| {
                    let secondary = shell.secondary_document_view(&second).unwrap();
                    shell.remove(first.id);
                    shell.activate_primary(second.id);
                    secondary.untitled_number.get()
                })
            }
        });
        assert_eq!(number, Some(2));
        mounted.settle(&mut core);
        assert!(mounted.sees("未命名-2"));
        inspect(&mut core, {
            let shell = shell.clone();
            let id = second.id;
            move || {
                shell.owner.run(|| {
                    shell.remove(id);
                    shell.reopen_closed_tab();
                })
            }
        });
        mounted.settle(&mut core);
        let reopened = inspect(&mut core, {
            let shell = shell.clone();
            move || shell.primary()
        });
        assert!(reopened.is_some_and(|doc| Rc::ptr_eq(&doc, &second)));
        assert!(mounted.sees("未命名-2"));
        assert!(mounted.sees_laid_out(&core, "草稿"));

        let bound = inspect(&mut core, {
            let path = saved_path.clone();
            move || {
                shell.owner.run(|| shell.bind_saved_path(&second, &path));
                second.path.get_untracked()
            }
        });
        assert_eq!(bound.as_deref(), Some(saved_path.as_path()));
        mounted.settle(&mut core);
        assert!(mounted.sees_laid_out(&core, "外部"));
        assert!(mounted.sees_laid_out(&core, &display_path(&saved_path)));
        assert!(mounted.sees_laid_out(&core, "浏览：Saved draft.md"));
        assert!(!mounted.sees_laid_out(&core, "草稿"));
    }

    #[test]
    fn draft_title_uses_the_first_content_line_and_full_graphemes() {
        assert_eq!(
            first_draft_line(&Rope::from_str(" \n\t### 标题  \n正文")),
            Some("标题".into())
        );
        assert_eq!(first_draft_line(&Rope::from_str("\n \t\n")), None);
        assert_eq!(
            first_draft_line(&Rope::from_str("###\n\n正文名称\n后续")),
            Some("正文名称".into())
        );
        assert_eq!(first_draft_line(&Rope::from_str("###\n#  \n")), None);
        for (source, title) in [
            ("#C\n正文", "#C"),
            (" \t###Title\r\n正文", "###Title"),
            ("####### raw\n正文", "####### raw"),
            ("#\u{a0}标题", "#\u{a0}标题"),
            ("######\t标题\r\n正文", "标题"),
            ("######", ""),
        ] {
            assert_eq!(
                first_draft_line(&Rope::from_str(source)),
                (!title.is_empty()).then(|| title.to_owned()),
                "{source:?}"
            );
        }
        let grapheme = "a\u{0301}";
        for count in [28, 29] {
            let source = Rope::from_str(&grapheme.repeat(count));
            let expected = if count == 28 {
                grapheme.repeat(count)
            } else {
                format!("{}…", grapheme.repeat(27))
            };
            assert_eq!(first_draft_line(&source), Some(expected));
        }
    }

    #[test]
    fn mounted_breadcrumbs_follow_their_paper_and_bookshelf_slots() {
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("texzi-面包屑宽度-{}-{epoch}", std::process::id()));
        let middle = root.join("中间目录");
        let deep = middle.join("下一层");
        fs::create_dir_all(&deep).unwrap();
        let file = deep.join("当前文档.md");
        fs::write(&file, "fixture").unwrap();
        for (bookshelf, reserved) in [(false, 130.0), (true, 64.0)] {
            SLOT_FIXTURE.with(|fixture| {
                *fixture.borrow_mut() = Some((root.clone(), file.clone(), bookshelf))
            });
            let window = Size::new(px(800.0), px(410.0));
            let mut core = Core::new(ApproxTextEngine, window);
            core.set_environment(Environment {
                os: nsh_core::platform::Os::Windows,
                window,
                ..Default::default()
            });
            core.mount_root(&Root::new::<MeasuredBreadcrumbs>(|| ()));
            let mut mounted = MountedSlot::default();
            for (width, collapse) in [(800.0, true), (1020.0, false), (800.0, true)] {
                core.set_viewport(Size::new(px(width), px(410.0)));
                mounted.settle(&mut core);
                assert_eq!(mounted.pointer[&mounted.node.unwrap()], PointerEvents::Auto);
                let measured = mounted
                    .width
                    .expect("breadcrumb slot reported its assigned width");
                assert!((measured - (width - reserved)).abs() < 0.5);
                assert_eq!(mounted.sees("显示中间目录"), collapse);
                assert!(mounted.sees(&format!(
                    "浏览：{}",
                    root.file_name().unwrap().to_string_lossy()
                )));
                assert_eq!(mounted.sees("浏览：中间目录"), !collapse);
                assert!(mounted.sees("浏览：当前文档.md"));
            }
            mounted.press(&mut core, "浏览：当前文档.md");
            mounted.settle(&mut core);
            let row = mounted.find("当前文档.md").expect("single-file menu row");
            let label = mounted
                .text
                .iter()
                .find_map(|(&id, name)| {
                    if name != "当前文档.md" {
                        return None;
                    }
                    let mut ancestor = id;
                    while let Some(&parent) = mounted.parents.get(&ancestor) {
                        if parent == row {
                            return core.measure(id);
                        }
                        ancestor = parent;
                    }
                    None
                })
                .expect("visible filename in the actual menu item");
            let item = core.measure(row).unwrap();
            assert_eq!(item.frame.size.height, px(30.0));
            let dy = label.page.y.0 - item.page.y.0;
            assert!((2.0 * dy + label.frame.size.height.0 - MENU_ROW_HEIGHT).abs() <= 1.0);
            assert!((label.page.x.0 - item.page.x.0 - 34.0).abs() <= 1.0);
        }
        fs::remove_file(file).unwrap();
        fs::remove_dir(deep).unwrap();
        fs::remove_dir(middle).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn workspace_path_preserves_author_names_and_sibling_targets() {
        let root = Path::new("测试工作区");
        let document = root.join("写作 样本").join("草稿 01.md");
        let items = segments(root, &document).unwrap();
        assert_eq!(
            items
                .iter()
                .map(|part| part.label.as_str())
                .collect::<Vec<_>>(),
            ["测试工作区", "写作 样本", "草稿 01.md"]
        );
        assert_eq!(items[0].browse, root);
        assert_eq!(items[2].browse, items[1].browse);
    }

    #[test]
    fn absolute_breadcrumbs_anchor_to_a_drive_or_network_share() {
        for (path, root) in [
            (r"D:\Archive\Draft.md", "D:"),
            (r"\\?\D:\Archive\Draft.md", "D:"),
            (r"\\server\share\Archive\Draft.md", r"\\server\share"),
            (r"\\?\UNC\server\share\Archive\Draft.md", r"\\server\share"),
        ] {
            let path = Path::new(path);
            let (anchor, trail) = absolute_segments(path).unwrap();
            assert_eq!(trail[0].browse, anchor);
            assert_eq!(trail[2].browse, path.parent().unwrap());
            assert_eq!(
                trail
                    .iter()
                    .map(|segment| segment.label.as_str())
                    .collect::<Vec<_>>(),
                [root, "Archive", "Draft.md"],
            );
        }
        for path in [r"D:Draft.md", r"D:\Archive\..\Draft.md", r"\\.\PIPE\texzi"] {
            assert!(absolute_segments(Path::new(path)).is_none(), "{path}");
        }
    }

    #[test]
    fn unrelated_and_non_document_paths_do_not_project() {
        let root = Path::new("notes");
        assert_eq!(segments(root, root), None);
        assert_eq!(segments(root, &root.join("..").join("outside.md")), None);
        assert_eq!(
            segments(root, &Path::new("notes-other").join("outside.md")),
            None
        );
    }

    #[test]
    fn canonical_workspace_accepts_a_real_save_dialog_spelling() {
        let instance = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!(
            "texzi-breadcrumbs-{}-{instance}",
            std::process::id()
        ));
        let root = scratch.join("中文 工作区");
        let folder = root.join("使用 指南");
        let file = folder.join("草稿 Q.md");
        let outside = scratch.join("根外对照.md");
        fs::create_dir_all(&folder).unwrap();
        fs::write(&file, "content").unwrap();
        fs::write(&outside, "outside").unwrap();

        let exact = file.canonicalize().unwrap();
        let native = exact.to_str().unwrap();
        let plain = if let Some(unc) = native.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{unc}"))
        } else {
            PathBuf::from(
                native
                    .strip_prefix(r"\\?\")
                    .expect("Windows canonical path is verbatim"),
            )
        };
        let root_exact = root.canonicalize().unwrap();
        let (menu_root, trail) = resolved_segments(&root_exact, &plain).unwrap();
        assert_eq!(menu_root, root_exact);
        assert_eq!(
            trail
                .iter()
                .map(|part| part.label.as_str())
                .collect::<Vec<_>>(),
            ["中文 工作区", "使用 指南", "草稿 Q.md"],
        );
        assert_eq!(trail.last().unwrap().browse, folder.canonicalize().unwrap());
        assert_eq!(resolved_segments(&root, &exact), Some((menu_root, trail)));
        assert!(resolved_segments(&root_exact, &plain.with_file_name("无此文件.md")).is_none());
        assert!(resolved_segments(&root_exact, &outside).is_none());
        assert!(
            resolved_segments(
                &root_exact,
                &plain
                    .parent()
                    .unwrap()
                    .join("..")
                    .join("使用 指南")
                    .join("草稿 Q.md")
            )
            .is_none()
        );

        fs::remove_file(outside).unwrap();
        fs::remove_file(file).unwrap();
        fs::remove_dir(folder).unwrap();
        fs::remove_dir(root).unwrap();
        fs::remove_dir(scratch).unwrap();
    }
}
