//! Per-window workspace notifications. No polling enumeration: the timer only
//! drains names already supplied by Windows. Renames supply both old/new names.
use super::*;
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::{File, OpenOptions},
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Component,
    sync::Mutex,
};
use windows_sys::Win32::{
    Foundation::{ERROR_IO_PENDING, GetLastError, WAIT_OBJECT_0},
    Storage::FileSystem::*,
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects},
    },
};

#[derive(Default)]
struct Batch {
    names: BTreeSet<PathBuf>,
    rebuild: Option<&'static str>,
    failed: bool,
}
impl Batch {
    fn read(&mut self, bytes: &[u8]) -> Option<()> {
        let mut cursor = 0usize;
        loop {
            let row = bytes.get(cursor..)?;
            let word = |from: usize| {
                Some(u32::from_le_bytes(row.get(from..from + 4)?.try_into().ok()?) as usize)
            };
            let next = word(0)?;
            let size = word(8)?;
            if size == 0 || size % 2 != 0 || (next != 0 && (next < 12 + size || next % 4 != 0)) {
                return None;
            }
            let units = row
                .get(12..12 + size)?
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>();
            if units.contains(&0) {
                return None;
            }
            let path = PathBuf::from(OsString::from_wide(&units));
            if path
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
            {
                return None;
            }
            self.names.insert(path);
            if self.names.len() > 4096 {
                return None;
            }
            if next == 0 {
                return Some(());
            }
            cursor += next;
        }
    }
}

pub(super) struct Watch {
    patching: Cell<bool>,
    retry: RefCell<BTreeSet<PathBuf>>,
    pub(super) registered: tokio::sync::watch::Receiver<bool>,
    stop: Arc<AtomicBool>,
    wake: Arc<OwnedHandle>,
    // The watched root blocks a rename of the folders above it. The worker
    // reports to the shell's releases once it has closed this root.
    closer: file_release::Closer,
    batch: Arc<Mutex<Batch>>,
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.closer.begin();
        // SAFETY: wake owns a live event handle.
        unsafe { SetEvent(self.wake.as_raw_handle()) };
        // Do not wait here: replacing several roots in a row would add up.
        // The worker alone owns the buffer and the OVERLAPPED, and frees them
        // only after the kernel has finished with both.
    }
}

fn event() -> Option<OwnedHandle> {
    // SAFETY: an unnamed manual-reset event with default security. A non-null
    // result is a new handle owned here.
    unsafe {
        let handle = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
    }
}

impl Watch {
    pub(super) fn new(root: &Path, releases: &file_release::Releases) -> Option<Self> {
        let root = root.to_owned();
        let (ready, registered) = tokio::sync::watch::channel(false);
        let stop = Arc::new(AtomicBool::new(false));
        let batch = Arc::new(Mutex::new(Batch::default()));
        let wake = Arc::new(event()?);
        let (held, closer) = releases.hold(&root);
        let watch = Self {
            patching: Cell::new(false),
            retry: RefCell::default(),
            registered,
            stop: stop.clone(),
            wake: wake.clone(),
            closer,
            batch: batch.clone(),
        };
        std::thread::Builder::new()
            .name("texzi-workspace-watch".into())
            .spawn(move || {
                // Dropped last, after the root and any pending request.
                let _held = held;
                let ok = OpenOptions::new()
                    .access_mode(FILE_LIST_DIRECTORY)
                    .custom_flags(
                        FILE_FLAG_BACKUP_SEMANTICS
                            | FILE_FLAG_OPEN_REPARSE_POINT
                            | FILE_FLAG_OVERLAPPED,
                    )
                    .open(&root)
                    .is_ok_and(|file| {
                        file.metadata()
                            .is_ok_and(|meta| meta.is_dir() && !crate::quick_open::linked(&meta))
                            && monitor(file, &stop, &wake, &batch, &ready)
                    });
                if !ok && let Ok(mut changes) = batch.lock() {
                    changes.failed = true;
                    // Before registration there was no covered snapshot to lose:
                    // waiting scans will resume once, in unwatched mode.
                    if *ready.borrow() {
                        changes.rebuild = Some("watch-failed");
                    }
                }
            })
            .ok()?;
        Some(watch)
    }

    pub(super) fn active(&self) -> bool {
        *self.registered.borrow() && self.registered.has_changed().is_ok()
    }
}

impl Shell {
    // A scan starts after the first successful kernel request, never merely
    // after thread creation. A failed startup drops the sender instead.
    pub(super) fn watch_registration(&self) -> impl std::future::Future<Output = bool> + use<> {
        let receiver = self
            .discovery_watch
            .borrow()
            .as_ref()
            .map(|w| w.registered.clone());
        async move {
            let Some(mut receiver) = receiver else {
                return false;
            };
            receiver.wait_for(|registered| *registered).await.is_ok()
        }
    }
}

fn monitor(
    file: File,
    stop: &AtomicBool,
    wake: &OwnedHandle,
    batch: &Mutex<Batch>,
    ready: &tokio::sync::watch::Sender<bool>,
) -> bool {
    let handle = file.as_raw_handle();
    let Some(done) = event() else { return false };
    // Exactly one outstanding operation per handle. The buffer and OVERLAPPED
    // stay on this worker until completion (including cancellation on shutdown).
    let mut storage = [0u32; 16384];
    let mut first = true;
    while !stop.load(Ordering::Acquire) {
        let mut operation = OVERLAPPED {
            hEvent: done.as_raw_handle(),
            ..Default::default()
        };
        let mut count = 0;
        // SAFETY: file is owned here. Storage is DWORD aligned and remains live
        // until the matching wait below finishes, with no other handle users.
        unsafe {
            if ReadDirectoryChangesW(
                handle,
                storage.as_mut_ptr().cast(),
                65536,
                1,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_LAST_WRITE
                    | FILE_NOTIFY_CHANGE_ATTRIBUTES,
                std::ptr::null_mut(),
                &mut operation,
                None,
            ) == 0
                && GetLastError() != ERROR_IO_PENDING
            {
                return false;
            }
            if first {
                first = false;
                ready.send_replace(true);
            }
            // A change that is already complete wins over a simultaneous stop.
            let waits = [done.as_raw_handle(), wake.as_raw_handle()];
            if WaitForMultipleObjects(2, waits.as_ptr(), 0, INFINITE) != WAIT_OBJECT_0 {
                CancelIoEx(handle, &operation);
                GetOverlappedResult(handle, &operation, &mut count, 1);
                return stop.load(Ordering::Acquire);
            }
            if GetOverlappedResult(handle, &operation, &mut count, 0) == 0 {
                return false;
            }
        }
        let Ok(mut changes) = batch.lock() else {
            return false;
        };
        // SAFETY: the completed read initialized count bytes of storage.
        let bytes = unsafe {
            std::slice::from_raw_parts(storage.as_ptr().cast::<u8>(), (count as usize).min(65536))
        };
        if changes.rebuild.is_none() && changes.read(bytes).is_none() {
            changes.names.clear();
            changes.rebuild = Some("watch-overflow");
        }
        #[cfg(test)]
        ready.send_modify(|_| {}); // let tests wait for actual completions
    }
    true
}

type Candidates = Vec<crate::quick_open::Candidate>;

fn patch_files(
    root: &Path,
    names: &BTreeSet<PathBuf>,
    mut files: Candidates,
    limit: usize,
    stop: &AtomicBool,
) -> Result<Candidates, &'static str> {
    if stop.load(Ordering::Acquire) {
        return Err("cancelled");
    }
    // Use one ordered set lookup per ancestor, independent of the number
    // of siblings changed in the same batch.
    files.retain(|file| {
        file.path
            .strip_prefix(root)
            .is_ok_and(|relative| !relative.ancestors().any(|part| names.contains(part)))
    });
    let root_meta = std::fs::symlink_metadata(root).map_err(|_| "metadata-failed")?;
    if !root_meta.is_dir() || crate::quick_open::linked(&root_meta) {
        return Err("root-changed");
    }
    for relative in names {
        if stop.load(Ordering::Acquire) {
            return Err("cancelled");
        }
        let path = root.join(relative);
        let mut current = root.to_owned();
        for part in relative.components() {
            if !matches!(part, Component::Normal(_)) {
                return Err("path-change");
            }
            current.push(part);
            match std::fs::symlink_metadata(&current) {
                Ok(meta) if crate::quick_open::linked(&meta) => break,
                Ok(meta) if meta.is_file() && current == path => {
                    files.push(crate::quick_open::Candidate {
                        display: relative.to_string_lossy().replace('\\', "/"),
                        path: path.clone(),
                    });
                }
                Ok(meta) if meta.is_dir() && current == path => return Err("subtree-change"),
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
                Err(_) => return Err("metadata-failed"),
            }
        }
    }
    if files.len() > limit {
        return Err("quota-change");
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn overlap(a: &BTreeSet<PathBuf>, b: &BTreeSet<PathBuf>) -> bool {
    let contains_parent = |paths: &BTreeSet<PathBuf>, other: &BTreeSet<PathBuf>| {
        paths
            .iter()
            .any(|path| path.ancestors().any(|part| other.contains(part)))
    };
    !a.is_empty() && !b.is_empty() && (contains_parent(a, b) || contains_parent(b, a))
}

impl Shell {
    fn invalidate_files(&self, reason: &'static str) {
        log::debug!("workspace invalidation reason={reason} root=workspace");
        self.cancel_quick(false);
        self.limited_scan.take();
        self.quick_files.set(Vec::new());
        self.discovery_epoch.update(|n| *n = n.wrapping_add(1));
    }

    fn patch_quick(self: &Rc<Self>, root: PathBuf, names: BTreeSet<PathBuf>, limit: usize) {
        let Some(snapshot) = self.limited_scan.borrow().clone() else {
            return;
        };
        let stop = {
            let watch = self.discovery_watch.borrow();
            let Some(watch) = watch.as_ref() else { return };
            watch.patching.set(true);
            watch.stop.clone()
        };
        let files = self.quick_files.get_untracked();
        let cancelled = self.quick_cancel.borrow().clone();
        let weak = Rc::downgrade(self);
        let work_stop = stop.clone();
        let work_names = names.clone();
        let work = blocking(move || patch_files(&root, &work_names, files, limit, &work_stop));
        self.owner.run(|| {
            spawn(async move {
                let patch = work.await.unwrap_or(Err("delta-failed"));
                let Some(shell) = weak.upgrade() else { return };
                {
                    let owner = shell.discovery_watch.borrow();
                    let Some(watch) = owner.as_ref().filter(|w| Arc::ptr_eq(&w.stop, &stop)) else {
                        return;
                    };
                    watch.patching.set(false);
                    if shell.limited_scan.borrow().as_ref() != Some(&snapshot)
                        || shell.root.get_untracked().as_ref() != Some(&snapshot.0)
                        || *shell.quick_rules.borrow() != shell.settings.folder_rules(&snapshot.0)
                    {
                        return;
                    }
                    // Later names remain in the watcher's bounded queue. A touched
                    // path or ancestor must be reread before publishing this batch.
                    if cancelled
                        .as_ref()
                        .is_some_and(|flag| flag.load(Ordering::Acquire))
                        || !watch
                            .batch
                            .try_lock()
                            .is_ok_and(|b| b.rebuild.is_none() && !overlap(&names, &b.names))
                    {
                        watch.retry.replace(names);
                        return;
                    }
                }
                match patch {
                    Ok(files) => {
                        log::debug!(
                            "workspace delta root=workspace changed={} indexed={}",
                            names.len(),
                            files.len()
                        );
                        shell.quick_files.set(files);
                    }
                    Err(reason) => shell.invalidate_files(reason),
                }
            })
        });
    }
    pub(super) fn poll_discovery_changes(self: &Rc<Self>) {
        let Some(root) = self.root.get_untracked() else {
            return;
        };
        let Some((mut changes, mut retry)) =
            self.discovery_watch.borrow().as_ref().and_then(|watch| {
                let mut queued = watch.batch.try_lock().ok()?;
                if watch.patching.get() && queued.rebuild.is_none() {
                    return None;
                }
                Some((std::mem::take(&mut *queued), watch.retry.take()))
            })
        else {
            return;
        };
        if changes.failed {
            self.discovery_watch.take();
        }
        if retry.is_empty() && changes.names.is_empty() && changes.rebuild.is_none() {
            return;
        }
        let Some(policy) = self.settings.folder_rules(&root).compile() else {
            return;
        };
        changes.names.retain(|path| !policy.pruned(path));
        if retry.is_empty() && changes.names.is_empty() && changes.rebuild.is_none() {
            return;
        }
        self.link_index_epoch
            .set(self.link_index_epoch.get().wrapping_add(1));
        // A partial index cannot safely fill a hole or identify the next
        // sorted member. Invalidate it, then rebuild on file scope demand.
        let mut reason = changes.rebuild;
        if self.quick_scanning.get_untracked()
            || self.quick_notice.with_untracked(|status| status.limited)
        {
            reason = reason.or(Some("partial-index-change"));
        }
        retry.extend(changes.names.iter().cloned());
        if retry.len() > 4096 {
            reason = reason.or(Some("watch-overflow"));
        }
        if let Some(reason) = reason {
            self.invalidate_files(reason);
        } else {
            self.patch_quick(root, retry, policy.limits.max_files);
        }
        if changes.names.is_empty() && changes.rebuild.is_none() {
            return;
        }
        self.expanded.update(|_| {});
        if !self.folder_replace.in_progress() && sidebar_search::folder_current(self) {
            if changes.rebuild.is_some() {
                sidebar_search::run_folder(self, true);
            } else {
                sidebar_search::refresh_paths(self, changes.names);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_paths_patch_matches_rebuild_and_coalesces_overlapping_epochs() {
        use std::fs;
        let root = std::env::temp_dir().join(format!(
            "texzi-patch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("nested")).unwrap();
        for path in ["a.md", "gone.md", "same.md", "nested/b.md"] {
            fs::write(root.join(path), b"old").unwrap();
        }
        let policy = crate::quick_open::FolderRules::default().compile().unwrap();
        let stop = AtomicBool::new(false);
        let rebuild = || crate::quick_open::discover(&root, &policy, &stop, "test").files;
        let initial = rebuild();
        fs::rename(root.join("a.md"), root.join("renamed.md")).unwrap();
        fs::remove_file(root.join("gone.md")).unwrap();
        fs::write(root.join("nested/b.md"), b"new").unwrap();
        fs::write(root.join("added.md"), b"added").unwrap();
        let names = BTreeSet::from([
            "a.md".into(),
            "renamed.md".into(),
            "gone.md".into(),
            "nested/b.md".into(),
            "added.md".into(),
        ]);
        let expected = rebuild();
        assert_eq!(
            patch_files(&root, &names, initial.clone(), 4, &stop),
            Ok(expected)
        );
        assert_eq!(
            patch_files(&root, &names, initial.clone(), 3, &stop),
            Err("quota-change")
        );
        for touched in ["nested/b.md", "nested", "added.md"] {
            let later = BTreeSet::from([PathBuf::from(touched)]);
            assert!(overlap(&names, &later) && overlap(&later, &names));
        }
        assert!(!overlap(&names, &BTreeSet::from(["nested/c.md".into()])));
        stop.store(true, Ordering::Release);
        assert_eq!(
            patch_files(&root, &names, initial, 4, &stop),
            Err("cancelled")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_directory_watch_covers_changes_immediately_after_registration() {
        use std::{
            fs,
            sync::mpsc,
            time::{Duration, Instant, SystemTime, UNIX_EPOCH},
        };
        // Real kernel completions drive each assertion. A timeout only fails
        // the test; it is never used as evidence that startup completed.
        let root = std::env::temp_dir().join(format!(
            "texzi-watch-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Fixture(root.clone());
        let releases = file_release::Releases::default();
        let watch = Watch::new(&root, &releases).expect("watch worker");
        let mut receiver = watch.registered.clone();
        let (tx, rx) = mpsc::channel();
        let collector = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            runtime.block_on(async move {
                while receiver.changed().await.is_ok() {
                    if tx.send(*receiver.borrow_and_update()).is_err() {
                        break;
                    }
                }
            });
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let event = || rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        assert_eq!(event(), Ok(true));
        assert!(watch.active());
        let observed = |expected: &[&str]| {
            loop {
                {
                    let mut batch = watch.batch.lock().unwrap();
                    assert!(!batch.failed && batch.rebuild.is_none());
                    if expected
                        .iter()
                        .all(|name| batch.names.contains(Path::new(name)))
                    {
                        batch.names.clear();
                        return;
                    }
                }
                assert_eq!(event(), Ok(true), "missing {expected:?}");
            }
        };
        let first = root.join("初稿.md");
        let other = root.join("second.md");
        fs::write(&first, b"one").unwrap();
        observed(&["初稿.md"]);
        fs::rename(&first, &other).unwrap();
        observed(&["初稿.md", "second.md"]);
        fs::remove_file(&other).unwrap();
        observed(&["second.md"]);
        drop(watch);
        while event().is_ok() {}
        assert!(
            collector.is_finished() || matches!(event(), Err(mpsc::RecvTimeoutError::Disconnected))
        );
        collector.join().unwrap();
        let missing = Watch::new(&root.join("missing"), &releases).unwrap();
        let mut gate = missing.registered.clone();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert!(
            runtime
                .block_on(gate.wait_for(|registered| *registered))
                .is_err()
        );
        assert!(!missing.active());
        assert!(missing.batch.lock().unwrap().rebuild.is_none());
    }

    #[test]
    fn dropping_a_watch_reports_when_the_folders_above_it_are_free() {
        use std::{fs, time::SystemTime};
        let base = std::env::temp_dir().join(format!(
            "texzi-watch-close-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let parent = base.join("上级");
        let moved = base.join("改名");
        fs::create_dir_all(parent.join("工作区")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let releases = file_release::Releases::default();
        // Repeat to show that neither the handle nor the worker accumulates.
        for _ in 0..8 {
            let watch = Watch::new(&parent.join("工作区"), &releases).unwrap();
            let mut gate = watch.registered.clone();
            assert!(runtime.block_on(gate.wait_for(|ready| *ready)).is_ok());
            assert!(fs::rename(&parent, &moved).is_err());
            drop(watch);
            assert!(releases.wait(&base, std::time::Duration::from_secs(10)));
            fs::rename(&parent, &moved).unwrap();
            fs::rename(&moved, &parent).unwrap();
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn directory_notifications_pair_renames_and_reject_unsafe_or_missing_data() {
        let row = |name: &str, next: bool| {
            let bytes = name
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>();
            let mut value = vec![0u8; 12];
            value[8..12].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
            value.extend(bytes);
            let len = value.len().next_multiple_of(4);
            value.resize(len, 0);
            if next {
                value[..4].copy_from_slice(&(len as u32).to_le_bytes())
            }
            value
        };
        let mut b = Batch::default();
        assert_eq!(
            b.read(&[row("old.md", true), row("new.md", false)].concat()),
            Some(())
        );
        assert_eq!(b.names.len(), 2);
        for bytes in [vec![], row("../other.md", false), row("missing.md", true)] {
            assert_eq!(b.read(&bytes), None);
        }
    }
}
