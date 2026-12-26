//! Complete an accepted reveal only in the active, matching Explorer view.
//! An unavailable observer preserves the original dispatch result, not proof of selection.
use super::{ShellList, save_folder::identity};
use std::{
    fs::{File, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{E_ABORT, HWND},
        Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES},
        System::{
            Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, IServiceProvider},
            Variant::VARIANT,
        },
        UI::{
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            Shell::{
                Common::ITEMIDLIST, IFolderView2, ILCombine, ILIsEqual, ILIsParent,
                IPersistFolder2, IShellBrowser, IShellView, IShellWindows, IWebBrowserApp,
                SID_STopLevelBrowser, SVGIO_ALLVIEW, SVGIO_SELECTION, SVSI_ENSUREVISIBLE,
                SVSI_FOCUSED, SVSI_SELECT, ShellWindows,
            },
            WindowsAndMessaging::{GA_ROOT, GetAncestor, GetForegroundWindow, IsWindowVisible},
        },
    },
    core::{Interface, Result},
};

fn pin(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)?)
}

fn same_item(path: &Path, file: &File, folder: &File) -> Result<bool> {
    Ok(identity(file)? == identity(&pin(path)?)?
        && identity(folder)? == identity(&pin(path.parent().ok_or(E_ABORT)?)?)?)
}

fn input_tick() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: initialized output, no input content collected.
    unsafe { GetLastInputInfo(&mut info).as_bool().then_some(info.dwTime) }
}

// A cold Explorer can spend more than two seconds inside SHOpenFolderAndSelectItems.
// Give the view its own readiness interval without renewing the initial input ticket.
const TOTAL_LIMIT: Duration = Duration::from_secs(4);
const VIEW_LIMIT: Duration = Duration::from_millis(1500);

fn view_deadline(captured: Instant, accepted: Instant) -> Instant {
    (captured + TOTAL_LIMIT).min(accepted + VIEW_LIMIT)
}

pub(super) struct Guard<'a> {
    path: &'a Path,
    file: File,
    folder: File,
    source: HWND,
    input: u32,
    captured: Instant,
}

impl<'a> Guard<'a> {
    pub(super) fn capture(owner: HWND, path: &'a Path) -> Option<Self> {
        let captured = Instant::now();
        let source = unsafe { GetForegroundWindow() };
        if source.0.is_null() || source != owner {
            return None;
        }
        Some(Self {
            source,
            input: input_tick()?,
            captured,
            path,
            file: pin(path).ok()?,
            folder: pin(path.parent()?).ok()?,
        })
    }

    /// The caller owns the absolute item PIDL for this entire STA request.
    pub(super) unsafe fn complete(self, item: *const ITEMIDLIST) -> Result<()> {
        let until = view_deadline(self.captured, Instant::now());
        let live = || input_tick() == Some(self.input) && Instant::now() < until;
        if !live() {
            return Ok(());
        }
        // SAFETY: all COM objects are local to this initialized request thread.
        unsafe {
            let Ok(windows) =
                CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_LOCAL_SERVER)
            else {
                return Ok(());
            };
            let mut destination = None;
            let mut ready = None;
            while live() {
                let foreground = GetForegroundWindow();
                if foreground == self.source && destination.is_none() {
                    std::thread::sleep(Duration::from_millis(40));
                    continue;
                }
                if foreground.0.is_null() || *destination.get_or_insert(foreground) != foreground {
                    break;
                }
                let Some(view) = active_view(&windows, foreground) else {
                    if ready.is_some() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(40));
                    continue;
                };
                let Some((folder, parent)) = matching_folder(&view, foreground, item) else {
                    break;
                };
                if !matches!(folder.ItemCount(SVGIO_SELECTION), Ok(0)) {
                    break;
                }
                // A details view may return E_FAIL for layout coordinates even
                // when the item is present. Use this view's own child PIDL.
                let Ok(count) = folder.ItemCount(SVGIO_ALLVIEW) else {
                    break;
                };
                let Ok(listed) = listed_child(parent.0, item, count, |index| {
                    if !live() || GetForegroundWindow() != foreground {
                        return Err(E_ABORT.into());
                    }
                    Ok(ShellList(folder.Item(index)?))
                }) else {
                    break;
                };
                if let Some(child) = listed {
                    if folder.ItemCount(SVGIO_ALLVIEW).ok() != Some(count) {
                        break;
                    }
                    let hwnd = view.GetWindow()?;
                    if let Some(previous) = ready {
                        if previous != hwnd {
                            break;
                        }
                        if !same_item(self.path, &self.file, &self.folder)? {
                            return Err(E_ABORT.into());
                        }
                        if matching_folder(&view, foreground, item).is_some()
                            && folder.ItemCount(SVGIO_SELECTION)? == 0
                            && live()
                            && GetForegroundWindow() == foreground
                        {
                            // Never deselect another item or switch windows.
                            return view.SelectItem(
                                child.0,
                                (SVSI_SELECT.0 | SVSI_ENSUREVISIBLE.0 | SVSI_FOCUSED.0) as u32,
                            );
                        }
                        break;
                    }
                    ready = Some(hwnd);
                } else if ready.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
        }
        Ok(())
    }
}

/// The caller keeps both absolute PIDLs alive and supplies immediate
/// children of this same folder. Do not compare names or select by index.
unsafe fn listed_child(
    parent: *const ITEMIDLIST,
    target: *const ITEMIDLIST,
    count: i32,
    mut get: impl FnMut(i32) -> Result<ShellList>,
) -> Result<Option<ShellList>> {
    let mut found = None;
    for index in 0..count {
        let child = get(index)?;
        if child.0.is_null() {
            return Err(E_ABORT.into());
        }
        // SAFETY: the current folder and its child live through the combine.
        let full = ShellList(unsafe { ILCombine(Some(parent), Some(child.0)) });
        if full.0.is_null() {
            return Err(E_ABORT.into());
        }
        // SAFETY: compare two absolute, live Shell identifiers.
        if unsafe { ILIsEqual(full.0, target) }.as_bool() {
            if found.is_some() {
                return Err(E_ABORT.into());
            }
            found = Some(child);
        }
    }
    Ok(found)
}

// Read only the top-level handle of unrelated entries. A background tab in
// the same frame must not be used, even when it shows the same directory.
unsafe fn active_view(windows: &IShellWindows, foreground: HWND) -> Option<IShellView> {
    unsafe {
        let mut found = None;
        for index in 0..windows.Count().ok()? {
            let entry = windows.Item(&VARIANT::from(index)).ok()?;
            let browser = entry.cast::<IWebBrowserApp>().ok()?;
            if browser.HWND().ok()?.0 != foreground.0 as isize {
                continue;
            }
            let service = entry.cast::<IServiceProvider>().ok()?;
            let shell: IShellBrowser = service.QueryService(&SID_STopLevelBrowser).ok()?;
            let view = shell.QueryActiveShellView().ok()?;
            let hwnd = view.GetWindow().ok()?;
            if GetAncestor(hwnd, GA_ROOT) == foreground && IsWindowVisible(hwnd).as_bool() {
                if found.is_some() {
                    return None;
                }
                found = Some(view);
            }
        }
        found
    }
}

unsafe fn matching_folder(
    view: &IShellView,
    foreground: HWND,
    item: *const ITEMIDLIST,
) -> Option<(IFolderView2, ShellList)> {
    unsafe {
        let hwnd = view.GetWindow().ok()?;
        if GetAncestor(hwnd, GA_ROOT) != foreground || !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let folder = view.cast::<IFolderView2>().ok()?;
        let current: IPersistFolder2 = folder.GetFolder().ok()?;
        let parent = ShellList(current.GetCurFolder().ok()?);
        (!parent.0.is_null() && ILIsParent(parent.0, item, true).as_bool())
            .then_some((folder, parent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_view_uses_the_unique_listed_child_without_layout_coordinates() {
        use super::super::{with_com, with_reveal_selection};
        use windows::Win32::{
            Foundation::E_FAIL,
            UI::Shell::{ILClone, ILFindLastID},
        };
        std::thread::spawn(|| {
            with_com(|| {
                let dir = std::env::temp_dir().join(format!(
                    "texzi-view-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                std::fs::create_dir(&dir).unwrap();
                let path = dir.join("同名, 文件.md");
                let neighbor = dir.join("同名, 文件.md.bak");
                std::fs::write(&path, b"a").unwrap();
                std::fs::write(&neighbor, b"b").unwrap();
                with_reveal_selection(&dir, |parent, _, _| {
                    with_reveal_selection(&path, |target, _, _| {
                        with_reveal_selection(&neighbor, |other, _, _| {
                            // SAFETY: each parse callback retains its PIDL. Each row owns a fresh clone.
                            unsafe {
                                let list = |rows: &[*const ITEMIDLIST]| {
                                    listed_child(parent, target, rows.len() as i32, |i| {
                                        Ok(ShellList(ILClone(ILFindLastID(rows[i as usize]))))
                                    })
                                };
                                assert!(list(&[other, target])?.is_some());
                                assert!(list(&[other])?.is_none());
                                assert!(list(&[])?.is_none());
                                assert!(list(&[target, target]).is_err());
                                let result = listed_child(parent, target, 2, |i| {
                                    if i == 1 {
                                        return Err(E_FAIL.into());
                                    }
                                    Ok(ShellList(ILClone(ILFindLastID(target))))
                                });
                                assert_eq!(result.err().unwrap().code(), E_FAIL);
                            }
                            Ok(())
                        })
                    })
                })
                .unwrap();
                std::fs::remove_file(path).unwrap();
                std::fs::remove_file(neighbor).unwrap();
                std::fs::remove_dir(dir).unwrap();
            })
            .unwrap()
        })
        .join()
        .unwrap();
    }

    #[test]
    fn explorer_selection_uses_a_bounded_view_interval_after_shell_dispatch() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(view_deadline(start, at(0)), at(1500));
        assert_eq!(view_deadline(start, at(2419)), at(3919));
        assert_eq!(view_deadline(start, at(3900)), at(4000));
        assert!(view_deadline(start, at(4100)) < at(4100));
    }

    #[test]
    fn replacement_at_the_same_name_or_in_a_replaced_folder_cancels_selection() {
        let base = std::env::temp_dir().join(format!(
            "texzi-select-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&base).unwrap();
        let dir = base.join("西 乙");
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("同名, 文件.md");
        std::fs::write(&path, "old").unwrap();
        let folder = pin(&dir).unwrap();
        let original = pin(&path).unwrap();
        assert!(same_item(&path, &original, &folder).unwrap());
        let moved = base.join("moved");
        std::fs::rename(&path, &moved).unwrap();
        assert!(same_item(&path, &original, &folder).is_err());
        std::fs::write(&path, "new").unwrap();
        assert!(!same_item(&path, &original, &folder).unwrap());
        std::fs::rename(&dir, base.join("old-folder")).unwrap();
        std::fs::create_dir(&dir).unwrap();
        std::fs::rename(moved, &path).unwrap();
        assert!(!same_item(&path, &original, &folder).unwrap());
        drop((folder, original));
        std::fs::remove_dir_all(base).unwrap();
    }
}
