use super::*;
use nsh_base::editor::ExternalSelections;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, Measurement, MountItem, NodeId, Size,
    element::{Environment, Root},
    platform::Os,
};
use std::collections::HashMap;

const FIELD: &str = "搜索当前文件";
const CLEAR: &str = "清空搜索文字";
const SELECTION: &str = "在选区中查找";
const SUBMIT: &str = "搜索";
const CANCEL: &str = "取消搜索";
const OPTIONS: [&str; 4] = ["区分大小写", "整词", "正则表达式", SELECTION];

#[component]
fn SidebarFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture("ab cd\none\nlast"),
        Some(PathBuf::from(
            "文稿与测试中使用较长文件名以确认范围无需挤占搜索输入框.txt",
        )),
        Some(false),
    );
    doc.gate.source_mounted();
    let (snapshot, epoch) = doc.source.search_snapshot().unwrap();
    doc.source
        .select(
            snapshot.revision.0,
            epoch,
            ExternalSelections {
                primary: 0,
                ranges: vec![(0, 2), (3, 6), (6, 10)],
            },
        )
        .unwrap();
    shell.search_query.set("ab".into());
    shell.run("texzi.find.inFolder");
    view().size_full().child(panel(shell))
}

fn settle(core: &mut Core<ApproxTextEngine>, names: &mut HashMap<String, NodeId>) {
    for _ in 0..5 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::ViewProps { id, props } => {
                        if let Some(label) = props.accessibility.label.as_deref() {
                            names.insert(label.into(), id);
                        }
                    }
                    MountItem::Input { id, config } => {
                        names.insert(config.placeholder, id);
                    }
                    MountItem::Text { id, text, .. }
                        if !matches!(text.text.as_str(), SUBMIT | CANCEL) =>
                    {
                        names.entry(text.text.clone()).or_insert(id);
                    }
                    MountItem::Delete { id } => names.retain(|_, node| *node != id),
                    _ => {}
                }
            }
        }
    }
}

fn edges(rect: Measurement) -> (f32, f32, f32, f32) {
    let x = rect.page.x.0;
    let y = rect.page.y.0;
    (
        x,
        y,
        x + rect.frame.size.width.0,
        y + rect.frame.size.height.0,
    )
}

#[test]
fn sidebar_search_controls_leave_the_query_its_own_row_and_keep_a_real_selection_scope() {
    let wrap_width = 160.0;
    let size = |width| Size::new(px(width), px(430.0));
    let mut core = Core::new(ApproxTextEngine, size(228.0));
    core.set_environment(Environment {
        os: Os::Windows,
        ..Default::default()
    });
    core.mount_root(&Root::new::<SidebarFixture>(|| ()));
    let mut names = HashMap::new();
    settle(&mut core, &mut names);
    let query = names[FIELD];
    let clear = names[CLEAR];
    assert!(core.component_event(names[SELECTION], EventKind::Press, &EventPayload::None));
    settle(&mut core, &mut names);
    // Two disjoint spans share the first line; the last ends at the start
    // of the unselected third line.
    assert!(names.contains_key("限定选区（2 行）"));

    for width in [228.0, 320.0, 335.0, wrap_width] {
        core.set_viewport(size(width));
        settle(&mut core, &mut names);
        assert_eq!((names[FIELD], names[CLEAR]), (query, clear));
        let (x, y, right, bottom) = edges(core.measure(query).unwrap());
        assert!(right - x >= width - 58.0, "query width at {width}");
        let (clear_left, clear_top, clear_right, clear_bottom) =
            edges(core.measure(clear).unwrap());
        assert!(right <= clear_left + 0.25 && clear_right <= width - 8.75);
        assert!(clear_top >= y - 0.25 && clear_bottom <= bottom + 0.25);
        for label in [SEARCH_HELP, "当前文件搜索", "关闭当前文件搜索"] {
            let (left, _, right, header_bottom) = edges(core.measure(names[label]).unwrap());
            assert!(
                left >= 8.75 && right <= width - 8.75 && header_bottom <= y,
                "{label}"
            );
        }
        // The real worker can still be running after the scope change, so
        // measure the accessible action that currently owns the right slot.
        let action = match (names.contains_key(SUBMIT), names.contains_key(CANCEL)) {
            (true, false) => SUBMIT,
            (false, true) => CANCEL,
            state => panic!("expected exactly one search action at {width} DIP, got {state:?}"),
        };
        let mut placed = Vec::new();
        for label in OPTIONS.into_iter().chain([action]) {
            let node = names
                .get(label)
                .unwrap_or_else(|| panic!("missing accessible control {label} at {width} DIP"));
            let (left, top, right, lower) = edges(core.measure(*node).unwrap());
            assert!(
                left >= 8.75 && right <= width - 8.75 && top >= bottom,
                "{label} at {width}"
            );
            for &(x0, y0, x1, y1) in &placed {
                assert!(
                    right <= x0 || x1 <= left || lower <= y0 || y1 <= top,
                    "{label} overlaps"
                );
            }
            placed.push((left, top, right, lower));
        }
        if width == wrap_width {
            assert!(placed[4].1 >= placed[0].3, "the primary action must wrap");
        }
    }

    assert!(core.component_event(clear, EventKind::Press, &EventPayload::None));
    settle(&mut core, &mut names);
    assert_eq!(names[FIELD], query);
    assert!(!names.contains_key(CLEAR));
    assert!(names.contains_key(QUERY_PROMPT));
    assert!(!names.contains_key(CANCEL));
    let submit = core.measure(names[SUBMIT]).expect("idle search button");
    let (left, top, right, _) = edges(submit);
    assert!(
        left >= 8.75 && right <= wrap_width - 8.75 && top >= edges(core.measure(query).unwrap()).3
    );
}

thread_local! {
    static STICKY_QUERY_FIXTURE: RefCell<Option<(PathBuf, Rc<RefCell<String>>)>> = const { RefCell::new(None) };
}

#[component]
fn SidebarStickyQueryFixture() -> impl IntoElement {
    let (root, observation) =
        STICKY_QUERY_FIXTURE.with(|fixture| fixture.borrow_mut().take().unwrap());
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture("needle in current file"),
        None,
        Some(false),
    );
    doc.gate.source_mounted();
    shell.root.set(Some(root));
    shell.search_scope.set(SearchScope::CurrentFile);
    shell.search_query.set("needle".into());
    shell.run("texzi.find.inFolder");
    let query = shell.search_query;
    effect(move || {
        observation.replace(query.get());
    });
    let active = shell.panel;
    view().size_full().child(when(
        move || active.get() == "folder",
        move || panel(shell.clone()),
    ))
}

#[test]
fn both_search_scopes_keep_query_but_folder_hides_selection() {
    let root = std::env::temp_dir().canonicalize().unwrap();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = root.join(format!(
        "texzi-sidebar-scope-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let observed = Rc::new(RefCell::new(String::new()));
    STICKY_QUERY_FIXTURE.with(|fixture| fixture.replace(Some((root, observed.clone()))));
    let mut core = Core::new(ApproxTextEngine, Size::new(px(232.0), px(550.0)));
    core.set_environment(Environment {
        os: Os::Windows,
        ..Default::default()
    });
    core.mount_root(&Root::new::<SidebarStickyQueryFixture>(|| ()));
    let mut names = HashMap::new();
    settle(&mut core, &mut names);
    assert!(names.contains_key(SELECTION));
    assert!(core.component_event(names["文件夹"], EventKind::Press, &EventPayload::None));
    settle(&mut core, &mut names);
    assert!(names.contains_key("搜索文件中的文字"));
    assert!(!names.contains_key(SELECTION));
    assert_eq!(observed.borrow().as_str(), "needle");
    assert!(core.component_event(names["当前文件"], EventKind::Press, &EventPayload::None));
    settle(&mut core, &mut names);
    assert!(names.contains_key(FIELD));
    assert!(names.contains_key(SELECTION));
    assert_eq!(observed.borrow().as_str(), "needle");
    let help_text = crate::i18n::text("search.searchTheWholeDocumentOrPlainText");
    assert!(!names.contains_key(help_text));
    for expected in [true, false] {
        assert!(core.component_event(names[SEARCH_HELP], EventKind::Press, &EventPayload::None));
        settle(&mut core, &mut names);
        assert_eq!(names.contains_key(help_text), expected);
        assert_eq!(observed.borrow().as_str(), "needle");
    }
    assert!(core.component_event(
        names["关闭当前文件搜索"],
        EventKind::Press,
        &EventPayload::None
    ));
    settle(&mut core, &mut names);
    assert!(!names.contains_key(FIELD) && !names.contains_key(SEARCH_HELP));
}
