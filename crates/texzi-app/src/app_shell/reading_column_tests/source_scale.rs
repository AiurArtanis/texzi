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
    for line in [0, LINES / 2, LINES - 1] {
        let caret = EditorPosition::new(line, 7);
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
            + 7;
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
            assert_eq!(snapshot.rope, raw.as_str());
            let pos = at + usize::from(insert);
            assert_eq!(snapshot.selections.ranges, [(pos, pos)]);
        }
    }
}
