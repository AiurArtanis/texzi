use serde_json::json;

fn replay(case: serde_json::Value) {
    for eol in ["\n", "\r\n"] {
        crate::quiet_input_tests::run_case(&case, eol);
    }
}

#[test]
fn empty_document_atom_rules_keep_literal_undo_and_reopen() {
    for (id, input, result) in [
        ("Q-RULE-DASH", "---", "---\n\n"),
        ("Q-RULE-IMAGE", "![AB](missing.png)", "![AB](missing.png)"),
        ("Q-RULE-UNDERLINE", "~AB~", "<u>AB</u>"),
    ] {
        let mut steps: Vec<_> = input
            .chars()
            .map(|ch| json!({"text":ch.to_string()}))
            .collect();
        steps.last_mut().unwrap()["ruleText"] = json!(input);
        // Empty files have no author EOL and start with the Windows default.
        crate::quiet_input_tests::run_case(
            &json!({
                "id":id,"source":"|","steps":steps,"final":result
            }),
            "\r\n",
        );
    }
}

#[test]
fn two_quote_markers_keep_the_inner_blank_and_typed_history() {
    replay(json!({
        "id":"Q-QUOTE-INNER-MARKER","source":"|\n\n__尾__\n",
        "steps":[{"text":">"},{"text":" "},{"text":">"},
              {"text":" ","path":"doc/blockquote/blockquote/paragraph","offset":0,
               "raw":"> > \n\n__尾__\n","save":true},
              {"undo":true,"path":"doc/blockquote/paragraph","textContent":"> "},
              {"undo":false,"path":"doc/blockquote/blockquote/paragraph","offset":0},
              {"text":"AB","textContent":"AB"}],
        "untouchedSuffix":"\n\n__尾__\n","final":"> > AB\n\n__尾__\n"
    }));
}

#[test]
fn pending_stars_before_text_preserve_the_unselected_suffix() {
    for (source, head, tail) in [("|tail", "", "tail"), ("A |中", "A ", "中")] {
        replay(json!({
            "id":"Q-STRONG-BEFORE-WORD","source":source,
            "steps":[{"text":"*"},{"text":"*"},{"text":"A"},{"text":"B"},
                {"text":"*"},{"text":"*","ruleText":format!("{head}**AB**{tail}"),
                 "textContent":format!("{head}AB{tail}")}],
            "untouchedSuffix":tail,"final":format!("{head}**AB**{tail}")
        }));
    }
}

#[test]
fn leading_angle_bracket_keeps_the_following_literal_keystrokes() {
    for literal in ["<div>AB</div>", "<https://example.invalid/AB>"] {
        let mut steps: Vec<_> = literal
            .chars()
            .map(|ch| json!({"text":ch.to_string()}))
            .collect();
        steps.last_mut().unwrap()["textContent"] = json!(literal);
        replay(json!({"id":"Q-LEADING-ANGLE","source":"|","steps":steps,
                      "requiresEdit":true,"exactKeySequence":true}));
    }
}

#[test]
fn unsupported_highlight_keeps_the_last_equal_as_text() {
    replay(json!({"id":"Q-DOUBLE-EQUAL","source":"|\n\n__Keep__\n",
        "steps":[{"text":"="},{"text":"="},{"text":"A"},{"text":"B"},{"text":"="},
            {"text":"=","textContent":"==AB==","offset":6}],
        "untouchedSuffix":"\n\n__Keep__\n","final":"==AB==\n\n__Keep__\n"}));
}

#[test]
fn clearing_visible_text_preserves_authored_padding_and_code_fences() {
    // The caret stays on its own line, at its own byte. Code shows nothing there
    // or, with the source at the caret, its fences. A line that has only blanks
    // left shows these, so that the caret has a place between them.
    for (source, after, path, code) in [
        ("  ‹AB›  ", "  ¦  ", "doc/paragraph", None),
        ("\t‹AB›", "\t¦", "doc/paragraph", None),
        ("    ‹字𠀀›\n", "    ¦\n", "doc/paragraph", None),
        (
            "```js\n‹AB›\n```",
            "```js\n¦\n```",
            "doc/codeBlock",
            Some("```js\n\n```"),
        ),
        (
            "~~~\n‹AB›\n~~~",
            "~~~\n¦\n~~~",
            "doc/codeBlock",
            Some("~~~\n\n~~~"),
        ),
        ("```\n‹AB›", "```\n¦", "doc/codeBlock", Some("```\n")),
        // Without a second fence the last empty line is code as well.
        ("```\n‹AB›\n", "```\n¦\n", "doc/codeBlock", Some("```\n\n")),
    ] {
        let at = after.find('¦').unwrap();
        let expected = after.replace('¦', "");
        let line = expected.lines().next().unwrap_or_default();
        for (live, reverse) in [(false, false), (false, true), (true, false), (true, true)] {
            let (text, offset) = match code {
                None => (line, at),
                Some(fences) if live => (fences, at),
                Some(_) => ("", 0),
            };
            replay(json!({
                "id":"Q-DELETE-BODY", "source":source, "bom":true, "reverseSelection":reverse,
                "live":live, "switchFromSource":live,
                "steps":[{"key":"delete","raw":expected,"source":after,"path":path,
                    "textContent":text,"offset":offset,"ownUndo":true}],
                "final":expected
            }));
        }
    }
    // Unescaped spellings would lose a hardBreak or the visible trailing space.
    for (source, expected) in [("‹AB›  \nCD", "\\\nCD"), ("####### ‹AB›", "#######&#32;")] {
        replay(json!({"id":"Q-DELETE-STRUCTURE","source":source,
            "steps":[{"key":"delete","ownUndo":true}],"final":expected}));
    }
}

#[test]
fn selected_line_deletion_preserves_the_soft_eol_and_one_undo() {
    for (source, expected, text, offset) in [
        ("‹AB›\nCD", "\nCD", "CD", 0),
        ("CD\n‹AB›", "CD\n", "CD", 2),
        ("‹字𠀀›\nCD\nEF", "\nCD\nEF", "CD\nEF", 0),
        ("‹AB›\n__CD__", "\n__CD__", "CD", 0),
        ("  ‹AB›\nCD", "  \nCD", "CD", 0),
        ("> ‹AB›\nCD", "> \n> CD", "CD", 0),
        ("  > ‹AB›\nCD\n", "  > \n  > CD\n", "CD", 0),
        ("> > ‹AB›\nCD", "> > \n> > CD", "CD", 0),
        ("> ‹AB›\n> CD", "> \n> CD", "CD", 0),
        (
            "> ‹AB›\n__CD__\n\n尾 &amp;\n",
            "> \n> __CD__\n\n尾 &amp;\n",
            "CD",
            0,
        ),
    ] {
        for reverse in [false, true] {
            replay(json!({
                "id":"Q-DELETE-SOFT-EDGE","source":source,"bom":true,"reverseSelection":reverse,
                "steps":[{"key":"delete","raw":expected,"textContent":text,"offset":offset,"ownUndo":true}],
                "final":expected
            }));
        }
    }
    replay(
        json!({"id":"Q-DELETE-SOFT-GUARD","source":"原 __拼写__\n\n‹AB›\nCD\n\n尾 &amp;\n",
        // The emptied line is a row of its own now, and the caret is on it.
        "steps":[{"key":"backspace","textContent":"","offset":0,"ownUndo":true}],
        "final":"原 __拼写__\n\n\nCD\n\n尾 &amp;\n"}),
    );
    replay(json!({"id":"Q-REPLACE-SOFT-EDGE","source":"‹AB›\nCD",
        "steps":[{"text":"Ω","textContent":"Ω\nCD","ownUndo":true}],
        "final":"Ω\nCD"}));
}

#[test]
fn typing_a_reference_shaped_line_cannot_bind_an_earlier_label() {
    replay(json!({
        "id":"Q-LITERAL-REFERENCE","source":"[AB][x]\n\n|","bom":true,
        "steps":[{"text":"["},{"text":"x"},{"text":"]"},{"text":":"},
            {"text":" ","textContent":"[x]: "},{"text":"#"},{"text":"x","textContent":"[x]: #x"}],
        "final":"[AB][x]\n\n[x]\\: #x"
    }));
    replay(json!({
        "id":"Q-AUTHORED-REFERENCE","source":"[AB][x]\n\n[x]\\:&#32;|","bom":true,
        "steps":[{"text":"#"},{"text":"x","textContent":"[x]: #x","save":true}],
        "final":"[AB][x]\n\n[x]\\:&#32;#x"
    }));
}

#[test]
fn code_trigger_cannot_reinterpret_or_discard_a_literal_space_entity() {
    for text in ["`C `", "`` AB`C ``"] {
        let mut steps: Vec<_> = text
            .chars()
            .map(|ch| json!({"text":ch.to_string()}))
            .collect();
        steps.last_mut().unwrap()["textContent"] = json!(text);
        replay(
            json!({"id":"Q-LITERAL-CODE-SPACE","source":"|","steps":steps,
            "requiresEdit":true,"exactKeySequence":true}),
        );
    }
    replay(json!({"id":"Q-CODE-INNER-CONTROL","source":"``test`C|",
        "steps":[{"text":"`","textContent":"``testC","ruleText":"``test`C`"}],"final":"``test`C`"}));
}

#[test]
fn mixed_tab_code_enter_keeps_the_source_prefix_and_literal_tab() {
    for (spaces, prefix) in ["\t", " \t", "  \t", "   \t", "    "]
        .into_iter()
        .enumerate()
    {
        replay(json!({"id":format!("Q-CODE-MIXED-{spaces}"),
            "source":format!("{prefix}\t中|邻\n\nEND\n"),
            "steps":[{"key":"enter","path":"doc/codeBlock","textContent":"\t中\n\t邻","ownUndo":true}],
            "final":format!("{prefix}\t中\n{prefix}\t邻\n\nEND\n")}));
    }
}

#[test]
fn indented_code_enter_preserves_fence_spelling() {
    replay(
        json!({"id":"Q-CODE-INDENT","source":"~~~RuSt   meta\n\t  中|邻\n~~~~  \n\nEND\n",
        "steps":[{"key":"enter","path":"doc/codeBlock","textContent":"\t  中\n\t  邻","ownUndo":true}],
        "final":"~~~RuSt   meta\n\t  中\n\t  邻\n~~~~  \n\nEND\n"}),
    );
    replay(
        json!({"id":"Q-CODE-FENCE-INDENT","source":"  ~~~JSON   QA-Info\n    be|ta\n  ~~~~\n\nQA-tail",
        "steps":[{"key":"enter","textContent":"  be\n  ta","ownUndo":true}],
        "final":"  ~~~JSON   QA-Info\n    be\n    ta\n  ~~~~\n\nQA-tail"}),
    );
}

#[test]
fn cjk_ordered_punctuation_sets_actual_start() {
    replay(
        json!({"id":"Q-CJK-ORDER","source":"|\n\nEND\n","steps":[{"text":"3"},{"text":"。"},{"text":" ","path":"doc/orderedList/listItem/paragraph","ruleText":"3。 "},{"text":"项"}],"final":"3. 项\n\nEND\n"}),
    );
}

#[test]
fn grapheme_delete_preserves_neighbors() {
    replay(
        json!({"id":"Q-GRAPHEME","source":"中👩‍💻|e\u{0301}邻\n\nEND\n","steps":[{"key":"backspace"},{"key":"delete"}],"final":"中邻\n\nEND\n"}),
    );
}

#[test]
fn navigation_and_selection_reach_real_source_offsets() {
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("navigation_cases.json")).unwrap();
    for case in cases {
        replay(case);
    }
}

#[test]
fn nested_lists_preserve_authored_markers_and_have_one_history_step() {
    for (id, source, key, expected) in [
        (
            "bullet-indent",
            "+ one\n+ tw|o\n",
            "tab",
            "+ one\n  + two\n",
        ),
        (
            "ordered-indent",
            "1. one\n2. tw|o\n",
            "tab",
            "1. one\n   1. two\n",
        ),
        (
            "task-outdent",
            "* [x] first\n  * [ ] sec|ond\n",
            "shift+tab",
            "* [x] first\n* [ ] second\n",
        ),
        (
            "bullet-split",
            "+ fir|st\n+ two\n",
            "enter",
            "+ fir\n+ st\n+ two\n",
        ),
    ] {
        replay(
            json!({"id":id,"source":source,"steps":[{"key":key,"ownUndo":true}],"final":expected}),
        );
    }
}

#[test]
fn empty_paragraph_inline_delimiters_preserve_the_literal_undo() {
    for marker in ["*", "**", "`", "~~"] {
        let typed = format!("{marker}AB{marker}");
        for separate in [true, false] {
            let mut steps: Vec<_> = if separate {
                typed.chars().map(|c| json!({"text":c})).collect()
            } else {
                vec![json!({"text":typed})]
            };
            let close = steps.last_mut().unwrap();
            close["textContent"] = json!("AB");
            close["ruleText"] = json!(typed);
            replay(json!({"id":format!("Q-INLINE-EMPTY-{marker}-{separate}"),
                "source":"|", "steps":steps, "requiresEdit":true, "final":typed}));
        }
    }
}

#[test]
fn escaped_leading_punctuation_has_one_indivisible_source_span() {
    use crate::rich_projection::{Projection, manager};
    let m = manager();
    for (raw, visible) in [(r"\*AB", "*AB"), (r"\\*", r"\*"), (r"\[^a]", "[^a]")] {
        let p = Projection::parse(m.schema(), raw.to_owned()).unwrap();
        assert_eq!(p.doc.child(0).text_content(), visible);
        assert_eq!(p.source_position(1), Some(0), "{raw}");
        assert_eq!(p.rich_position(0), Some(1), "{raw}");
        assert_eq!(p.rich_position(1), None, "{raw}");
        assert_eq!(p.source_position(2), Some(2), "{raw}");
    }
    replay(json!({"id":"Q-INLINE-ESCAPE","source":"|",
        "steps":[{"text":"\\"},{"text":"*","textContent":r"\*"}],
        "final":r"\\*"}));
    replay(json!({"id":"Q-INLINE-PAIRED-ESCAPE","source":"|",
        "steps":[{"text":r"\*AB\*","textContent":r"\*AB\*"}],
        "requiresEdit":true}));
}

#[test]
fn code_shortcut_preserves_adjacent_authored_text_and_undo() {
    replay(
        json!({"id":"Q-INLINE-CODE-NEIGHBOR","source":"中 &amp; |邻\n\n__原__",
        "bom":true, "steps":[{"text":"`猫`","textContent":"中 & 猫邻","ruleText":"中 & `猫`邻"}],
        "final":"中 &amp; `猫`邻\n\n__原__"}),
    );
}

#[test]
fn inline_bold_keeps_author_entity_and_adjacent_link() {
    replay(
        json!({"id":"Q-INLINE-BOLD","source":"A \\*\\*猫 &amp; 犬\\*| [原](u '标题')\n\nEND\n",
        "steps":[{"text":"*","textContent":"A 猫 & 犬 原"}],"final":"A **猫 &amp; 犬** [原](u '标题')\n\nEND\n"}),
    );
}

#[test]
fn space_after_bare_address_preserves_entity_and_address_spelling() {
    replay(
        json!({"id":"Q-BARE-ENTITY","source":"A &amp;amp; https://example.com| next",
        "steps":[{"text":" ","ownUndo":true}],"final":"A &amp;amp; https://example.com  next"}),
    );
    let p = crate::rich_projection::Projection::parse(
        crate::rich_projection::manager().schema(),
        "A &amp;amp; https://example.com  next".into(),
    )
    .unwrap();
    let at = p.rich_position(p.source.find("example").unwrap()).unwrap();
    let link = crate::rich_links::target_at(&p.doc, at).unwrap();
    assert_eq!(link.validated_url().unwrap(), "https://example.com");
    assert!(link.label.is_none());
}

#[test]
fn continued_order_joins_the_real_previous_list() {
    replay(
        json!({"id":"Q-CONTINUED-ORDER","source":"1. old\n\n2.|next","steps":[
        {"text":" ","path":"doc/orderedList/listItem/paragraph","ruleText":"2. next"}],
        "final":"1. old\n\n2. next"}),
    );
    replay(
        json!({"id":"Q-CONTINUED-ORDER-RESUME","source":"1. old\n\n2.|next",
        "steps":[{"text":" "},{"undo":true,"path":"doc/paragraph","offset":3,"textContent":"2. next"},
                 {"text":"Q","textContent":"2. Qnext"}],
        "final":"1. old\n\n2.&#32;Qnext"}),
    );
}

#[test]
fn underline_has_reopenable_mark_and_an_exact_local_source_span() {
    replay(
        json!({"id":"Q-UNDERLINE-KEY","source":"A ‹猫 &amp; 犬› [原](dest 'title')",
        "steps":[{"key":"ctrl+u","ownUndo":true}],
        "final":"A <u>猫 &amp; 犬</u> [原](dest 'title')"}),
    );
    replay(
        json!({"id":"Q-UNDERLINE-TYPE","source":"A \\~猫 &amp; 犬| 末",
        "steps":[{"text":"~","textContent":"A 猫 & 犬 末"}],
        "final":"A <u>猫 &amp; 犬</u> 末"}),
    );
    replay(
        json!({"id":"Q-UNDERLINE-OFF","source":"A <u>‹猫 &amp; 犬›</u> 末",
        "steps":[{"key":"ctrl+u","ownUndo":true}],"final":"A 猫 &amp; 犬 末"}),
    );
}

#[test]
fn underline_leaves_code_escapes_and_other_html_owned_by_the_author() {
    use crate::rich_projection::{Projection, manager};
    let m = manager();
    for raw in [
        "A <u>不闭",
        "A <u></u> 邻",
        "A <u>中</u> <x>原</x>",
        "A <u class='a'>中</u>",
    ] {
        let p = Projection::parse(m.schema(), raw.into()).unwrap();
        assert!(p.blocks[0].opaque, "{raw}");
        assert_eq!(p.blocks[0].node.text_content(), raw);
    }
    let p = Projection::parse(m.schema(), r"A \<u> ~ `<u>` <u>**甲**</u>".into()).unwrap();
    let block = &p.blocks[0];
    assert!(!block.opaque);
    let node = block.node.last_child().unwrap();
    assert_eq!(node.text(), Some("甲"));
    assert!(node.marks().iter().any(|m| m.ty.name() == "underline"));
    assert!(node.marks().iter().any(|m| m.ty.name() == "bold"));
}

#[test]
fn toggle_tasks_respects_selected_items_and_preserves_source_spelling() {
    for (id, source, expected) in [
        (
            "task-single",
            "* [X] au|teur &amp; fin\n\nEND",
            "* [ ] auteur &amp; fin\n\nEND",
        ),
        (
            "task-range",
            "- [X] ‹un\n- [ ] deux›\n- [X] trois",
            "- [ ] un\n- [x] deux\n- [X] trois",
        ),
        (
            "task-nested",
            "* [ ] p‹arent\n  * [X] ch›ild\n* [ ] next",
            "* [x] parent\n  * [X] child\n* [ ] next",
        ),
        (
            "task-nested-caret",
            "* [ ] parent\n  * [X] ch|ild",
            "* [ ] parent\n  * [ ] child",
        ),
        (
            "task-multi-list",
            "* [ ] ‹aa\n\n---\n\n+ [X] bb›",
            "* [x] aa\n\n---\n\n+ [ ] bb",
        ),
    ] {
        replay(
            json!({"id":id,"source":source,"steps":[{"key":"ctrl+enter","ownUndo":true}],"final":expected}),
        );
    }
}
