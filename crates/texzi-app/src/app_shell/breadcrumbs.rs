use super::*;
use std::{fs, path::Component};

const MENU_ENTRY_LIMIT: usize = 128;
const MENU_SCAN_LIMIT: usize = 512;
const COLLAPSE_BELOW: f32 = 760.0;
const SLOT_ID: &str = "texzi.breadcrumbs.slot";
const CHEVRON_RIGHT: &str = "chevron-right";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Segment {
    label: String,
    browse: PathBuf,
}

#[derive(Clone, PartialEq, Eq)]
enum PathDisplay {
    Workspace(PathBuf, Vec<Segment>),
    Literal(String),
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

fn directory_entries(root: &Path, directory: &Path) -> Result<(Vec<Entry>, bool), &'static str> {
    let canonical = scoped_path(root, directory).ok_or("目录已移动或不在当前工作区")?;
    let items = fs::read_dir(canonical).map_err(|_| "无法读取此文件夹")?;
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

fn menu_label(label: String) -> impl IntoElement {
    text(label)
        .min_w(px(0.0))
        .text_size(px(font_size("meta")))
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
}

fn note(label: &'static str) -> impl IntoElement {
    nsh_base::menu_item()
        .h(px(28.0))
        .px(px(6.0))
        .disabled(true)
        .child(text(label).text_color(secondary_foreground))
}

fn directory_menu(shell: Rc<Shell>, root: PathBuf, directory: PathBuf) -> View {
    let rows = view().w_full().p(px(5.0));
    match directory_entries(&root, &directory) {
        Err(error) => rows.child(note(error)),
        Ok((entries, false)) if entries.is_empty() => rows.child(note("没有文件或子目录")),
        Ok((entries, clipped)) => rows
            .children(entries.into_iter().map(|item| {
                if item.directory {
                    directory_submenu(shell.clone(), root.clone(), item.name, item.path)
                } else {
                    let open = shell.clone();
                    let root = root.clone();
                    nsh_base::menu_item()
                        .h(px(27.0))
                        .w_full()
                        .px(px(7.0))
                        .app_class(CONTROL_STATES)
                        .accessibility_label(item.name.clone())
                        .child(menu_label(item.name))
                        .on_select(move |_: &()| {
                            let current_root = open
                                .root
                                .get_untracked()
                                .and_then(|path| path.canonicalize().ok());
                            if current_root.as_deref() != Some(root.as_path()) {
                                return;
                            }
                            let Some(path) = scoped_path(&root, &item.path).filter(|p| p.is_file())
                            else {
                                open.notice.set("文件已移动或不在当前工作区".into());
                                return;
                            };
                            open.open(&path);
                            open.restore_editor_focus();
                        })
                        .into_element()
                }
            }))
            .child(clipped.then(|| note("项目过多，可用 Ctrl+K 继续搜索"))),
    }
}

fn directory_submenu(
    shell: Rc<Shell>,
    root: PathBuf,
    name: String,
    directory: PathBuf,
) -> AnyElement {
    nsh_base::submenu()
        .offset(px(4.0))
        .trigger(
            view()
                .h(px(27.0))
                .w_full()
                .px(px(7.0))
                .gap(px(6.0))
                .flex_row()
                .items_center()
                .app_class(CONTROL_STATES)
                .label(name.clone())
                .child(shell_glyph(FOLDER_ICON, 12.0))
                .child(view().flex_1().min_w(px(0.0)).child(menu_label(name)))
                .child(shell_glyph(CHEVRON_RIGHT, 10.0)),
        )
        .child(dynamic(move || {
            directory_menu(shell.clone(), root.clone(), directory.clone())
        }))
        .into_element()
}

fn crumb_button(label: String, accessibility_label: String) -> View {
    view()
        .h(px(26.0))
        .max_w(px(140.0))
        .min_w(px(0.0))
        .flex_shrink(1.0)
        .px(px(5.0))
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .app_class(CONTROL_STATES)
        .role(AccessibilityRole::Button)
        .label(accessibility_label)
        .window_drag(false)
        .child(
            view()
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .child(menu_label(label)),
        )
}

fn crumb(shell: Rc<Shell>, root: PathBuf, segment: Segment) -> AnyElement {
    let directory = segment.browse;
    nsh_base::menu()
        .offset(px(4.0))
        .margin(px(5.0))
        .popup_class("w-[208px] rounded-xl")
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .trigger(crumb_button(
            segment.label.clone(),
            format!("浏览：{}", segment.label),
        ))
        .child(dynamic(move || {
            directory_menu(shell.clone(), root.clone(), directory.clone())
        }))
        .into_element()
}

fn collapsed(shell: Rc<Shell>, root: PathBuf, middle: Vec<Segment>) -> AnyElement {
    nsh_base::menu()
        .offset(px(4.0))
        .margin(px(5.0))
        .popup_class("w-[208px] rounded-xl")
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .trigger(crumb_button("…".into(), "显示中间目录".into()))
        .child(dynamic(move || {
            view()
                .p(px(5.0))
                .children(middle.iter().cloned().map(|segment| {
                    directory_submenu(shell.clone(), root.clone(), segment.label, segment.browse)
                }))
        }))
        .into_element()
}

pub(super) fn render(shell: Rc<Shell>) -> impl IntoElement {
    render_for(shell, None)
}

pub(super) fn render_document(shell: Rc<Shell>, doc: Rc<Document>) -> impl IntoElement {
    render_for(shell, Some(doc))
}

fn render_for(shell: Rc<Shell>, document: Option<Rc<Document>>) -> impl IntoElement {
    let source = shell.clone();
    let modern = document.is_some();
    let resolved = computed(move || {
        let doc = document.clone().or_else(|| source.current())?;
        let Some(path) = doc.path.get() else {
            return modern.then(|| PathDisplay::Literal(doc.name()));
        };
        if let Some((root, mut trail)) = source.root.with(|root| {
            root.as_deref()
                .and_then(|root| resolved_segments(root, &path))
        }) {
            if modern {
                // The Modern row is scoped to the open workspace already.
                // Bookshelf continues to show its active workspace root.
                trail.remove(0);
            }
            return Some(PathDisplay::Workspace(root, trail));
        }
        modern.then(|| PathDisplay::Literal(display_path(&path)))
    });
    let narrow = signal(true);
    let content = dynamic(move || {
        let (root, mut trail) = match resolved.get()? {
            PathDisplay::Workspace(root, trail) => (root, trail),
            PathDisplay::Literal(path) => {
                return Some(
                    view()
                        .h(px(29.0))
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .child(
                            text(path.clone())
                                .role(AccessibilityRole::Text)
                                .accessible(true)
                                .label(path.clone())
                                .min_w(px(0.0))
                                .flex_shrink(1.0)
                                .text_size(px(font_size("meta")))
                                .number_of_lines(1)
                                .text_overflow(EllipsizeMode::Middle)
                                .tooltip(nsh_base::tooltip().child(text(path).max_w(px(440.0)))),
                        ),
                );
            }
        };
        let full_path = trail
            .iter()
            .map(|s| s.label.as_str())
            .collect::<Vec<_>>()
            .join(" › ");
        let mut children = Vec::new();
        if trail.len() > 2 && narrow.get() {
            let last = trail.pop().unwrap();
            let first = trail.remove(0);
            children.push(crumb(shell.clone(), root.clone(), first));
            children.push(collapsed(shell.clone(), root.clone(), trail));
            children.push(crumb(shell.clone(), root, last));
        } else {
            children.extend(
                trail
                    .into_iter()
                    .map(|segment| crumb(shell.clone(), root.clone(), segment)),
            );
        }
        Some(
            view()
                .h(px(29.0))
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .overflow_hidden()
                .role(AccessibilityRole::Group)
                .label(full_path)
                .children(children.into_iter().enumerate().map(|(index, crumb)| {
                    view()
                        .flex_row()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .items_center()
                        .child((index > 0).then(|| {
                            view()
                                .flex_shrink_0()
                                .accessible(false)
                                .text_color(secondary_foreground)
                                .child(shell_glyph(CHEVRON_RIGHT, 9.0))
                        }))
                        .child(crumb)
                })),
        )
    });
    // The parent assigns this width independently of the path's content.
    // Only a breakpoint change remounts menus while the slot resizes.
    view()
        .test_id(SLOT_ID)
        .w_full()
        .min_w(px(0.0))
        .on_layout(move |bounds: &Bounds<Points>| {
            let width = bounds.size.width.0;
            let collapsed = width < COLLAPSE_BELOW;
            if width.is_finite() && width > 0.0 && narrow.get_untracked() != collapsed {
                narrow.set(collapsed);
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
        view().size_full().child(document_path_row(shell, doc))
    }

    #[derive(Default)]
    struct MountedSlot {
        node: Option<NodeId>,
        width: Option<f32>,
        labels: BTreeMap<NodeId, String>,
        anchors: BTreeMap<String, NodeId>,
    }

    impl MountedSlot {
        fn settle(&mut self, core: &mut Core<ApproxTextEngine>) {
            for _ in 0..8 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    for item in batch.items {
                        match item {
                            MountItem::ViewProps { id, props } => {
                                if props.test_id.as_deref() == Some(SLOT_ID) {
                                    self.node = Some(id);
                                }
                                if let Some(anchor) = props.test_id {
                                    self.anchors.insert(anchor.to_string(), id);
                                }
                                if let Some(label) = props.accessibility.label {
                                    self.labels.insert(id, label.to_string());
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
        fs::create_dir_all(&deep).unwrap();
        for path in [&first, &long, &outside] {
            fs::write(path, "fixture").unwrap();
        }
        let cases = [
            (Some(root.clone()), Some(first.clone()), "短.md".into()),
            (
                Some(root.clone()),
                Some(long.clone()),
                "这是较长路径的第一层目录 › 第二层目录 › 文档名称较长时右端仍留有固定拆分控件.md"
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
                    assert!(!mounted.sees("浏览：工作区"), "{case}");
                    let row = core
                        .measure(mounted.anchors[workbench_chrome::OMNIBAR_ID])
                        .unwrap();
                    let path = core.measure(mounted.anchors[SLOT_ID]).unwrap();
                    let split = core
                        .measure(mounted.anchors[workbench_chrome::OMNIBAR_SPLIT_ID])
                        .unwrap();
                    let row_right = row.page.x.0 + row.frame.size.width.0;
                    let path_right = path.page.x.0 + path.frame.size.width.0;
                    let split_right = split.page.x.0 + split.frame.size.width.0;
                    let row_pixels = row.frame.size.width.0 * pixel_ratio;
                    assert!(
                        (row_pixels - (width * pixel_ratio).round()).abs() < 0.01,
                        "{case} {row:?}"
                    );
                    assert!(
                        (row.frame.size.height.0 - 32.0).abs() < 0.25,
                        "{case} {row:?}"
                    );
                    assert!(
                        (split.frame.size.width.0 - 48.0).abs() < 0.25,
                        "{case} {split:?}"
                    );
                    assert!(
                        (row_right - split_right - 8.0).abs() < 0.25,
                        "{case} {row:?} {split:?}"
                    );
                    // Core rounds each end of the gap to a device pixel. At 120 DPI
                    // a 6 DIP gap is 7.5 pixels, so either adjacent integer is valid.
                    let physical_gap = (split.page.x.0 - path_right) * pixel_ratio;
                    let target = 6.0 * pixel_ratio;
                    assert!(
                        (physical_gap - target.floor()).abs() < 0.01
                            || (physical_gap - target.ceil()).abs() < 0.01,
                        "{case} gap={physical_gap} px path={path:?} split={split:?}"
                    );
                }
            }
        }
        for path in [first, long, outside] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(&deep).unwrap();
        fs::remove_dir(deep.parent().unwrap()).unwrap();
        fs::remove_dir(scratch.join("工作区")).unwrap();
        fs::remove_dir(scratch).unwrap();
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
                let measured = mounted
                    .width
                    .expect("breadcrumb slot reported its assigned width");
                assert!((measured - (width - reserved)).abs() < 0.5);
                assert_eq!(mounted.sees("显示中间目录"), collapse);
                let middle = if bookshelf {
                    "浏览：中间目录"
                } else {
                    "浏览：下一层"
                };
                assert_eq!(mounted.sees(middle), !collapse);
                assert!(mounted.sees("浏览：当前文档.md"));
            }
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
