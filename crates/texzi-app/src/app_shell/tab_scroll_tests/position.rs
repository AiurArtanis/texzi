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
    scene_with_motion(shelf, width, font, rt, true)
}

fn scene_with_motion(
    shelf: bool,
    width: f32,
    font: u32,
    rt: &tokio::runtime::Runtime,
    reduce_motion: bool,
) -> (Core<ApproxTextEngine>, Mounts) {
    LAYOUT.set((shelf, font));
    let size = Size::new(px(width), px(639.0));
    let mut core = Core::new(ApproxTextEngine, size);
    let mut env = Environment {
        os: Os::Windows,
        window: size,
        reduce_motion,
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
                    && file.2 >= 96.0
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
    for width in [335., 480., 540., 960., 1260.] {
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
        // Switching back recreates the horizontal strip. The same active tab
        // must be revealed even though no new activation command is issued.
        for layout in ["bookshelf", "modern"] {
            inspect(&mut core, move |s| {
                s.settings
                    .apply(settings::WORKBENCH_LAYOUT, None, Some(layout.into()));
            });
            m.pump(&mut core);
        }
        expect_visible(&mut core, &mut m);
        m.press_document(&mut core, FIRST);
        expect_visible(&mut core, &mut m);
        TEST_SHELL.take();
    }
}

// The overlay may grow to the left, but it must not relayout either neighbour.
#[test]
fn mode_picker_keeps_fixed_icon_slots_and_tracks_the_active_mode_in_both_layouts() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    for shelf in [false, true] {
        for width in [335., 960.] {
            let (mut core, mut m) = scene(shelf, width, 16, &rt);
            let id_for = |m: &Mounts, name: &str| {
                *m.ids
                    .iter()
                    .find(|(_, s)| s.as_str() == name)
                    .unwrap_or_else(|| panic!("missing {name}"))
                    .0
            };
            let control = id_for(&m, "texzi.editor.mode-toggle");
            let bounds = |c: &Core<ApproxTextEngine>, id| {
                let b = c.measure(id).unwrap();
                (
                    b.page.x.0,
                    b.page.y.0,
                    b.frame.size.width.0,
                    b.frame.size.height.0,
                )
            };
            let start = bounds(&core, control);
            assert_eq!((start.2, start.3), (56., 24.));
            let split = (!shelf).then(|| id_for(&m, workbench_chrome::OMNIBAR_SPLIT_ID));
            let before = split.map(|id| bounds(&core, id));
            if let Some((x, y, _, _)) = before {
                assert_eq!(x - start.0 - start.2, 6. + mode_switch::WING);
                assert!((y - start.1).abs() <= 1.);
            }
            let document = inspect(&mut core, |s| s.current().unwrap());
            let revision = document.source.snapshot().unwrap().revision;
            let thumb = id_for(&m, "texzi.editor.mode-thumb");
            let thumb_start = bounds(&core, thumb);
            assert_eq!((thumb_start.0 - start.0, thumb_start.2), (28., 28.));
            for event in [EventKind::MouseEnter, EventKind::MouseLeave] {
                core.component_event(
                    id_for(&m, "texzi.editor.mode-pill"),
                    event,
                    &EventPayload::Mouse(nsh_core::MouseEvent::default()),
                );
                m.pump(&mut core);
                assert_eq!(bounds(&core, control), start, "the anchor never moves");
                let pill = bounds(&core, id_for(&m, "texzi.editor.mode-pill"));
                assert_eq!(pill.0 + pill.2 * 0.5, start.0 + 28., "fixed seam");
                assert!(pill.0 >= 0. && pill.0 + pill.2 <= width);
                let thumb_now = bounds(&core, thumb);
                assert_eq!(thumb_now.0, start.0 + 28.);
                assert_eq!(thumb_now.2, pill.2 * 0.5);
                assert_eq!(
                    pill.2,
                    if matches!(event, EventKind::MouseEnter) {
                        56. + 2. * mode_switch::WING
                    } else {
                        56.
                    }
                );
                if let Some((x, ..)) = before {
                    assert!(pill.0 + pill.2 <= x - 6.);
                }
                assert_eq!(before, split.map(|id| bounds(&core, id)));
            }
            for (label, want) in [("切换到富文本", true), ("切换到纯文本", false)] {
                if width == 960. {
                    let (active, key) = if want {
                        ("纯文本模式", "left")
                    } else {
                        ("富文本模式", "right")
                    };
                    let node = *m
                        .labels
                        .iter()
                        .find(|(_, name)| name.as_str() == active)
                        .expect("checked mode")
                        .0;
                    core.set_input_modality(nsh_core::platform::InputModality::Keyboard);
                    core.set_states(node, nsh_core::tailwind::state::FOCUSED);
                    core.component_event(node, EventKind::Focus, &EventPayload::None);
                    m.pump(&mut core);
                    let pill = bounds(&core, id_for(&m, "texzi.editor.mode-pill"));
                    assert_eq!(pill.2, 152., "focus within");
                    let stroke = nsh_core::keymap::Keystroke::parse_with(key, false).unwrap();
                    let command = m
                        .keys
                        .as_ref()
                        .unwrap()
                        .find(stroke, false, false)
                        .fired()
                        .expect("arrow in radio group");
                    assert!(core.component_event(
                        nsh_core::ROOT_ID,
                        EventKind::KeyCommand,
                        &EventPayload::Value(PayloadValue::Number(command as f64))
                    ));
                    core.set_states(node, 0);
                    core.component_event(node, EventKind::Blur, &EventPayload::None);
                    m.pump(&mut core);
                } else {
                    m.press(&mut core, label);
                }
                // Rich projection runs on the blocking pool. Pump until that request settles.
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                loop {
                    core.run_frame(std::time::Instant::now());
                    m.pump(&mut core);
                    let state = inspect(&mut core, |s| {
                        let doc = s.current().unwrap();
                        (doc.pending_mode.get(), doc.displayed_rich())
                    });
                    if state.0.is_none() {
                        eprintln!("{label} settled {state:?}");
                        break;
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "{label} still waiting: {state:?}"
                    );
                    std::thread::yield_now();
                }
                assert!(
                    inspect(&mut core, move |s| {
                        let doc = s.current().unwrap();
                        doc.pending_mode.get().is_none()
                            && doc.displayed_rich() == want
                            && if want {
                                doc.rich_reference.api::<RichEditorApi>().is_some()
                            } else {
                                doc.reference.api::<EditorApi>().is_some()
                            }
                    }),
                    "mode request {label} {shelf} {width}"
                );
                assert_eq!(control, id_for(&m, "texzi.editor.mode-toggle"));
                let end = bounds(&core, control);
                if want {
                    let more = *m
                        .labels
                        .iter()
                        .find(|(_, s)| s.as_str() == "格式命令")
                        .unwrap()
                        .0;
                    let original_more = bounds(&core, more);
                    let body = id_for(&m, "texzi.editor.reading-column");
                    let before_body = bounds(&core, body);
                    for event in [EventKind::MouseEnter, EventKind::MouseLeave] {
                        assert!(core.component_event(
                            id_for(&m, "texzi.editor.mode-pill"),
                            event,
                            &EventPayload::Mouse(nsh_core::MouseEvent::default())
                        ));
                        m.pump(&mut core);
                        let b = bounds(&core, id_for(&m, "texzi.editor.mode-pill"));
                        let menu = bounds(&core, more);
                        let thumb_now = bounds(&core, thumb);
                        eprintln!(
                            "rich shelf={shelf} width={width} more={menu:?} mode={b:?} active={thumb_now:?}"
                        );
                        assert_eq!(b.0 + b.2 * 0.5, end.0 + 28.);
                        assert_eq!(b.0 - (menu.0 + menu.2), 4.);
                        assert!(menu.0 >= 0.);
                        assert_eq!((thumb_now.0, thumb_now.2), (b.0, b.2 * 0.5));
                        assert_eq!(bounds(&core, body), before_body);
                    }
                    assert_eq!(bounds(&core, more), original_more);
                }
                assert_eq!(id_for(&m, "texzi.editor.mode-thumb"), thumb);
                // Reduced motion follows the checked radio in this same layout.
                assert_eq!(
                    bounds(&core, thumb).0 - end.0,
                    if want { 0.0 } else { 28.0 }
                );
                if !shelf && want {
                    assert_eq!(end.0 - start.0, 30.);
                    assert!((end.1 - start.1 - workbench_chrome::OMNIBAR_HEIGHT - 5.).abs() <= 1.);
                } else {
                    assert_eq!(end, start);
                }
                assert_eq!(before, split.map(|id| bounds(&core, id)));
            }
            assert_eq!(document.source.snapshot().unwrap().revision, revision);
            assert!(!document.source.is_dirty().unwrap());
            TEST_SHELL.take();
        }
    }
}

#[test]
fn mode_picker_keeps_its_seam_and_both_icons_still_through_hover() {
    use nsh_core::time::{Clock, now};
    use std::time::{Duration, SystemTime};
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    for shelf in [false, true] {
        let (mut core, mut m) = scene_with_motion(shelf, 960., 16, &rt, false);
        inspect(&mut core, |s| {
            s.settings
                .apply(settings::UI_LANGUAGE, None, Some("en".into()));
        });
        m.pump(&mut core);
        let id = |name: &str| *m.ids.iter().find(|(_, v)| v.as_str() == name).unwrap().0;
        let group = id("texzi.editor.mode-toggle");
        let column = id("texzi.editor.reading-column");
        let label = |name: &str| {
            *m.labels
                .iter()
                .find(|(_, v)| v.as_str() == name)
                .unwrap_or_else(|| panic!("{name} {:?}", m.labels))
                .0
        };
        let left = label("Switch to Rich Text");
        let right = label("Plain Text Mode");
        let initial = core.measure(group).unwrap();
        let seam = initial.page.x.0 + 28.;
        let pill = id("texzi.editor.mode-pill");
        let body = core.measure(column).unwrap();
        let check = |core: &Core<ApproxTextEngine>, phase: &str| {
            let (g, l, r) = (
                core.measure(pill).unwrap(),
                core.measure(left).unwrap(),
                core.measure(right).unwrap(),
            );
            let pane = core.measure(column).unwrap();
            assert_eq!((body.page, body.frame.size), (pane.page, pane.frame.size));
            let end = |b: &nsh_core::Measurement| b.page.x.0 + b.frame.size.width.0;
            eprintln!(
                "mode shelf={shelf} {phase} [{},{},{}) body={:?}",
                g.page.x.0,
                r.page.x.0,
                end(&g),
                pane.page
            );
            assert_eq!(
                (l.page.x.0, end(&l), r.page.x.0, end(&r)),
                (g.page.x.0, seam, seam, end(&g))
            );
            assert_eq!(seam - g.page.x.0, end(&g) - seam, "equal wings");
            assert_eq!(core.measure(group).unwrap().page, initial.page);
            assert!((l.frame.size.width.0 - r.frame.size.width.0).abs() <= 1.);
            assert_eq!((l.frame.size.height.0, r.frame.size.height.0), (24., 24.));
            g.frame.size.width.0
        };
        assert_eq!(check(&core, "closed"), 56.);
        for (event, stage, goal) in [
            (EventKind::MouseEnter, "open", 152.),
            (EventKind::MouseLeave, "close", 56.),
        ] {
            assert!(core.component_event(
                pill,
                event,
                &EventPayload::Mouse(nsh_core::MouseEvent::default())
            ));
            m.pump(&mut core);
            for ms in [32, 128] {
                clock.advance_to(now() + Duration::from_millis(ms));
                core.run_frame(now());
                m.pump(&mut core);
                let w = check(&core, stage);
                if ms == 32 {
                    assert!(w > 56. && w < 152.);
                } else {
                    assert_eq!(w, goal);
                }
            }
            assert!(inspect(&mut core, |s| !s
                .current()
                .unwrap()
                .displayed_rich()));
        }
        TEST_SHELL.take();
    }
}

#[test]
fn mode_picker_each_split_owns_its_reveal() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    for shelf in [false, true] {
        TEST_RICH.set(false);
        TEST_SPLIT.set(Some(shelf));
        let size = Size::new(px(960.), px(640.));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            reduce_motion: true,
            ..Default::default()
        });
        core.set_task_runtime(rt.handle().clone());
        core.mount_root(&Root::new::<TabScrollWorkbench>(|| ()));
        let mut m = Mounts::default();
        m.pump(&mut core);
        let groups: Vec<_> = m
            .ids
            .iter()
            .filter(|(_, v)| v.as_str() == "texzi.editor.mode-pill")
            .map(|(&id, _)| (id, core.measure(id).unwrap()))
            .collect();
        assert_eq!(groups.len(), 2);
        for (id, start) in &groups {
            for (event, open) in [
                (EventKind::MouseEnter, true),
                (EventKind::MouseLeave, false),
            ] {
                assert!(core.component_event(
                    *id,
                    event,
                    &EventPayload::Mouse(nsh_core::MouseEvent::default())
                ));
                m.pump(&mut core);
                let g = core.measure(*id).unwrap();
                assert_eq!(
                    g.page.x.0 + g.frame.size.width.0 * 0.5,
                    start.page.x.0 + 28.
                );
                assert_eq!(g.frame.size.width.0, if open { 152. } else { 56. });
                let (other, prev) = groups.iter().find(|(n, _)| n != id).unwrap();
                let neighbour = core.measure(*other).unwrap();
                assert_eq!(
                    (neighbour.page, neighbour.frame.size),
                    (prev.page, prev.frame.size)
                );
                eprintln!("split shelf={shelf} id={id:?} open={open} {g:?} other={neighbour:?}");
            }
        }
        TEST_SPLIT.set(None);
        TEST_SHELL.take();
    }
}
#[test]
fn mode_picker_reverses_from_the_visible_thumb_without_delaying_the_checked_mode() {
    use nsh_core::time::{Clock, now};
    use std::time::{Duration, SystemTime};
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let clock = Clock::manual(SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let (mut core, mut m) = scene_with_motion(true, 960., 16, &rt, false);
    let node = |name: &str| *m.ids.iter().find(|(_, v)| v.as_str() == name).unwrap().0;
    let group = node("texzi.editor.mode-toggle");
    let thumb = node("texzi.editor.mode-thumb");
    let start = core.measure(group).unwrap();
    let pos = |core: &Core<ApproxTextEngine>| {
        assert_eq!(core.measure(group).unwrap().page, start.page);
        core.measure(thumb).unwrap().page.x.0 - start.page.x.0
    };
    assert_eq!(pos(&core), 28.);
    let switch = |core: &mut Core<ApproxTextEngine>, m: &mut Mounts, label: &str, rich: bool| {
        m.press(core, label);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            core.run_frame(now());
            m.pump(core);
            if inspect(core, move |s| {
                let doc = s.current().unwrap();
                doc.pending_mode.get().is_none() && doc.displayed_rich() == rich
            }) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{label} waited for animation"
            );
            std::thread::yield_now();
        }
    };
    let tick = |core: &mut Core<ApproxTextEngine>, m: &mut Mounts, ms| {
        clock.advance_to(now() + Duration::from_millis(ms));
        core.run_frame(now());
        m.pump(core);
        pos(core)
    };
    switch(&mut core, &mut m, "切换到富文本", true);
    assert_eq!(pos(&core), 28.);
    let middle = tick(&mut core, &mut m, 32);
    assert!(middle > 0. && middle < 28., "mid-slide {middle}");
    switch(&mut core, &mut m, "切换到纯文本", false);
    assert_eq!(pos(&core), middle);
    let returning = tick(&mut core, &mut m, 32);
    assert!(
        returning > middle && returning < 28.,
        "reversed {returning}"
    );
    assert_eq!(tick(&mut core, &mut m, 118), 28.);
    TEST_SHELL.take();
}

const BATCH: [&str; 9] = [
    "reopen", "em", "strong", "code", "h1", "quote", "ul", "ol", "para",
];

fn batch_root() -> PathBuf {
    std::env::temp_dir().join(format!("texzi-cold-tabs-{}", std::process::id()))
}

#[component]
fn ColdTabs() -> impl IntoElement {
    let shell = Shell::new();
    shell
        .settings
        .apply(settings::WORKBENCH_LAYOUT, None, Some("modern".into()));
    shell.open_launch_request(&StartupLaunchRequest {
        files: BATCH
            .map(|stem| batch_root().join(format!("{stem}.md")))
            .into(),
        ..Default::default()
    });
    TEST_SHELL.set(Some(shell.clone()));
    render_shell(shell)
}

#[test]
fn cold_batch_keeps_selected_tab_visible_when_title_space_settles() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let dir = batch_root();
    std::fs::create_dir(&dir).unwrap();
    for stem in BATCH {
        std::fs::write(dir.join(format!("{stem}.md")), "ab").unwrap();
    }
    let size = Size::new(px(960.), px(640.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_task_runtime(rt.handle().clone());
    let mut m = Mounts {
        apply_initial: true,
        ..Default::default()
    };
    let mut previous = None;
    for inset in [0., 138.] {
        let mut env = Environment {
            os: Os::Windows,
            window: size,
            reduce_motion: true,
            ..Default::default()
        };
        env.title_bar.right = px(inset);
        core.set_environment(env);
        if previous.is_none() {
            core.mount_root(&Root::new::<ColdTabs>(|| ()));
        }
        m.pump(&mut core);
        let ids = inspect(&mut core, |s| {
            assert_eq!(s.docs.with(|docs| docs.len()), BATCH.len());
            let doc = s.current().unwrap();
            assert_eq!(doc.name(), "para.md");
            (
                s.tab_drag.strip.node().unwrap(),
                tab_drag::mounted_anchor(&s, tab_actions::Target::Document(doc.id))
                    .node()
                    .unwrap(),
            )
        });
        if let Some(old) = previous {
            assert_eq!(old, ids);
        }
        previous = Some(ids);
        let (strip, target) = ids;
        let mut commands = Vec::new();
        for _ in 0..3 {
            for &(id, offset) in &m.scrolls {
                if id == strip {
                    commands.push(offset.x.0);
                    core.set_scroll_offset(id, offset, u32::MAX);
                }
            }
            core.run_frame(std::time::Instant::now());
            m.pump(&mut core);
        }
        let track = core.measure(strip).unwrap();
        let tab = core.measure(target).unwrap();
        let start = (tab.page.x - track.page.x).0;
        let end = start + tab.frame.size.width.0;
        eprintln!(
            "inset={inset} tab={start}..{end} width={} commands={commands:?}",
            track.frame.size.width.0
        );
        assert!(
            tab.frame.size.width.0 > 40. && start >= -1. && end <= track.frame.size.width.0 + 1.
        );
    }
    TEST_SHELL.take();
    drop(core);
    for stem in BATCH {
        std::fs::remove_file(dir.join(format!("{stem}.md"))).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn three_documents_reveal_read_only_results_inside_the_live_strip() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let root = std::env::temp_dir().join(format!("texzi-results-tabs-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let paths = ["东甲", "西乙"].map(|folder| {
        let dir = root.join(folder);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("同名.md");
        std::fs::write(
            &path,
            if folder == "东甲" {
                "前星轨后星轨"
            } else {
                "星轨"
            },
        )
        .unwrap();
        path
    });
    let (mut core, mut m) = scene(false, 960., 16, &rt);
    let files = paths.clone();
    let dir = root.clone();
    let (strip, listing) = inspect(&mut core, move |s| {
        let old = [
            fixture_document(&s, FIRST).id,
            fixture_document(&s, SECOND).id,
        ];
        for path in files {
            s.add_with_mode(
                NativeView::open_file(&path).unwrap(),
                Some(path),
                Some(false),
            );
        }
        for id in old {
            s.remove_tab(id, CloseHistory::Forget);
        }
        let path = dir.join("新稿.md");
        std::fs::write(&path, "原盘").unwrap();
        let draft = NativeView::open_file(&path).unwrap();
        let before = draft.snapshot().unwrap();
        draft
            .edit(
                before.revision,
                before.view_epoch,
                vec![(0..0, "星轨".into())],
                ExternalSelections {
                    ranges: vec![(6, 6)],
                    primary: 0,
                },
                ExternalEditKind::Typing,
            )
            .unwrap();
        s.add_with_mode(draft, Some(path), Some(false));
        assert_eq!(s.docs.with(|d| d.len()), 3);
        let listing = results::publish_folder_fixture(&s, dir);
        (s.tab_drag.strip.node().unwrap(), listing)
    });
    m.pump(&mut core);
    for _ in 0..3 {
        for &(id, offset) in &m.scrolls {
            if id == strip {
                core.set_scroll_offset(id, offset, u32::MAX);
            }
        }
        core.run_frame(std::time::Instant::now());
        m.pump(&mut core);
    }
    let bounds = |label: &str| {
        let id = m
            .labels
            .iter()
            .find(|(_, name)| name.as_str() == label)
            .unwrap_or_else(|| panic!("missing {label}"))
            .0;
        core.measure(*id).unwrap()
    };
    let track = core.measure(strip).unwrap();
    let title = bounds("搜索结果 · 只读 · 星轨");
    let close = bounds("关闭搜索结果");
    let add = bounds("新建标签");
    eprintln!("track={track:?} title={title:?} close={close:?} add={add:?}");
    assert!(title.page.x.0 >= track.page.x.0 - 1. && title.frame.size.width.0 > 40.);
    assert!(title.page.x.0 + title.frame.size.width.0 <= close.page.x.0 + 1.);
    assert!(
        close.page.x.0 + close.frame.size.width.0 <= track.page.x.0 + track.frame.size.width.0 + 1.
    );
    assert!(track.page.x.0 + track.frame.size.width.0 <= add.page.x.0 + 1.);
    for shelf in [false, true] {
        if shelf {
            inspect(&mut core, |s| {
                // Folder search temporarily owns the rail. Restore the desk first.
                s.panel.set(String::new());
                s.sidebar.set(true);
                s.settings
                    .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()));
            });
            m.pump(&mut core);
        }
        let node = |name: &str| {
            *m.labels
                .iter()
                .find(|(_, value)| value.as_str() == name)
                .unwrap_or_else(|| panic!("missing {name}"))
                .0
        };
        let button = node("搜索结果 · 只读 · 星轨");
        let close = core.measure(node("关闭搜索结果")).unwrap();
        let mut parts = m
            .parents
            .iter()
            .filter(|(_, p)| **p == button)
            .filter_map(|(id, _)| core.measure(*id))
            .collect::<Vec<_>>();
        parts.sort_by(|a, b| a.page.x.0.total_cmp(&b.page.x.0));
        eprintln!("shelf={shelf} parts={parts:?} close={close:?}");
        assert_eq!(parts.len(), 2);
        for part in &parts {
            assert!(
                (part.page.y.0 + part.frame.size.height.0 / 2.
                    - close.page.y.0
                    - close.frame.size.height.0 / 2.)
                    .abs()
                    <= 1.
            );
        }
        assert!(parts[0].frame.size.width.0 >= 14. && parts[1].frame.size.width.0 >= 40.);
        assert!(parts[0].page.x.0 + parts[0].frame.size.width.0 <= parts[1].page.x.0);
        assert!(parts[1].page.x.0 + parts[1].frame.size.width.0 <= close.page.x.0 + 1.);
    }
    assert_eq!(listing.matches("未保存缓冲快照").count(), 1);
    for folder in ["东甲", "西乙"] {
        assert!(listing.lines().any(|l| l == format!(r"{folder}\同名.md")));
    }
    TEST_SHELL.take();
    drop(core);
    assert_eq!(
        std::fs::read(root.join("新稿.md")).unwrap(),
        "星轨原盘".as_bytes()
    );
    std::fs::remove_file(root.join("新稿.md")).unwrap();
    for path in paths {
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(path.parent().unwrap()).unwrap();
    }
    std::fs::remove_dir(root).unwrap();
}
