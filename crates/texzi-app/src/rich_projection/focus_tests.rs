use super::*;
use crate::rich_projection::manager;

fn projection(source: &str) -> Projection {
    Projection::parse(manager().schema(), source.into()).unwrap()
}

/// The shown text of a place, and the source its positions stand for.
fn text_of(p: &Projection) -> String {
    let focus = p.focused().unwrap();
    p.doc
        .text_between(focus.text.start, focus.text.end, None, Some("▫"))
}

#[test]
fn a_shown_leaf_maps_each_character_to_its_own_byte_and_leaves_no_trace() {
    for (source, at, expected) in [
        (
            "前 **粗** `码` [链](a.md)\n\n尾",
            3,
            "前 **粗** `码` [链](a.md)",
        ),
        ("## 标题 _斜_\n\n尾", 6, "标题 _斜_"),
        ("- A\n  - **B** &amp;\n- C", 8, "**B** &amp;"),
        ("> 甲 **乙**\n> 丙\n\n尾", 2, "甲 **乙**\n丙"),
        ("| a | **b** |\n|---|---|\n| `c\\|d` | e |", 27, "`c\\|d`"),
    ] {
        let mut p = projection(source);
        let ordinary = p.doc.clone();
        assert!(p.show_source_at(at, at, &[]), "{source:?}");
        assert_eq!(text_of(&p), expected, "{source:?}");
        assert_eq!(p.plain_doc(), &ordinary);
        let focus = p.focused().unwrap();
        let Place::Leaf { lines, .. } = &focus.place else {
            panic!("{source:?}");
        };
        let mut rich = focus.text.start;
        for (i, line) in lines.iter().enumerate() {
            rich += usize::from(i > 0);
            for (offset, ch) in source[line.clone()].char_indices() {
                assert_eq!(p.rich_position(line.start + offset), Some(rich));
                assert_eq!(p.source_position(rich), Some(line.start + offset));
                rich += ch.len_utf16();
            }
            assert_eq!(p.rich_position(line.end), Some(rich));
        }
        assert_eq!(rich, focus.text.end);
        assert!(p.unfocus());
        assert_eq!(p.doc, ordinary, "{source:?}");
    }
}

#[test]
fn a_blank_line_gets_one_place_and_the_ordinary_display_returns() {
    for (source, at, paragraphs) in [
        ("A\n\nB", 2, 3),
        // The other blank line has a row anyway.
        ("A\n\n\nB", 3, 4),
        ("A\n", 2, 2),
        ("\nA", 0, 2),
    ] {
        let mut p = projection(source);
        let ordinary = p.doc.clone();
        assert!(p.show_blank_line_at(at, &[]), "{source:?}");
        assert_eq!(p.doc.child_count(), paragraphs, "{source:?}");
        let rich = p.rich_position(at).unwrap();
        assert_eq!(p.doc.resolve(rich).unwrap().parent().content().size(), 0);
        assert_eq!(p.source_position(rich), Some(at), "{source:?}");
        assert!(p.unfocus());
        assert_eq!(p.doc, ordinary, "{source:?}");
    }
}

#[test]
fn rows_of_a_gap_stay_while_the_caret_moves_among_them() {
    // Three Enters wrote these lines; without a caret there are two rows.
    let mut p = projection("A\n\n\n\n\n\nB");
    assert_eq!(p.doc.child_count(), 4);
    assert_eq!(p.rows_around(3), [3, 5]);
    assert!(!p.show_blank_line_at(5, &[3, 5]));
    assert!(p.show_blank_line_at(5, &[3, 4]));
    assert_eq!(p.doc.child_count(), 5);
    assert_eq!(p.rows_around(5), [3, 4, 5]);
    assert!(p.show_blank_line_at(3, &[3, 4, 5]));
    assert_eq!(p.doc.child_count(), 5);
    // Rows of another place do not count.
    assert!(!p.show_blank_line_at(3, &[7]));
    assert_eq!(p.doc.child_count(), 4);
}

#[test]
fn a_row_with_more_cells_than_the_header_keeps_the_table_editable() {
    let source = "| a | b |\n|---|---|\n| c | d | e |\n| f | g |\n";
    let mut p = projection(source);
    let at = |text: &str| source.find(text).unwrap();
    for text in ["a", "b", "c", "d", "f", "g"] {
        assert!(p.rich_position(at(text)).is_some(), "{text}");
    }
    assert_eq!(p.rich_position(at("e")), None);
    let row = at("| c");
    assert!(p.show_row_at(at("e"), at("e"), row));
    assert!(text_of(&p).contains("| c | d | e |"));
    assert!(p.rich_position(at("e")).is_some());
    // The row below starts where it did in the source.
    assert!(p.rich_position(at("f")).is_some());
}
