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
fn every_blank_line_has_its_own_place_however_many_gaps_there_are() {
    for gap in 2..7 {
        for blocks in 1..9 {
            let source = vec!["ab"; blocks].join(&"\n".repeat(gap)) + "\n\n\n";
            let ordinary = projection(&source);
            let mut line = 0;
            for text in source.split('\n') {
                let at = line;
                line += text.len() + 1;
                if !text.is_empty() {
                    continue;
                }
                let mut p = ordinary.follow(source.clone(), Vec::new(), None).unwrap();
                p.show_blank_line_at(at, &[]);
                let rich = p.rich_position(at).expect("a place");
                assert_eq!(p.doc.resolve(rich).unwrap().parent().content().size(), 0);
                assert_eq!(p.source_position(rich), Some(at), "{source:?}");
                let before = p.doc.text_between(0, rich, Some("\n"), None);
                let above = source[..at].matches('a').count();
                assert_eq!(before.matches('a').count(), above, "{source:?} {at}");
            }
        }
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

#[test]
fn a_position_of_the_ordinary_display_finds_its_place_on_screen_and_back() {
    let source = "前 **粗** [链](a.md) 后\n\n- 甲\n  - **乙** 丙\n\n| a | **b** |\n|---|---|\n| `c` | d |\n\n尾 **末**";
    let ordinary = projection(source);
    let places: Vec<_> = (0..=ordinary.doc.content().size())
        .filter(|&pos| ordinary.doc.resolve(pos).unwrap().parent().is_textblock())
        .filter_map(|pos| Some((pos, ordinary.source_position(pos)?)))
        .collect();
    assert!(places.len() > 20);
    let plain: Vec<_> = places.iter().map(|place| place.0..place.0).collect();
    for caret in ["粗", "甲", "乙", "**b", "`c", "末"] {
        let mut p = projection(source);
        let at = source.find(caret).unwrap();
        assert!(p.show_source_at(at, at, &[]), "{caret}");
        let shown: Vec<_> = p
            .shown_ranges(&plain)
            .into_iter()
            .map(Option::unwrap)
            .collect();
        for (&(pos, byte), on_screen) in places.iter().zip(&shown) {
            assert_eq!(
                p.source_position(on_screen.start),
                Some(byte),
                "{caret}: {pos} on screen at {on_screen:?}"
            );
        }
        let back = p.plain_ranges(&shown);
        assert_eq!(
            back,
            plain.iter().cloned().map(Some).collect::<Vec<_>>(),
            "{caret}"
        );
        // A word is the word itself, without the markup around it.
        for word in ["粗", "链", "乙", "丙", "b", "c", "末"] {
            let byte = source.find(word).unwrap();
            let start = ordinary.nearest_rich_position(byte).unwrap();
            let range = p.shown_ranges(&[start..start + 1])[0].clone().unwrap();
            let text = p.doc.text_between(range.start, range.end, None, None);
            assert_eq!(text, word, "caret at {caret}");
            assert_eq!(p.plain_ranges(&[range]), [Some(start..start + 1)]);
        }
    }
}
