use super::super::{ClosedTab, Document, Shell, render_shell, save_status};
use super::fixture_directory;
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
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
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
    _runtime: tokio::runtime::Runtime,
}

impl Bench {
    /// `base/上级/工作区` is the folder a test opens files in.
    fn new(label: &str) -> Self {
        let base = fixture_directory(label);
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
            _runtime: runtime,
        }
    }

    fn folder(&self) -> std::path::PathBuf {
        self.base
            .join("上级")
            .join("工作区")
            .canonicalize()
            .unwrap()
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

    /// One attempt, the way Explorer renames. No retry and no wait.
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
fn closing_the_last_tab_frees_the_parent_folder_at_once() {
    let mut bench = Bench::new("rename-after-close");
    // Reopening the same file repeatedly must not leave a handle behind.
    for name in ["正文.md", "记录.txt", "正文.md"] {
        let doc = bench.open(name, "# 标题\n\n正文\n");
        assert!(bench.rename_parent().is_err(), "an open file is protected");
        bench.act(move |shell| shell.close_tab(doc.id));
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
    bench.act(move |shell| shell.close_tab(second.id));
    assert!(bench.rename_parent().is_err());
    // Both panes show one document. The first close only ends the split.
    let id = first.id;
    bench.act(move |shell| shell.close_tab(id));
    bench.pump();
    assert!(bench.act(|shell| shell.visible_split().is_none()));
    assert!(bench.rename_parent().is_err());
    bench.act(move |shell| shell.close_tab(id));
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
    bench.act(move |shell| shell.close_tab(doc.id));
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
fn closing_a_workspace_frees_its_parent_folder_at_once() {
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
        bench.act(move |shell| shell.close_tab(doc.id));
        assert!(
            bench.rename_parent().is_err(),
            "the open workspace is watched"
        );
        bench.act(|shell| shell.close_workspace());
        assert!(bench.shell.discovery_watch.borrow().is_none());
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
    bench.act(move |shell| shell.close_tab(id));
    bench.rename_parent().unwrap();
    bench.act(|shell| shell.reopen_closed_tab());
    bench.pump();
    let reopened = bench.act(|shell| shell.current().unwrap().path.get());
    let moved = bench.base.join("改名").join("工作区").join("正文.txt");
    assert_eq!(reopened, Some(moved.canonicalize().unwrap()));
    assert!(!old.exists() && !bench.base.join("上级").exists());
    // The reopened tab holds the file again and lets go of it again.
    assert!(fs::rename(bench.base.join("改名"), bench.base.join("再改")).is_err());
    bench.act(move |shell| shell.close_tab(id));
    fs::rename(bench.base.join("改名"), bench.base.join("再改")).unwrap();
    // A file that is gone stays gone. Its text remains in the reopened tab.
    fs::remove_dir_all(bench.base.join("再改")).unwrap();
    bench.act(|shell| shell.reopen_closed_tab());
    bench.pump();
    let text = bench.act(|shell| shell.current().unwrap().source.text().unwrap());
    assert_eq!(text, "原文");
    assert_eq!(fs::read_dir(&bench.base).unwrap().count(), 0);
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
    bench.act(move |shell| shell.close_tab(doc.id));
    bench.assert_parent_is_free();
    bench.finish();
}
