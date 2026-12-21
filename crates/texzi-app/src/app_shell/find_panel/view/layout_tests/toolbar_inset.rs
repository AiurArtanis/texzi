use super::*;
use crate::app_shell::reading_column_tests::{inspect, settle_layout};

const BODY: &str = "First needle\n\nSecond needle.";
thread_local! {
    static PLAIN: Cell<bool> = const { Cell::new(false) };
    static MOUNTED: RefCell<Option<Rc<Shell>>> = const { RefCell::new(None) };
}

#[component]
fn FindPaneWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let plain = PLAIN.get();
    let doc = shell.add_with_mode(
        NativeView::fixture(BODY),
        Some(if plain { "find.txt" } else { "find.md" }.into()),
        Some(!plain),
    );
    if !plain {
        shell.mount_split(&doc, false).unwrap();
    }
    MOUNTED.with(|slot| slot.replace(Some(shell.clone())));
    view().size_full().child(groups(shell))
}

fn check_pane(width: f32, group: u8, zen: bool, plain: bool, regex_error: bool) {
    PLAIN.set(plain);
    let size = Size::new(px(width), px(640.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        reduce_motion: true,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(
        &Root::new::<FindPaneWorkbench>(|| ()).tokens(crate::origami::initial_tokens()),
    );
    let mut nodes = HashMap::<NodeId, String>::new();
    let mut pump = |core: &mut Core<ApproxTextEngine>| {
        settle_layout(core, |item| match item {
            MountItem::ViewProps { id, props } => {
                if let Some(label) = props.accessibility.label.as_deref() {
                    nodes.insert(id, label.to_owned());
                } else if props.test_id.as_deref() == Some(workbench_chrome::OMNIBAR_ID) {
                    nodes.insert(id, "fixture omnibar".into());
                }
            }
            MountItem::Input { id, config } => {
                nodes.insert(id, config.placeholder);
            }
            MountItem::Text { id, text, .. } if invalid_search_pattern(&text.text) => {
                nodes.insert(id, "fixture regex error".into());
            }
            MountItem::Delete { id } => {
                nodes.remove(&id);
            }
            _ => {}
        });
        nodes.clone()
    };
    pump(&mut core);
    let shell = MOUNTED.with(|slot| slot.take().unwrap());
    let action = shell.clone();
    inspect(&mut core, move || {
        action.focus_group(group);
        if zen {
            action.zen.set(true);
        }
    });
    pump(&mut core);
    let action = shell.clone();
    inspect(&mut core, move || {
        assert_eq!(
            action.current().unwrap().displayed_rich(),
            group == 1 && !plain
        );
        action.run("texzi.find.open");
    });
    let mut labels = pump(&mut core);
    let id_for = |labels: &HashMap<NodeId, String>, label: &str| {
        let ids = labels
            .iter()
            .filter_map(|(&id, s)| (s == label).then_some(id))
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 1, "expected one {label}, got {ids:?}");
        ids[0]
    };
    if regex_error {
        assert!(core.component_event(
            id_for(&labels, "正则表达式"),
            EventKind::Press,
            &EventPayload::None
        ));
        // Exercise the actual toggle and input, then publish the diagnostic at
        // the normal worker completion boundary. The test PE is a libtest binary.
        let action = shell.clone();
        inspect(&mut core, move || {
            assert!(action.find_panel.regex.get());
            action.find_panel.composing_query.set(true);
        });
        assert!(core.component_event(
            id_for(&labels, "查找文字"),
            EventKind::ChangeText,
            &EventPayload::Text {
                text: "(".into(),
                count: 1
            }
        ));
        let action = shell.clone();
        inspect(&mut core, move || {
            assert_eq!(action.find_panel.query.get(), "(");
            action.find_panel.composing_query.set(false);
            finish(
                &action,
                &action.current().unwrap(),
                Event::Failed("正则表达式在字节 1 处有误（missing closing parenthesis）".into()),
            );
        });
        labels = pump(&mut core);
        assert!(labels.values().any(|s| s == "fixture regex error"));
    }
    let rect = |label| {
        core.measure(id_for(&labels, label))
            .expect("mounted find geometry")
    };
    let card = rect("文内查找");
    let left = card.page.x.0;
    let right = left + card.frame.size.width.0;
    if !plain && !zen {
        assert!(
            if group == 1 {
                right <= width / 2.0 + 1.0
            } else {
                left >= width / 2.0 - 1.0
            },
            "find is in the wrong editor group: {group}, {left}..{right}"
        );
    }
    let toolbar = labels
        .iter()
        .filter(|(_, s)| s.as_str() == "编辑工具栏")
        .map(|(&id, _)| core.measure(id).unwrap())
        .find(|r| left >= r.page.x.0 - 1.0 && right <= r.page.x.0 + r.frame.size.width.0 + 1.0);
    let origin = if zen {
        assert!(toolbar.is_none());
        0.0 // In the Zen fixture the active paper fills the root, without a breadcrumb.
    } else if plain || group == 2 {
        // Source mode now shares its selector with the path row. Only the
        // rich pane reserves a separate toolbar band.
        assert!(toolbar.is_none());
        let bar = labels
            .iter()
            .filter(|(_, name)| name.as_str() == "fixture omnibar")
            .filter_map(|(&id, _)| core.measure(id))
            .find(|r| left >= r.page.x.0 - 1.0 && right <= r.page.x.0 + r.frame.size.width.0 + 1.0)
            .expect("source pane path row");
        bar.page.y.0 + bar.frame.size.height.0
    } else {
        let bar = toolbar.expect("visible toolbar in the same editor group");
        assert_eq!(bar.frame.size.height.0, px(rich_toolbar::HEIGHT).0);
        bar.page.y.0 + bar.frame.size.height.0
    };
    let query = rect("查找文字");
    let close = rect("关闭文内查找");
    eprintln!(
        "FIND_INSET width={width} group={group} zen={zen} plain={plain} regex_error={regex_error} origin={origin} card={} query={} close={}",
        card.page.y.0, query.page.y.0, close.page.y.0
    );
    assert!(
        (card.page.y.0 - origin - 10.0).abs() <= 1.0,
        "card top {} vs origin {origin}",
        card.page.y.0
    );
    for label in [
        "查找文字",
        "显示或收起替换",
        "正则表达式",
        "上一个",
        "下一个",
        "关闭文内查找",
    ] {
        let r = rect(label);
        assert!(
            r.page.y.0 >= origin && r.frame.size.height.0 > 0.0,
            "{label} overlaps toolbar"
        );
    }
    assert!(core.component_event(
        id_for(&labels, "关闭文内查找"),
        EventKind::Press,
        &EventPayload::None
    ));
    labels = pump(&mut core);
    assert!(!labels.values().any(|s| s == "文内查找"));
    inspect(&mut core, move || {
        let doc = shell.current().unwrap();
        assert_eq!(
            doc.source.search_snapshot().unwrap().0.body.to_utf8(),
            BODY.as_bytes()
        );
    });
}

#[test]
fn find_inset_wide_primary_rich() {
    check_pane(1100.0, 1, false, false, false);
}

#[test]
fn find_inset_narrow_primary_rich() {
    check_pane(650.0, 1, false, false, false);
}

#[test]
fn find_inset_wide_secondary_source_with_regex_error() {
    check_pane(1100.0, 2, false, false, true);
}

#[test]
fn find_inset_narrow_secondary_source_with_regex_error() {
    check_pane(650.0, 2, false, false, true);
}

#[test]
fn find_inset_stays_ten_dip_in_zen_or_documents_without_toolbar() {
    check_pane(900.0, 1, true, false, false);
    check_pane(460.0, 1, false, true, false);
}

#[test]
fn matching_lines_toggle_off_before_count_preserves_caret_and_replacement_guard() {
    PLAIN.set(true);
    let window = Size::new(px(900.), px(600.));
    let mut core = Core::new(ApproxTextEngine, window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        reduce_motion: true,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(
        &Root::new::<FindPaneWorkbench>(|| ()).tokens(crate::origami::initial_tokens()),
    );
    settle_layout(&mut core, |_| {});
    let shell = MOUNTED.with(|slot| slot.take().unwrap());
    let action = shell.clone();
    let before = inspect(&mut core, move || {
        action.run("texzi.find.open");
        action.find_panel.query.set("needle".into());
        let doc = action.current().unwrap();
        let snap = doc.source.search_snapshot().unwrap().0;
        (
            snap.revision,
            snap.token,
            doc.source.snapshot().unwrap().selections.ranges,
        )
    });
    let mut chip = None;
    settle_layout(&mut core, |item| {
        if let MountItem::ViewProps { id, props } = item
            && props.accessibility.label.as_deref() == Some("仅匹配行")
        {
            chip = Some(id);
        }
    });
    let chip = chip.unwrap();
    assert!(core.component_event(chip, EventKind::Press, &EventPayload::None));
    let action = shell.clone();
    inspect(&mut core, move || {
        assert!(action.find_panel.filtered.get());
        for command in ["texzi.find.replaceOne", "texzi.find.replaceAll"] {
            action.find_panel.status.set(String::new());
            action.run(command);
            assert_eq!(
                action.find_panel.status.get(),
                crate::i18n::text("find.linesGuard")
            );
        }
    });
    // No pump between presses. The asynchronous count belongs to the
    // projection, even if its result arrives after the overlay is gone.
    assert!(core.component_event(chip, EventKind::Press, &EventPayload::None));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        settle_layout(&mut core, |_| {});
        let action = shell.clone();
        if inspect(&mut core, move || action.find_panel.index_ready.get()) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "waiting for count");
        std::thread::sleep(Duration::from_millis(2));
    }
    inspect(&mut core, move || {
        assert!(!shell.find_panel.filtered.get());
        assert_eq!(match_count(&shell.find_panel.status.get()), "1 / 2");
        let doc = shell.current().unwrap();
        let snap = doc.source.search_snapshot().unwrap().0;
        assert_eq!(
            (
                snap.revision,
                snap.token,
                doc.source.snapshot().unwrap().selections.ranges
            ),
            before
        );
        assert_eq!(snap.body.to_utf8(), BODY.as_bytes());
    });
}
