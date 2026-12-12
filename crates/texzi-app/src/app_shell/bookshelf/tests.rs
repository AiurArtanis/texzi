use super::*;
use crate::app_shell::reading_column_tests::{inspect, settle_layout};
use nsh_core::{
    ApproxTextEngine, Command, Core, MountItem, NodeId, PointerType, ROOT_ID, TouchEvent,
    TouchPhase, TouchPoint,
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
    const SLOTS: [&str; 3] = [
        "texzi.bookshelf.desk",
        "texzi.bookshelf.divider",
        "texzi.bookshelf.library",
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
    let ([desk, grip, library], parent_of, _) = settle(&mut core);
    let shell = WORKBENCH.take().unwrap();
    let doc = inspect(&mut core, {
        let shell = shell.clone();
        move || shell.primary().unwrap()
    });
    let height = |core: &Core<ApproxTextEngine>, id| core.measure(id).unwrap().frame.size.height.0;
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
        assert_eq!(settle(&mut core).0, [desk, grip, library]);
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
    assert_eq!(nodes, [desk, grip, library]);
    assert!(settings.is_some());
    near(height(&core, desk), resized);
    inspect(&mut core, move || {
        assert!(shell.settings_active());
        assert!(Rc::ptr_eq(&shell.primary().unwrap(), &doc));
    });
}

#[test]
fn bookshelf_directory_press_keeps_focus_and_new_file_reveals_only_on_focused_row() {
    const FOLDER: &str = "QA71-folder";
    const NEIGHBOR: &str = "QA71-neighbor";
    const CHILD: &str = "QA71-inside.md";
    const CREATE: &str = "在 QA71-folder 中新建文件";
    const NEIGHBOR_CREATE: &str = "在 QA71-neighbor 中新建文件";

    struct Workspace(PathBuf);
    impl Drop for Workspace {
        fn drop(&mut self) {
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
    core.mount_root(
        &Root::new::<BookshelfWorkbench>(|| ()).tokens(crate::origami::initial_tokens()),
    );
    settle_layout(&mut core, |_| {});
    let shell = WORKBENCH.take().unwrap();
    let doc = inspect(&mut core, {
        let shell = shell.clone();
        let root = workspace.0.clone();
        move || {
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
