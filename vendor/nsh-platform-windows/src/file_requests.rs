//! Local paths ([`nsh_core::file_dialog`]): the shell's file dialogs
//! (`IFileOpenDialog`, with `FOS_PICKFOLDERS` for folders, and
//! `IFileSaveDialog`) owned by the surface's window, opening a file in its
//! app (`ShellExecuteW`), showing it selected in File Explorer
//! (`SHOpenFolderAndSelectItems`) and the Recycle Bin (`IFileOperation`
//! with `FOFX_RECYCLEONDELETE`). Each request runs on a thread of its own
//! (a single-threaded COM apartment), so the surface's message loop never
//! waits in it. Core requests answer as root `FileRequest` events. The
//! recovery confirmation's save picker answers its own waiting task.

mod checked_trash;
mod explorer;
mod save_folder;
mod save_types;

pub use checked_trash::recycle_workspace_folder;
pub use save_types::{with_document_save_types, with_english_document_save_types};

use std::{
    future::Future,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
    time::Duration,
};

use nsh_core::{
    EventKind, EventPayload, NodeId, ROOT_ID,
    element::{ElementRef, run_on_main_thread},
    file_dialog::{FileFilter, FileRequest, OpenDialog, SaveDialog},
    main_thread::MainThreadError,
    picker::{FilePickRequest, read_picked_files},
};
use tokio::sync::oneshot;
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
        UI::{
            Shell::{
                Common::{COMDLG_FILTERSPEC, ITEMIDLIST},
                FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOFX_RECYCLEONDELETE,
                FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
                FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, FileOpenDialog, FileOperation, FileSaveDialog, IFileDialog,
                IFileOpenDialog, IFileOperation, IFileSaveDialog, IShellItem,
                SHCreateItemFromParsingName, SHOpenFolderAndSelectItems, SHParseDisplayName,
                SIGDN_FILESYSPATH, ShellExecuteW,
            },
            WindowsAndMessaging::{IsIconic, IsWindowVisible, SW_SHOWNORMAL},
        },
    },
    core::{HRESULT, HSTRING, PCWSTR, w},
};

use crate::{app_window, surface::Surface, system::recovery_window, window::UiThread};

/// Opens a recovery Save As picker owned by the declared AppWindow
/// containing the same anchor as the recovery confirmation.
/// Its result is empty when cancelled or the original owner is unavailable.
pub fn pick_recovered_draft_save_path(
    host: &ElementRef,
    request: SaveDialog,
) -> impl Future<Output = Result<Option<PathBuf>, String>> + use<> {
    pick_window_save_path(host, request, true)
}

/// Selects a destination in a picker owned by the workbench's real window.
/// The workbench confirms an existing target after checking its file identity.
pub fn pick_workbench_save_path(
    host: &ElementRef,
    request: SaveDialog,
) -> impl Future<Output = Result<Option<PathBuf>, String>> + use<> {
    pick_window_save_path(host, request, false)
}

fn pick_window_save_path(
    host: &ElementRef,
    request: SaveDialog,
    confirm_in_picker: bool,
) -> impl Future<Output = Result<Option<PathBuf>, String>> + use<> {
    window_picker(host, move |owner| {
        pick_save_path_using(&request, confirm_in_picker, owner)
    })
}

/// The background surface is not the visible workbench. Bind Open to the
/// same live AppWindow as Save As so shell subdialogs have a modal owner.
pub fn pick_workbench_paths(
    host: &ElementRef,
    request: OpenDialog,
) -> impl Future<Output = Result<Option<Vec<PathBuf>>, String>> + use<> {
    window_picker(host, move |owner| {
        pick_paths_using(&request, owner).map(|paths| (!paths.is_empty()).then_some(paths))
    })
}

fn window_picker<T, F>(
    host: &ElementRef,
    choose: F,
) -> impl Future<Output = Result<Option<T>, String>> + use<T, F>
where
    T: Send + 'static,
    F: FnOnce(&dyn Fn() -> Option<HWND>) -> windows::core::Result<Option<T>> + Send + 'static,
{
    let (reply, result) = oneshot::channel();
    let start = host.node().map(|host| {
        run_on_main_thread(move || {
            let owner = crate::surface::task_surface()
                .and_then(|surface| WindowPickerOwner::resolve(&surface, host));
            let Some(owner) = owner.filter(|_| !reply.is_closed()) else {
                return Ok(false);
            };
            std::thread::Builder::new()
                .name("nsh-window-picker".into())
                .spawn(move || {
                    let chosen = with_com(|| {
                        choose(&|| {
                            if reply.is_closed() {
                                return None;
                            }
                            owner.for_show().filter(|_| !reply.is_closed())
                        })
                    })
                    .and_then(|chosen| chosen)
                    .map_err(|error| error.message());
                    let _ = reply.send(chosen);
                })
                .map(|_| true)
                .map_err(|error| error.to_string())
        })
    });
    async move {
        let Some(start) = start else { return Ok(None) };
        match start.await {
            Ok(Ok(false)) | Err(MainThreadError::Dropped) => Ok(None),
            Ok(Ok(true)) => result
                .await
                .map_err(|_| "The file picker stopped before answering.".to_string())?,
            Ok(Err(error)) => Err(error),
            Err(error) => Err(error.to_string()),
        }
    }
}

#[derive(Clone, Copy)]
struct WindowPickerOwner {
    surface: u64,
    host: NodeId,
    window: NodeId,
    handle: isize,
    ui: UiThread,
}

impl WindowPickerOwner {
    fn resolve(surface: &Surface, host: NodeId) -> Option<Self> {
        let (window, _) = recovery_window(surface, host)?;
        let hwnd = app_window::hwnd_of(surface, window)?;
        if hwnd.is_invalid() || hwnd == surface.hwnd() {
            return None;
        }
        Some(Self {
            surface: surface.key(),
            host,
            window,
            handle: hwnd.0 as isize,
            ui: surface.ui_thread(),
        })
    }

    /// COM setup can outlive the anchor. Recheck it on its own UI thread
    /// just before Show, after which the shell owns the modal lifetime.
    fn for_show(self) -> Option<HWND> {
        let (reply, result) = mpsc::channel();
        self.ui.invoke(move || {
            let current = Surface::by_key(self.surface)
                .and_then(|surface| Self::resolve(&surface, self.host));
            let valid = current
                .is_some_and(|owner| owner.window == self.window && owner.handle == self.handle);
            let _ = reply.send(valid);
        });
        let valid = result.recv_timeout(Duration::from_secs(5)).ok()?;
        let hwnd = HWND(self.handle as *mut _);
        // SAFETY: these read-only window queries accept an HWND from another thread.
        (valid && unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() })
            .then_some(hwnd)
    }
}

/// Carries out request `id`.
pub(crate) fn request(surface: &Rc<Surface>, id: u32, request: &FileRequest) {
    let mut control = None;
    surface.control(|c| control = Some(c.clone()));
    let Some(control) = control else { return };
    // The surface HWND is a hidden registration host. Only the unique
    // visible workbench may authorize observation of an Explorer handoff.
    let owner = match request {
        FileRequest::RevealPath(_) => {
            app_window::workbench(surface).map_or(0, |(_, h)| h.0 as isize)
        }
        _ => surface.hwnd().0 as isize,
    };
    let request = request.clone();
    let spawned = std::thread::Builder::new()
        .name("nsh-paths".into())
        .spawn(move || {
            let answer = with_com(|| answer(id, HWND(owner as *mut _), &request))
                .unwrap_or_else(|e| EventPayload::file_failed(id, e.message()));
            control.dispatch_event(ROOT_ID, EventKind::FileRequest, answer);
        });
    if let Err(e) = spawned {
        log::warn!("cannot carry out a file request: {e}");
    }
}

/// Runs `f` in a single-threaded COM apartment of this thread.
pub(crate) fn with_com<T>(f: impl FnOnce() -> T) -> windows::core::Result<T> {
    // SAFETY: COM is initialized for this thread and uninitialized after
    // `f`, which released every interface it made.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = f();
        CoUninitialize();
        Ok(result)
    }
}

fn answer(id: u32, owner: HWND, request: &FileRequest) -> EventPayload {
    let result = match request {
        FileRequest::OpenDialog(dialog) => pick_paths(owner, dialog),
        FileRequest::SaveDialog(dialog) => {
            pick_save_path(owner, dialog).map(|p| p.into_iter().collect())
        }
        FileRequest::OpenPath(path) => open(path).map(|()| Vec::new()),
        FileRequest::RevealPath(path) => reveal(owner, path).map(|()| Vec::new()),
        FileRequest::MoveToTrash(path) => trash(path).map(|()| Vec::new()),
        other => {
            log::debug!("windows: file request {other:?} is not supported");
            return EventPayload::file_failed(id, "not supported");
        }
    };
    match result {
        Ok(paths) => EventPayload::file_answer(id, paths),
        Err(e) => {
            if matches!(
                request,
                FileRequest::OpenDialog(_) | FileRequest::SaveDialog(_)
            ) {
                log::warn!("the file dialog failed: {e}");
            }
            EventPayload::file_failed(id, e.message())
        }
    }
}

fn item(path: &Path) -> windows::core::Result<IShellItem> {
    // SAFETY: a NUL-terminated path that outlives the call.
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None) }
}

fn item_path(item: &IShellItem) -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: the name the shell allocated is freed once copied.
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as *const _));
        Ok(path)
    }
}

/// Sets what the open and save dialogs share.
fn configure(
    dialog: &IFileDialog,
    title: Option<&str>,
    button_label: Option<&str>,
    directory: Option<&PathBuf>,
    filters: &[FileFilter],
    default_extension: Option<&str>,
) -> windows::core::Result<()> {
    // SAFETY: COM calls on a dialog of this thread; the strings outlive
    // the calls that read them (the dialog copies them).
    unsafe {
        if let Some(title) = title {
            dialog.SetTitle(&HSTRING::from(title))?;
        }
        if let Some(label) = button_label {
            dialog.SetOkButtonLabel(&HSTRING::from(label))?;
        }
        if let Some(folder) = directory.and_then(|d| item(d).ok()) {
            dialog.SetFolder(&folder)?;
        }
        if !filters.is_empty() {
            // Each filter as the shell's dialogs show them:
            // `Markdown (*.md;*.markdown)`.
            let strings: Vec<(HSTRING, HSTRING)> = filters
                .iter()
                .map(|filter| {
                    let pattern = filter
                        .extensions
                        .iter()
                        .map(|e| format!("*.{e}"))
                        .collect::<Vec<_>>()
                        .join(";");
                    let name = format!("{} ({pattern})", filter.name);
                    (HSTRING::from(name), HSTRING::from(pattern))
                })
                .collect();
            let specs: Vec<COMDLG_FILTERSPEC> = strings
                .iter()
                .map(|(name, pattern)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR(name.as_ptr()),
                    pszSpec: PCWSTR(pattern.as_ptr()),
                })
                .collect();
            dialog.SetFileTypes(&specs)?;
        }
        if let Some(extension) = default_extension {
            dialog.SetDefaultExtension(&HSTRING::from(extension))?;
        }
    }
    Ok(())
}

/// Shows `dialog` owned by `owner`: whether the user confirmed it (`false`
/// when cancelled).
///
/// # Safety
///
/// `dialog` belongs to this thread's COM apartment.
unsafe fn show(dialog: &IFileDialog, owner: HWND) -> windows::core::Result<bool> {
    // SAFETY: as the caller promises.
    match unsafe { dialog.Show(Some(owner)) } {
        Ok(()) => Ok(true),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(false),
        Err(e) => Err(e),
    }
}

/// `Picker.pickFiles`: the shell's open dialog for `request`, on a thread of
/// its own as every request's; the files picked are read there and answer
/// pick `id` as a root `Pick` event.
pub(crate) fn pick_files(surface: &Rc<Surface>, id: u32, request: &FilePickRequest) {
    let mut control = None;
    surface.control(|c| control = Some(c.clone()));
    let Some(control) = control else { return };
    // A window handle is an address the other thread only hands to the
    // dialog as its owner.
    let owner = surface.hwnd().0 as isize;
    let request = request.clone();
    let spawned = std::thread::Builder::new()
        .name("nsh-picker".into())
        .spawn(move || {
            let paths = with_com(|| pick_paths(HWND(owner as *mut _), &request.dialog()))
                .and_then(|paths| paths)
                .unwrap_or_else(|e| {
                    log::warn!("the file dialog failed: {e}");
                    Vec::new()
                });
            let files = read_picked_files(&paths, &request);
            control.dispatch_event(ROOT_ID, EventKind::Pick, EventPayload::Picked { id, files });
        });
    if let Err(e) = spawned {
        log::warn!("cannot show the file dialog: {e}");
    }
}

/// The paths picked in the dialog; none when it was cancelled. The
/// shell's dialog picks files or folders, not both: files and folders pick
/// files.
fn pick_paths(owner: HWND, request: &OpenDialog) -> windows::core::Result<Vec<PathBuf>> {
    pick_paths_using(request, || Some(owner))
}

fn pick_paths_using(
    request: &OpenDialog,
    owner: impl FnOnce() -> Option<HWND>,
) -> windows::core::Result<Vec<PathBuf>> {
    // SAFETY: COM calls on a dialog this thread owns until it returns.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR;
        let folders = !request.picks_files();
        options |= if folders {
            FOS_PICKFOLDERS
        } else {
            FOS_FILEMUSTEXIST
        };
        if request.multiple {
            options |= FOS_ALLOWMULTISELECT;
        }
        dialog.SetOptions(options)?;
        let filters: &[FileFilter] = if folders { &[] } else { &request.filters };
        configure(
            &dialog,
            request.title.as_deref(),
            request.button_label.as_deref(),
            request.directory.as_ref(),
            filters,
            first_extension(filters),
        )?;
        let Some(owner) = owner() else {
            return Ok(Vec::new());
        };
        if !show(&dialog, owner)? {
            return Ok(Vec::new());
        }
        let items = dialog.GetResults()?;
        let mut paths = Vec::new();
        for i in 0..items.GetCount()? {
            paths.extend(item_path(&items.GetItemAt(i)?)?);
        }
        Ok(paths)
    }
}

/// The path chosen in the dialog; none when it was cancelled.
fn pick_save_path(owner: HWND, request: &SaveDialog) -> windows::core::Result<Option<PathBuf>> {
    pick_save_path_using(request, true, || Some(owner))
}

fn pick_save_path_using(
    request: &SaveDialog,
    confirm_in_picker: bool,
    owner: impl FnOnce() -> Option<HWND>,
) -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: COM calls on a dialog this thread owns until it returns; the
    // name outlives the call that reads it.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR;
        if !confirm_in_picker {
            options &= !FOS_OVERWRITEPROMPT;
        }
        dialog.SetOptions(options)?;
        let document_type = save_types::initial_type(request);
        if let Some(name) = request
            .file_name
            .as_ref()
            .filter(|_| document_type.is_none())
        {
            dialog.SetFileName(&HSTRING::from(name.as_str()))?;
        }
        let mut directory = request.directory.as_ref();
        if !confirm_in_picker
            && document_type.is_some()
            && let Some(path) = directory.take()
        {
            save_folder::set_initial(&dialog, path).map_err(|error| {
                windows::core::Error::new(
                    error.code(),
                    format!("无法设置保存对话框的起始文件夹：{}", error.message()),
                )
            })?;
        }
        configure(
            &dialog,
            request.title.as_deref(),
            request.button_label.as_deref(),
            directory,
            &request.filters,
            if document_type.is_none() {
                first_extension(&request.filters)
            } else {
                None
            },
        )?;
        if let Some(initial) = document_type {
            save_types::configure_initial(&dialog, initial, request.file_name.as_deref())?;
        }
        let Some(owner) = owner() else {
            return Ok(None);
        };
        let cookie = document_type
            .map(|initial| save_types::advise(&dialog, initial, request.file_name.clone()))
            .transpose()?;
        let showed = show(&dialog, owner);
        if let Some(cookie) = cookie {
            dialog.Unadvise(cookie)?;
        }
        if !showed? {
            return Ok(None);
        }
        item_path(&dialog.GetResult()?)
    }
}

fn first_extension(filters: &[FileFilter]) -> Option<&str> {
    filters.first()?.extensions.first().map(String::as_str)
}

/// Opens `path` with its default app (its `open` verb).
fn open(path: &Path) -> windows::core::Result<()> {
    // SAFETY: plain call with valid NUL-terminated strings.
    let instance = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(path.as_os_str()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // Above 32 is success; the rest are error codes.
    if instance.0 as isize > 32 {
        Ok(())
    } else {
        Err(windows::core::Error::from_thread())
    }
}

/// Shows the selected child of its containing folder, without renaming it.
fn reveal(owner: HWND, path: &Path) -> windows::core::Result<()> {
    let guard = explorer::Guard::capture(owner, path);
    with_reveal_selection(path, |item, children, flags| {
        // SAFETY: the absolute PIDL lives through both calls in the request STA.
        unsafe {
            SHOpenFolderAndSelectItems(item, children, flags)?;
            if let Some(guard) = guard {
                guard.complete(item)?;
            }
            Ok(())
        }
    })
}

struct ShellList(*mut ITEMIDLIST);

impl Drop for ShellList {
    fn drop(&mut self) {
        // SAFETY: owns the COM task allocation returned by SHParseDisplayName.
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}

fn with_reveal_selection(
    path: &Path,
    select: impl FnOnce(
        *const ITEMIDLIST,
        Option<&[*const ITEMIDLIST]>,
        u32,
    ) -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    let mut list = std::ptr::null_mut();
    // SAFETY: a checked DOS/UNC name, with storage for one absolute PIDL.
    unsafe {
        SHParseDisplayName(&HSTRING::from(path.as_os_str()), None, &mut list, 0, None)?;
    }
    if list.is_null() {
        return Err(windows::Win32::Foundation::E_UNEXPECTED.into());
    }
    let item = ShellList(list);
    // cidl=0 asks Explorer to open the parent and select this exact item.
    // A separate parent/child request could open the folder with no selection.
    select(item.0, None, 0)
}

/// Moves `path` to the Recycle Bin, without asking or showing progress.
fn trash(path: &Path) -> windows::core::Result<()> {
    // SAFETY: COM calls on an operation this thread owns.
    unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        operation.SetOperationFlags(
            FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOFX_RECYCLEONDELETE,
        )?;
        operation.DeleteItem(&item(path)?, None)?;
        operation.PerformOperations()?;
        if operation.GetAnyOperationsAborted()?.as_bool() {
            return Err(windows::core::Error::new(
                windows::Win32::Foundation::E_ABORT,
                "moving to the Recycle Bin was cancelled",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_passes_absolute_item_and_propagates_shell_failure() {
        use windows::Win32::{Foundation::E_ABORT, UI::Shell::SHGetPathFromIDListW};
        std::thread::spawn(|| {
            with_com(|| {
                let root = std::env::temp_dir().join(format!(
                    "reveal-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                std::fs::create_dir(&root).unwrap();
                let folder = root.join("西 乙");
                let other_folder = root.join("东 甲");
                std::fs::create_dir(&folder).unwrap();
                std::fs::create_dir(&other_folder).unwrap();
                let target = folder.join("同名, 文件.md");
                let other = other_folder.join("同名, 文件.md");
                std::fs::write(&target, b"target").unwrap();
                std::fs::write(&other, b"other").unwrap();
                let mut calls = 0;
                let result = with_reveal_selection(&target, |item, children, flags| {
                    calls += 1;
                    assert!(children.is_none());
                    assert_eq!(flags, 0);
                    let mut path = [0u16; 260];
                    // SAFETY: the parser's PIDL is live for the callback.
                    assert!(unsafe { SHGetPathFromIDListW(item, &mut path) }.as_bool());
                    let end = path.iter().position(|c| *c == 0).unwrap();
                    let actual = PathBuf::from(String::from_utf16(&path[..end]).unwrap())
                        .canonicalize()
                        .unwrap();
                    assert_eq!(actual, target.canonicalize().unwrap());
                    assert_ne!(actual, other.canonicalize().unwrap());
                    Err(E_ABORT.into())
                });
                assert_eq!(calls, 1);
                assert_eq!(result.unwrap_err().code(), E_ABORT);
                std::fs::remove_file(target).unwrap();
                std::fs::remove_file(other).unwrap();
                std::fs::remove_dir(folder).unwrap();
                std::fs::remove_dir(other_folder).unwrap();
                std::fs::remove_dir(root).unwrap();
            })
            .unwrap()
        })
        .join()
        .unwrap();
    }

    #[test]
    fn workbench_open_revalidates_its_owner_before_showing_files_or_folders() {
        std::thread::spawn(|| {
            with_com(|| {
                for request in [OpenDialog::files().multiple(true), OpenDialog::folders()] {
                    let checked = std::cell::Cell::new(false);
                    let result = pick_paths_using(&request, || {
                        checked.set(true);
                        None
                    })
                    .unwrap();
                    assert!(checked.get());
                    assert!(result.is_empty());
                }
            })
            .unwrap()
        })
        .join()
        .unwrap();
    }

    #[test]
    fn recovery_picker_cancels_when_the_owner_is_lost_after_com_setup() {
        let result = std::thread::spawn(|| {
            with_com(|| {
                let called = std::cell::Cell::new(false);
                let result = pick_save_path_using(&SaveDialog::new(), true, || {
                    called.set(true);
                    None
                });
                assert!(called.get(), "COM setup completed before owner validation");
                result
            })
        })
        .join()
        .expect("the test STA joined")
        .expect("COM initialized")
        .expect("the picker was cancelled");
        assert!(result.is_none());
    }
}
