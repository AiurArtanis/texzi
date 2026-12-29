use super::*;
use crate::app_shell::reading_column_tests::{inspect, settle_layout};
use nsh_core::{
    ApproxTextEngine, Command, Core, MountItem, PointerType, ROOT_ID, TouchEvent, TouchPhase,
    TouchPoint,
    element::{Environment, Root},
    platform::{Idiom, InputModality, Os},
    tailwind::state::FOCUSED,
};
use std::{collections::BTreeMap, fs, time::SystemTime};

thread_local! {
    static WORKBENCH: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
}

#[component]
fn BookshelfWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    shell
        .settings
        .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()));
    shell.add_with_mode(
        NativeView::fixture("仍打开的书架稿"),
        Some(r"C:\texzi-test\bookshelf.md".into()),
        Some(false),
    );
    WORKBENCH.set(Some(shell.clone()));
    render_shell(shell)
}

fn near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 1.1,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn bookshelf_drag_changes_only_the_split_and_keeps_the_settings_tab_in_place() {
    const SLOTS: [&str; 4] = [
        "texzi.bookshelf.desk",
        "texzi.bookshelf.divider",
        "texzi.bookshelf.library",
        "texzi.bookshelf.add",
    ];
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
        ..Default::default()
    });
    core.set_input_modality(InputModality::Pointer);
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(
        &Root::new::<BookshelfWorkbench>(|| ()).tokens(crate::origami::initial_tokens()),
    );
    let mut slots = BTreeMap::new();
    let mut parents = BTreeMap::new();
    let mut settings_tab = None;
    let mut settle = |core: &mut Core<ApproxTextEngine>| {
        settle_layout(core, |item| match item {
            MountItem::ViewProps { id, props } => {
                if let Some(slot) = SLOTS
                    .into_iter()
                    .find(|slot| props.test_id.as_deref() == Some(*slot))
                {
                    slots.insert(slot, id);
                }
                if props.accessibility.label.as_deref() == Some("设置标签") {
                    settings_tab = Some(id);
                }
            }
            MountItem::Insert { parent, child, .. } => {
                parents.insert(child, parent);
            }
            MountItem::Delete { id } => {
                parents.remove(&id);
                slots.retain(|_, current| *current != id);
                if settings_tab == Some(id) {
                    settings_tab = None;
                }
            }
            _ => {}
        });
        (SLOTS.map(|slot| slots[slot]), parents.clone(), settings_tab)
    };
    let ([desk, grip, library, add], parent_of, _) = settle(&mut core);
    let shell = WORKBENCH.take().unwrap();
    let doc = inspect(&mut core, {
        let shell = shell.clone();
        move || shell.primary().unwrap()
    });
    let height = |core: &Core<ApproxTextEngine>, id| core.measure(id).unwrap().frame.size.height.0;
    let outer = parent_of[&parent_of[&parent_of[&desk]]];
    near(
        core.measure(desk).unwrap().page.y.0 - core.measure(outer).unwrap().page.y.0,
        8.0,
    );
    let button = core.measure(add).unwrap();
    let panel = core.measure(desk).unwrap();
    near(button.frame.size.width.0, 28.0);
    near(button.frame.size.height.0, 28.0);
    assert!(panel.page.x.0 + panel.frame.size.width.0 - button.page.x.0 >= 44.0);
    assert!(panel.page.y.0 + panel.frame.size.height.0 - button.page.y.0 >= 36.0);
    let upper = height(&core, desk);
    let total = upper + height(&core, library);
    near(height(&core, grip), HANDLE);
    near(upper, total * 0.38);
    let band = core.measure(grip).unwrap();
    let start = point(band.page.x + px(30.0), band.page.y + px(7.0));
    let mut route = vec![grip];
    while let Some(parent) = parent_of.get(route.last().unwrap()) {
        route.push(*parent);
    }
    for (phase, delta, when) in [
        (TouchPhase::Start, 0.0, 0.0),
        (TouchPhase::Move, 68.0, 16.0),
        (TouchPhase::End, 78.0, 32.0),
    ] {
        let page = point(start.x, start.y + px(delta));
        let current = core.measure(grip).unwrap().page;
        core.component_event(
            ROOT_ID,
            EventKind::Touch,
            &EventPayload::Touch(Box::new(TouchEvent {
                phase,
                timestamp: when,
                points: vec![TouchPoint {
                    id: 1,
                    target: grip,
                    path: route.clone(),
                    page,
                    location: point(page.x - current.x, page.y - current.y),
                    changed: true,
                    pointer_type: PointerType::Mouse,
                    pressure: TouchPoint::default_pressure(phase, true),
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                }],
                modifiers: Default::default(),
                activated: None,
            })),
        );
        assert_eq!(settle(&mut core).0, [desk, grip, library, add]);
        near(height(&core, desk), upper + delta);
        let saved = inspect(&mut core, {
            let shell = shell.clone();
            move || {
                shell
                    .settings
                    .effective(settings::BOOKSHELF_DESK_SHARE, None)
                    .0
                    .as_i64()
                    .unwrap()
            }
        });
        if phase == TouchPhase::End {
            let expected = ((upper + delta) / total * 1000.0).round() as i64;
            assert!((saved - expected).abs() <= 1);
        } else {
            assert_eq!(saved, 380);
        }
    }
    let resized = height(&core, desk);
    inspect(&mut core, {
        let shell = shell.clone();
        move || shell.show_settings()
    });
    let (nodes, _, settings) = settle(&mut core);
    assert_eq!(nodes, [desk, grip, library, add]);
    assert!(settings.is_some());
    near(height(&core, desk), resized);
    inspect(&mut core, move || {
        assert!(shell.settings_active());
        assert!(Rc::ptr_eq(&shell.primary().unwrap(), &doc));
    });
}

#[test]
fn bookshelf_directory_press_keeps_focus_and_new_file_reveals_only_on_focused_row() {
    exercise_directory_row(false);
}

#[test]
fn focused_directory_creates_and_opens_the_file_from_its_own_save_request() {
    exercise_directory_row(true);
}

fn exercise_directory_row(create: bool) {
    const NEW: &str = "新建 QA71.txt";
    const FOLDER: &str = "QA71-folder";
    const NEIGHBOR: &str = "QA71-neighbor";
    const CHILD: &str = "QA71-inside.md";
    const CREATE: &str = "在 QA71-folder 中新建文件";
    const NEIGHBOR_CREATE: &str = "在 QA71-neighbor 中新建文件";

    struct Workspace(PathBuf);
    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join(FOLDER).join(NEW));
            let _ = fs::remove_file(self.0.join(NEIGHBOR).join(NEW));
            let _ = fs::remove_file(self.0.join(FOLDER).join(CHILD));
            let _ = fs::remove_dir(self.0.join(FOLDER));
            let _ = fs::remove_dir(self.0.join(NEIGHBOR));
            let _ = fs::remove_dir(&self.0);
        }
    }

    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap();
    let root = std::env::temp_dir().join(format!(
        "texzi-bookshelf-qa71-{}-{}",
        std::process::id(),
        now.as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let workspace = Workspace(root);
    let folder = workspace.0.join(FOLDER);
    let neighbor = workspace.0.join(NEIGHBOR);
    let child = folder.join(CHILD);
    fs::create_dir(&folder).unwrap();
    fs::create_dir(&neighbor).unwrap();
    fs::write(&child, b"# QA71 child\n").unwrap();
    if create {
        fs::write(neighbor.join(NEW), b"other folder\r\n").unwrap();
    }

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
        file_requests: create,
        reduce_motion: true,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(
        &Root::new::<BookshelfWorkbench>(|| ()).tokens(crate::origami::initial_tokens()),
    );
    settle_layout(&mut core, |_| {});
    let shell = WORKBENCH.take().unwrap();
    let doc = inspect(&mut core, {
        let shell = shell.clone();
        let root = workspace.0.clone();
        move || {
            if create {
                assert!(shell.settings.apply(
                    settings::DEFAULT_ENCODING,
                    None,
                    Some("utf-8".into())
                ));
            }
            shell.open_folder(&root);
            shell.focus_active_page();
            shell.primary().unwrap()
        }
    });

    let mut nodes = BTreeMap::new();
    let mut parents = BTreeMap::new();
    let mut opacity = BTreeMap::new();
    let mut observe = |core: &mut Core<ApproxTextEngine>| {
        let mut focus = Vec::new();
        let mut file_request = false;
        settle_layout(core, |item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.role == AccessibilityRole::Button =>
            {
                if let Some(label) = [FOLDER, CREATE, NEIGHBOR_CREATE, CHILD]
                    .into_iter()
                    .find(|label| props.accessibility.label.as_deref() == Some(*label))
                {
                    nodes.insert(label, id);
                }
            }
            MountItem::Insert { child, parent, .. } => {
                parents.insert(child, parent);
            }
            MountItem::Remove { id } | MountItem::Delete { id } => {
                parents.remove(&id);
            }
            MountItem::ViewStyle { id, style } => {
                opacity.insert(id, style.opacity);
            }
            MountItem::Command {
                id,
                command: command @ (Command::Focus | Command::Blur),
            } => {
                focus.push((id, command));
            }
            MountItem::Command {
                command: Command::FileRequest { .. },
                ..
            } => file_request = true,
            _ => {}
        });
        let [disclosure, create, neighbor_create] =
            [FOLDER, CREATE, NEIGHBOR_CREATE].map(|label| nodes[label]);
        let row = parents[&disclosure];
        assert_eq!(parents[&create], row);
        assert_ne!(parents[&neighbor_create], row);
        let child_mounted = nodes.get(CHILD).is_some_and(|id| parents.contains_key(id));
        assert!(!file_request);
        (
            [row, disclosure, create, neighbor_create],
            [opacity[&create], opacity[&neighbor_create]],
            child_mounted,
            focus,
        )
    };

    let (mut ids, plus, child_mounted, focus) = observe(&mut core);
    let directory = core.measure(ids[1]).unwrap();
    let create_button = core.measure(ids[2]).unwrap();
    let neighbor_button = core.measure(ids[3]).unwrap();
    near(directory.frame.size.height.0, 24.);
    near(
        (neighbor_button.page.y.0 - create_button.page.y.0).abs(),
        25.,
    );
    assert_eq!(plus, [0.0, 0.0]);
    assert!(!child_mounted);
    let [(editor, Command::Focus)] = focus.as_slice() else {
        panic!("expected one focus request for the already open editor, got {focus:?}");
    };
    core.set_states(*editor, FOCUSED);
    assert_eq!(observe(&mut core), (ids, [0.0, 0.0], false, vec![]));
    for expanded in [true, false] {
        let [_, disclosure, _, _] = ids;
        assert!(core.component_event(disclosure, EventKind::Press, &EventPayload::None));
        // Expansion rebuilds the folder region. Resolve the same directory
        // by its label and row ancestry before addressing it again.
        let (mounted, plus, child_mounted, focus) = observe(&mut core);
        ids = mounted;
        assert_eq!((plus, child_mounted), ([0.0, 0.0], expanded));
        assert!(focus.is_empty(), "directory press changed focus: {focus:?}");
    }

    let [_, disclosure, _, _] = ids;
    // Report focus on the disclosure; Core derives focus-within for its row.
    core.set_input_modality(InputModality::Keyboard);
    core.set_states(*editor, 0);
    core.set_states(disclosure, FOCUSED);
    assert_eq!(observe(&mut core), (ids, [1.0, 0.0], false, vec![]));
    if create {
        use file_location::FileIdentity;
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

        let identity = |path: &Path| {
            let file = fs::File::options()
                .read(true)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)
                .unwrap();
            FileIdentity::of(&file).unwrap()
        };
        let other = neighbor.join(NEW);
        let protected = [&folder, &neighbor, &child, &other];
        let original = protected.map(|path| identity(path));
        let destination = folder.canonicalize().unwrap().join(NEW);
        let button = ids[2];
        let bounds = core.measure(button).unwrap();
        assert!(bounds.frame.size.width.0 > 0.0 && bounds.frame.size.height.0 > 0.0);
        assert!(bounds.page.x >= px(0.0) && bounds.page.x + bounds.frame.size.width <= size.width);
        assert!(
            bounds.page.y >= px(0.0) && bounds.page.y + bounds.frame.size.height <= size.height
        );
        let before = inspect(&mut core, {
            let shell = shell.clone();
            move || {
                assert!(Rc::ptr_eq(&shell.current().unwrap(), &doc));
                shell.docs.get()
            }
        });
        assert!(core.component_event(button, EventKind::Press, &EventPayload::None));
        answer_create_request(&mut core, shell, before, destination.clone());
        assert_eq!(protected.map(|path| identity(path)), original);
        assert!(!original.contains(&identity(&destination)));
        assert_eq!(fs::read(&child).unwrap(), b"# QA71 child\n");
        assert_eq!(fs::read(other).unwrap(), b"other folder\r\n");
        assert_eq!(fs::read_dir(&workspace.0).unwrap().count(), 2);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        assert_eq!(fs::read_dir(&neighbor).unwrap().count(), 1);
        return;
    }
    core.set_states(disclosure, 0);
    core.set_states(*editor, FOCUSED);
    assert_eq!(observe(&mut core), (ids, [0.0, 0.0], false, vec![]));

    inspect(&mut core, move || {
        assert!(Rc::ptr_eq(&shell.current().unwrap(), &doc))
    });
    assert_eq!(fs::read_dir(&workspace.0).unwrap().count(), 2);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&neighbor).unwrap().count(), 0);
    assert_eq!(fs::read(&child).unwrap(), b"# QA71 child\n");
}

fn answer_create_request(
    core: &mut Core<ApproxTextEngine>,
    shell: Rc<Shell>,
    previous: Vec<Rc<Document>>,
    destination: PathBuf,
) {
    use nsh_core::file_dialog::FileRequest;
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(12);
    let mut request = None;
    loop {
        settle_layout(core, |item| match item {
            MountItem::Command {
                command:
                    Command::FileRequest {
                        id,
                        request: payload,
                    },
                ..
            } => {
                assert!(request.is_none(), "duplicate picker");
                let FileRequest::SaveDialog(dialog) = *payload else {
                    panic!("expected SaveDialog")
                };
                assert_eq!(dialog.directory.as_deref(), destination.parent());
                assert_eq!(dialog.title.as_deref(), Some("在书库目录中新建文件"));
                assert_eq!(dialog.button_label.as_deref(), Some("创建"));
                request = Some(id);
            }
            _ => {}
        });
        let Some(id) = request else {
            assert!(Instant::now() < deadline, "no create request");
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        assert!(!destination.try_exists().unwrap());
        // Only the native chooser is replaced. Delivery, directory checks,
        // create-only save and binding all run in the mounted workbench.
        assert!(core.component_event(
            ROOT_ID,
            EventKind::FileRequest,
            &EventPayload::file_answer(id, vec![destination.clone()])
        ));
        break;
    }
    let mut last_focus = None;
    let mut completed = false;
    loop {
        settle_layout(core, |item| match item {
            MountItem::Command {
                command: Command::FileRequest { .. },
                ..
            } => panic!("unexpected second picker"),
            MountItem::Command {
                id,
                command: Command::Focus,
                ..
            } => last_focus = Some(id),
            _ => {}
        });
        if completed {
            break;
        }
        completed = inspect(core, {
            let shell = shell.clone();
            move || !shell.saving_explicitly.get() && shell.last_save_receipt.get().is_some()
        });
        if completed {
            continue;
        }
        assert!(Instant::now() < deadline, "no creation receipt");
        std::thread::sleep(Duration::from_millis(5));
    }
    let input = last_focus.expect("new editor focus");
    assert!(core.measure(input).is_some());
    assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
    assert!(fs::read(&destination).unwrap().is_empty());
    inspect(core, move || {
        let opened = shell.current().unwrap();
        let docs = shell.docs.get();
        eprintln!("QA71 documents {} -> {}", previous.len(), docs.len());
        assert_eq!(docs.len(), previous.len() + 1);
        assert!(
            previous
                .iter()
                .all(|old| docs.iter().any(|doc| Rc::ptr_eq(doc, old)))
        );
        assert!(previous.iter().all(|old| !Rc::ptr_eq(old, &opened)));
        assert!(docs.iter().any(|doc| Rc::ptr_eq(doc, &opened)));
        assert_eq!(opened.path.get(), Some(destination.clone()));
        assert!(!opened.displayed_rich());
        assert_eq!(opened.editing_focus.get(), Some(false));
        assert!(!opened.source.is_dirty().unwrap());
        let (format, bytes) = opened.source.recovery_format();
        assert_eq!(format.encoding, texzi_document::files::Encoding::Utf8);
        assert!(!format.bom);
        assert!(bytes.unwrap().is_empty());
        let receipt = shell.last_save_receipt.get().unwrap();
        assert_eq!(receipt.doc_id, opened.id);
        assert_eq!(receipt.saved_path, destination);
        assert!(!receipt.newer_edits_at_completion);
        opened.source.inspect(|store, view| {
            let snapshot = store.snapshot(store.view(view).unwrap().doc).unwrap();
            assert!(snapshot.body.to_utf8().is_empty());
            assert_eq!(receipt.saved_revision, Some(snapshot.revision.0));
        });
        eprintln!(
            "QA71 request={request:?} doc={} focus={input:?} saved={:?} utf8 bom=false bytes=0",
            opened.id, receipt.saved_revision
        );
    });
}

#[component]
fn CompactDesk() -> impl IntoElement {
    let shell = Shell::new();
    shell
        .settings
        .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()));
    // Replace the startup scratch tab with exactly the four restored documents.
    shell.docs.update(|docs| docs.clear());
    shell.compact_drawer.set(true);
    for name in ["first.md", "A/纪要.md", "B/纪要.md", "纪要.txt"] {
        shell.add_with_mode(NativeView::fixture("稿"), Some(name.into()), Some(false));
    }
    WORKBENCH.set(Some(shell.clone()));
    desk(shell, true).w(px(222.)).h(px(158.))
}

#[test]
fn compact_bookshelf_keeps_four_card_targets_clear_at_open_and_scroll_end() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let size = Size::new(px(588.), px(642.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        idiom: Idiom::Desktop,
        window: size,
        ..Default::default()
    });
    core.set_task_runtime(rt.handle().clone());
    core.mount_root(&Root::new::<CompactDesk>(|| ()).tokens(crate::origami::initial_tokens()));
    let mut slots = BTreeMap::new();
    let mut tabs = Vec::new();
    let mut titles = Vec::new();
    let mut extents = BTreeMap::new();
    settle_layout(&mut core, |item| match item {
        MountItem::ViewProps { id, props } => {
            if let Some(slot) = &props.test_id {
                slots.insert(slot.to_string(), id);
            }
            if let Some(label) = props.accessibility.label.as_deref() {
                if label == crate::i18n::text("shelf.closeTab") {
                    tabs.push(id);
                }
                if label == crate::i18n::text("shell.closeExplorer") {
                    slots.insert("close".into(), id);
                }
                if label == crate::i18n::text("shell.newTab") {
                    slots.insert("new".into(), id);
                }
            }
        }
        MountItem::Text { text, .. } => titles.push(text.text.to_string()),
        MountItem::ScrollContent { id, size } => {
            extents.insert(id, size);
        }
        _ => {}
    });
    tabs.sort();
    tabs.dedup();
    assert_eq!(tabs.len(), 4);
    for name in ["first.md", "纪要.md  A", "纪要.md  B", "纪要.txt"] {
        assert!(
            titles.iter().any(|label| label == name),
            "{name}: {titles:?}"
        );
    }
    let mut positions = tabs
        .iter()
        .map(|&id| core.measure(id).unwrap().page.y.0)
        .collect::<Vec<_>>();
    positions.sort_by(f32::total_cmp);
    for pair in positions.windows(2) {
        near(pair[1] - pair[0], 28.);
    }
    let scroll = slots["texzi.bookshelf.tabs"];
    let strip = core.measure(scroll).unwrap();
    let add = core.measure(slots["texzi.bookshelf.add"]).unwrap();
    let dismiss = core.measure(slots["close"]).unwrap();
    near(
        strip.page.x.0 + strip.frame.size.width.0 - add.page.x.0 - 28.,
        16.,
    );
    near(add.frame.size.width.0, 28.);
    near(add.frame.size.height.0, 28.);
    assert!(dismiss.page.y.0 + dismiss.frame.size.height.0 <= add.page.y.0);
    let max = extents[&scroll].height.0 - strip.frame.size.height.0;
    assert!(max > 0.);
    for y in [0., max] {
        let offset = point(px(0.), px(y));
        core.set_scroll_offset(scroll, offset, u32::MAX);
        assert!(core.component_event(scroll, EventKind::Scroll, &EventPayload::Scroll(offset)));
        settle_layout(&mut core, |_| {});
        let mut bottom = f32::NEG_INFINITY;
        for &id in &tabs {
            let m = core.measure(id).unwrap();
            let right = m.page.x.0 + m.frame.size.width.0;
            for corner in [add, dismiss] {
                if m.page.y < corner.page.y + corner.frame.size.height
                    && m.page.y + m.frame.size.height > corner.page.y
                {
                    assert!(right < corner.page.x.0, "y={y}: {m:?} {corner:?}");
                }
            }
            bottom = bottom.max(m.page.y.0 + m.frame.size.height.0);
        }
        if y > 0. {
            assert!(bottom < add.page.y.0);
        }
    }
    let shell = WORKBENCH.take().unwrap();
    assert!(core.component_event(slots["new"], EventKind::Press, &EventPayload::None));
    settle_layout(&mut core, |_| {});
    let copy = shell.clone();
    assert_eq!(inspect(&mut core, move || copy.docs.with(Vec::len)), 5);
    assert!(core.component_event(slots["close"], EventKind::Press, &EventPayload::None));
    assert!(!inspect(&mut core, move || shell.compact_drawer.get()));
}

#[component]
fn FiveDocumentDesk() -> impl IntoElement {
    let shell = Shell::new();
    shell
        .settings
        .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()));
    shell.docs.update(|docs| docs.clear());
    for name in [
        ".gitignore",
        "LICENSE",
        "archive.tar.gz",
        "notes.backup.md",
        "raw.unknown",
    ] {
        shell.add_with_mode(NativeView::fixture("稿"), Some(name.into()), Some(false));
    }
    // Keep the same 28 DIP scroll range with the denser five-row list.
    view()
        .size_full()
        .child(desk(shell, false).w(px(223.)).h(px(165.)))
}

#[test]
fn five_shelf_cards_follow_activation_and_clear_the_add_button_after_manual_scroll() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let size = Size::new(px(960.), px(640.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        idiom: Idiom::Desktop,
        window: size,
        ..Default::default()
    });
    core.set_task_runtime(rt.handle().clone());
    core.mount_root(&Root::new::<FiveDocumentDesk>(|| ()).tokens(crate::origami::initial_tokens()));
    let mut ids = BTreeMap::new();
    let mut closes = Vec::new();
    let mut filenames = Vec::new();
    let mut heights = BTreeMap::new();
    let mut requests = Vec::new();
    settle_layout(&mut core, |item| match item {
        MountItem::ViewProps { id, props } => {
            if let Some(test_id) = &props.test_id {
                ids.insert(test_id.to_string(), id);
            }
            if props.accessibility.label.as_deref() == Some(crate::i18n::text("shelf.closeTab")) {
                closes.push(id);
            }
        }
        MountItem::Text { text, .. } => filenames.push(text.text.to_string()),
        MountItem::ScrollContent { id, size } => {
            heights.insert(id, size.height.0);
        }
        MountItem::Command {
            id,
            command: Command::ScrollTo {
                y, animated: false, ..
            },
        } => requests.push((id, y.0)),
        _ => {}
    });
    closes.sort();
    closes.dedup();
    assert_eq!(closes.len(), 5);
    for name in [
        ".gitignore",
        "LICENSE",
        "archive.tar.gz",
        "notes.backup.md",
        "raw.unknown",
    ] {
        assert!(
            filenames.iter().any(|value| value == name),
            "{name}: {filenames:?}"
        );
    }
    let scroll = ids["texzi.bookshelf.tabs"];
    let viewport = core.measure(scroll).unwrap();
    let add = core.measure(ids["texzi.bookshelf.add"]).unwrap();
    near(viewport.frame.size.width.0, 217.);
    near(viewport.frame.size.height.0, 155.);
    let right = viewport.page.x.0 + viewport.frame.size.width.0;
    near(right - add.page.x.0 - add.frame.size.width.0, 16.);
    let max = heights[&scroll] - viewport.frame.size.height.0;
    near(max, 28.);
    let reveal = requests
        .into_iter()
        .filter(|(id, _)| *id == scroll)
        .next_back()
        .unwrap()
        .1;
    near(reveal, max);
    // The source of truth while scrolling is the actual native offset.
    for y in [0., reveal, max * 0.25, 0., max] {
        let offset = point(px(0.), px(y));
        core.set_scroll_offset(scroll, offset, u32::MAX);
        assert!(core.component_event(scroll, EventKind::Scroll, &EventPayload::Scroll(offset)));
        settle_layout(&mut core, |item| {
            assert!(
                !matches!(item, MountItem::Command { id, command: Command::ScrollTo { .. } } if id == scroll)
            );
        });
        closes.sort_by_key(|&id| core.measure(id).unwrap().page.y.0 as i32);
        for (index, &id) in closes.iter().enumerate() {
            let close = core.measure(id).unwrap();
            near(close.frame.size.width.0, 22.);
            near(close.frame.size.height.0, 22.);
            let edge = close.page.x.0 + close.frame.size.width.0;
            if close.page.y + close.frame.size.height > add.page.y {
                assert_eq!(index, 4);
                assert!(edge < add.page.x.0, "y={y}: {close:?} {add:?}");
            } else {
                near(right - edge, 10.);
            }
        }
        let last = core.measure(closes[4]).unwrap();
        if y == 0. {
            assert!(last.page.y + last.frame.size.height > add.page.y);
        } else if y == max {
            near(
                viewport.page.y.0 + viewport.frame.size.height.0
                    - last.page.y.0
                    - last.frame.size.height.0,
                46.,
            );
        }
    }
}

#[test]
fn only_rows_crossing_a_floating_control_reserve_its_width() {
    assert_eq!(trailing_space(1., 33., 216., false), 8.);
    assert_eq!(trailing_space(1., 33., 216., true), 47.);
    assert_eq!(trailing_space(37., 69., 216., true), 8.);
    assert_eq!(trailing_space(155., 187., 216., false), 47.);
    assert_eq!(trailing_space(140., 172., 216., false), 8.);
}
