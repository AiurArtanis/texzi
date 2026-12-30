//! Handles of closed tabs and folders, let go away from the UI thread.
//!
//! Windows refuses to rename a folder while anything below it is open, so a
//! closed tab must not keep its file. Closing can still wait for a read already
//! in the kernel, and a network drive puts no limit on that. The UI therefore
//! revokes the reader, hands the handles over and returns. Whoever needs the
//! folder free waits here for the report, with a limit.
use super::*;
use std::{
    collections::BTreeMap,
    sync::{Condvar, Mutex, MutexGuard, mpsc},
    time::{Duration, Instant},
};

/// How long an action waits for a release, and how long one may take before
/// the user hears about it. The release itself is never abandoned.
pub(super) const LIMIT: Duration = Duration::from_secs(2);

struct Entry {
    path: PathBuf,
    // None while the holder still needs its handle.
    since: Option<Instant>,
    reported: bool,
}

#[derive(Default)]
struct Board {
    next: u64,
    entries: BTreeMap<u64, Entry>,
}

#[derive(Default)]
struct Shared {
    board: Mutex<Board>,
    released: Condvar,
}

impl Shared {
    fn board(&self) -> MutexGuard<'_, Board> {
        self.board
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Clone, Default)]
pub(super) struct Releases(Arc<Shared>);

/// Travels with the handles. Dropping it, after them, is the completion report.
pub(super) struct Held {
    shared: Arc<Shared>,
    id: u64,
}

/// Asks the thread that owns a [`Held`] to finish. One per watched root, so a
/// late report from an earlier root cannot pass for the current one.
pub(super) struct Closer {
    shared: Arc<Shared>,
    id: u64,
}

impl Drop for Held {
    fn drop(&mut self) {
        let entry = self.shared.board().entries.remove(&self.id);
        if let Some(since) = entry.filter(|e| e.reported).and_then(|e| e.since) {
            log::info!("late file release finished after {:?}", since.elapsed());
        }
        self.shared.released.notify_all();
    }
}

impl Closer {
    pub(super) fn begin(&self) {
        if let Some(entry) = self.shared.board().entries.get_mut(&self.id) {
            entry.since.get_or_insert_with(Instant::now);
        }
    }
}

fn below(path: &Path, folder: &Path) -> bool {
    let key = |path: &Path| PathBuf::from(display_path(path).to_lowercase());
    key(path).starts_with(key(folder))
}

impl Releases {
    pub(super) fn hold(&self, path: &Path) -> (Held, Closer) {
        let id = {
            let mut board = self.0.board();
            board.next += 1;
            let id = board.next;
            let entry = Entry {
                path: path.to_owned(),
                since: None,
                reported: false,
            };
            board.entries.insert(id, entry);
            id
        };
        let shared = self.0.clone();
        (
            Held {
                shared: shared.clone(),
                id,
            },
            Closer { shared, id },
        )
    }

    /// Run `close` on a thread of its own: one device that stopped replying
    /// must not delay the release of files elsewhere.
    pub(super) fn close(&self, path: &Path, close: impl FnOnce() + Send + 'static) {
        let (held, closer) = self.hold(path);
        closer.begin();
        let started = std::thread::Builder::new()
            .name("texzi-file-release".into())
            .spawn(move || {
                close();
                drop(held);
            });
        if let Err(error) = started {
            // The unstarted closure was dropped, which closed its handles.
            log::warn!("file release ran without its own thread: {error}");
        }
    }

    /// Wait on a worker until nothing at or below `folder` is still closing.
    pub(super) fn wait(&self, folder: &Path, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        let mut board = self.0.board();
        loop {
            let pending = board
                .entries
                .values()
                .any(|entry| entry.since.is_some() && below(&entry.path, folder));
            if !pending {
                return true;
            }
            let Some(left) = deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
            else {
                return false;
            };
            board = self
                .0
                .released
                .wait_timeout(board, left)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }

    /// Paths whose release has taken longer than `limit`, each named once.
    fn overdue(&self, limit: Duration) -> Vec<PathBuf> {
        self.0
            .board()
            .entries
            .values_mut()
            .filter(|entry| !entry.reported && entry.since.is_some_and(|at| at.elapsed() >= limit))
            .map(|entry| {
                entry.reported = true;
                entry.path.clone()
            })
            .collect()
    }
}

/// Run `work` on a thread and give up waiting, not the work, after `limit`.
/// None also means that `work` did not finish.
pub(super) async fn bounded<R: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> R + Send + 'static,
) -> Option<R> {
    let (answer, answered) = mpsc::channel();
    let (tell, told) = tokio::sync::oneshot::channel();
    let start = |name: &str, run: Box<dyn FnOnce() + Send>| {
        std::thread::Builder::new()
            .name(name.into())
            .spawn(run)
            .is_ok()
    };
    if !start(
        "texzi-file-check",
        Box::new(move || {
            let _ = answer.send(work());
        }),
    ) || !start(
        "texzi-file-check-limit",
        Box::new(move || {
            let _ = tell.send(answered.recv_timeout(limit).ok());
        }),
    ) {
        return None;
    }
    told.await.ok().flatten()
}

impl Shell {
    /// Called with the regular background checks. A stuck release leaves the
    /// folder in use, which the user would otherwise only see in Explorer.
    pub(super) fn report_late_releases(&self) {
        for path in self.releases.overdue(LIMIT) {
            log::warn!("a closed file or folder is still held after {LIMIT:?}");
            self.notice.set(crate::i18n::format(
                "release.late",
                &[("path", &display_path(&path))],
            ));
        }
    }

    /// Wait until closed tabs let go of everything below `folder`.
    pub(super) async fn await_release(&self, folder: &Path) -> Result<(), String> {
        let (releases, target) = (self.releases.clone(), folder.to_owned());
        // The extra second only covers a worker that never started.
        match bounded(LIMIT + Duration::from_secs(1), move || {
            releases.wait(&target, LIMIT)
        })
        .await
        {
            Some(true) => Ok(()),
            _ => Err(crate::i18n::format(
                "release.late",
                &[("path", &display_path(folder))],
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_returns_at_once_and_reports_only_when_the_handle_is_gone() {
        let releases = Releases::default();
        let folder = Path::new(r"\\?\C:\稿件\甲");
        let (free, blocked) = mpsc::channel::<()>();
        let asked = Instant::now();
        releases.close(&folder.join("一.md"), move || {
            let _ = blocked.recv();
        });
        assert!(asked.elapsed() < Duration::from_secs(1));
        // A stuck release holds up its own folder and nothing else.
        let short = Duration::from_millis(30);
        assert!(!releases.wait(Path::new(r"c:\稿件"), short));
        assert!(releases.wait(Path::new(r"C:\稿件\乙"), short));
        assert!(releases.wait(Path::new(r"C:\稿件\甲\一"), short));
        let (done, finished) = mpsc::channel();
        releases.close(Path::new(r"C:\别处\二.md"), move || {
            done.send(()).unwrap()
        });
        finished.recv_timeout(Duration::from_secs(10)).unwrap();
        // It is named once, however often the check runs.
        assert!(releases.overdue(Duration::from_secs(60)).is_empty());
        assert_eq!(releases.overdue(Duration::ZERO)[0], folder.join("一.md"));
        assert!(releases.overdue(Duration::ZERO).is_empty());
        free.send(()).unwrap();
        assert!(releases.wait(folder, Duration::from_secs(10)));
    }

    #[test]
    fn a_holder_counts_only_after_it_was_asked_to_close() {
        let releases = Releases::default();
        let root = Path::new(r"C:\稿件");
        let (first, first_closer) = releases.hold(root);
        let (second, second_closer) = releases.hold(root);
        assert!(releases.wait(root, Duration::ZERO));
        first_closer.begin();
        assert!(!releases.wait(root, Duration::ZERO));
        // The report of one generation does not cover the next.
        second_closer.begin();
        drop(first);
        assert!(!releases.wait(root, Duration::ZERO));
        drop(second);
        assert!(releases.wait(root, Duration::ZERO));
        first_closer.begin();
        assert!(releases.wait(root, Duration::ZERO));
    }
}
