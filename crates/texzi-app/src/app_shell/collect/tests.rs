use super::*;
use crate::quick_open::FolderRules;
use texzi_search::Rope;

fn named_buffer(path: PathBuf) -> Buffer {
    Buffer {
        id: 7,
        name: "草稿.md".into(),
        path: Some(path),
        dirty: true,
        snapshot: Some((12, Rope::from_str("甲\n新稿🌟\n乙"))),
    }
}

#[test]
fn mixed_sources_keep_unsaved_bytes_disclose_skips_and_never_export_the_root() {
    let base = std::env::temp_dir().join(format!(
        "texzi-collect-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&base).unwrap();
    let root = base.canonicalize().unwrap();
    let dir = root.join("notes");
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("草稿.md");
    std::fs::write(&path, "旧稿").unwrap();
    std::fs::write(dir.join("a 2.md"), "甲\r\n乙").unwrap();
    std::fs::write(dir.join("b.txt"), "B").unwrap();
    std::fs::write(dir.join("icon.png"), b"not text").unwrap();
    std::fs::write(dir.join("bad.txt"), [0xff, 0x30]).unwrap();
    std::fs::write(dir.join("bad.bin"), [0, 1]).unwrap();
    std::fs::write(dir.join("huge.txt"), vec![b'a'; scan::BYTES + 1]).unwrap();
    std::fs::write(dir.join("secret.md"), "secret").unwrap();
    let policy = FolderRules {
        exclude_globs: vec!["notes/secret.md".into()],
        ..Default::default()
    }
    .compile();
    let stop = AtomicBool::new(false);
    let mut p = scan::run(
        Some(root.clone()),
        policy,
        Request::Paths(vec![path.clone(), dir.clone()]),
        vec![named_buffer(path)],
        &stop,
    );
    assert_eq!(p.items.len(), 3);
    assert_eq!(p.items[0].text.as_ref(), "甲\n新稿🌟\n乙");
    assert!(p.items[0].dirty);
    assert!(!p.items[1].dirty);
    for reason in [
        "collect.duplicate",
        "collect.binary",
        "collect.excluded",
        "collect.limit",
        "collect.encoding",
    ] {
        assert!(
            p.skipped.iter().any(|(_, r)| *r == reason),
            "{reason} {:?}",
            p.skipped
        );
    }
    let link = compose(&p.items, Format::Links, false);
    assert!(link.contains("(./notes/a%202.md)"));
    assert!(!link.contains("texzi-collect-"));
    for format in [Format::Quote, Format::Full, Format::Links] {
        let hidden = compose(&p.items, format, true);
        assert!(!hidden.contains("notes/"));
        assert!(!hidden.contains("secret"));
        assert!(!hidden.contains("旧稿"));
    }
    let quote = compose(&p.items, Format::Quote, false);
    assert!(quote.contains("> 甲\n> 新稿🌟\n> 乙"));
    p.items.swap(0, 2);
    let full = compose(&p.items, Format::Full, false);
    assert!(full.starts_with("### notes/b.txt"));
    let old = p.items[1].version.clone();
    std::fs::write(dir.join("a 2.md"), "丙\r\n乙").unwrap();
    assert!(old != scan::read_disk(&dir.join("a 2.md"), &stop).unwrap().0);
    assert_eq!(full, compose(&p.items, Format::Full, false));
    stop.store(true, Ordering::Release);
    assert!(
        scan::run(
            Some(root),
            FolderRules::default().compile(),
            Request::Paths(vec![dir]),
            vec![],
            &stop
        )
        .items
        .is_empty()
    );
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn repeated_hits_use_the_actual_revision_and_utf8_byte_range() {
    let hit = |revision, range, text: &str| Hit {
        path: None,
        doc: Some(7),
        revision: Some(revision),
        range,
        text: text.into(),
    };
    let rows = vec![
        hit(12, 4..14, "新稿🌟"),
        hit(12, 4..14, "新稿🌟"),
        hit(11, 4..14, "新稿🌟"),
        hit(12, 5..14, "新稿🌟"),
        hit(12, 4..14, "旧稿🌟"),
        hit(12, 0..3, "甲"),
    ];
    let mut buffer = named_buffer("unused".into());
    buffer.path = None;
    let p = scan::run(
        None,
        None,
        Request::Hits(rows),
        vec![buffer],
        &AtomicBool::new(false),
    );
    assert_eq!(p.items.len(), 2);
    assert_eq!(p.items[0].text.as_ref(), "新稿🌟");
    assert_eq!(
        p.skipped
            .iter()
            .filter(|(_, r)| *r == "collect.changed")
            .count(),
        3
    );
    assert_eq!(
        p.skipped
            .iter()
            .filter(|(_, r)| *r == "collect.duplicate")
            .count(),
        1
    );
}

#[test]
fn an_over_budget_selection_is_not_returned_as_a_prefix() {
    let text = "a".repeat(scan::BYTES + 1);
    let hit = Hit {
        path: None,
        doc: Some(7),
        revision: Some(1),
        range: 0..text.len(),
        text: String::new(),
    };
    let b = Buffer {
        id: 7,
        name: "X".into(),
        path: None,
        dirty: true,
        snapshot: Some((1, Rope::from_str(&text))),
    };
    let p = scan::run(
        None,
        None,
        Request::Hits(vec![hit]),
        vec![b],
        &AtomicBool::new(false),
    );
    assert!(p.items.is_empty());
    assert_eq!(p.skipped[0].1, "collect.limit");
}
