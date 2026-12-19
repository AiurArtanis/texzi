//! Per-window workspace notifications. No polling enumeration: the timer only
//! drains names already supplied by Windows. Renames supply both old/new names.
use super::*;
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::{File, OpenOptions},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Component,
    sync::Mutex,
};
use windows_sys::Win32::{
    Foundation::{GetLastError, WAIT_TIMEOUT},
    Storage::FileSystem::*,
    System::IO::{CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED},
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
    registered: tokio::sync::watch::Receiver<bool>,
    stop: Arc<AtomicBool>,
    batch: Arc<Mutex<Batch>>,
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Watch {
    pub(super) fn new(root: &Path) -> Option<Self> {
        let root = root.to_owned();
        let (ready, registered) = tokio::sync::watch::channel(false);
        let stop = Arc::new(AtomicBool::new(false));
        let batch = Arc::new(Mutex::new(Batch::default()));
        let watch = Self {
            registered,
            stop: stop.clone(),
            batch: batch.clone(),
        };
        std::thread::Builder::new()
            .name("texzi-workspace-watch".into())
            .spawn(move || {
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
                            && monitor(file, &stop, &batch, &ready)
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
    batch: &Mutex<Batch>,
    ready: &tokio::sync::watch::Sender<bool>,
) -> bool {
    let handle = file.as_raw_handle();
    // Exactly one outstanding operation per handle. The buffer and OVERLAPPED
    // stay on this worker until completion (including cancellation on shutdown).
    let mut storage = [0u32; 16384];
    let mut first = true;
    while !stop.load(Ordering::Acquire) {
        let mut operation = OVERLAPPED::default();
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
            {
                return false;
            }
            if first {
                first = false;
                ready.send_replace(true);
            }
            loop {
                if GetOverlappedResultEx(handle, &operation, &mut count, 100, 0) != 0 {
                    break;
                }
                if GetLastError() != WAIT_TIMEOUT {
                    return false;
                }
                if stop.load(Ordering::Acquire) {
                    CancelIoEx(handle, &operation);
                    GetOverlappedResult(handle, &operation, &mut count, 1);
                    return true;
                }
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

impl Shell {
    pub(super) fn poll_discovery_changes(self: &Rc<Self>) {
        let Some(root) = self.root.get_untracked() else {
            return;
        };
        let Some(mut changes) = self.discovery_watch.borrow().as_ref().and_then(|watch| {
            watch
                .batch
                .try_lock()
                .ok()
                .map(|mut b| std::mem::take(&mut *b))
        }) else {
            return;
        };
        if changes.failed {
            self.discovery_watch.take();
        }
        if changes.names.is_empty() && changes.rebuild.is_none() {
            return;
        }
        let Some(policy) = self.settings.folder_rules(&root).compile() else {
            return;
        };
        changes.names.retain(|path| !policy.pruned(path));
        if changes.names.is_empty() && changes.rebuild.is_none() {
            return;
        }
        // A partial index cannot safely fill a hole or identify the next
        // sorted member. Invalidate it, then rebuild on file scope demand.
        let mut reason = changes.rebuild;
        if self.quick_scanning.get_untracked()
            || self.quick_notice.with_untracked(|status| status.limited)
        {
            reason = reason.or(Some("partial-index-change"));
        }
        if reason.is_none() && self.limited_scan.borrow().is_some() {
            let mut files = self.quick_files.get_untracked();
            let paths = changes
                .names
                .iter()
                .map(|relative| root.join(relative))
                .collect::<Vec<_>>();
            files.retain(|file| !paths.iter().any(|path| file.path.starts_with(path)));
            for path in paths {
                let Ok(relative) = path.strip_prefix(&root) else {
                    reason = Some("path-change");
                    break;
                };
                let mut current = root.clone();
                for part in relative.components() {
                    current.push(part);
                    match std::fs::symlink_metadata(&current) {
                        Ok(meta) if meta.file_attributes() & 0x400 != 0 => break,
                        Ok(meta) if meta.is_file() && current == path => {
                            files.push(crate::quick_open::Candidate {
                                display: relative.to_string_lossy().replace('\\', "/"),
                                path: path.clone(),
                            });
                        }
                        Ok(meta) if meta.is_dir() && current == path => {
                            reason = Some("subtree-change");
                            break;
                        }
                        Ok(_) => {}
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
                        Err(_) => {
                            reason = Some("metadata-failed");
                            break;
                        }
                    }
                }
            }
            if files.len() > policy.limits.max_files {
                reason = Some("quota-change");
            }
            if reason.is_none() {
                files.sort_by(|a, b| a.path.cmp(&b.path));
                log::debug!(
                    "workspace delta root=workspace changed={} indexed={}",
                    changes.names.len(),
                    files.len()
                );
                self.quick_files.set(files);
            }
        }
        if let Some(reason) = reason {
            log::debug!("workspace invalidation reason={reason} root=workspace");
            self.cancel_quick(false);
            self.limited_scan.take();
            self.quick_files.set(Vec::new());
            self.discovery_epoch.update(|n| *n = n.wrapping_add(1));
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
        let watch = Watch::new(&root).expect("watch worker");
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
        let missing = Watch::new(&root.join("missing")).unwrap();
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
