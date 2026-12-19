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
            last_line: 1,
            before: "ä \t".into(),
            after: Some("ä".into()),
            hidden_changes: false,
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
            last_line: 3,
            before: "猫\nA".into(),
            after: Some("A\n新A".into()),
            hidden_changes: false,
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
fn text_transforms_regex_preview_combines_every_change_in_the_same_row() {
    let raw = "code:1 code:2\r\nkeep";
    let mut store = Store::new(Default::default());
    let snapshot = store.open_utf8(raw, Profile::default(), true).unwrap();
    let mut plan = Plan::new(snapshot.clone(), 200, Arc::new(AtomicBool::new(false)));
    plan.plan_replacement(0..6, [BulkPart::Literal("id:"), BulkPart::Original(5..6)])
        .unwrap();
    plan.plan_replacement(
        7..13,
        [BulkPart::Literal("id:"), BulkPart::Original(12..13)],
    )
    .unwrap();
    let len = snapshot.body.len_bytes();
    let preview = plan.finish(std::iter::once(0..len).collect()).unwrap();
    assert_eq!(preview.stats.affected_lines, 1);
    assert_eq!(
        preview.rows,
        [Row {
            line: 1,
            last_line: 1,
            before: "code:1 code:2".into(),
            after: Some("id:1 id:2".into()),
            hidden_changes: false,
        }]
    );
    apply_and_undo(
        &mut store,
        &snapshot,
        preview.prepared.unwrap(),
        "id:1 id:2\r\nkeep",
    );
}

#[test]
fn text_transforms_regex_preview_limits_changed_rows_not_matches() {
    const COUNT: usize = 401;
    let row = "code:042 ".repeat(32) + "另\u{2028}半";
    let raw = format!("{row}\r\n").repeat(COUNT);
    let mut store = Store::new(Default::default());
    let snapshot = store.open_utf8(&raw, Profile::default(), true).unwrap();
    let mut plan = Plan::new(snapshot.clone(), 200, Arc::new(AtomicBool::new(false)));
    for line in 0..COUNT {
        for col in 0..32 {
            let start = line * (row.len() + 1) + col * 9;
            plan.plan_replacement(
                start..start + 8,
                [
                    BulkPart::Literal("id:"),
                    BulkPart::Original(start + 5..start + 8),
                ],
            )
            .unwrap();
        }
    }
    let preview = plan
        .finish(std::iter::once(0..snapshot.body.len_bytes()).collect())
        .unwrap();
    let displayed = "id:042 ".repeat(32) + "另\u{2028}半";
    assert_eq!(preview.stats.affected_lines, 401);
    assert_eq!(preview.stats.replacements, 12_832);
    assert_eq!(preview.rows.len(), 200);
    assert!(preview.rows_truncated);
    for (i, actual) in preview.rows.iter().enumerate() {
        assert_eq!(actual.line, i + 1);
        assert_eq!(actual.last_line, i + 1);
        assert_eq!(actual.before, make_snippet(row.chars()));
        assert_eq!(
            actual.after.as_deref(),
            Some(make_snippet(displayed.chars()).as_str())
        );
    }
    apply_and_undo(
        &mut store,
        &snapshot,
        preview.prepared.unwrap(),
        &raw.replace("code:", "id:"),
    );
}

#[test]
fn text_transforms_regex_preview_shows_joined_text_and_a_touching_insertion() {
    let raw = "left\r\nright\nlast";
    let mut store = Store::new(Default::default());
    let snapshot = store.open_utf8(raw, Profile::default(), true).unwrap();
    let mut plan = Plan::new(snapshot.clone(), 200, Arc::new(AtomicBool::new(false)));
    plan.plan_replacement(4..5, []).unwrap();
    plan.plan_replacement(5..5, [BulkPart::Literal(" ")])
        .unwrap();
    let preview = plan
        .finish(std::iter::once(0..snapshot.body.len_bytes()).collect())
        .unwrap();
    assert_eq!(preview.stats.affected_lines, 2);
    assert_eq!(
        preview.rows,
        [Row {
            line: 1,
            last_line: 2,
            before: "left\nright".into(),
            after: Some("left right".into()),
            hidden_changes: false,
        }]
    );
    apply_and_undo(
        &mut store,
        &snapshot,
        preview.prepared.unwrap(),
        "left right\nlast",
    );
}

#[test]
fn text_transforms_regex_preview_keeps_preserved_terminal_lf_rows_separate() {
    const ROWS: usize = 401;
    let raw = "old\r\n".repeat(ROWS) + "tail";
    for capture in [true, false] {
        let mut store = Store::new(Default::default());
        let snapshot = store.open_utf8(&raw, Profile::default(), true).unwrap();
        let mut plan = Plan::new(snapshot.clone(), 200, Arc::new(AtomicBool::new(false)));
        for i in 0..ROWS {
            let start = 4 * i;
            let parts = if capture {
                [
                    BulkPart::Literal("new"),
                    BulkPart::Original(start + 3..start + 4),
                ]
            } else {
                [BulkPart::Literal("new\n"), BulkPart::Literal("")]
            };
            plan.plan_replacement(start..start + 4, parts).unwrap();
        }
        let preview = plan
            .finish(std::iter::once(0..snapshot.body.len_bytes()).collect())
            .unwrap();
        assert_eq!(preview.stats.affected_lines, ROWS);
        assert_eq!(preview.rows.len(), 200);
        assert!(preview.rows_truncated);
        for (i, actual) in preview.rows.iter().enumerate() {
            assert_eq!(actual.line, i + 1);
            assert_eq!(actual.last_line, i + 1);
            assert_eq!(actual.before, "old\n");
            assert_eq!(actual.after.as_deref(), Some("new\n"));
        }
        apply_and_undo(
            &mut store,
            &snapshot,
            preview.prepared.unwrap(),
            &("new\r\n".repeat(ROWS) + "tail"),
        );
    }
}

#[test]
fn text_transforms_regex_preview_joins_eof_insertion_only_after_removed_lf() {
    let raw = "a\r\n";
    for (replacement, expected, affected) in [("X", "aXX", 1), ("X\n", "aX\r\nX", 2)] {
        let mut store = Store::new(Default::default());
        let snapshot = store.open_utf8(raw, Profile::default(), true).unwrap();
        let mut plan = Plan::new(snapshot.clone(), 200, Arc::new(AtomicBool::new(false)));
        plan.plan_replacement(1..2, [BulkPart::Literal(replacement)])
            .unwrap();
        plan.plan_replacement(2..2, [BulkPart::Literal("X")])
            .unwrap();
        let preview = plan.finish(std::iter::once(0..2).collect()).unwrap();
        assert_eq!(preview.stats.affected_lines, affected);
        assert_eq!(preview.rows.len(), affected);
        let rendered = preview
            .rows
            .iter()
            .filter_map(|row| row.after.as_deref())
            .collect::<String>();
        assert_eq!(rendered, expected.replace("\r\n", "\n"));
        apply_and_undo(&mut store, &snapshot, preview.prepared.unwrap(), expected);
    }
}

#[test]
fn text_transforms_regex_preview_reports_changes_outside_a_cropped_row() {
    let prefix = "前".repeat(PREVIEW_CHARS_PER_CELL + 10);
    let raw = format!("{prefix}before\r\n");
    let mut store = Store::new(Default::default());
    let snapshot = store.open_utf8(&raw, Profile::default(), true).unwrap();
    let mut plan = Plan::new(snapshot.clone(), 200, Arc::new(AtomicBool::new(false)));
    let start = prefix.len();
    plan.plan_replacement(start..start + 6, [BulkPart::Literal("after")])
        .unwrap();
    let preview = plan
        .finish(std::iter::once(0..snapshot.body.len_bytes()).collect())
        .unwrap();
    assert_eq!(
        preview.rows[0].before.chars().count(),
        PREVIEW_CHARS_PER_CELL + 1
    );
    assert_eq!(
        preview.rows[0].after.as_deref(),
        Some(preview.rows[0].before.as_str())
    );
    assert!(preview.rows[0].hidden_changes);
    apply_and_undo(
        &mut store,
        &snapshot,
        preview.prepared.unwrap(),
        &format!("{prefix}after\r\n"),
    );
}

#[test]
fn text_transforms_preview_keeps_graphemes_whole_and_caps_total_text() {
    const LONG_ROWS: usize = 320;
    let prefix = "a".repeat(PREVIEW_CHARS_PER_CELL - 1);
    let rich = format!("{prefix}👩\u{200d}💻");
    assert_eq!(make_snippet(rich.chars()), format!("{prefix}…"));
    let line = "🐾".repeat(PREVIEW_CHARS_PER_CELL);
    let raw = format!("{line}\n").repeat(LONG_ROWS);
    let mut store = Store::new(Default::default());
    let snapshot = store.open_utf8(&raw, Profile::default(), true).unwrap();
    let mut plan = Plan::new(snapshot, MAX_PREVIEW_ROWS, Arc::new(AtomicBool::new(false)));
    for index in 0..LONG_ROWS {
        let before = line_text(&plan.body, index);
        plan.row(index, before, Some(&[BulkPart::Literal(&line)]), index);
    }
    let row_bytes = line.len() * 2;
    assert_eq!(plan.rows.len(), MAX_PREVIEW_TEXT_BYTES / row_bytes);
    assert_eq!(plan.preview_bytes, plan.rows.len() * row_bytes);
    assert!(plan.rows_truncated);
    assert_eq!(plan.stats.affected_lines, LONG_ROWS);
}

#[test]
fn text_transforms_whitespace_preview_reports_trimmed_tail_beyond_the_limit() {
    let original = "a".repeat(PREVIEW_CHARS_PER_CELL + 10) + "  \r\n";
    let (mut store, snapshot, preview) = prepare(
        &original,
        Scope::Document,
        Operation::Whitespace(WhitespaceOperation::TrimLineEnd),
        200,
    );
    assert_eq!(
        preview.rows[0].after.as_deref(),
        Some(preview.rows[0].before.as_str())
    );
    assert!(preview.rows[0].hidden_changes);
    apply_and_undo(
        &mut store,
        &snapshot,
        preview.prepared.unwrap(),
        &original.replace("  \r\n", "\r\n"),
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

#[test]
fn format_document_previews_preserve_spelling_and_undo_once() {
    use formatter::Format::*;
    for (format, source, expected) in [
        (
            Json(true),
            // No existing line ending: the fixture's default profile inserts CRLF.
            "{\"x\":1,\"x\":2}",
            "{\r\n  \"x\": 1,\r\n  \"x\": 2\r\n}",
        ),
        (
            Json(true),
            // A physical LF takes precedence over the default and survives at EOF.
            "{\"x\":1,\"x\":2}\n",
            "{\n  \"x\": 1,\n  \"x\": 2\n}\n",
        ),
        (
            Json(false),
            "{ \"z\" : 1.2300e+28, \"a\": \"a, b\\\"\" }\n",
            "{\"z\":1.2300e+28,\"a\":\"a, b\\\"\"}\n",
        ),
        (
            JsonLines,
            "\u{feff}{ \"a\": 1 }\r\n[ 2 ]\n",
            "\u{feff}{\"a\":1}\r\n[2]\n",
        ),
        (
            Toml,
            "# 说明\n[config]\nname='a=b' # keep\n",
            "# 说明\n[config]\nname = 'a=b' # keep\n",
        ),
        (
            Xml,
            "<?xml version=\"1.0\"?>\n<p a = '1'> 中 <b/> 文 <!--ok--></p>",
            "<?xml version=\"1.0\"?>\n<p a='1'> 中 <b /> 文 <!--ok--></p>",
        ),
    ] {
        let op = Operation::Format(format);
        let (mut store, snapshot, preview) = prepare(source, Scope::Document, op.clone(), 8);
        assert!(!preview.rows.is_empty());
        apply_and_undo(&mut store, &snapshot, preview.prepared.unwrap(), expected);
        assert!(
            prepare(expected, Scope::Document, op, 8)
                .2
                .prepared
                .is_none()
        );
    }
}

#[test]
fn format_document_rejects_bad_syntax_before_writing() {
    use formatter::Format::*;
    for (format, source, line) in [
        (Json(true), "{]", 1),
        (JsonLines, "{ \"x\": 3 }\n[}", 2),
        (Toml, "[t]\nx=@", 2),
        (Xml, "<a>\n</b>", 2),
        (Xml, "<!DOCTYPE a SYSTEM 'external'><a/>", 1),
    ] {
        let mut store = Store::new(Default::default());
        let snap = store.open_utf8(source, Profile::default(), true).unwrap();
        let result = preview(
            snap.clone(),
            Scope::Document,
            Operation::Format(format),
            8,
            Arc::new(AtomicBool::new(false)),
        );
        assert!(
            matches!(result,Err(Error::Format(_,l,c)) if l==line && c>0),
            "{source}"
        );
        assert_eq!(store.history_depth(snap.doc).unwrap(), (0, 0));
        assert_eq!(
            store.snapshot(snap.doc).unwrap().body.to_utf8(),
            source.as_bytes()
        );
    }
}
