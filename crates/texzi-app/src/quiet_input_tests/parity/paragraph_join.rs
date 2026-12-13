use super::super::run_case;
use serde_json::json;

#[test]
fn joining_paragraphs_changes_only_their_separator() {
    for left in [
        "左 __保留__ here",
        "左 &amp; __保留__ here",
        r"左 \*literal\* here",
        "同名 [正文][别名] here",
    ] {
        let tail = "\n\n[别名]: <路径.md> '原题'\n\n同名 __保留__ here";
        let source = format!("前段\n\n{left}\n\n右段{tail}");
        let seam = source.find("\n\n右段").unwrap();
        let expected = source.replacen("\n\n右段", "右段", 1);
        for (key, caret) in [("backspace", seam + 2), ("delete", seam)] {
            let case = json!({
                "id":"P85-paragraph-join", "source":source, "bom":true, "caretByte":caret,
                "steps":[{"key":key,"ownUndo":true,"save":true}], "requiresEdit":true,
                "untouchedSuffix":tail, "final":expected,
            });
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn joining_mixed_eol_paragraphs_preserves_every_other_disk_byte() {
    let original =
        "\u{feff}before\r\n\r\nA &amp; __keep__ here\n\r\nB\r\n\r\n<custom>邻</custom>\r";
    let expected = original.replacen("here\n\r\nB", "hereB", 1);
    let source = original
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let case = json!({
        "id":"P85-paragraph-join-mixed","source":source,"originalDisk":original,"finalDisk":expected,
        "caretByte":source.find("\n\nB").unwrap()+2,
        "steps":[{"key":"backspace","ownUndo":true,"save":true}],"requiresEdit":true
    });
    run_case(&case, "mixed");
}

#[test]
fn joining_equal_emphasis_keeps_the_authors_outer_delimiters() {
    let source = "Left __ab__\n\n__cd__ right\n\nTail &amp; neighbor";
    for (key, caret) in [
        ("backspace", source.find("cd").unwrap()),
        ("delete", source.find("ab").unwrap() + 2),
    ] {
        let case = json!({
            "id": "P85-paragraph-join-equal-strong", "source": source, "bom": true, "caretByte": caret,
            "steps": [{"key": key, "save": true, "ownUndo": true}], "requiresEdit": true,
            "final": "Left __abcd__ right\n\nTail &amp; neighbor",
        });
        for eol in ["\n", "\r\n"] {
            run_case(&case, eol);
        }
    }
}

fn join_heading_code(key: &str) {
    let source = "# 标 __保留__ `甲` ###\n\n`乙` 正 &amp;\n\n邻 __未变__";
    let joined = "# 标 __保留__ `甲乙` 正 &amp; ###\n\n邻 __未变__";
    let caret = if key == "delete" {
        source.find('甲').unwrap() + '甲'.len_utf8()
    } else {
        source.find('乙').unwrap()
    };
    for eol in ["\n", "\r\n", "mixed"] {
        let disk = |text: &str| {
            let body = if eol == "mixed" {
                text.replace("\n\n邻", "\n\r\n邻")
                    .replace("###\n\n", "###\r\n\n")
            } else {
                text.replace('\n', eol)
            };
            format!("\u{feff}{body}")
        };
        let original = disk(source);
        let expected = disk(joined);
        let case = json!({
            "id":"P85-heading-code-join", "source":source, "originalDisk":original,
            "caretByte":caret, "exactKeySequence":true, "requiresEdit":true,
            "steps":[{"key":key,"ownUndo":true,"save":true}],
            "stageDisks":{"step-1-save":expected,"save-final":expected,"undo-0":original,"redo-1":expected},
            "finalDisk":expected,"untouchedSuffix":"\n\n邻 __未变__",
        });
        run_case(&case, eol);
    }
}

#[test]
fn backspace_joins_heading_code_before_closing_hashes() {
    join_heading_code("backspace");
}

#[test]
fn delete_joins_heading_code_before_closing_hashes() {
    join_heading_code("delete");
}

fn join_code_paragraphs(key: &str, eol: &str) {
    for (left, right, joined) in [
        ("`a`", "`b`", "`ab`"),
        ("``a`x``", "``b`y``", "``a`xb`y``"),
        ("`a`", "``b`c``", "``ab`c``"),
        ("``a`b``", "`c`", "``a`bc``"),
        ("` a `", "` b `", "` ab `"),
        ("`` a` ``", "`` `b ``", "``` a``b ```"),
        ("` a`", "`b `", "`  ab  `"),
        ("`a\nb`", "`c`", "`a\nbc`"),
        ("` a\nb `", "` c `", "` a\nbc `"),
        ("`a`", "`b\nc`", "`ab\nc`"),
    ] {
        let prefix = "__keep__ left ";
        let suffix = " right __end__\n\nTail &amp;";
        let source = format!("{prefix}{left}\n\n{right}{suffix}");
        let margin = |span: &str| {
            let width = span.bytes().take_while(|&c| c == b'`').count();
            let body = &span[width..span.len() - width];
            width + usize::from(body.starts_with(' ') && body.ends_with(' '))
        };
        let seam = prefix.len() + left.len();
        let caret = if key == "delete" {
            seam - margin(left)
        } else {
            seam + 2 + margin(right)
        };
        let disk = |text: &str| format!("\u{feff}{}", text.replace('\n', eol));
        let original = disk(&source);
        let expected = disk(&format!("{prefix}{joined}{suffix}"));
        let case = json!({
            "id":"P85-join-paragraph-code","source":source,"originalDisk":original,"caretByte":caret,
            "steps":[{"key":key,"ownUndo":true,"save":true}],"requiresEdit":true,
            "stageDisks":{"step-1-save":expected,"save-final":expected,"undo-0":original,"redo-1":expected},
            "finalDisk":expected,"untouchedSuffix":suffix,
        });
        run_case(&case, eol);
    }
}

#[test]
fn delete_joins_paragraph_code_without_rewriting_neighbor_marks() {
    for eol in ["\n", "\r\n"] {
        join_code_paragraphs("delete", eol);
    }
}

#[test]
fn backspace_joins_paragraph_code_without_rewriting_neighbor_marks() {
    for eol in ["\r\n", "\n"] {
        join_code_paragraphs("backspace", eol);
    }
}

#[test]
fn joining_code_and_plain_text_keeps_the_complete_code_fence() {
    let source = "__keep__ left `a`\n\nb right __end__\n\nTail &amp;";
    let case = json!({
        "id":"P85-join-code-plain","source":source,"bom":true,"caretByte":source.find("a`").unwrap()+1,
        "steps":[{"key":"delete","ownUndo":true,"save":true}],"requiresEdit":true,
        "final":"__keep__ left `a`b right __end__\n\nTail &amp;",
    });
    run_case(&case, "\r\n");
}

fn join_setext_code(key: &str, caret: usize) {
    let source = "标 __保留__ `甲`\n=====\n\n`乙` 正 &amp;\n\n邻 __未变__";
    let joined = "标 __保留__ `甲乙` 正 &amp;\n=====\n\n邻 __未变__";
    let disk = |text: &str| format!("\u{feff}{}", text.replace("\n=====", "\r\n====="));
    let original = disk(source);
    let expected = disk(joined);
    assert_eq!((original.len(), expected.len()), (63, 59));
    let case = json!({
        "id":"P85-setext-code-join", "source":source, "originalDisk":original,
        "caretByte":caret, "exactKeySequence":true, "requiresEdit":true,
        "steps":[{"key":key,"ownUndo":true,"save":true}],
        "stageDisks":{"step-1-save":expected,"save-final":expected,"undo-0":original,"redo-1":expected},
        "finalDisk":expected,"untouchedSuffix":"\n\n邻 __未变__",
    });
    run_case(&case, "mixed");
}

#[test]
fn backspace_joins_setext_code_without_changing_the_underline_eol() {
    join_setext_code("backspace", 29);
}

#[test]
fn delete_joins_setext_code_without_changing_the_underline_eol() {
    join_setext_code("delete", 19);
}

fn join_setext_soft_line(key: &str, caret: usize) {
    let original = "`a`\n=\n\n`b`\n&amp;";
    let expected = "`ab`\n&amp;\n=";
    assert_eq!((original.len(), expected.len()), (16, 12));
    let case = json!({
        "id":"P85-setext-soft-join", "source":original, "originalDisk":original,
        "caretByte":caret, "exactKeySequence":true, "requiresEdit":true,
        "steps":[{"key":key,"ownUndo":true,"save":true}],
        "stageDisks":{"step-1-save":expected,"save-final":expected,"undo-0":original,"redo-1":expected},
        "finalDisk":expected,
    });
    run_case(&case, "\n");
}

#[test]
fn backspace_joins_setext_code_with_a_soft_line() {
    join_setext_soft_line("backspace", 8);
}

#[test]
fn delete_joins_setext_code_with_a_soft_line() {
    join_setext_soft_line("delete", 2);
}

#[test]
fn setext_join_keeps_the_right_soft_lines_minority_crlf() {
    let source = "`a`\n=\n\n`b`\n&amp;";
    let original = "`a`\n=\n\n`b`\r\n&amp;";
    let expected = "`ab`\r\n&amp;\n=";
    assert_eq!((original.len(), expected.len()), (17, 13));
    for (key, caret) in [("delete", 2), ("backspace", 8)] {
        let case = json!({
            "id":"P85-setext-mixed-soft-join", "source":source, "originalDisk":original,
            "caretByte":caret, "exactKeySequence":true, "requiresEdit":true,
            "steps":[{"key":key,"ownUndo":true,"save":true}],
            "stageDisks":{"step-1-save":expected,"save-final":expected,"undo-0":original,"redo-1":expected},
            "finalDisk":expected,
        });
        run_case(&case, "mixed");
    }
}

#[test]
fn setext_join_keeps_both_minority_breaks_and_the_neighbor() {
    let source = "`a`\n=\n\n`b`\n&amp;\n\nN";
    let original = "`a`\r\n=\n\n`b`\r\n&amp;\n\nN";
    let expected = "`ab`\r\n&amp;\r\n=\n\nN";
    for (key, caret) in [("delete", 2), ("backspace", 8)] {
        let case = json!({
            "id":"P85-setext-two-minority-breaks", "source":source, "originalDisk":original,
            "caretByte":caret, "exactKeySequence":true, "requiresEdit":true,
            "steps":[{"key":key,"ownUndo":true,"save":true}],
            "stageDisks":{"step-1-save":expected,"save-final":expected,"undo-0":original,"redo-1":expected},
            "finalDisk":expected,"untouchedSuffix":"\n\nN",
        });
        run_case(&case, "mixed");
    }
}

fn setext_space_case(key: &str, caret: usize, trailing: &str) {
    let source = format!("`a`{trailing}\n=\n\n`b`\n&amp;\n");
    let original = format!("`a`{trailing}\r\n=\n\n`b`\r\n&amp;\n");
    let expected = format!("`ab`\r\n&amp;{trailing}\r\n=\n");
    let case = json!({
        "id":"P85-setext-space", "source":source, "originalDisk":original,
        "caretByte":caret, "exactKeySequence":true, "requiresEdit":true,
        "steps":[{"key":key,"ownUndo":true,"save":true}],
        "stageDisks":{"step-1-save":expected,"save-final":expected,"undo-0":original,"redo-1":expected},
        "finalDisk":expected,"untouchedSuffix":"=\n",
    });
    run_case(&case, "mixed");
}

#[test]
fn delete_keeps_setext_trailing_space_and_both_crlfs() {
    setext_space_case("delete", 2, " ");
}

#[test]
fn backspace_keeps_setext_trailing_space_and_both_crlfs() {
    setext_space_case("backspace", 9, " ");
}

#[test]
fn delete_keeps_setext_double_space_and_both_crlfs() {
    setext_space_case("delete", 2, "  ");
}

#[test]
fn backspace_keeps_setext_double_space_and_both_crlfs() {
    setext_space_case("backspace", 10, "  ");
}

#[test]
fn delete_keeps_setext_tab_and_both_crlfs() {
    setext_space_case("delete", 2, "\t");
}

#[test]
fn backspace_keeps_setext_tab_and_both_crlfs() {
    setext_space_case("backspace", 9, "\t");
}

fn delete_complete_blocks(body: &str, reverse: bool) {
    let tail = "Tail __keep__\n";
    let source = format!("## Heading ##\n\nBody {body}\n\n{tail}");
    assert_eq!(source.len(), 41);
    assert_eq!(&source[27..], tail);
    let case = json!({
        "id":"P85-complete-blocks", "source":source, "caretByte":3, "endByte":27,
        "reverseSelection":reverse, "exactKeySequence":true, "requiresEdit":true,
        "steps":[{"key":"delete","ownUndo":true,"raw":tail,"selection":[1,1]}],
        "untouchedSuffix":tail, "final":tail,
    });
    run_case(&case, "\n");
}

#[test]
fn delete_two_complete_blocks_forward() {
    delete_complete_blocks("&amp;", false);
}

#[test]
fn delete_two_complete_blocks_backward() {
    delete_complete_blocks("&amp;", true);
}

#[test]
fn delete_two_complete_plain_blocks() {
    delete_complete_blocks("plain", false);
}

#[test]
fn delete_two_complete_blocks_keeps_the_next_lines_indent() {
    let tail = "  Tail __keep__\n";
    let case = json!({
        "id":"P85-complete-blocks-indent", "source":format!("## Heading ##\n\nBody &amp;\n\n{tail}"),
        "caretByte":3, "endByte":29, "exactKeySequence":true, "requiresEdit":true,
        "steps":[{"key":"delete","ownUndo":true,"raw":tail,"selection":[1,1]}],
        "untouchedSuffix":tail, "final":tail,
    });
    run_case(&case, "\n");
}
