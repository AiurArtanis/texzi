use super::{Projection, manager};
use crate::quiet_input_tests::run_case;
use serde_json::{Value, json};

const HEADING: &str = "标题\n====";
const NEIGHBOR: &str =
    "QA-tail __guard__ &amp; [neighbour][keep]\n\n[keep]: ./guard.md 'original spelling'\n";

fn enter(position: usize) -> Value {
    json!({"key":"enter", "ownUndo":true, "path":"doc/paragraph",
        "offset":0, "selection":[position, position], "save":true})
}

fn history(undo: bool, path: &str, offset: usize, position: usize) -> Value {
    json!({"undo":undo, "path":path, "offset":offset,
        "selection":[position, position], "save":true})
}

fn check_disk(id: &str, gap: &str, neighbor: &str, steps: Vec<Value>, inserted: &str) {
    let case = json!({
        "id":id, "source":format!("{HEADING}\n{gap}\n{neighbor}"),
        "caretByte":"标题".len(), "bom":true, "steps":steps, "requiresEdit":true,
        "untouchedSuffix":neighbor, "final":format!("{HEADING}\n{gap}\n{inserted}{neighbor}")
    });
    for eol in ["\n", "\r\n"] {
        run_case(&case, eol);
    }
}

#[test]
fn setext_enter_keeps_authored_separator_and_neighbor_on_disk() {
    for (name, gap) in [("clean", ""), ("spaces", "  "), ("tab", "\t")] {
        check_disk(
            &format!("setext-{name}-enter"),
            gap,
            NEIGHBOR,
            vec![
                enter(5),
                history(true, "doc/heading", 2, 3),
                history(false, "doc/paragraph", 0, 5),
            ],
            "\n\n",
        );
    }
}

#[test]
fn three_enters_and_typing_restore_each_source_and_selection() {
    for (name, gap) in [("clean", ""), ("spaces", "  "), ("tab", "\t")] {
        let mut steps = vec![enter(5), enter(7), enter(9)];
        steps.push(json!({"text":"续Q", "ownUndo":true, "path":"doc/paragraph",
            "offset":2, "selection":[9,9], "textContent":"续Q", "save":true}));
        for position in [9, 7, 5] {
            steps.push(history(true, "doc/paragraph", 0, position));
        }
        steps.push(history(true, "doc/heading", 2, 3));
        for position in [5, 7, 9] {
            steps.push(history(false, "doc/paragraph", 0, position));
        }
        steps.push(history(false, "doc/paragraph", 2, 9));
        check_disk(
            &format!("setext-{name}-three-then-type"),
            gap,
            NEIGHBOR,
            steps,
            // #256: each further Enter added a single line.
            "\n\n续Q\n\n",
        );
    }
}

#[test]
fn enter_preserves_one_to_three_spaces_on_a_following_atx_or_setext_heading() {
    for width in 1..=3 {
        let indent = " ".repeat(width);
        for (name, next) in [
            ("atx", format!("{indent}# 邻标题 ###")),
            ("setext", format!("{indent}邻标题\n{indent}-----")),
        ] {
            let neighbor = format!("{next}\n\n{NEIGHBOR}");
            check_disk(
                &format!("setext-before-{name}-{width}"),
                "",
                &neighbor,
                vec![enter(5)],
                "\n\n",
            );
        }
    }
}

#[test]
fn empty_caret_anchors_map_to_physical_lines_between_the_two_headings() {
    let editor = manager();
    for gap in ["", "  ", "\t"] {
        let prefix = format!("{HEADING}\n{gap}\n");
        let raw = format!("{prefix}\n\n\n\n\n\n   # 邻标题 ###\n");
        let projection = Projection::parse(editor.schema(), raw.clone()).unwrap();
        assert_eq!(projection.blocks.len(), 5);
        let line = |byte: usize| raw[..byte].bytes().filter(|&b| b == b'\n').count() + 1;
        assert_eq!(
            projection
                .blocks
                .iter()
                .map(|b| line(b.source.start))
                .collect::<Vec<_>>(),
            [1, 4, 6, 8, 10],
            "gutter source rows for {gap:?}"
        );
        for (i, rich) in [5, 7, 9].into_iter().enumerate() {
            let block = &projection.blocks[i + 1];
            let byte = prefix.len() + 2 * i;
            assert_eq!(block.node.ty().name(), "paragraph");
            assert_eq!(block.node.content().size(), 0);
            assert_eq!(block.source, byte..byte);
            assert_eq!(projection.rich_position(byte), Some(rich));
            assert_eq!(projection.source_position(rich), Some(byte));
        }
    }
}

#[test]
fn deleting_padded_text_leaves_the_empty_paragraph_editable() {
    for source in [
        "  ‹AB›\n\n__尾__",
        "  ‹AB›  \n\n__尾__ &amp;\n",
        "__前__ &amp;\n\n  ‹AB›  \n\n__尾__ &amp;\n",
        "__前__ &amp;\n\n  ‹AB›  ",
        "  ‹AB›\t\n\t\n尾\n",
        "  ‹AB›  \n\n\n尾\n",
        "__前__ &amp;\n\n  ‹AB›  \n",
        "  ‹AB›  \n\n\n\n尾\n",
    ] {
        let cleared = source.replace("‹AB›", "");
        let at = source.find("  ‹AB›").unwrap();
        // The blanks around the text stay where they are.
        let resumed = source.replace("‹AB›", "Ω");
        let line = cleared[at..].lines().next().unwrap();
        for eol in ["\n", "\r\n"] {
            run_case(
                &json!({
                    "id":"delete-padded-and-resume", "source":source, "bom":true,
                    "exactKeySequence":true, "reverseSelection":eol == "\r\n",
                    "steps":[
                        {"key":"delete","ownUndo":true,"save":true,"raw":cleared,
                         "path":"doc/paragraph","offset":2,"textContent":line},
                        {"text":"Ω","ownUndo":true,"save":true,"raw":resumed,
                         "path":"doc/paragraph","offset":1,"textContent":"Ω"}
                    ],
                    "final":resumed
                }),
                eol,
            );
        }
    }
}

#[test]
fn ordinary_padded_separators_are_still_layout_only() {
    let editor = manager();
    for gap in ["\n  \n", "\n\t\n", "\n  \n\t\n", "\n\t\n  \n\t\n", "\n\n  "] {
        let raw = format!("前{gap}后");
        let projection = Projection::parse(editor.schema(), raw).unwrap();
        assert_eq!(projection.blocks.len(), 2, "{gap:?}");
        assert_eq!(projection.doc.text_content(), "前后");
    }
}

#[test]
fn selected_first_line_keeps_the_two_original_different_line_endings() {
    run_case(
        &json!({
            "id":"S141-mixed-delete", "source":"‹AB›\nCD\nEF",
            "originalDisk":"AB\r\nCD\nEF", "finalDisk":"\r\nCD\nEF",
            "exactKeySequence":true,
            "steps":[{"key":"delete","raw":"\nCD\nEF","ownUndo":true,
                "offset":0,"textContent":"CD\nEF","selection":[1,1]}]
        }),
        "mixed",
    );
}

#[test]
fn layout_only_separators_preserve_the_two_real_blocks() {
    let editor = manager();
    for (before, kind) in [(HEADING, "heading"), ("普通正文", "paragraph")] {
        for gap in ["\n", "\n\n", "\n  \n", "\n  \n\t\n", "\n\t\n  \n\t\n"] {
            let raw = format!("{before}{gap}   # 邻标题 ###");
            let projection = Projection::parse(editor.schema(), raw.clone()).unwrap();
            let [first, next] = projection.blocks.as_slice() else {
                panic!("layout-only {before:?}/{gap:?} gained an editable block");
            };
            assert_eq!(first.node.ty().name(), kind);
            assert_eq!(next.node.ty().name(), "heading");
            assert_eq!(next.node.attrs()["level"], 1);
            assert_eq!(next.node.text_content(), "邻标题");
            let byte = raw.find("邻标题").unwrap();
            let rich = projection.rich_position(byte).unwrap();
            assert_eq!(projection.source_position(rich), Some(byte));
        }
    }
}

#[test]
fn one_spare_line_between_two_blocks_is_a_row_with_its_own_byte() {
    let editor = manager();
    for before in [HEADING, "普通正文"] {
        let raw = format!("{before}\n\n\n   # 邻标题 ###");
        let projection = Projection::parse(editor.schema(), raw).unwrap();
        let [_, row, _] = projection.blocks.as_slice() else {
            panic!("{before:?}");
        };
        let byte = before.len() + 1;
        assert_eq!(row.source, byte..byte);
        let rich = projection.rich_position(byte).unwrap();
        assert_eq!(projection.source_position(rich), Some(byte));
    }
}

#[test]
fn mixed_eol_keeps_every_physical_checkpoint_through_enter_undo_and_redo() {
    // CRLF is dominant for inserted line endings. The untouched neighbor also
    // contains LF and CR, and has no terminal newline.
    const PREFIX: &str = "\u{feff}标题\r\n====\r\n  \r\n";
    const NEIGHBOR_DISK: &str = "   # 邻标题 ###\n\n邻文 __guard__ &amp;\r[keep]: ./guard.md";
    let disk = |depth: usize| {
        let lines = if depth == 0 { 0 } else { depth + 1 };
        format!("{PREFIX}{}{NEIGHBOR_DISK}", "\r\n".repeat(lines))
    };
    let original = disk(0);
    let source = original
        .strip_prefix('\u{feff}')
        .unwrap()
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    for count in [1, 3] {
        let mut steps = Vec::new();
        let mut stage_disks = serde_json::Map::new();
        let mut push = |action, depth| {
            steps.push(action);
            stage_disks.insert(format!("step-{}-save", steps.len()), json!(disk(depth)));
        };
        for depth in 1..=count {
            push(enter(3 + 2 * depth), depth);
        }
        for depth in (0..count).rev() {
            let action = if depth == 0 {
                history(true, "doc/heading", 2, 3)
            } else {
                history(true, "doc/paragraph", 0, 3 + 2 * depth)
            };
            push(action, depth);
        }
        for depth in 1..=count {
            push(history(false, "doc/paragraph", 0, 3 + 2 * depth), depth);
        }
        stage_disks.insert("save-final".into(), json!(disk(count)));
        for depth in 0..count {
            stage_disks.insert(format!("undo-{depth}"), json!(disk(depth)));
        }
        for depth in 1..=count {
            stage_disks.insert(format!("redo-{depth}"), json!(disk(depth)));
        }
        run_case(
            &json!({
                "id":format!("setext-author-gap-mixed-{count}"),
                "source":source, "caretByte":"标题".len(), "originalDisk":original,
                "finalDisk":disk(count), "stageDisks":stage_disks, "steps":steps,
                "requiresEdit":true
            }),
            "mixed",
        );
    }
}

#[test]
fn backspace_after_heading_enter_restores_authored_gap_and_heading_caret() {
    for (id, heading, gap, eol, last_eol) in [
        ("spaces-lf", HEADING, "  ", "\n", "\n"),
        ("spaces-crlf", HEADING, "  ", "\r\n", "\r\n"),
        ("spaces-mixed", HEADING, "  ", "\r\n", "\n"),
        ("tab-lf", HEADING, "\t", "\n", "\n"),
        ("tab-crlf", HEADING, "\t", "\r\n", "\r\n"),
        ("tab-mixed", HEADING, "\t", "\r\n", "\n"),
        ("atx-closing", "## 标题 ###", "  ", "\r\n", "\n"),
    ] {
        let disk_prefix = format!("\u{feff}{}{eol}{gap}{eol}", heading.replace('\n', eol));
        let disk_suffix = NEIGHBOR.trim_end_matches('\n').replace('\n', eol) + last_eol;
        let original = format!("{disk_prefix}{disk_suffix}");
        let split = format!("{disk_prefix}{eol}{eol}{disk_suffix}");
        let case = json!({
            "id":format!("heading-gap-backspace-{id}"), "source":format!("{heading}\n{gap}\n{NEIGHBOR}"),
            "caretByte":heading.find("标题").unwrap() + "标题".len(), "originalDisk":original,
            "untouchedSuffix":NEIGHBOR, "finalDisk":original, "steps":[
                enter(5), {"key":"backspace","ownUndo":true,"save":true,"path":"doc/heading",
                    "textContent":"标题","offset":2,"selection":[3,3]},
                history(true, "doc/paragraph", 0, 5), history(false, "doc/heading", 2, 3)
            ],
            "stageDisks":{
                "step-1-save":split, "step-2-save":original, "step-3-save":split, "step-4-save":original,
                "save-final":original, "undo-1":split, "undo-0":original, "redo-1":split, "redo-2":original
            }
        });
        run_case(&case, if eol == last_eol { eol } else { "mixed" });
    }
}

#[test]
fn editing_one_empty_paragraph_preserves_other_line_ending_origins() {
    const HEAD: &str = "\u{feff}标题\r\n====\r\n  \r\n";
    const TAIL: &str = "# 邻\r\n\r\n尾";
    for (id, existing, split_at) in [
        ("SE-existing-spare", "\n", Some(3)),
        ("SE-existing-one", "\n\n", Some(3)),
        ("SE-existing-two", "\n\n\n\n", Some(3)),
        ("SE-existing-delete-second", "\n\n\r\n\r\n", None),
        ("SE-existing-split-first", "\n\n\r\n\r\n", Some(5)),
    ] {
        let original = format!("{HEAD}{existing}{TAIL}");
        let source = original
            .strip_prefix('\u{feff}')
            .unwrap()
            .replace("\r\n", "\n");
        let projection = Projection::parse(manager().schema(), source.clone()).unwrap();
        let (caret, steps, final_disk, stages) = if let Some(pos) = split_at {
            let (byte, path, offset) = if pos == 3 {
                ("标题".len(), "doc/heading", 2)
            } else {
                ("标题\n====\n  \n".len(), "doc/paragraph", 0)
            };
            assert_eq!(projection.rich_position(byte), Some(pos));
            assert_eq!(projection.source_position(pos), Some(byte));
            // On a row that exists already, Enter adds one more line.
            let lines = if pos == 3 { "\r\n\r\n" } else { "\r\n" };
            let split = format!("{HEAD}{lines}{existing}{TAIL}");
            let steps = json!([enter(pos + 2), {"key":"backspace","ownUndo":true,"save":true,
                "path":path,"offset":offset,"selection":[pos,pos]}, history(true,"doc/paragraph",0,pos+2),
                history(false,path,offset,pos)]);
            let stages = json!({"step-1-save":split,"step-2-save":original,"step-3-save":split,
                "step-4-save":original,"save-final":original,"undo-1":split,"undo-0":original,
                "redo-1":split,"redo-2":original});
            (byte, steps, original.clone(), stages)
        } else {
            let caret = "标题\n====\n  \n\n\n".len();
            assert_eq!(projection.rich_position(caret), Some(7));
            assert_eq!(projection.source_position(7), Some(caret));
            // NSH join_maybe_clear deletes the empty node *before* the cut.
            // Its LF pair goes away; the second node keeps its CRLF pair.
            let joined = format!("{HEAD}\r\n\r\n{TAIL}");
            let steps = json!([{"key":"backspace","ownUndo":true,"save":true,
                "path":"doc/paragraph","offset":0,"selection":[5,5]}, history(true,"doc/paragraph",0,7),
                history(false,"doc/paragraph",0,5)]);
            let stages = json!({"step-1-save":joined,"step-2-save":original,"step-3-save":joined,
                "save-final":joined,"undo-0":original,"redo-1":joined});
            (caret, steps, joined, stages)
        };
        run_case(
            &json!({"id":id,"source":source,"caretByte":caret,"originalDisk":original,
                "steps":steps,"finalDisk":final_disk,"stageDisks":stages}),
            "mixed",
        );
    }
}

#[test]
fn select_all_clears_one_soft_paragraph_and_can_resume_after_save() {
    for eol in ["\n", "\r\n"] {
        run_case(
            &json!({
                "id":"sole-soft-delete", "source":"L|M\nNR", "requiresEdit":true,
                "steps":[
                    {"key":"ctrl+a","selection":[1,6],"unpublished":true},
                    {"key":"delete","raw":"","selection":[1,1],"ownUndo":true,"save":true},
                    {"text":"Ω","raw":"Ω","selection":[2,2],"ownUndo":true,"save":true}
                ],"final":"Ω"
            }),
            eol,
        );
        for reverse in [false, true] {
            run_case(
                &json!({
                    "id":"selected-soft-delete", "source":"‹中𠀀\ne\u{301}乙›\n",
                    "reverseSelection":reverse,"exactKeySequence":true,"bom":true,
                    "steps":[{"key":"delete","raw":"\n","textContent":"","ownUndo":true,"save":true}],
                    "final":"\n"
                }),
                eol,
            );
        }
        run_case(
            &json!({
                "id":"selected-soft-neighbors","source":"__prev__\n\nL|M\nNR\n\nTail &amp;\n",
                "bom":true,"steps":[
                    {"key":"ctrl+a","selection":[7,12],"unpublished":true},
                    {"key":"delete","raw":"__prev__\n\n\n\nTail &amp;\n","ownUndo":true,"save":true},
                    {"text":"Ω","ownUndo":true}
                ],"final":"__prev__\n\nΩ\n\nTail &amp;\n"
            }),
            eol,
        );
    }
}

#[test]
fn a_soft_paragraph_clear_requires_exact_literal_text_selection() {
    use nsh_base::rich_editor::state::{EditorState, EditorStateConfig, TextSelection};

    let schema = manager().schema().clone();
    for (raw, authorized) in [
        ("LM\nNR", true),
        ("LM  \nNR", false),
        ("LM\\\nNR", false),
        ("LM &amp;\nNR", false),
        ("**LM\nNR**", false),
        ("LM\nNR\n====", false),
        ("```\nLM\nNR\n```", false),
    ] {
        let p = Projection::parse(&schema, raw.to_owned()).unwrap();
        let end = p.doc.child(0).node_size() - 1;
        let selection = TextSelection::create(&p.doc, 1, Some(end));
        let old = EditorState::create(
            EditorStateConfig::new(schema.clone())
                .doc(p.doc.clone())
                .selection(selection),
        )
        .unwrap();
        let mut deletion = old.tr();
        deletion.delete_selection();
        let owned = p.selected_body(&old, &mut deletion);
        if authorized {
            assert_eq!(owned, Some(0..raw.len()));
            let mut partial = old.tr();
            partial.delete(1, end - 1).unwrap();
            assert!(p.selected_body(&old, &mut partial).is_none());
            deletion.set_meta("composition", true.into());
            assert!(p.selected_body(&old, &mut deletion).is_none());
        } else {
            assert!(owned.is_none(), "{raw:?}");
        }
    }
}
