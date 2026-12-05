use super::*;
use std::{fs, path::Component};

const MENU_ENTRY_LIMIT: usize = 128;
const MENU_SCAN_LIMIT: usize = 512;
const COLLAPSE_BELOW: f32 = 760.0;
const CHEVRON_RIGHT: &str = "M10 6l6 6-6 6";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Segment {
    label: String,
    browse: PathBuf,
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
        .px(px(5.0))
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .app_class(CONTROL_STATES)
        .role(AccessibilityRole::Button)
        .label(accessibility_label)
        .window_drag(false)
        .child(menu_label(label))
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
    let fixed_document = document.clone();
    let resolved = computed(move || {
        let root = source.root.get()?;
        let doc = fixed_document.clone().or_else(|| source.current())?;
        let path = doc.path.get()?;
        resolved_segments(&root, &path)
    });
    dynamic(move || {
        let (root, mut trail) = resolved.get()?;
        let full_path = trail
            .iter()
            .map(|s| s.label.as_str())
            .collect::<Vec<_>>()
            .join(" › ");
        let mut children = Vec::new();
        let mut available_width = shell.content_width();
        if let Some(doc) = document.as_ref()
            && !shell.split_down.get()
            && let Some(second) = shell.visible_split()
        {
            let left = shell.split_share.get();
            available_width *= if Rc::ptr_eq(doc, &second) {
                1.0 - left
            } else {
                left
            };
        }
        if trail.len() > 2 && available_width < COLLAPSE_BELOW {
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
