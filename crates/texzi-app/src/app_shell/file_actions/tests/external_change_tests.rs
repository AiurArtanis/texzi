//! The regular comparison of open tabs with their files, beside folder moves.
//! A disk that stops answering must cost nobody else a folder.
use super::*;
use crate::app_shell::reopen_tab::Stage;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Comparisons that stop where a test wants them to. Dropping this, also in a
/// test that fails, lets every worker go on.
struct Stops {
    reached: Receiver<()>,
    go: Option<Sender<()>>,
    // Each look at a file, and whether it was opened for that.
    looks: Arc<std::sync::Mutex<Vec<(PathBuf, bool)>>>,
}

impl Stops {
    fn looks(&self, path: &Path) -> Vec<bool> {
        let looks = self.looks.lock().unwrap();
        let at = looks.iter().filter(|(at, _)| at == path);
        at.map(|(_, opened)| *opened).collect()
    }
}

impl Bench {
    /// `稿件` with two tabs, and `慢盘` with a third one on a disk that a test
    /// can stop. Comparisons follow the order of the tabs.
    fn with_slow_disk(name: &str, slow_first: bool) -> (Self, Rc<Document>, PathBuf) {
        let mut bench = Self::new(name);
        let folder = bench.root.join("慢盘");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("慢.txt");
        fs::write(&path, "正文").unwrap();
        let slow = bench.act({
            let path = path.clone();
            move |shell| {
                let source = NativeView::open_file(&path).unwrap();
                let doc = shell.add_with_mode(source, Some(path), Some(false));
                if slow_first {
                    shell.docs.update(|docs| docs.rotate_right(1));
                }
                doc
            }
        });
        (bench, slow, path)
    }

    /// `acts` runs on the worker. Where it answers true, the worker waits.
    fn stops(&mut self, acts: impl Fn(&Path, Stage) -> bool + Send + Sync + 'static) -> Stops {
        let (told, reached) = channel();
        let (go, wait) = channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        let looks: Arc<std::sync::Mutex<Vec<(PathBuf, bool)>>> = Arc::default();
        let log = looks.clone();
        self.act(move |shell| {
            shell
                .read_probe
                .replace(Some(Arc::new(move |path: &Path, stage| {
                    let opened = stage == Stage::After;
                    log.lock().unwrap().push((path.to_owned(), opened));
                    if acts(path, stage) {
                        let _ = told.send(());
                        let _ = wait.lock().unwrap().recv();
                    }
                })));
        });
        Stops {
            reached,
            go: Some(go),
            looks,
        }
    }

    fn start_poll(&mut self) {
        self.act(|shell| {
            shell.modal.set(false);
            shell.poll_external_changes();
            assert!(shell.polling_contents.get());
        });
    }

    fn end_poll(&mut self) {
        self.until(|shell| !shell.polling_contents.get());
        assert!(self.shell.disk_reads.borrow().is_empty());
    }

    fn poll(&mut self) {
        self.start_poll();
        self.end_poll();
    }

    fn reach(&mut self, stops: &Stops) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while stops.reached.try_recv().is_err() {
            assert!(Instant::now() < deadline, "no comparison got there");
            settle_layout(&mut self.core, |_| {});
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    fn text(&mut self, id: u64) -> String {
        self.act(move |shell| {
            let doc = shell
                .docs
                .with(|docs| docs.iter().find(|doc| doc.id == id).cloned());
            doc.unwrap().source.text().unwrap()
        })
    }

    fn type_into(&mut self, doc: &Rc<Document>) {
        use nsh_base::editor::{ExternalEditKind, ExternalSelections};
        let doc = doc.clone();
        self.act(move |_| {
            let now = doc.source.snapshot().unwrap();
            doc.source
                .edit(
                    now.revision,
                    now.view_epoch,
                    vec![(0..0, "X".into())],
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(1, 1)],
                    },
                    ExternalEditKind::Typing,
                )
                .unwrap();
        });
    }

    fn volume(&self, doc: &Document) -> file_location::Volume {
        let locations = self.shell.tracked_file_locations.borrow();
        locations[&doc.id].pinned.identity().volume()
    }

    /// The command renames the folder of the two tabs at the first attempt.
    fn assert_moves(&mut self) {
        let folder = self.folder.clone();
        assert!(!self.held(&folder), "nothing there is being read");
        self.rename(folder.clone(), "新稿件");
        let moved = folder.with_file_name("新稿件");
        assert!(moved.exists() && !folder.exists());
        let doc = self.docs[0].clone();
        let expected = moved.join("一.txt");
        assert_eq!(self.act(move |_| doc.path.get()), Some(expected));
        self.folder = moved;
    }
}

#[test]
fn a_folder_moves_while_another_disk_keeps_the_batch_waiting() {
    // The files are compared before the slow one, or wait behind it with the
    // handles of an earlier round.
    for slow_first in [false, true] {
        let (mut bench, slow, path) = Bench::with_slow_disk("batch-idle", slow_first);
        if slow_first {
            bench.poll();
            assert_eq!(bench.shell.disk_checks.borrow().len(), 3);
        }
        let stuck = path.clone();
        let mut stops = bench.stops(move |at, stage| at == stuck && stage == Stage::Before);
        bench.start_poll();
        bench.reach(&stops);
        let reading: Vec<_> = bench.shell.disk_reads.borrow().keys().copied().collect();
        assert_eq!(reading, [slow.id], "only what is being read counts");
        bench.assert_moves();

        // The folder that is being read stays, and the user hears why.
        let busy = path.parent().unwrap().to_owned();
        assert!(bench.held(&busy));
        bench.rename(busy.clone(), "新慢盘");
        assert!(busy.exists());
        let said = bench.act(|shell| shell.notice.get().to_string());
        let late = crate::i18n::format("release.late", &[("path", &display_path(&busy))]);
        assert_eq!(said, late);

        drop(stops.go.take());
        bench.act(|shell| shell.modal.set(false));
        bench.end_poll();
        bench.rename(busy.clone(), "新慢盘");
        assert!(!busy.exists());

        // Outside changes are still seen, and an unchanged file is not read
        // again but recognized.
        let id = bench.docs[0].id;
        let moved = bench.folder.join("一.txt");
        fs::write(&moved, "外面改过的正文").unwrap();
        bench.poll();
        assert_eq!(bench.text(id), "外面改过的正文");
        bench.poll();
        let stops = bench.stops(|_, _| false);
        bench.poll();
        assert_eq!(stops.looks(&moved), [false]);
        bench.wait_until_free();
        bench.finish();
    }
}

#[test]
fn a_comparison_without_a_result_keeps_no_file_until_the_batch_ends() {
    // The file changes after it was opened, or the user types meanwhile.
    for typed in [false, true] {
        let (mut bench, _, slow) = Bench::with_slow_disk("batch-failed", false);
        let doc = bench.docs[0].clone();
        let first = bench.folder.join("一.txt");
        let at_first = first.clone();
        let stops = bench.stops(move |at, stage| {
            if at == at_first && stage == Stage::After {
                if !typed {
                    fs::write(at, "读到一半又变长了").unwrap();
                }
                return typed;
            }
            at == slow && stage == Stage::Before
        });
        bench.start_poll();
        if typed {
            bench.reach(&stops);
            bench.type_into(&doc);
            stops.go.as_ref().unwrap().send(()).unwrap();
        }
        bench.reach(&stops);
        assert_eq!(stops.looks(&first), [false, true]);
        assert!(!bench.shell.disk_checks.borrow().contains_key(&doc.id));
        let expected = if typed { "X正文" } else { "正文" };
        assert_eq!(bench.text(doc.id), expected);
        bench.wait_until_folder_is_free();
        bench.assert_moves();
        drop(stops);
        bench.end_poll();
        assert_eq!(bench.text(doc.id), expected);
        // The next round gets what the first one could not finish.
        bench.poll();
        let expected = if typed {
            "X正文"
        } else {
            "读到一半又变长了"
        };
        assert_eq!(bench.text(doc.id), expected);
        bench.finish();
    }
}

impl Bench {
    /// Files that no tab took over close on a worker, without the slow disk.
    fn wait_until_folder_is_free(&self) {
        let limit = Duration::from_secs(10);
        assert!(self.shell.releases.wait(&self.folder, limit));
    }
}

#[test]
fn a_tab_closed_during_its_comparison_still_protects_the_folder() {
    // The worker looks at a file it knows, or has just opened it.
    for at_stage in [Stage::Before, Stage::After] {
        let (mut bench, _, _) = Bench::with_slow_disk("batch-closed", false);
        let volume = bench.volume(&bench.docs[0]);
        if at_stage == Stage::Before {
            bench.poll();
        }
        let first = bench.folder.join("一.txt");
        let mut stops = bench.stops(move |at, stage| at == first && stage == at_stage);
        bench.start_poll();
        bench.reach(&stops);
        let ids: Vec<_> = bench.docs.iter().map(|doc| doc.id).collect();
        let asked = Instant::now();
        bench.act(move |shell| ids.into_iter().for_each(|id| shell.close_tab(id)));
        assert!(asked.elapsed() < Duration::from_secs(2));
        assert!(bench.shell.disk_reads.borrow().is_empty());
        let folder = bench.folder.clone();
        assert!(bench.held(&folder));
        let releases = bench.shell.releases.clone();
        let short = Duration::from_millis(50);
        assert!(releases.claim(&folder, volume, short).is_none());
        // A move that waits goes on as soon as the worker is done.
        let waiting = {
            let (releases, folder) = (releases.clone(), folder.clone());
            std::thread::spawn(move || {
                let claim = releases.claim(&folder, volume, Duration::from_secs(10));
                claim.map(|claim| {
                    let moved = folder.with_file_name("新稿件");
                    (fs::rename(&folder, moved).is_ok(), claim)
                })
            })
        };
        drop(stops.go.take());
        bench.end_poll();
        let moved = waiting.join().unwrap();
        assert!(moved.is_some_and(|(moved, _)| moved), "the first attempt");
        assert_eq!(bench.shell.disk_checks.borrow().len(), 1);
        bench.finish();
    }
}

#[test]
fn a_moving_folder_keeps_comparisons_out_and_no_other_folder_waits() {
    let (mut bench, slow, other) = Bench::with_slow_disk("batch-moving", false);
    let volume = bench.volume(&slow);
    let (folder, releases) = (bench.folder.clone(), bench.shell.releases.clone());
    let moving = releases.claim(&folder, volume, Duration::ZERO).unwrap();
    let stops = bench.stops(|_, _| false);
    bench.poll();
    let first = folder.join("一.txt");
    assert!(stops.looks(&first).is_empty());
    assert_eq!(stops.looks(&other), [false, true]);
    drop(moving);
    bench.poll();
    assert_eq!(stops.looks(&first), [false, true]);
    assert_eq!(stops.looks(&other), [false, true, false]);
    bench.finish();
}
