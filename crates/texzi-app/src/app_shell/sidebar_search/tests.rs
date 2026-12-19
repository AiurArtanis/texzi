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
