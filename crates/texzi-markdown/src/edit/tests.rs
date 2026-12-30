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
        let settings = Settings { tab_width: width };
        assert_eq!(
            run_marked(source, Command::Indent, settings),
            expected,
            "{width}"
        );
    }
}
