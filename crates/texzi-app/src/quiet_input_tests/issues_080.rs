//! The editing defects of v0.8.0, one test for each issue. Every case runs in
//! the mounted editor with LF and CRLF, in the ordinary display and with the
//! active block shown as source. The replay saves, undoes, redoes and opens
//! the file again, and compares each state byte for byte.
//! The paste issues are in `rich_owner/paste/tests.rs`.
use super::{marked, run_case};
use crate::editor_owner::NativeView;
use nsh_base::editor::ExternalDocument;
use serde_json::{Value, json};
use std::rc::Rc;

struct Case<'a> {
    id: &'a str,
    before: &'a str,
    steps: Vec<Value>,
    tab_width: usize,
    /// Only for the display that has a place for every source position.
    live_only: bool,
}

impl Case<'_> {
    fn run(self) {
        let (source, (start, end)) = marked(self.before);
        let last = self
            .steps
            .iter()
            .rev()
            .find_map(|step| step["source"].as_str())
            .map_or_else(|| source.clone(), |after| marked(after).0);
        for live in [false, true] {
            for reverse in [false, true] {
                if reverse && start == end || self.live_only && !live {
                    continue;
                }
                let case = json!({
                    "id": format!("{}-live-{live}", self.id), "source": source,
                    "caretByte": start, "endByte": end, "reverseSelection": reverse,
                    "switchFromSource": true, "live": live, "tabWidth": self.tab_width,
                    "steps": self.steps, "final": last,
                });
                for eol in ["\n", "\r\n"] {
                    run_case(&case, eol);
                }
            }
        }
    }
}

/// Keys and the source that each one leaves, with its caret or selection.
fn keys(id: &str, before: &str, steps: &[(&str, &str)]) {
    keys_in(id, before, steps, false);
}

fn keys_in(id: &str, before: &str, steps: &[(&str, &str)], live_only: bool) {
    let mut last = marked(before).0;
    let steps = steps
        .iter()
        .map(|&(input, after)| {
            let edits = marked(after).0 != last;
            last = marked(after).0;
            let mut step = json!({"source": after, "save": true});
            // One key is one edit and one undo; a selection writes nothing.
            step[if edits { "ownUndo" } else { "unpublished" }] = true.into();
            match input.split_once(' ') {
                Some(("type", text)) => step["text"] = text.into(),
                Some(("run", id)) => step["command"] = id.into(),
                _ => step["key"] = input.into(),
            }
            step
        })
        .collect();
    Case {
        id,
        before,
        steps,
        tab_width: 2,
        live_only,
    }
    .run();
}

#[test]
fn issue_340_enter_beside_a_soft_break_writes_one_line_end() {
    for (before, after) in [
        ("A|\nB", "A\n\n|B"),
        ("A\n|B", "A\n\n|B"),
        ("A|\nB\n", "A\n\n|B\n"),
        ("甲|\n乙", "甲\n\n|乙"),
        ("甲\n|乙", "甲\n\n|乙"),
        ("一\n二|\n三\n四\n五\n六", "一\n二\n\n|三\n四\n五\n六"),
        ("**A**|\nB", "**A**\n\n|B"),
        // Where there is no soft break, Enter makes a paragraph as before.
        ("A|C\nB", "A\n\n|C\nB"),
        ("A\nB|", "A\nB\n\n|"),
        ("A|\n\nB", "A\n\n|\n\nB"),
    ] {
        keys("340", before, &[("enter", after)]);
    }
}

#[test]
fn issue_340_shift_enter_writes_one_line_end_in_the_shown_source() {
    run_case(
        &json!({
            "id":"340-soft", "source":"A|B", "live":true, "switchFromSource":true,
            "steps":[{"key":"shift+enter","source":"A\n|B","ownUndo":true,"save":true}],
            "final":"A\nB",
        }),
        // A text without any line end gets the one of the platform.
        "\r\n",
    );
}

#[test]
fn issue_256_enter_on_a_blank_line_and_in_a_list_adds_one_physical_line() {
    for (before, after) in [
        ("A\n|\nB", "A\n\n|\nB"),
        ("A\n\n|\n\nB", "A\n\n\n|\n\nB"),
        ("|\nA", "\n|\nA"),
        ("A\n\n|", "A\n\n\n|"),
        ("A\n\n\n\n|\nB", "A\n\n\n\n\n|\nB"),
    ] {
        keys_in("256-blank", before, &[("enter", after)], true);
    }
    for (before, after) in [
        ("- A\n- B|", "- A\n- B\n- |"),
        ("1. A\n2. B|\n\nQ", "1. A\n2. B\n3. |\n\nQ"),
    ] {
        keys("256", before, &[("enter", after)]);
    }
    keys(
        "256-indent",
        "- A\n- B|",
        &[("enter", "- A\n- B\n- |"), ("tab", "- A\n- B\n  - |")],
    );
    let tail = "\n\n尾段 __Keep__ &amp;";
    let at = |list: &str| format!("{list}{tail}");
    keys(
        "256-ordered",
        &at("1. 甲\n2. 乙|"),
        &[
            ("enter", &at("1. 甲\n2. 乙\n3. |")),
            ("tab", &at("1. 甲\n2. 乙\n   1. |")),
            ("shift+tab", &at("1. 甲\n2. 乙\n3. |")),
            ("type 丙", &at("1. 甲\n2. 乙\n3. 丙|")),
        ],
    );
}

#[test]
fn issue_256_deleting_the_text_of_a_child_keeps_its_marker() {
    keys(
        "256-empty",
        "- CD\n  - AB|",
        &[("backspace", "- CD\n  - A|"), ("backspace", "- CD\n  - |")],
    );
}

#[test]
fn issue_350_selected_items_move_together_with_their_children() {
    for (before, within, back) in [
        (
            "- A\n- ‹B\n- C›\n- D",
            "- A\n  - ‹B\n  - C›\n- D",
            "- A\n- ‹B\n- C›\n- D",
        ),
        (
            "- A\n- B‹B\n- C›C\n- D",
            "- A\n  - B‹B\n  - C›C\n- D",
            "- A\n- B‹B\n- C›C\n- D",
        ),
        (
            "1. A\n2. ‹B\n3. C›\n4. D",
            "1. A\n   1. ‹B\n   2. C›\n4. D",
            "1. A\n2. ‹B\n3. C›\n4. D",
        ),
        (
            "- [ ] A\n- [x] ‹B\n- [ ] C›\n- [ ] D",
            "- [ ] A\n  - [x] ‹B\n  - [ ] C›\n- [ ] D",
            "- [ ] A\n- [x] ‹B\n- [ ] C›\n- [ ] D",
        ),
        (
            "- A\n- ‹B\n  - x\n- C›\n  - y\n- D",
            "- A\n  - ‹B\n    - x\n  - C›\n    - y\n- D",
            "- A\n- ‹B\n  - x\n- C›\n  - y\n- D",
        ),
    ] {
        keys("350", before, &[("tab", within), ("shift+tab", back)]);
    }
}

#[test]
fn issue_350_a_move_without_a_parent_changes_nothing_and_says_so() {
    let source = "- ‹A\n- B›\n- C";
    run_case(
        &json!({
            "id":"350-first","source":source,"steps":[
                {"key":"tab","preserveEditorState":true,"statusContains":"列表"}
            ],"final":"- A\n- B\n- C",
        }),
        "\n",
    );
}

#[test]
fn issue_349_new_nesting_follows_the_tab_width_within_the_legal_range() {
    for (tab_width, before, after) in [
        (1, "- A\n- |B", "- A\n  - |B"),
        (2, "- A\n- |B", "- A\n  - |B"),
        (4, "- A\n- |B", "- A\n    - |B"),
        (2, "1. A\n2. |B", "1. A\n   1. |B"),
        (4, "1. A\n2. |B", "1. A\n    1. |B"),
    ] {
        Case {
            id: "349",
            before,
            steps: vec![json!({"key":"tab","source":after,"ownUndo":true,"save":true})],
            tab_width,
            live_only: false,
        }
        .run();
    }
}

#[test]
fn issue_324_an_item_with_following_siblings_moves_out() {
    for (before, after) in [
        ("- A\n  - |B\n  - C", "- A\n- |B\n  - C"),
        ("1. A\n   - |B\n   - C", "1. A\n2. |B\n   - C"),
        ("- A\n   - x\n   - |B\n   - C", "- A\n   - x\n- |B\n   - C"),
        (
            "- A\n    - x\n    - |B\n    - C",
            "- A\n    - x\n- |B\n    - C",
        ),
    ] {
        keys("324", before, &[("shift+tab", after)]);
    }
}

#[test]
fn issues_324_and_350_the_toolbar_makes_the_same_edits_as_the_keys() {
    for (before, after) in [
        ("- A\n  - B|\n  - C", "- A\n- B|\n  - C"),
        ("- A\n  - B|B\n  - C\n- D", "- A\n- B|B\n  - C\n- D"),
        ("1. A\n   - |B\n   - C", "1. A\n2. |B\n   - C"),
        ("- A\n  - ‹B\n  - C›\n- D", "- A\n- ‹B\n- C›\n- D"),
        ("1. A\n   1. ‹B\n   2. C›\n2. D", "1. A\n2. ‹B\n3. C›\n2. D"),
    ] {
        let run = format!("run {}", crate::rich_commands::OUTDENT_LIST);
        keys("324-toolbar", before, &[(&run, after)]);
    }
    let run = format!("run {}", crate::rich_commands::INDENT_LIST);
    keys(
        "350-toolbar",
        "- A\n- ‹B\n- C›\n- D",
        &[(&run, "- A\n  - ‹B\n  - C›\n- D")],
    );
}

#[test]
fn issue_323_the_last_character_of_a_tab_indented_child_can_go() {
    for (before, key, after) in [
        ("1. A\n\t1. |B", "delete", "1. A\n\t1. |"),
        ("1. A\n\t1. B|", "backspace", "1. A\n\t1. |"),
        ("- A\n\t- B|", "backspace", "- A\n\t- |"),
        (
            "1. A\n\t1. B\n\t2. CD|\n\t3. E\n2. F",
            "enter",
            "1. A\n\t1. B\n\t2. CD\n\t3. |\n\t3. E\n2. F",
        ),
        (
            "1. A\n\t1. B\n\t2. |CD\n\t3. E\n2. F",
            "enter",
            "1. A\n\t1. B\n\t2. \n\t3. |CD\n\t3. E\n2. F",
        ),
        (
            "1. A\n\t1. B\n\t2. CD|\n\t3. E\n2. F",
            "tab",
            "1. A\n\t1. B\n\t\t1. CD|\n\t3. E\n2. F",
        ),
    ] {
        keys("323", before, &[(key, after)]);
    }
}

#[test]
fn issue_322_delete_selects_the_next_list_visibly_and_then_removes_all_of_it() {
    for (before, selected, removed) in [
        (
            "P|\n1. A\n   - B\n2. C\n\nQ",
            "P\n‹1. A\n   - B\n2. C›\n\nQ",
            "P|\n\nQ",
        ),
        ("P|\n- A\n  - B", "P\n‹- A\n  - B›", "P|"),
        ("P|\n\n- A\n  - B", "P\n\n‹- A\n  - B›", "P|"),
    ] {
        keys("322", before, &[("delete", selected), ("delete", removed)]);
        keys(
            "322-backspace",
            before,
            &[("delete", selected), ("backspace", removed)],
        );
        let tail = marked(removed).0;
        let typed = format!("P\n\nZ|{}", &tail[1..]);
        keys(
            "322-type",
            before,
            &[("delete", selected), ("type Z", &typed)],
        );
    }
}

/// The plugins that handle a key in the ordinary display.
fn press(gate: &crate::rich_owner::ModeGate, key: &str) {
    let session = gate.session();
    let state = session.state();
    let event = nsh_base::rich_editor::state::KeyEvent::new(key);
    assert!(state.plugins().iter().any(|plugin| {
        plugin.handle_key_down(&state, &event, &mut |tr| session.dispatch(tr).unwrap())
    }));
    assert_eq!(gate.status.get(), "");
}

fn views(raw: &str) -> (Rc<NativeView>, Rc<crate::rich_owner::ModeGate>) {
    let source = NativeView::fixture(raw);
    let gate = crate::rich_owner::ModeGate::new(source.clone(), source.sibling().unwrap());
    (source, gate)
}

fn runtime(run: impl FnOnce()) {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    run();
}

#[test]
fn issue_322_the_selected_list_is_the_same_after_a_visit_to_the_source() {
    runtime(|| {
        let raw = "P\n1. A\n   - B\n2. C\n\nQ";
        let list = (2, raw.find("\n\nQ").unwrap());
        for live in [false, true] {
            let (source, gate) = views(raw);
            let at = source.snapshot().unwrap();
            source
                .select(at.revision, at.view_epoch, selection(1, 1))
                .unwrap();
            gate.set_live_source(live);
            gate.to_rich();
            press(&gate, "Delete");
            for _ in 0..2 {
                assert_eq!(
                    gate.selection_view().snapshot().unwrap().selections.ranges,
                    [list]
                );
                gate.to_source();
                gate.source_mounted();
                assert_eq!(source.snapshot().unwrap().selections.ranges, [list]);
                gate.to_rich();
                assert_eq!(gate.status.get(), "");
            }
            press(&gate, "Delete");
            assert_eq!(source.snapshot().unwrap().rope.to_string(), "P\n\nQ");
        }
    });
}

fn selection(anchor: usize, head: usize) -> nsh_base::editor::ExternalSelections {
    nsh_base::editor::ExternalSelections {
        primary: 0,
        ranges: vec![(anchor, head)],
    }
}

#[test]
fn issue_325_a_selected_word_ends_before_its_closing_mark() {
    use nsh_base::rich_editor::state::TextSelection;
    runtime(|| {
        for raw in [
            "_A_ B",
            "**A** B",
            "`A` B",
            "~~A~~ B",
            "[A](note.md) B",
            "**A**`B`",
            "***A*** B",
        ] {
            for (live, backward) in [(false, false), (false, true), (true, false), (true, true)] {
                let (source, gate) = views(raw);
                gate.set_live_source(live);
                gate.to_rich();
                let session = gate.session();
                let state = session.state();
                let (anchor, head) = if backward { (2, 1) } else { (1, 2) };
                let mut tr = state.tr();
                tr.set_selection(TextSelection::create(state.doc(), anchor, Some(head)));
                session.dispatch(tr).unwrap();
                gate.to_source();
                gate.source_mounted();
                assert_eq!(gate.status.get(), "", "{raw:?}");
                let at = raw.find('A').unwrap();
                let expected = if backward { (at + 1, at) } else { (at, at + 1) };
                let ranges = source.snapshot().unwrap().selections.ranges;
                assert_eq!(ranges, [expected], "{raw:?} live {live}");
            }
        }
    });
}

#[test]
fn issue_321_the_first_item_leaves_its_list_and_stays_in_the_quote() {
    for (before, after) in [
        ("P|\n\n> - A\n> - B\n\nQ", "P|\n\n> A\n> - B\n\nQ"),
        ("P|\n> - A\n> - B\n\nQ", "P|\n> A\n> - B\n\nQ"),
        ("P|\n\n> 1. A\n> 2. B\n\nQ", "P|\n\n> A\n>\n> 2. B\n\nQ"),
    ] {
        keys("321", before, &[("delete", after)]);
    }
}

#[test]
fn issue_320_a_quote_directly_below_text_opens() {
    for (before, after) in [
        ("P|\n> A", "P|\n\nA"),
        ("P|\n> A\n> B\n\nQ", "P|\n\nA\nB\n\nQ"),
        ("P|\n\n> A\n\nQ", "P|\n\nA\n\nQ"),
    ] {
        keys("320", before, &[("delete", after)]);
    }
}

#[test]
fn issue_319_enter_before_the_first_child_makes_an_empty_one() {
    for (before, after) in [
        ("- A\n  - |B", "- A\n\n  - \n  - |B"),
        ("* A\n  * |B", "* A\n\n  * \n  * |B"),
        ("+ A\n  + |B\n  + C", "+ A\n\n  + \n  + |B\n  + C"),
        ("3. A\n   - |B", "3. A\n\n   - \n   - |B"),
        ("- A\n\n  - |B", "- A\n\n  - \n  - |B"),
    ] {
        keys("319", before, &[("enter", after)]);
    }
}

#[test]
fn issue_318_an_item_that_was_not_edited_stays_an_item_for_every_reader() {
    for (before, key, after) in [
        ("1. A\n2. |B\n3. C", "backspace", "1. A\n\n|B\n\n3. C"),
        (
            "1) A\n2) |B\n3) C\n4) D",
            "backspace",
            "1) A\n\n|B\n\n3) C\n4) D",
        ),
        // Only the number 1 can follow text directly.
        ("P|\n1. A\n2. B\n\nQ", "delete", "P|\n\nA\n\n2. B\n\nQ"),
        ("P|\n1. A\n1. B\n\nQ", "delete", "P|\n\nA\n1. B\n\nQ"),
        // The children of a later item stay its children.
        (
            "1. A\n2. |B\n3. C\n   - D\n4. E",
            "backspace",
            "1. A\n\n|B\n\n3. C\n   - D\n4. E",
        ),
    ] {
        keys("318", before, &[(key, after)]);
    }
}

const NESTED: &str = "1. 这是1\n2. 这是2\n   1. 这是2-1\n   2. ¦\n   3. 这是2-3\n3. 这是3";

#[test]
fn issue_312_an_empty_item_between_others_goes_without_them() {
    let empty = NESTED.replace('¦', "|");
    keys(
        "312-nested",
        &empty,
        &[
            (
                "backspace",
                "1. 这是1\n2. 这是2\n   1. 这是2-1\n|\n   3. 这是2-3\n3. 这是3",
            ),
            // The line that is left goes with the next key.
            (
                "backspace",
                "1. 这是1\n2. 这是2\n   1. 这是2-1|\n   3. 这是2-3\n3. 这是3",
            ),
        ],
    );
    keys(
        "312-nested-enter",
        &empty,
        &[(
            "enter",
            "1. 这是1\n2. 这是2\n   1. 这是2-1\n3. |\n   1. 这是2-3\n3. 这是3",
        )],
    );
    for (before, after, gone) in [
        ("1. A\n2. |\n3. C", "1. A\n|\n3. C", "1. A|\n3. C"),
        ("- A\n- |\n- C", "- A\n|\n- C", "- A|\n- C"),
        (
            "- [ ] A\n- [ ] |\n- [ ] C",
            "- [ ] A\n|\n- [ ] C",
            "- [ ] A|\n- [ ] C",
        ),
        (
            "- [ ] A\n  - [ ] B\n  - [ ] |",
            "- [ ] A\n  - [ ] B\n- [ ] |",
            "- [ ] A\n  - [ ] B\n|",
        ),
    ] {
        for key in ["enter", "backspace"] {
            keys("312-exit", before, &[(key, after), ("backspace", gone)]);
        }
    }
}

#[test]
fn issue_312_the_text_of_a_parent_can_be_deleted_to_the_last_character() {
    for (before, after) in [
        ("1. A|\n   - B", "1. |\n   - B"),
        ("- A|\n  - B", "- |\n  - B"),
        ("- [ ] A|\n  - [ ] B", "- [ ] |\n  - [ ] B"),
        (
            "1. 这是1\n2. 这|\n   1. 这是2-1\n   2. 这是2-2\n3. 这是3",
            "1. 这是1\n2. |\n   1. 这是2-1\n   2. 这是2-2\n3. 这是3",
        ),
    ] {
        keys("312-parent", before, &[("backspace", after)]);
    }
}

#[test]
fn issue_312_indenting_and_returning_restores_the_numbers_every_time() {
    let there = "1. A\n   1. B|\n3. C";
    let back = "1. A\n2. B|\n3. C";
    keys(
        "312-loop",
        back,
        &[
            ("tab", there),
            ("shift+tab", back),
            ("tab", there),
            ("shift+tab", back),
            ("tab", there),
            ("shift+tab", back),
        ],
    );
    let list = |second: &str| NESTED.replace("   2. ¦", second);
    let (back, there) = (list("   2. 这是2-2|"), list("      1. 这是2-2|"));
    keys(
        "312-loop-nested",
        &back,
        &[
            ("tab", &there),
            ("shift+tab", &back),
            ("tab", &there),
            ("shift+tab", &back),
        ],
    );
}

#[test]
fn issue_312_two_enters_in_the_middle_make_an_item_and_leave_it() {
    for (before, item, left) in [
        (
            "1. A\n2. B|\n3. C",
            "1. A\n2. B\n3. |\n3. C",
            "1. A\n2. B\n|\n3. C",
        ),
        ("- A\n- B|\n- C", "- A\n- B\n- |\n- C", "- A\n- B\n|\n- C"),
        (
            "- [ ] A\n- [ ] B|\n- [ ] C",
            "- [ ] A\n- [ ] B\n- [ ] |\n- [ ] C",
            "- [ ] A\n- [ ] B\n|\n- [ ] C",
        ),
    ] {
        keys("312-twice", before, &[("enter", item), ("enter", left)]);
    }
}

#[test]
fn issue_312_a_nested_list_grows_from_three_lines_as_typed() {
    let list = |children: &str| format!("1. 这是1\n2. 这是2{children}\n3. 这是3");
    keys(
        "312-build",
        &list("|"),
        &[
            ("enter", &list("\n3. |")),
            ("tab", &list("\n   1. |")),
            ("type 甲", &list("\n   1. 甲|")),
            ("enter", &list("\n   1. 甲\n   2. |")),
            ("type 乙", &list("\n   1. 甲\n   2. 乙|")),
            ("backspace", &list("\n   1. 甲\n   2. |")),
            ("type 丙", &list("\n   1. 甲\n   2. 丙|")),
        ],
    );
}

#[test]
fn issue_336_blanks_around_inline_code_typed_at_the_end_of_a_line_stay() {
    let typed = |text: &str| -> Vec<Value> {
        text.chars()
            .map(|ch| json!({"text": ch.to_string()}))
            .collect()
    };
    for live in [false, true] {
        for (source, text, expected) in [
            ("前文| ", "`code` 后文", "前文`code` 后文 "),
            ("前文|", " `code` 后文", "前文 `code` 后文"),
            ("A`x`| ", "y", "A`x`y "),
            ("A`x`| ", " ", "A`x`  "),
            ("A`x`| ", " y", "A`x` y "),
            ("A*x*| ", " ", "A*x*  "),
            ("A**x**| ", " y", "A**x** y "),
            ("A| ", "`x` y", "A`x` y "),
        ] {
            let case = json!({
                "id": format!("336-live-{live}"), "source": source, "switchFromSource": true,
                "live": live, "steps": typed(text), "final": expected, "requiresEdit": true,
            });
            for eol in ["\n", "\r\n"] {
                run_case(&case, eol);
            }
        }
    }
}

#[test]
fn issue_60_typed_spaces_are_spaces_and_authored_entities_stay() {
    for live in [false, true] {
        for (source, text, expected) in [
            ("|", "QA中文 A B", "QA中文 A B"),
            ("甲|", "  乙", "甲  乙"),
            ("## 标|", " 题 尾", "## 标 题 尾"),
            ("- 项|", " 目 尾", "- 项 目 尾"),
            ("```\na|\n```", " b  c", "```\na b  c\n```"),
            ("A&#32;B|", " C", "A&#32;B C"),
        ] {
            let steps: Vec<_> = text
                .chars()
                .map(|ch| json!({"text": ch.to_string()}))
                .collect();
            let case = json!({
                "id": format!("60-live-{live}"), "source": source, "switchFromSource": true,
                "live": live, "steps": steps, "final": expected, "requiresEdit": true,
            });
            run_case(&case, "\r\n");
        }
    }
}

/// Six levels, a heading that closes with hashes, and four lines that only
/// look like headings.
const HEADINGS: &str = "# 一级\n\n## 二级\n\n### 三级\n\n#### 四级\n\n##### 五级\n\n\
    ###### 六级标题\n\n###### 六级标题 ######\n\n####### 七个井号\n\n######无空格\n\n\
    \\# 转义井号\n\n```text\n###### 文本\n```";

#[test]
fn issue_338_headings_end_at_six_for_every_reader() {
    let levels = [
        (1, "一级"),
        (2, "二级"),
        (3, "三级"),
        (4, "四级"),
        (5, "五级"),
        (6, "六级标题"),
        (6, "六级标题"),
    ];
    let texts = ["####### 七个井号", "######无空格", "# 转义井号"];

    let (outline, cut) = texzi_markdown::outline::extract(HEADINGS).unwrap();
    assert!(!cut);
    let outline: Vec<_> = outline
        .iter()
        .map(|entry| (entry.level, entry.title.as_str()))
        .collect();
    assert_eq!(outline, levels);

    runtime(|| {
        for live in [false, true] {
            let (source, gate) = views(HEADINGS);
            gate.set_live_source(live);
            gate.to_rich();
            let doc = gate.plain_model();
            let mut blocks = (0..doc.child_count()).map(|at| doc.child(at));
            for (level, title) in levels {
                let block = blocks.next().unwrap();
                assert_eq!(block.ty().name(), "heading");
                assert_eq!(
                    block.attrs().get("level").unwrap().as_u64(),
                    Some(level.into())
                );
                assert_eq!(block.text_content(), title);
            }
            for title in texts {
                let block = blocks.next().unwrap();
                assert_eq!(block.ty().name(), "paragraph");
                assert_eq!(block.text_content(), title);
            }
            let code = blocks.next().unwrap();
            assert_eq!(code.ty().name(), "codeBlock");
            assert_eq!(code.text_content(), "###### 文本");
            gate.to_source();
            gate.source_mounted();
            let shown = source.snapshot().unwrap();
            assert_eq!(
                (shown.revision, shown.rope.to_string()),
                (0, HEADINGS.into())
            );
        }
    });

    for eol in ["\n", "\r\n"] {
        let (markdown, _) = super::copied_as_markdown(HEADINGS, eol);
        assert_eq!(markdown.replace("\r\n", "\n"), HEADINGS);
        // From the text of the first heading to the text of the code.
        let inside = &HEADINGS[2..HEADINGS.len() - 4];
        let (_, html) = super::copied(&format!("# ‹{inside}›\n```"), eol);
        for (level, count) in [(1, 1), (2, 1), (3, 1), (4, 1), (5, 1), (6, 2), (7, 0)] {
            assert_eq!(html.matches(&format!("<h{level}")).count(), count, "{html}");
        }
        for title in texts {
            assert!(html.contains(title), "{html}");
        }
    }
}

#[test]
fn issue_338_text_with_seven_hashes_is_never_rewritten() {
    for (before, after) in [
        ("###### 六级|\n\n尾", "###### 六级字|\n\n尾"),
        ("###### 六级| ######\n\n尾", "###### 六级字| ######\n\n尾"),
        ("####### 七个|\n\n尾", "####### 七个字|\n\n尾"),
        ("######无空格|\n\n尾", "######无空格字|\n\n尾"),
        ("\\# 转义|\n\n尾", "\\# 转义字|\n\n尾"),
        ("```text\n###### 文本|\n```", "```text\n###### 文本字|\n```"),
    ] {
        keys("338", before, &[("type 字", after)]);
    }
    // Typed one by one, seven hashes and a blank make a paragraph.
    let mut line = String::new();
    let steps: Vec<_> = "####### 七"
        .chars()
        .map(|ch| {
            line.push(ch);
            json!({"text": ch.to_string(), "source": format!("{line}|\n\n尾")})
        })
        .collect();
    Case {
        id: "338-typed",
        before: "|\n\n尾",
        steps,
        tab_width: 2,
        live_only: true,
    }
    .run();
}
