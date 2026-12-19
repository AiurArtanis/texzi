use super::*;

#[test]
fn siblings_share_queries_and_late_results_cannot_replace_a_new_revision() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let left = NativeView::fixture("# Old\n\n[[Page]]\n");
    let right = left.sibling_source().unwrap();
    let old = right.markdown_analysis().unwrap();
    assert!(Arc::ptr_eq(&old, &left.markdown_analysis().unwrap()));
    let source = left.snapshot().unwrap();
    left.edit(
        source.revision,
        source.view_epoch,
        vec![(2..5, "New".to_owned())],
        ExternalSelections {
            ranges: vec![(5, 5)],
            primary: 0,
        },
        ExternalEditKind::Typing,
    )
    .unwrap();
    let edited = right.markdown_analysis().unwrap();
    assert!(!Arc::ptr_eq(&edited, &old));
    assert_eq!(edited.wiki().unwrap().heading("New"), Some(2));
    // Model a slow worker completing the first snapshot after the second.
    assert_eq!(old.outline().unwrap().0[0].title, "Old");
    assert!(Arc::ptr_eq(&edited, &left.markdown_analysis().unwrap()));
    assert_eq!(edited.outline().unwrap().0[0].title, "New");
    left.undo_redo(true).unwrap();
    let undo = right.markdown_analysis().unwrap();
    assert_ne!(undo.revision(), old.revision());
    assert_eq!(undo.outline().unwrap().0[0].title, "Old");
    let reopened = NativeView::fixture("# Old\n\n[[Page]]\n");
    let other = reopened.markdown_analysis().unwrap();
    assert_eq!(old.revision(), other.revision());
    assert!(!Arc::ptr_eq(&old, &other));
    drop(left);
    drop(right);
    assert_eq!(Arc::strong_count(&undo), 1);
}
