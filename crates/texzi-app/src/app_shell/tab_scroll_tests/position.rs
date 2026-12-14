use super::*;

thread_local! {
    static LAYOUT: Cell<(bool,u32)> = const { Cell::new((false,16)) };
}

#[component]
fn PositionWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    let startup = shell.primary().unwrap().id;
    let (shelf, size) = LAYOUT.get();
    shell.settings.apply(
        settings::WORKBENCH_LAYOUT,
        None,
        Some(if shelf { "bookshelf" } else { "modern" }.into()),
    );
    shell
        .settings
        .apply(settings::FONT_SIZE, None, Some(size.into()));
    let body = (1..=150)
        .map(|i| format!("Line {i:03} abcdefghijklmnop"))
        .collect::<Vec<_>>()
        .join("\n");
    let a = shell.add_with_mode(NativeView::fixture(&body), Some(FIRST.into()), Some(false));
    a.wrap.set(Some(false));
    shell.add_with_mode(
        NativeView::fixture("Second"),
        Some(SECOND.into()),
        Some(false),
    );
    shell.remove_tab(startup, CloseHistory::Forget);
    shell.activate_primary(a.id);
    TEST_SHELL.set(Some(shell.clone()));
    render_shell(shell)
}

fn scene(
    shelf: bool,
    width: f32,
    font: u32,
    rt: &tokio::runtime::Runtime,
) -> (Core<ApproxTextEngine>, Mounts) {
    LAYOUT.set((shelf, font));
    let size = Size::new(px(width), px(639.0));
    let mut core = Core::new(ApproxTextEngine, size);
    let mut env = Environment {
        os: Os::Windows,
        window: size,
        reduce_motion: true,
        ..Default::default()
    };
    env.title_bar.right = px(138.0);
    core.set_environment(env);
    core.set_task_runtime(rt.handle().clone());
    core.mount_root(&Root::new::<PositionWorkbench>(|| ()));
    let mut mounts = Mounts {
        apply_initial: true,
        ..Default::default()
    };
    mounts.pump(&mut core);
    (core, mounts)
}

#[test]
fn returning_tab_seeds_the_visible_caret_at_the_new_font_size() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    for (from, to, col, visible) in [
        (16, 16, 11, true),
        (16, 12, 11, true),
        (12, 24, 10, true),
        (16, 12, 11, false),
    ] {
        let (mut core, mut m) = scene(false, 960.0, from, &rt);
        let before = inspect(&mut core, move |s| {
            let d = s.current().unwrap();
            d.source.go_to_line_column(145, col).unwrap();
            (
                d.source.snapshot().unwrap().revision,
                d.source.is_dirty().unwrap(),
            )
        });
        m.pump(&mut core);
        let y = if visible {
            144.0 * from as f32 * 1.5 - 445.0
        } else {
            770.0
        };
        let offset = point(px(0.0), px(y));
        inspect(&mut core, move |s| {
            s.current()
                .unwrap()
                .reference
                .api::<EditorApi>()
                .unwrap()
                .set_scroll_offset(offset)
        });
        m.pump(&mut core);
        let id = m
            .scrolls
            .iter()
            .find(|(_, p)| *p == offset)
            .expect("vertical scroll")
            .0;
        acknowledge_scroll(&mut core, id, offset);
        m.pump(&mut core);
        let caret = |c: &mut Core<ApproxTextEngine>| {
            inspect(c, |s| {
                let api = s.current().unwrap().reference.api::<EditorApi>().unwrap();
                let (b, height) = api.caret_viewport_bounds().unwrap();
                (
                    b.bounds.origin.y.0,
                    b.bounds.size.height.0,
                    height,
                    api.scroll_offset().y.0,
                )
            })
        };
        let (top, h, height, _) = caret(&mut core);
        assert_eq!(
            top >= 0.0 && top + h <= height + 0.5,
            visible,
            "before {top} {h} {height}"
        );
        m.press_document(&mut core, SECOND);
        inspect(&mut core, |s| s.show_settings());
        m.pump(&mut core);
        inspect(&mut core, move |s| {
            s.settings.apply(settings::FONT_SIZE, None, Some(to.into()));
        });
        m.pump(&mut core);
        m.press_document(&mut core, FIRST);
        let (_, _, _, seed) = caret(&mut core);
        let initial = m.initial_scrolls.clone();
        let &(id, request) = initial
            .iter()
            .find(|(_, p)| p.y == px(seed))
            .expect("first mount scroll");
        let (_, content, viewport, _) = core.scroll_listener(id).unwrap();
        let applied = point(
            request.x,
            request
                .y
                .min((content.height - viewport.height).max(px(0.0))),
        );
        acknowledge_scroll(&mut core, id, applied);
        m.pump(&mut core);
        let (top, h, height, _) = caret(&mut core);
        eprintln!(
            "{from}->{to} visible={visible} y={y} seed={seed} caret={top} h={h} viewport={height} scrolls={:?}",
            initial
        );
        assert!((h - to as f32 * 1.5).abs() < 0.5);
        assert!(seed > 0.0);
        assert_eq!(
            applied, request,
            "first offset cannot depend on native clamping"
        );
        assert_eq!(top >= 0.0 && top + h <= height + 0.5, visible);
        if from == to {
            assert_eq!(seed, y);
        }
        let (cursor, after) = inspect(&mut core, |s| {
            let d = s.current().unwrap();
            (
                d.source.cursor_status(),
                (
                    d.source.snapshot().unwrap().revision,
                    d.source.is_dirty().unwrap(),
                ),
            )
        });
        assert_eq!(cursor, Some(format!("行 145，列 {col}")));
        assert_eq!(before, after);
        TEST_SHELL.take();
    }
}

#[test]
fn bookshelf_external_filename_stays_readable_across_title_breakpoint() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    for width in [480., 479., 481., 490., 500., 510., 520., 540., 960., 335.] {
        let (mut core, mut m) = scene(true, width, 16, &rt);
        for segment in ["目录abc", "目录 abc"] {
            let path = PathBuf::from(format!(
                "D:/{}报告-2026-12.md",
                format!("{segment}/").repeat(19)
            ));
            inspect(&mut core, move |s| {
                s.current().unwrap().path.set(Some(path))
            });
            m.pump(&mut core);
            let rect = |label: &str| {
                let (&id, _) = m
                    .labels
                    .iter()
                    .find(|(id, name)| name.as_str() == label && core.measure(**id).is_some())
                    .unwrap_or_else(|| panic!("missing {label} at {width}"));
                let b = core.measure(id).unwrap();
                (b.page.x.0, b.page.y.0, b.frame.size.width.0)
            };
            let badge = rect("外部");
            let file = rect("浏览：报告-2026-12.md");
            let files = rect("打开的文件");
            eprintln!("width={width} badge={badge:?} file={file:?} files={files:?}");
            assert!(
                badge.2 >= 23.0
                    && file.2 >= 72.0
                    && file.0 >= badge.0 + badge.2
                    && file.0 + file.2 <= files.0 + 1.0
            );
            assert!(files.0 + files.2 <= width);
        }
        TEST_SHELL.take();
    }
}

#[test]
fn activated_tabs_reveal_settings_reopen_new_and_retained_documents() {
    use tab_actions::Target;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    for width in [960., 1260.] {
        let (mut core, mut m) = scene(false, width, 16, &rt);
        inspect(&mut core, |s| {
            s.add_with_mode(
                NativeView::fixture("Third"),
                Some("QA151-very-long-third-document.md".into()),
                Some(false),
            );
            s.activate_primary(fixture_document(&s, SECOND).id);
        });
        m.pump(&mut core);
        let expect_visible = |core: &mut Core<ApproxTextEngine>, m: &mut Mounts| {
            let (strip, target) = inspect(core, |s| {
                let t = if s.settings_active() {
                    Target::Settings
                } else {
                    Target::Document(s.current().unwrap().id)
                };
                (
                    s.tab_drag.strip.node().unwrap(),
                    tab_drag::mounted_anchor(&s, t).node().unwrap(),
                )
            });
            let mut commands = Vec::new();
            for _ in 0..3 {
                for &(id, offset) in &m.scrolls {
                    if id == strip {
                        commands.push(offset.x.0);
                        core.set_scroll_offset(id, offset, u32::MAX);
                    }
                }
                core.run_frame(std::time::Instant::now());
                m.pump(core);
            }
            let track = core.measure(strip).unwrap();
            let tab = core.measure(target).unwrap();
            let start = (tab.page.x - track.page.x).0;
            eprintln!(
                "width={width} start={start} tab={} track={} commands={commands:?}",
                tab.frame.size.width.0, track.frame.size.width.0
            );
            assert!(
                tab.frame.size.width.0 > 40.0
                    && start >= -1.0
                    && start + tab.frame.size.width.0 <= track.frame.size.width.0 + 1.0
            );
        };
        for _ in 0..2 {
            inspect(&mut core, |s| s.show_settings());
            m.pump(&mut core);
            expect_visible(&mut core, &mut m);
            inspect(&mut core, |s| s.dismiss_settings(true));
            m.pump(&mut core);
            expect_visible(&mut core, &mut m);
        }
        inspect(&mut core, |s| {
            s.add_with_mode(
                NativeView::fixture("Fourth"),
                Some("QA151-very-long-fourth-document.md".into()),
                Some(false),
            );
        });
        m.pump(&mut core);
        expect_visible(&mut core, &mut m);
        m.press_document(&mut core, FIRST);
        expect_visible(&mut core, &mut m);
        TEST_SHELL.take();
    }
}
