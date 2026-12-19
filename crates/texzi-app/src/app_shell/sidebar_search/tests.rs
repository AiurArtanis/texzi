use super::*;

#[test]
fn same_line_occurrences_obey_case_word_and_preview_bounds() {
    let rope = Rope::from_str("Cat cat scatter\nCAT\n猫cat");
    let live = AtomicBool::new(false);
    for (sensitive, whole, offsets) in [
        (false, false, vec![0, 4, 9, 16, 23]),
        (true, false, vec![4, 9, 23]),
        (false, true, vec![0, 4, 16, 23]),
        (true, true, vec![4, 23]),
    ] {
        let options = Options {
            case_sensitive: sensitive,
            whole_word: whole,
        };
        let matcher = Matcher::Literal(Literal::new("cat", options).unwrap());
        let all = matcher
            .ranges(&rope, "cat", options, offsets.len(), &live)
            .unwrap();
        assert!(!all.more);
        assert_eq!(
            all.ranges.iter().map(|r| r.start).collect::<Vec<_>>(),
            offsets
        );
        let bounded = matcher.ranges(&rope, "cat", options, 1, &live).unwrap();
        assert!(bounded.more);
        assert_eq!(bounded.ranges, all.ranges[..1]);
    }
}

#[test]
fn snippets_keep_absolute_match_offsets_through_multiline_and_zero_width_hits() {
    let rope = Rope::from_str("😀abc\n下\n");
    let path = Path::new("文.txt");
    let hit = SearchHit::preview(path, &rope, 5..11, None);
    assert_eq!((hit.line, hit.column, hit.source_match), (1, 4, 5..11));
    assert_eq!(&hit.text[hit.matched], "bc");
    let hit = SearchHit::preview(path, &rope, rope.len_bytes()..rope.len_bytes(), None);
    assert_eq!((hit.line, hit.column), (3, 1));
    assert!(hit.matched.is_empty());
}

#[test]
fn folder_rules_share_the_file_budget_but_report_decode_and_size_skips_separately() {
    let root = std::env::temp_dir().join(format!("texzi-rules-content-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    for (name, bytes) in [
        ("a.json", b"needle".as_slice()),
        ("b.md", b"needle"),
        ("c.txt", &[0xff]),
        ("z.md", b"needle"),
    ] {
        std::fs::write(root.join(name), bytes).unwrap();
    }
    std::fs::write(root.join("d.md"), vec![b'x'; FOLDER_SEARCH_BYTES + 1]).unwrap();
    let r = crate::quick_open::FolderRules {
        max_scan_files: 3,
        exclude_globs: vec!["*.json".into()],
    };
    let report = scan_folder_with_rules(
        root.clone(),
        "needle".into(),
        Flags::default(),
        Arc::new(AtomicBool::new(false)),
        r,
    );
    assert_eq!(
        (
            report.scanned,
            report.large,
            report.unsupported,
            report.ignored
        ),
        (1, 1, 1, 1)
    );
    assert!(report.limited && report.file_limit);
    assert_eq!(report.hits.len(), 1);
    assert_eq!(report.hits[0].path, root.join("b.md"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn disk_preview_keeps_the_adjacent_lines_bounded_and_preserves_source_coordinates() {
    let body = Rope::from_str(&format!("{}\n中😀 needle\nafter\n", "前".repeat(200)));
    let from = body.to_string().find("needle").unwrap();
    let hit = SearchHit::preview(
        Path::new("note.md"),
        &body,
        from..from + 6,
        Some(Arc::new(FileStamp::new(&body))),
    );
    assert_eq!(hit.adjacent, Some(("前".repeat(120), "after".into())));
    assert_eq!(&hit.text[hit.matched], "needle");
    assert_eq!((hit.line, hit.column), (2, 5));
}

#[test]
fn watcher_delta_only_reloads_changed_files_and_rebuilds_on_subtrees() {
    let root = std::env::temp_dir().join(format!("texzi-delta-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let search = |delta| {
        scan_update(
            root.clone(),
            "needle".into(),
            Flags::default(),
            Arc::new(AtomicBool::new(false)),
            Default::default(),
            delta,
        )
    };
    let first = root.join("a.md");
    let other = root.join("b.md");
    let renamed = root.join("c.md");
    std::fs::write(&first, b"needle").unwrap();
    std::fs::write(&other, b"needle").unwrap();
    let initial = search(None);
    assert_eq!(initial.hits.len(), 2);
    std::fs::write(&first, [0xff]).unwrap();
    let updated = search(Some((initial, BTreeSet::from(["a.md".into()]))));
    assert_eq!(updated.visited, [first.clone()]);
    assert_eq!(
        (updated.hits.len(), updated.unsupported, updated.scanned),
        (1, 1, 1)
    );
    assert_eq!(updated.hits[0].path, other);
    std::fs::rename(&first, &renamed).unwrap();
    std::fs::write(&renamed, b"needle again").unwrap();
    let renamed_result = search(Some((
        updated,
        BTreeSet::from(["a.md".into(), "c.md".into()]),
    )));
    assert_eq!(renamed_result.visited, [renamed]);
    assert_eq!((renamed_result.skipped, renamed_result.scanned), (0, 2));
    assert!(renamed_result.hits == search(None).hits);
    std::fs::create_dir(root.join("new")).unwrap();
    std::fs::write(root.join("new/extra.txt"), b"needle").unwrap();
    let rebuilt = search(Some((renamed_result, BTreeSet::from(["new".into()]))));
    assert_eq!((rebuilt.visited.len(), rebuilt.hits.len()), (3, 3));
    std::fs::remove_dir_all(root).unwrap();
}
