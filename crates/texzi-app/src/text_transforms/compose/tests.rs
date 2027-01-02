use super::*;
use texzi_document::{ModeTag, Profile, Selection, SelectionSet, Store};

/// Runs one operation over the text between `«` and `»`, or over the whole
/// document without them, and checks that a single undo restores the bytes.
fn edited(marked: &str, compose: Compose) -> String {
    let mut selections = Vec::new();
    let mut original = String::new();
    let mut offset = 0;
    for ch in marked.chars() {
        match ch {
            '«' => selections.push(offset..offset),
            '»' => selections.last_mut().unwrap().end = offset,
            _ => {
                original.push(ch);
                // The Store reads CRLF as one LF.
                offset += if ch == '\r' { 0 } else { ch.len_utf8() };
            }
        }
    }
    let scope = if selections.is_empty() {
        Scope::Document
    } else {
        Scope::Selection(selections)
    };
    let mut store = Store::new(Default::default());
    let snapshot = store
        .open_utf8(&original, Profile::default(), true)
        .unwrap();
    let preview = preview(
        snapshot.clone(),
        scope,
        Operation::Compose(compose),
        20,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let Some(prepared) = preview.prepared else {
        return original;
    };
    assert!(preview.stats.affected_lines > 0 && !preview.rows.is_empty());
    let view = store
        .open_view(
            snapshot.doc,
            ModeTag::Source,
            SelectionSet::caret(&snapshot, 0),
            Selection::caret(&snapshot, 0).anchor,
            0,
        )
        .unwrap();
    let receipt = store.submit_bulk(view.id, view.epoch, prepared).unwrap();
    assert_eq!(store.history_depth(snapshot.doc).unwrap(), (1, 0));
    let undone = store.undo(snapshot.doc).unwrap();
    assert_eq!(undone.snapshot.body.to_utf8(), original.as_bytes());
    String::from_utf8(receipt.snapshot.body.to_utf8()).unwrap()
}

fn text(value: &str) -> String {
    value.to_owned()
}

#[test]
fn line_operations_keep_each_separator_where_it_was() {
    assert_eq!(edited("a\r\nb\nc", Compose::Reverse), "c\r\nb\na");
    let affix = |remove| Compose::Affix {
        prefix: text("- "),
        suffix: text(";"),
        remove,
        skip_blank: true,
    };
    assert_eq!(edited("甲\r\n\n乙", affix(false)), "- 甲;\r\n\n- 乙;");
    assert_eq!(
        edited("- 甲;\r\n\n乙;\n- 丙", affix(true)),
        "甲\r\n\n乙\n丙"
    );
    let number = Compose::Number(Number {
        start: 9,
        step: 1,
        digits: 2,
        separator: text(". "),
        skip_blank: true,
        strip: false,
    });
    assert_eq!(edited("x\r\n\ny\n", number), "09. x\r\n\n10. y\n");
    let trim = |chars: &str, start, end| Compose::TrimChars {
        chars: text(chars),
        start,
        end,
    };
    assert_eq!(edited("  a  \r\n**b**", trim("", true, true)), "a\r\n**b**");
    assert_eq!(edited("**b**\n*c", trim("*", true, false)), "b**\nc");
}

fn numbered(start: i64, digits: usize, separator: &str) -> Compose {
    Compose::Number(Number {
        start,
        step: 1,
        digits,
        separator: text(separator),
        skip_blank: true,
        strip: true,
    })
}

#[test]
fn numbering_again_replaces_every_label_it_can_write() {
    for (start, digits, separator, raw, expected) in [
        (-1, 2, ". ", "item", "-01. item"),
        (1, 2, ": ", "item", "01: item"),
        (1, 2, " 号：", "甲\r\n\n乙\n", "01 号：甲\r\n\n02 号：乙\n"),
        (-1, 1, ". ", "a\r\nb\nc", "-1. a\r\n0. b\n1. c"),
        (9, 2, "-", "a\r\n  b", "09-a\r\n10-  b"),
        // Separators that no number can be told apart from.
        (1, 2, "", "a\r\n7\nc", "01a\r\n027\n03c"),
        (1, 1, "00", "a\r\n42", "100a\r\n20042"),
        (1, 1, "0: ", "a\n12: b", "10: a\n20: 12: b"),
    ] {
        let number = |start| numbered(start, digits, separator);
        assert_eq!(edited(raw, number(start)), expected, "{separator:?}");
        assert_eq!(edited(expected, number(start)), expected, "{separator:?}");
        let own = !separator.is_empty() && !separator.starts_with('0');
        if own {
            // Another start still finds the old labels, and `edited` checks
            // that one undo brings their bytes back.
            let moved = edited(expected, number(start + 5));
            assert_eq!(moved, edited(raw, number(start + 5)), "{separator:?}");
        }
    }
    assert_eq!(
        edited("  -01. a\r\n2) b\n3、c", numbered(5, 1, ": ")),
        "5: a\r\n6: b\n7: c"
    );
    let mut kept = numbered(1, 2, ": ");
    let Compose::Number(options) = &mut kept else {
        unreachable!()
    };
    options.strip = false;
    assert_eq!(edited("01: a\r\n1. b", kept), "01: 01: a\r\n02: 1. b");
}

#[test]
fn numbering_keeps_digits_that_belong_to_the_text() {
    for (separator, raw, expected) in [
        (". ", "2024\r\n3.14 x\n-5", "7. 2024\r\n8. 3.14 x\n9. -5"),
        (":", "12:30 x\r\n42", "7:12:30 x\r\n8:42"),
        ("-", "2024-01-01\n-", "7-2024-01-01\n8--"),
        ("", "2024\r\n100", "72024\r\n8100"),
        ("0", "2024\r\n100", "702024\r\n80100"),
    ] {
        assert_eq!(edited(raw, numbered(7, 1, separator)), expected);
        assert_eq!(edited(expected, numbered(7, 1, separator)), expected);
    }
}

#[test]
fn tabs_columns_and_selection_scope_use_display_and_grapheme_columns() {
    let tabs = |to_spaces| Compose::Tabs {
        to_spaces,
        width: 4,
    };
    assert_eq!(edited("\ta\t中\tb", tabs(true)), "    a   中  b");
    assert_eq!(edited("      a  b", tabs(false)), "\t  a  b");
    let column = |pad| Compose::Column {
        column: 3,
        replace: 1,
        text: text("|"),
        pad,
    };
    assert_eq!(
        edited("e\u{301}👩🏽‍💻xy\r\na", column(false)),
        "e\u{301}👩🏽‍💻|y\r\na"
    );
    assert_eq!(edited("abcd\na", column(true)), "ab|d\na |");
    assert_eq!(
        edited("a\n«b\nc»\nd", Compose::Reverse),
        "a\nc\nb\nd",
        "lines outside the selection stay put"
    );
}

#[test]
fn join_split_and_items_edit_only_the_separators_they_own() {
    let join = |separator: &str, trim| Compose::Join {
        separator: text(separator),
        trim,
    };
    assert_eq!(
        edited("«a \r\n\n  b\nc»\r\nd", join(", ", true)),
        "a, b, c\r\nd"
    );
    assert_eq!(edited("«a \n b»", join("", false)), "a  b");
    assert_eq!(edited("«a»\n«b»\nc", join(" ", true)), "a b\nc");
    let split = |separator: &str| Compose::Split {
        separator: text(separator),
        trim: true,
    };
    assert_eq!(
        edited("x,y\r\n«a, b ,c»,d", split(",")),
        "x,y\r\na\r\nb\r\nc,d"
    );
    let items = |dedupe, descending| {
        Compose::SortItems(SortItems {
            separator: text(","),
            descending,
            ignore_case: true,
            dedupe,
        })
    };
    assert_eq!(
        edited("[«b, x10,\r\nx2, B»]", items(true, false)),
        "[b, x2,\r\nx10]"
    );
    assert_eq!(edited("«1,3, 2»", items(false, true)), "3,2, 1");
}

#[test]
fn splitting_at_blanks_merges_a_run_and_never_steps_back() {
    let split = |separator: &str, trim| Compose::Split {
        separator: text(separator),
        trim,
    };
    // A text without line breaks gets the profile's CRLF.
    // Trimming reaches past the next match, which starts inside this break.
    assert_eq!(edited("«a  b»", split(" ", true)), "a\r\nb");
    assert_eq!(edited("«a \t \t b c»", split(" ", true)), "a\r\nb\r\nc");
    assert_eq!(edited("«a\t\tb»", split("\t", true)), "a\r\nb");
    assert_eq!(edited("«甲   乙»", split("  ", true)), "甲\r\n乙");
    assert_eq!(edited("«a  b»", split(" ", false)), "a\r\n\r\nb");
    // Visible separators are never merged: each one is a break.
    assert_eq!(edited("«a,,b»", split(",", true)), "a\r\n\r\nb");
    assert_eq!(edited("«a , , b»", split(",", true)), "a\r\n\r\nb");
    assert_eq!(edited("«a x  x b»", split(" x ", true)), "a\r\n\r\nb");
}

#[test]
fn reflow_moves_only_breaks_that_are_out_of_place() {
    let reflow = |width| Compose::Reflow { width };
    assert_eq!(
        edited("one two three\r\nfour\n\nnext\r\nline", reflow(13)),
        "one two three\r\nfour\n\nnext line"
    );
    assert_eq!(
        edited("中文段落，自动\n换行", reflow(8)),
        "中文段\n落，自动\n换行"
    );
}

#[test]
fn filtering_counts_matches_and_never_eats_a_neighboring_line() {
    let filter = |pattern: &str, drop| {
        Compose::Filter(Filter {
            pattern: text(pattern),
            regex: false,
            case_sensitive: false,
            drop,
        })
    };
    assert_eq!(
        edited("Err 1\r\nok\nerr 2", filter("err", false)),
        "Err 1\r\nerr 2"
    );
    assert_eq!(edited("Err 1\r\nok\nerr 2", filter("err", true)), "ok");
    assert_eq!(edited("«err\nok»\nerr", filter("err", true)), "ok\nerr");
}

fn body(text: &str) -> Arc<Body> {
    let mut store = Store::new(Default::default());
    store
        .open_utf8(text, Profile::default(), true)
        .unwrap()
        .body
        .clone()
}

#[test]
fn matched_lines_merge_while_scanning_and_stop_at_the_limit() {
    let dense = body(&"xx\n".repeat(1000));
    let mut lines = MatchedLines::new(1);
    for at in 0..1000 {
        lines.add(&dense, at * 3..at * 3 + 1).unwrap();
        lines.add(&dense, at * 3 + 1..at * 3 + 2).unwrap();
    }
    assert_eq!((lines.runs.len(), lines.matches), (1, 2000));
    assert_eq!(lines.runs[0], 0..1000);

    let sparse = body("x\n\nx\n\nx");
    let mut lines = MatchedLines::new(2);
    lines.add(&sparse, 0..1).unwrap();
    lines.add(&sparse, 3..4).unwrap();
    assert_eq!(lines.add(&sparse, 6..7), Err(Error::PlanLimit));
    assert_eq!(lines.runs, [0..1, 2..3]);
}

#[test]
fn dense_filters_keep_line_ends_and_stop_when_cancelled() {
    let filter = |drop| {
        Compose::Filter(Filter {
            pattern: text("x"),
            regex: false,
            case_sensitive: true,
            drop,
        })
    };
    let dense = format!("{}ok\r\n{}", "xxxx\n".repeat(5000), "xxxx\n".repeat(5000));
    assert_eq!(edited(&dense, filter(true)), "ok\r\n");
    assert_eq!(edited(&dense, filter(false)), "xxxx\n".repeat(10_000));

    let mut store = Store::new(Default::default());
    let snapshot = store.open_utf8(&dense, Profile::default(), true).unwrap();
    let cancelled = preview(
        snapshot,
        Scope::Document,
        Operation::Compose(filter(true)),
        20,
        Arc::new(AtomicBool::new(true)),
    );
    assert!(cancelled.is_err());
}

#[test]
fn character_conversions_leave_numbers_code_and_line_breaks_alone() {
    let width = |to_half| Compose::Width { to_half };
    assert_eq!(edited("«ＡＢ　１\r\n中»Ｃ", width(true)), "AB 1\r\n中Ｃ");
    assert_eq!(edited("«a1»", width(false)), "ａ１");
    let punctuation = |to_chinese| Compose::Punctuation { to_chinese };
    assert_eq!(
        edited("版本3.14,很好.见readme.md \"引号\"!", punctuation(true)),
        "版本3.14，很好。见readme.md “引号”!"
    );
    assert_eq!(
        edited("你好，「世界」。", punctuation(false)),
        "你好,\"世界\"."
    );
    assert_eq!(
        edited("e\u{301}\r\nx", Compose::Unicode(Normal::Nfc)),
        "é\r\nx"
    );
    assert_eq!(edited("①ﬁ", Compose::Unicode(Normal::Nfkc)), "1fi");
}

#[test]
fn wrap_and_insert_cover_every_selection_and_caret() {
    let wrap = Compose::Wrap {
        before: text("「"),
        after: text("」"),
    };
    assert_eq!(edited("«a»«b» c", wrap), "「a」「b」 c");
    assert_eq!(
        edited("«»x\r\n«y»", Compose::Insert(text("1\n2"))),
        "1\r\n2x\r\n1\r\n2"
    );
}

#[test]
fn empty_patterns_and_separators_are_reported_without_a_plan() {
    let mut store = Store::new(Default::default());
    let snapshot = store.open_utf8("a", Profile::default(), true).unwrap();
    let error = |compose| {
        preview(
            snapshot.clone(),
            Scope::Document,
            Operation::Compose(compose),
            20,
            Arc::new(AtomicBool::new(false)),
        )
        .err()
    };
    let split = Compose::Split {
        separator: String::new(),
        trim: true,
    };
    assert_eq!(error(split), Some(Error::EmptySeparator));
    let extract = Compose::Extract(Extract {
        pattern: String::new(),
        template: text("$1"),
        case_sensitive: true,
    });
    assert_eq!(error(extract), Some(Error::EmptyPattern));
}

#[test]
fn case_conversion_splits_words_and_acronyms_but_keeps_lines() {
    let all = |text: &str| {
        [
            Case::Snake,
            Case::Camel,
            Case::Pascal,
            Case::Kebab,
            Case::UpperSnake,
        ]
        .map(|case| convert_case(text, case))
    };
    assert_eq!(
        all("parseHTTPRequest body"),
        [
            "parse_http_request_body",
            "parseHttpRequestBody",
            "ParseHttpRequestBody",
            "parse-http-request-body",
            "PARSE_HTTP_REQUEST_BODY",
        ]
    );
    assert_eq!(
        convert_case("  fooBar\nbaz-qux ", Case::Snake),
        "  foo_bar\nbaz_qux "
    );
    assert_eq!(
        convert_case("don't STOP 中文\n", Case::Title),
        "Don't Stop 中文\n"
    );
    assert_eq!(convert_case("straße", Case::Upper), "STRASSE");
}
