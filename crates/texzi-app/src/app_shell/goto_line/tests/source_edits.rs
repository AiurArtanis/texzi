use super::*;
use nsh_base::editor::{EditorCommand, EditorPosition, EditorRange};

#[test]
fn tab_display_width_reflows_open_source_without_editing_or_changing_indent() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let original = "\tA\r\n\t\tB\r\n    C\r\n \tD\r\nE";
    let file = FixtureFile::new(original);
    let (mut mounted, shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut mounted);
    let sibling = observe(&mut mounted, {
        let shell = shell.clone();
        let doc = doc.clone();
        move || shell.mount_split(&doc, false).unwrap()
    });
    mounted.pump();
    let change_width = |mounted: &mut Mounted, width: u32| {
        let before = doc.source.snapshot().unwrap();
        let dirty = doc.source.is_dirty().unwrap();
        let depths = history(&doc);
        let apply = shell.clone();
        observe(mounted, move || {
            assert!(apply.settings.apply(
                crate::settings::TAB_DISPLAY_WIDTH,
                None,
                Some(serde_json::json!(width))
            ))
        });
        mounted.pump();
        for target in [doc.clone(), sibling.clone()] {
            observe(mounted, move || {
                let api = target.reference.api::<EditorApi>().unwrap();
                let span = |row, col| {
                    api.range_bounds(EditorRange::new(
                        EditorPosition::new(row, 0),
                        EditorPosition::new(row, col),
                    ))[0]
                        .bounds
                        .size
                        .width
                        .0
                };
                let space = span(2, 1);
                assert!(space > 0.);
                for (row, chars, columns) in [
                    (0, 1, width),
                    (1, 2, 2 * width),
                    (2, 4, 4),
                    (3, 2, width.max(2)),
                ] {
                    assert!(
                        (span(row, chars) - space * columns as f32).abs() < 0.1,
                        "row {row} width {width}"
                    );
                }
            });
        }
        let after = doc.source.snapshot().unwrap();
        assert_eq!(before.revision, after.revision);
        assert_eq!(before.selections.ranges, after.selections.ranges);
        assert_eq!(before.rope.to_string(), after.rope.to_string());
        assert_eq!(history(&doc), depths);
        assert_eq!(doc.source.is_dirty().unwrap(), dirty);
        assert_eq!(fs::read(&file.0).unwrap(), original.as_bytes());
    };
    for width in [4, 2, 1, 4, 1] {
        change_width(&mut mounted, width);
    }
    let target = doc.clone();
    observe(&mut mounted, move || {
        let api = target.reference.api::<EditorApi>().unwrap();
        api.go_to_line(4);
        api.run(EditorCommand::Indent);
    });
    mounted.pump();
    assert_eq!(history(&doc), (1, 0));
    assert!(doc.source.is_dirty().unwrap());
    for width in [2, 1, 4] {
        change_width(&mut mounted, width);
    }
    let changed = original.replace('E', "    E");
    save(&mut mounted, &shell, &doc, &file.0, &changed);
    drop(mounted);
    let (mut reopened, _, doc) = mount(&file.0, &runtime);
    assert_eq!(history(&doc), (0, 0));
    assert_eq!(body_bytes(&mut reopened, &doc), changed.as_bytes());
}

#[test]
fn source_punctuation_ime_commit_and_paste_preserve_exact_disk_bytes() {
    use nsh_base::editor::EditorSelection;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let line = "1-4. 参考资料：【示例一】【示例二】";
    for (prefix, suffix, mark, paste, wrap) in [
        (line.to_owned(), "", "、", false, true),
        ("短句".to_owned(), "", "。", false, true),
        (line.repeat(8), "", "，", false, true),
        (line.repeat(8), "", "！", false, false),
        ("前".to_owned(), "后", "、", true, true),
    ] {
        let mut file = FixtureFile::new(&format!("{prefix}{suffix}"));
        if mark == "。" {
            let txt = file.0.with_extension("txt");
            fs::rename(&file.0, &txt).unwrap();
            file.0 = txt;
        }
        let (mut mounted, shell, doc) = mount(&file.0, &runtime);
        // Finish the wrap-dependent row remount before positioning the caret.
        let target = doc.clone();
        observe(&mut mounted, move || target.wrap.set(Some(wrap)));
        mounted.pump();
        focus_input(&mut mounted);
        let input = *mounted.inputs.first().unwrap();
        let position = EditorPosition::new(0, prefix.encode_utf16().count() as u32);
        let target = doc.clone();
        observe(&mut mounted, move || {
            target
                .reference
                .api::<EditorApi>()
                .unwrap()
                .set_selections(vec![EditorSelection::caret(position)]);
        });
        mounted.pump();
        let mut expected = String::new();
        for n in 1..=2 {
            let inserted = mark.repeat(n);
            if paste {
                mounted.event(
                    input,
                    EventKind::Paste,
                    EventPayload::Paste(Box::new(nsh_core::PasteEvent::new(mark))),
                );
            } else {
                let composition = |composing| {
                    EventPayload::Map(vec![
                        ("composing", PayloadValue::Bool(composing)),
                        (
                            "text",
                            PayloadValue::Str(if composing {
                                mark.to_owned()
                            } else {
                                String::new()
                            }),
                        ),
                    ])
                };
                let rev = doc.source.snapshot().unwrap().revision;
                mounted.event(input, EventKind::CompositionChange, composition(true));
                mounted.event(
                    input,
                    EventKind::ChangeText,
                    EventPayload::Text {
                        text: inserted.clone(),
                        count: n as u32,
                    },
                );
                assert_eq!(doc.source.snapshot().unwrap().revision, rev);
                mounted.event(input, EventKind::CompositionChange, composition(false));
            }
            let byte = prefix.len() + inserted.len();
            expected = format!("{prefix}{inserted}{suffix}");
            let snapshot = doc.source.snapshot().unwrap();
            assert_eq!(snapshot.rope.to_string(), expected);
            assert_eq!(snapshot.selections.ranges, [(byte, byte)]);
            let target = doc.clone();
            observe(&mut mounted, move || {
                let api = target.reference.api::<EditorApi>().unwrap();
                let x = api.scroll_offset().x.0;
                assert_eq!(x > 0., !wrap);
                let caret = api.caret_bounds().expect("visible caret").page_bounds;
                assert!(
                    (0.0..960.0).contains(&caret.origin.x.0),
                    "{caret:?} scroll={x} wrap={wrap} n={n}"
                );
            });
            save(&mut mounted, &shell, &doc, &file.0, &expected);
        }
        drop(mounted);
        let (mut reopened, _, doc) = mount(&file.0, &runtime);
        assert_eq!(body_bytes(&mut reopened, &doc), expected.as_bytes());
    }
}
#[test]
fn markdown_source_double_ticks_with_literal_tick() {
    double_tick_input("``a`b``");
}

#[test]
fn markdown_source_double_ticks_around_word() {
    double_tick_input("``abc``");
}

/// #330. The source view has the same steps as the rich text: a word together
/// with the blank in front of it.
#[test]
fn undo_takes_back_word_by_word_in_the_source_view() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let file = FixtureFile::new("");
    let (mut mounted, _shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut mounted);
    let input = *mounted.inputs.first().unwrap();
    let text = "ab cd  ef";
    for n in 1..=text.len() {
        let text = text[..n].to_owned();
        let typed = EventPayload::Text {
            text,
            count: n as u32,
        };
        mounted.event(input, EventKind::ChangeText, typed);
    }
    let steps = ["ab cd  ef", "ab cd ", "ab cd", "ab", ""];
    let body = |expected: &str| {
        let now = doc.source.snapshot().unwrap();
        assert_eq!(now.rope.to_string(), expected);
        assert_eq!(now.selections.ranges, [(expected.len(), expected.len())]);
    };
    body(steps[0]);
    for step in &steps[1..] {
        mounted.key_in("ctrl+z", true);
        body(step);
    }
    assert_eq!(history(&doc).0, 0);
    for step in steps[..4].iter().rev() {
        mounted.key_in("ctrl+y", true);
        body(step);
    }
}

fn double_tick_input(text: &str) {
    for isolate in [false, true] {
        typed_delimiter(text, isolate);
    }
}

fn typed_delimiter(text: &str, isolate: bool) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let file = FixtureFile::new("");
    let (mut mounted, shell, doc) = mount(&file.0, &runtime);
    focus_input(&mut mounted);
    let input = *mounted.inputs.first().unwrap();
    let check = |expected: &str, byte: usize| {
        let snapshot = doc.source.snapshot().unwrap();
        assert_eq!(snapshot.rope.to_string(), expected);
        assert_eq!(snapshot.selections.ranges, [(byte, byte)]);
    };
    let mut last_group_start = 0;
    for n in 1..=text.len() {
        let depth = history(&doc).0;
        // Isolate the last delimiter in history. Ordinary consecutive typing
        // within the 900 ms merge window is intentionally one transaction.
        if isolate && n == text.len() {
            std::thread::sleep(std::time::Duration::from_millis(950));
        }
        mounted.event(
            input,
            EventKind::ChangeText,
            EventPayload::Text {
                text: text[..n].to_owned(),
                count: n as u32,
            },
        );
        if history(&doc).0 > depth {
            last_group_start = n - 1;
        }
        if n == 1 {
            check("``", 1);
        } else if n == 2 {
            // Typing over the initial auto-close only moves the live caret.
            let target = doc.clone();
            observe(&mut mounted, move || {
                let api = target.reference.api::<EditorApi>().unwrap();
                assert_eq!(
                    api.selections(),
                    vec![nsh_base::editor::EditorSelection::caret(
                        EditorPosition::new(0, 2)
                    )]
                );
            });
            assert_eq!(doc.source.snapshot().unwrap().rope.to_string(), &text[..n]);
        } else {
            check(&text[..n], n);
        }
    }
    save(&mut mounted, &shell, &doc, &file.0, text);
    mounted.key_in("ctrl+z", true);
    if isolate {
        assert_eq!(last_group_start, text.len() - 1);
        check(&text[..last_group_start], last_group_start);
    } else {
        assert!(last_group_start >= 2);
        assert_eq!(
            body_bytes(&mut mounted, &doc),
            text.as_bytes()[..last_group_start]
        );
    }
    mounted.key_in("ctrl+y", true);
    check(text, text.len());
    drop(mounted);
    let (mut reopened, shell, doc) = mount(&file.0, &runtime);
    assert_eq!(body_bytes(&mut reopened, &doc), text.as_bytes());
    focus_input(&mut reopened);
    let target = doc.clone();
    let end = EditorPosition::new(0, text.len() as u32);
    observe(&mut reopened, move || {
        target
            .reference
            .api::<EditorApi>()
            .unwrap()
            .set_selections(vec![nsh_base::editor::EditorSelection::caret(end)]);
    });
    let input = *reopened.inputs.first().unwrap();
    reopened.event(
        input,
        EventKind::ChangeText,
        EventPayload::Text {
            text: "。".into(),
            count: 1,
        },
    );
    save(&mut reopened, &shell, &doc, &file.0, &format!("{text}。"));
}
