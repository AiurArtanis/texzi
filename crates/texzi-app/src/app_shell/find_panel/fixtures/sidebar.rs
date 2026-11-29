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
    view()
}

#[test]
fn sidebar_selection_follows_the_active_buffer_and_rejects_stale_result_activation() {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.0), px(600.0)));
    core.mount_root(&Root::new::<SidebarPanesFixture>(|| ()));
    core.run_component_tasks();
    core.commit();
}
