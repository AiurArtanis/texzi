use super::*;
use nsh_core::{
    ApproxTextEngine, Core, Size,
    element::{Environment, Root},
    platform::Os,
};

#[component]
fn ReloadedPeerFixture() -> impl IntoElement {
    let s = Shell::new();
    let path = PathBuf::from(r"D:\fixtures\beta.md");
    let peer = s.add_with_mode(NativeView::fixture("beta"), Some(path.clone()), Some(false));
    let alpha = s.add_with_mode(NativeView::fixture("alpha\n"), None, Some(false));
    alpha
        .source
        .convert_line_endings(texzi_document::Eol::CrLf)
        .unwrap();
    let history = alpha.source.has_undo_redo().unwrap();
    open_for(&s, alpha.clone());
    let before = peer_buffer(&s, peer.id).unwrap();
    // Model the same tab receiving a newly loaded Document, even while the
    // previous instance is still held by a view that has not unmounted.
    let next = s.make_document(
        peer.id,
        NativeView::fixture("beta\n外部更新"),
        Some(path.clone()),
        None,
        false,
    );
    s.docs
        .update(|docs| *docs.iter_mut().find(|d| d.id == peer.id).unwrap() = next);
    assert!(before.stale(&s));
    let current = peer_buffer(&s, peer.id).unwrap();
    assert_eq!(&*current.raw, "beta\n外部更新");
    assert!(!current.stale(&s));
    assert_eq!(&*buffer(&s, &alpha, false).unwrap().raw, "alpha\r\n");
    assert_eq!(history, alpha.source.has_undo_redo().unwrap());
    assert!(alpha.source.is_dirty().unwrap());
    s.docs.update(|docs| docs.retain(|d| d.id != peer.id));
    let reopened = s.add_with_mode(NativeView::fixture("other"), Some(path), Some(false));
    assert_ne!(peer.id, reopened.id);
    assert!(matches!(
        peer_buffer(&s, peer.id),
        Err("compare.peerClosed")
    ));
    super::view(s)
}

#[test]
fn stale_peer_uses_reloaded_tab_but_never_a_reopened_path() {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(800.), px(600.)));
    core.mount_root(&Root::new::<ReloadedPeerFixture>(|| ()));
    core.run_component_tasks();
}

#[component]
fn ComparisonFixture() -> impl IntoElement {
    let shell = Shell::new();
    let d = shell.add_with_mode(NativeView::fixture("左甲\n乙右"), None, Some(false));
    let peer = shell.add_with_mode(NativeView::fixture("原稿\n"), None, Some(false));
    let source = &d.source;
    assert!(
        source
            .convert_line_endings(texzi_document::Eol::CrLf)
            .unwrap()
    );
    let snap = source.snapshot().unwrap();
    let ranges = vec![("左甲\n乙".len(), "左".len())];
    source
        .select(
            snap.revision,
            snap.view_epoch,
            ExternalSelections {
                primary: 0,
                ranges: ranges.clone(),
            },
        )
        .unwrap();
    let history = source.has_undo_redo().unwrap();
    let dirty = source.is_dirty().unwrap();
    open_for(&shell, d.clone());
    assert!(Rc::ptr_eq(&shell.current().unwrap(), &peer));
    assert!(Rc::ptr_eq(&shell.compare.document().unwrap(), &d));
    let sample = buffer(&shell, &d, true).unwrap();
    let left = buffer(&shell, &peer, false).unwrap();
    assert_eq!(&*sample.raw, "甲\r\n乙");
    assert!(!sample.stale(&shell));
    assert_ne!(sample.label, left.label);
    let dirty_label = crate::i18n::format("compare.unsaved", &[("name", &d.name())]);
    assert!(dirty && sample.label.starts_with(&dirty_label));
    assert_eq!(left.label, peer.name());
    assert_eq!(source.snapshot().unwrap().selections.ranges, ranges);
    assert_eq!(source.has_undo_redo().unwrap(), history);
    assert_eq!(source.is_dirty().unwrap(), dirty);
    let epoch = shell.compare.invalidate();
    shell.compare.clear_result("compare.choose");
    assert!(!live(&shell, epoch));
    assert!(
        source
            .convert_line_endings(texzi_document::Eol::Lf)
            .unwrap()
    );
    assert!(sample.stale(&shell));
    assert!(sample.label.starts_with(&dirty_label));
    let mut same = distinguish([left.clone(), left.clone()]);
    same.swap(0, 1);
    assert!(same[0].label.ends_with(" · 2") && same[1].label.ends_with(" · 1"));
    assert!(!left.stale(&shell));
    assert_eq!(&*sample.raw, "甲\r\n乙");
    let diff = model::Diff::new([&left.raw, &sample.raw], false).unwrap();
    shell.compare.result.set(Some(Rc::new(ResultView {
        pair: [left, sample],
        request: Request::Peer(peer.id),
        diff,
        visible: false,
    })));
    super::view(shell)
}

#[test]
fn nonactive_unsaved_reverse_selection_is_a_fixed_snapshot_and_expires_on_revision() {
    let mut core = Core::new(ApproxTextEngine, Size::new(px(335.), px(500.)));
    core.set_environment(Environment {
        os: Os::Windows,
        ..Default::default()
    });
    core.mount_root(&Root::new::<ComparisonFixture>(|| ()));
    for _ in 0..4 {
        core.run_component_tasks();
        let _ = core.commit();
    }
}

#[component]
fn NavigationFixture() -> impl IntoElement {
    let shell = Shell::new();
    let body = shell.add_with_mode(
        NativeView::fixture("首行\n## 聚光灯行号槽标识\n相同正文\n高对比文"),
        None,
        Some(false),
    );
    let peer = shell.add_with_mode(
        NativeView::fixture("首行\n## 聚光灯行首标识\n相同正文\n低对比文字"),
        None,
        Some(false),
    );
    let root = PathBuf::from(r"D:\fixtures");
    shell.root.set(Some(root.clone()));
    peer.path.set(Some(root.join("drafts").join("旧稿.md")));
    body.path.set(Some(root.join("山城写作稿.md")));
    let before = body.source.snapshot().unwrap();
    let end = before.rope.len_bytes();
    body.source
        .edit_scoped(
            before.revision,
            before.view_epoch,
            vec![(end..end, "字".into())],
            ExternalSelections {
                primary: 0,
                ranges: vec![(end + 3, end + 3)],
            },
            texzi_document::InputKind::Structural,
        )
        .unwrap();
    open_for(&shell, body.clone());
    let left = buffer(&shell, &peer, false).unwrap();
    let right = buffer(&shell, &body, false).unwrap();
    assert_eq!(left.label, "drafts/旧稿.md");
    assert_eq!(right.label, "山城写作稿.md（未保存缓冲）");
    let diff = model::Diff::new([&left.raw, &right.raw], false).unwrap();
    shell.compare.result.set(Some(Rc::new(ResultView {
        pair: [left, right],
        request: Request::Peer(peer.id),
        diff,
        visible: false,
    })));
    super::view(shell)
}

#[test]
fn narrow_comparison_selects_source_and_mode_and_steps_by_hunk() {
    use crate::app_shell::reading_column_tests::settle_layout;
    use nsh_core::{EventKind, EventPayload, MountItem};
    use std::collections::HashMap;
    let mut core = Core::new(ApproxTextEngine, Size::new(px(335.), px(500.)));
    core.set_environment(Environment {
        os: Os::Windows,
        ..Default::default()
    });
    core.mount_root(&Root::new::<NavigationFixture>(|| ()));
    let mut props = HashMap::new();
    let mut texts = HashMap::new();
    for (step, key) in [
        (1, "compare.next"),
        (2, "compare.prev"),
        (1, "compare.spaces"),
    ] {
        settle_layout(&mut core, |item| match item {
            MountItem::ViewProps { id, props: p } => {
                props.insert(id, p);
            }
            MountItem::AccessibilityLabel { id, label } => {
                if let Some(p) = props.get_mut(&id) {
                    p.accessibility.label = label;
                }
            }
            MountItem::Text { id, text, .. } => {
                texts.insert(id, text.visible_text().into_owned());
            }
            MountItem::Delete { id } => {
                props.remove(&id);
                texts.remove(&id);
            }
            _ => {}
        });
        let target = |name| {
            let (&id, p) = props
                .iter()
                .find(|(id, p)| {
                    p.accessibility.role == AccessibilityRole::Button
                        && p.accessibility.label.as_deref() == Some(tr(name))
                        && core.measure(**id).is_some()
                })
                .expect("mounted comparison control");
            let m = core.measure(id).unwrap();
            assert!(
                m.page.x.0 >= 0.
                    && m.page.x.0 + m.frame.size.width.0 <= 335.1
                    && m.frame.size.height.0 >= 30.,
                "{name}: {m:?}"
            );
            (id, p.accessibility.state.selected)
        };
        for name in ["drafts/旧稿.md", "山城写作稿.md（未保存缓冲）"] {
            assert!(
                props
                    .values()
                    .any(|p| p.accessibility.label.as_deref() == Some(name)),
                "{name}"
            );
        }
        assert!(target("compare.tabs").1);
        assert!(target("compare.raw").1);
        assert!(!target("compare.visible").1);
        let badge = format!("{} {step} / 2", tr("compare.changes"));
        assert!(texts.values().any(|t| t == &badge));
        let id = target(key).0;
        assert!(core.component_event(id, EventKind::Press, &EventPayload::None));
    }
}

#[test]
fn comparison_keeps_aligned_columns_and_highlights_the_second_and_fourth_rows() {
    use crate::app_shell::reading_column_tests::settle_layout;
    use nsh_core::{EventKind, EventPayload, MountItem};
    let mut core = Core::new(ApproxTextEngine, Size::new(px(960.), px(640.)));
    core.set_environment(Environment {
        os: Os::Windows,
        ..Default::default()
    });
    core.mount_root(&Root::new::<NavigationFixture>(|| ()));
    let mut props = HashMap::new();
    for active in [0, 1] {
        settle_layout(&mut core, |item| match item {
            MountItem::ViewProps { id, props: p } => {
                props.insert(id, p);
            }
            MountItem::AccessibilityLabel { id, label } => {
                if let Some(p) = props.get_mut(&id) {
                    p.accessibility.label = label;
                }
            }
            MountItem::Delete { id } => {
                props.remove(&id);
            }
            _ => {}
        });
        let slots = |name: &str| {
            let mut measured = props
                .iter()
                .filter_map(|(&id, p)| {
                    (p.test_id.as_deref() == Some(name))
                        .then(|| core.measure(id))
                        .flatten()
                })
                .collect::<Vec<_>>();
            measured.sort_by(|a, b| {
                a.page
                    .y
                    .0
                    .total_cmp(&b.page.y.0)
                    .then(a.page.x.0.total_cmp(&b.page.x.0))
            });
            measured
        };
        let hd = slots("texzi.compare.headings");
        assert_eq!(hd.len(), 1);
        assert!((hd[0].frame.size.height.0 - 39.).abs() <= 1., "{hd:?}");
        let left = slots("texzi.compare.base");
        let right = slots("texzi.compare.current");
        assert_eq!((left.len(), right.len()), (1, 1));
        assert!((left[0].frame.size.width.0 - right[0].frame.size.width.0).abs() <= 1.);
        let gutter = slots("texzi.compare.gutter");
        assert_eq!(gutter.len(), 8);
        assert!(
            gutter
                .iter()
                .all(|m| (m.frame.size.width.0 - 34.).abs() <= 1.)
        );
        let del = slots("texzi.compare.deleted");
        let add = slots("texzi.compare.inserted");
        let plain = slots("texzi.compare.neutral");
        assert_eq!((del.len(), add.len(), plain.len()), (2, 2, 4));
        for n in 0..2 {
            assert_eq!(plain[n * 2].page.y, gutter[n * 4].page.y);
            assert_eq!(del[n].page.y, gutter[n * 4 + 2].page.y);
            assert_eq!(del[n].page.y, add[n].page.y);
            assert!((del[n].frame.size.height.0 - 22.).abs() <= 1.);
            assert!((del[n].page.x.0 - left[0].page.x.0).abs() <= 1.);
            assert!((add[n].page.x.0 - right[0].page.x.0).abs() <= 1.);
        }
        let frames = slots("texzi.compare.active-hunk");
        assert_eq!(frames.len(), 2);
        assert!(frames.iter().all(|m| m.page.y == del[active].page.y));
        if active == 0 {
            let (&next, _) = props
                .iter()
                .find(|(_, p)| p.accessibility.label.as_deref() == Some(tr("compare.next")))
                .unwrap();
            assert!(core.component_event(next, EventKind::Press, &EventPayload::None));
        }
    }
}

#[test]
fn column_names_only_reveal_trusted_workspace_components() {
    let root = Some(Path::new(r"D:\fixtures"));
    for (path, expected) in [
        (r"\\?\D:\fixtures\drafts\旧稿.md", "drafts/旧稿.md"),
        (r"D:\fixtures\other\旧稿.md", "other/旧稿.md"),
        (r"D:\fixtures\..\private\旧稿.md", "旧稿.md"),
        (r"D:\fixtures-extra\private\旧稿.md", "旧稿.md"),
        (r"\\server\private\旧稿.md", "旧稿.md"),
    ] {
        assert_eq!(
            column_name(root, Path::new(path)).as_deref(),
            Some(expected)
        );
    }
    assert_eq!(
        column_name(None, Path::new(r"D:\private\旧稿.md")).as_deref(),
        Some("旧稿.md")
    );
}
