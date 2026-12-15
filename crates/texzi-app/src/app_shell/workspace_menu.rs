//! Workspace history, switching menu and the explicit Recycle Bin action.
use super::*;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo, GetFileInformationByHandleEx,
};

const RECENT_COUNT: usize = 5;
const HISTORY_LIMIT: usize = 32;
const REPARSE: u32 = 0x400;

fn history_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|path| path.join("texzi").join("workspaces.json"))
}

fn read_history(file: &Path) -> io::Result<(Vec<PathBuf>, Option<Vec<u8>>)> {
    let input = match File::open(file) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), None)),
        Err(e) => return Err(e),
    };
    const MAX_BYTES: u64 = 128 * 1024;
    let mut bytes = Vec::new();
    input.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES as usize {
        return Err(io::Error::other(crate::i18n::text(
            "workspacemenu.workspaceHistoryIsTooLarge",
        )));
    }
    let mut paths: Vec<PathBuf> = serde_json::from_slice(&bytes)?;
    paths.retain(|path| path.is_absolute());
    paths.truncate(HISTORY_LIMIT);
    Ok((paths, Some(bytes)))
}

fn remember_path(paths: &mut Vec<PathBuf>, path: &Path) {
    paths.retain(|entry| !same_path(entry, path));
    paths.insert(0, path.to_owned());
    paths.truncate(HISTORY_LIMIT);
}

fn same_path(left: &Path, right: &Path) -> bool {
    left.as_os_str().eq_ignore_ascii_case(right.as_os_str())
}

pub(super) fn initial_history() -> Vec<PathBuf> {
    history_path()
        .and_then(|path| read_history(&path).ok())
        .map(|(paths, _)| paths)
        .unwrap_or_default()
}

fn persist_history(file: &Path, path: &Path, add: bool) -> io::Result<()> {
    let parent = file.parent().ok_or(io::Error::other(crate::i18n::text(
        "workspacemenu.invalidWorkspaceHistoryFolder",
    )))?;
    fs::create_dir_all(parent)?;
    // Two instances can add/remove entries without discarding each other's history.
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join("workspaces.lock"))?;
    lock.lock()?;
    let (mut paths, previous) = read_history(file)?;
    if add {
        remember_path(&mut paths, path);
    } else {
        paths.retain(|entry| !same_path(entry, path));
    }
    let bytes = serde_json::to_vec(&paths)?;
    if previous.as_deref() == Some(&bytes) {
        return Ok(());
    }
    texzi_document::files::save::write(file, &bytes, previous.as_deref())
}

fn queue_history(shell: &Shell, path: &Path, add: bool) {
    let Some(file) = history_path() else { return };
    let path = path.to_owned();
    shell.owner.run(|| {
        spawn(async move {
            match blocking(move || persist_history(&file, &path, add)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => log::warn!("未能更新工作区历史：{error}"),
                Err(error) => log::warn!("工作区历史任务未完成：{error}"),
            }
        })
    });
}

pub(super) fn remember(shell: &Shell, path: &Path) {
    shell
        .workspace_history
        .update(|paths| remember_path(paths, path));
    queue_history(shell, path, true);
}

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    label: String,
    current: bool,
}

fn entries(history: Vec<PathBuf>, current: Option<&Path>) -> Vec<Entry> {
    let label = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| display_path(path))
    };
    let mut paths = Vec::new();
    if let Some(current) = current {
        paths.push(current.to_owned());
    }
    for path in history {
        if !paths.iter().any(|old| same_path(old, &path)) {
            paths.push(path);
        }
    }
    let names: Vec<_> = paths.iter().map(|p| label(p)).collect();
    paths
        .into_iter()
        .enumerate()
        .map(|(index, path)| {
            let name = &names[index];
            let duplicate = names
                .iter()
                .filter(|other| other.eq_ignore_ascii_case(name))
                .take(2)
                .count()
                > 1;
            let label = match path.parent().filter(|_| duplicate) {
                Some(parent) => format!("{name}  {}", display_path(parent)),
                None => name.clone(),
            };
            Entry {
                current: current.is_some_and(|current| same_path(current, &path)),
                label,
                path,
            }
        })
        .collect()
}

fn row(label: impl Into<SharedString>) -> View {
    row_with_icon(label, None)
}

fn row_with_icon(label: impl Into<SharedString>, icon: Option<&'static str>) -> View {
    view()
        .min_h(px(31.0))
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .child(icon.map(|icon| crate::origami_icons::glyph(icon, 16.0)))
        .child(
            text(label.into())
                .flex_1()
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Middle)
                .text_size(px(font_size("meta"))),
        )
}

fn separator() -> impl IntoElement {
    nsh_base::menu_separator()
        .h(px(1.0))
        .mx(px(6.0))
        .my(px(3.0))
        .bg(quiet_divider_color)
}

fn action(
    label: &'static str,
    icon: Option<&'static str>,
    destructive: bool,
    disabled: bool,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    nsh_base::menu_item()
        .accessibility_label(label)
        .disabled(disabled)
        .rounded(px(7.0))
        .app_class(CONTROL_STATES)
        .child(
            row_with_icon(label, icon)
                .when(destructive, |row| row.text_color(|| color("error-fg"))),
        )
        .on_select(move |_: &()| on_select())
}

fn workspace_row(shell: &Rc<Shell>, entry: Entry) -> impl IntoElement + use<> {
    let switch = shell.clone();
    let current = entry.current;
    let title = display_path(&entry.path);
    nsh_base::menu_item()
        .accessibility_label(title)
        .checked(current.then_some(true))
        .rounded(px(7.0))
        .app_class(CONTROL_STATES)
        .child(row(entry.label).child(current.then(|| text("✓").text_color(|| color("iris")))))
        .on_select(move |_: &()| {
            if !current {
                switch.open_folder(&entry.path);
            }
        })
}

pub(super) fn control(s: Rc<Shell>) -> impl IntoElement {
    let opened = signal(false);
    let root = s.root;
    let history = s.workspace_history;
    let menu = s.clone();
    let focus = s.clone();
    nsh_base::menu()
        .open(move || Some(opened.get()))
        .on_open_change(move |event: &nsh_base::MenuEvent| {
            if let nsh_base::MenuEvent::OpenChange(open, _) = event {
                if *open && is_quick_panel(&focus.panel.get_untracked()) {
                    focus.close_panel();
                }
                opened.set(*open);
            }
        })
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(4.0))
        .popup_class("w-[232px] rounded-xl")
        .popup_decoration(|_| local_glass_surface(px(12.0)))
        .trigger(
            view()
                .h(px(28.0))
                .w_full()
                .min_w(px(0.0))
                .flex_row()
                .px(px(4.0))
                .gap(px(4.0))
                .items_center()
                .window_drag(false)
                .rounded(px(6.0))
                .app_class(CONTROL_STATES)
                .label(crate::i18n::text("workspacemenu.workspaceMenu"))
                .child(crate::origami_icons::state_glyph(
                    "workspace-folder",
                    18.0,
                    move || opened.get(),
                ))
                .child(when(
                    move || !s.compact_menu(),
                    move || {
                        text(move || {
                            root.with(|root| {
                                root.as_deref()
                                    .map(|path| {
                                        path.file_name()
                                            .map(|name| name.to_string_lossy().into_owned())
                                            .unwrap_or_else(|| display_path(path))
                                    })
                                    .unwrap_or_else(|| {
                                        crate::i18n::text("workspacemenu.workspace").into()
                                    })
                            })
                        })
                        .text_size(px(font_size("label")))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex_1()
                        .min_w(px(0.0))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                    },
                ))
                .child(crate::origami_icons::state_glyph(
                    CHEVRON_DOWN_ICON,
                    12.0,
                    move || opened.get(),
                )),
        )
        .child(dynamic(move || {
            let current = root.get();
            let ready = current.is_some();
            let choices = entries(history.get(), current.as_deref());
            let others: Vec<_> = choices
                .iter()
                .filter(|entry| !entry.current)
                .cloned()
                .collect();
            let overflow = others.len() > RECENT_COUNT;
            let open = menu.clone();
            let delete = menu.clone();
            let close = menu.clone();
            let nested = menu.clone();
            let choose = menu.clone();
            view()
                .w_full()
                .p(px(6.0))
                .gap(px(1.0))
                .child(action(
                    crate::i18n::text("workspacemenu.openFolder"),
                    Some("folder-open"),
                    false,
                    false,
                    move || open.run("texzi.folder.open"),
                ))
                .child(action(
                    crate::i18n::text("workspacemenu.deleteFolder"),
                    Some("trash"),
                    ready,
                    !ready,
                    move || confirm_trash(&delete, opened),
                ))
                .child(separator())
                .child(
                    text(crate::i18n::text("workspacemenu.switchWorkspace"))
                        .px(px(8.0))
                        .py(px(3.0))
                        .text_color(local_glass_description("muted-readable"))
                        .text_size(px(font_size("meta"))),
                )
                .children(
                    others
                        .into_iter()
                        .take(RECENT_COUNT)
                        .map(|entry| workspace_row(&choose, entry)),
                )
                .child(overflow.then(|| {
                    nsh_base::submenu()
                        .offset(px(4.0))
                        .popup_class("w-[232px] rounded-xl")
                        .trigger(
                            row(crate::i18n::text("workspacemenu.allWorkspaces"))
                                .label(crate::i18n::text("workspacemenu.allWorkspacesLabel"))
                                .child(shell_glyph("chevron-right", 10.0)),
                        )
                        .child(
                            view()
                                .w_full()
                                .p(px(6.0))
                                .gap(px(1.0))
                                .child(
                                    text(crate::i18n::text("workspacemenu.allWorkspacesLabel"))
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .text_color(local_glass_description("muted-readable"))
                                        .text_size(px(font_size("meta"))),
                                )
                                .children(
                                    choices
                                        .into_iter()
                                        .map(move |entry| workspace_row(&nested, entry)),
                                ),
                        )
                }))
                .child(separator())
                .child(action(
                    crate::i18n::text("framecontext.closeWorkspace"),
                    None,
                    true,
                    !ready,
                    move || close.run("texzi.folder.close"),
                ))
        }))
}

fn ordinary_folder(path: &Path) -> io::Result<File> {
    use std::path::{Component, Prefix};
    let is_local = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    );
    if !is_local || path.file_name().is_none() {
        return Err(io::Error::other(crate::i18n::text(
            "workspacemenu.aDriveRootOrANetwork",
        )));
    }
    for component in path
        .ancestors()
        .take_while(|folder| folder.file_name().is_some())
    {
        let meta = fs::symlink_metadata(component)?;
        if !meta.is_dir() || meta.file_attributes() & REPARSE != 0 {
            return Err(io::Error::other(crate::i18n::text(
                "workspacemenu.theWorkspaceFolderChangedOrUses",
            )));
        }
    }
    let file = File::options()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & REPARSE != 0 {
        return Err(io::Error::other(crate::i18n::text(
            "workspacemenu.theOriginalWorkspaceFolderChanged",
        )));
    }
    Ok(file)
}

fn file_id(file: &File) -> Option<(u64, [u8; 16])> {
    let mut id = FILE_ID_INFO::default();
    // SAFETY: the file owns the handle and the destination has the FileIdInfo size.
    let status = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            std::ptr::from_mut(&mut id).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    (status != 0 && id.FileId.Identifier != [0; 16])
        .then_some((id.VolumeSerialNumber, id.FileId.Identifier))
}

fn path_might_belong(path: Option<&Path>, root: &Path, canonical_root: Option<&Path>) -> bool {
    let Some(path) = path else { return true };
    if path.ancestors().any(|parent| same_path(parent, root)) {
        return true;
    }
    let (Ok(canonical_path), Some(canonical_root)) = (path.canonicalize(), canonical_root) else {
        // A missing or inaccessible location cannot establish that the draft
        // is outside the workspace about to be recycled.
        return true;
    };
    canonical_path
        .ancestors()
        .any(|parent| same_path(parent, canonical_root))
}

fn open_workspace_document(shell: &Shell, root: &Path) -> bool {
    let canonical_root = root.canonicalize().ok();
    let within = |doc: &Document| {
        (doc.needs_close_confirmation() || doc.gate.busy())
            && doc
                .path
                .with(|path| path_might_belong(path.as_deref(), root, canonical_root.as_deref()))
    };
    shell.docs.with(|docs| docs.iter().any(|doc| within(doc)))
        || shell.split.with(|doc| doc.as_deref().is_some_and(within))
}

fn confirm_trash(shell: &Rc<Shell>, opened: Signal<bool>) {
    let Some(root) = shell.root.get() else { return };
    if shell.modal.get()
        || shell.saving_explicitly.get()
        || shell.auto_saving.get().is_some()
        || shell.panel_composing()
    {
        return;
    }
    if shell.folder_replace.reserves_inside(&root) {
        shell
            .notice
            .set(crate::i18n::text("workspacemenu.waitForCrossFileReplacementOr").into());
        opened.set(true);
        return;
    }
    if open_workspace_document(shell, &root) {
        shell
            .notice
            .set(crate::i18n::text("workspacemenu.saveChangesInThisWorkspaceBefore").into());
        opened.set(true);
        return;
    }
    let Ok(original) = ordinary_folder(&root) else {
        shell
            .notice
            .set(crate::i18n::text("workspacemenu.cannotMoveThisFolderToThe").into());
        opened.set(true);
        return;
    };
    let Some(identity) = file_id(&original) else {
        shell
            .notice
            .set(crate::i18n::text("workspacemenu.cannotVerifyTheOriginalWorkspaceFolder").into());
        opened.set(true);
        return;
    };
    let directory = display_path(&root);
    let name = root.file_name().map_or_else(
        || directory.clone(),
        |name| name.to_string_lossy().into_owned(),
    );
    let current = shell.clone();
    await_shell_modal(
        &shell.owner,
        shell.modal.clone(),
        || workspace_recycle_choice(&shell.draft_dialog_host, name, directory),
        move |answer| {
            if let Err(error) = &answer {
                current.notice.set(crate::i18n::format(
                    "workspace.confirmFailed",
                    &[("error", &error)],
                ));
            }
            if !answer.is_ok_and(|recycle| recycle) {
                opened.set(true);
                return;
            }
            let shell = current.clone();
            current.owner.run(|| {
                if shell.root.get().as_ref() != Some(&root)
                    || shell.folder_replace.reserves_inside(&root)
                    || open_workspace_document(&shell, &root)
                    || shell.saving_explicitly.get()
                    || shell.auto_saving.get().is_some()
                    || shell.panel_composing()
                    || ordinary_folder(&root).ok().as_ref().and_then(file_id) != Some(identity)
                {
                    shell.notice.set(
                        crate::i18n::text("workspacemenu.theWorkspaceChangedConfirmAgain").into(),
                    );
                    if shell.root.get().as_ref() == Some(&root) {
                        opened.set(true);
                    }
                    return;
                }
                shell.modal.set(true);
                let path = PathBuf::from(display_path(&root));
                spawn(async move {
                    let result =
                        nsh_platform_windows::recycle_workspace_folder(path, move |candidate| {
                            // Keep the confirmed object pinned and reject a path
                            // that was retargeted before the worker consumes it.
                            file_id(&original) == Some(identity)
                                && ordinary_folder(candidate).ok().as_ref().and_then(file_id)
                                    == Some(identity)
                        })
                        .await;
                    shell.modal.set(false);
                    match result {
                        Ok(()) => {
                            if shell.root.get().as_ref() == Some(&root) {
                                shell.close_workspace();
                            }
                            shell.workspace_history.update(|paths| {
                                paths.retain(|path| !same_path(path, &root));
                            });
                            queue_history(&shell, &root, false);
                            shell.notice.set(
                                crate::i18n::text("workspacemenu.folderMovedToTheRecycleBin")
                                    .into(),
                            );
                        }
                        Err(error) => {
                            shell.notice.set(crate::i18n::format(
                                "workspace.recycleFailed",
                                &[("error", &error)],
                            ));
                            opened.set(true);
                        }
                    }
                });
            });
        },
    );
}

fn workspace_recycle_choice(
    host: &ElementRef,
    name: String,
    directory: String,
) -> impl Future<Output = Result<bool, String>> + use<> {
    let options = nsh_base::alert_dialog()
        .title(crate::i18n::text("workspacemenu.moveFolderToTheRecycleBin"))
        .description(crate::i18n::text(
            "workspacemenu.thisWillAlsoCloseTheWorkspace",
        ))
        .cancel("continue", crate::i18n::text("common.cancel"))
        .destructive(
            "recycle",
            crate::i18n::text("workspacemenu.moveToRecycleBin"),
        )
        .close_on_escape(true)
        .close_on_backdrop_press(true);
    #[cfg(not(test))]
    {
        nsh_platform_windows::show_workspace_recycle_confirmation(
            host,
            options,
            name,
            directory,
            crate::origami_icons::workspace_recycle_icon(),
        )
    }
    #[cfg(test)]
    {
        let _ = host;
        let description = format!(
            "{name}\n{directory}\n{}",
            options.description.as_deref().unwrap_or_default()
        );
        let answer = options.description(description).show();
        async move { Ok(answer.await?.action.as_deref() == Some("recycle")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static CONFIRM_ROOT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    #[component]
    fn WorkspaceConfirmation() -> impl IntoElement {
        let shell = Shell::new();
        shell.root.set(CONFIRM_ROOT.with(|root| root.take()));
        control(shell)
    }

    #[test]
    fn workspace_accessibility_select_reaches_its_safe_confirmation() {
        use nsh_core::{
            ApproxTextEngine, Command, Core, DialogButtonStyle, EventKind, EventPayload, MountItem,
            NodeId, PayloadValue, ROOT_ID, Size,
            element::{Environment, Root},
            platform::Os,
        };
        let name = format!(
            "texzi-workspace-confirm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        );
        let folder = std::env::temp_dir().join(&name);
        fs::create_dir(&folder).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir(&self.0);
            }
        }
        let _cleanup = Cleanup(folder.clone());
        let folder = folder.canonicalize().unwrap();
        let expected_folder = display_path(&folder);
        CONFIRM_ROOT.with(|root| root.replace(Some(folder)));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let size = Size::new(px(640.0), px(420.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.mount_root(&Root::new::<WorkspaceConfirmation>(|| ()));
        let mut trigger: Option<NodeId> = None;
        let mut item: Option<NodeId> = None;
        let mut dialog = None;
        let mut settle =
            |core: &mut Core<ApproxTextEngine>| {
                for _ in 0..8 {
                    core.run_component_tasks();
                    core.run_frame(std::time::Instant::now());
                    if let Some(batch) = core.commit() {
                        for mount in batch.items {
                            match mount {
                                MountItem::ViewProps { id, props } => {
                                    match props.accessibility.label.as_deref() {
                                        Some("工作区菜单") => trigger = Some(id),
                                        Some("删除文件夹…") => {
                                            assert!(props.accessibility.actions.iter().any(
                                                |action| { action.name.as_ref() == "activate" }
                                            ));
                                            item = Some(id);
                                        }
                                        _ => {}
                                    }
                                }
                                MountItem::Command {
                                    command: Command::Dialog(request),
                                    ..
                                } => {
                                    assert!(dialog.replace(request).is_none());
                                }
                                _ => {}
                            }
                        }
                    }
                    let mut events = Vec::new();
                    core.take_events(&mut events);
                    for event in events {
                        if let nsh_core::element::JsEvent::LayoutListener {
                            host,
                            id,
                            listener,
                            frame,
                        } = event
                        {
                            core.component_layout(host, id, &listener, frame);
                        }
                    }
                }
                (trigger, item, dialog.take())
            };
        let (trigger, _, _) = settle(&mut core);
        assert!(core.component_event(trigger.unwrap(), EventKind::Press, &EventPayload::None));
        let (_, item, _) = settle(&mut core);
        assert!(core.component_event(
            item.unwrap(),
            EventKind::AccessibilityAction,
            &EventPayload::Map(vec![("actionName", PayloadValue::Str("activate".into()))]),
        ));
        let (_, _, request) = settle(&mut core);
        let request = request.expect("workbench confirmation after invoking its menu item");
        assert_eq!(request.title.as_deref(), Some("将文件夹移入回收站？"));
        assert_eq!(
            request.message.unwrap().lines().collect::<Vec<_>>(),
            [
                name.as_str(),
                expected_folder.as_str(),
                "此操作会同时关闭当前工作区。你可从系统回收站恢复此文件夹及其内容。",
            ]
        );
        assert_eq!(request.buttons[0].style, DialogButtonStyle::Cancel);
        assert_eq!(request.buttons[0].text, "取消");
        assert_eq!(request.buttons[1].style, DialogButtonStyle::Destructive);
        assert!(core.component_event(
            ROOT_ID,
            EventKind::Dialog,
            &EventPayload::Map(vec![
                ("id", PayloadValue::Number(f64::from(request.id))),
                ("index", PayloadValue::Number(0.0)),
            ]),
        ));
        settle(&mut core);
        assert!(_cleanup.0.is_dir());
    }

    #[test]
    fn history_preserves_most_recent_first_and_only_disambiguates_names() {
        let first = PathBuf::from(r"D:\个人\文档");
        let second = PathBuf::from(r"E:\团队\文档");
        let current = PathBuf::from(r"D:\项目\当前");
        let mut saved = vec![current.clone(), first.clone()];
        remember_path(&mut saved, &second);
        remember_path(&mut saved, &first);
        let choices = entries(saved, Some(&current));
        assert_eq!(choices.len(), 3);
        assert_eq!(choices[0].label, "当前");
        assert!(choices[0].current);
        assert_eq!(choices[1].path, first);
        assert!(choices[1].label.contains("个人"));
        assert_eq!(choices[2].path, second);
        assert!(choices[2].label.contains("团队"));
    }

    #[test]
    fn workspace_draft_membership_accepts_ordinary_save_as_and_canonical_names() {
        let base = std::env::temp_dir().canonicalize().unwrap();
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = base.join(format!(
            "texzi-workspace-identity-{}-{nonce}",
            std::process::id()
        ));
        let root = base.join("工作区");
        fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(base.clone());
        let inside = root.join("保存为.txt");
        let external = base.join("外部.txt");
        for file in [&inside, &external] {
            fs::write(file, b"synthetic").unwrap();
        }
        let ordinary_inside = PathBuf::from(display_path(&inside));
        let ordinary_root = PathBuf::from(display_path(&root));
        let canonical = root.canonicalize().unwrap();
        assert!(path_might_belong(
            Some(&ordinary_inside),
            &root,
            Some(&canonical)
        ));
        assert!(path_might_belong(
            Some(&inside),
            &ordinary_root,
            Some(&canonical)
        ));
        assert!(!path_might_belong(Some(&external), &root, Some(&canonical)));
        assert!(path_might_belong(
            Some(&base.join("待保存.txt")),
            &root,
            Some(&canonical)
        ));
        assert!(path_might_belong(None, &root, Some(&canonical)));
        assert_eq!(fs::read(&inside).unwrap(), b"synthetic");
    }

    thread_local! {
        static CANCEL_PROBE: RefCell<Option<(PathBuf, Rc<RefCell<Option<Rc<Shell>>>>)>> = const { RefCell::new(None) };
    }

    #[component]
    fn RecycleCancelFixture() -> impl IntoElement {
        let (root, observation) = CANCEL_PROBE.with(|probe| probe.borrow_mut().take().unwrap());
        let shell = Shell::new();
        shell.root.set(Some(root));
        observation.replace(Some(shell.clone()));
        let opened = signal(false);
        view().on_press(move |_: &()| confirm_trash(&shell, opened))
    }

    #[test]
    fn cancel_and_dismissed_recycle_confirmation_emit_no_system_mutation() {
        use nsh_core::{
            ApproxTextEngine, Core, DialogButtonStyle, EventKind, EventPayload, MountItem, Op,
            PayloadValue, ROOT_ID, Size,
            element::{Environment, Root, RustCall, RustOp, ToJs},
            platform::Os,
        };
        let base = std::env::temp_dir().canonicalize().unwrap();
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = base.join(format!(
            "texzi-recycle-cancel-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        let file = root.join("合成.txt");
        fs::write(&file, b"must keep").unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());

        let observed = Rc::new(RefCell::new(None));
        CANCEL_PROBE.with(|probe| probe.replace(Some((root.clone(), observed.clone()))));
        let size = Size::new(px(800.0), px(600.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            file_requests: true,
            ..Default::default()
        });
        core.mount_root(&Root::new::<RecycleCancelFixture>(|| ()));
        let turns = |core: &mut Core<ApproxTextEngine>| {
            let mut items = Vec::new();
            for _ in 0..4 {
                core.run_component_tasks();
                if let Some(batch) = core.commit() {
                    items.extend(batch.items);
                }
            }
            items
        };
        let trigger = turns(&mut core)
            .into_iter()
            .find_map(|item| match item {
                MountItem::Events { id, events } if events.contains(EventKind::Press) => Some(id),
                _ => None,
            })
            .unwrap();
        for answer in [Some(0.0), None] {
            assert!(core.component_event(trigger, EventKind::Press, &EventPayload::None));
            let dialog = turns(&mut core)
                .into_iter()
                .find_map(|item| match item {
                    MountItem::Command {
                        command: nsh_core::Command::Dialog(dialog),
                        ..
                    } => Some(dialog),
                    _ => None,
                })
                .unwrap();
            assert!(dialog.cancelable);
            assert_eq!(
                (dialog.buttons[0].text.as_str(), dialog.buttons[0].style),
                ("取消", DialogButtonStyle::Cancel)
            );
            assert_eq!(dialog.buttons[1].style, DialogButtonStyle::Destructive);
            let mut payload = vec![("id", PayloadValue::Number(dialog.id as f64))];
            if let Some(index) = answer {
                payload.push(("index", PayloadValue::Number(index)));
            }
            assert!(core.component_event(ROOT_ID, EventKind::Dialog, &EventPayload::Map(payload)));
            assert!(turns(&mut core).iter().all(|item| !matches!(
                item,
                MountItem::Command {
                    command: nsh_core::Command::FileRequest { .. },
                    ..
                }
            )));
            let state = observed.borrow().as_ref().unwrap().clone();
            let expected = root.clone();
            core.apply(Op::Rust(RustOp {
                call: 100,
                run: RustCall::Op(Box::new(move |_| {
                    assert!(!state.modal.get());
                    assert_eq!(state.root.get_untracked(), Some(expected.clone()));
                    Ok(Box::new(()) as Box<dyn ToJs>)
                })),
            }))
            .unwrap();
            assert_eq!(fs::read(&file).unwrap(), b"must keep");
        }
    }
}
