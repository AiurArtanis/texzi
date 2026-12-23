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
