//! Handles of closed tabs and folders, let go away from the UI thread.
//!
//! Windows refuses to rename a folder while anything below it is open, so a
//! closed tab must not keep its file. Closing can still wait for a read already
//! in the kernel, and a network drive puts no limit on that. The UI therefore
//! revokes the reader, hands the handles over and returns. Whoever needs the
//! folder free waits here for the report, with a limit.
use super::*;
use file_location::Volume;
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Component, Prefix},
    sync::{Condvar, Mutex, MutexGuard, Weak, mpsc},
    time::{Duration, Instant},
};

/// How long an action waits for a release, and how long one may take before
/// the user hears about it. The release itself is never abandoned.
pub(super) const LIMIT: Duration = Duration::from_secs(2);

/// Closing threads at a time. No number of tabs or devices can add more.
const WORKERS: usize = 16;
/// How many of them one device may keep. A share that stopped replying never
/// gives them back, so it must not get enough to stop the files elsewhere.
const PER_DEVICE: usize = 4;
/// Threads that only serve a device which has none yet.
const RESERVED: usize = 4;

struct Entry {
    path: PathBuf,
    // The holder follows a file ID on this volume and does not know yet which
    // folder that leads to.
    following: Option<Volume>,
    // None while the holder still needs its handle.
    since: Option<Instant>,
    // Windows refused the thread that should close it.
    stalled: bool,
    // An open tab is being compared with its file. A slow disk is no news then.
    quiet: bool,
    reported: bool,
}

impl Entry {
    /// Whether it still holds something at or below `folder`, as far as known.
    fn holds(&self, folder: &Path) -> bool {
        self.since.is_some() && below(&self.path, folder)
    }

    /// Whether it stands in the way of moving `folder`. A file ID leads to one
    /// volume, so following it concerns no folder on any other.
    fn blocks_move(&self, folder: &Path, volume: Volume) -> bool {
        self.holds(folder) || self.since.is_some() && self.following == Some(volume)
    }
}

/// A folder that this window is moving or deleting.
struct Leaving {
    folder: PathBuf,
    volume: Volume,
}

#[derive(Default)]
struct Board {
    next: u64,
    entries: BTreeMap<u64, Entry>,
    moving: BTreeMap<u64, Leaving>,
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
            following: None,
            since,
            stalled: false,
            quiet: false,
            reported: false,
        };
        self.entries.insert(id, entry);
        id
    }

    /// The folders that anybody but the holder of the claim `own` is moving.
    fn moved_by_others(&self, own: Option<u64>) -> impl Iterator<Item = &Leaving> {
        self.moving
            .iter()
            .filter_map(move |(id, one)| (Some(*id) != own).then_some(one))
    }

    fn in_a_moving_folder(&self, path: &Path, own: Option<u64>) -> bool {
        self.moved_by_others(own)
            .any(|one| below(path, &one.folder))
    }
}

/// A release that has not started. It keeps its ticket: only running `close`
/// lets go of the handles, so only then may the ticket report it.
struct Job {
    close: Box<dyn FnOnce() + Send>,
    held: Held,
}

/// The releases of one device.
struct Lane {
    device: String,
    jobs: VecDeque<Job>,
    running: usize,
}

/// Devices take turns, each with a limited number of threads.
#[derive(Default)]
struct Queue {
    lanes: VecDeque<Lane>,
    // Threads, including those that have not taken a job yet.
    workers: usize,
}

impl Queue {
    fn push(&mut self, device: String, job: Job) {
        let at = self.lanes.iter().position(|lane| lane.device == device);
        let at = at.unwrap_or_else(|| {
            self.lanes.push_back(Lane {
                device,
                jobs: VecDeque::new(),
                running: 0,
            });
            self.lanes.len() - 1
        });
        self.lanes[at].jobs.push_back(job);
    }

    fn running(&self) -> usize {
        self.lanes.iter().map(|lane| lane.running).sum()
    }

    /// The next job and its device. A device without a thread comes first.
    fn take(&mut self) -> Option<(String, Job)> {
        let shared = self.running() < WORKERS - RESERVED;
        let waits = |lane: &Lane| !lane.jobs.is_empty();
        let at = self
            .lanes
            .iter()
            .position(|lane| waits(lane) && lane.running == 0)
            .or_else(|| {
                self.lanes
                    .iter()
                    .position(|lane| waits(lane) && shared && lane.running < PER_DEVICE)
            })?;
        let mut lane = self.lanes.remove(at)?;
        let job = lane.jobs.pop_front()?;
        lane.running += 1;
        let device = lane.device.clone();
        self.lanes.push_back(lane);
        Some((device, job))
    }

    fn finished(&mut self, device: &str) {
        if let Some(lane) = self.lanes.iter_mut().find(|lane| lane.device == device) {
            lane.running -= 1;
        }
        self.lanes
            .retain(|lane| lane.running > 0 || !lane.jobs.is_empty());
    }

    /// Whether another thread would find a job. Threads that have started but
    /// not taken one yet will take theirs first.
    fn needs_worker(&self) -> bool {
        let running = self.running();
        let first = |lane: &Lane| usize::from(lane.running == 0 && !lane.jobs.is_empty());
        let firsts: usize = self.lanes.iter().map(first).sum();
        let more: usize = self
            .lanes
            .iter()
            .map(|lane| {
                let first = first(lane);
                (lane.jobs.len() - first).min(PER_DEVICE - lane.running - first)
            })
            .sum();
        let more = more.min((WORKERS - RESERVED).saturating_sub(running + firsts));
        self.workers < WORKERS && firsts + more > self.workers - running
    }
}

/// What stops answering together: a drive, or a server with all its shares.
/// Read from the name alone, since asking the device is what must not happen.
fn device(path: &Path) -> String {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return String::new();
    };
    match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
            char::from(drive.to_ascii_uppercase()).into()
        }
        Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => {
            format!(r"\\{}", server.to_string_lossy().to_lowercase())
        }
        _ => prefix.as_os_str().to_string_lossy().to_lowercase(),
    }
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
                let mut served: Option<String> = None;
                loop {
                    let (device, Job { close, held }) = {
                        let mut queue = lock(&shared.queue);
                        if let Some(device) = served.take() {
                            queue.finished(&device);
                        }
                        let Some(next) = queue.take() else {
                            queue.workers -= 1;
                            return;
                        };
                        next
                    };
                    close();
                    drop(held);
                    served = Some(device);
                }
            })
            .map(drop)
    }

    /// Give the queue the workers it can use. Without one the jobs stay queued,
    /// with their tickets, until the next release or the regular check tries
    /// again.
    fn dispatch(self: &Arc<Self>) {
        let error = loop {
            {
                let mut queue = lock(&self.queue);
                if !queue.needs_worker() {
                    return;
                }
                queue.workers += 1;
            }
            if let Err(error) = self.start_worker() {
                break error;
            }
        };
        log::warn!("file release has no thread yet: {error}");
        let waiting: Vec<_> = {
            let mut queue = lock(&self.queue);
            queue.workers -= 1;
            // A worker that comes back will get to them. If all of them wait
            // for dead devices, these are reported as late instead.
            if queue.workers > 0 {
                return;
            }
            queue
                .lanes
                .iter()
                .flat_map(|lane| &lane.jobs)
                .map(|job| job.held.id)
                .collect()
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
    // The claim it was taken out under, which does not refuse it any place.
    claim: Option<u64>,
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

impl Moving {
    /// A ticket for a look that the mover itself takes before it moves the
    /// folder. This claim lets it in. A later one waits for it, so a look that
    /// got stuck still counts after this claim was given up.
    pub(super) fn check(&self, path: &Path) -> Option<Held> {
        check(&self.shared.upgrade()?, path, Some(self.id))
    }
}

impl Held {
    /// The next handle is opened by file ID, in whatever folder of `volume` the
    /// file is by now. False while this window moves any folder there: nothing
    /// may open then, and the ticket stays as it was.
    pub(super) fn follow(&self, volume: Volume) -> bool {
        self.revise(
            |board| {
                board
                    .moved_by_others(self.claim)
                    .all(|one| one.volume != volume)
            },
            |entry| entry.following = Some(volume),
        )
    }

    /// The handles are at `path` from now on. False if that is inside a folder
    /// being moved: the caller lets go of what it has and opens nothing there.
    pub(super) fn settle(&self, path: &Path) -> bool {
        self.revise(
            |board| !board.in_a_moving_folder(path, self.claim),
            |entry| {
                entry.path = path.to_owned();
                entry.following = None;
            },
        )
    }

    /// Asking and changing are one step, so no folder starts to move between.
    fn revise(&self, free: impl FnOnce(&Board) -> bool, change: impl FnOnce(&mut Entry)) -> bool {
        let Some(shared) = self.shared.upgrade() else {
            return false;
        };
        {
            let mut board = shared.board();
            if !free(&board) {
                return false;
            }
            let Some(entry) = board.entries.get_mut(&self.id) else {
                return false;
            };
            change(entry);
        }
        // Whoever waits for the place it has left can go on.
        shared.released.notify_all();
        true
    }

    /// Nobody needs the handles any more. From now on a delay is reported.
    pub(super) fn closing(&self) {
        if let Some(shared) = self.shared.upgrade()
            && let Some(entry) = shared.board().entries.get_mut(&self.id)
        {
            entry.quiet = false;
            entry.since = Some(Instant::now());
        }
    }

    /// Wait until every other holder of `path` has let go of it. Somebody who
    /// follows another file is no reason to doubt this one.
    pub(super) fn alone(&self, path: &Path, limit: Duration) -> bool {
        self.shared.upgrade().is_some_and(|shared| {
            pending(&shared, limit, |id, entry| {
                id != self.id && entry.holds(path)
            })
            .is_some()
        })
    }
}

fn below(path: &Path, folder: &Path) -> bool {
    let key = |path: &Path| PathBuf::from(display_path(path).to_lowercase());
    key(path).starts_with(key(folder))
}

fn check(shared: &Arc<Shared>, path: &Path, claim: Option<u64>) -> Option<Held> {
    let mut board = shared.board();
    if board.in_a_moving_folder(path, claim) {
        return None;
    }
    Some(Held {
        id: board.enter(path, Some(Instant::now())),
        shared: Arc::downgrade(shared),
        claim,
    })
}

/// The locked board once no entry `blocks` any more.
fn pending(
    shared: &Arc<Shared>,
    limit: Duration,
    blocks: impl Fn(u64, &Entry) -> bool,
) -> Option<MutexGuard<'_, Board>> {
    shared.dispatch();
    let deadline = Instant::now() + limit;
    let mut board = shared.board();
    loop {
        if !board.entries.iter().any(|(id, entry)| blocks(*id, entry)) {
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
                claim: None,
            },
            Closer { shared, id },
        )
    }

    /// A ticket for a passing look at `path`. It counts from now on, whatever
    /// the look opens and however long it takes. None while the folder moves.
    pub(super) fn check(&self, path: &Path) -> Option<Held> {
        check(&self.0, path, None)
    }

    /// Like [`Self::check`], for the regular look at the file of an open tab.
    pub(super) fn compare(&self, path: &Path) -> Option<Held> {
        let held = self.check(path)?;
        if let Some(entry) = self.0.board().entries.get_mut(&held.id) {
            entry.quiet = true;
        }
        Some(held)
    }

    /// Whether the device of `path` keeps as many tickets past `limit` as it
    /// may have closing threads. One more question would only wait with them.
    pub(super) fn stuck(&self, path: &Path, limit: Duration) -> bool {
        let device = self::device(path);
        self.0
            .board()
            .entries
            .values()
            .filter(|entry| entry.since.is_some_and(|at| at.elapsed() >= limit))
            .filter(|entry| self::device(&entry.path) == device)
            .count()
            >= PER_DEVICE
    }

    /// Run `close` on a worker: a device that stopped replying must not delay
    /// the caller, nor the release of files on other devices.
    pub(super) fn close(&self, path: &Path, close: impl FnOnce() + Send + 'static) {
        let (held, closer) = self.hold(path);
        closer.begin();
        self.finish(held, close);
    }

    /// Like [`Self::close`], for handles that already have a ticket.
    pub(super) fn finish(&self, held: Held, close: impl FnOnce() + Send + 'static) {
        let path = self
            .0
            .board()
            .entries
            .get(&held.id)
            .map(|entry| device(&entry.path));
        let job = Job {
            close: Box::new(close),
            held,
        };
        lock(&self.0.queue).push(path.unwrap_or_default(), job);
        self.0.dispatch();
    }

    /// Whether nothing at or below `folder` is still closing within `limit`.
    #[cfg(test)]
    pub(super) fn wait(&self, folder: &Path, limit: Duration) -> bool {
        pending(&self.0, limit, |_, entry| entry.holds(folder)).is_some()
    }

    /// Why [`Self::wait`] answers as it does, without naming any path: whether
    /// there is a ticket, one that counts, and one at or below `folder`.
    #[cfg(test)]
    pub(super) fn tickets(&self, folder: &Path) -> [bool; 3] {
        let board = self.0.board();
        let any = |is: &dyn Fn(&Entry) -> bool| board.entries.values().any(is);
        [
            any(&|_| true),
            any(&|entry| entry.since.is_some()),
            any(&|entry| below(&entry.path, folder)),
        ]
    }

    /// Wait until nothing at or below `folder` is still closing and no check
    /// may yet be led there, then keep checks out of it. Blocks, so never on
    /// the UI thread.
    pub(super) fn claim(&self, folder: &Path, volume: Volume, limit: Duration) -> Option<Moving> {
        let mut board = pending(&self.0, limit, |_, entry| entry.blocks_move(folder, volume))?;
        let id = board.id();
        let leaving = Leaving {
            folder: folder.to_owned(),
            volume,
        };
        board.moving.insert(id, leaving);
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
                !(entry.reported || entry.quiet)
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
///
/// `stop` is set at the limit itself, not when the caller gets to run again, so
/// work that looks at it between two steps does not begin another.
pub(super) async fn bounded<R: Send + 'static>(
    limit: Duration,
    stop: Arc<AtomicBool>,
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
    let late = stop.clone();
    if !start(
        "texzi-file-check",
        Box::new(move || {
            let _ = answer.send(work());
        }),
    ) || !start(
        "texzi-file-check-limit",
        Box::new(move || {
            let answer = answered.recv_timeout(limit).ok();
            if answer.is_none() {
                late.store(true, Ordering::Release);
            }
            let _ = tell.send(answer);
        }),
    ) {
        stop.store(true, Ordering::Release);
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
    pub(super) async fn await_release(
        &self,
        folder: &Path,
        volume: Volume,
    ) -> Result<Moving, String> {
        let (releases, target) = (self.releases.clone(), folder.to_owned());
        // The extra second only covers a worker that never started.
        bounded(LIMIT + Duration::from_secs(1), Arc::default(), move || {
            releases.claim(&target, volume, LIMIT)
        })
        .await
        .flatten()
        .ok_or_else(|| crate::i18n::format("release.late", &[("path", &display_path(folder))]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Volume = Volume::Wide(1);
    const ELSEWHERE: Volume = Volume::Wide(2);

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
        assert!(releases.claim(folder, HERE, Duration::ZERO).is_none());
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
    fn folders_compare_by_their_real_names_in_any_case_and_prefix() {
        let releases = Releases::default();
        let held = |at: &str, folder: &str| {
            let ticket = releases.check(Path::new(at)).unwrap();
            let held = !releases.wait(Path::new(folder), Duration::ZERO);
            drop(ticket);
            held
        };
        for (at, folder) in [
            (
                r"\\?\C:\Users\RunnerAdmin\稿件\一.md",
                r"c:\users\runneradmin",
            ),
            (r"C:\稿件\一.md", r"\\?\C:\稿件"),
            (r"\\?\UNC\Nas\稿件\一.md", r"\\nas\稿件"),
            (r"\\nas\稿件\一.md", r"\\?\UNC\NAS\稿件"),
        ] {
            assert!(held(at, folder), "{at} is in {folder}");
        }
        for (at, folder) in [
            // Other volumes, and a name that only begins the same.
            (r"D:\稿件\一.md", r"C:\稿件"),
            (r"\\nas\稿件\一.md", r"\\nas\图片"),
            (r"\\nas\稿件\一.md", r"\\别的\稿件"),
            (r"C:\稿件二\一.md", r"C:\稿件"),
            // Nothing in a short name tells this. Tickets are taken out for the
            // real name, see `FileLocation::place` and `approach`.
            (r"C:\Users\RUNNER~1\一.md", r"C:\Users\runneradmin"),
        ] {
            assert!(!held(at, folder), "{at} is not known to be in {folder}");
        }
    }

    #[test]
    fn a_slow_comparison_is_news_only_after_its_tab_closed() {
        let releases = Releases::default();
        let (folder, file) = (Path::new(r"C:\稿件"), Path::new(r"C:\稿件\一.md"));
        let held = releases.compare(file).unwrap();
        assert!(!releases.wait(folder, Duration::ZERO));
        assert!(releases.claim(folder, HERE, Duration::ZERO).is_none());
        assert!(releases.overdue(Duration::ZERO).is_empty());
        held.closing();
        assert_eq!(releases.overdue(Duration::ZERO), [(file.to_owned(), false)]);
        drop(held);
        let moving = releases.claim(folder, HERE, Duration::ZERO).unwrap();
        assert!(releases.compare(file).is_none());
        drop(moving);
    }

    /// `count` releases below `root` that wait until the answer is dropped.
    fn stuck(releases: &Releases, root: &str, count: usize) -> Vec<mpsc::Sender<()>> {
        (0..count)
            .map(|n| {
                let (free, blocked) = mpsc::channel::<()>();
                releases.close(&Path::new(root).join(n.to_string()), move || {
                    let _ = blocked.recv();
                });
                free
            })
            .collect()
    }

    fn settled(releases: &Releases, running: usize) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            {
                let queue = lock(&releases.0.queue);
                assert!(queue.workers <= WORKERS);
                if queue.running() == running && queue.workers == running {
                    return;
                }
            }
            assert!(Instant::now() < deadline, "workers take what they may");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_dead_share_never_keeps_other_devices_from_releasing() {
        let releases = Releases::default();
        // Two shares of one server, under both spellings, are one device.
        let mut dead = stuck(&releases, r"\\?\UNC\Nas\稿件", WORKERS);
        dead.extend(stuck(&releases, r"\\nas\图片", WORKERS));
        settled(&releases, PER_DEVICE);
        let local = Path::new(r"C:\稿件");
        for n in 0..WORKERS * 2 {
            releases.close(&local.join(n.to_string()), || ());
        }
        assert!(releases.wait(local, Duration::from_secs(10)));
        assert!(!releases.wait(Path::new(r"\\nas\图片"), Duration::ZERO));
        // The rest of the share follows, in turn, once it replies again.
        drop(dead);
        assert!(releases.wait(Path::new(r"\\nas\稿件"), Duration::from_secs(10)));
        assert!(releases.wait(Path::new(r"\\nas\图片"), Duration::from_secs(10)));
        settled(&releases, 0);
        assert!(lock(&releases.0.queue).lanes.is_empty());
    }

    #[test]
    fn several_dead_devices_leave_threads_for_the_next_one() {
        let releases = Releases::default();
        let dead: Vec<_> = ["X:", "Y:", "Z:"]
            .iter()
            .flat_map(|drive| stuck(&releases, &format!(r"{drive}\稿件"), WORKERS))
            .collect();
        settled(&releases, WORKERS - RESERVED);
        let local = Path::new(r"C:\稿件");
        for n in 0..WORKERS {
            releases.close(&local.join(n.to_string()), || ());
        }
        assert!(releases.wait(local, Duration::from_secs(10)));
        settled(&releases, WORKERS - RESERVED);
        // More devices than threads: the total still holds.
        let more: Vec<_> = ('M'..='T')
            .flat_map(|drive| stuck(&releases, &format!(r"{drive}:\稿件"), 2))
            .collect();
        settled(&releases, WORKERS);
        drop((dead, more));
        settled(&releases, 0);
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
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, told) = mpsc::channel();
        let waiting = bounded(Duration::from_millis(30), stop.clone(), move || {
            // Set by the limit, while the caller is not running at all.
            let deadline = Instant::now() + Duration::from_secs(10);
            while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            seen.send(stop.load(Ordering::Acquire)).unwrap();
            let _ = blocked.recv();
            held
        });
        let answer = runtime.block_on(async {
            let mut waiting = std::pin::pin!(waiting);
            // Start it, then keep this thread busy past the limit.
            std::future::poll_fn(|cx| {
                assert!(waiting.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            assert!(told.recv_timeout(Duration::from_secs(10)).unwrap());
            waiting.await
        });
        assert!(answer.is_none());
        assert!(!releases.wait(folder, Duration::from_millis(30)));
        assert!(releases.claim(folder, HERE, Duration::ZERO).is_none());
        // The next check of the same file sees that the last one is not over.
        let next = releases.check(file).unwrap();
        assert!(!next.alone(file, Duration::ZERO));
        drop(next);
        free.send(()).unwrap();
        assert!(releases.wait(folder, Duration::from_secs(10)));
    }

    #[test]
    fn a_look_by_the_mover_outlives_its_claim() {
        let releases = Releases::default();
        let (folder, file) = (Path::new(r"C:\稿件"), Path::new(r"C:\稿件\一.md"));
        let now = Duration::ZERO;
        let moving = releases.claim(folder, HERE, now).unwrap();
        let other = releases.claim(Path::new(r"C:\别处"), HERE, now).unwrap();
        let own = moving.check(file).unwrap();
        // Its own claim lets it in. Any other one keeps it out as usual.
        assert!(own.settle(&folder.join("二.md")));
        assert!(!own.settle(Path::new(r"C:\别处\一.md")) && !own.follow(HERE));
        assert!(moving.check(Path::new(r"C:\别处\一.md")).is_none());
        drop(other);
        assert!(own.follow(HERE) && own.settle(file));
        drop(moving);
        assert!(releases.claim(folder, HERE, now).is_none());
        drop(own);
        assert!(releases.claim(folder, HERE, now).is_some());
    }

    #[test]
    fn a_device_that_never_answers_gets_no_more_looks() {
        let releases = Releases::default();
        let share = |n: usize| PathBuf::from(format!(r"\\server\{n}\一.md"));
        let mut held: Vec<_> = (1..PER_DEVICE)
            .map(|n| releases.check(&share(n)).unwrap())
            .collect();
        assert!(!releases.stuck(&share(9), Duration::ZERO));
        held.push(releases.check(&share(0)).unwrap());
        assert!(releases.stuck(&share(9), Duration::ZERO));
        // Neither recent looks nor other devices count.
        assert!(!releases.stuck(&share(9), Duration::from_secs(60)));
        assert!(!releases.stuck(Path::new(r"C:\一.md"), Duration::ZERO));
        held.pop();
        assert!(!releases.stuck(&share(9), Duration::ZERO));
    }

    #[test]
    fn a_check_and_a_folder_move_exclude_each_other() {
        let releases = Releases::default();
        let (folder, file) = (Path::new(r"C:\稿件"), Path::new(r"C:\稿件\一.md"));
        let now = Duration::ZERO;
        let moving = releases.claim(folder, HERE, now).unwrap();
        assert!(releases.check(file).is_none());
        assert!(releases.check(Path::new(r"C:\别处\一.md")).is_some());
        drop(moving);
        let held = releases.check(file).unwrap();
        assert!(releases.claim(folder, HERE, now).is_none());
        // While it follows a file ID, the file may be in any folder there.
        assert!(held.follow(HERE));
        let other = Path::new(r"C:\新位置");
        assert!(releases.claim(other, HERE, now).is_none());
        assert!(held.settle(&other.join("一.md")));
        assert!(releases.claim(other, HERE, now).is_none());
        assert!(releases.claim(folder, HERE, now).is_some());
        drop(held);
        assert!(releases.claim(other, HERE, now).is_some());
    }

    #[test]
    fn a_check_cannot_follow_a_file_into_a_folder_that_already_moves() {
        let releases = Releases::default();
        let (old, new) = (Path::new(r"C:\甲\一.md"), Path::new(r"C:\乙"));
        let now = Duration::ZERO;
        let held = releases.check(old).unwrap();
        // The move came first and knows nothing of the file it contains.
        let moving = releases.claim(new, HERE, now).unwrap();
        assert!(!held.follow(HERE));
        assert!(!held.settle(&new.join("一.md")));
        // A refusal changes nothing: the ticket still covers the old place.
        assert!(releases.claim(Path::new(r"C:\甲"), HERE, now).is_none());
        drop(moving);
        assert!(held.follow(HERE));
        // A waiting move goes on as soon as the search ends somewhere else.
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| releases.claim(new, HERE, Duration::from_secs(10)));
            std::thread::sleep(Duration::from_millis(30));
            assert!(held.settle(Path::new(r"C:\丙\一.md")));
            assert!(waiting.join().unwrap().is_some());
        });
    }

    #[test]
    fn a_stuck_search_concerns_only_folder_moves_on_its_volume() {
        let releases = Releases::default();
        let held = releases.check(Path::new(r"\\nas\稿件\一.md")).unwrap();
        assert!(held.follow(ELSEWHERE));
        let now = Duration::ZERO;
        let local = Path::new(r"C:\稿件\二.md");
        // Another file, on this volume or that one, is recognized as usual.
        for file in [local, Path::new(r"\\nas\稿件\二.md")] {
            assert!(releases.check(file).unwrap().alone(file, now));
        }
        // The same file is not.
        let same = releases.check(Path::new(r"\\nas\稿件\一.md")).unwrap();
        assert!(!same.alone(Path::new(r"\\nas\稿件\一.md"), now));
        drop(same);
        // Folders elsewhere move, and other searches there go on meanwhile.
        let moving = releases.claim(Path::new(r"C:\稿件"), HERE, now).unwrap();
        assert!(
            releases
                .claim(Path::new(r"\\nas\图片"), ELSEWHERE, now)
                .is_none()
        );
        let next = releases.check(Path::new(r"\\nas\稿件\三.md")).unwrap();
        assert!(next.follow(ELSEWHERE));
        assert!(!next.follow(HERE));
        drop(moving);
        assert!(next.follow(HERE));
    }
}
