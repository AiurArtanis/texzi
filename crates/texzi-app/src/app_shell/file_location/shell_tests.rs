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
fn shell_retains_open_file_identity_across_alias_close_reopen_and_move() {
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
    assert!(Arc::ptr_eq(
        &pinned,
        &shell.tracked_file_locations.borrow()[&doc.id].pinned
    ));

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
        assert!(Arc::ptr_eq(
            &pinned,
            &shell.tracked_file_locations.borrow()[&reopened.id].pinned
        ));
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
