use super::*;
use nsh_base::editor::{EditorCommand, EditorPosition, EditorSelection};
use nsh_platform_windows::DWriteTextEngine;

const LINES: u32 = 500_000;
thread_local! {
    static SAMPLE: RefCell<String> = const { RefCell::new(String::new()) };
}

#[component]
fn SourceScaleFixture() -> impl IntoElement {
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
