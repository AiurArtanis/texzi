use super::super::sidebar::{self as side_state, ChooseHit};
use super::*;
use nsh_base::editor::ExternalSelections;
use nsh_core::{ApproxTextEngine, Core, Size, element::Root};

fn rows(shell: &Rc<Shell>, doc: &Rc<Document>) -> (Vec<SearchHit>, ChooseHit) {
    let (snapshot, epoch) = doc.source.search_snapshot().unwrap();
    let st = &shell.find_panel;
    let scopes = st.scoped.get().then(|| {
        st.scope
            .borrow()
            .as_ref()
            .unwrap()
            .borrow()
            .ranges(snapshot.revision)
            .unwrap()
    });
    let index = Scan {
        card: None,
        snapshot,
        rich: None,
        cached: None,
        pattern: Pattern {
            query: "cat".into(),
            options: Options::default(),
            regex: false,
            scopes,
        },
        anchor: 0,
        previous: false,
        viewport: 0..32,
        select_all: false,
        preview_limit: texzi_search::MAX_PREVIEWS,
    }
    .run(&AtomicBool::new(false), |_, _| {})
    .unwrap();
    finish(
        shell,
        doc,
        Event::Found(Arc::new(index), 0..32, Intent::Count, epoch),
    );
    sidebar_rows(shell).unwrap()
}

fn manual(doc: &Document, a: usize, b: usize) {
    let (snap, epoch) = doc.source.search_snapshot().unwrap();
    doc.source
        .select(
            snap.revision.0,
            epoch,
            ExternalSelections {
                primary: 0,
                ranges: vec![(a, b)],
            },
        )
        .unwrap();
}

#[component]
fn SidebarPanesFixture() -> impl IntoElement {
    let shell = Shell::new();
    // Two independent buffers with the same leaf name, one retained in the split.
    let first = shell.add_with_mode(
        NativeView::fixture("CAT RIGHT"),
        Some(PathBuf::from(r"C:\b\same.txt")),
        Some(false),
    );
    let right = shell.mount_split(&first, false).unwrap();
    let left = shell.add_with_mode(
        NativeView::fixture("cat cat"),
        Some(PathBuf::from(r"C:\a\same.txt")),
        Some(false),
    );
    shell.panel.set("folder".into());
    shell.search_query.set("cat".into());
    manual(&left, 4, 7);
    side_state::attach(&shell, &left);
    sidebar_toggle(&shell, Toggle::Selection);
    let (hits, activate) = rows(&shell, &left);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].source_match, 4..7);
    activate(&hits[0]);
    assert_eq!(left.source.snapshot().unwrap().selections.ranges, [(4, 7)]);

    manual(&left, 0, 3);
    let rev = left.source.search_snapshot().unwrap().0.revision.0;
    side_state::observe_scope(&shell, &left, (rev, false));
    let (fresh, old_click) = rows(&shell, &left);
    assert_eq!(fresh[0].source_match, 0..3);
    activate(&hits[0]);
    assert_eq!(left.source.snapshot().unwrap().selections.ranges, [(0, 3)]);

    shell.focus_group(2);
    side_state::attach(&shell, &right);
    assert!(shell.find_panel.scoped.get());
    assert!(shell.find_panel.scope.borrow().is_none());
    let before = right.source.snapshot().unwrap().selections.ranges;
    old_click(&fresh[0]);
    assert_eq!(right.source.snapshot().unwrap().selections.ranges, before);
    manual(&right, 0, 3);
    let rev = right.source.search_snapshot().unwrap().0.revision.0;
    side_state::observe_scope(&shell, &right, (rev, false));
    let (matches, activate) = rows(&shell, &right);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].text, "CAT RIGHT");
    activate(&matches[0]);
    assert_eq!(right.source.snapshot().unwrap().selections.ranges, [(0, 3)]);
    shell.close_panel();
    view().test_id("test.sidebar.panes-complete")
}

fn windows_core() -> Core<ApproxTextEngine> {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.0), px(600.0)));
    core.set_environment(nsh_core::element::Environment {
        os: nsh_core::platform::Os::Windows,
        ..Default::default()
    });
    core
}

fn mounted(
    core: &mut Core<ApproxTextEngine>,
    ids: &mut std::collections::HashMap<String, nsh_core::NodeId>,
) {
    for _ in 0..4 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                if let nsh_core::MountItem::ViewProps { id, props } = item
                    && let Some(name) = props.test_id
                {
                    ids.insert(name.to_string(), id);
                }
            }
        }
    }
}

#[test]
fn sidebar_selection_follows_the_active_buffer_and_rejects_stale_result_activation() {
    let mut core = windows_core();
    core.mount_root(&Root::new::<SidebarPanesFixture>(|| ()));
    let mut ids = Default::default();
    mounted(&mut core, &mut ids);
    assert!(
        ids.contains_key("test.sidebar.panes-complete"),
        "pane assertions finished"
    );
}

#[component]
fn SidebarRootChangeFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(NativeView::fixture("cat cat"), None, Some(false));
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/app_shell");
    let first = parent.join("find_panel/fixtures");
    let second = parent.join("sidebar_search");
    shell.show_folder(first.clone());
    shell.search_query.set("cat".into());
    shell.run("texzi.find.inFolder");
    let close = shell.clone();
    let local = shell.clone();
    let check = shell.clone();
    let cached = Rc::new(RefCell::new(None::<(SearchHit, ChooseHit)>));
    let save = cached.clone();
    let sentinel = Arc::new(AtomicBool::new(false));
    let old = sentinel.clone();
    let right = second.clone();
    let active = doc.clone();
    let complete = signal(false);
    view()
        .child(
            nsh_base::button()
                .test_id("close-probe-root")
                .on_press(move |_: &()| {
                    assert!(crate::app_shell::sidebar_search::folder_current(&close));
                    assert_eq!(close.root.get(), Some(first.clone()));
                    close.search_cancel.replace(Some(old.clone()));
                    close.run("texzi.folder.close");
                    assert_eq!(close.panel.get(), "folder");
                    assert!(close.root.get().is_none());
                    assert!(!crate::app_shell::sidebar_search::folder_current(&close));
                }),
        )
        .child(
            nsh_base::button()
                .test_id("reopen-probe-root")
                .on_press(move |_: &()| {
                    assert!(sentinel.load(Ordering::Acquire));
                    assert!(side_state::showing(&local) && bound(&local, &active));
                    let (hits, choose) = rows(&local, &active);
                    assert_eq!(
                        hits.iter()
                            .map(|h| h.source_match.clone())
                            .collect::<Vec<_>>(),
                        [0..3, 4..7]
                    );
                    save.replace(Some((hits[1].clone(), choose)));
                    local.show_folder(right.clone());
                    assert!(!side_state::showing(&local));
                }),
        )
        .child(
            nsh_base::button()
                .test_id("check-probe-root")
                .on_press(move |_: &()| {
                    assert!(crate::app_shell::sidebar_search::folder_current(&check));
                    assert_eq!(check.search_origin.get().unwrap().0, second);
                    assert!(sidebar_rows(&check).is_none());
                    assert!(check.find_panel.target.borrow().is_none());
                    let before = doc.source.snapshot().unwrap().selections.ranges;
                    let (stale, activate) = cached.take().unwrap();
                    activate(&stale);
                    assert_eq!(doc.source.snapshot().unwrap().selections.ranges, before);
                    let fresh = crate::app_shell::sidebar_search::scan_folder(
                        second.clone(),
                        "cat".into(),
                        SearchFlags::default(),
                        Arc::new(AtomicBool::new(false)),
                    );
                    assert!(!fresh.hits.is_empty());
                    assert!(fresh.hits.iter().all(|hit| hit.path.starts_with(&second)));
                    check.close_panel();
                    complete.set(true);
                }),
        )
        .child(when(complete, || {
            view().test_id("test.sidebar.roots-complete")
        }))
}
#[test]
fn closing_a_root_rebinds_the_active_document_and_rejects_its_hits_under_a_new_root() {
    use nsh_core::{EventKind, EventPayload};
    let mut core = windows_core();
    core.mount_root(&Root::new::<SidebarRootChangeFixture>(|| ()));
    let mut ids = Default::default();
    for action in ["close-probe-root", "reopen-probe-root", "check-probe-root"] {
        mounted(&mut core, &mut ids);
        assert!(core.component_event(ids[action], EventKind::Press, &EventPayload::None));
    }
    mounted(&mut core, &mut ids);
    assert!(
        ids.contains_key("test.sidebar.roots-complete"),
        "root and stale-click assertions finished"
    );
}
