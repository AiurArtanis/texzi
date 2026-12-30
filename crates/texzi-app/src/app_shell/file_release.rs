//! Handles of closed tabs and folders, let go away from the UI thread.
//!
//! Windows refuses to rename a folder while anything below it is open, so a
//! closed tab must not keep its file. Closing can still wait for a read already
//! in the kernel, and a network drive puts no limit on that. The UI therefore
//! revokes the reader, hands the handles over and returns. Whoever needs the
//! folder free waits here for the report, with a limit.
use super::*;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Condvar, Mutex, MutexGuard, Weak, mpsc},
    time::{Duration, Instant},
};

/// How long an action waits for a release, and how long one may take before
/// the user hears about it. The release itself is never abandoned.
pub(super) const LIMIT: Duration = Duration::from_secs(2);

/// Closing threads at a time. A few dead devices may keep some of them; the
/// rest still serve everything else, and no number of tabs can add more.
const WORKERS: usize = 16;

struct Entry {
    path: PathBuf,
    // The holder follows a file ID and does not know yet where that leads.
    anywhere: bool,
    // None while the holder still needs its handle.
    since: Option<Instant>,
    // Windows refused the thread that should close it.
    stalled: bool,
    reported: bool,
}

impl Entry {
    fn blocks(&self, folder: &Path) -> bool {
        self.since.is_some() && (self.anywhere || below(&self.path, folder))
    }
}

#[derive(Default)]
struct Board {
    next: u64,
    entries: BTreeMap<u64, Entry>,
    // Folders this window is moving or deleting.
    moving: BTreeMap<u64, PathBuf>,
}

impl Board {
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn enter(&mut self, path: &Path, since: Option<Instant>) -> u64 {
        let id = self.id();
        let entry = Entry {
            path: path.to_owned(),
            anywhere: false,
            since,
            stalled: false,
            reported: false,
        };
        self.entries.insert(id, entry);
        id
    }
}

/// A release that has not started. It keeps its ticket: only running `close`
/// lets go of the handles, so only then may the ticket report it.
struct Job {
    close: Box<dyn FnOnce() + Send>,
    held: Held,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    workers: usize,
}

#[derive(Default)]
struct Shared {
    board: Mutex<Board>,
    released: Condvar,
    queue: Mutex<Queue>,
    #[cfg(test)]
    refuse_threads: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Shared {
    fn board(&self) -> MutexGuard<'_, Board> {
        lock(&self.board)
    }

    fn start_worker(self: &Arc<Self>) -> std::io::Result<()> {
        #[cfg(test)]
        if self.refuse_threads.load(Ordering::Relaxed) {
            return Err(std::io::ErrorKind::OutOfMemory.into());
        }
        let shared = self.clone();
        std::thread::Builder::new()
            .name("texzi-file-release".into())
            .spawn(move || {
                loop {
                    let job = {
                        let mut queue = lock(&shared.queue);
                        let Some(job) = queue.jobs.pop_front() else {
                            queue.workers -= 1;
                            return;
                        };
                        job
                    };
                    let Job { close, held } = job;
                    close();
                    drop(held);
                }
            })
            .map(drop)
    }

    /// Give the queue a worker. Without one the jobs stay queued, with their
    /// tickets, until the next release or the regular check tries again.
    fn dispatch(self: &Arc<Self>) {
        {
            let mut queue = lock(&self.queue);
            if queue.jobs.is_empty() || queue.workers >= WORKERS {
                return;
            }
            queue.workers += 1;
        }
        let Err(error) = self.start_worker() else {
            return;
        };
        log::warn!("file release has no thread yet: {error}");
        let waiting: Vec<_> = {
            let mut queue = lock(&self.queue);
            queue.workers -= 1;
            // Another worker is running and will get to them.
            if queue.workers > 0 {
                return;
            }
            queue.jobs.iter().map(|job| job.held.id).collect()
        };
        let mut board = self.board();
        for id in waiting {
            if let Some(entry) = board.entries.get_mut(&id) {
                entry.stalled = true;
            }
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Releases(Arc<Shared>);

/// Travels with the handles. Dropping it, after them, is the completion report.
pub(super) struct Held {
    // Weak: a queued job must not keep the queue it is in alive.
    shared: Weak<Shared>,
    id: u64,
}

/// Asks the thread that owns a [`Held`] to finish. One per watched root, so a
/// late report from an earlier root cannot pass for the current one.
pub(super) struct Closer {
    shared: Weak<Shared>,
    id: u64,
}

/// No check of a closed tab starts below this folder while it is being moved.
pub(super) struct Moving {
    shared: Weak<Shared>,
    id: u64,
}

impl Drop for Held {
    fn drop(&mut self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let entry = shared.board().entries.remove(&self.id);
        if let Some(since) = entry.filter(|e| e.reported).and_then(|e| e.since) {
            log::info!("late file release finished after {:?}", since.elapsed());
        }
        shared.released.notify_all();
    }
}

impl Drop for Moving {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.board().moving.remove(&self.id);
        }
    }
}

impl Closer {
    pub(super) fn begin(&self) {
        if let Some(shared) = self.shared.upgrade()
            && let Some(entry) = shared.board().entries.get_mut(&self.id)
        {
            entry.since.get_or_insert_with(Instant::now);
        }
    }
}

impl Held {
    /// The next handle is opened by file ID, wherever the file is by now.
    pub(super) fn anywhere(&self) {
        self.revise(|entry| entry.anywhere = true);
    }

    pub(super) fn at(&self, path: &Path) {
        self.revise(|entry| {
            entry.path = path.to_owned();
            entry.anywhere = false;
        });
    }

    fn revise(&self, change: impl FnOnce(&mut Entry)) {
        if let Some(shared) = self.shared.upgrade()
            && let Some(entry) = shared.board().entries.get_mut(&self.id)
        {
            change(entry);
        }
    }

    /// Wait until every other holder of `path` has let go of it.
    pub(super) fn alone(&self, path: &Path, limit: Duration) -> bool {
        self.shared
            .upgrade()
            .is_some_and(|shared| pending(&shared, path, limit, Some(self.id)).is_some())
    }
}

fn below(path: &Path, folder: &Path) -> bool {
    let key = |path: &Path| PathBuf::from(display_path(path).to_lowercase());
    key(path).starts_with(key(folder))
}

/// The locked board once nothing but `own` holds anything at or below `folder`.
fn pending<'a>(
    shared: &'a Arc<Shared>,
    folder: &Path,
    limit: Duration,
    own: Option<u64>,
) -> Option<MutexGuard<'a, Board>> {
    shared.dispatch();
    let deadline = Instant::now() + limit;
    let mut board = shared.board();
    loop {
        if !board
            .entries
            .iter()
            .any(|(id, entry)| Some(*id) != own && entry.blocks(folder))
        {
            return Some(board);
        }
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())?;
        board = shared
            .released
            .wait_timeout(board, left)
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .0;
    }
}

impl Releases {
    pub(super) fn hold(&self, path: &Path) -> (Held, Closer) {
        let id = self.0.board().enter(path, None);
        let shared = Arc::downgrade(&self.0);
        (
            Held {
                shared: shared.clone(),
                id,
            },
            Closer { shared, id },
        )
    }

    /// A ticket for a passing look at `path`. It counts from now on, whatever
    /// the look opens and however long it takes. None while the folder moves.
    pub(super) fn check(&self, path: &Path) -> Option<Held> {
        let mut board = self.0.board();
        if board.moving.values().any(|folder| below(path, folder)) {
            return None;
        }
        Some(Held {
            id: board.enter(path, Some(Instant::now())),
            shared: Arc::downgrade(&self.0),
        })
    }

    /// Run `close` on a worker: a device that stopped replying must not delay
    /// the caller, nor the release of files elsewhere.
    pub(super) fn close(&self, path: &Path, close: impl FnOnce() + Send + 'static) {
        let (held, closer) = self.hold(path);
        closer.begin();
        self.finish(held, close);
    }

    /// Like [`Self::close`], for handles that already have a ticket.
    pub(super) fn finish(&self, held: Held, close: impl FnOnce() + Send + 'static) {
        lock(&self.0.queue).jobs.push_back(Job {
            close: Box::new(close),
            held,
        });
        self.0.dispatch();
    }

    /// Whether nothing at or below `folder` is still closing within `limit`.
    #[cfg(test)]
    pub(super) fn wait(&self, folder: &Path, limit: Duration) -> bool {
        pending(&self.0, folder, limit, None).is_some()
    }

    /// Wait until nothing at or below `folder` is still closing, then keep new
    /// checks out of it. Blocks, so never on the UI thread.
    fn claim(&self, folder: &Path, limit: Duration) -> Option<Moving> {
        let mut board = pending(&self.0, folder, limit, None)?;
        let id = board.id();
        board.moving.insert(id, folder.to_owned());
        Some(Moving {
            shared: Arc::downgrade(&self.0),
            id,
        })
    }

    /// What has not been released within `limit`, or has no thread to release
    /// it (true). Each is named once.
    fn overdue(&self, limit: Duration) -> Vec<(PathBuf, bool)> {
        self.0
            .board()
            .entries
            .values_mut()
            .filter(|entry| {
                !entry.reported
                    && (entry.stalled || entry.since.is_some_and(|at| at.elapsed() >= limit))
            })
            .map(|entry| {
                entry.reported = true;
                (entry.path.clone(), entry.stalled)
            })
            .collect()
    }
}

/// Run `work` on a thread and give up waiting, not the work, after `limit`.
/// None also means that `work` did not finish. Its late answer is dropped on
/// that thread, with any ticket in it, and never reaches the caller.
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
        self.releases.0.dispatch();
        for (path, stalled) in self.releases.overdue(LIMIT) {
            log::warn!("a closed file or folder is still held, without a thread: {stalled}");
            self.notice.set(crate::i18n::format(
                if stalled {
                    "release.stalled"
                } else {
                    "release.late"
                },
                &[("path", &display_path(&path))],
            ));
        }
    }

    /// Wait until closed tabs let go of everything below `folder`, and keep
    /// them from reopening there until the answer is dropped.
    pub(super) async fn await_release(&self, folder: &Path) -> Result<Moving, String> {
        let (releases, target) = (self.releases.clone(), folder.to_owned());
        // The extra second only covers a worker that never started.
        bounded(LIMIT + Duration::from_secs(1), move || {
            releases.claim(&target, LIMIT)
        })
        .await
        .flatten()
        .ok_or_else(|| crate::i18n::format("release.late", &[("path", &display_path(folder))]))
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
        // The report follows the work by a moment.
        assert!(releases.wait(Path::new(r"C:\别处"), Duration::from_secs(10)));
        // It is named once, however often the check runs.
        assert!(releases.overdue(Duration::from_secs(60)).is_empty());
        assert_eq!(
            releases.overdue(Duration::ZERO),
            [(folder.join("一.md"), false)]
        );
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

    #[test]
    fn a_release_without_a_thread_keeps_its_ticket_and_runs_later() {
        let releases = Releases::default();
        let folder = Path::new(r"C:\稿件");
        let closed = Arc::new(AtomicBool::new(false));
        releases.0.refuse_threads.store(true, Ordering::Relaxed);
        releases.close(&folder.join("一.md"), {
            let closed = closed.clone();
            move || closed.store(true, Ordering::Release)
        });
        assert!(!releases.wait(folder, Duration::from_millis(30)));
        assert!(releases.claim(folder, Duration::ZERO).is_none());
        assert!(!closed.load(Ordering::Acquire));
        // Named at once, as what it is, and only once.
        let minute = Duration::from_secs(60);
        assert_eq!(releases.overdue(minute), [(folder.join("一.md"), true)]);
        assert!(releases.overdue(minute).is_empty());
        releases.0.refuse_threads.store(false, Ordering::Relaxed);
        releases.0.dispatch();
        assert!(releases.wait(folder, Duration::from_secs(10)));
        assert!(closed.load(Ordering::Acquire));
    }

    #[test]
    fn stuck_devices_use_a_bounded_number_of_threads() {
        let releases = Releases::default();
        let gates: Vec<_> = (0..WORKERS + 8)
            .map(|n| {
                let (free, blocked) = mpsc::channel::<()>();
                releases.close(&Path::new(r"C:\稿件").join(n.to_string()), move || {
                    let _ = blocked.recv();
                });
                free
            })
            .collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        while lock(&releases.0.queue).jobs.len() > 8 {
            assert!(Instant::now() < deadline, "every worker takes one job");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(lock(&releases.0.queue).workers, WORKERS);
        drop(gates);
        assert!(releases.wait(Path::new(r"C:\稿件"), Duration::from_secs(10)));
    }

    #[test]
    fn a_check_given_up_on_counts_until_it_ends_and_never_answers() {
        let releases = Releases::default();
        let (folder, file) = (Path::new(r"C:\稿件"), Path::new(r"C:\稿件\一.md"));
        let held = releases.check(file).unwrap();
        // It does not wait for itself.
        assert!(held.alone(file, Duration::ZERO));
        let (free, blocked) = mpsc::channel::<()>();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let answer = runtime.block_on(bounded(Duration::from_millis(30), move || {
            let _ = blocked.recv();
            held
        }));
        assert!(answer.is_none());
        assert!(!releases.wait(folder, Duration::from_millis(30)));
        assert!(releases.claim(folder, Duration::ZERO).is_none());
        // The next check of the same file sees that the last one is not over.
        let next = releases.check(file).unwrap();
        assert!(!next.alone(file, Duration::ZERO));
        drop(next);
        free.send(()).unwrap();
        assert!(releases.wait(folder, Duration::from_secs(10)));
    }

    #[test]
    fn a_check_and_a_folder_move_exclude_each_other() {
        let releases = Releases::default();
        let (folder, file) = (Path::new(r"C:\稿件"), Path::new(r"C:\稿件\一.md"));
        let moving = releases.claim(folder, Duration::ZERO).unwrap();
        assert!(releases.check(file).is_none());
        assert!(releases.check(Path::new(r"C:\别处\一.md")).is_some());
        drop(moving);
        let held = releases.check(file).unwrap();
        assert!(releases.claim(folder, Duration::ZERO).is_none());
        // While it follows a file ID, the file may be in any folder.
        held.anywhere();
        let other = Path::new(r"D:\新位置");
        assert!(!releases.wait(other, Duration::ZERO));
        held.at(&other.join("一.md"));
        assert!(!releases.wait(other, Duration::ZERO));
        assert!(releases.claim(folder, Duration::ZERO).is_some());
        drop(held);
        assert!(releases.wait(other, Duration::ZERO));
    }
}
