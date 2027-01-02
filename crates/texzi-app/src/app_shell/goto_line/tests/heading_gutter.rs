use super::*;

#[path = "draft_routes.rs"]
mod draft_routes;

fn assert_painted_marks(view: &Mounted, expected: &[(u32, u32)]) {
    let actual = view
        .gutter_descriptions
        .iter()
        .filter_map(|(id, description)| {
            let frame = view.core.measure(*id)?.frame;
            (frame.size.width > px(0.0) && frame.size.height > px(0.0))
                .then(|| (view.drawn_text[id].clone(), description.clone()))
        })
        .collect::<BTreeSet<_>>();
    let wanted = expected
        .iter()
        .map(|(_, source)| (source.to_string(), format!("源码第 {source} 行")))
        .collect::<BTreeSet<_>>();
    assert_eq!(actual, wanted);
}

#[test]
fn wrapped_paragraphs_draw_only_their_first_source_line_across_edits_and_reopen() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let long = "wrap ".repeat(45);
    let raw = format!("AB\ncontinued\n\n{long}last\nline 5\nline 6\n\nTail");
    // #330: Shift+Enter writes one line feed and nothing else.
    let edited = raw.replacen("AB", "A\nB", 1);
    let file = FixtureFile::new(&raw);
    let before = [(1, 1), (2, 4), (3, 8)];
    let after = [(1, 1), (2, 5), (3, 9)];
    {
        let (mut view, shell, doc) = mount(&file.0, &runtime);
        jump(&mut view, &doc, "1:2", 1);
        assert_painted_marks(&view, &before);
        for (key, text, marks) in [
            ("shift+enter", &edited, &after),
            ("ctrl+z", &raw, &before),
            ("ctrl+y", &edited, &after),
        ] {
            view.key_in(key, true);
            assert_eq!(body_bytes(&mut view, &doc), text.as_bytes());
            assert_painted_marks(&view, marks);
            eprintln!("101 {key} {marks:?}");
        }
        save(&mut view, &shell, &doc, &file.0, &edited);
    }
    let (mut view, _, doc) = mount(&file.0, &runtime);
    jump(&mut view, &doc, "9:1", edited.find("Tail").unwrap());
    assert_painted_marks(&view, &after);
    assert_eq!(history(&doc), (0, 0));
}

#[test]
fn heading_enter_draws_source_numbers_and_keeps_the_next_fold_number() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let original = "# A\n\nchild\n\n# B\n\nend";
    let file = FixtureFile::new(original);
    let (mut mounted, _, doc) = mount(&file.0, &runtime);
    jump(&mut mounted, &doc, "1:4", 3);
    assert_painted_marks(&mounted, &[(1, 1), (2, 3), (3, 5), (4, 7)]);
    mounted.key_in("enter", true);
    mounted.key_in("enter", true);
    // #256: the second Enter adds a single line below the first new row.
    let expanded = [(1, 1), (2, 3), (3, 4), (4, 6), (5, 8), (6, 10)];
    assert_painted_marks(&mounted, &expanded);
    mounted.click("折叠正文 · A");
    assert_painted_marks(&mounted, &[(1, 1), (5, 8), (6, 10)]);
    mounted.click("展开正文 · A");
    assert_painted_marks(&mounted, &expanded);
    assert_eq!(history(&doc), (2, 0));
    assert_eq!(fs::read(&file.0).unwrap(), original.as_bytes());
}

fn last_marks(mounted: &mut Mounted, doc: &Rc<Document>, skip: usize) -> Vec<(u32, u32)> {
    let doc = doc.clone();
    observe(mounted, move || {
        let (count, marks) = doc.gate.source_line_marks();
        assert_eq!(count, marks.iter().map(|m| m.line).max().unwrap_or(0));
        marks
            .iter()
            .enumerate()
            .skip(skip)
            .map(|(index, mark)| ((index + 1) as u32, mark.line))
            .collect()
    })
}

#[test]
fn setext_gutter_tracks_saved_edits_folds_and_the_other_groups_physical_goto() {
    // Same author bytes as authored_gap_tests::mixed_eol_keeps_every_physical_checkpoint_through_enter_undo_and_redo.
    const PREFIX: &str = "\u{feff}标题\r\n====\r\n  \r\n";
    const TAIL: &str = "   # 邻标题 ###\n\n邻文 __guard__ &amp;\r[keep]: ./guard.md";
    // #256: the first Enter makes a row and its separator, each further one a
    // single line. The rows stay as they are while the caret is among them.
    let rows = |depth: u32| {
        let next = if depth == 0 { 4 } else { 5 + depth };
        let mut rows = vec![(1, 1)];
        rows.extend((0..depth).map(|i| (2 + i, 4 + i)));
        rows.extend([(2 + depth, next), (3 + depth, next + 2)]);
        rows
    };
    // Without a caret there, four blank lines show two rows.
    const ROWS: &[(u32, u32)] = &[(1, 1), (2, 4), (3, 6), (4, 8), (5, 10)];
    let disk = |depth: usize| {
        let lines = if depth == 0 { 0 } else { depth + 1 };
        format!("{PREFIX}{}{TAIL}", "\r\n".repeat(lines))
    };
    let heading_end = "标题".len();
    let first_blank = "标题\n====\n  \n".len();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let file = FixtureFile::new(&disk(0));

    {
        let (mut mounted, shell, doc) = mount(&file.0, &runtime);
        jump(&mut mounted, &doc, "1:3", heading_end);
        assert_caret(&mut mounted, &doc, heading_end, &["doc", "heading"]);
        assert_painted_marks(&mounted, &rows(0));
        for (key, depth, depths) in [
            ("enter", 1, (1, 0)),
            ("backspace", 0, (2, 0)),
            ("ctrl+z", 1, (1, 1)),
            ("ctrl+y", 0, (2, 0)),
            ("ctrl+z", 1, (1, 1)),
            ("ctrl+z", 0, (0, 2)),
            ("enter", 1, (1, 0)),
            ("enter", 2, (2, 0)),
            ("enter", 3, (3, 0)),
            ("ctrl+z", 2, (2, 1)),
            ("ctrl+z", 1, (1, 2)),
            ("ctrl+z", 0, (0, 3)),
            ("ctrl+y", 1, (1, 2)),
            ("ctrl+y", 2, (2, 1)),
            ("ctrl+y", 3, (3, 0)),
        ] {
            mounted.key_in(key, true);
            assert_eq!(history(&doc), depths, "{key} at depth {depth}");
            if depth == 0 {
                assert_caret(&mut mounted, &doc, heading_end, &["doc", "heading"]);
            } else {
                assert_caret(
                    &mut mounted,
                    &doc,
                    first_blank + depth - 1,
                    &["doc", "paragraph"],
                );
            }
            let painted = rows(depth as u32);
            assert_painted_marks(&mounted, &painted);
            save(&mut mounted, &shell, &doc, &file.0, &disk(depth));
            println!(
                "{key}: painted {painted:?}, history {depths:?}, {} disk bytes",
                disk(depth).len()
            );
        }
        mounted.click("折叠正文 · 标题");
        assert_painted_marks(&mounted, &[ROWS[0], ROWS[3], ROWS[4]]);
        assert_caret(&mut mounted, &doc, heading_end, &["doc", "heading"]);
        mounted.click("展开正文 · 标题");
        assert_painted_marks(&mounted, ROWS);
        assert_caret(&mut mounted, &doc, heading_end, &["doc", "heading"]);
        assert_eq!(history(&doc), (3, 0));
        assert_eq!(fs::read(&file.0).unwrap(), disk(3).as_bytes());
    }

    let (mut mounted, shell, left) = mount(&file.0, &runtime);
    jump(&mut mounted, &left, "6:1", first_blank + 2);
    assert_caret(&mut mounted, &left, first_blank + 2, &["doc", "paragraph"]);
    assert_painted_marks(&mounted, ROWS);
    let active = shell.clone();
    let first = left.clone();
    let right = observe(&mut mounted, move || {
        let right = active.mount_split(&first, false).unwrap();
        active.focus_group(2);
        right
    });
    mounted.pump();
    mounted.key_in("ctrl+g", true);
    assert!(mounted.node(INPUT).is_some());
    mounted.input_event(EventKind::SubmitEditing, "8:6");
    assert!(mounted.node(INPUT).is_none());
    let neighbor = first_blank + 4 + "   # ".len();
    assert_eq!(
        right.source.snapshot().unwrap().selections.ranges,
        [(neighbor, neighbor)]
    );
    assert_caret(&mut mounted, &left, first_blank + 2, &["doc", "paragraph"]);
    assert_painted_marks(&mounted, ROWS);
    assert_eq!(history(&left), (0, 0));
    assert_eq!(fs::read(&file.0).unwrap(), disk(3).as_bytes());
}

#[test]
fn heading_enter_has_one_rich_row_per_key_and_keeps_physical_goto_in_the_other_group() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let prefix = "- item\n".repeat(224);
    let heading = format!("{prefix}### Heading");
    let tail = "Neighbor &amp; final";
    let raw = format!("{heading}\n\n{tail}");
    let original = raw.replace('\n', "\r\n");
    let file = FixtureFile::new(&original);
    let (mut mounted, shell, doc) = mount(&file.0, &runtime);
    jump(&mut mounted, &doc, "225:12", heading.len());
    assert_eq!(
        last_marks(&mut mounted, &doc, 224),
        [(225, 225), (226, 227)]
    );

    // #256: two lines for the first Enter, one for each further Enter.
    let changed = format!("{heading}{}{tail}", "\n".repeat(6));
    for n in 1..=3 {
        mounted.key_in("enter", true);
        let mut pairs = vec![(225, 225)];
        pairs.extend((0..n).map(|i| (226 + i, 227 + i)));
        pairs.push((226 + n, 228 + n));
        assert_eq!(last_marks(&mut mounted, &doc, 224), pairs);
        assert_eq!(history(&doc), (n as usize, 0));
    }
    save(
        &mut mounted,
        &shell,
        &doc,
        &file.0,
        &changed.replace('\n', "\r\n"),
    );
    for _ in 0..3 {
        mounted.key_in("ctrl+z", true);
    }
    save(&mut mounted, &shell, &doc, &file.0, &original);
    assert_eq!(
        last_marks(&mut mounted, &doc, 224),
        [(225, 225), (226, 227)]
    );
    for _ in 0..3 {
        mounted.key_in("ctrl+y", true);
    }
    save(
        &mut mounted,
        &shell,
        &doc,
        &file.0,
        &changed.replace('\n', "\r\n"),
    );
    drop(mounted);

    let (mut mounted, shell, left) = mount(&file.0, &runtime);
    jump(&mut mounted, &left, "225:12", heading.len());
    // Five blank lines show two rows where the caret is not among them.
    let expected = [(225, 225), (226, 227), (227, 229), (228, 231)];
    assert_eq!(last_marks(&mut mounted, &left, 224), expected);

    let active = shell.clone();
    let first = left.clone();
    let right = observe(&mut mounted, move || {
        let right = active.mount_split(&first, false).unwrap();
        active.focus_group(2);
        right
    });
    mounted.pump();
    mounted.key_in("ctrl+g", true);
    mounted.input_event(EventKind::SubmitEditing, "231:1");
    assert_eq!(
        right.source.snapshot().unwrap().selections.ranges,
        [(changed.find(tail).unwrap(), changed.find(tail).unwrap())]
    );
    assert_eq!(last_marks(&mut mounted, &left, 224), expected);
    assert_caret(&mut mounted, &left, heading.len(), &["doc", "heading"]);
    assert_eq!(history(&left), (0, 0));
    assert_eq!(
        fs::read(file.0.as_path()).unwrap(),
        changed.replace('\n', "\r\n").as_bytes()
    );
}

#[test]
fn list_gutter_tracks_item_edits_paragraph_splits_and_reopening() {
    const ORIGINAL: &str = "LeadTail\n\n- one\n- two\n\nmiddle\n\n1. before\n   - inner\n2. after\n\n- [ ] task\n- [x] done";
    const ORIGINAL_LINES: [u32; 8] = [1, 3, 4, 6, 8, 10, 12, 13];
    const SPLIT_LINES: [u32; 9] = [1, 3, 5, 6, 8, 10, 12, 14, 15];
    fn live_marks(mounted: &mut Mounted, doc: &Rc<Document>) -> Vec<(u32, u32)> {
        let doc = doc.clone();
        observe(mounted, move || {
            let (count, marks) = doc.gate.source_line_marks();
            assert_eq!(count, marks.iter().map(|m| m.line).max().unwrap_or(0));
            marks.into_iter().map(|m| (m.position, m.line)).collect()
        })
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let file = FixtureFile::new(ORIGINAL);
    let (mut mounted, shell, doc) = mount(&file.0, &runtime);
    let item_end = ORIGINAL.find("one").unwrap() + "one".len();
    jump(&mut mounted, &doc, "3:6", item_end);
    let initial = live_marks(&mut mounted, &doc);
    assert_eq!(
        initial.iter().map(|m| m.1).collect::<Vec<_>>(),
        ORIGINAL_LINES
    );

    mounted.key_in("backspace", true);
    let edited = ORIGINAL.replacen("- one", "- on", 1);
    assert_eq!(body_bytes(&mut mounted, &doc), edited.as_bytes());
    let moved = live_marks(&mut mounted, &doc);
    assert_eq!(&moved[..2], &initial[..2]);
    assert_eq!(
        moved[2..],
        initial[2..]
            .iter()
            .map(|&(position, line)| (position - 1, line))
            .collect::<Vec<_>>()
    );
    mounted.key_in("ctrl+z", true);
    assert_eq!(body_bytes(&mut mounted, &doc), ORIGINAL.as_bytes());
    assert_eq!(live_marks(&mut mounted, &doc), initial);

    mounted.key_in("ctrl+home", true);
    for _ in 0..4 {
        mounted.key_in("right", true);
    }
    assert_caret(&mut mounted, &doc, 4, &["doc", "paragraph"]);
    mounted.key_in("enter", true);
    let split = ORIGINAL.replacen("LeadTail", "Lead\n\nTail", 1);
    assert_eq!(body_bytes(&mut mounted, &doc), split.as_bytes());
    let split_marks = live_marks(&mut mounted, &doc);
    assert_eq!(
        split_marks.iter().map(|m| m.1).collect::<Vec<_>>(),
        SPLIT_LINES
    );
    mounted.key_in("ctrl+z", true);
    assert_eq!(body_bytes(&mut mounted, &doc), ORIGINAL.as_bytes());
    assert_eq!(live_marks(&mut mounted, &doc), initial);
    mounted.key_in("ctrl+y", true);
    assert_eq!(live_marks(&mut mounted, &doc), split_marks);
    save(&mut mounted, &shell, &doc, &file.0, &split);
    drop(mounted);

    let (mut mounted, _, reopened) = mount(&file.0, &runtime);
    jump(&mut mounted, &reopened, "6:3", split.find("two").unwrap());
    assert_eq!(body_bytes(&mut mounted, &reopened), split.as_bytes());
    assert_eq!(live_marks(&mut mounted, &reopened), split_marks);
    assert_eq!(history(&reopened), (0, 0));
}

#[test]
fn h2_bullet_space_switches_to_physical_source_before_any_item_text() {
    use crate::app_shell::session_recovery::EditorHandoff;
    use texzi_document::files::paged::FileSource;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    const ORIGINAL: &str = "\u{feff}## 示例标题\r\n\r\n- Next\r\n- More\r\n";
    // #256: the second Enter adds one line.
    const EDITED: &str = "\u{feff}## 示例标题\r\n\r\n\r\n- \r\n\r\n- Next\r\n- More\r\n";
    const ROWS: &[(u32, u32)] = &[(1, 1), (2, 2), (3, 4), (4, 6), (5, 7)];
    let file = FixtureFile::new(ORIGINAL);
    for persist in [false, true] {
        let (mut mounted, shell, doc) = mount(&file.0, &runtime);
        jump(&mut mounted, &doc, "1:8", "## 示例标题".len());
        mounted.key_in("enter", true);
        mounted.key_in("enter", true);
        for (value, raw) in [
            ("-", "## 示例标题\n\n\n-\n\n- Next\n- More\n"),
            ("- ", "## 示例标题\n\n\n- \n\n- Next\n- More\n"),
        ] {
            let sink = *mounted.inputs.first().unwrap();
            mounted.event(
                sink,
                EventKind::ChangeText,
                EventPayload::Text {
                    text: value.into(),
                    count: 1,
                },
            );
            let snap = doc.source.snapshot().unwrap();
            assert_eq!(snap.rope.to_string(), raw);
            assert_painted_marks(&mounted, ROWS);
            eprintln!(
                "160 trigger {value:?} revision {} history {:?} rich/source {ROWS:?}, buffer={raw:?}",
                snap.revision,
                history(&doc)
            );
        }
        let byte = "## 示例标题\n\n\n- ".len();
        assert_caret(
            &mut mounted,
            &doc,
            byte,
            &["doc", "bulletList", "listItem", "paragraph"],
        );
        let active = doc.clone();
        let h = history(&doc);
        mounted.key_in("ctrl+e", true);
        observe(&mut mounted, move || assert!(!active.displayed_rich()));
        let source = doc.source.snapshot().unwrap();
        assert_eq!(source.selections.ranges, [(byte, byte)]);
        assert_eq!(source.rope.to_string().matches('\n').count(), 7);
        assert_eq!(history(&doc), h);
        assert_eq!(fs::read(&file.0).unwrap(), ORIGINAL.as_bytes());
        focus_input(&mut mounted);
        mounted.key_in("ctrl+g", true);
        mounted.input_event(EventKind::SubmitEditing, "6:3");
        let target = "## 示例标题\n\n\n- \n\n- ".len();
        assert_eq!(
            doc.source.snapshot().unwrap().selections.ranges,
            [(target, target)]
        );
        if !persist {
            let active = doc.clone();
            let shell = shell.clone();
            let path = file.0.clone();
            observe(&mut mounted, move || {
                let (snapshot, text) = EditorHandoff::capture(&active).unwrap();
                assert!(snapshot.dirty);
                let pinned = FileSource::open(&path).unwrap();
                let restored = snapshot
                    .attach(&shell, Some(path), Some(pinned), text)
                    .unwrap();
                let copy = restored.source.snapshot().unwrap();
                assert_eq!(copy.rope.to_string(), source.rope.to_string());
                assert_eq!(copy.selections.ranges, [(target, target)]);
                assert!(restored.source.is_dirty().unwrap());
            });
            drop(mounted);
            assert_eq!(fs::read(&file.0).unwrap(), ORIGINAL.as_bytes());
        } else {
            save(&mut mounted, &shell, &doc, &file.0, EDITED);
        }
    }
    let (mut mounted, _, reopened) = mount(&file.0, &runtime);
    jump(
        &mut mounted,
        &reopened,
        "6:3",
        "## 示例标题\n\n\n- \n\n- ".len(),
    );
    assert_painted_marks(&mounted, ROWS);
    assert_eq!(history(&reopened), (0, 0));
    assert_eq!(fs::read(&file.0).unwrap(), EDITED.as_bytes());
}

#[test]
fn entity_list_middle_delete_switches_to_source_and_reopens_at_the_surviving_item() {
    use serde_json::json;
    const FIVE: &str =
        "- 条目&#32;A\r\n- 条目&#32;B\r\n- 条目&#32;C\r\n- 条目&#32;D\r\n- 条目&#32;E";
    const THREE: &str = "- 条目&#32;A\r\n- 条目&#32;D\r\n- 条目&#32;E";
    const TYPED_FIVE: &str = "- 条目 A\r\n- 条目 B\r\n- 条目 C\r\n- 条目 D\r\n- 条目 E";
    const TYPED_THREE: &str = "- 条目 A\r\n- 条目 D\r\n- 条目 E";
    // Ordinary new spaces become literal. Keep the original authored
    // entity file as a separate, byte-for-byte navigation fixture.
    let mut steps = vec![json!({"text":"-"}), json!({"text":" "})];
    for label in ["A", "B", "C", "D", "E"] {
        if label != "A" {
            steps.push(json!({"key":"enter"}));
        }
        steps.extend([
            json!({"text":"条目"}),
            json!({"text":" "}),
            json!({"text":label}),
        ]);
    }
    crate::quiet_input_tests::run_case(
        &json!({
            "id":"160-typed-spaces", "source":"|", "requiresEdit":true,
            "steps":steps, "finalDisk":TYPED_FIVE
        }),
        "\r\n",
    );
    assert_eq!((FIVE.len(), THREE.len()), (78, 46));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let ancestry = ["doc", "bulletList", "listItem", "paragraph"];
    assert_eq!((TYPED_FIVE.len(), TYPED_THREE.len()), (58, 34));
    for (five, three, caret, through_c, before_d) in [
        (FIVE, THREE, 17, 44, 47),
        (TYPED_FIVE, TYPED_THREE, 13, 32, 35),
    ] {
        for (range, key) in [
            ((caret, through_c), "delete"),
            ((before_d, caret), "backspace"),
        ] {
            let file = FixtureFile::new(five);
            {
                let (mut m, shell, doc) = mount(&file.0, &runtime);
                focus_input(&mut m);
                let view = doc.clone();
                observe(&mut m, move || {
                    let snap = view.source.snapshot().unwrap();
                    view.source
                        .select(
                            snap.revision,
                            snap.view_epoch,
                            ExternalSelections {
                                primary: 0,
                                ranges: vec![range],
                            },
                        )
                        .unwrap();
                });
                switch_rich(&mut m, &doc);
                let view = doc.clone();
                observe(&mut m, move || {
                    let state = view.gate.session().state();
                    let p = Projection::parse(state.schema(), view.source.text().unwrap()).unwrap();
                    assert_eq!(p.source_position(state.selection().anchor()), Some(range.0));
                    assert_eq!(p.source_position(state.selection().head()), Some(range.1));
                });
                m.key_in(key, true);
                assert_eq!(history(&doc), (1, 0));
                assert_caret(&mut m, &doc, caret, &ancestry);
                assert_painted_marks(&m, &[(1, 1), (2, 2), (3, 3)]);
                m.key_in("ctrl+z", true);
                assert_eq!(body_bytes(&mut m, &doc), five.as_bytes());
                assert_eq!(history(&doc), (0, 1));
                m.key_in("ctrl+y", true);
                assert_eq!(body_bytes(&mut m, &doc), three.as_bytes());
                assert_caret(&mut m, &doc, caret, &ancestry);
                m.key_in("ctrl+e", true);
                let view = doc.clone();
                observe(&mut m, move || assert!(!view.displayed_rich()));
                let source = doc.source.snapshot().unwrap();
                assert_eq!(source.rope.to_string(), three.replace("\r\n", "\n"));
                assert_eq!(source.selections.ranges, [(caret, caret)]);
                assert_eq!(history(&doc), (1, 0));
                assert_eq!(fs::read(&file.0).unwrap(), five.as_bytes());
                save(&mut m, &shell, &doc, &file.0, three);
            }
            let (mut m, _, doc) = mount(&file.0, &runtime);
            jump(&mut m, &doc, "2:3", caret);
            assert_caret(&mut m, &doc, caret, &ancestry);
            assert_painted_marks(&m, &[(1, 1), (2, 2), (3, 3)]);
            assert_eq!(history(&doc), (0, 0));
            assert_eq!(fs::read(&file.0).unwrap(), three.as_bytes());
        }
    }
}
