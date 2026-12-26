use super::*;
use nsh_base::editor::{EditorCommand, EditorPosition, EditorSelection};
use nsh_platform_windows::DWriteTextEngine;

const LINES: u32 = 500_000;
thread_local! {
    static PROOFS: Cell<usize> = const { Cell::new(0) };
    static NATIVE_ADVANCE: Cell<bool> = const { Cell::new(false) };
    static SAMPLE: RefCell<String> = const { RefCell::new(String::new()) };
}

#[component]
fn SourceScaleFixture() -> impl IntoElement {
    if NATIVE_ADVANCE.take() {
        if std::env::var_os("TEXZI_TEST_NATIVE_FULL").is_none() {
            provide_context(nsh_base::editor::EditorTextWindow(|font, text| {
                PROOFS.set(PROOFS.get() + 1);
                DWriteTextEngine::source_window(font, text)
            }));
        }
        provide_context(nsh_base::editor::EditorTextAdvance(|font, text| {
            thread_local! {
                static ENGINE: DWriteTextEngine = DWriteTextEngine::default();
            }
            ENGINE.with(|engine| nsh_core::canvas::measure_line(engine, font, text))
        }));
    }

    let shell = Shell::new();
    let doc = shell.add_with_mode(
        SAMPLE.with(|s| NativeView::fixture(&s.borrow())),
        Some("source-scale.txt".into()),
        Some(false),
    );
    doc.wrap.set(Some(false));
    MOUNTED.with(|f| f.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

// Compare the same build profile and fixture. Counts mounted work through Core
// layout, excluding disk, native presentation, input delivery and assertions.
#[test]
#[ignore = "opt-in large source workbench timings"]
fn large_source_mount_resize_and_edit() {
    use std::fmt::Write;
    let mut raw = String::new();
    for i in 0..LINES {
        writeln!(raw, "{i:06} 中文\tvalue 😀 {}", i % 17).unwrap();
    }
    measure_source(raw, &[0, LINES / 2, LINES - 1], 7);
}

#[test]
#[ignore = "opt-in single-line source workbench timings"]
fn single_line_source_scale() {
    let raw = (1..=20_000)
        .map(|j| format!("B{j:05} EDITOR279   0123456789 abcdefghijklmnopqrstuvwxyz   测试 end"))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(raw.len(), 1_399_999);
    measure_source(raw, &[0], 0);
}

fn measure_source(mut raw: String, lines: &[u32], column: u32) {
    SAMPLE.with(|s| s.replace(raw.clone()));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let env = |width| Environment {
        os: Os::Windows,
        window: Size::new(px(width), px(720.)),
        ..Default::default()
    };
    let mut core = Core::new(DWriteTextEngine::default(), env(960.).window);
    core.set_environment(env(960.));
    core.set_task_runtime(rt.handle().clone());
    let start = Instant::now();
    core.mount_root(&Root::of::<SourceScaleFixture>());
    settle_layout(&mut core, |_| {});
    eprintln!(
        "SOURCE bytes={} mount_us={}",
        raw.len(),
        start.elapsed().as_micros()
    );
    SAMPLE.with(|s| s.take());
    let (_shell, doc) = MOUNTED.with(|f| f.take().unwrap());
    for width in [1120., 960., 1120., 960.] {
        let start = Instant::now();
        core.set_viewport(env(width).window);
        core.set_environment(env(width));
        settle_layout(&mut core, |_| {});
        eprintln!(
            "SOURCE width={width} resize_us={}",
            start.elapsed().as_micros()
        );
    }
    for &line in lines {
        let caret = EditorPosition::new(line, column);
        let file = doc.clone();
        let start = Instant::now();
        inspect(&mut core, move || {
            let api = file.reference.api::<EditorApi>().unwrap();
            api.set_selections(vec![EditorSelection::caret(caret)]);
            api.reveal_position(caret, true);
        });
        settle_layout(&mut core, |_| {});
        let seek = start.elapsed();
        let at = raw
            .split_inclusive('\n')
            .take(line as usize)
            .map(str::len)
            .sum::<usize>()
            + column as usize;
        for insert in [true, false] {
            let file = doc.clone();
            let start = Instant::now();
            inspect(&mut core, move || {
                let api = file.reference.api::<EditorApi>().unwrap();
                if insert {
                    api.insert("X".into())
                } else {
                    api.run(EditorCommand::DeleteBackward)
                }
            });
            settle_layout(&mut core, |_| {});
            eprintln!(
                "SOURCE line={line} seek_us={} insert={insert} edit_us={}",
                seek.as_micros(),
                start.elapsed().as_micros()
            );
            if insert {
                raw.insert(at, 'X')
            } else {
                assert_eq!(raw.remove(at), 'X')
            }
            let file = doc.clone();
            let snapshot = inspect(&mut core, move || file.source.snapshot().unwrap());
            assert!(snapshot.rope == raw.as_str());
            let pos = at + usize::from(insert);
            assert_eq!(snapshot.selections.ranges, [(pos, pos)]);
        }
    }
}

// scripts/windows_performance_fixtures.py: single.md
fn single_paragraph() -> String {
    format!("中文 English 😀 | 0123456789 {}  ", "x".repeat(24)).repeat(20_000)
}

#[component]
fn LongParagraphFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture(&single_paragraph()),
        Some("single.md".into()),
        Some(true),
    );
    MOUNTED.with(|f| f.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

#[test]
#[ignore = "opt-in DirectWrite single-paragraph timing"]
fn single_markdown_paragraph_edit_and_undo() {
    let mut raw = single_paragraph();
    assert_eq!(raw.len(), 1_180_000);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let window = Size::new(px(960.), px(720.));
    let mut core = Core::new(DWriteTextEngine::default(), window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    core.set_task_runtime(rt.handle().clone());
    let start = Instant::now();
    core.mount_root(&Root::of::<LongParagraphFixture>());
    settle_layout(&mut core, |_| {});
    eprintln!("SINGLE mount_us={}", start.elapsed().as_micros());
    let (shell, doc) = MOUNTED.with(|f| f.take().unwrap());
    let file = doc.clone();
    inspect(&mut core, move || {
        let rev = file.source.snapshot().unwrap().revision;
        let pos = file
            .gate
            .with_visible_projection(rev, |p| p.rich_position(34))
            .flatten()
            .unwrap() as u32;
        let api = file.rich_reference.api::<RichEditorApi>().unwrap();
        api.set_selection(pos, pos);
    });
    settle_layout(&mut core, |_| {});
    for insert in [true, false] {
        let file = doc.clone();
        let editor = shell.clone();
        let start = Instant::now();
        inspect(&mut core, move || {
            if insert {
                file.rich_reference
                    .api::<RichEditorApi>()
                    .unwrap()
                    .insert_text("X".into());
            } else {
                editor.run("texzi.edit.undo");
            }
        });
        let dispatch = start.elapsed();
        settle_layout(&mut core, |_| {});
        eprintln!(
            "SINGLE insert={insert} dispatch_us={} settled_us={}",
            dispatch.as_micros(),
            start.elapsed().as_micros()
        );
        if insert {
            raw.insert(34, 'X')
        } else {
            assert_eq!(raw.remove(34), 'X')
        }
        let file = doc.clone();
        let snapshot = inspect(&mut core, move || file.source.snapshot().unwrap());
        assert!(snapshot.rope == raw.as_str());
        let pos = 34 + usize::from(insert);
        let file = doc.clone();
        inspect(&mut core, move || {
            let expected = file
                .gate
                .with_visible_projection(snapshot.revision, |p| p.rich_position(pos))
                .flatten()
                .unwrap() as u32;
            let selected = file
                .rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .selection();
            assert_eq!((selected.anchor, selected.head), (expected, expected));
        });
    }
}

/// A single line stays editable through its last visible glyph. The
/// paint fragment may be shorter than the accessibility name or model.
#[test]
#[ignore = "opt-in source End, edit and Home on an unwrapped megabyte"]
fn single_line_reaches_last_word_and_returns_home() {
    use nsh_core::TextEngine;
    let mut raw = (1..=20_000)
        .map(|j| format!("B{j:05} EDITOR279   0123456789 abcdefghijklmnopqrstuvwxyz   测试 end"))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(raw.len(), 1_399_999);
    SAMPLE.with(|s| s.replace(raw.clone()));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let window = Size::new(px(960.), px(720.));
    let mut core = Core::new(DWriteTextEngine::default(), window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    core.set_task_runtime(rt.handle().clone());
    core.mount_root(&Root::of::<SourceScaleFixture>());
    settle_layout(&mut core, |_| {});
    SAMPLE.with(|s| s.take());
    let (_shell, doc) = MOUNTED.with(|f| f.take().unwrap());
    let inspect_layout = DWriteTextEngine::default();
    for step in 0..4 {
        let file = doc.clone();
        inspect(&mut core, move || {
            let api = file.reference.api::<EditorApi>().unwrap();
            match step {
                0 => api.run(EditorCommand::MoveLineEnd),
                1 => api.insert("X".into()),
                2 => api.run(EditorCommand::DeleteBackward),
                _ => api.run(EditorCommand::MoveLineStart),
            }
        });
        if step == 1 {
            raw.push('X');
        }
        if step == 2 {
            assert_eq!(raw.pop(), Some('X'));
        }
        let mut leaf = None;
        settle_layout(&mut core, |item| {
            if let MountItem::Text {
                id, text, layout, ..
            } = item
                && text.text.contains("EDITOR279")
            {
                let lines = inspect_layout.lines(&layout);
                assert_eq!(lines.len(), 1);
                leaf = Some((id, text, lines[0].clone()));
            }
        });
        let (id, text, line) = leaf.expect("the new paint window was mounted");
        let page = core.measure(id).unwrap().page;
        let end = page.x.0 + line.x.0 + line.width.0;
        let file = doc.clone();
        let expected = if step == 3 {
            0
        } else {
            raw.encode_utf16().count() as u32
        };
        let (snapshot, offset) = inspect(&mut core, move || {
            let api = file.reference.api::<EditorApi>().unwrap();
            assert_eq!(
                api.selections(),
                vec![EditorSelection::caret(EditorPosition::new(0, expected))]
            );
            (file.source.snapshot().unwrap(), api.scroll_offset())
        });
        assert!(snapshot.rope == raw.as_str());
        eprintln!(
            "END step={step} offset={} page={} line_end={end} units={}",
            offset.x.0, page.x.0, line.end
        );
        assert!(text.text.len() < 8_192);
        if step == 3 {
            assert!(text.text.starts_with("B00001 "));
            assert_eq!(offset.x, px(0.));
        } else {
            assert!(text.text.ends_with(if step == 1 {
                "测试 endX"
            } else {
                "测试 end"
            }));
            assert!(raw.ends_with(text.text.as_str()));
            assert!(offset.x.0 > 1_000_000.);
            assert!((810.0..=960.0).contains(&end), "last glyph at {end}");
        }
    }
}

/// scripts/windows_performance.py's 20 MiB source fixture. This exercises
/// the mounted editor's viewport, not OS wheel delivery or frame timing.
#[test]
#[ignore = "opt-in scroll and edit a 20 MiB source through Core"]
fn large_source_viewport_steps_preserve_the_full_draft() {
    let mut raw = format!("{:.<127}\n", "TEXZI-LARGE-BODY").repeat(163_840);
    raw.replace_range(20..21, "\n");
    assert_eq!(raw.len(), 20 * 1024 * 1024);
    SAMPLE.with(|s| s.replace(raw.clone()));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let window = Size::new(px(960.), px(720.));
    let mut core = Core::new(DWriteTextEngine::default(), window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    core.set_task_runtime(rt.handle().clone());
    let start = Instant::now();
    core.mount_root(&Root::of::<SourceScaleFixture>());
    settle_layout(&mut core, |_| {});
    let mount = start.elapsed();
    SAMPLE.with(|s| s.take());
    let (_shell, doc) = MOUNTED.with(|f| f.take().unwrap());
    let edit = Instant::now();
    let file = doc.clone();
    inspect(&mut core, move || {
        file.reference
            .api::<EditorApi>()
            .unwrap()
            .insert("~".into())
    });
    settle_layout(&mut core, |_| {});
    let edit = edit.elapsed();
    raw.insert(0, '~');
    let mut cost = Vec::new();
    let mut last = 0;
    for k in (1..=120).chain([10000, 20000, 25000, 0]) {
        let file = doc.clone();
        let y = px(96. * k as f32);
        let start = Instant::now();
        inspect(&mut core, move || {
            file.reference
                .api::<EditorApi>()
                .unwrap()
                .set_scroll_offset(Point::new(px(0.), y))
        });
        settle_layout(&mut core, |_| {});
        let dt = start.elapsed();
        let file = doc.clone();
        let row = inspect(&mut core, move || {
            let api = file.reference.api::<EditorApi>().unwrap();
            assert_eq!(api.scroll_offset().y, y);
            api.visible_range().start.line
        });
        if k == 0 {
            assert_eq!(row, 0);
        } else {
            assert!(row > last);
        }
        last = row;
        if (1..=120).contains(&k) {
            cost.push(dt.as_micros());
        }
    }
    cost.sort_unstable();
    eprintln!(
        "VIEWPORT mount_us={} edit_us={} steps={} median_us={} p95_us={} max_us={}",
        mount.as_micros(),
        edit.as_micros(),
        cost.len(),
        cost[59],
        cost[113],
        cost[119]
    );
    let snapshot = inspect(&mut core, move || doc.source.snapshot().unwrap());
    assert!(snapshot.rope == raw.as_str());
    assert_eq!(snapshot.selections.ranges, [(1, 1)]);
}

/// QA279's exact LF-joined rows. Exercise both sides of the lazy-width
/// threshold without substituting the space-joined, single-line sample.
#[test]
#[ignore = "opt-in source width feedback and first-edit timings"]
fn source_width_feedback_around_eager_threshold() {
    let rows = (1..=20_000)
        .map(|j| format!("B{j:05} EDITOR279   0123456789 abcdefghijklmnopqrstuvwxyz   测试 end"))
        .collect::<Vec<_>>();
    let short = rows[..240].join("\n");
    let long = rows.join("\n");
    assert_eq!((short.len(), long.len()), (16_799, 1_399_999));
    measure_source(short, &[0, 119, 239], 0);
    measure_source(long.clone(), &[0, 9999, 19_999], 0);
    measure_source(format!("{long}\n"), &[0, 9999, 19_999, 20_000], 0);
}

/// The only wide row starts well below the viewport. Keep its entire ink,
/// horizontal range, model and history across the plain width feedback.
#[test]
#[ignore = "opt-in native wide last row on an unwrapped source"]
fn source_width_feedback_preserves_offscreen_longest_row() {
    use nsh_core::TextEngine;
    let end = format!("{} 测试 end", "wide279 ".repeat(320));
    let raw = "real\t编辑 e\u{301} 😀\n".repeat(19_999) + &end;
    let tail = EditorPosition::new(19_999, end.encode_utf16().count() as u32);
    SAMPLE.with(|s| s.replace(raw.clone()));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let env = |w| Environment {
        os: Os::Windows,
        window: Size::new(px(w), px(720.)),
        ..Default::default()
    };
    let mut core = Core::new(DWriteTextEngine::default(), env(960.).window);
    core.set_environment(env(960.));
    core.set_task_runtime(rt.handle().clone());
    core.mount_root(&Root::of::<SourceScaleFixture>());
    settle_layout(&mut core, |_| {});
    SAMPLE.with(|s| s.take());
    let (shell, doc) = MOUNTED.with(|f| f.take().unwrap());
    for w in [1120., 960.] {
        core.set_viewport(env(w).window);
        core.set_environment(env(w));
        settle_layout(&mut core, |_| {});
    }
    let file = doc.clone();
    inspect(&mut core, move || {
        let api = file.reference.api::<EditorApi>().unwrap();
        api.set_selections(vec![EditorSelection::caret(tail)]);
        api.reveal_position(tail, true);
    });
    let engine = DWriteTextEngine::default();
    let mut original = None;
    for step in 0..3 {
        if step > 0 {
            let file = doc.clone();
            let editor = shell.clone();
            inspect(&mut core, move || {
                if step == 1 {
                    file.reference
                        .api::<EditorApi>()
                        .unwrap()
                        .insert("X".into());
                } else {
                    editor.run("texzi.edit.undo");
                }
            });
        }
        let mut item = None;
        settle_layout(&mut core, |op| {
            if let MountItem::Text {
                id, text, layout, ..
            } = op
                && text.text.starts_with("wide279 ")
            {
                let lines = engine.lines(&layout);
                assert_eq!(lines.len(), 1);
                item = Some((id, text, lines[0].clone()));
            }
        });
        let (id, text, line) = item.unwrap();
        let expected = if step == 1 { "X" } else { "" };
        // Native TextLine holds geometry. The text belongs to the mounted leaf.
        assert_eq!(text.text.as_str(), format!("{end}{expected}"));
        assert_eq!(line.start, 0);
        assert_eq!(line.end, text.text.encode_utf16().count() as u32);
        let page = core.measure(id).unwrap().page;
        let file = doc.clone();
        let (offset, snapshot) = inspect(&mut core, move || {
            let api = file.reference.api::<EditorApi>().unwrap();
            let expected = EditorPosition::new(tail.line, tail.column + u32::from(step == 1));
            assert_eq!(api.selections(), [EditorSelection::caret(expected)]);
            (api.scroll_offset(), file.source.snapshot().unwrap())
        });
        assert!(snapshot.rope == format!("{raw}{expected}").as_str());
        assert!(offset.x.0 > 10_000.);
        let right = page.x.0 + line.x.0 + line.width.0;
        eprintln!(
            "WIDE step={step} units={} width={} page={} right={right} scroll={}",
            line.end, line.width.0, page.x.0, offset.x.0
        );
        assert!((750.0..=960.).contains(&right));
        if step != 1 {
            assert_eq!(line, *original.get_or_insert_with(|| line.clone()));
        }
    }
}

// Use the same native advance provider as app::Window. No GUI or clipboard
// required. Check both the logical editor and DirectWrite's mounted paint row.
#[test]
#[ignore = "opt-in source End and native hit testing, including unbroken rows"]
fn native_source_end_hit_on_long_rows() {
    use nsh_core::TextEngine;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let mut misses = Vec::new();
    let filter = std::env::var("TEXZI_TEST_NATIVE_CASE").ok();
    for (name, mut raw) in [
        (
            "words",
            (1..=20_000)
                .map(|j| {
                    format!("B{j:05} EDITOR279   0123456789 abcdefghijklmnopqrstuvwxyz   测试 end")
                })
                .collect::<Vec<_>>()
                .join(" "),
        ),
        ("latin", "abcdefghijklmnopqrstuvwxyz".repeat(50_000)),
        ("han", "行至水穷处坐看云起时".repeat(44_000)),
        (
            "code",
            "let result = call(index + 31); // abcdefghijklmnop ".repeat(25_000),
        ),
        (
            "mixed",
            "测试:abcdefghijklmnopqrstuvwxyz,汉字;".repeat(32_000),
        ),
    ] {
        if filter.as_ref().is_some_and(|pick| pick != name) {
            continue;
        }
        SAMPLE.with(|s| s.replace(raw.clone()));
        NATIVE_ADVANCE.set(true);
        let window = Size::new(px(960.), px(640.));
        let mut core = Core::new(DWriteTextEngine::default(), window);
        core.set_environment(Environment {
            os: Os::Windows,
            window,
            ..Default::default()
        });
        core.set_task_runtime(rt.handle().clone());
        let engine = DWriteTextEngine::default();
        let mut latest = None;
        let mut observe = |item| {
            if let MountItem::Text {
                id, text, layout, ..
            } = item
                && (text.text.contains("EDITOR279")
                    || text.text.contains("abcdefgh")
                    || text.text.contains("水穷处"))
            {
                latest = Some((id, text, layout));
            }
        };
        PROOFS.set(0);
        let t = Instant::now();
        core.mount_root(&Root::of::<SourceScaleFixture>());
        settle_layout(&mut core, &mut observe);
        let mounted = t.elapsed().as_micros();
        SAMPLE.with(|s| s.take());
        let (_shell, doc) = MOUNTED.with(|f| f.take().unwrap());
        let mut leaf = latest.expect("initial row");
        let start_x = core.measure(leaf.0).unwrap().page.x.0;
        let half = raw.encode_utf16().count() as u32 / 2;
        eprintln!("PROOFS name={name} mount={}", PROOFS.take());
        for step in 0..8 {
            let file = doc.clone();
            let t = Instant::now();
            inspect(&mut core, move || {
                let api = file.reference.api::<EditorApi>().unwrap();
                match step {
                    0 => api.run(EditorCommand::MoveLineEnd),
                    1 => api.insert("X".into()),
                    2 => api.run(EditorCommand::DeleteBackward),
                    3 => {
                        let position = EditorPosition::new(0, half);
                        api.set_selections(vec![EditorSelection::caret(position)]);
                        api.reveal_position(position, true);
                    }
                    4 => api.run(EditorCommand::MoveLineStart),
                    5 => api.run(EditorCommand::DeleteForward),
                    6 => api.reveal_position(EditorPosition::new(0, half), true),
                    _ => api.reveal_primary_caret(None),
                }
            });
            settle_layout(&mut core, |item| {
                if let MountItem::Text {
                    id, text, layout, ..
                } = item
                    && (text.text.contains("EDITOR279")
                        || text.text.contains("abcdefgh")
                        || text.text.contains("水穷处"))
                {
                    leaf = (id, text, layout);
                }
            });
            let elapsed = t.elapsed().as_micros();
            if step == 1 {
                raw.push('X');
            }
            if step == 2 {
                assert_eq!(raw.pop(), Some('X'));
            }
            if step == 5 {
                raw.remove(0);
            }
            let units = if step == 3 {
                half
            } else if step > 3 {
                0
            } else {
                raw.encode_utf16().count() as u32
            };
            let file = doc.clone();
            let (snapshot, scroll, caret) = inspect(&mut core, move || {
                let api = file.reference.api::<EditorApi>().unwrap();
                assert_eq!(
                    api.selections(),
                    [EditorSelection::caret(EditorPosition::new(0, units))]
                );
                // The headless pump does not acknowledge native scrolling. Both
                // ranges share the same page origin, which cancels out here.
                let zero = EditorPosition::new(0, 0);
                let x0 = api.range_bounds(nsh_base::editor::EditorRange::new(zero, zero))[0]
                    .page_bounds
                    .origin
                    .x
                    .0;
                let bounds = if step == 6 {
                    let target = EditorPosition::new(0, half);
                    api.range_bounds(nsh_base::editor::EditorRange::new(target, target))[0]
                        .page_bounds
                } else {
                    api.caret_bounds().unwrap().page_bounds
                };
                let caret = bounds.origin.x.0 + bounds.size.width.0 / 2. - x0;
                (
                    file.source.snapshot().unwrap(),
                    api.scroll_offset().x.0,
                    caret,
                )
            });
            assert!(snapshot.rope == raw.as_str());
            let (id, text, layout) = &leaf;
            let page = core.measure(*id).unwrap().page;
            let lines = engine.lines(layout);
            assert_eq!(lines.len(), 1);
            let line = &lines[0];
            let right = page.x.0 + line.x.0 + line.width.0;
            let probe = start_x + (caret - scroll);
            let hit = engine
                .hit_test(
                    layout,
                    nsh_core::geometry::point(px(probe - page.x.0), line.y),
                )
                .offset;
            let end_hit = engine
                .hit_test(
                    layout,
                    nsh_core::geometry::point(px(right - page.x.0 - 1.), line.y),
                )
                .offset;
            let n = text.text.encode_utf16().count() as u32;
            let proofs = PROOFS.take();
            eprintln!(
                "SOURCE_NATIVE name={name} step={step} mount_us={mounted} elapsed_us={elapsed} units={units} paint_units={n} line_end={} x={right} scroll={scroll} caret={probe} hit={hit} end_hit={end_hit} proofs={proofs}",
                line.end
            );
            if matches!(name, "latin" | "mixed")
                && std::env::var_os("TEXZI_TEST_NATIVE_FULL").is_none()
            {
                assert_eq!(
                    proofs > 0,
                    matches!(step, 1 | 2 | 5),
                    "unexpected full-row verification in {name} step {step}"
                );
            }
            if step < 3 {
                assert!(raw.ends_with(text.text.as_str()));
                // DirectWrite's line.width excludes trailing ASCII spaces.
                // Probe the visible ink and the position after all spaces.
                let ink_end = text.text.trim_end_matches(' ').encode_utf16().count() as u32;
                if !(760.0..=960.0).contains(&right)
                    || n != line.end
                    || end_hit != ink_end
                    || hit != n
                {
                    misses.push((name, step));
                }
            } else if step == 3 || step == 6 {
                let logical = raw.encode_utf16().collect::<Vec<_>>();
                let painted = text.text.encode_utf16().collect::<Vec<_>>();
                if !half
                    .checked_sub(hit)
                    .is_some_and(|at| logical[at as usize..].starts_with(&painted))
                {
                    misses.push((name, step));
                }
                assert!((320.0..=960.0).contains(&probe));
            } else {
                assert_eq!(hit, 0);
                assert!(raw.starts_with(text.text.as_str()));
                assert_eq!(scroll, 0.);
            }
        }
        if name == "latin" && std::env::var_os("TEXZI_TEST_NATIVE_FULL").is_none() {
            for (ratio, scale) in [(1.25, 1.), (1.25, 1.25), (1., 1.)] {
                // Match nsh-engine: propagate the same scale to text layout and the UI.
                core.set_font_scale(scale);
                core.set_environment(Environment {
                    os: Os::Windows,
                    window,
                    pixel_ratio: ratio,
                    font_scale: scale,
                    ..Default::default()
                });
                settle_layout(&mut core, |_| {});
                let proofs = PROOFS.take();
                eprintln!("NATIVE_SCALE ratio={ratio} scale={scale} proofs={proofs}");
                assert!(proofs > 0);
                let file = doc.clone();
                inspect(&mut core, move || {
                    file.reference
                        .api::<EditorApi>()
                        .unwrap()
                        .run(EditorCommand::MoveLineEnd)
                });
                let mut drawn = None;
                settle_layout(&mut core, |item| {
                    if let MountItem::Text {
                        id, text, layout, ..
                    } = item
                        && text.text.contains("abcdefgh")
                    {
                        drawn = Some((id, text, layout));
                    }
                });
                let (id, text, layout) = drawn.expect("end leaf after changing scale");
                let right = core.measure(id).unwrap().page.x.0 + engine.lines(&layout)[0].width.0;
                assert!(raw.ends_with(text.text.as_str()));
                assert!(
                    (760.0..=960.0).contains(&right),
                    "end after scale at {right}"
                );
                let file = doc.clone();
                inspect(&mut core, move || {
                    file.reference
                        .api::<EditorApi>()
                        .unwrap()
                        .run(EditorCommand::MoveLineStart)
                });
                settle_layout(&mut core, |_| {});
                PROOFS.set(0);
            }
        }
    }
    assert!(misses.is_empty(), "last glyph not reachable at {misses:?}");
}

#[test]
fn source_reveal_refreshes_an_actually_unfolded_row() {
    use nsh_base::editor::EditorFoldRange;
    let raw = "start\nfold\nhidden target\nend";
    SAMPLE.with(|s| s.replace(raw.to_owned()));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let window = Size::new(px(960.), px(640.));
    let mut core = Core::new(DWriteTextEngine::default(), window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::of::<SourceScaleFixture>());
    settle_layout(&mut core, |_| {});
    SAMPLE.with(|s| s.take());
    let (_shell, doc) = MOUNTED.with(|s| s.take().unwrap());
    let d = doc.clone();
    inspect(&mut core, move || {
        let api = d.reference.api::<EditorApi>().unwrap();
        api.fold_range(EditorFoldRange::new(1, 2));
        assert_eq!(api.folds(), [EditorFoldRange::new(1, 2)]);
    });
    settle_layout(&mut core, |_| {});
    let d = doc.clone();
    inspect(&mut core, move || {
        d.reference
            .api::<EditorApi>()
            .unwrap()
            .reveal_position(EditorPosition::new(2, 3), true)
    });
    let mut drawn = false;
    settle_layout(&mut core, |item| {
        if let MountItem::Text { text, .. } = item
            && text.text == "hidden target"
        {
            drawn = true;
        }
    });
    assert!(drawn);
    inspect(&mut core, move || {
        let api = doc.reference.api::<EditorApi>().unwrap();
        assert!(api.folds().is_empty());
        assert!(doc.source.snapshot().unwrap().rope == raw);
    });
}
