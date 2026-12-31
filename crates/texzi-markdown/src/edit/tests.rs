use super::*;

/// `|` is a caret, `‹` and `›` an ordered selection.
fn marked(text: &str) -> (String, Caret) {
    let mut source = String::new();
    let (mut anchor, mut head) = (None, None);
    for ch in text.chars() {
        match ch {
            '|' => (anchor, head) = (Some(source.len()), Some(source.len())),
            '‹' => anchor = Some(source.len()),
            '›' => head = Some(source.len()),
            _ => source.push(ch),
        }
    }
    (
        source,
        Caret {
            anchor: anchor.expect("start"),
            head: head.expect("end"),
        },
    )
}

fn show(source: &str, caret: Caret) -> String {
    let mut text = source.to_owned();
    if caret.empty() {
        text.insert(caret.head, '|');
    } else {
        let range = caret.range();
        text.insert(range.end, '›');
        text.insert(range.start, '‹');
    }
    text
}

fn run_marked(before: &str, command: Command, settings: Settings) -> String {
    let (source, caret) = marked(before);
    match run(&source, caret, command, settings) {
        Ok(Outcome::Edit(plan)) => {
            let after = plan.apply(&source);
            assert!(plan.edits.windows(2).all(|w| w[0].0.end <= w[1].0.start));
            show(&after, plan.caret)
        }
        Ok(Outcome::Select(caret)) => format!("select {}", show(&source, caret)),
        Err(Decline::NotMine) => "not mine".into(),
        Err(Decline::Refused(reason)) => format!("refused {reason}"),
    }
}

fn check(command: Command, cases: &[(&str, &str)]) {
    let failures: Vec<_> = cases
        .iter()
        .filter_map(|&(before, after)| {
            let actual = run_marked(before, command, Settings::default());
            (actual != after).then(|| format!("\n{before:?}\n  want {after:?}\n  got  {actual:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{command:?}{}", failures.concat());
}

#[test]
fn enter_beside_a_soft_break_writes_one_line_ending() {
    check(
        Command::Enter,
        &[
            // #340, both sides of the break, with the maintainer's exact bytes.
            ("A|\nB", "A\n\n|B"),
            ("A\n|B", "A\n\n|B"),
            ("甲|\n乙", "甲\n\n|乙"),
            ("A|\nB\n", "A\n\n|B\n"),
            ("1\n2\n3|\n4\n5\n6", "1\n2\n3\n\n|4\n5\n6"),
            ("**A|**\nB", "**A**\n\n|B"),
            ("**A**|\nB", "**A**\n\n|B"),
            ("A| \nB", "A \n\n|B"),
            ("A|  \nB", "A  \n\n|B"),
            ("A  |\nB", "A  \n\n|B"),
            ("A|\\\nB", "A\n\n|B"),
            ("A\\\n|B", "A\n\n|B"),
            ("**A|\nB**", "**A**\n\n**|B**"),
            // Anywhere else a paragraph break is two line endings.
            ("A|C\nB", "A\n\n|C\nB"),
            ("A\nB|", "A\nB\n\n|"),
            ("A|\n\nB", "A\n\n|\n\nB"),
            ("|A", "\n\n|A"),
            ("> A|\n> B", "> A\n>\n> |B"),
            ("> A\nla|zy", "> A\nla\n>\n> |zy"),
        ],
    );
}

#[test]
fn enter_splits_paragraphs_without_touching_other_bytes() {
    check(
        Command::Enter,
        &[
            ("A|B", "A\n\n|B"),
            ("A |B", "A \n\n|B"),
            ("A| B", "A\n\n| B"),
            ("**bo|ld** x", "**bo**\n\n**|ld** x"),
            ("__*ab|cd*__", "__*ab*__\n\n__*|cd*__"),
            ("`ab|cd`", "`ab`\n\n`|cd`"),
            // Spaces keep a backtick apart from the delimiters.
            ("x `` a`|b `` y", "x `` a` ``\n\n`` |b `` y"),
            ("` a|b `", "` a `\n\n` |b `"),
            ("**`` a|`b ``**", "**`` a ``**\n\n**`` |`b ``**"),
            ("`` |a` ``", "\n\n|`` a` ``"),
            ("``a`|b``", "not mine"),
            ("``a|`b``", "not mine"),
            ("**a |b**", "**a** \n\n**|b**"),
            ("**|a**", "\n\n|**a**"),
            ("**a|**", "**a**\n\n|"),
            ("> > be|ta\n> x", "> > be\n> >\n> > |ta\n> x"),
            (">be|ta", ">be\n>\n>|ta"),
            ("[a|b](c)", "not mine"),
            ("<u>A|B</u>", "not mine"),
            ("https://a.b/c|d", "https://a.b/c\n\n|d"),
            ("A|- B", "not mine"),
            ("# T|x", "not mine"),
            // A rule stays whole, with the new line on the caret's side.
            ("A\n\n|---\n\nB", "A\n\n\n\n|---\n\nB"),
            ("A\n\n---|\n\nB", "A\n\n---\n\n|\n\nB"),
            ("A\n* *| *\nB", "A\n* * *\n\n|\nB"),
            ("> |***\n> B", "> \n>\n> |***\n> B"),
        ],
    );
}

#[test]
fn enter_splits_items_and_keeps_every_authored_marker() {
    check(
        Command::Enter,
        &[
            ("- A|", "- A\n- |"),
            ("- A|B\n- C", "- A\n- |B\n- C"),
            ("7) A|B\n9) C", "7) A\n8) |B\n9) C"),
            ("*   a|b", "*   a\n*   |b"),
            ("- [X] a|b", "- [X] a\n- [ ] |b"),
            ("- __bo|ld__", "- __bo__\n- __|ld__"),
            (
                "- first\n  conti|nuation\n- keep",
                "- first\n  conti\n- |nuation\n- keep",
            ),
            ("- first|\n  second", "- first\n- |second"),
            ("1. 甲\n2. 乙|\n\n尾", "1. 甲\n2. 乙\n3. |\n\n尾"),
            ("> 1. a|b", "> 1. a\n> 2. |b"),
            (
                "- outer\n  - QA be|ta\n  - item",
                "- outer\n  - QA be\n  - |ta\n  - item",
            ),
            // The text below the caret goes with the new item.
            ("- A|\n  - B", "- A\n- |\n  - B"),
            ("- A|\n\n  - B", "- A\n\n- |\n  - B"),
            (
                "9. A|B\n   - X\n\n   two",
                "9. A\n10. |B\n    - X\n\n    two",
            ),
            // #319: an empty first child needs one separator line.
            ("- A\n  - |B", "- A\n\n  - \n  - |B"),
            ("- A\n\n  - |B", "- A\n\n  - \n  - |B"),
            ("* A\n  * |B\n  * C", "* A\n\n  * \n  * |B\n  * C"),
            (
                "3. Parent\n   - |B\n   - C",
                "3. Parent\n\n   - \n   - |B\n   - C",
            ),
            ("- A\n- |B", "- A\n- \n- |B"),
            // #323: tab indentation is ordinary indentation.
            ("1. A\n\t1. B\n\t2. CD|", "1. A\n\t1. B\n\t2. CD\n\t3. |"),
            (
                "1. A\n\t1. B\n\t2. |CD\n\t3. E\n2. F",
                "1. A\n\t1. B\n\t2. \n\t3. |CD\n\t3. E\n2. F",
            ),
            // An author who repeats a number keeps repeating it.
            ("1. A\n1. B|", "1. A\n1. B\n1. |"),
        ],
    );
}

#[test]
fn enter_on_an_empty_item_leaves_it_and_keeps_the_neighbors() {
    check(
        Command::Enter,
        &[
            ("+ first\n+ |\n", "+ first\n|\n"),
            ("7) first\n8) |\n", "7) first\n|\n"),
            // #312
            ("1. A\n2. |\n3. C", "1. A\n|\n3. C"),
            ("- A\n- |\n- C", "- A\n|\n- C"),
            ("- [ ] A\n- [ ] |\n- [x] C", "- [ ] A\n|\n- [x] C"),
            ("- A\n  - |", "- A\n- |"),
            ("- A\n  - B\n  - |", "- A\n  - B\n- |"),
            ("1. A\n   1. B\n   2. |\n2. C", "1. A\n   1. B\n2. |\n2. C"),
            ("> - A\n> - |", "> - A\n> |"),
        ],
    );
}

#[test]
fn backspace_before_an_item_removes_only_its_marker() {
    check(
        Command::Backspace,
        &[
            // #318: a later item must not become text of the lifted paragraph.
            ("1. A\n2. |B\n3. C", "1. A\n\n|B\n\n3. C"),
            ("3) A\n4) |B\n5) C", "3) A\n\n|B\n\n5) C"),
            ("1. A\n2. |B\n1. C", "1. A\n\n|B\n1. C"),
            ("1. A\n2. |B\n\n3. C", "1. A\n\n|B\n\n3. C"),
            ("- A\n- |B\n- C", "- A\n\n|B\n- C"),
            (
                "1. A\n2. |B\n3. C\n   - D\n4. E",
                "1. A\n\n|B\n\n3. C\n   - D\n4. E",
            ),
            (
                "3. QA be\n4. |ta\n4. item\n\nQA-tail\n",
                "3. QA be\n\n|ta\n\n4. item\n\nQA-tail\n",
            ),
            ("- |A", "|A"),
            ("- |A\n  - B", "|A\n- B"),
            // #286/#296: in the middle of a bullet sublist the level stays.
            (
                "- outer\n  - QA be\n  - |ta\n  - item\n- last",
                "- outer\n  - QA be\n\n  |ta\n  - item\n- last",
            ),
            ("- A\n  - |B", "- A\n- |B"),
            // #312
            (
                "1. 一\n2. 二\n   1. 甲\n   2. |\n   3. 丙\n3. 三",
                "1. 一\n2. 二\n   1. 甲\n|\n   3. 丙\n3. 三",
            ),
            ("1. A\n2. |\n3. C", "1. A\n|\n3. C"),
            ("- A\n  - B\n  - |", "- A\n  - B\n- |"),
        ],
    );
}

#[test]
fn delete_before_a_structure_opens_or_selects_it() {
    check(
        Command::Delete,
        &[
            // #320
            ("P|\n> A", "P|\n\nA"),
            ("P|\n\n> A", "P|\n\nA"),
            ("P|\n> A\n> B", "P|\n\nA\nB"),
            ("P|\n> A\n\nQ", "P|\n\nA\n\nQ"),
            // #321
            ("P|\n\n> - A\n> - B\n\nQ", "P|\n\n> A\n> - B\n\nQ"),
            ("P|\n\n> 1. A\n> 2. B\n\nQ", "P|\n\n> A\n>\n> 2. B\n\nQ"),
            ("P|\n> - A\n> - B\n\nQ", "P|\n> A\n> - B\n\nQ"),
            ("P|\n\n> - A\n\nQ", "P|\n\n> A\n\nQ"),
            // #318
            ("P|\n1. A\n2. B\n\nQ", "P|\n\nA\n\n2. B\n\nQ"),
            ("P|\n1. A\n1. B\n\nQ", "P|\n\nA\n1. B\n\nQ"),
            ("P|\n1. A", "P|\n\nA"),
            // #322
            (
                "P|\n1. A\n   - B\n2. C\n\nQ",
                "select P\n‹1. A\n   - B\n2. C›\n\nQ",
            ),
            ("P|\n- A\n  - B", "select P\n‹- A\n  - B›"),
        ],
    );
}

#[test]
fn indent_moves_whole_items_and_uses_the_legal_minimum() {
    check(
        Command::Indent,
        &[
            ("1. first\n2. sec|ond\n\nx", "1. first\n   1. sec|ond\n\nx"),
            ("- first\n- sec|ond", "- first\n  - sec|ond"),
            ("09)   first\n10) sec|ond", "09)   first\n      1) sec|ond"),
            ("*   first\n* sec|ond", "*   first\n    * sec|ond"),
            (
                "100000000. first\n100000001. sec|ond",
                "100000000. first\n           1. sec|ond",
            ),
            (
                "- first\n- sec|ond\n\n  continued",
                "- first\n  - sec|ond\n\n    continued",
            ),
            (
                "- first\n    + sibling\n- sec|ond",
                "- first\n    + sibling\n    + sec|ond",
            ),
            (
                "1. first\n   1) sibling\n2. sec|ond",
                "1. first\n   1) sibling\n   2) sec|ond",
            ),
            (
                "- first\n  1) child\n- sec|ond",
                "- first\n  1) child\n  - sec|ond",
            ),
            ("-\tfirst\n- sec|ond", "-\tfirst\n    - sec|ond"),
            (
                "- first\n\n  ```txt\n  opaque\n  ```\n- sec|ond",
                "- first\n\n  ```txt\n  opaque\n  ```\n  - sec|ond",
            ),
            // #256
            ("- A\n- B\n- |", "- A\n- B\n  - |"),
            ("1. 甲\n2. 乙\n3. |\n\n尾", "1. 甲\n2. 乙\n   1. |\n\n尾"),
            // #350
            ("- A\n- ‹B\n- C›\n- D", "- A\n  - ‹B\n  - C›\n- D"),
            (
                "- A\n- B1‹B2\n- C1›C2\n- D",
                "- A\n  - B1‹B2\n  - C1›C2\n- D",
            ),
            (
                "1. A\n2. ‹B\n   - x\n3. C›\n4. D",
                "1. A\n   1. ‹B\n      - x\n   2. C›\n4. D",
            ),
            (
                "- [ ] A\n- [x] ‹B\n- [ ] C›\n- D",
                "- [ ] A\n  - [x] ‹B\n  - [ ] C›\n- D",
            ),
            (
                "- ‹A\n- B›",
                "refused 所选列表项前面没有同级项，无法增加缩进；原文未变",
            ),
            ("- |A", "not mine"),
            // A nested fence keeps its content while its item moves.
            (
                "- a\n- b|\n\n  ```txt\n   x\n  ```\n",
                "- a\n  - b|\n\n    ```txt\n     x\n    ```\n",
            ),
            // #323
            ("1. A\n\t1. B\n\t2. CD|", "1. A\n\t1. B\n\t\t1. CD|"),
        ],
    );
}

#[test]
fn outdent_restores_the_level_and_the_sequence() {
    check(
        Command::Outdent,
        &[
            // #312: the literal numbers come back.
            ("1. A\n   1. B|\n3. C", "1. A\n2. B|\n3. C"),
            // #324
            ("- A\n  - B|\n  - C", "- A\n- B|\n  - C"),
            ("- A\n  - B\n  - C|", "- A\n  - B\n- C|"),
            ("- A\n  - B|", "- A\n- B|"),
            ("1. A\n   - B|\n   - C", "1. A\n2. B|\n   - C"),
            (
                "1. A\n   - B\n   - C|\n   - D",
                "1. A\n   - B\n2. C|\n   - D",
            ),
            (
                "1. A\n    - B\n    - C|\n    - D",
                "1. A\n    - B\n2. C|\n    - D",
            ),
            ("1. A\n   1. B|\n   2. C", "1. A\n2. B|\n   1. C"),
            ("9. A\n   - B|\n   - C", "9. A\n10. B|\n    - C"),
            // #350
            ("- A\n  - ‹B\n  - C›\n- D", "- A\n- ‹B\n- C›\n- D"),
            ("1. A\n   1. ‹B\n   2. C›\n4. D", "1. A\n2. ‹B\n3. C›\n4. D"),
            (
                "- ‹A\n- B›",
                "refused 所选列表项已在最外层，无法减少缩进；原文未变",
            ),
            ("- A\n  - B|\n    - x", "- A\n- B|\n  - x"),
            ("1. A\n\t1. B|\n\t\t- x\n2. C", "1. A\n2. B|\n\t- x\n2. C"),
        ],
    );
}

#[test]
fn new_nesting_follows_the_tab_width_within_the_legal_range() {
    for (width, source, expected) in [
        (1, "- A\n- |B", "- A\n  - |B"),
        (2, "- A\n- |B", "- A\n  - |B"),
        (4, "- A\n- |B", "- A\n    - |B"),
        (1, "1. A\n2. |B", "1. A\n   1. |B"),
        (2, "1. A\n2. |B", "1. A\n   1. |B"),
        (4, "1. A\n2. |B", "1. A\n    1. |B"),
        (4, "10. A\n11. |B", "10. A\n    1. |B"),
        (4, "1000. A\n1001. |B", "1000. A\n      1. |B"),
        // An existing sublist keeps its own indentation.
        (4, "- A\n  - x\n- |B", "- A\n  - x\n  - |B"),
    ] {
        let settings = Settings {
            tab_width: width,
            ..Settings::default()
        };
        assert_eq!(
            run_marked(source, Command::Indent, settings),
            expected,
            "{width}"
        );
    }
}

#[test]
fn a_selected_structure_is_removed_or_replaced_as_a_whole() {
    let cases = [
        // #322
        ("P\n‹1. A\n   - B\n2. C›\n\nQ", "P|\n\nQ", "P\n\nZ|\n\nQ"),
        ("P\n\n‹1. A\n   - B\n2. C›\n\nQ", "P|\n\nQ", "P\n\nZ|\n\nQ"),
        ("P\n‹- A\n  - B›", "P|", "P\n\nZ|"),
        ("P\n‹- A\n  - B›\n", "P|\n", "P\n\nZ|\n"),
        ("‹- A\n  - B›\n\nQ", "|Q", "Z|\n\nQ"),
        (
            "> P\n> ‹- A\n>   - B›\n>\n> Q",
            "> P|\n>\n> Q",
            "> P\n>\n> Z|\n>\n> Q",
        ),
        // Text is not an object.
        ("‹P›\n\nQ", "not mine", "not mine"),
        ("P\n1. ‹A\n   - B\n2. C›\n\nQ", "not mine", "not mine"),
    ];
    for (before, removed, typed) in cases {
        for command in [Command::Delete, Command::Backspace] {
            assert_eq!(
                run_marked(before, command, Settings::default()),
                removed,
                "{before:?}"
            );
        }
        let (source, caret) = marked(before);
        let actual = match type_over(&source, caret, "Z") {
            Ok(Outcome::Edit(plan)) => show(&plan.apply(&source), plan.caret),
            Err(Decline::NotMine) => "not mine".into(),
            other => format!("{other:?}"),
        };
        assert_eq!(actual, typed, "{before:?}");
        assert_eq!(
            covers_blocks(&source, caret.range()),
            removed != "not mine",
            "{before:?}"
        );
    }
}

#[test]
fn blank_lines_grow_and_shrink_one_shown_line_at_a_time() {
    for (before, command, after) in [
        // #256: exactly one more line.
        ("A\n|\nB", Command::Enter, "A\n\n|\nB"),
        ("A\n\n|\n\nB", Command::SoftBreak, "A\n\n\n|\n\nB"),
        ("A\n\n|\n\nB", Command::Enter, "A\n\n\n|\n\nB"),
        ("|\nA", Command::Enter, "\n|\nA"),
        ("A\n\n|", Command::Enter, "A\n\n\n|"),
        ("> A\n> |\n> B", Command::Enter, "> A\n> \n> |\n> B"),
        ("A\n\n\n|\n\nB", Command::Backspace, "A\n\n|\n\nB"),
        // The last shown line takes the separators of its Enter along.
        ("A\n\n|\n\nB", Command::Backspace, "A|\n\nB"),
        ("A\n\n|\n", Command::Backspace, "A|\n"),
        ("A\n\n|", Command::Backspace, "A|"),
        ("- A\n|\n\nB", Command::Backspace, "- A|\n\nB"),
        ("A\n|\nB", Command::Backspace, "select A|\n\nB"),
        ("A\n\n|\nB", Command::Backspace, "A|\n\nB"),
        ("|\nA", Command::Backspace, "not mine"),
        ("A\n\n|\n\nB", Command::Delete, "A\n\n|B"),
        ("A\n\n|\n\n\nB", Command::Delete, "A\n\n|\n\nB"),
        ("A\n|\nB", Command::Delete, "select A\n\n|B"),
        ("|\n\nB", Command::Delete, "|B"),
        ("|\nB", Command::Delete, "|B"),
        ("A\n|\n\nB", Command::Delete, "A\n\n|B"),
        // The authored separator of a heading keeps its spaces.
        ("甲\n==\n  \n|\n\nB", Command::Backspace, "甲|\n==\n  \nB"),
        (
            "甲\n==\n  \n|\n\n\nB",
            Command::Backspace,
            "甲|\n==\n  \n\nB",
        ),
        ("甲\n==\n  \n|", Command::Backspace, "甲|\n==\n  "),
        // An earlier version wrote two lines for each empty paragraph.
        ("A\n\n\n\n|\n\nB", Command::Backspace, "A\n\n|\n\nB"),
        ("A\n\n|\n\n\n\nB", Command::Delete, "A\n\n|\n\nB"),
        // The keys beside the empty rows take one of them away as well.
        ("A\n\n\n\n|B", Command::Backspace, "A\n\n|B"),
        ("A\n\n\n|B", Command::Backspace, "A\n\n|B"),
        ("A\n\n\n\n\n|B", Command::Backspace, "A\n\n\n\n|B"),
        ("\n\n|B", Command::Backspace, "|B"),
        ("\n\n\n|B", Command::Backspace, "\n\n|B"),
        ("A\n\n|B", Command::Backspace, "not mine"),
        ("A|\n\n\n\nB", Command::Delete, "A|\n\nB"),
        ("A|\n\n\nB", Command::Delete, "A|\n\nB"),
        ("A|\n\n\n\n\nB", Command::Delete, "A|\n\n\n\nB"),
        ("# A|\n\n\n\nB", Command::Delete, "# A|\n\nB"),
        ("A|\n\n", Command::Delete, "A|"),
        ("A|\n\n\n", Command::Delete, "A|\n"),
        ("A|\n\nB", Command::Delete, "not mine"),
    ] {
        assert_eq!(
            run_marked(before, command, Settings::default()),
            after,
            "{before:?} {command:?}"
        );
    }
}

#[test]
fn rows_a_view_already_shows_stay_until_the_caret_leaves() {
    // Three Enters at the end of A: a view shows the lines 3, 4 and 5.
    let source = "A\n\n\n\n\n\nB";
    let ordinary = |lines| blank_rows(lines, true, true);
    assert_eq!(ordinary(5), [1, 3]);
    let rows = [3, 4, 5];
    let settings = Settings {
        rows: &rows,
        ..Settings::default()
    };
    let plan = |command, at| match run(source, Caret::at(at), command, settings) {
        Ok(Outcome::Edit(plan)) => plan,
        other => panic!("{other:?}"),
    };
    let back = plan(Command::Backspace, 5);
    assert_eq!(back.apply(source), "A\n\n\n\n\nB");
    assert_eq!(back.caret, Caret::at(4));
    let kept: Vec<_> = rows
        .iter()
        .filter_map(|&row| back.line_after(row))
        .collect();
    assert_eq!(kept, [3, 4]);
    let more = plan(Command::Enter, 4);
    assert_eq!(more.caret, Caret::at(5));
    let kept: Vec<_> = rows
        .iter()
        .filter_map(|&row| more.line_after(row))
        .collect();
    assert_eq!(kept, [3, 4, 6]);
    // The number of rows without a caret, for each number of blank lines.
    let count = |above, below| -> Vec<_> {
        (1..=7)
            .map(|lines| blank_rows(lines, above, below).len())
            .collect()
    };
    assert_eq!(count(true, true), [0, 1, 1, 2, 2, 3, 3]);
    assert_eq!(count(false, true), [0, 1, 2, 2, 3, 3, 4]);
    assert_eq!(count(true, false), [0, 1, 1, 2, 2, 3, 3]);
    assert_eq!(count(false, false), [1, 1, 2, 2, 3, 3, 4]);
}

#[test]
fn text_on_a_blank_line_gets_only_the_separators_it_needs() {
    for (before, text, after) in [
        ("A\n|\nB", "x", "A\n\nx|\n\nB"),
        ("A\n\n|\n\nB", "x", "A\n\nx|\n\nB"),
        ("- A\n|\n\nB", "x", "- A\n\nx|\n\nB"),
        ("- A\n|\n- C", "x", "- A\n\nx|\n- C"),
        ("1. A\n|\n3. C", "x", "1. A\n\nx|\n\n3. C"),
        ("|", "x", "x|"),
        ("|\n\nQ", "x", "x|\n\nQ"),
        ("|\nQ", "x", "x|\n\nQ"),
        ("# H\n|\nQ", "x", "# H\nx|\n\nQ"),
        ("> A\n>|\n> B", "x", "> A\n>\n> x|\n>\n> B"),
        ("> |", "x", "> x|"),
        ("A\n\n|", "-", "A\n\n-|"),
        // Spaces alone keep the line blank, and are typed as spaces.
        ("A\n\n|\n\nB", " ", "A\n\n |\n\nB"),
        ("A\n\n     |\n\nB", "x", "A\n\n   x|\n\nB"),
        ("A\n\n  |  \n\nB", "x", "A\n\n  x|  \n\nB"),
    ] {
        let (source, caret) = marked(before);
        let actual = match type_on_blank(&source, caret.head, text) {
            Ok(Outcome::Edit(plan)) => show(&plan.apply(&source), plan.caret),
            other => format!("{other:?}"),
        };
        assert_eq!(actual, after, "{before:?}");
    }
}

fn pasted(before: &str, text: &str) -> String {
    let (source, caret) = marked(before);
    match paste(&source, caret, text) {
        Ok(Outcome::Edit(plan)) => show(&plan.apply(&source), plan.caret),
        Err(Decline::NotMine) => "not mine".into(),
        other => format!("{other:?}"),
    }
}

#[test]
fn pasted_markdown_keeps_every_byte_beside_the_caret() {
    for (before, text, after) in [
        // #326 and #245: what stands behind the caret is not selected.
        ("p| ", "**x**", "p**x**| "),
        ("p|  \n下一行", "**x**", "p**x**|  \n下一行"),
        ("p|\t", "`x`", "p`x`|\t"),
        ("- p|   \n- q", "[x](a.md)", "- p[x](a.md)|   \n- q"),
        (
            "> p|  \n> q\n\n尾  \n",
            "~~x~~",
            "> p~~x~~|  \n> q\n\n尾  \n",
        ),
        ("## p| ", "_x_.", "## p_x_.| "),
        ("- [ ] p| ", "[u](u)", "- [ ] p[u](u)| "),
        ("前文|", " `code` 后文 ", "前文 `code` 后文 |"),
        // #328: line ends are the text's own.
        ("P|\n\nQ", "aa\nbb", "Paa\nbb|\n\nQ"),
        ("P|\n\nQ", "aa\n\n\nbb", "Paa\n\n\nbb|\n\nQ"),
        ("L|R\n\nKEEP  \n", "\na\n", "L\na\n|R\n\nKEEP  \n"),
        ("L|R\n\nKEEP", "a\n\n", "La\n\n|R\n\nKEEP"),
        ("L|R\n\nKEEP", "\n\na", "L\n\na|R\n\nKEEP"),
        (
            "|\n\nKEEP __K__  \n",
            "A\tB\nC\tD",
            "A\tB\nC\tD|\n\nKEEP __K__  \n",
        ),
        ("|\n\nK", "A\n\nB", "A\n\nB|\n\nK"),
        ("A\\|", "\nB", "A\\\nB|"),
        // Later lines stay in their containers.
        ("> L|R\n> q", "a\nb\n\nc", "> La\n> b\n>\n> c|R\n> q"),
        ("1. L|R\n2. q", "a\n\nb", "1. La\n\n   b|R\n2. q"),
        ("- L|R", "a\n", "- La\n  |R"),
        // Blocks that cannot share a line with text get one of their own.
        ("L|R", "- a\n- b", "L\n\n- a\n- b|\n\nR"),
        ("L|", "# H\nx", "L\n\n# H\nx|"),
        ("L|\n\nQ", "```\nx\n```", "L\n\n```\nx\n```|\n\nQ"),
        ("|L", "- a\n- b", "- a\n- b|\n\nL"),
        // One line continues the line it lands in.
        ("L|R", "- a", "L- a|R"),
        ("L |", "# H", "L # H|"),
        ("|L", "- a", "- a|L"),
        ("## A|", "# H", "## A# H|"),
        ("L|R", "```\nx", "L\n\n```\nx|\n```\n\nR"),
        ("A\n|\nB", "x", "A\n\nx|\n\nB"),
        ("A\n\n|\n\nB", "x\ny", "A\n\nx\ny|\n\nB"),
        ("- |", "a\nb", "- a\n  b|"),
        // Selected text of one block goes, the rest stays.
        ("A‹B›C", "x\ny", "Ax\ny|C"),
        ("**A‹B›C**", "*x*", "**A*x*|C**"),
        // Code has no Markdown.
        ("```\na|b\n```", "*x*\ny", "```\na*x*\ny|b\n```"),
        ("- ```\n  a|\n  ```", "x\n\ny", "- ```\n  ax\n\n  y|\n  ```"),
        // The indentation of a fence is not part of its text.
        ("  ~~~\n|abc\n  ~~~", "\t", "  ~~~\n  \t|abc\n  ~~~"),
        ("  ~~~\n  a|\n  ~~~", "b\n  c", "  ~~~\n  ab\n    c|\n  ~~~"),
    ] {
        assert_eq!(pasted(before, text), after, "{before:?} <- {text:?}");
    }
}

#[test]
fn a_single_block_from_rendered_content_gets_a_line_of_its_own() {
    for (before, markdown, after) in [
        ("L|R", "## H", "L\n\n## H|\n\nR"),
        ("L|", "> q", "L\n\n> q|"),
        ("L|R", "- a", "L\n\n- a|\n\nR"),
        ("A\n\n|\n\nZ", "## H", "A\n\n## H|\n\nZ"),
        ("> L|", "## H", "> L\n>\n> ## H|"),
        // Code that was cut inside is still a block of its own.
        ("|", "```rs\nfn", "```rs\nfn|\n```"),
        ("A\n\n|\n\nZ", "```rs\nfn", "A\n\n```rs\nfn|\n```\n\nZ"),
        ("L|", "```rs\nfn", "L\n\n```rs\nfn|\n```"),
        ("> |", "x\n\n~~~\ny", "> x\n>\n> ~~~\n> y|\n> ~~~"),
        // Text and its marks go on in the line.
        ("L|R", "**x** y", "L**x** y|R"),
        ("- L|", "[x](u)", "- L[x](u)|"),
    ] {
        let (source, caret) = marked(before);
        let actual = match paste_blocks(&source, caret, markdown) {
            Ok(Outcome::Edit(plan)) => show(&plan.apply(&source), plan.caret),
            other => format!("{other:?}"),
        };
        assert_eq!(actual, after, "{before:?} {markdown:?}");
    }
}

#[test]
fn a_bar_pasted_into_a_cell_is_text_and_a_pasted_table_keeps_its_bars() {
    for (before, text, after) in [
        // #234: the other cells keep their spelling.
        (
            "|H|K|\n|---|---|\n|A\\|a¦|B|",
            "`A|B`",
            "|H|K|\n|---|---|\n|A\\|a`A\\|B`¦|B|",
        ),
        (
            "| H |\n|---|\n| A¦ |",
            "x\\|y|",
            "| H |\n|---|\n| Ax\\|y\\|¦ |",
        ),
        ("| H |\n|---|\n| A¦ |", "x\n", "| H |\n|---|\n| Ax¦ |"),
        ("| H |\n|---|\n| A¦ |", "x\ny", ""),
        ("| H |\n|-¦--|\n| A |", "x", ""),
        (
            "¦\n\nK",
            "| a |\n|---|\n| b |\n",
            "| a |\n|---|\n| b |\n¦\n\nK",
        ),
        ("L¦R", "| a |\n|---|", "L\n\n| a |\n|---|¦\n\nR"),
    ] {
        let at = before.find('¦').unwrap();
        let source = before.replace('¦', "");
        let actual = match paste(&source, Caret::at(at), text) {
            Ok(Outcome::Edit(plan)) => {
                let mut text = plan.apply(&source);
                text.insert(plan.caret.head, '¦');
                text
            }
            _ => String::new(),
        };
        assert_eq!(actual, after, "{before:?} <- {text:?}");
    }
}

#[test]
fn pasted_items_join_the_list_at_the_caret() {
    for (before, text, after) in [
        // #312: a copied list goes behind the last item of its source.
        (
            "1. A\n2. B\n   1. x\n   2. \n   3. z\n3. C|",
            "1. A\n2. B\n   1. x\n   2. \n   3. z\n3. C",
            "1. A\n2. B\n   1. x\n   2. \n   3. z\n3. C\n4. A\n5. B\n   1. x\n   2. \n   3. z\n6. C|",
        ),
        ("- A|\n  - B\n- C", "- x\n- y", "- A\n  - B\n- x\n- y|\n- C"),
        ("- A|", "1. x\n2. y\n   - z", "- A\n- x\n- y\n  - z|"),
        ("9. A|", "- x\n  - y", "9. A\n10. x\n    - y|"),
        ("- |", "- x\n- y", "- x\n- y|"),
        ("- |\n- C", "* x\n  * y\n* z", "- x\n  * y\n- z|\n- C"),
        ("- A\n- |BC", "- x", "- A\n- x|\n- BC"),
        ("- AB|CD\n  - E", "- x\n- y", "- AB\n- x\n- y|\n- CD\n  - E"),
        ("- [x] A|", "- x", "- [x] A\n- x|"),
        ("- A|", "- [ ] x", "- A\n- [ ] x|"),
        ("> - A|\n>\n> q", "- x\n  y", "> - A\n> - x\n>   y|\n>\n> q"),
        ("|", "1. A\n2. \n3. C", "1. A\n2. \n3. C|"),
    ] {
        assert_eq!(pasted(before, text), after, "{before:?} <- {text:?}");
    }
}

#[test]
fn erased_text_leaves_the_rest_as_it_is_spelled() {
    for (before, after) in [
        ("前\n\n‹AB›\nCD\n\n尾", "前\n\n|\nCD\n\n尾"),
        ("  ‹AB›  \n\n\n尾\n", "  |  \n\n\n尾\n"),
        ("- ‹AB›\n- C", "- |\n- C"),
        ("- X\n  - ‹AB›", "- X\n  - |"),
        ("A‹B\nC›D", "A|D"),
        ("## ‹A›B", "## |B"),
        ("```\na‹b\nc›d\n```", "```\na|d\n```"),
        // The rest would become part of the text above.
        ("A\n‹# B›x", "Err(NotMine)"),
    ] {
        let (source, caret) = marked(before);
        let actual = match erase(&source, caret.range()) {
            Ok(Outcome::Edit(plan)) => show(&plan.apply(&source), plan.caret),
            other => format!("{other:?}"),
        };
        assert_eq!(actual, after, "{before:?}");
    }
}

/// A selection in text that may have bars of its own.
fn between(text: &str) -> (String, Range<usize>) {
    let start = text.find('‹').expect("start");
    let source = text.replacen('‹', "", 1);
    let end = source.find('›').expect("end");
    (source.replacen('›', "", 1), start..end)
}

#[test]
fn a_copied_selection_keeps_the_markers_of_its_items_and_drops_shared_prefixes() {
    for (before, after) in [
        // #312: all of a tight list, byte for byte.
        (
            "1. ‹A\n2. B\n   1. x\n   2. \n3. C›\n\nQ",
            "1. A\n2. B\n   1. x\n   2. \n3. C",
        ),
        ("- A‹B\n- C›D", "- B\n- C"),
        ("- [ ] ‹A\n- [x] B›", "- [ ] A\n- [x] B"),
        ("- X\n  - ‹A\n  - B›\n- Y", "- A\n- B"),
        ("> ‹A\n>\n> B›", "A\n\nB"),
        ("> - ‹A\n> - B›", "- A\n- B"),
        ("‹A\n\n- B›", "A\n\n- B"),
        ("- A\n\n  ‹B\n- C›", "B\n- C"),
        ("- ‹A\n\n  B›", "A\n\nB"),
        // One paragraph of a container.
        ("- A‹B\n  C›D", "B\nC"),
        ("> ‹A\n> B›", "A\nB"),
        // A quote that the selection leaves comes along on every line.
        ("> ‹A\n\nB›", "> A\n\nB"),
        ("> A‹B\n> C\n\nD›", "> B\n> C\n\nD"),
        ("> A\n>\n> ‹B\n> C\n\nD›", "> B\n> C\n\nD"),
        (">> ‹A\n>\n> B›", "> A\n\nB"),
        ("> A\n> ‹\n> B\n\nC›", "> \n> B\n\nC"),
        ("> - ‹A\n> - B\n\nC›", "> - A\n> - B\n\nC"),
        ("- > ‹A\n  > B\n\nC›", "- > A\n  > B\n\nC"),
        // An item does if the selection begins in its first block.
        ("- ‹A\n  b\n\nC›", "- A\n  b\n\nC"),
        ("- A\n  ‹b\n- C›", "- b\n- C"),
        ("10. A\n\n    ‹B\n\n    b\n\nC›", "B\n\nb\n\nC"),
        ("> - A\n>\n>   ‹B\n>   b\n\nC›", "> B\n> b\n\nC"),
        // The marker of a heading and the fence of code open those blocks.
        ("# A‹B\n\nC›", "# B\n\nC"),
        ("> ## ‹A ##\n>\n> B›", "## A ##\n\nB"),
        ("‹A\n===\n\nB›", "A\n===\n\nB"),
        ("```rs\na\n‹b\n```\n\nC›", "```rs\nb\n```\n\nC"),
        ("- ~~~\n  ‹a\n  ~~~\n\nC›", "- ~~~\n  a\n  ~~~\n\nC"),
        ("> ```\n> ‹a\n> ```\n>\n> C›", "```\na\n```\n\nC"),
        ("‹```\na\n```\n\nC›", "```\na\n```\n\nC"),
        ("| ‹a | b |\n|---|---|\n\nC›", "| a | b |\n|---|---|\n\nC"),
        // Nothing to do.
        ("A‹B\nC›D", "B\nC"),
        ("- A‹BC›D", "BC"),
        ("# A‹B›", "B"),
        ("| a | ‹b› |\n|---|---|", "b"),
        ("‹# A\n\nB›", "# A\n\nB"),
        ("A ‹ › b", " "),
        ("A ‹**b**› c", "**b**"),
        // What is shown as source is copied as source.
        ("‹| a | b |\n|---|---|›\n| c | d |", "| a | b |\n|---|---|"),
        ("| a | b |\n|---|---|\n‹| c | d |›", "| c | d |"),
        ("<div>\n‹<b>x</b>›\n</div>", "<b>x</b>"),
    ] {
        let (source, range) = between(before);
        let clip = clip(&source, range.clone()).unwrap_or_else(|| panic!("{before:?}"));
        assert_eq!(clip.apply(&source[range]), after, "{before:?}");
    }
    // Code is no Markdown without its fence, and rows need their header.
    for unfit in [
        "```\n‹a\n  b›\n```",
        "- ```\n  a‹b›\n  ```",
        "    ‹a\n\nB›",
        "```r‹s\na\n```\n\nB›",
        "| a | b |\n|---|---|\n| ‹c | d |\n\nE›",
        // Text that would be a list, a heading or code at the start of a line.
        "A ‹- b›",
        "A\n‹2. b›",
        "A ‹# b\n\nC›",
        "> A ‹> b›",
        "A ‹-› b",
        "A ‹---› b",
        "Since ‹1986. b›",
    ] {
        let (source, range) = between(unfit);
        assert_eq!(clip(&source, range), None, "{unfit:?}");
    }
}

#[test]
fn a_heading_is_copied_as_one_and_lands_in_text_as_text() {
    for (before, whole, text) in [
        ("# |A", "# A", "A"),
        ("P\n\n##  __A|__ b ##\n\nQ", "##  __A__ b ##", "__A__ b"),
        ("> - x\n>\n> ### |A\n>\n> y", "### A", "A"),
        ("> A|\n> b\n> ===", "A\nb\n===", "A\nb"),
    ] {
        let (source, caret) = marked(before);
        let heading = heading_at(&source, caret.head).unwrap();
        assert_eq!(heading, whole);
        assert_eq!(heading_text(&heading), Some(text));
    }
    assert_eq!(heading_at("A\n\n# B", 0), None);
    for other in ["A", "# A\n\nB", "- # A", "####### A", "#"] {
        assert_eq!(heading_text(other), None, "{other:?}");
    }
    for (line, alone) in [
        ("A\n\n‹›\n\nB", true),
        ("> ‹›", true),
        ("‹A\nB›", true),
        ("‹A›B", false),
        ("- ‹›", false),
        ("| ‹› |", false),
    ] {
        let (source, range) = between(line);
        assert_eq!(has_line_alone(&source, range), alone, "{line:?}");
    }
}

fn verbatim_marked(before: &str, command: Command) -> String {
    let (source, caret) = marked(before);
    let doc = tree::Document::parse(&source, tree::Dialect::Editor).unwrap();
    let Some(tree::Spot::Leaf(leaf)) = doc.spot(caret.range().start) else {
        panic!("no leaf in {before:?}");
    };
    match run_verbatim(&source, &doc.region(leaf), caret, command) {
        Ok(Outcome::Edit(plan)) => show(&plan.apply(&source), plan.caret),
        Ok(Outcome::Select(caret)) => format!("select {}", show(&source, caret)),
        Err(_) => "not mine".into(),
    }
}

#[test]
fn keys_in_code_write_what_they_say_and_keep_the_containers() {
    for (command, before, after) in [
        (Command::Enter, "```\na|b\n```", "```\na\n|b\n```"),
        (Command::Enter, "```\n    a|\n```", "```\n    a\n    |\n```"),
        (Command::Enter, "```rs|\n```", "```rs\n|\n```"),
        (Command::Enter, "```\na‹bc›d\n```", "```\na\n|d\n```"),
        (Command::SoftBreak, "```\na|b\n```", "```\na\n|b\n```"),
        (
            Command::Enter,
            "- ```\n  a|\n  ```",
            "- ```\n  a\n  |\n  ```",
        ),
        (
            Command::Enter,
            "> - ```\n>   a|\n>   ```",
            "> - ```\n>   a\n>   |\n>   ```",
        ),
        // Behind the closing fence the text around the block goes on.
        (Command::Enter, "```\na\n```|\n\nB", "```\na\n```\n|\n\nB"),
        (Command::Enter, "  ```\n  a\n  ```|", "  ```\n  a\n  ```\n|"),
        (Command::Enter, "    a|\n\nB", "    a\n    |\n\nB"),
        (
            Command::Enter,
            "<div>\n  a|\n</div>",
            "<div>\n  a\n  |\n</div>",
        ),
        (Command::Indent, "```\na|b\n```", "```\na    |b\n```"),
        (Command::Indent, "```\n\ta|\n```", "```\n\ta\t|\n```"),
        (
            Command::Indent,
            "```\n‹a\n\nb›\n```",
            "```\n‹    a\n\n    b›\n```",
        ),
        (
            Command::Indent,
            "```\na‹b\n›c\n```",
            "```\n    a‹b\n›c\n```",
        ),
        (Command::Indent, "```|\na\n```", "select ```|\na\n```"),
        (Command::Outdent, "```\n      a|\n```", "```\n  a|\n```"),
        (Command::Outdent, "```\n\ta|\n  b\n```", "```\na|\n  b\n```"),
        (
            Command::Outdent,
            "- ```\n    ‹a\n   b›\n  ```",
            "- ```\n  ‹a\n  b›\n  ```",
        ),
        (Command::Outdent, "```\na|\n```", "select ```\na|\n```"),
        // Its start and end only touch the empty rows beside the block.
        (Command::Backspace, "A\n\n\n\n|```\n```", "A\n\n|```\n```"),
        (
            Command::Backspace,
            "A\n\n|```\nx\n```",
            "select A|\n\n```\nx\n```",
        ),
        (Command::Backspace, "|```\nx\n```", "select |```\nx\n```"),
        (Command::Backspace, "```\nx|\n```", "not mine"),
        (
            Command::Delete,
            "```\nx\n```|\n\nB",
            "select ```\nx\n```|\n\nB",
        ),
        (
            Command::Delete,
            "```\nx\n```|\n\n\n\nB",
            "```\nx\n```|\n\nB",
        ),
        // An untouched pair goes together.
        (Command::Backspace, "A\n\n```|\n```\n\nB", "A\n\n``|\n\nB"),
        (Command::Backspace, "- ~~~|\n  ~~~", "- ~~|"),
        (Command::Backspace, "```rs|\n```", "not mine"),
    ] {
        assert_eq!(
            verbatim_marked(before, command),
            after,
            "{before:?} {command:?}"
        );
    }
}

#[test]
fn an_opened_block_is_closed_at_once() {
    for (before, text, after) in [
        ("A\n\n``|\n\nB\n", "`", "A\n\n```|\n```\n\nB\n"),
        ("``|\nB", "`", "```|\n```\nB"),
        ("- ``|\n- B", "`", "- ```|\n  ```\n- B"),
        ("> ~~|\n\nB", "~", "> ~~~|\n> ~~~\n\nB"),
        ("  ``|", "`", "  ```|\n```"),
        ("A\n\n<!-|\n\nB", "-", "A\n\n<!--| -->\n\nB"),
        ("$|\n\nB", "$", "$$|\n$$\n\nB"),
        ("A ``|", "`", ""),
        ("```|", "`", ""),
        ("    ``|", "`", ""),
        ("```\n``|\n```", "`", ""),
        ("A $|", "$", ""),
        ("``|", "x", ""),
    ] {
        let (source, caret) = marked(before);
        let result = match open_block(&source, caret.head, text) {
            Ok(Outcome::Edit(plan)) => show(&plan.apply(&source), plan.caret),
            _ => String::new(),
        };
        assert_eq!(result, after, "{before:?} + {text:?}");
    }
}

#[test]
fn the_content_of_a_code_block_is_between_its_fences() {
    for (text, inside) in [
        ("```rs\na\nb\n```", "a\nb"),
        ("```\n```", ""),
        ("```\na", "a"),
        ("```", ""),
        ("~~~~\n~~~\n~~~~", "~~~"),
        ("```\na\n``` x", "a\n``` x"),
        ("    a\n    b", "    a\n    b"),
        ("    ```\n    b", "    ```\n    b"),
    ] {
        let mut lines = Vec::new();
        let mut at = 0;
        for line in text.split('\n') {
            lines.push(at..at + line.len());
            at += line.len() + 1;
        }
        assert_eq!(&text[inside_fences(text, &lines)], inside, "{text:?}");
    }
}

#[test]
fn the_line_that_an_item_left_behind_goes_with_the_next_key() {
    check(
        Command::Backspace,
        &[
            ("- A\n|\n- C", "- A|\n- C"),
            (
                "1. A\n   1. B\n|\n   3. C\n2. D",
                "1. A\n   1. B|\n   3. C\n2. D",
            ),
            ("> - A\n> |\n> - C", "> - A|\n> - C"),
            // Text needs its separator, in an item as well.
            ("- A\n\n  B\n|\n  C", "select - A\n\n  B|\n\n  C"),
            ("A\n|\nB", "select A|\n\nB"),
            ("# H\n|\nB", "select # H|\n\nB"),
            ("- A\n|\nB", "select - A|\n\nB"),
        ],
    );
    check(
        Command::Delete,
        &[("- A\n|\n- C", "- A\n- |C"), ("A\n|\nB", "select A\n\n|B")],
    );
}
