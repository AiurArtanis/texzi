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
    pasted_as(paste, before, text)
}

fn pasted_as(paste: fn(&str, Caret, &str) -> Reply, before: &str, text: &str) -> String {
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

/// One line goes on in the line it lands in. A fence needs no other one there,
/// and a table no row.
#[test]
fn a_line_with_signs_of_a_block_is_text_beside_text() {
    for (before, text, after) in [
        ("A|B", "```", "A```|B"),
        ("- a|b\n- c", "~~~js", "- a~~~js|b\n- c"),
        ("P|\nQ", "```", "P```|\nQ"),
        ("A|B", "# x", "A# x|B"),
        ("A|B", "---", "A---|B"),
        ("A|B", "- x", "A- x|B"),
        // Several lines are blocks, and a fence is closed in front of the text.
        ("A|B", "```\nx", "A\n\n```\nx|\n```\n\nB"),
    ] {
        assert_eq!(pasted(before, text), after, "{before:?} <- {text:?}");
    }
}

/// N02. What is pasted as characters makes paragraphs and nothing else. If that
/// is not so, this is not the way to write them.
#[test]
fn letters_are_only_taken_where_they_are_text() {
    for (before, text, after) in [
        ("A|B", "- a\n\n\\- b", "A- a\n\n\\- b|B"),
        ("A|\n", "```\n\nx", "A```\n\nx|\n"),
        ("A|B\n", "\n\nx\n\n", "A\n\nx\n\n|B\n"),
        ("> A|\n\nQ", "\n\n\n\nx", "> A\n>\n>\n>\n> x|\n\nQ"),
        ("- |\n- b", "x\n\n  \n\ny", "- x\n\n  \n\n  y|\n- b"),
        ("# A|B", "x\n\ny", "# Ax\n\ny|B"),
        ("P\n\n|\n\nQ", "x\n\n\n\ny", "P\n\nx\n\n\n\ny|\n\nQ"),
        ("```\na|\n```", "- x\n- y", "```\na- x\n- y|\n```"),
        // These would be a heading, a list, a rule and code.
        ("A\n|B", "# x", "not mine"),
        ("1|", ". x", "not mine"),
        ("- |", "- x", "not mine"),
        ("P\n\n|\n\nQ", "x\n\n---", "not mine"),
        ("P\n\n|\n\nQ", "    x", "not mine"),
        ("A|\n", "x\n\n```\n\ny", "not mine"),
        ("甲\n|乙", "===\n\n", "not mine"),
        // A blank makes a marker of what is in front of it, and code of a line.
        ("-|foo", " x", "not mine"),
        ("-|foo", "&#32;x", "-&#32;x|foo"),
        ("1.|foo", " ", "not mine"),
        ("#|foo", " ", "not mine"),
        ("- [|] a", " ", "not mine"),
        ("|-foo", "\t", "not mine"),
        ("- |a\n\n  b", " ", "not mine"),
        ("- a\n- |", " ", "- a\n-  |"),
        ("- a\n-|", "  ", "- a\n-   |"),
        // A rule and the line below a heading are text beside other characters.
        ("P\n\n-|--", "x", "P\n\n-x|--"),
        ("-|--", " x", "not mine"),
        ("|---", " ", " |---"),
        ("> A\n> =|==", "x", "> A\n> =x|=="),
        ("A\n-|--", " ", "not mine"),
    ] {
        let actual = pasted_as(paste_letters, before, text);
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
    match run_verbatim(
        &source,
        &doc.region(leaf),
        caret,
        command,
        Settings::default(),
    ) {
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

#[test]
fn a_soft_break_is_one_line_break_everywhere_in_a_text() {
    check(
        Command::SoftBreak,
        &[
            ("A|B", "A\n|B"),
            ("A|\n\nEnd", "A\n|\n\nEnd"),
            ("A |\n\nEnd", "A \n|\n\nEnd"),
            ("A| \n\nEnd", "A \n|\n\nEnd"),
            ("**A|**", "**A**\n|"),
            ("A|\nB", "A\n|\nB"),
            ("A\n|B", "A\n\n|B"),
            ("Top\n\n|A", "Top\n\n\n|A"),
            ("- A|\n- B", "- A\n  |\n- B"),
            ("1. A|\n   - B", "1. A\n   |\n   - B"),
            ("- [ ] A|", "- [ ] A\n  |"),
            ("> A|\n\nEnd", "> A\n> |\n\nEnd"),
            ("> |A", ">\n> |A"),
            ("- A\n\n  > B|", "- A\n\n  > B\n  > |"),
            ("## A|\n\nB", "## A\n|\n\nB"),
            ("## |A", "\n## |A"),
            ("---|\n\nB", "---\n|\n\nB"),
            ("A‹B›C", "A\n|C"),
            ("A **‹B›** C", "not mine"),
            ("A ‹**B**› C", "A \n| C"),
            ("- A‹b\n\nc›D", "- A\n  |D"),
            // A marker cannot stay behind alone, and a heading is one line.
            ("- |A\n- B", "not mine"),
            ("## A|B", "not mine"),
            ("A|\n===", "not mine"),
        ],
    );
    let open = |before: &str, command| {
        let settings = Settings {
            open_line: true,
            ..Settings::default()
        };
        run_marked(before, command, settings)
    };
    for (before, undone, enter) in [
        ("A\n|\n\nEnd", "A|\n\nEnd", "A\n\n|\n\nEnd"),
        ("A\n|\nB", "A|\nB", "A\n\n|B"),
        ("- A\n  |\n- B", "- A|\n- B", "- A\n- |\n- B"),
        ("> A\n> |", "> A|", "> A\n>\n> |"),
    ] {
        assert_eq!(open(before, Command::Backspace), undone, "{before:?}");
        assert_eq!(open(before, Command::Enter), enter, "{before:?}");
    }
}

#[test]
fn enter_in_a_heading_of_a_container_divides_it_there() {
    check(
        Command::Enter,
        &[
            ("> # A|\n\nB", "> # A\n>\n> |\n\nB"),
            ("> # A|\n>\n> B", "> # A\n>\n> |\n>\n> B"),
            ("> # A| #", "> # A #\n>\n> |"),
            ("> # A|B", "> # A\n>\n> # |B"),
            ("> # |A", "> \n>\n> # |A"),
            ("> A|\n> ===\n> B", "> A\n> ===\n>\n> |\n> B"),
            ("> # |", "> # \n>\n> |"),
            ("- A\n\n  # B|\n- C", "- A\n\n  # B\n\n  |\n- C"),
            // At the top level the rendered text does this.
            ("# A|", "not mine"),
            ("- # A|", "not mine"),
        ],
    );
}

#[test]
fn a_list_that_is_shown_as_it_is_written_is_still_a_list() {
    let plain = |before: &str, command| {
        let (source, caret) = marked(before);
        let lines = [0..source.len()];
        match run_verbatim(&source, &lines, caret, command, Settings::default()) {
            Ok(Outcome::Edit(plan)) => show(&plan.apply(&source), plan.caret),
            other => format!("{other:?}"),
        }
    };
    for (before, command, after) in [
        ("- - A|", Command::Enter, "- - A\n  - |"),
        ("- - A\n  - |", Command::Enter, "- - A\n- |"),
        ("1. - A|B", Command::Enter, "1. - A\n   - |B"),
        ("- - A\n  - B|", Command::Indent, "- - A\n    - B|"),
        // Not in the text of an item.
        ("- # A|", Command::Enter, "- # A\n|"),
    ] {
        assert_eq!(plain(before, command), after, "{before:?}");
    }
}

#[test]
fn enter_on_the_last_empty_line_of_a_quote_leaves_it() {
    check(
        Command::Enter,
        &[
            ("> A\n>\n> |\n\nB", "> A\n\n|\n\nB"),
            ("> A\n> |", "> A\n|"),
            ("> A\n>|\n>\n\nB", "> A\n|\n\n\nB"),
            ("T\n\n> |\n\nB", "T\n\n|\n\nB"),
            (">   |", "|"),
            ("T\n>|\nB", "T\n|\nB"),
            ("> A\n>\n> |\n- B", "> A\n\n|\n- B"),
            // Only the innermost quote, inside of what is around it.
            ("> > A\n> >\n> > |", "> > A\n>\n> |"),
            ("> > A\n> >\n> > |\n> B", "> > A\n>\n> |\n> B"),
            ("> > |", "> |"),
            ("- A\n\n  > B\n  >\n  > |\n- C", "- A\n\n  > B\n\n  |\n- C"),
            ("> - A\n> |", "> - A\n|"),
            // Between two texts of the quote there is one more line.
            ("> A\n>\n> |\n>\n> B", "> A\n>\n> \n> |\n>\n> B"),
            ("> |\n> B", "> \n> |\n> B"),
        ],
    );
    check(
        Command::SoftBreak,
        &[
            ("> A\n>\n> |\n\nB", "> A\n>\n> \n> |\n\nB"),
            ("> |", "> \n> |"),
        ],
    );
}

/// Whatever is written around two texts, one key that joins them loses nothing
/// and changes no letter's place. `TEXZI_EDIT_SEED` and `TEXZI_EDIT_DOCUMENTS`
/// make a longer run.
#[test]
fn a_join_keeps_every_letter_and_every_blank() {
    let number = |name: &str, usual: u64| {
        std::env::var(name).map_or(usual, |value| value.parse().expect("a number"))
    };
    let documents = number("TEXZI_EDIT_DOCUMENTS", 40);
    let mut generator = Generator(number("TEXZI_EDIT_SEED", 81));
    let letters =
        |text: &str| -> String { text.chars().filter(char::is_ascii_lowercase).collect() };
    let blanks = |text: &str| text.len() - text.trim_end_matches(' ').len();
    let (mut edited, mut left) = (0, 0);
    for _ in 0..documents {
        let lines = [
            generator.blocks(3),
            vec![String::new()],
            generator.blocks(3),
        ]
        .concat();
        let lines = lines.into_iter().map(|line| match generator.below(4) {
            0 if line.ends_with(|ch: char| ch.is_ascii_lowercase()) => line + " ",
            _ => line,
        });
        let source = lines.collect::<Vec<_>>().join("\n") + "\n";
        let doc = Document::parse(&source, Dialect::Editor).unwrap();
        for leaf in doc.leaves().collect::<Vec<_>>() {
            let region = doc.region(leaf);
            let (Some(first), Some(last)) = (region.first(), region.last()) else {
                continue;
            };
            for (at, backward) in [(first.start, true), (last.end, false)] {
                let command = if backward {
                    Command::Backspace
                } else {
                    Command::Delete
                };
                for (name, reply) in [
                    ("join", join(&source, at, backward)),
                    (
                        "run",
                        run(&source, Caret::at(at), command, Settings::default()),
                    ),
                ] {
                    let Ok(Outcome::Edit(plan)) = reply else {
                        left += 1;
                        continue;
                    };
                    edited += 1;
                    let text = plan.apply(&source);
                    let head = plan.caret.head;
                    let context = || format!("{name} {backward} at {at} {source:?}\n{text:?}");
                    assert_eq!(
                        (letters(&source[..at]), letters(&source[at..])),
                        (letters(&text[..head]), letters(&text[head..])),
                        "{}",
                        context()
                    );
                    if !backward {
                        assert!(
                            blanks(&text[..head]) >= blanks(&source[..at]),
                            "{}",
                            context()
                        );
                    }
                }
            }
        }
    }
    println!("{edited} edited, {left} left to others");
    assert!(edited > documents, "{edited} edited, {left} left to others");
}

fn joined(before: &str, backward: bool) -> String {
    let (source, caret) = marked(before);
    match join(&source, caret.head, backward) {
        Ok(Outcome::Edit(plan)) => show(&plan.apply(&source), plan.caret),
        reply => format!("{reply:?}"),
    }
}

#[test]
fn a_text_becomes_one_with_the_one_beside_it_whatever_holds_that() {
    let mut failures = Vec::new();
    // The end of the upper text, the start of the lower one, and both as one.
    for (upper, lower, one) in [
        ("A|\n\nB", "A\n\n|B", "A|B"),
        ("> A|\n>\n> B", "> A\n>\n> |B", "> A|B"),
        (
            "> A|\n>\n> B\n> C\n>\n> D",
            "> A\n>\n> |B\n> C\n>\n> D",
            "> A|B\n> C\n>\n> D",
        ),
        ("> A\n> B|\n>\n> C", "> A\n> B\n>\n> |C", "> A\n> B|C"),
        ("> > A|\n> >\n> > B", "> > A\n> >\n> > |B", "> > A|B"),
        ("> A|\n\nB", "> A\n\n|B", "> A|B"),
        ("- A|\n- B", "- A\n- |B", "- A|B"),
        ("1. A\n   B|\n2. C", "1. A\n   B\n2. |C", "1. A\n   B|C"),
        ("- A|\n\n  B\n  C", "- A\n\n  |B\n  C", "- A|B\n  C"),
        ("- A|\n  - B\n- C", "- A\n  - |B\n- C", "- A|B\n- C"),
        ("- [ ] A|\n- [x] B", "- [ ] A\n- [x] |B", "- [ ] A|B"),
        ("- A|\n\nB", "- A\n\n|B", "- A|B"),
        (
            "- x\n\n  > A|\n  >\n  > B\n  > C",
            "- x\n\n  > A\n  >\n  > |B\n  > C",
            "- x\n\n  > A|B\n  > C",
        ),
        ("**A**|\n\nB", "**A**\n\n|B", "**A**|B"),
        ("A|\n\n**B** c", "A\n\n|**B** c", "A|**B** c"),
        // The caret can be on the inner side of a mark as well.
        ("X\n**A|**\n\nB", "X\n**A**\n\n|B", "X\n**A**|B"),
        ("X\n`A|`\n\nB", "X\n`A`\n\n|B", "X\n`A`|B"),
        ("X\nA|\n\n**B** c", "X\nA\n\n**|B** c", "X\nA|**B** c"),
        ("[A|](#)\n\n~~B~~", "[A](#)\n\n~~|B~~", "[A](#)|~~B~~"),
        ("X [**A**|](#)\n\nB", "X [**A**](#)\n\n|B", "X [**A**](#)|B"),
        ("A|\n\n[B](#) c", "A\n\n[|B](#) c", "A|[B](#) c"),
        // Blanks behind the caret and above it stay, and closing hashes go.
        ("A |\n\nB", "A \n\n|B", "A |B"),
        ("> A  |\n>\n> B", "> A  \n>\n> |B", "> A  |B"),
        ("- A\t|\n- B", "- A\t\n- |B", "- A\t|B"),
        ("## A |\n\nB", "## A \n\n|B", "## A |B"),
        ("## A| ##\n\nB", "## A ##\n\n|B", "## A|B"),
        ("A |\n\n## B ##", "A \n\n## |B ##", "A |B"),
        ("A|\n===\n\nB", "A\n===\n\n|B", "A|B\n==="),
    ] {
        for (before, backward) in [(upper, false), (lower, true)] {
            let after = joined(before, backward);
            if after != one {
                failures.push(format!("\n{before:?}\n  want {one:?}\n  got  {after:?}"));
            }
        }
    }
    // Backwards a quote loses its marker first, and an item without text takes
    // what comes.
    for (before, after) in [
        ("- A\n- \n\n|B", "- A\n- |B"),
        ("- A\n-\n\n## |B\n\nC", "- A\n- |B\n\nC"),
        ("1. \n\n|B\nC", "1. |B\n   C"),
        ("- [ ] \n\n|B", "- [ ] |B"),
        ("> - \n>\n> |B\n> - C", "> - |B\n> - C"),
        ("A\n> |B", "A\n\n|B"),
        ("A\n> |B\n> C\n\nD", "A\n\n|B\nC\n\nD"),
        ("A\n> |B\n>\n> C", "A\n\n|B\n>\n> C"),
        ("- A\n  > |B", "- A\n\n  |B"),
        ("> A\n> > |B", "> A\n>\n> |B"),
    ] {
        let opened = joined(before, true);
        if opened != after {
            failures.push(format!("\n{before:?}\n  want {after:?}\n  got  {opened:?}"));
        }
    }
    // Nothing but text, and nothing else between.
    for (before, backward) in [
        // An underscore closes nothing in front of a letter.
        ("> _A_|\n>\n> B", false),
        ("[A|b](#)\n\nB", false),
        ("A|", false),
        ("|A", true),
        ("A|B\n\nC", false),
        ("A\n\nB|C", true),
        ("A|\n\n```\nB\n```", false),
        ("| A |\n| - |\n\n|B", true),
        ("A|\n\n---\n\nB", false),
        ("- A|\n-\n- B", false),
        ("A\n\n[x]: y\n\n|B", true),
    ] {
        if before.starts_with("| A") {
            // The bars of a table are no carets.
            let source = before.replacen("\n\n|B", "\n\nB", 1);
            let reply = join(&source, source.len() - 1, backward);
            assert_eq!(reply, Err(Decline::NotMine), "{before:?}");
            continue;
        }
        let after = joined(before, backward);
        if after != format!("{:?}", Reply::Err(Decline::NotMine)) {
            failures.push(format!("\n{before:?}\n  got  {after:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.concat());
}

#[test]
fn blanks_beside_a_break_that_goes_stay() {
    check(
        Command::Delete,
        &[
            ("A |\n\nB", "A |B"),
            ("A  |\n\nB", "A  |B"),
            ("## A |\n\nB", "## A |B"),
            ("- A |\n- B", "- A |B"),
            ("- A |\n\nB", "- A |B"),
            ("- A |\n  - B", "- A |B"),
            ("> A |\n>\n> B", "> A |B"),
            // Without them, or in front of them, the rendered text knows a way.
            ("A|\n\nB", "not mine"),
            ("A| \n\nB", "not mine"),
            // A marker below goes first.
            ("A |\n\n- B", "A |\n\nB"),
            ("A |\n\n> B", "A |\n\nB"),
        ],
    );
    check(
        Command::Backspace,
        &[
            ("A \n\n|B", "A |B"),
            ("- A \n\n|B", "- A |B"),
            // The rendered text moves the blank of a heading behind the text.
            ("## A \n\n|B", "not mine"),
            ("A\n\n|B", "not mine"),
            // The rendered text moves this one into the quote.
            ("> A \n\n|B", "not mine"),
        ],
    );
}

#[test]
fn delete_behind_a_text_never_takes_the_next_one_out_of_their_quote() {
    check(
        Command::Delete,
        &[
            ("> A|\n>\n> B", "not mine"),
            ("> A|\n>\n> ## B", "not mine"),
            ("- x\n\n  > A|\n  >\n  > B", "not mine"),
            ("> A|\n>\n> > B", "> A|\n>\n> B"),
        ],
    );
}

#[test]
fn backspace_takes_the_marker_of_a_quote_that_has_nothing_above() {
    check(
        Command::Backspace,
        &[
            ("> |", "|"),
            ("> |\n> B", "|\n> B"),
            ("A\n\n> |\n> B", "A\n\n|\n> B"),
            ("> > |", "> |"),
            ("> A\n>\n> >|\n>\n> B", "> A\n>\n> |\n>\n> B"),
            ("> A\n>\n> > |\n> > B", "> A\n>\n> |\n> > B"),
            ("- A\n\n  > |", "- A\n\n  |"),
        ],
    );
}

#[test]
fn a_selection_into_another_container_goes_and_joins_the_text_at_its_ends() {
    check(
        Command::Delete,
        &[
            // From text into a list, and out of one.
            ("al‹pha\n\n- ga›mma\n- delta", "al|mma\n- delta"),
            (
                "al‹pha\n\n- ga›mma\n  - child\n- delta",
                "al|mma\n- child\n- delta",
            ),
            ("al‹pha\n\n1. ga›mma\n2. delta", "al|mma\n\n2. delta"),
            ("al‹pha\n\n- [ ] ga›mma\n\nEnd", "al|mma\n\nEnd"),
            (
                "- al‹pha\n- omega\n\nga›mma\ndelta\n\nEnd",
                "- al|mma\n  delta\n\nEnd",
            ),
            ("1. al‹pha\n   - child\n\nga›mma", "1. al|mma"),
            // Quotes.
            ("al‹pha\n\n> ga›mma\n>\n> delta", "al|mma\n\n> delta"),
            (
                "> al‹pha\n>\n> > ga›mma\n> >\n> > delta",
                "> al|mma\n>\n> > delta",
            ),
            (
                "> - al‹pha\n\n> ga›mma\n>\n> delta",
                "> - al|mma\n>\n> delta",
            ),
            ("> al‹pha\n>\n> omega\n\nga›mma\ndelta", "> al|mma\n> delta"),
            ("> al‹pha\n\n- ga›mma\n- delta", "> al|mma\n- delta"),
            // Between two kinds of lists, and between levels of one.
            ("- al‹pha\n\n1. ga›mma\n2. delta", "- al|mma\n2. delta"),
            (
                "- zeta\n  - al‹pha\n- ga›mma\n- delta",
                "- zeta\n  - al|mma\n- delta",
            ),
            ("- al‹pha\n  - ga›mma\n  - delta", "- al|mma\n  - delta"),
            (
                "- al‹pha\n  - ga›mma\n    - child\n  - delta",
                "- al|mma\n  - child\n  - delta",
            ),
            (
                "- zeta\n  - al‹pha\n- ga›mma\n  - child",
                "- zeta\n  - al|mma\n    - child",
            ),
            // The rest of a list stays on its level, if there still is one.
            (
                "- zeta\n  - eta\n    - al‹pha\n- beta\n  - ga›mma\n    - child\n  - delta\n- omega",
                "- zeta\n  - eta\n    - al|mma\n      - child\n  - delta\n- omega",
            ),
            (
                "- al‹pha\n  - zeta\n    - ga›mma\n      - child\n    - delta\n  - omega",
                "- al|mma\n  - child\n  - delta\n  - omega",
            ),
            // Headings give up their markers, and take text of one line.
            ("## al‹pha\n\n- ga›mma\n- delta", "## al|mma\n- delta"),
            ("- al‹pha\n\n## ga›mma ##\n\nEnd", "- al|mma\n\nEnd"),
            ("- al‹pha\n\nga›mma\n===\n\nEnd", "- al|mma\n\nEnd"),
            // The other lines of the last block come along.
            ("al‹pha\n\n**ga›mma**\ndelta", "al|**mma**\ndelta"),
            ("## al‹pha\n\nga›mma\ndelta", "## al|mma\ndelta"),
            ("al‹pha\n===\n\nga›mma\n\nEnd", "al|mma\n===\n\nEnd"),
            (
                "alpha\nom‹ega\n\nga›mma\n---\n\nEnd",
                "alpha\nom|mma\n\nEnd",
            ),
            // Marks that are cut close, and equal ones go on as one.
            ("**al‹pha**\n\n- ga›mma", "**al**|mma"),
            ("al ‹pha\n\n- _ga›mma_ x", "al |_mma_ x"),
            ("**al‹pha**\n\n- **ga›mma**", "**al|mma**"),
            ("al‹pha\n\n- ga›**mma** `c`", "al|**mma** `c`"),
            // Underscores would no longer be marks behind a letter, and an
            // asterisk of the first text would find one in the second.
            ("al‹pha\n\n- ga ›__mma__", "not mine"),
            ("2 *3‹\n\n- ga›4* 5", "not mine"),
            // A line that was lazy stays as it is.
            ("1. al‹pha\n   - ga›mma\ndelta", "1. al|mma\ndelta"),
            // Whole texts leave an empty place.
            ("- ‹alpha\n\ngamma›\n\nEnd", "- |\n\nEnd"),
            ("‹alpha\n\n- gamma›\n- delta", "|\n- delta"),
            ("- ‹alpha\n\ngamma›\ndelta", "- |delta"),
            // Inside a word an underscore is text.
            ("al‹pha\n\n- _ga›mma_ x", "not mine"),
            // The rendered text joins equal containers.
            ("al‹pha\n\nga›mma", "not mine"),
            ("- al‹pha\n- ga›mma", "not mine"),
            ("> al‹pha\n>\n> ga›mma", "not mine"),
        ],
    );
    // The text of a block is not the block with its marker.
    for source in [
        "‹- alpha\n\ngamma›",
        "‹## alpha\n\n- gamma›",
        "‹```\nalpha\n```\n\ngamma›",
    ] {
        let actual = run_marked(source, Command::Delete, Settings::default());
        assert_eq!(actual, "not mine", "{source:?}");
    }
    // Code, tables and formulas do not take part.
    for object in [
        "```\nga›mma\n```",
        "$$\nga›mma\n$$",
        "<div>ga›mma</div>",
        "    ga›mma",
    ] {
        let actual = run_marked(
            &format!("al‹pha\n\n{object}"),
            Command::Delete,
            Settings::default(),
        );
        assert!(
            actual.starts_with("refused 选区有一端在表格"),
            "{object:?} {actual}"
        );
    }
    let (source, range) = between("al‹pha\n\n| ga›mma |\n|---|");
    let caret = Caret {
        anchor: range.start,
        head: range.end,
    };
    let reply = run(&source, caret, Command::Delete, Settings::default());
    assert!(matches!(reply, Err(Decline::Refused(_))), "{reply:?}");
}

#[test]
fn a_selection_can_end_on_a_line_without_text() {
    check(
        Command::Delete,
        &[
            ("- al‹pha\n- beta\n\n›\n\nEnd", "- al|\n\nEnd"),
            ("- a **al‹pha**\n- beta\n\n›\n\nEnd", "- a **al**|\n\nEnd"),
            ("- al‹pha\n- beta\n›\n- delta", "- al|\n- delta"),
            ("- al‹pha\n  soft\n\n›\nEnd", "- al|\n\nEnd"),
            ("- ‹alpha\n- beta\n\n›\n\nEnd", "- |\n\nEnd"),
            ("- alpha\n  ‹soft\n- beta\n\n›\n\nEnd", "- alpha|\n\nEnd"),
            ("Top\n\n‹alpha\n\nbeta\n\n›\n\nEnd", "Top\n\n|\n\nEnd"),
            ("> al‹pha\n>\n> beta\n>\n> ›\n>\n> End", "> al|\n>\n> End"),
            ("Top\n\n‹\n\n- al›pha\n- beta", "Top\n\n|pha\n- beta"),
            ("Top\n\n‹\n\n- al›pha\n  - beta", "Top\n\n|pha\n- beta"),
            ("Top\n\n‹\n\n> al›pha\n>\n> beta", "Top\n\n|pha\n\n> beta"),
            ("Top\n\n‹\n\n- **al›pha** b", "Top\n\n|**pha** b"),
            ("Top\n\n‹\n\n- alpha›\n- beta", "Top\n\n|\n- beta"),
            ("Top\n\n‹\n\n- a\n- b\n\n›\n\nEnd", "Top\n\n|\n\nEnd"),
            ("- a\n\n        ‹\n\n- al›pha", "- a\n\n   |pha"),
            // An empty item is a place as well.
            ("- ‹\n- al›pha\n- beta", "- |pha\n- beta"),
            ("- al‹pha\n- beta\n- ›\n- delta", "- al|\n- delta"),
            ("- ‹\n- alpha\n- ›\n- delta", "- |\n- delta"),
            ("- ‹\n- alpha\n\n›\n\nEnd", "- |\n\nEnd"),
            ("- ‹\n\nal›pha", "- |pha"),
            ("Top\n\n‹\n\n- alpha\n- ›\n- delta", "Top\n\n|\n- delta"),
            ("> - ‹alpha\n> - beta\n> - ›", "> - |"),
            // The rest would be an item of its own.
            ("Top\n\n‹\n\n- al› - b", "not mine"),
        ],
    );
    check(
        Command::Enter,
        &[
            ("- al‹pha\n- beta\n\n›\n\nEnd", "- al\n- |\n\nEnd"),
            ("Top\n\n‹\n\none\n\n›\n\nEnd", "Top\n\n\n|\n\nEnd"),
        ],
    );
}

#[test]
fn completely_selected_items_go_with_their_markers() {
    for (before, after) in [
        ("- A\n- ‹B\n- C\n  lazy›\n\nEnd", "- A|\n\nEnd"),
        ("1. ‹A\n2. B›\n3. C", "3. |C"),
        ("- A\n\n- ‹B\n\n- C›\n\n- D", "- A\n\n- |D"),
        ("- A\n  - ‹B\n  - C›\n  - D\n- E", "- A\n  - |D\n- E"),
        ("> - A\n> - ‹B\n> - ›", "> - A|"),
        // An item stays if the list would go, and so does the rest of a text.
        ("- ‹A\n- B›", "- |"),
        ("- A\n- ‹B\n- C›D", "- A\n- |D"),
        ("- A\n- ‹B\n- C›\n  - D", "- A\n- |\n  - D"),
    ] {
        let (source, caret) = marked(before);
        let actual = match erase_across(&source, caret.range()) {
            Ok(Outcome::Edit(plan)) => show(&plan.apply(&source), plan.caret),
            other => format!("{other:?}"),
        };
        assert_eq!(actual, after, "{before:?}");
    }
}

#[test]
fn typing_enter_and_paste_over_such_a_selection_are_one_plan() {
    let result = |before: &str, reply: Reply| match reply {
        Ok(Outcome::Edit(plan)) => {
            assert!(plan.edits.windows(2).all(|w| w[0].0.end <= w[1].0.start));
            let (source, _) = marked(before);
            show(&plan.apply(&source), plan.caret)
        }
        other => format!("{other:?}"),
    };
    for (before, typed) in [
        ("al‹pha\n\n- ga›mma\n- delta", "alx|mma\n- delta"),
        ("**al‹pha**\n\n- ga›mma", "**alx|**mma"),
        ("- ‹alpha\n\ngamma›", "- x|"),
        ("Top\n\n‹\n\n- al›pha\n- beta", "Top\n\nx|pha\n- beta"),
        ("- al‹pha\n- beta\n\n›\n\nEnd", "- alx|\n\nEnd"),
    ] {
        let (source, caret) = marked(before);
        assert_eq!(result(before, type_over(&source, caret, "x")), typed);
    }
    check(
        Command::Enter,
        &[
            ("al‹pha\n\n- ga›mma\n- delta", "al\n\n|mma\n- delta"),
            ("- al‹pha\n- omega\n\nga›mma", "- al\n- |mma"),
            ("- al‹pha\n- ga›mma\n- delta", "- al\n- |mma\n- delta"),
            ("1. al‹pha\n2. ga›mma\n3. delta", "1. al\n2. |mma\n3. delta"),
            (
                "- zeta\n  - al‹pha\n- beta\n  - ga›mma\n  - delta",
                "- zeta\n  - al\n  - |mma\n  - delta",
            ),
            ("> al‹pha\n>\n> ga›mma", "> al\n>\n> |mma"),
            // A heading is divided into two, as without a selection.
            (
                "## al‹pha\n\n- ga›mma\n- delta",
                "## al\n\n## |mma\n- delta",
            ),
            ("## al‹pha\n\n- gamma›\n- delta", "## al\n\n|\n- delta"),
            ("## ‹alpha\n\n- ga›mma\n- delta", "\n\n## |mma\n- delta"),
            (
                "al‹pha\n===\n\n- ga›mma\n- delta",
                "al\n===\n\n|mma\n===\n- delta",
            ),
            ("al‹pha\n\nga›mma", "al\n\n|mma"),
            ("## al‹pha\n\nga›mma", "## al\n\n## |mma"),
            (
                "A\n\n\n‹alpha\n\n\n\ngamma›\n\n\n\nB",
                "A\n\n\n\n|\n\n\n\nB",
            ),
        ],
    );
    // Tab would take the lines between the ends for code.
    for command in [Command::Indent, Command::Outdent] {
        let actual = run_marked("```\nal‹pha\n```\n\nga›mma", command, Settings::default());
        assert!(actual.starts_with("refused 选区有一端在表格"), "{actual}");
        let actual = run_marked("al‹pha\n\nga›mma", command, Settings::default());
        assert_eq!(actual, "not mine");
    }
    for (before, text, after) in [
        ("al‹pha\n\n- ga›mma\n- delta", "x y", "alx y|mma\n- delta"),
        (
            "- al‹pha\n\nga›mma\n\nEnd",
            "x\n\ny",
            "- alx\n\n  y|mma\n\nEnd",
        ),
        ("- al‹pha\n\nga›mma", "- x\n- y", "- al\n- x\n- y|\n- mma"),
    ] {
        let (source, caret) = marked(before);
        assert_eq!(
            result(before, paste(&source, caret, text)),
            after,
            "{before:?}"
        );
    }
}

#[test]
fn two_plans_are_one_plan_for_the_first_text() {
    let source = "one two three\nfour five\n";
    let plan = |edits: &[(Range<usize>, &str)], caret| Plan {
        edits: edits
            .iter()
            .map(|(r, t)| (r.clone(), (*t).to_owned()))
            .collect(),
        caret: Caret::at(caret),
    };
    let first = plan(&[(4..7, "2 and 2"), (14..18, "")], 9);
    let middle = first.apply(source);
    assert_eq!(middle, "one 2 and 2 three\n five\n");
    for next in [
        plan(&[(0..3, "1")], 0),
        plan(&[(4..5, "x"), (9..19, "y")], 3),
        plan(&[(11..11, "!"), (middle.len()..middle.len(), "end")], 4),
        plan(&[(0..middle.len(), "")], 0),
    ] {
        let after = next.apply(&middle);
        let both = first.clone().then(source, next.clone());
        assert_eq!(both.apply(source), after, "{next:?}");
        assert_eq!(both.caret, next.caret);
        assert!(both.edits.windows(2).all(|w| w[0].0.end < w[1].0.start));
    }
}

/// Random documents with only small letters in their text, none of them in a
/// marker.
struct Generator(u64);

impl Generator {
    fn below(&mut self, bound: u64) -> u64 {
        // The constants of Knuth's MMIX generator.
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % bound
    }

    fn word(&mut self) -> String {
        let letters: String = (0..1 + self.below(4))
            .map(|_| char::from(b'a' + self.below(26) as u8))
            .collect();
        match self.below(9) {
            0 => format!("**{letters}**"),
            1 => format!("_{letters}_"),
            2 => format!("`{letters}`"),
            3 => format!("~~{letters} **{letters}**~~"),
            4 => format!("[{letters}](#)"),
            _ => letters,
        }
    }

    fn line(&mut self) -> String {
        let words: Vec<_> = (0..1 + self.below(3)).map(|_| self.word()).collect();
        words.join(" ")
    }

    fn block(&mut self, depth: u64) -> Vec<String> {
        match self.below(if depth == 0 { 6 } else { 10 }) {
            0..3 => (0..1 + self.below(2)).map(|_| self.line()).collect(),
            3 => vec![format!(
                "{} {}",
                "#".repeat(1 + self.below(3) as usize),
                self.line()
            )],
            4 => vec![self.line(), "===".into()],
            5 if self.below(3) == 0 => vec!["```".into(), self.line(), "```".into()],
            5 => vec!["| ".to_owned() + &self.line() + " | |", "|---|---|".into()],
            6 => self
                .blocks(depth - 1)
                .into_iter()
                .map(|line| {
                    if line.is_empty() {
                        ">".into()
                    } else {
                        format!("> {line}")
                    }
                })
                .collect(),
            _ => self.list(depth - 1),
        }
    }

    fn list(&mut self, depth: u64) -> Vec<String> {
        let kind = self.below(3);
        let loose = self.below(3) == 0;
        let mut lines = Vec::new();
        for i in 0..1 + self.below(3) {
            let marker = match kind {
                0 => "- ".to_owned(),
                1 => format!("{}. ", i + 1),
                _ => "- [ ] ".into(),
            };
            let column = if kind == 1 { 3 } else { 2 };
            if loose && i > 0 {
                lines.push(String::new());
            }
            let text = if self.below(8) == 0 {
                String::new()
            } else {
                self.line()
            };
            let mut own = vec![text];
            if depth > 0 && self.below(3) == 0 {
                if self.below(2) == 0 {
                    own.push(String::new());
                    own.extend(self.block(depth));
                } else {
                    own.extend(self.list(depth - 1));
                }
            }
            for (n, line) in own.into_iter().enumerate() {
                lines.push(match n {
                    0 => format!("{marker}{line}"),
                    _ if line.is_empty() => line,
                    _ => format!("{}{line}", " ".repeat(column)),
                });
            }
        }
        lines
    }

    fn blocks(&mut self, depth: u64) -> Vec<String> {
        let mut lines = self.block(depth);
        for _ in 0..self.below(3) {
            lines.push(String::new());
            lines.extend(self.block(depth));
        }
        lines
    }
}

/// What was selected goes, and no letter around it, whatever holds the text.
/// `TEXZI_EDIT_SEED` and `TEXZI_EDIT_DOCUMENTS` make a longer run.
#[test]
fn an_edit_across_blocks_loses_nothing_but_the_selection() {
    let letters =
        |text: &str| -> String { text.chars().filter(char::is_ascii_lowercase).collect() };
    let number = |name: &str, usual: u64| {
        std::env::var(name).map_or(usual, |value| value.parse().expect("a number"))
    };
    let documents = number("TEXZI_EDIT_DOCUMENTS", 250);
    let mut generator = Generator(number("TEXZI_EDIT_SEED", 80));
    let (mut edited, mut refused) = (0, 0);
    for _ in 0..documents {
        let mut source = generator.blocks(3).join("\n");
        source.push_str("\n\n");
        source.push_str(&generator.blocks(3).join("\n"));
        source.push('\n');
        let mut places: Vec<_> = source
            .char_indices()
            .filter(|(_, ch)| ch.is_ascii_lowercase())
            .map(|(at, _)| at + generator.below(2) as usize)
            .collect();
        // Lines and items without text are places as well.
        let mut end = 0;
        for line in source.split_inclusive('\n') {
            end += line.len();
            let bare = line.trim_matches(['>', ' ', '\n']);
            let number = bare.trim_end_matches('.').parse::<u32>();
            if (matches!(bare, "" | "-" | "- [ ]") || number.is_ok()) && generator.below(3) == 0 {
                places.push(end - 1);
            }
        }
        let pick = |n: u64| places[n as usize % places.len()];
        let (a, b) = (
            pick(generator.below(1 << 20)),
            pick(generator.below(1 << 20)),
        );
        let caret = Caret { anchor: a, head: b };
        let range = caret.range();
        let (before, after) = (
            letters(&source[..range.start]),
            letters(&source[range.end..]),
        );
        let one = |reply: Reply| match reply {
            Ok(Outcome::Edit(plan)) => Some((plan.apply(&source), plan.caret)),
            _ => None,
        };
        let settings = Settings::default();
        for (name, reply, typed) in [
            ("Delete", run(&source, caret, Command::Delete, settings), ""),
            ("Enter", run(&source, caret, Command::Enter, settings), ""),
            (
                "Shift+Enter",
                run(&source, caret, Command::SoftBreak, settings),
                "",
            ),
            ("typing", type_over(&source, caret, "xyz"), "xyz"),
            ("paste", paste(&source, caret, "xyz\n\nxyz"), "xyzxyz"),
        ] {
            let Some((text, at)) = one(reply) else {
                refused += 1;
                continue;
            };
            edited += 1;
            assert!(at.empty(), "{name} {source:?} {range:?} {text:?}");
            assert_eq!(
                (letters(&text[..at.head]), letters(&text[at.head..])),
                (format!("{before}{typed}"), after.clone()),
                "{name} {source:?} {range:?} {text:?}"
            );
        }
    }
    println!("{edited} edited, {refused} left to others");
    assert!(
        edited > documents,
        "{edited} edited, {refused} left to others"
    );
}
