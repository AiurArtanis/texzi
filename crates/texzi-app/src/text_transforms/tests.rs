use super::*;
use texzi_document::{ModeTag, Profile, Selection, SelectionSet, Store};

fn prepare(
    original: &str,
    scope: Scope,
    operation: Operation,
    limit: usize,
) -> (Store, Snapshot, Preview) {
    let mut store = Store::new(Default::default());
    let snapshot = store.open_utf8(original, Profile::default(), true).unwrap();
    let state = preview(
        snapshot.clone(),
        scope,
        operation,
        limit,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert_eq!(
        store.snapshot(snapshot.doc).unwrap().revision,
        snapshot.revision
    );
    assert_eq!(snapshot.body.to_utf8(), original.as_bytes());
    assert_eq!(store.history_depth(snapshot.doc).unwrap(), (0, 0));
    (store, snapshot, state)
}

fn apply_and_undo(store: &mut Store, snapshot: &Snapshot, prepared: PreparedBulk, expected: &str) {
    let view = store
        .open_view(
            snapshot.doc,
            ModeTag::Source,
            SelectionSet::caret(snapshot, 0),
            Selection::caret(snapshot, 0).anchor,
            0,
        )
        .unwrap();
    let receipt = store.submit_bulk(view.id, view.epoch, prepared).unwrap();
    assert!(receipt.changed);
    assert_eq!(receipt.snapshot.body.to_utf8(), expected.as_bytes());
    assert_eq!(store.history_depth(snapshot.doc).unwrap(), (1, 0));
    let undone = store.undo(snapshot.doc).unwrap();
    assert_eq!(undone.snapshot.body.to_utf8(), snapshot.body.to_utf8());
    assert!(Arc::ptr_eq(&undone.snapshot.body, &snapshot.body));
}

#[test]
fn text_transforms_sort_is_stable_natural_and_preserves_mixed_eol_and_outside_scope() {
    let original = "\u{feff}保留\r\nx10\nx2\r\nX02\rx1\n尾巴";
    let operation = Operation::Sort(SortOptions {
        ignore_case: true,
        natural: true,
        descending: false,
    });
    let start = "保留\nx".len();
    let end = "保留\nx10\nx2\nX02\nx1\n".len();
    let scope = Scope::Selection(std::iter::once(start..end).collect());
    let (mut store, snapshot, preview) = prepare(original, scope, operation, 2);
    assert_eq!(preview.ranges, ["保留\n".len()..end]);
    assert_eq!(preview.stats.affected_lines, 2);
    assert_eq!(
        preview.rows.iter().map(|row| row.line).collect::<Vec<_>>(),
        [2, 5]
    );
    assert!(!preview.rows_truncated);
    apply_and_undo(
        &mut store,
        &snapshot,
        preview.prepared.unwrap(),
        "\u{feff}保留\r\nx1\nx2\r\nX02\rx10\n尾巴",
    );
    assert_eq!(
        natural_cmp("z99999999999999999999", "z100000000000000000000"),
        Ordering::Less
    );
}

#[test]
fn text_transforms_dedup_adjacent_trim_keeps_first_bytes_and_original_eof_shape() {
    let original = "猫  \r\n猫\n错\r\n猫\n猫";
    let op = Operation::Deduplicate(DedupOptions {
        ignore_surrounding_whitespace: true,
        adjacent_only: true,
    });
    let (mut store, snapshot, preview) = prepare(original, Scope::Document, op, 2);
    assert_eq!(preview.stats.deleted_lines, 2);
    assert!(preview.rows.iter().all(|row| row.after.is_none()));
    apply_and_undo(
        &mut store,
        &snapshot,
        preview.prepared.unwrap(),
        "猫  \r\n错\r\n猫",
    );
}

#[test]
fn text_transforms_whitespace_trim_preserves_breaks_and_reports_preview_truncation() {
    let (mut store, snapshot, preview) = prepare(
        "ä \t\r\n\u{3000}\n终点\u{2028} ",
        Scope::Document,
        Operation::Whitespace(WhitespaceOperation::TrimLineEnd),
        1,
    );
    assert_eq!(preview.stats.affected_lines, 3);
    assert_eq!(preview.stats.deleted_lines, 0);
    assert!(preview.rows_truncated);
    assert_eq!(
        preview.rows,
        [Row {
            line: 1,
            before: "ä \t".into(),
            after: Some("ä".into())
        }]
    );
    apply_and_undo(
        &mut store,
        &snapshot,
        preview.prepared.unwrap(),
        "ä\r\n\n终点\u{2028}",
    );
}

#[test]
fn text_transforms_blank_only_selection_at_eof_cannot_consume_earlier_crlf() {
    let (mut store, snapshot, preview) = prepare(
        "前\r\n   ",
        Scope::Selection(std::iter::once("前\n".len().."前\n   ".len()).collect()),
        Operation::Whitespace(WhitespaceOperation::RemoveBlankLines),
        200,
    );
    assert_eq!(preview.stats.deleted_lines, 1);
    apply_and_undo(&mut store, &snapshot, preview.prepared.unwrap(), "前\r\n");

    let (mut store, snapshot, preview) = prepare(
        "x\r\n \r\n\t\ny\n",
        Scope::Document,
        Operation::Whitespace(WhitespaceOperation::CollapseBlankLines),
        200,
    );
    assert_eq!(preview.stats.deleted_lines, 1);
    apply_and_undo(
        &mut store,
        &snapshot,
        preview.prepared.unwrap(),
        "x\r\n \r\ny\n",
    );
}

#[test]
fn text_transforms_regex_capture_parts_retain_source_eol_and_skip_identical_text() {
    let mut store = Store::new(Default::default());
    let snapshot = store
        .open_utf8("前\r\n猫\nA\r\n尾", Profile::default(), true)
        .unwrap();
    let body = snapshot.body.source();
    let mut plan = Plan::new(snapshot.clone(), 200, Arc::new(AtomicBool::new(false)));
    let target = "前\n".len().."前\n猫\n".len();
    let capture = "前\n猫\n".len().."前\n猫\nA\n".len();
    plan.plan_replacement(target.clone(), [BulkPart::Literal("猫\r\n")])
        .unwrap();
    assert_eq!(plan.stats.replacements, 0);
    assert_eq!(plan.stats.affected_lines, 0);
    plan.plan_replacement(
        target.clone(),
        [BulkPart::Original(capture), BulkPart::Literal("新")],
    )
    .unwrap();
    let preview = plan
        .finish(std::iter::once(0..body.len_bytes()).collect())
        .unwrap();
    assert_eq!(preview.stats.replacements, 1);
    assert_eq!(
        preview.rows[0],
        Row {
            line: 2,
            before: "猫\n".into(),
            after: Some("A\n新".into())
        }
    );
    apply_and_undo(
        &mut store,
        &snapshot,
        preview.prepared.unwrap(),
        "前\r\nA\r\n新A\r\n尾",
    );
}

#[test]
fn text_transforms_net_identical_regex_edits_do_not_enable_apply() {
    let mut store = Store::new(Default::default());
    let snapshot = store.open_utf8("ab", Profile::default(), true).unwrap();
    let mut plan = Plan::new(snapshot, 200, Arc::new(AtomicBool::new(false)));
    plan.plan_replacement(0..1, []).unwrap();
    plan.plan_replacement(1..1, [BulkPart::Original(0..1)])
        .unwrap();
    plan.stats.matches = 2;
    let preview = plan.finish(std::iter::once(0..2).collect()).unwrap();
    assert!(preview.prepared.is_none());
    assert!(preview.rows.is_empty());
    assert_eq!(
        preview.stats,
        Stats {
            matches: 2,
            ..Stats::default()
        }
    );
}

#[test]
fn text_transforms_reject_invalid_empty_and_cancelled_scopes_and_leave_noop_unprepared() {
    let mut store = Store::new(Default::default());
    let snapshot = store.open_utf8("猫\na", Profile::default(), true).unwrap();
    let op = Operation::Whitespace(WhitespaceOperation::TrimLineEnd);
    assert_eq!(
        resolved_ranges(&snapshot, &Scope::Selection(vec![]), &op),
        Err(Error::EmptySelection)
    );
    assert_eq!(
        resolved_ranges(
            &snapshot,
            &Scope::Selection(std::iter::once(1..3).collect()),
            &op
        ),
        Err(Error::InvalidSelection)
    );
    let cancel = Arc::new(AtomicBool::new(true));
    assert!(matches!(
        preview(snapshot.clone(), Scope::Document, op.clone(), 200, cancel),
        Err(Error::Document(texzi_document::Error::Cancelled))
    ));
    assert!(matches!(
        preview(
            snapshot.clone(),
            Scope::Document,
            Operation::Regex(RegexOptions::default()),
            200,
            Arc::new(AtomicBool::new(false))
        ),
        Err(Error::EmptyPattern)
    ));
    let no_change = preview(
        snapshot,
        Scope::Document,
        op,
        200,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    assert!(no_change.prepared.is_none());
    assert_eq!(no_change.stats, Stats::default());
}
