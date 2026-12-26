use super::*;
use crate::app_shell::{bookmarks, reading};
use nsh_base::editor::{EditorPosition, EditorSelection};

#[test]
fn reading_bookmarks_reopen_exact_named_file_and_share_without_moving_the_sibling() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let original = "# 第一节\n\n原稿开头\n\n# 后节\n\n段落🙂末尾\n";
    let byte = original.find("末尾").unwrap();
    let file = FixtureFile::new(original);
    let (mut mounted, shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut mounted);
    let root = shell.clone();
    let target = doc.clone();
    let id = observe(&mut mounted, move || {
        let api = target.reference.api::<EditorApi>().unwrap();
        api.set_selections(vec![EditorSelection::caret(EditorPosition::new(6, 4))]);
        assert_eq!(
            target.source.snapshot().unwrap().selections.ranges,
            [(byte, byte)]
        );
        root.palette_query.set("书签 +校订".into());
        bookmarks::run(&root, "add");
        let items = bookmarks::items(&root, "书签");
        let item = items
            .iter()
            .find(|i| i.id.starts_with("reading:go:"))
            .unwrap_or_else(|| panic!("{}", root.notice.get()));
        assert!(
            item.label.contains("后节") && item.label.contains("校订"),
            "{}",
            item.label
        );
        item.id.strip_prefix("reading:go:").unwrap().to_string()
    });
    let root = shell.clone();
    let target = doc.clone();
    let key = id.clone();
    observe(&mut mounted, move || {
        let sibling = root.mount_split(&target, false).unwrap();
        sibling
            .source
            .find_select(sibling.source.snapshot().unwrap().revision, &[0..0])
            .unwrap();
        root.second_active.set(true);
        bookmarks::run(&root, &format!("go:{key}"));
        assert_eq!(
            sibling.source.snapshot().unwrap().selections.ranges,
            [(byte, byte)]
        );
        sibling
            .source
            .find_select(sibling.source.snapshot().unwrap().revision, &[0..0])
            .unwrap();
        assert_eq!(
            target.source.snapshot().unwrap().selections.ranges,
            [(byte, byte)]
        );
        assert!(!target.source.is_dirty().unwrap());
    });
    mounted.pump();
    assert_eq!(history(&doc), (0, 0));
    let root = shell.clone();
    let target = doc.clone();
    let path = file.0.clone();
    observe(&mut mounted, move || {
        root.close_tab(target.id);
        assert!(root.split.get().is_none());
        root.close_tab(target.id);
        assert!(!root.docs.get().iter().any(|d| d.id == target.id));
        bookmarks::run(&root, &format!("go:{id}"));
        let reopened = root.current().unwrap();
        assert_eq!(reopened.path.get(), Some(path));
        assert_eq!(
            reopened.gate.recovery_selection().unwrap().ranges,
            [(byte, byte)]
        );
        bookmarks::run(&root, &format!("remove:{id}"));
        assert!(
            !bookmarks::items(&root, "书签")
                .iter()
                .any(|item| item.id.starts_with("reading:go:"))
        );
        assert!(!reopened.source.is_dirty().unwrap());
    });
    assert_eq!(fs::read(&file.0).unwrap(), original.as_bytes());
}

#[test]
fn reading_link_completion_uses_real_source_request_escape_accept_and_undo() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let original = "# 中文标题\n\n[链接](#)\n";
    let file = FixtureFile::new(original);
    let (mut mounted, _shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut mounted);
    let target = doc.clone();
    observe(&mut mounted, move || {
        let api = target.reference.api::<EditorApi>().unwrap();
        api.set_selections(vec![EditorSelection::caret(EditorPosition::new(2, 6))]);
        api.show_completions();
    });
    let shown = |m: &mut Mounted| m.drawn_text.values().any(|v| v == "#中文标题");
    wait_for(&mut mounted, "heading completion", shown);
    mounted.key_in("escape", true);
    assert_eq!(body_bytes(&mut mounted, &doc), original.as_bytes());
    assert_eq!(history(&doc), (0, 0));
    let target = doc.clone();
    observe(&mut mounted, move || {
        target
            .reference
            .api::<EditorApi>()
            .unwrap()
            .show_completions()
    });
    wait_for(&mut mounted, "heading completion after escape", shown);
    mounted.key_in("enter", true);
    assert_eq!(
        body_bytes(&mut mounted, &doc),
        original.replace("(#)", "(#中文标题)").as_bytes()
    );
    assert_eq!(history(&doc), (1, 0));
    mounted.key_in("ctrl+z", true);
    assert_eq!(body_bytes(&mut mounted, &doc), original.as_bytes());
    assert_eq!(fs::read(&file.0).unwrap(), original.as_bytes());
}

#[test]
fn reading_source_mode_anchor_is_a_view_position_not_a_selection() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let raw = (0..180)
        .map(|i| format!("段落 {i} 中文🙂\n\n"))
        .collect::<String>();
    let file = FixtureFile::new(&raw);
    let (mut mounted, _shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut mounted);
    let target = doc.clone();
    let anchor = observe(&mut mounted, move || {
        let api = target.reference.api::<EditorApi>().unwrap();
        api.set_scroll_offset(Point::new(px(0.), px(1600.)));
        reading::capture_mode(&target).unwrap()
    });
    assert!(anchor.1 > 0);
    let target = doc.clone();
    observe(&mut mounted, move || {
        let api = target.reference.api::<EditorApi>().unwrap();
        api.set_scroll_offset(Point::new(px(0.), px(300.)));
        assert!(reading::restore_mode(&target, Some(anchor)));
        assert_eq!(reading::capture_mode(&target).unwrap().1, anchor.1);
    });
    assert_eq!(history(&doc), (0, 0));
    assert_eq!(doc.source.snapshot().unwrap().selections.ranges, [(0, 0)]);
    assert_eq!(fs::read(&file.0).unwrap(), raw.as_bytes());
}

#[test]
fn reading_link_completion_real_typing_rejects_retired_directory_generation() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let original = "# 标题\n\n[文本]()\n";
    let file = FixtureFile::new(original);
    let (mut mounted, shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut mounted);
    let target = doc.clone();
    observe(&mut mounted, move || {
        let api = target.reference.api::<EditorApi>().unwrap();
        api.set_selections(vec![EditorSelection::caret(EditorPosition::new(2, 5))]);
    });
    let input = *mounted.inputs.first().unwrap();
    mounted.event(
        input,
        EventKind::ChangeText,
        EventPayload::Text {
            text: "#".to_owned(),
            count: 1,
        },
    );
    assert_eq!(
        body_bytes(&mut mounted, &doc),
        original.replace("()", "(#)").as_bytes()
    );
    wait_for(&mut mounted, "typed heading trigger", |m| {
        m.drawn_text.values().any(|v| v == "#标题")
    });
    shell.link_index_epoch.set(shell.link_index_epoch.get() + 1);
    mounted.key_in("enter", true);
    assert_eq!(
        body_bytes(&mut mounted, &doc),
        original.replace("()", "(#)").as_bytes()
    );
    assert_eq!(history(&doc), (1, 0));
    assert_eq!(fs::read(&file.0).unwrap(), original.as_bytes());
}

#[test]
fn reading_rich_font_reflow_keeps_the_visible_paragraph_and_yields_to_scrolling() {
    use nsh_base::rich_editor::view::RichEditorApi;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let raw = (0..130)
        .map(|i| format!("第 {i} 段测试\n\n"))
        .collect::<String>();
    let file = FixtureFile::new(&raw);
    let (mut mounted, shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut mounted);
    switch_rich(&mut mounted, &doc);
    let scroll = |m: &mut Mounted, top| {
        let target = doc.clone();
        observe(m, move || {
            target
                .rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .set_scroll_top(top)
        });
        let (&scroll, &content) = m
            .scroll_content
            .iter()
            .max_by_key(|(_, size)| size.height.0 as i32)
            .unwrap();
        let size = m.core.measure(scroll).unwrap().frame.size;
        assert!(content.height.0 - size.height.0 > top, "{content:?}");
        let offset = point(px(0.), px(top));
        m.core.set_scroll_offset(scroll, offset, u32::MAX);
        m.event(
            scroll,
            EventKind::Scroll,
            EventPayload::Map(vec![
                ("offset", PayloadValue::Point(offset)),
                ("contentSize", PayloadValue::Size(content)),
                ("size", PayloadValue::Size(size)),
            ]),
        );
        m.pump()
    };
    let first = |m: &mut Mounted| {
        let target = doc.clone();
        observe(m, move || {
            let api = target.rich_reference.api::<RichEditorApi>().unwrap();
            let visible = api
                .reading_anchor()
                .unwrap_or_else(|| panic!("missing visible row at {}", api.scroll_top()));
            reading::capture_mode(&target)
                .unwrap_or_else(|| panic!("no source for {:?} at {}", visible, api.scroll_top()))
                .1
        })
    };
    scroll(&mut mounted, 1650.);
    let old = first(&mut mounted);
    assert!(old > 0);
    observe(&mut mounted, move || {
        assert!(shell.settings.apply(
            crate::settings::FONT_SIZE,
            None,
            Some(serde_json::json!(23))
        ))
    });
    mounted.pump();
    crate::app_shell::reading_column_tests::settle_layout(&mut mounted.core, |_| {});
    assert_eq!(first(&mut mounted), old);
    scroll(&mut mounted, 500.);
    assert!(first(&mut mounted) < old);
    assert_eq!(history(&doc), (0, 0));
    assert_eq!(body_bytes(&mut mounted, &doc), raw.as_bytes());
}

#[test]
fn reading_bookmarks_persist_notes_without_body_and_do_not_follow_a_replacement_file() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let raw = "# 甲\n\n私人段落保护\n";
    let file = FixtureFile::new(raw);
    let (mut mounted, shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut mounted);
    let saved = file.0.with_file_name("settings.json");
    let path = saved.clone();
    let source = file.0.clone();
    let root = shell.clone();
    observe(&mut mounted, move || {
        bookmarks::run(&root, "add");
        let first = root.settings.reading_marks::<serde_json::Value>();
        assert_eq!(first.len(), 1, "{}", root.notice.get());
        let state = crate::settings::Settings::update_fixture(path.clone());
        state
            .edit_reading_marks::<serde_json::Value>(|rows| {
                rows.extend(first.clone());
                true
            })
            .unwrap();
        let restarted = crate::settings::Settings::update_fixture(path.clone());
        assert_eq!(restarted.reading_marks::<serde_json::Value>(), first);
        assert!(!fs::read_to_string(&path).unwrap().contains("私人段落保护"));
        let go = first[0]["id"].as_str().unwrap();
        let original = source.with_file_name("original.md");
        fs::rename(&source, &original).unwrap();
        fs::write(&source, raw).unwrap();
        bookmarks::run(&root, &format!("go:{go}"));
        assert_eq!(root.notice.get(), crate::i18n::text("reading.stale"));
        fs::remove_file(&source).unwrap();
        fs::rename(&original, &source).unwrap();
    });
    assert_eq!(history(&doc), (0, 0));
    fs::remove_file(saved.with_file_name("settings.lock")).unwrap();
    fs::remove_file(saved).unwrap();
}

#[test]
fn reading_split_settings_keeps_the_first_source_row_instead_of_the_blurred_caret() {
    split_settings_round_trip(false);
}

#[test]
fn reading_split_settings_returns_to_the_same_wrapped_tail_and_pixel() {
    split_settings_round_trip(true);
}

fn split_settings_round_trip(clipped_tail: bool) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let raw = (1..=35)
        .map(|i| format!("章节{i:02} {}\n\n", "春夏秋冬，四季有序。".repeat(6)))
        .collect::<String>();
    let file = FixtureFile::new(&raw);
    let (mut m, shell, left) = mount(&file.0, &runtime);
    m.core.set_viewport(Size::new(px(960.), px(640.)));
    let s = shell.clone();
    observe(&mut m, move || {
        s.sidebar.set(false);
        assert!(
            s.settings
                .apply(crate::settings::FONT_SIZE, None, Some(16.into()))
        );
    });
    m.pump();
    focus_input(&mut m);
    switch_rich(&mut m, &left);
    m.key_in("pagedown", true);
    let s = shell.clone();
    let right = observe(&mut m, move || {
        s.split_editor(false);
        s.visible_split().unwrap()
    });
    m.pump();
    let d = right.clone();
    let sink = observe(&mut m, move || {
        assert!(!d.displayed_rich());
        d.reference
            .api::<EditorApi>()
            .unwrap()
            .input_node()
            .unwrap()
    });
    let focus = |m: &mut Mounted, active| {
        m.core.set_states(
            sink,
            if active {
                nsh_core::tailwind::state::FOCUSED
            } else {
                0
            },
        );
        m.event(
            sink,
            if active {
                EventKind::Focus
            } else {
                EventKind::Blur
            },
            EventPayload::None,
        );
    };
    focus(&mut m, true);
    let scroll = *m
        .scroll_content
        .iter()
        .filter(|(id, _)| m.core.measure(**id).is_some_and(|b| b.page.x.0 > 450.))
        .max_by_key(|(_, content)| content.height.0 as i32)
        .unwrap()
        .0;
    let acknowledge = |m: &mut Mounted| {
        let d = right.clone();
        let offset = observe(m, move || {
            d.reference.api::<EditorApi>().unwrap().scroll_offset()
        });
        crate::app_shell::tab_scroll_tests::acknowledge_scroll(&mut m.core, scroll, offset);
        m.pump();
    };
    for _ in 0..2 {
        m.key_in("pagedown", true);
        acknowledge(&mut m);
    }
    let sample = |m: &mut Mounted| {
        acknowledge(m);
        let (l, r) = (left.clone(), right.clone());
        observe(m, move || {
            let api = r.reference.api::<EditorApi>().unwrap();
            let other = l.reference.api::<EditorApi>().unwrap();
            assert_eq!(other.visible_range().start.line, 0);
            let offset = api.scroll_offset();
            let at = api.visible_range().start;
            eprintln!(
                "first={at:?} scroll={offset:?} caret_y={:?} selection={:?}",
                api.viewport_caret_top(),
                api.selections()
            );
            (at, api.viewport_caret_top(), api.selections())
        })
    };
    let right_offset = |m: &mut Mounted| {
        let d = right.clone();
        observe(m, move || {
            d.reference.api::<EditorApi>().unwrap().scroll_offset().y
        })
    };
    if clipped_tail {
        // This text engine wraps the repeated paragraph into two rows at 16.
        // Move one visual row after paging to put the end of the paragraph
        // just above the blank line, as on the native split viewport.
        let y = right_offset(&mut m) + px(24.);
        let d = right.clone();
        observe(&mut m, move || {
            d.reference
                .api::<EditorApi>()
                .unwrap()
                .set_scroll_offset(point(px(0.), y));
        });
    }
    let (first, caret, selection) = sample(&mut m);
    let baseline = right_offset(&mut m);
    let break_y = |m: &mut Mounted| {
        let d = right.clone();
        observe(m, move || {
            let api = d.reference.api::<EditorApi>().unwrap();
            // Native placement can lag a synthetic scroll acknowledgment.
            // Read both points in the same layout and subtract the live offset.
            let y = |line| {
                let pos = EditorPosition::new(line, 0);
                api.range_bounds(nsh_base::editor::EditorRange::new(pos, pos))[0]
                    .bounds
                    .origin
                    .y
            };
            y(first.line + 1) - y(0) - api.scroll_offset().y
        })
    };
    let mut positions = vec![break_y(&mut m)];
    if clipped_tail {
        assert!(first.column > 0 && first.line % 2 == 0, "{first:?}");
    }
    assert!(first.line > 0 && caret.is_some());
    for size in [20, 16] {
        let s = shell.clone();
        observe(&mut m, move || s.show_settings());
        m.pump();
        focus(&mut m, false);
        let s = shell.clone();
        observe(&mut m, move || {
            assert!(
                s.settings
                    .apply(crate::settings::FONT_SIZE, None, Some(size.into()))
            )
        });
        m.pump();
        let s = shell.clone();
        observe(&mut m, move || s.dismiss_settings(true));
        m.pump();
        focus(&mut m, true);
        let (at, _, after) = sample(&mut m);
        assert_eq!(after, selection);
        assert_eq!(at.line, first.line, "settings {size}px");
        positions.push(break_y(&mut m));
        eprintln!("next source line y at 16, 20, 16 DIP: {positions:?}");
        if size == 16 {
            assert_eq!(at, first, "same source line but a different wrap");
            assert_eq!(right_offset(&mut m), baseline, "reading position drift");
        }
    }
    if clipped_tail {
        assert_eq!(positions, vec![positions[0]; 3], "visible line break moved");
    }
    // A live editor that still owns keyboard focus must continue following its caret.
    m.key_in("pagedown", true);
    let before = sample(&mut m).1.unwrap();
    let s = shell.clone();
    observe(&mut m, move || {
        assert!(
            s.settings
                .apply(crate::settings::FONT_SIZE, None, Some(20.into()))
        )
    });
    m.pump();
    let after = sample(&mut m).1.unwrap();
    assert!((after - before).abs() <= 1.);
    let d = right.clone();
    observe(&mut m, move || {
        d.reference
            .api::<EditorApi>()
            .unwrap()
            .set_scroll_offset(point(px(0.), px(120.)))
    });
    assert!(sample(&mut m).0.line < first.line);
    assert_eq!(history(&right), (0, 0));
    assert_eq!(body_bytes(&mut m, &right), raw.as_bytes());
    assert_eq!(fs::read(&file.0).unwrap(), raw.as_bytes());
}
