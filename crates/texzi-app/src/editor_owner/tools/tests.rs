use super::*;

fn fixture(raw: &str, ranges: &[(usize, usize)]) -> Rc<NativeView> {
    let view = NativeView::fixture(raw);
    view.select_ranges(ranges.to_vec(), 0).unwrap();
    view
}

fn bytes(view: &NativeView) -> String {
    String::from_utf8(view.current_body().unwrap().to_utf8()).unwrap()
}

fn ranges(view: &NativeView) -> Vec<(usize, usize)> {
    view.snapshot().unwrap().selections.ranges
}

fn within_runtime(check: impl FnOnce()) {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    check();
}

#[test]
fn paragraphs_move_and_copy_with_their_own_line_endings_in_one_undo() {
    within_runtime(|| {
        let raw = "a1\r\na2\n\n\r\nb1\nb2\r\n\r\nc";
        let view = fixture(raw, &[(4, 4)]);
        view.move_paragraph(true).unwrap();
        assert_eq!(bytes(&view), "b1\nb2\n\n\r\na1\r\na2\r\n\r\nc");
        assert_eq!(ranges(&view), [(12, 12)]);
        view.move_paragraph(false).unwrap();
        assert_eq!(bytes(&view), raw);
        assert!(view.move_paragraph(false).is_err());
        view.undo_redo(true).unwrap();
        view.undo_redo(true).unwrap();
        assert_eq!(bytes(&view), raw);
        assert_eq!(view.has_undo_redo().unwrap(), (false, true));

        let view = fixture("a\r\nb\r\n\r\nc", &[(2, 2)]);
        view.copy_paragraph().unwrap();
        assert_eq!(bytes(&view), "a\r\nb\r\n\r\na\r\nb\r\n\r\nc");
        assert_eq!(ranges(&view), [(7, 7)]);
        view.undo_redo(true).unwrap();
        assert_eq!(bytes(&view), "a\r\nb\r\n\r\nc");
    });
}

#[test]
fn selection_tools_find_paragraphs_pairs_and_columns() {
    within_runtime(|| {
        let view = fixture("x\n\na\nb\n\ny", &[(4, 4)]);
        view.select_paragraph().unwrap();
        assert_eq!(ranges(&view), [(3, 6)]);
        view.select_byte(2).unwrap();
        assert!(view.select_paragraph().is_err());

        let text = "f(a, [b \"c d\"], 「中」)";
        let view = fixture(text, &[(9, 9)]);
        for expected in ["c d", "b \"c d\"", "a, [b \"c d\"], 「中」"] {
            view.select_enclosed().unwrap();
            let (a, b) = ranges(&view)[0];
            assert_eq!(&text[a..b], expected);
        }
        assert!(view.select_enclosed().is_err());
        assert_eq!(enclosed("a) b (c", 3, 3), None);

        let view = fixture("abcd\nx\n中文字符", &[(1, 3)]);
        view.select_column().unwrap();
        assert_eq!(ranges(&view), [(1, 3), (6, 6)]);
        view.select_column().unwrap();
        assert_eq!(ranges(&view), [(1, 3), (6, 6), (10, 16)]);
        assert!(view.snapshot().unwrap().rectangular);
    });
}

#[test]
fn enclosing_pairs_count_the_brackets_inside_the_selection() {
    assert_eq!(enclosed("(a) (b)", 2, 5), None);
    assert_eq!(enclosed("((a) (b))", 3, 6), Some(1..8));
    // Half of a pair, and brackets that close nothing.
    assert_eq!(enclosed("[(a) b]", 2, 5), Some(1..6));
    assert_eq!(enclosed("(a (b)", 1, 2), None);
    assert_eq!(enclosed("(a) b)", 4, 5), None);
    assert_eq!(enclosed("()", 1, 1), None);
    within_runtime(|| {
        // Backward selections over siblings, next to multi-byte characters.
        let raw = "（🙂甲）\r\n（乙👩🏽‍💻）";
        let body = raw.replace('\r', "");
        let at = |mark: &str| body.find(mark).unwrap();
        let view = fixture(raw, &[(at("👩"), at("甲"))]);
        let before = ranges(&view);
        assert!(view.select_enclosed().is_err());
        assert_eq!(ranges(&view), before);
        assert_eq!(bytes(&view), raw);

        let text = "【（🙂（甲）（乙）👩🏽‍💻）】";
        let at = |mark: &str| text.find(mark).unwrap();
        let view = fixture(text, &[(at("乙"), at("甲"))]);
        for expected in ["🙂（甲）（乙）👩🏽‍💻", "（🙂（甲）（乙）👩🏽‍💻）"]
        {
            view.select_enclosed().unwrap();
            let (a, b) = ranges(&view)[0];
            assert_eq!(&text[a..b], expected);
        }
        let before = ranges(&view);
        assert!(view.select_enclosed().is_err());
        assert_eq!(ranges(&view), before);
        assert_eq!(bytes(&view), text);

        // One selection without a pair leaves all of them alone.
        let view = fixture("(a) (b) c", &[(1, 1), (8, 9)]);
        assert!(view.select_enclosed().is_err());
        assert_eq!(ranges(&view), [(1, 1), (8, 9)]);
    });
}

#[test]
fn newest_caret_leaves_first_and_edits_reset_the_order() {
    within_runtime(|| {
        let view = fixture("a a a a", &[(2, 3)]);
        view.select_next_match(false).unwrap();
        view.select_next_match(false).unwrap();
        view.select_next_match(false).unwrap();
        assert_eq!(ranges(&view), [(0, 1), (2, 3), (4, 5), (6, 7)]);
        for left in [
            vec![(2, 3), (4, 5), (6, 7)],
            vec![(2, 3), (4, 5)],
            vec![(2, 3)],
        ] {
            view.remove_last_caret().unwrap();
            assert_eq!(ranges(&view), left);
        }
        assert!(view.remove_last_caret().is_err());
    });
}

#[test]
fn case_tools_and_insertions_cover_every_selection_and_keep_breaks() {
    within_runtime(|| {
        let raw = "ab\r\ncd\nef";
        let view = fixture(raw, &[(5, 1), (6, 8)]);
        view.transform_selections(|text| format!("<{}>", text.to_uppercase()))
            .unwrap();
        assert_eq!(bytes(&view), "a<B>\r\n<CD>\n<EF>");
        assert_eq!(ranges(&view), [(9, 1), (10, 14)]);
        view.undo_redo(true).unwrap();
        assert_eq!(bytes(&view), raw);
        view.insert_at_carets("·").unwrap();
        assert_eq!(bytes(&view), "a·\n·");
        assert_eq!(ranges(&view), [(3, 3), (6, 6)]);
    });
}

#[test]
fn last_edit_steps_back_through_places_that_followed_the_text() {
    within_runtime(|| {
        let view = fixture("one\ntwo\nthree", &[(3, 3)]);
        assert!(view.previous_edit().is_none());
        view.insert_at_carets("!").unwrap();
        view.select_byte(view.text().unwrap().len()).unwrap();
        view.insert_at_carets("?").unwrap();
        view.select_byte(5).unwrap();
        view.insert_at_carets("#").unwrap();
        // The newest edit is at the caret, so the first step goes past it.
        let mut visited = Vec::new();
        for _ in 0..3 {
            let (_, at) = view.previous_edit().unwrap();
            visited.push(at);
            view.select_byte(at).unwrap();
        }
        assert_eq!(visited, [16, 4, 6]);
    });
}
