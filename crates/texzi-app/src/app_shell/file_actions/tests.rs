use super::*;
use crate::app_shell::reading_column_tests::{inspect, settle_layout};
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem,
    element::{Environment, Root},
    platform::{Idiom, Os},
};
use std::{
    fs,
    time::{Duration, Instant, SystemTime},
};

thread_local! {
 static WORKBENCH:RefCell<Option<Rc<Shell>>>=const{RefCell::new(None)};
}
#[component]
fn FileWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let preferences = shell.settings.clone();
    crate::origami::install(move || preferences.palette());
    WORKBENCH.set(Some(shell.clone()));
    let selection = folder_motion::Selection::new();
    dynamic(move || folder(shell.clone(), false, selection))
}

fn ask_explorer(shell: &Shell, hit: &Hit, entry: &Entry) -> Result<PathBuf, String> {
    explorer_path(shell, hit, entry)?(&Look::unlimited())
}
/// What a worker would answer now.
fn look(shell: &Shell, entry: &Entry) -> Answer {
    Seen::now(shell)
        .question(shell, entry)
        .answer(&Look::unlimited())
}
fn release(shell: &Shell, entry: &Entry) -> FolderPins {
    let (pins, handles) = FolderPins::release(shell, entry, &look(shell, entry)).unwrap();
    drop(handles);
    pins
}
fn restore(shell: &Shell, pins: FolderPins, moved: Option<&Path>) -> bool {
    let again = FolderPins::find(&pins.pins, moved);
    pins.restore(shell, again)
}

#[test]
fn modern_plus_cancels_then_creates_only_inside_the_hit_nested_folder() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let size = Size::new(px(960.0), px(640.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        idiom: Idiom::Desktop,
        window: size,
        reduce_motion: true,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<FileWorkbench>(|| ()).tokens(crate::origami::initial_tokens()));
    settle_layout(&mut core, |_| {});
    let shell = WORKBENCH.take().unwrap();
    let root = std::env::temp_dir().join(format!(
        "texzi-188-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let parent = root.join("parent");
    let nested = parent.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(root.join("draft.txt"), b"original").unwrap();
    inspect(&mut core, {
        let shell = shell.clone();
        let root = root.clone();
        let parent = parent.clone();
        move || {
            assert!(!shell.is_bookshelf());
            shell.root.set(Some(root.clone()));
            shell.expanded.set(vec![parent]);
            let hit = Hit::folder(root.clone(), root);
            for action in [Rename, Cut, Trash, Paste] {
                assert!(!allowed(&shell, &hit, action))
            }
            assert!(!allowed(&shell, &Hit::tab(&shell, Target::Settings), Copy));
        }
    });
    let mut plus = None;
    settle_layout(&mut core, |item| {
        if let MountItem::ViewProps { id, props } = item
            && props.accessibility.label.as_deref() == Some("在 nested 中新建文件")
        {
            plus = Some(id)
        }
    });
    let plus = plus.expect("nested create affordance");
    // The async save can deliver its completion and open an alert in the
    // same UI turn. Simulate this ordering without relying on worker timing.
    let disabled = Cell::new(false);
    let record = |item| {
        if let MountItem::ViewProps { id, props } = item
            && id == plus
        {
            disabled.set(props.accessibility.state.disabled);
        }
    };
    for (busy, modal) in [(true, false), (false, true), (false, false)] {
        let state = shell.clone();
        inspect(&mut core, move || {
            state.modal.set(modal);
            state.saving_explicitly.set(busy);
        });
        settle_layout(&mut core, record);
        if !modal {
            assert_eq!(disabled.get(), busy, "mounted + after saving and alert");
        }
    }
    let existing = nested.join("同名.md");
    fs::write(&existing, b"keep me").unwrap();
    for (submit, conflict) in [(false, false), (true, true), (true, false)] {
        assert!(core.component_event(plus, EventKind::Press, &EventPayload::None));
        let mut field = None;
        let deadline = Instant::now() + Duration::from_secs(12);
        // The folder is looked at on a worker before its field appears.
        while field.is_none() {
            assert!(Instant::now() < deadline, "no naming field");
            settle_layout(&mut core, |item| {
                if let MountItem::ViewProps { id, props } = item
                    && props.test_id.as_deref() == Some("texzi.files.name")
                {
                    field = Some(id)
                }
            });
            std::thread::sleep(Duration::from_millis(2));
        }
        let input = field.expect("inline naming field");
        assert!(!nested.join("draft.txt").exists());
        if !submit {
            inspect(&mut core, {
                let s = shell.clone();
                move || {
                    s.handle_escape();
                    assert!(s.files.naming.get().is_none());
                }
            });
            settle_layout(&mut core, |_| {});
            continue;
        }
        assert!(core.component_event(
            input,
            EventKind::SubmitEditing,
            &EventPayload::Text {
                text: if conflict { "同名.md" } else { "draft.txt" }.into(),
                count: 1
            }
        ));
        if conflict {
            use nsh_core::{Command, PayloadValue, ROOT_ID};
            let deadline = Instant::now() + Duration::from_secs(12);
            let mut answer = None;
            let mut disabled = false;
            let mut record = |item| {
                if let MountItem::ViewProps { id, ref props } = item
                    && id == plus
                {
                    disabled = props.accessibility.state.disabled;
                }
            };
            let id = loop {
                settle_layout(&mut core, |item| {
                    if let MountItem::Command {
                        command: Command::Dialog(ref d),
                        ..
                    } = item
                    {
                        answer = Some(d.id);
                    }
                    record(item);
                });
                if let Some(id) = answer {
                    break id;
                }
                assert!(Instant::now() < deadline, "expected a conflict alert");
                std::thread::sleep(Duration::from_millis(5));
            };
            assert!(core.component_event(
                ROOT_ID,
                EventKind::Dialog,
                &EventPayload::Map(vec![
                    ("id", PayloadValue::Number(id as f64)),
                    ("index", PayloadValue::Number(0.0)),
                ])
            ));
            settle_layout(&mut core, record);
            assert!(
                !disabled,
                "same mounted + must be usable without collapsing the tree"
            );
            assert_eq!(fs::read(&existing).unwrap(), b"keep me");
        }
    }
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        settle_layout(&mut core, |_| {});
        if inspect(&mut core, {
            let s = shell.clone();
            move || !s.saving_explicitly.get()
        }) {
            break;
        }
        assert!(Instant::now() < deadline, "create did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    let name = nested.join("draft.txt");
    assert_eq!(fs::read(root.join("draft.txt")).unwrap(), b"original");
    assert!(!parent.join("draft.txt").exists());
    assert!(name.is_file());
    inspect(&mut core, {
        let path = name.clone();
        move || assert!(save_status::opened_document(&shell, &path).is_some())
    });
    drop(core);
    fs::remove_file(name).unwrap();
    fs::remove_file(existing).unwrap();
    fs::remove_file(root.join("draft.txt")).unwrap();
    fs::remove_dir(nested).unwrap();
    fs::remove_dir(parent).unwrap();
    fs::remove_dir(root).unwrap();
}

#[test]
fn moving_a_folder_preserves_dirty_split_views_and_ignores_late_replacements() {
    use nsh_base::editor::{ExternalDocument, ExternalEditKind, ExternalSelections};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let size = Size::new(px(960.0), px(640.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        idiom: Idiom::Desktop,
        window: size,
        reduce_motion: true,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<FileWorkbench>(|| ()).tokens(crate::origami::initial_tokens()));
    settle_layout(&mut core, |_| {});
    let shell = WORKBENCH.take().unwrap();
    let root = std::env::temp_dir().join(format!(
        "texzi-179-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let old = root.join("drafts");
    fs::create_dir(&old).unwrap();
    let path = old.join("one.txt");
    fs::write(&path, b"initial").unwrap();
    inspect(&mut core, {
        let root = root.clone();
        let old = old.clone();
        let path = path.clone();
        move || {
            let primary = shell.add_with_mode(
                NativeView::open_file(&path).unwrap(),
                Some(path.clone()),
                Some(false),
            );
            let folder = Entry::capture(&old, true).unwrap();
            let answer = look(&shell, &folder);
            let approved = affected(&shell, &answer.inside);
            assert_eq!(approved.len(), 1);
            assert!(can_mutate(&shell, &folder, &answer));
            let second = shell.mount_split(&primary, false).unwrap();
            let original = affected(&shell, &answer.inside);
            assert_eq!(original.len(), 2);
            assert!(!unchanged_views(&original, &approved));
            let snap = second.source.snapshot().unwrap();
            second
                .source
                .edit(
                    snap.revision,
                    snap.view_epoch,
                    vec![(0..0, "X".into())],
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(1, 1)],
                    },
                    ExternalEditKind::Typing,
                )
                .unwrap();
            assert!(recycle_blocked(&shell, &second));
            let changed = second.source.snapshot().unwrap().revision;
            let base = Entry::capture(&root, true).unwrap();
            let pins = release(&shell, &folder);
            assert!(folder.transfer(&base, "drafts", true).is_err());
            assert!(restore(&shell, pins, None));
            assert!(can_mutate(&shell, &folder, &look(&shell, &folder)));
            assert_eq!(second.source.snapshot().unwrap().revision, changed);
            let pins = release(&shell, &folder);
            // A separate observer is not owned by the transaction. Windows
            // must refuse this attempt; never retry by copying then deleting.
            let outside = fs::File::open(&path).unwrap();
            assert!(folder.transfer(&base, "moved", true).is_err());
            assert!(restore(&shell, pins, None));
            assert!(can_mutate(&shell, &folder, &look(&shell, &folder)));
            assert_eq!(second.source.snapshot().unwrap().revision, changed);
            assert_eq!(fs::read(&path).unwrap(), b"initial");
            assert!(!root.join("moved").exists());
            drop(outside);
            let pins = release(&shell, &folder);
            let moved = folder.transfer(&base, "moved", true).unwrap();
            assert!(restore(&shell, pins, Some(&moved)));
            fs::create_dir(&old).unwrap();
            fs::write(&path, b"replacement").unwrap();
            let late = shell.add_with_mode(
                NativeView::open_file(&path).unwrap(),
                Some(path.clone()),
                Some(false),
            );
            // The second view was already live in the captured pair. Reattach
            // the same view to model the return from an out-of-order open.
            shell.split.set(Some(second.clone()));
            let marks = Identities::new();
            update_paths(&shell, &folder, &moved, original, &answer.inside, &marks);
            for doc in [primary, second] {
                assert_eq!(doc.path.get(), Some(moved.join("one.txt")));
                assert_eq!(doc.source.snapshot().unwrap().revision, changed);
                assert!(doc.source.is_dirty().unwrap());
            }
            assert_eq!(late.path.get().as_ref(), Some(&path));
            assert_eq!(fs::read(&path).unwrap(), b"replacement");
            assert_eq!(fs::read(moved.join("one.txt")).unwrap(), b"initial");
        }
    });
    drop(core);
    fs::remove_file(path).unwrap();
    fs::remove_dir(old).unwrap();
    fs::remove_file(root.join("moved/one.txt")).unwrap();
    fs::remove_dir(root.join("moved")).unwrap();
    fs::remove_dir(root).unwrap();
}
#[test]
fn repeated_folder_paste_explains_conflict_and_permission_separately() {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.), px(500.)));
    inspect(&mut core, move || {
        let dest = Path::new("ToCopy").join("Nested");
        for (lang, conflict, denied) in [
            (crate::i18n::Language::Chinese, "重命名", "没有权限"),
            (
                crate::i18n::Language::English,
                "Rename",
                "permission was denied",
            ),
        ] {
            nsh_core::prelude::global::<crate::i18n::Language>().set(lang);
            let (title, message) = paste_problem(std::io::ErrorKind::AlreadyExists, &dest).unwrap();
            assert!(
                message.contains(conflict)
                    && message.contains("ToCopy")
                    && message.contains("Nested")
            );
            let (other, reason) =
                paste_problem(std::io::ErrorKind::PermissionDenied, &dest).unwrap();
            assert_ne!(tr(title), tr(other));
            assert!(reason.contains(denied) && reason.contains("ToCopy"));
            assert!(paste_problem(std::io::ErrorKind::InvalidInput, &dest).is_none());
        }
    });
}

#[test]
fn explorer_selection_uses_the_inactive_tab_identity() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let size = Size::new(px(960.), px(640.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<FileWorkbench>(|| ()).tokens(crate::origami::initial_tokens()));
    settle_layout(&mut core, |_| {});
    let shell = WORKBENCH.take().unwrap();
    let dir = std::env::temp_dir().join(format!(
        "texzi-252-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    // Workbench::open resolves the path before constructing the tab. A runner's
    // TEMP can use an 8.3 alias that the identity guard correctly rejects.
    let dir = dir.canonicalize().unwrap();
    let path = dir.join("原始 文件.txt");
    fs::write(&path, b"original").unwrap();
    inspect(&mut core, move || {
        let original = shell.add_with_mode(
            NativeView::open_file(&path).unwrap(),
            Some(path.clone()),
            Some(false),
        );
        let other = shell.add_with_mode(NativeView::fixture("other"), None, Some(false));
        shell.activate_primary(other.id);
        let hit = Hit::tab(&shell, Target::Document(original.id));
        let entry = hit.capture(&Look::unlimited()).unwrap();
        let shell_path = ask_explorer(&shell, &hit, &entry).unwrap();
        assert_eq!(shell_path.file_name(), path.file_name());
        assert_eq!(shell_path.canonicalize().unwrap(), path);
        assert!(!shell_path.to_string_lossy().starts_with(r"\\?\"));
        assert!(entry.matches(&shell_path));
        assert!(
            Hit::tab(&shell, Target::Document(other.id))
                .capture(&Look::unlimited())
                .is_err()
        );
        let moved = path.with_file_name("已移走.txt");
        fs::rename(&path, &moved).unwrap();
        assert!(ask_explorer(&shell, &hit, &entry).is_err());
        fs::write(&path, b"replacement").unwrap();
        // Capture happens on menu activation, after another file can take the
        // same name. Its current disk identity alone cannot prove tab ownership.
        let replacement = hit.capture(&Look::unlimited()).unwrap();
        let stale = ask_explorer(&shell, &hit, &replacement);
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
        assert_eq!(fs::read(&moved).unwrap(), b"original");
        fs::remove_file(&path).unwrap();
        let pin = file_location::FileLocation::pin(&moved).unwrap();
        shell.track_file_location(original.id, &moved, Some(pin));
        original.path.set(Some(moved.clone()));
        let refreshed = Hit::tab(&shell, Target::Document(original.id));
        let updated = refreshed.capture(&Look::unlimited()).unwrap();
        assert_eq!(
            ask_explorer(&shell, &refreshed, &updated)
                .unwrap()
                .canonicalize()
                .unwrap(),
            moved
        );
        fs::remove_file(&moved).unwrap();
        assert_eq!(stale, Err(changed()), "must not select a path replacement");
        assert_eq!(shell.primary().unwrap().id, other.id);
    });
    drop(core);
    fs::remove_dir(dir).unwrap();
}

#[test]
fn moving_a_folder_or_a_file_never_asks_the_disk_on_the_ui_thread() {
    use file_location::OPENED_HERE;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let size = Size::new(px(960.), px(640.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<FileWorkbench>(|| ()).tokens(crate::origami::initial_tokens()));
    settle_layout(&mut core, |_| {});
    let shell = WORKBENCH.take().unwrap();
    let root = std::env::temp_dir().join(format!(
        "texzi-347-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let old = root.join("旧目录");
    fs::create_dir(&old).unwrap();
    for name in ["开着.txt", "关了.txt"] {
        fs::write(old.join(name), name).unwrap();
    }
    let open = inspect(&mut core, {
        let (shell, root, old) = (shell.clone(), root.clone(), old.clone());
        move || {
            shell.root.set(Some(root));
            let open = |name: &str| {
                let path = old.join(name);
                let source = NativeView::open_file(&path).unwrap();
                shell.add_with_mode(source, Some(path), Some(false))
            };
            let closed = open("关了.txt");
            let doc = open("开着.txt");
            shell.close_tab(closed.id);
            doc
        }
    });
    let mut act = |action: Box<dyn FnOnce(&Rc<Shell>)>, done: fn(&Shell) -> bool| {
        let s = shell.clone();
        inspect(&mut core, move || action(&s));
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let s = shell.clone();
            if inspect(&mut core, move || done(&s)) {
                break;
            }
            assert!(Instant::now() < deadline, "the command did not finish");
            settle_layout(&mut core, |_| {});
            std::thread::sleep(Duration::from_millis(3));
        }
    };
    let opened = OPENED_HERE.get();
    let new = root.join("新目录");
    let id = open.id;
    for (folder, name) in [(true, "新目录"), (false, "改名.txt")] {
        let (root, old) = (root.clone(), old.clone());
        act(
            Box::new(move |shell| {
                let hit = if folder {
                    Hit::folder(root, old)
                } else {
                    Hit::tab(shell, Target::Document(id))
                };
                start(shell, &hit, Rename);
            }),
            |shell| shell.files.naming.get().is_some(),
        );
        act(
            Box::new(move |shell| {
                let request = shell.files.naming.get().unwrap();
                run(shell, request, name.into());
                assert!(shell.saving_explicitly.get());
            }),
            |shell| !shell.saving_explicitly.get(),
        );
    }
    assert_eq!(OPENED_HERE.get(), opened, "the UI thread opened something");
    // The open tab, its pin and the closed tab all know the new places.
    let at = new.join("改名.txt");
    let (doc, s) = (open.clone(), shell.clone());
    inspect(&mut core, move || {
        assert!(!s.modal.get());
        assert_eq!(doc.path.get().as_ref(), Some(&at));
        let tracked = s.tracked_file_locations.borrow();
        let location = &tracked[&doc.id];
        assert!(location.path == at && location.pinned.still_identifies(&at));
        let closed = s.closed_file_locations.borrow();
        assert!(closed.values().any(|one| one.path == new.join("关了.txt")));
    });
    assert!(!old.exists());
    drop((open, shell, core));
    fs::remove_dir_all(root).unwrap();
}

mod external_change_tests;

/// A folder with two open tabs, and a disk that can be made to stop answering.
struct Bench {
    core: Core<ApproxTextEngine>,
    _runtime: tokio::runtime::Runtime,
    shell: Rc<Shell>,
    root: PathBuf,
    folder: PathBuf,
    docs: Vec<Rc<Document>>,
}
/// The disk while it does not answer. Dropping it lets every look go on.
struct Silence {
    _free: std::sync::mpsc::Sender<()>,
    opened: Arc<std::sync::Mutex<Vec<PathBuf>>>,
}
impl Silence {
    fn opened(&self) -> usize {
        self.opened.lock().unwrap().len()
    }
}
impl Bench {
    fn new(name: &str) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let size = Size::new(px(960.), px(640.));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(
            &Root::new::<FileWorkbench>(|| ()).tokens(crate::origami::initial_tokens()),
        );
        settle_layout(&mut core, |_| {});
        let shell = WORKBENCH.take().unwrap();
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("texzi-{name}-{}-{unique}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let folder = root.join("上级").join("稿件");
        fs::create_dir_all(&folder).unwrap();
        let paths = ["一.txt", "二.txt"].map(|name| folder.join(name));
        for path in &paths {
            fs::write(path, "正文").unwrap();
        }
        let docs = inspect(&mut core, {
            let (shell, root) = (shell.clone(), root.clone());
            move || {
                shell.root.set(Some(root));
                paths
                    .into_iter()
                    .map(|path| {
                        let source = NativeView::open_file(&path).unwrap();
                        shell.add_with_mode(source, Some(path), Some(false))
                    })
                    .collect()
            }
        });
        Self {
            core,
            _runtime: runtime,
            shell,
            root,
            folder,
            docs,
        }
    }
    fn act<T: 'static>(&mut self, action: impl FnOnce(&Rc<Shell>) -> T + 'static) -> T {
        let shell = self.shell.clone();
        inspect(&mut self.core, move || action(&shell))
    }
    fn until(&mut self, done: impl Fn(&Shell) -> bool + Clone + 'static) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let done = done.clone();
            if self.act(move |shell| done(shell)) {
                return;
            }
            assert!(Instant::now() < deadline, "the command did not finish");
            settle_layout(&mut self.core, |_| {});
            std::thread::sleep(Duration::from_millis(3));
        }
    }
    /// The disk does not answer once a path that `stops` it is opened. It
    /// counts what is opened from there on.
    fn silence(&mut self, stops: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Silence {
        let (free, blocked) = std::sync::mpsc::channel::<()>();
        let blocked = std::sync::Mutex::new(blocked);
        let opened: Arc<std::sync::Mutex<Vec<PathBuf>>> = Arc::default();
        let log = opened.clone();
        self.act(move |shell| {
            shell.files.before_opening(move |at| {
                let first = {
                    let mut log = log.lock().unwrap();
                    if log.is_empty() && !stops(at) {
                        return;
                    }
                    log.push(at.to_owned());
                    log.len() == 1
                };
                if first {
                    let _ = blocked.lock().unwrap().recv();
                }
            });
        });
        Silence {
            _free: free,
            opened,
        }
    }
    fn answering(&mut self) {
        self.act(|shell| drop(shell.files.probe.take()));
    }
    /// Rename a folder of the tree as the user does, up to the result.
    fn rename(&mut self, folder: PathBuf, name: &'static str) {
        let root = self.root.clone();
        self.act(move |shell| start(shell, &Hit::folder(root, folder), Rename));
        self.until(|shell| !shell.files.capturing.get());
        self.act(move |shell| {
            let request = shell.files.naming.get().expect("a name can be entered");
            run(shell, request, name.into());
        });
        self.until(|shell| !shell.saving_explicitly.get());
    }
    fn held(&self, folder: &Path) -> bool {
        !self.shell.releases.wait(folder, Duration::from_millis(30))
    }
    fn wait_until_free(&self) {
        let limit = Duration::from_secs(10);
        assert!(self.shell.releases.wait(&self.root, limit));
    }
    fn finish(self) {
        let root = self.root.clone();
        drop(self);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_command_given_up_on_keeps_its_ticket_until_the_disk_answers() {
    let mut bench = Bench::new("late-capture");
    let (root, folder) = (bench.root.clone(), bench.folder.clone());
    let stops = folder.clone();
    let silence = bench.silence(move |at| at == stops);
    let target = folder.clone();
    bench.act(move |shell| start(shell, &Hit::folder(root, target), Copy));
    bench.until(|shell| !shell.files.capturing.get());
    // Nobody waits any more, but the worker still opens the folder.
    let parent = folder.parent().unwrap().to_owned();
    assert!(bench.held(&parent), "the late handle must be known");
    assert!(bench.act(|shell| shell.files.clipboard.get().is_none()));
    // The next move is refused for that reason, and the folder stays.
    bench.answering();
    bench.act(|shell| shell.modal.set(false));
    bench.rename(parent.clone(), "新上级");
    assert!(parent.exists());
    let said = bench.act(|shell| shell.notice.get().to_string());
    let late = crate::i18n::format("release.late", &[("path", &display_path(&parent))]);
    assert_eq!(said, late);
    assert_eq!(silence.opened(), 1);
    drop(silence);
    bench.wait_until_free();
    bench.act(|shell| shell.modal.set(false));
    bench.rename(parent.clone(), "新上级");
    assert!(!parent.exists() && bench.root.join("新上级").exists());
    bench.finish();
}

#[test]
fn a_survey_given_up_on_outlives_its_claim_without_the_pins() {
    let mut bench = Bench::new("late-survey");
    let folder = bench.folder.clone();
    // Only the survey, under the claim on the folder, opens the files in it.
    let stops = folder.clone();
    let silence = bench.silence(move |at| at.parent() == Some(&stops));
    bench.rename(folder.clone(), "新稿件");
    assert!(folder.exists());
    assert_eq!(silence.opened(), 1);
    assert!(bench.held(&folder), "the claim ended before the worker did");
    let shared = bench.act(|shell| {
        let locations = shell.tracked_file_locations.borrow();
        assert_eq!(locations.len(), 2);
        locations
            .values()
            .any(|at| Arc::strong_count(&at.pinned) != 1)
    });
    assert!(!shared, "a stuck worker must not own the file of a tab");
    let opened = silence.opened.clone();
    drop(silence);
    bench.wait_until_free();
    // The other file was still to be looked at, but nobody asks any more.
    assert_eq!(opened.lock().unwrap().len(), 1);
    bench.answering();
    bench.act(|shell| shell.modal.set(false));
    bench.rename(folder.clone(), "新稿件");
    let moved = folder.with_file_name("新稿件").join("一.txt");
    let doc = bench.docs[0].clone();
    assert_eq!(bench.act(move |_| doc.path.get()), Some(moved));
    assert!(!folder.exists());
    bench.finish();
}
