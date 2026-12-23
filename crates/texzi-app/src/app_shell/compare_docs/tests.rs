use super::*;
use nsh_core::{
    ApproxTextEngine, Core, Size,
    element::{Environment, Root},
    platform::Os,
};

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
    assert!(!left.stale(&shell));
    assert_eq!(&*sample.raw, "甲\r\n乙");
    let diff = model::Diff::new([&left.raw, &sample.raw], false).unwrap();
    shell.compare.result.set(Some(Rc::new(ResultView {
        pair: [left, sample],
        request: Request::Peer(Rc::downgrade(&peer)),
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
    let body = shell.add_with_mode(NativeView::fixture("新\n同\n乙"), None, Some(false));
    let peer = shell.add_with_mode(NativeView::fixture("旧\n同\n甲"), None, Some(false));
    open_for(&shell, body.clone());
    let left = buffer(&shell, &peer, false).unwrap();
    let right = buffer(&shell, &body, false).unwrap();
    let diff = model::Diff::new([&left.raw, &right.raw], false).unwrap();
    shell.compare.result.set(Some(Rc::new(ResultView {
        pair: [left, right],
        request: Request::Peer(Rc::downgrade(&peer)),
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
        assert!(target("compare.tabs").1);
        assert!(target("compare.raw").1);
        assert!(!target("compare.visible").1);
        let badge = format!("{} {step} / 2", tr("compare.changes"));
        assert!(texts.values().any(|t| t == &badge));
        let id = target(key).0;
        assert!(core.component_event(id, EventKind::Press, &EventPayload::None));
    }
}
