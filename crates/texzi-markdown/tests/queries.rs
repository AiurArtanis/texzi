use texzi_markdown::{outline, wiki::WikiIndex};

#[test]
fn same_source_respects_each_consumers_math_and_offsets() {
    let source = "---\ntitle: [[hidden]]\n---\n\n# $x$ [[page]]\n\n~~~\n[[code]]\n~~~";
    let (entries, cut) = outline::extract(source).unwrap();
    assert!(!cut);
    assert_eq!(entries.len(), 1);
    let heading = &entries[0];
    assert_eq!(heading.title, "$x$ [[page]]");
    assert_eq!(&source[heading.span.clone()], "# $x$ [[page]]");
    assert_eq!(heading.content, source.find("$x$").unwrap());
    let wiki = WikiIndex::new(source);
    assert_eq!(wiki.links().len(), 1);
    let link = &wiki.links()[0];
    assert_eq!(&source[link.source.clone()], "[[page]]");
    assert!(WikiIndex::new("$[[hidden]]$").links().is_empty());
}

#[test]
fn outline_reports_budget_and_truncation_separately() {
    let rows = "# H\n".repeat(512);
    assert!(!outline::extract(&rows).unwrap().1);
    let (headings, truncated) = outline::extract(&(rows + "# extra")).unwrap();
    assert_eq!(headings.len(), 512);
    assert!(truncated);
    assert_eq!(
        outline::extract(&"a".repeat(outline::MAX_BYTES + 1)),
        Err(outline::OutlineError::Limited)
    );
}

#[test]
fn wiki_slugs_and_literal_headings_preserve_first_match_in_both_orders() {
    for source in ["# A B\n\n# A-B", "# A-B\n\n# A B"] {
        let index = WikiIndex::new(source);
        assert_eq!(index.heading("  a-B "), Some(2));
        assert_eq!(index.heading("A B"), source.find("A B"));
        assert_eq!(index.heading("a b c"), None);
    }
}
