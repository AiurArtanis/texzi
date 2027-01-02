use super::super::{ClosedTab, Document, Shell, render_shell, reopen_tab::Stage, save_status};
use super::{FileLocation, OPENED_HERE, Volume, fixture_directory, short_name};
use nsh_base::editor::{EditorApi, ExternalDocument};
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, Op, PayloadValue, ROOT_ID, Size,
    element::{Environment, Root, RustCall, RustOp, ToJs},
    keymap::{Keymap, Keystroke},
    platform::Os,
    prelude::*,
};
use std::{
    cell::RefCell,
    fs,
    path::Path,
    rc::Rc,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};
use texzi_document::files::{
    paged::FileSource,
    save::{self, SaveFileIdentity},
};

thread_local! {
    static MOUNTED: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
}

#[component]
fn FileLocationWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    MOUNTED.with(|mounted| mounted.replace(Some(shell.clone())));
    render_shell(shell)
}

fn in_shell<T: 'static>(
    core: &mut Core<ApproxTextEngine>,
    shell: &Rc<Shell>,
    action: impl FnOnce(&Rc<Shell>) -> T + 'static,
) -> T {
    let shell = shell.clone();
    let action = RefCell::new(Some(action));
    let destination = Rc::new(RefCell::new(None));
    let output = destination.clone();
    core.apply(Op::Rust(RustOp {
        call: 1,
        run: RustCall::Op(Box::new(move |_| {
            shell.owner.run(|| {
                output.replace(Some(action.take().unwrap()(&shell)));
            });
            Ok(Box::new(()) as Box<dyn ToJs>)
        })),
    }))
    .unwrap();
    destination.take().unwrap()
}

fn pump(core: &mut Core<ApproxTextEngine>, keys: &mut Option<Arc<Keymap>>) {
    core.run_component_tasks();
    if let Some(batch) = core.commit() {
        for item in batch.items {
            if let MountItem::Keymap(keymap) = item {
                *keys = Some(keymap);
            }
        }
    }
}

fn check_locations(
    core: &mut Core<ApproxTextEngine>,
    shell: &Rc<Shell>,
    keys: &mut Option<Arc<Keymap>>,
) {
    in_shell(core, shell, |shell| {
        shell.check_open_file_locations();
        assert!(shell.checking_file_locations.get());
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.checking_file_locations.get() {
        pump(core, keys);
        assert!(
            Instant::now() < deadline,
            "open-file watcher never finished"
        );
        if shell.checking_file_locations.get() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn wait_for_reopening(
    core: &mut Core<ApproxTextEngine>,
    shell: &Rc<Shell>,
    keys: &mut Option<Arc<Keymap>>,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.reopening.get().is_some() {
        assert!(Instant::now() < deadline, "reopening never finished");
        std::thread::sleep(Duration::from_millis(3));
        pump(core, keys);
    }
    pump(core, keys);
}

fn assert_paper_mounted(doc: &Document) {
    assert!(doc.reference.api::<EditorApi>().is_some());
}

#[test]
fn shell_keeps_open_file_identity_and_pins_it_again_on_reopen() {
    const ORIGINAL: &str = "甲\r\n第二行\n";
    const REPLACEMENT: &str = "另一个普通文件\r\n";
    let folder = fixture_directory("工作台文件观察");
    let original = folder.join("原稿 空格.txt");
    let hard_link = folder.join("独立 硬链接.txt");
    let renamed = folder.join("已改名 空格.txt");
    let nested = folder.join("路径别名");
    fs::create_dir(&nested).unwrap();
    fs::write(&original, ORIGINAL).unwrap();
    fs::hard_link(&original, &hard_link).unwrap();
    let alias = nested.join("..").join(original.file_name().unwrap());
    let opened = original.canonicalize().unwrap();
    assert_eq!(alias.canonicalize().unwrap(), opened);
    assert!(!save_status::same_path(&opened, &alias));

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let size = Size::new(px(1100.0), px(700.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_task_runtime(runtime.handle().clone());
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.mount_root(&Root::new::<FileLocationWorkbench>(|| ()));
    let mut keys = None;
    pump(&mut core, &mut keys);
    let shell = MOUNTED.with(|mounted| mounted.take().unwrap());
    let link_path = hard_link.canonicalize().unwrap();
    let (doc, separate, pinned) = in_shell(&mut core, &shell, move |shell| {
        let doc = shell.open_canonical_with_view(opened, None).unwrap();
        let duplicate = shell.open_canonical_with_view(alias, None).unwrap();
        assert!(Rc::ptr_eq(&doc, &duplicate));
        let separate = shell.open_canonical_with_view(link_path, None).unwrap();
        assert_ne!(doc.id, separate.id);
        assert!(!Rc::ptr_eq(&doc, &separate));
        assert!(!doc.source.is_dirty().unwrap());
        let pinned = shell.tracked_file_locations.borrow()[&doc.id]
            .pinned
            .clone();
        shell.close_tab(doc.id);
        assert!(
            !shell
                .docs
                .with(|tabs| tabs.iter().any(|tab| tab.id == doc.id))
        );
        assert!(
            matches!(shell.closed.borrow().last(), Some(ClosedTab::Document(tab))
            if Rc::ptr_eq(tab, &doc))
        );
        (doc, separate, pinned)
    });
    check_locations(&mut core, &shell, &mut keys);
    // The closed tab keeps an identity to reopen by, never an open file.
    assert!(pinned.current_path().is_err());
    assert!(!shell.tracked_file_locations.borrow().contains_key(&doc.id));
    assert!(shell.closed_file_locations.borrow().contains_key(&doc.id));

    let key = Keystroke::parse_with("ctrl+shift+t", false).unwrap();
    let binding = keys
        .as_ref()
        .unwrap()
        .find(key, true, false)
        .fired()
        .unwrap();
    assert!(core.component_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(binding as f64))
    ));
    wait_for_reopening(&mut core, &shell, &mut keys);
    let reopened = doc.clone();
    let right = in_shell(&mut core, &shell, move |shell| {
        assert!(Rc::ptr_eq(&shell.current().unwrap(), &reopened));
        let again = &shell.tracked_file_locations.borrow()[&reopened.id].pinned;
        assert_eq!(again.identity, pinned.identity);
        assert!(again.current_path().is_ok());
        assert!(
            !shell
                .closed_file_locations
                .borrow()
                .contains_key(&reopened.id)
        );
        let right = shell.mount_split(&reopened, false).unwrap();
        shell.focus_group(2);
        assert!(Rc::ptr_eq(&shell.current().unwrap(), &right));
        right
    });
    pump(&mut core, &mut keys);
    let before = in_shell(&mut core, &shell, {
        let doc = doc.clone();
        let right = right.clone();
        move |_| {
            assert_paper_mounted(&doc);
            assert_paper_mounted(&right);
            doc.source.snapshot().unwrap().revision
        }
    });

    fs::rename(&original, &renamed).unwrap();
    fs::write(&original, REPLACEMENT).unwrap();
    let destination = original.canonicalize().unwrap();
    let hard_link_path = hard_link.canonicalize().unwrap();
    check_locations(&mut core, &shell, &mut keys);
    in_shell(&mut core, &shell, move |shell| {
        assert!(Rc::ptr_eq(&shell.primary().unwrap(), &doc));
        assert!(Rc::ptr_eq(&shell.visible_split().unwrap(), &right));
        assert!(Rc::ptr_eq(&shell.current().unwrap(), &right));
        for paper in [doc, right] {
            assert_paper_mounted(&paper);
            assert_eq!(paper.path.get().as_ref(), Some(&destination));
            assert_eq!(paper.source.snapshot().unwrap().revision, before);
            assert!(!paper.source.is_dirty().unwrap());
        }
        assert_eq!(separate.path.get().as_ref(), Some(&hard_link_path));
    });
    assert_eq!(fs::read(&renamed).unwrap(), ORIGINAL.as_bytes());
    assert_eq!(fs::read(&hard_link).unwrap(), ORIGINAL.as_bytes());
    assert_eq!(fs::read(&original).unwrap(), REPLACEMENT.as_bytes());
    drop(core);
    drop(shell);
    for path in [renamed, hard_link, original] {
        fs::remove_file(path).unwrap();
    }
    fs::remove_dir(nested).unwrap();
    fs::remove_dir(folder).unwrap();
}

#[test]
fn external_change_refreshes_clean_split_and_never_overwrites_pending_typing() {
    use nsh_base::editor::{ExternalEditKind, ExternalSelections};
    let dir = fixture_directory("external-refresh");
    let path = dir.join("watch.txt");
    fs::write(&path, b"first").unwrap();
    let opened = path.canonicalize().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let size = Size::new(px(1100.0), px(700.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_task_runtime(runtime.handle().clone());
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.mount_root(&Root::new::<FileLocationWorkbench>(|| ()));
    let mut keys = None;
    pump(&mut core, &mut keys);
    let shell = MOUNTED.with(|mounted| mounted.take().unwrap());

    let original = in_shell(&mut core, &shell, move |shell| {
        let doc = shell.open_canonical_with_view(opened, None).unwrap();
        let snap = doc.source.snapshot().unwrap();
        doc.source
            .select(
                snap.revision,
                snap.view_epoch,
                ExternalSelections {
                    primary: 0,
                    ranges: vec![(2, 2)],
                },
            )
            .unwrap();
        shell.mount_split(&doc, false).unwrap();
        doc
    });
    pump(&mut core, &mut keys);
    let poll = |core: &mut Core<ApproxTextEngine>, keys: &mut Option<Arc<Keymap>>, edit: bool| {
        in_shell(core, &shell, move |shell| {
            shell.poll_external_changes();
            assert!(shell.polling_contents.get());
            if edit {
                let doc = shell.primary().unwrap();
                let snap = doc.source.snapshot().unwrap();
                doc.source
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
            }
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while shell.polling_contents.get() {
            pump(core, keys);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(3));
        }
        pump(core, keys);
    };
    poll(&mut core, &mut keys, false);
    fs::write(&path, b"equal").unwrap();
    poll(&mut core, &mut keys, false);
    let old = original.clone();
    in_shell(&mut core, &shell, move |shell| {
        let refreshed = shell.primary().unwrap();
        assert_eq!(refreshed.id, old.id);
        assert!(!Rc::ptr_eq(&refreshed, &old));
        assert_eq!(
            refreshed.source.snapshot().unwrap().selections.ranges,
            [(2, 2)]
        );
        for paper in [refreshed, shell.visible_split().unwrap()] {
            assert_paper_mounted(&paper);
            assert_eq!(paper.source.text().unwrap(), "equal");
            assert!(!paper.source.is_dirty().unwrap());
        }
    });
    let temp = dir.join("replacement.txt");
    fs::write(&temp, b"world").unwrap();
    let backup = path.with_extension("bak-atomic");
    super::super::save_overlap_tests::replace_with_backup(&path, &temp, &backup);
    check_locations(&mut core, &shell, &mut keys);
    let expected = path.canonicalize().unwrap();
    in_shell(&mut core, &shell, move |shell| {
        for doc in [shell.primary().unwrap(), shell.visible_split().unwrap()] {
            assert_eq!(doc.path.get().as_ref(), Some(&expected));
        }
    });
    assert_eq!(fs::read(&backup).unwrap(), b"equal");
    poll(&mut core, &mut keys, false);
    assert_eq!(fs::read(&backup).unwrap(), b"equal");
    fs::remove_file(backup).unwrap();
    in_shell(&mut core, &shell, |shell| {
        assert_eq!(
            shell.visible_split().unwrap().source.text().unwrap(),
            "world"
        )
    });
    fs::write(&temp, b"clean").unwrap();
    fs::rename(&temp, &path).unwrap();
    check_locations(&mut core, &shell, &mut keys);
    poll(&mut core, &mut keys, false);
    in_shell(&mut core, &shell, |shell| {
        assert_eq!(shell.primary().unwrap().source.text().unwrap(), "clean");
    });
    fs::write(&path, b"third").unwrap();
    poll(&mut core, &mut keys, true);
    in_shell(&mut core, &shell, |shell| {
        for paper in [shell.primary().unwrap(), shell.visible_split().unwrap()] {
            assert_eq!(paper.source.text().unwrap(), "Xclean");
            assert!(paper.source.is_dirty().unwrap());
        }
    });
    assert_eq!(fs::read(&path).unwrap(), b"third");
    drop(core);
    drop(shell);
    drop(original);
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn external_change_reparses_the_visible_rich_pane_beside_the_source_pane() {
    use nsh_base::rich_editor::view::RichEditorApi;
    let dir = fixture_directory("external-markdown");
    let path = dir.join("note.md");
    let original = b"\xef\xbb\xbf# One\r\n\n__keep__\n";
    let changed = b"\xef\xbb\xbf# Two\r\n\n__keep__\n";
    fs::write(&path, original).unwrap();
    let opened = path.canonicalize().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let size = Size::new(px(1100.0), px(700.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_task_runtime(runtime.handle().clone());
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    core.mount_root(&Root::new::<FileLocationWorkbench>(|| ()));
    let mut keys = None;
    pump(&mut core, &mut keys);
    let shell = MOUNTED.with(|mounted| mounted.take().unwrap());

    in_shell(&mut core, &shell, move |shell| {
        let doc = shell.open_canonical_with_view(opened, None).unwrap();
        if !doc.displayed_rich() {
            doc.gate.to_rich();
        }
        assert!(doc.displayed_rich());
        assert_eq!(
            doc.gate.session().state().doc().child(0).text_content(),
            "One"
        );
        let right = shell.mount_split(&doc, false).unwrap();
        assert!(!right.displayed_rich());
    });
    pump(&mut core, &mut keys);
    fs::write(&path, changed).unwrap();
    in_shell(&mut core, &shell, |shell| {
        shell.poll_external_changes();
        assert!(shell.polling_contents.get());
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while shell.polling_contents.get() {
        pump(&mut core, &mut keys);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(4));
    }
    pump(&mut core, &mut keys);
    in_shell(&mut core, &shell, move |shell| {
        let left = shell.primary().unwrap();
        let right = shell.visible_split().unwrap();
        assert!(left.displayed_rich() && !right.displayed_rich());
        assert!(left.rich_reference.api::<RichEditorApi>().is_some());
        assert_paper_mounted(&right);
        assert_eq!(
            left.gate.session().state().doc().child(0).text_content(),
            "Two"
        );
        for paper in [left, right] {
            assert_eq!(paper.source.text().unwrap(), "# Two\n\n__keep__\n");
            assert_eq!(paper.source.recovery_format().1.unwrap().as_ref(), changed);
            assert!(!paper.source.is_dirty().unwrap());
        }
    });
    assert_eq!(fs::read(&path).unwrap(), changed);
    drop(core);
    drop(shell);
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

struct Bench {
    core: Core<ApproxTextEngine>,
    shell: Rc<Shell>,
    keys: Option<Arc<Keymap>>,
    base: std::path::PathBuf,
    // The same folder as TEMP names it, only to tell why a test failed.
    named: std::path::PathBuf,
    _runtime: tokio::runtime::Runtime,
}

impl Bench {
    /// `base/上级/工作区` is the folder a test opens files in.
    fn new(label: &str) -> Self {
        // TEMP can be a short name or lead through a link, while tabs and
        // tickets know the real folder. Every use here has to mean that one.
        let named = fixture_directory(label);
        let base = named.canonicalize().unwrap();
        fs::create_dir_all(base.join("上级").join("工作区")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let size = Size::new(px(1100.0), px(700.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.mount_root(&Root::new::<FileLocationWorkbench>(|| ()));
        let mut keys = None;
        pump(&mut core, &mut keys);
        let shell = MOUNTED.with(|mounted| mounted.take().unwrap());
        Self {
            core,
            shell,
            keys,
            base,
            named,
            _runtime: runtime,
        }
    }

    fn folder(&self) -> std::path::PathBuf {
        self.base.join("上级").join("工作区")
    }

    fn act<T: 'static>(&mut self, action: impl FnOnce(&Rc<Shell>) -> T + 'static) -> T {
        in_shell(&mut self.core, &self.shell, action)
    }

    fn pump(&mut self) {
        pump(&mut self.core, &mut self.keys);
    }

    fn open(&mut self, name: &str, text: &str) -> Rc<Document> {
        let path = self.folder().join(name);
        if !path.exists() {
            fs::write(&path, text).unwrap();
        }
        let doc = self.act(move |shell| shell.open_canonical_with_view(path, None).unwrap());
        self.pump();
        doc
    }

    /// Close a tab and wait for the report that its handles are gone.
    fn close(&mut self, id: u64) {
        self.act(move |shell| shell.close_tab(id));
        self.released();
    }

    fn released(&self) {
        assert!(
            self.shell
                .releases
                .wait(&self.base, Duration::from_secs(10))
        );
    }

    /// Something below the folder is known to be held. If not, the message
    /// tells a ticket that was lost from one under a name that does not match.
    fn assert_held(&self, limit: Duration) {
        let [ticket, counts, here] = self.shell.releases.tickets(&self.base);
        let [_, _, as_named] = self.shell.releases.tickets(&self.named);
        assert!(
            ticket && counts && here,
            "ticket: {ticket}, counts: {counts}, in the real folder: {here}, \
             in the folder as TEMP names it: {as_named}"
        );
        assert!(!self.shell.releases.wait(&self.base, limit));
    }

    fn reopen(&mut self) {
        self.act(|shell| shell.reopen_closed_tab());
        wait_for_reopening(&mut self.core, &self.shell, &mut self.keys);
    }

    /// One attempt, the way Explorer renames. No retry: a report of release
    /// that comes too early fails the test.
    fn rename_parent(&self) -> std::io::Result<()> {
        fs::rename(self.base.join("上级"), self.base.join("改名"))
    }

    fn assert_parent_is_free(&self) {
        self.rename_parent().unwrap();
        fs::rename(self.base.join("改名"), self.base.join("上级")).unwrap();
    }

    fn finish(self) {
        let base = self.base.clone();
        drop(self);
        fs::remove_dir_all(base).unwrap();
    }
}

#[test]
fn closing_the_last_tab_reports_when_the_parent_folder_is_free() {
    let mut bench = Bench::new("rename-after-close");
    // Reopening the same file repeatedly must not leave a handle behind.
    for name in ["正文.md", "记录.txt", "正文.md"] {
        let doc = bench.open(name, "# 标题\n\n正文\n");
        assert!(bench.rename_parent().is_err(), "an open file is protected");
        bench.close(doc.id);
        bench.assert_parent_is_free();
    }
    bench.finish();
}

#[test]
fn a_shared_folder_stays_protected_until_its_last_tab_closes() {
    let mut bench = Bench::new("rename-shared");
    let second = bench.open("乙.txt", "乙");
    let first = bench.open("甲.txt", "甲");
    let split = first.clone();
    bench.act(move |shell| shell.mount_split(&split, false).unwrap());
    bench.pump();
    bench.close(second.id);
    assert!(bench.rename_parent().is_err());
    // Both panes show one document. The first close only ends the split.
    let id = first.id;
    bench.close(id);
    bench.pump();
    assert!(bench.act(|shell| shell.visible_split().is_none()));
    assert!(bench.rename_parent().is_err());
    bench.close(id);
    bench.assert_parent_is_free();
    bench.finish();
}

#[test]
fn a_background_read_does_not_hold_a_closed_file() {
    let mut bench = Bench::new("rename-during-read");
    let doc = bench.open("大稿.txt", &"第一行\n".repeat(20_000));
    let path = bench.folder().join("大稿.txt");
    fs::write(&path, "第二行\n".repeat(20_000)).unwrap();
    bench.act(|shell| {
        shell.poll_external_changes();
        assert!(shell.polling_contents.get());
    });
    bench.close(doc.id);
    bench.assert_parent_is_free();
    let deadline = Instant::now() + Duration::from_secs(10);
    while bench.shell.polling_contents.get() {
        bench.pump();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(3));
    }
    bench.assert_parent_is_free();
    bench.finish();
}

#[test]
fn closing_a_workspace_reports_when_its_parent_folder_is_free() {
    let mut bench = Bench::new("rename-workspace");
    for _ in 0..3 {
        let doc = bench.open("正文.md", "# 标题\n");
        let root = bench.folder();
        bench.act(move |shell| shell.load_window_workspace(&root, false));
        bench.pump();
        let mut gate = bench
            .shell
            .discovery_watch
            .borrow()
            .as_ref()
            .unwrap()
            .registered
            .clone();
        assert!(
            bench
                ._runtime
                .block_on(gate.wait_for(|ready| *ready))
                .is_ok()
        );
        bench.close(doc.id);
        assert!(
            bench.rename_parent().is_err(),
            "the open workspace is watched"
        );
        bench.act(|shell| shell.close_workspace());
        assert!(bench.shell.discovery_watch.borrow().is_none());
        bench.released();
        bench.assert_parent_is_free();
    }
    bench.finish();
}

#[test]
fn reopening_after_a_folder_rename_follows_the_file_and_never_its_old_path() {
    let mut bench = Bench::new("reopen-after-rename");
    let doc = bench.open("正文.txt", "原文");
    let old = bench.folder().join("正文.txt");
    let id = doc.id;
    bench.close(id);
    bench.rename_parent().unwrap();
    bench.reopen();
    let reopened = bench.act(|shell| shell.current().unwrap().path.get());
    let moved = bench.base.join("改名").join("工作区").join("正文.txt");
    assert_eq!(reopened, Some(moved));
    assert!(!old.exists() && !bench.base.join("上级").exists());
    // The reopened tab holds the file again and lets go of it again.
    assert!(fs::rename(bench.base.join("改名"), bench.base.join("再改")).is_err());
    bench.close(id);
    fs::rename(bench.base.join("改名"), bench.base.join("再改")).unwrap();
    // A file that is gone stays gone. Its text remains in the reopened tab.
    fs::remove_dir_all(bench.base.join("再改")).unwrap();
    bench.reopen();
    bench.assert_detached("原文");
    assert_eq!(fs::read_dir(&bench.base).unwrap().count(), 0);
    bench.finish();
}

impl Bench {
    /// The shown tab is a draft with `text` that nothing ties to a file.
    fn assert_detached(&mut self, text: &'static str) {
        self.act(move |shell| {
            let doc = shell.current().unwrap();
            assert_eq!(doc.source.text().unwrap(), text);
            assert_eq!(doc.path.get(), None);
            assert!(doc.needs_close_confirmation() && doc.source.is_recovered_draft());
            assert!(!doc.source.has_disk_baseline());
            assert!(!shell.tracked_file_locations.borrow().contains_key(&doc.id));
            assert!(shell.modal.get(), "the user is told");
        });
    }

    fn poll(&mut self) {
        self.act(|shell| {
            shell.modal.set(false);
            shell.poll_external_changes();
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.shell.polling_contents.get() {
            self.pump();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(3));
        }
        self.pump();
    }
}

#[test]
fn a_file_that_took_the_name_never_takes_over_the_reopened_tab() {
    for keep_original in [true, false] {
        let mut bench = Bench::new("reopen-replaced");
        let path = bench.folder().join("正文.txt");
        let doc = bench.open("正文.txt", "原文");
        bench.close(doc.id);
        if keep_original {
            fs::rename(&path, bench.folder().join("旧稿.txt")).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        fs::write(&path, "别人的文字").unwrap();
        bench.reopen();
        bench.assert_detached("原文");
        // The regular check has nothing to follow, now or later.
        bench.poll();
        fs::write(&path, "别人的新文字").unwrap();
        bench.poll();
        let text = bench.act(|shell| shell.current().unwrap().source.text().unwrap());
        assert_eq!(text, "原文");
        assert_eq!(fs::read_to_string(&path).unwrap(), "别人的新文字");
        bench.finish();
    }
}

#[test]
fn reopening_a_file_that_is_open_again_keeps_one_tab() {
    let mut bench = Bench::new("reopen-open");
    let first = bench.open("正文.txt", "原文");
    bench.close(first.id);
    let second = bench.open("正文.txt", "原文");
    assert_ne!(first.id, second.id);
    bench.reopen();
    let id = second.id;
    let paths = bench.act(move |shell| {
        assert_eq!(shell.current().unwrap().id, id);
        shell
            .docs
            .with(|docs| docs.iter().filter(|doc| doc.path.get().is_some()).count())
    });
    assert_eq!(paths, 1);
    bench.finish();
}

#[test]
fn several_reopen_requests_restore_as_many_tabs() {
    let mut bench = Bench::new("reopen-several");
    for name in ["甲.txt", "乙.txt", "丙.txt"] {
        let doc = bench.open(name, name);
        bench.close(doc.id);
    }
    bench.act(|shell| (0..3).for_each(|_| shell.reopen_closed_tab()));
    wait_for_reopening(&mut bench.core, &bench.shell, &mut bench.keys);
    let mut names = bench.act(|shell| {
        shell.docs.with(|docs| {
            docs.iter()
                .filter(|doc| doc.path.get().is_some())
                .map(|doc| doc.source.text().unwrap())
                .collect::<Vec<_>>()
        })
    });
    names.sort();
    let mut expected = ["甲.txt", "乙.txt", "丙.txt"];
    expected.sort();
    assert_eq!(names, expected);
    bench.finish();
}

/// A worker that holds something until the test lets it go on. A test that
/// fails drops this, which also ends the worker and waits for it.
struct Stuck {
    go: Option<Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Stuck {
    fn finish(&mut self) -> std::thread::Result<()> {
        drop(self.go.take());
        self.worker.take().map_or(Ok(()), |worker| worker.join())
    }
}

impl Drop for Stuck {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[test]
fn closing_a_tab_does_not_wait_for_a_check_that_holds_its_file() {
    let mut bench = Bench::new("close-during-io");
    let doc = bench.open("正文.txt", "原文");
    let pinned = bench.shell.tracked_file_locations.borrow()[&doc.id]
        .pinned
        .clone();
    // A worker asks the device for a name and gets no answer yet.
    let (locked, ready) = channel();
    let (go, wait) = channel::<()>();
    let worker = std::thread::spawn(move || {
        let _open = pinned.open.lock().unwrap();
        locked.send(()).unwrap();
        let _ = wait.recv();
    });
    let mut stuck = Stuck {
        go: Some(go),
        worker: Some(worker),
    };
    ready.recv_timeout(Duration::from_secs(10)).unwrap();
    let asked = Instant::now();
    bench.act(move |shell| shell.close_tab(doc.id));
    assert!(asked.elapsed() < Duration::from_secs(2));
    bench.assert_held(Duration::from_millis(50));
    assert!(bench.rename_parent().is_err(), "no report, no promise");
    stuck.finish().unwrap();
    bench.released();
    bench.assert_parent_is_free();
    bench.finish();
}

#[test]
fn a_file_opened_under_another_name_is_released_and_checked_in_its_real_folder() {
    let mut bench = Bench::new("other-names");
    let real = bench.folder().join("正文 with a long name.txt");
    fs::write(&real, "原文").unwrap();
    // Beside the folder that is renamed, so the link itself is not in the way.
    let link = bench.base.join("别名");
    let plain = |path: &Path| path.to_string_lossy().replacen(r"\\?\", "", 1);
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([plain(&link), plain(&bench.folder())])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let mut names = vec![link.join(real.file_name().unwrap())];
    // Not every volume has short names.
    names.extend(short_name(&real));
    for name in names {
        let path = name.clone();
        let doc = bench.act(move |shell| shell.open_canonical_with_view(path, None).unwrap());
        bench.pump();
        let place = bench.shell.place_of(doc.id, &name);
        assert!(save_status::same_path(&place, &real));
        bench.poll();
        let pinned = bench.shell.tracked_file_locations.borrow()[&doc.id]
            .pinned
            .clone();
        let (locked, ready) = channel();
        let (go, wait) = channel::<()>();
        let worker = std::thread::spawn(move || {
            let _open = pinned.open.lock().unwrap();
            locked.send(()).unwrap();
            let _ = wait.recv();
        });
        let mut stuck = Stuck {
            go: Some(go),
            worker: Some(worker),
        };
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        let id = doc.id;
        bench.act(move |shell| shell.close_tab(id));
        bench.assert_held(Duration::from_millis(50));
        stuck.finish().unwrap();
        bench.released();
        bench.assert_parent_is_free();

        let mut check = hold_check(&mut bench);
        bench.act(|shell| shell.reopen_closed_tab());
        bench.pump();
        check.started();
        bench.assert_held(Duration::ZERO);
        check.finish();
        let (core, keys) = (&mut bench.core, &mut bench.keys);
        wait_for_reopening(core, &bench.shell, keys);
        let shown = bench.act(|shell| shell.current().unwrap().path.get());
        assert_eq!(shown, Some(name));
        bench.close(id);
        bench.assert_parent_is_free();
        bench.act(|shell| drop(shell.closed.borrow_mut().pop()));
    }
    fs::remove_dir(link).unwrap();
    bench.finish();
}

#[test]
fn a_closed_note_with_pictures_frees_the_parent_folder() {
    let mut bench = Bench::new("rename-pictures");
    let picture = bench.folder().join("图.svg");
    fs::write(
        &picture,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"/>"#,
    )
    .unwrap();
    let doc = bench.open("图文.md", "![[图.svg]]\n\n![说明](图.svg)\n");
    bench.act({
        let doc = doc.clone();
        move |_| {
            if !doc.displayed_rich() {
                doc.gate.to_rich();
            }
            assert!(doc.displayed_rich());
        }
    });
    let until = Instant::now() + Duration::from_millis(300);
    while Instant::now() < until {
        bench.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    bench.close(doc.id);
    bench.assert_parent_is_free();
    bench.finish();
}

/// Texzi's folder replacement, down to the record it leaves.
fn replace_as_texzi(bench: &mut Bench, path: &Path, from: SaveFileIdentity, text: &str) {
    let source = FileSource::open_for_writeback(path).unwrap();
    let before = fs::read(path).unwrap();
    let next = text.as_bytes();
    let wrote = save::write_from(path, next, Some(&source), path, &source, &before)
        .unwrap()
        .expect("the volume reports identities");
    let version = FileSource::open(path).unwrap().version().unwrap();
    assert_eq!(version.identity(), wrote);
    bench.act(move |shell| shell.folder_replace.record_publish(from, version));
}

fn identity(path: &Path) -> SaveFileIdentity {
    FileSource::open(path).unwrap().save_identity().unwrap()
}

#[test]
fn a_clean_tab_follows_texzis_own_replacements_and_no_one_elses() {
    let mut bench = Bench::new("reopen-published");
    let path = bench.folder().join("正文.txt");

    // Replaced twice since the tab closed: it shows the result, bound to it.
    let doc = bench.open("正文.txt", "原文");
    let first = identity(&path);
    bench.close(doc.id);
    replace_as_texzi(&mut bench, &path, first, "替换一");
    let second = identity(&path);
    replace_as_texzi(&mut bench, &path, second, "替换二");
    let expected = path.clone();
    bench.reopen();
    let id = bench.act(move |shell| {
        let doc = shell.current().unwrap();
        assert_eq!(doc.source.text().unwrap(), "替换二");
        assert_eq!(doc.path.get(), Some(expected));
        assert!(!doc.source.is_dirty().unwrap() && !shell.modal.get());
        doc.id
    });

    // The name was written by Texzi before. That says nothing about the file
    // another program puts there now, before or after one more replacement.
    bench.close(id);
    fs::remove_file(&path).unwrap();
    fs::write(&path, "别人的文字").unwrap();
    bench.reopen();
    bench.assert_detached("替换二");
    bench.act(|shell| shell.modal.set(false));

    let doc = bench.open("另一篇.txt", "另一篇");
    let path = bench.folder().join("另一篇.txt");
    bench.close(doc.id);
    fs::remove_file(&path).unwrap();
    fs::write(&path, "别人的文字").unwrap();
    let stranger = identity(&path);
    replace_as_texzi(&mut bench, &path, stranger, "改过的别人的文字");
    bench.reopen();
    bench.assert_detached("另一篇");
    bench.finish();
}

#[test]
fn a_later_version_of_a_published_file_is_not_the_published_one() {
    let mut bench = Bench::new("reopen-version");
    let path = bench.folder().join("正文.txt");
    let doc = bench.open("正文.txt", "原文");
    let first = identity(&path);
    bench.close(doc.id);
    replace_as_texzi(&mut bench, &path, first, "替换");
    // Same file, other bytes, written in place by another program.
    fs::write(&path, "别人接着改的文字").unwrap();
    bench.reopen();
    bench.assert_detached("原文");
    bench.finish();
}

#[test]
fn a_stranger_that_took_the_name_during_a_save_is_never_the_saved_file() {
    // The save has ended with the file it wrote. Before Texzi opens the name to
    // pin it, another program puts a file of its own there.
    for forced in [false, true] {
        let mut bench = Bench::new("reopen-save-race");
        let doc = bench.open("正文.txt", "原文");
        let path = bench.folder().join("正文.txt");
        let written = identity(&path);
        fs::rename(&path, bench.folder().join("旧稿.txt")).unwrap();
        fs::write(&path, "别人的文字").unwrap();
        let (saved, named) = (doc.clone(), path.clone());
        bench.act(move |shell| {
            assert_eq!(saved.source.save_baseline_identity(), Some(written));
            shell.record_save(&saved, &named, None, false);
            // The stranger is not taken for the saved file in the first place.
            assert!(
                !shell
                    .tracked_file_locations
                    .borrow()
                    .contains_key(&saved.id)
            );
            if forced {
                // Nor does a pin that got there some other way prove anything.
                let pin = FileLocation::pin(&named).unwrap();
                shell.track_file_location(saved.id, &named, Some(pin));
            }
        });
        bench.close(doc.id);
        bench.reopen();
        bench.assert_detached("原文");
        bench.poll();
        let text = bench.act(|shell| shell.current().unwrap().source.text().unwrap());
        assert_eq!(text, "原文");
        assert_eq!(fs::read_to_string(&path).unwrap(), "别人的文字");
        bench.finish();
    }
}

#[test]
fn a_tab_waits_for_the_folder_that_its_file_has_moved_into() {
    let mut bench = Bench::new("reopen-into-move");
    let doc = bench.open("正文.txt", "原文");
    let old = bench.folder().join("正文.txt");
    let volume = bench.shell.tracked_file_locations.borrow()[&doc.id]
        .pinned
        .identity()
        .volume();
    bench.close(doc.id);
    let target = bench.base.join("目标");
    fs::create_dir(&target).unwrap();
    fs::rename(&old, target.join("正文.txt")).unwrap();
    // This window is already moving that folder when the tab comes back.
    let releases = bench.shell.releases.clone();
    let moving = releases.claim(&target, volume, Duration::ZERO).unwrap();
    bench.act(|shell| shell.reopen_closed_tab());
    let away = target.with_file_name("别处");
    let until = Instant::now() + Duration::from_millis(400);
    while Instant::now() < until {
        bench.pump();
        // Nothing below it is open at any moment, so each move succeeds.
        fs::rename(&target, &away).unwrap();
        fs::rename(&away, &target).unwrap();
        std::thread::sleep(Duration::from_millis(3));
    }
    // Still being asked about: neither shown nor turned into a draft.
    assert!(bench.shell.reopening.get().is_some());
    assert!(!bench.shell.modal.get(), "no draft, no question");
    let id = doc.id;
    assert!(
        !bench.act(move |shell| { shell.docs.with(|docs| docs.iter().any(|doc| doc.id == id)) })
    );
    drop(moving);
    let (core, keys) = (&mut bench.core, &mut bench.keys);
    wait_for_reopening(core, &bench.shell, keys);
    let path = bench.act(|shell| shell.current().unwrap().path.get());
    assert_eq!(path, Some(target.join("正文.txt")));
    bench.finish();
}

#[test]
fn a_stuck_search_on_another_volume_costs_no_tab_its_file() {
    let mut bench = Bench::new("reopen-other-volume");
    let doc = bench.open("正文.txt", "原文");
    let (id, path) = (doc.id, bench.folder().join("正文.txt"));
    bench.close(id);
    let dead = Path::new(r"\\失联\稿件\一.txt");
    let stuck = bench.shell.releases.check(dead).unwrap();
    assert!(stuck.follow(Volume::Wide(1)));
    let asked = Instant::now();
    bench.reopen();
    assert!(asked.elapsed() < Duration::from_secs(2));
    bench.act(move |shell| {
        let doc = shell.current().unwrap();
        assert_eq!((doc.id, doc.path.get()), (id, Some(path)));
        assert!(!shell.modal.get());
    });
    bench.finish();
}

#[test]
fn an_imported_large_file_is_the_one_the_worker_checked() {
    let mut bench = Bench::new("import-handover");
    let line = "一行普通的文字，用来凑足长度。\n";
    let count = super::super::LARGE_BYTES as usize / line.len() + 1;
    let path = bench.folder().join("大稿.txt");
    fs::write(&path, line.repeat(count)).unwrap();
    // After the worker's answer, before the UI hears of it, the name goes to
    // another file.
    let (swapped, aside) = (path.clone(), bench.folder().join("旧稿.txt"));
    bench.act(move |shell| {
        shell.disk_probe.replace(Some(Box::new(move |stage| {
            assert!(stage == Stage::After);
            fs::rename(&swapped, &aside).unwrap();
            fs::write(&swapped, "别人的文字").unwrap();
        })));
    });
    let doc = bench.open("大稿.txt", "");
    assert!(doc.large.is_some());
    let id = doc.id;
    let opened = OPENED_HERE.get();
    let importing = doc.clone();
    bench.act(move |shell| shell.import_without_a_frame(&importing));
    let deadline = Instant::now() + Duration::from_secs(40);
    let imported = loop {
        bench.pump();
        let current = bench.act(move |shell| {
            shell
                .docs
                .with(|docs| docs.iter().find(|doc| doc.id == id).cloned().unwrap())
        });
        if current.large.is_none() {
            break current;
        }
        if Instant::now() > deadline {
            let status = bench.act(move |_| current.large.as_ref().unwrap().status());
            panic!("the import did not finish: {status}");
        }
        std::thread::sleep(Duration::from_millis(3));
    };
    assert_eq!(OPENED_HERE.get(), opened, "the UI thread opened nothing");
    let length = (line.len() * count) as u64;
    bench.act(move |shell| {
        assert_eq!(imported.source.disk_len(), length);
        assert!(imported.path.get().is_some());
        let tracked = shell.tracked_file_locations.borrow();
        let pin = &tracked[&imported.id].pinned;
        assert!(pin.is(imported.source.save_baseline_identity().unwrap()));
        assert!(!pin.still_identifies(&path), "the pin is the read file");
    });
    drop(doc);
    bench.finish();
}

/// A check that waits for the test before it asks the disk. A test that fails
/// drops this, which also ends the check and waits for its worker.
struct HeldCheck {
    ready: Receiver<()>,
    go: Option<Sender<()>>,
    // Nothing is ever sent. It closes when the worker is through.
    done: Receiver<()>,
}

impl HeldCheck {
    fn started(&self) {
        self.ready.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    fn finish(&mut self) {
        if self.go.take().is_some() {
            let _ = self.done.recv_timeout(Duration::from_secs(10));
        }
    }
}

impl Drop for HeldCheck {
    fn drop(&mut self) {
        self.finish();
    }
}

fn hold_check(bench: &mut Bench) -> HeldCheck {
    let (started, ready) = channel();
    let (go, wait) = channel::<()>();
    let (working, done) = channel::<()>();
    bench.act(move |shell| {
        shell.disk_probe.replace(Some(Box::new(move |stage| {
            let _working = &working;
            if stage == Stage::Before {
                started.send(()).unwrap();
                let _ = wait.recv();
            }
        })));
    });
    HeldCheck {
        ready,
        go: Some(go),
        done,
    }
}

#[test]
fn a_check_past_its_limit_holds_the_folder_and_never_publishes() {
    let mut bench = Bench::new("reopen-late");
    let doc = bench.open("正文.txt", "原文");
    bench.close(doc.id);
    let mut check = hold_check(&mut bench);
    bench.act(|shell| shell.reopen_closed_tab());
    bench.pump();
    check.started();
    bench.assert_held(Duration::ZERO);
    let (core, keys) = (&mut bench.core, &mut bench.keys);
    wait_for_reopening(core, &bench.shell, keys);
    bench.assert_detached("原文");
    // The user has the text. The worker still counts, for as long as it runs.
    bench.assert_held(Duration::from_millis(50));
    let count = bench.act(|shell| shell.docs.with(Vec::len));
    check.finish();
    bench.released();
    for _ in 0..5 {
        bench.pump();
    }
    bench.assert_detached("原文");
    assert_eq!(bench.act(|shell| shell.docs.with(Vec::len)), count);
    bench.assert_parent_is_free();
    bench.finish();
}

#[test]
fn reopening_waits_for_an_open_question_and_ends_with_the_window() {
    let mut bench = Bench::new("reopen-modal");
    for close_window in [false, true] {
        let doc = bench.open("正文.txt", "原文");
        let id = doc.id;
        bench.close(id);
        let mut check = hold_check(&mut bench);
        bench.act(|shell| shell.reopen_closed_tab());
        bench.pump();
        check.started();
        // A question about the present tabs opens during the check.
        bench.act(|shell| shell.modal.set(true));
        check.finish();
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            bench.pump();
            std::thread::sleep(Duration::from_millis(3));
        }
        let listed =
            move |shell: &Rc<Shell>| shell.docs.with(|docs| docs.iter().any(|doc| doc.id == id));
        assert!(!bench.act(listed));
        assert_eq!(bench.shell.closed.borrow().len(), 1);
        // The answer was not kept: nothing holds the folder meanwhile.
        bench.released();
        bench.assert_parent_is_free();
        bench.act(move |shell| {
            shell.leaving.set(close_window);
            shell.modal.set(false);
        });
        let (core, keys) = (&mut bench.core, &mut bench.keys);
        wait_for_reopening(core, &bench.shell, keys);
        assert_eq!(bench.act(listed), !close_window);
        if !close_window {
            bench.act(move |shell| {
                let doc = shell.current().unwrap();
                assert_eq!((doc.id, doc.path.get().is_some()), (id, true));
            });
            bench.close(id);
            bench.act(|shell| drop(shell.closed.borrow_mut().pop()));
        }
    }
    bench.finish();
}

#[test]
fn detached_drafts_come_back_one_question_at_a_time() {
    let mut bench = Bench::new("reopen-questions");
    for name in ["甲.txt", "乙.txt"] {
        let doc = bench.open(name, name);
        bench.close(doc.id);
        fs::remove_file(bench.folder().join(name)).unwrap();
    }
    bench.act(|shell| (0..2).for_each(|_| shell.reopen_closed_tab()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !bench.shell.modal.get() {
        assert!(Instant::now() < deadline);
        bench.pump();
    }
    for _ in 0..40 {
        bench.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    bench.assert_detached("乙.txt");
    assert_eq!(bench.shell.closed.borrow().len(), 1);
    bench.act(|shell| shell.modal.set(false));
    let (core, keys) = (&mut bench.core, &mut bench.keys);
    wait_for_reopening(core, &bench.shell, keys);
    bench.assert_detached("甲.txt");
    bench.finish();
}

#[test]
fn the_ui_shows_what_the_worker_opened_and_never_asks_the_path_again() {
    // A tab without text, a clean tab replaced by Texzi, and a plain reopen.
    for case in 0..3 {
        let mut bench = Bench::new("reopen-handover");
        let path = bench.folder().join("正文.txt");
        let doc = bench.open("正文.txt", "原文");
        let first = identity(&path);
        bench.close(doc.id);
        let expected = match case {
            0 => {
                let path = path.clone();
                bench.act(move |shell| {
                    shell.closed.replace(vec![ClosedTab::File(path)]);
                });
                "原文"
            }
            1 => {
                replace_as_texzi(&mut bench, &path, first, "替换");
                "替换"
            }
            _ => "原文",
        };
        // After the check, before the UI hears of it, the name changes hands.
        let (swapped, aside) = (path.clone(), bench.folder().join("旧稿.txt"));
        let (done, ready) = channel();
        bench.act(move |shell| {
            shell.disk_probe.replace(Some(Box::new(move |stage| {
                if stage == Stage::After {
                    fs::rename(&swapped, &aside).unwrap();
                    fs::write(&swapped, "别人的文字").unwrap();
                    done.send(()).unwrap();
                }
            })));
        });
        bench.reopen();
        ready.try_recv().unwrap();
        bench.act(move |shell| {
            let doc = shell.current().unwrap();
            assert_eq!(doc.source.text().unwrap(), expected, "case {case}");
            let tracked = shell.tracked_file_locations.borrow();
            let pin = &tracked[&doc.id].pinned;
            assert!(!pin.still_identifies(&path), "the pin is the checked file");
        });
        bench.finish();
    }
}
