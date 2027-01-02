use super::*;
use nsh_core::{
    ApproxTextEngine, Core, MountItem, NodeId, Op,
    element::{JsEvent, Root, RustCall, RustOp, ToJs},
    platform::Os,
};
use std::{collections::HashMap, time::Instant};

mod editing_work;
mod image_preview;
mod image_rhythm;
mod mark_reach;
mod source_scale;
mod table_500;

thread_local! {
    pub(super) static NO_TABLE_HINT: Cell<bool> = const { Cell::new(false) };
    static START_RICH: Cell<bool> = const { Cell::new(true) };
    static MOUNTED: RefCell<Option<(Rc<Shell>, Rc<Document>)>> = const { RefCell::new(None) };
}

const TOOLBAR_SCROLL_MARKER: &str = "QA105 reading line.";
const TOOLBAR_FOLD_MARKER: &str = "QA105 folding title";

#[component]
fn ReadingColumnFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture("# 正文\n\nA long reading line.\n"),
        Some("reading-column.md".into()),
        Some(START_RICH.get()),
    );
    MOUNTED.with(|fixture| fixture.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

#[component]
fn SqlItalicColumns() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture("--历史\nSELECT 1;\n-- 历史记录，中文斜体 ABC\n历史\n"),
        Some("ink.sql".into()),
        Some(false),
    );
    MOUNTED.with(|fixture| fixture.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

#[test]
fn sql_italic_rows_keep_both_han_clusters_and_the_adjacent_code_line() {
    use nsh_core::TextEngine;
    use nsh_platform_windows::DWriteTextEngine;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let window = Size::new(px(1200.0), px(720.0));
    let engine = Rc::new(DWriteTextEngine::default());
    let mut core = Core::new(engine.clone(), window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<SqlItalicColumns>(|| ()));
    let mut rows = HashMap::new();
    let mut state = None;
    for size in [16, 20, 24] {
        if let Some((ref shell, _)) = state {
            let prefs = Rc::<Shell>::clone(shell).settings.clone();
            inspect(&mut core, move || {
                assert!(prefs.apply(settings::FONT_SIZE, None, Some(size.into())))
            });
        }
        // Another thread finds the comments.
        let started = Instant::now();
        loop {
            settle_layout(&mut core, |item| match item {
                MountItem::Text {
                    id,
                    text,
                    layout,
                    content,
                } if text.text.contains("历史") || text.text.contains("SELECT 1;") => {
                    rows.insert(id, (text, layout, content));
                }
                MountItem::Delete { id } => {
                    rows.remove(&id);
                }
                _ => {}
            });
            let comments = rows
                .values()
                .filter(|(text, _, _)| text.text.starts_with("--"))
                .map(|(text, _, _)| text.span_at(0).unwrap().style.italic);
            let found = comments.clone().count() == 2 && comments.clone().all(|italic| italic);
            if found || started.elapsed() > std::time::Duration::from_secs(5) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if state.is_none() {
            state = MOUNTED.with(|m| m.take());
        }
        let mut previous_bottom = 0.;
        for sample in ["--历史", "SELECT 1;", "-- 历史记录，中文斜体 ABC", "历史"] {
            let (&id, (text, layout, content)) = rows
                .iter()
                .find(|(_, (text, _, _))| text.visible_text() == sample)
                .unwrap_or_else(|| {
                    panic!(
                        "missing {sample}: {:?}",
                        rows.values()
                            .map(|(t, _, _)| t.visible_text())
                            .collect::<Vec<_>>()
                    )
                });
            let frame = core.measure(id).unwrap();
            let lines = engine.lines(layout);
            assert_eq!(lines.len(), 1);
            let line = &lines[0];
            assert_eq!(line.end - line.start, sample.encode_utf16().count() as u32);
            assert!(
                frame.page.y.0 >= previous_bottom - 1.0,
                "adjacent rows overlap at {size}: {sample}"
            );
            previous_bottom = frame.page.y.0 + frame.frame.size.height.0;
            let start = sample.find("历史").unwrap_or_default() as u32;
            let style = text.span_at(start).unwrap().style;
            assert_eq!(style.italic, sample.starts_with("--"), "{sample}");
            assert_eq!(style.font_size, px(size as f32));
            for index in start..start + 2 {
                let mut boxes = Vec::new();
                engine.range_rects(layout, index..index + 1, &mut boxes);
                assert_eq!(boxes.len(), 1);
                let rect = boxes[0];
                assert!(rect.size.width.0 > 0.0 && rect.size.height.0 > 0.0);
                let center = rect.origin.y + rect.size.height * 0.5;
                for (fraction, want) in [(0.2, index), (0.8, index + 1)] {
                    assert_eq!(
                        engine
                            .hit_test(
                                layout,
                                Point::new(rect.origin.x + rect.size.width * fraction, center)
                            )
                            .offset,
                        want
                    );
                }
                // Typographic boxes only. The final ink can extend beyond
                // these edges and requires a separate renderer/pixel check.
                assert!(
                    rect.origin.x.0 + rect.size.width.0 <= content.size.width.0 + 1.0,
                    "{sample} at {size}: {rect:?} in {content:?}"
                );
            }
        }
    }
}

#[component]
fn StickyToolbarFixture() -> impl IntoElement {
    let shell = Shell::new();
    let mut source = format!("{TOOLBAR_SCROLL_MARKER}\n\n# {TOOLBAR_FOLD_MARKER}\n\n");
    for row in 1..=168 {
        source.push_str(&format!("Body paragraph {row}.\n\n"));
    }
    let doc = shell.add_with_mode(
        NativeView::fixture(&source),
        Some("sticky-toolbar.md".into()),
        Some(true),
    );
    MOUNTED.with(|fixture| fixture.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

const RHYTHM_SOURCE: &str = "# Rhythm first\n\n## Rhythm child\n\nRhythm body\n\n## Rhythm standalone\n\n- Rhythm item one\n- Rhythm item two\n\n### Rhythm three\n\n#### Rhythm four\n\n##### Rhythm five\n\n###### Rhythm six\n";

#[component]
fn VerticalRhythmFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture(RHYTHM_SOURCE),
        Some("vertical-rhythm.md".into()),
        Some(true),
    );
    MOUNTED.with(|fixture| fixture.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

const LIST_RHYTHM_SOURCE: &str = "- QA114 tight first\n- QA114 tight second\n\n## Direct paragraphs\n\n- QA114 direct first\n\n  QA114 direct second\n\n## Mixed blocks\n\n- QA114 mixed first\n\n  - QA114 nested child\n\n  QA114 mixed second\n\n  QA114 mixed third\n\n1. QA114 wrap 长句沿岸走过堤防，远处传来轮船的汽笛声，准备沿着河堤再走过两个街区到达小小的花园和旧码头，回程再买一张明信片。\n2. QA114 end\n";

#[component]
fn ListRhythmFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture(LIST_RHYTHM_SOURCE),
        Some("list-rhythm.md".into()),
        Some(true),
    );
    MOUNTED.with(|fixture| fixture.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

pub(super) fn inspect<T: 'static, E: nsh_core::TextEngine>(
    core: &mut Core<E>,
    revise_or_read: impl FnOnce() -> T + 'static,
) -> T {
    let value = Rc::new(RefCell::new(None));
    let result = value.clone();
    core.apply(Op::Rust(RustOp {
        call: 1,
        run: RustCall::Op(Box::new(move |_| {
            result.replace(Some(revise_or_read()));
            Ok(Box::new(()) as Box<dyn ToJs>)
        })),
    }))
    .unwrap();
    value.take().expect("the mounted editor callback completed")
}

pub(super) fn settle_layout<E: nsh_core::TextEngine>(
    core: &mut Core<E>,
    mut observe: impl FnMut(MountItem),
) {
    for _ in 0..12 {
        core.run_component_tasks();
        core.run_frame(Instant::now());
        if let Some(batch) = core.commit() {
            batch.items.into_iter().for_each(&mut observe);
        }
        let mut events = Vec::new();
        core.take_events(&mut events);
        for event in events {
            match event {
                JsEvent::Event(id, kind @ (EventKind::Layout | EventKind::TextLayout), payload) => {
                    core.component_event(id, kind, &payload);
                }
                JsEvent::LayoutListener {
                    host,
                    id,
                    listener,
                    frame,
                } => {
                    core.component_layout(host, id, &listener, frame);
                }
                _ => {}
            }
        }
    }
}

fn mounted_widths<const N: usize>(client_width: f32, rich: bool, limits: [u32; N]) -> [f32; N] {
    START_RICH.set(rich);
    MOUNTED.with(|fixture| fixture.take());
    let size = Size::new(px(client_width), px(640.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<ReadingColumnFixture>(|| ()));

    let mut column = None;
    let mut settle = |core: &mut Core<ApproxTextEngine>| {
        settle_layout(core, |item| match item {
            MountItem::ViewProps { id, props }
                if props.test_id.as_deref() == Some("texzi.editor.reading-column") =>
            {
                column = Some(id);
            }
            MountItem::Delete { id } if column == Some(id) => column = None,
            _ => {}
        });
        column
    };
    settle(&mut core);
    let (shell, doc) = MOUNTED.with(|fixture| fixture.take().expect("mounted reading workbench"));

    limits.map(|limit| {
        let settings = shell.settings.clone();
        assert!(inspect(&mut core, move || {
            settings.apply(settings::MARKDOWN_CONTENT_WIDTH, None, Some(limit.into()))
        }));
        let column = settle(&mut core).expect("the production workbench reading column");
        let shell = shell.clone();
        let doc = doc.clone();
        let (effective, current, mounted) = inspect(&mut core, move || {
            let mounted = if rich {
                doc.displayed_rich()
                    && doc
                        .rich_reference
                        .api::<RichEditorApi>()
                        .and_then(|api| api.visible_document_range())
                        .is_some()
            } else {
                !doc.displayed_rich()
                    && doc.source_editor_laid_out.get()
                    && doc.reference.api::<EditorApi>().is_some()
            };
            (
                shell.preference(settings::MARKDOWN_CONTENT_WIDTH),
                shell
                    .current()
                    .is_some_and(|current| Rc::ptr_eq(&current, &doc)),
                mounted,
            )
        });
        assert_eq!(effective, serde_json::Value::from(limit));
        assert!(
            current && mounted,
            "the active {rich:?} editor must finish mounting"
        );
        core.measure(column).unwrap().frame.size.width.0
    })
}

#[test]
fn editor_overlay_scrollbars_keep_native_source_rich_and_outline_targets() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    for rich in [false, true] {
        START_RICH.set(rich);
        let size = Size::new(px(1200.0), px(640.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_task_runtime(runtime.handle().clone());
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        core.mount_root(&Root::new::<ReadingColumnFixture>(|| ()));

        let mut labels = HashMap::new();
        let mut policies = HashMap::new();
        let mut native = HashMap::new();
        let mut settle = |core: &mut Core<ApproxTextEngine>| {
            settle_layout(core, |item| match item {
                MountItem::ViewProps { id, props } => {
                    if let Some(label) = props.test_id {
                        labels.insert(id, label);
                    }
                }
                MountItem::ScrollConfig {
                    id,
                    horizontal,
                    scrollbar_visible,
                    replaced,
                    ..
                } => {
                    native.insert(id, (horizontal, scrollbar_visible, replaced));
                }
                MountItem::Command {
                    id,
                    command: nsh_core::Command::Native { name, args },
                } if name.as_ref() == "texziOverlayScrollbar" => {
                    policies.insert(id, args);
                }
                MountItem::Delete { id } => {
                    labels.remove(&id);
                    policies.remove(&id);
                    native.remove(&id);
                }
                _ => {}
            });
        };
        settle(&mut core);
        let (shell, doc) = MOUNTED.with(|fixture| fixture.take().unwrap());
        inspect(&mut core, move || {
            if rich {
                shell.run(crate::native_menu::OUTLINE_COMMAND);
            } else {
                doc.wrap.set(Some(false));
            }
        });
        settle(&mut core);
        drop(settle);
        assert_eq!(policies.len(), 2, "rich={rich}: {policies:?}");
        for (&id, args) in &policies {
            let (_, visible, replaced) = native[&id];
            assert!(visible && !replaced);
            assert_eq!(args[0].as_bool(), Some(false));
            assert!(core.measure(id).unwrap().frame.size.height.0 > 0.0);
        }
        if rich {
            let labels: Vec<&str> = policies.keys().map(|id| labels[id].as_ref()).collect();
            assert!(labels.contains(&"rich-editor-document-scroll"));
            assert!(labels.contains(&"texzi.editor.outline.scroll"));
            assert!(policies.keys().all(|id| !native[id].0));
        } else {
            assert_eq!(policies.keys().filter(|id| native[id].0).count(), 1);
        }
    }
}

#[test]
fn sticky_rich_toolbar_overlays_the_real_scroll_viewport_without_hiding_the_caret() {
    for width in [960.0, 335.0] {
        MOUNTED.with(|fixture| fixture.take());
        let size = Size::new(px(width), px(420.0));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<StickyToolbarFixture>(|| ()));

        let mut toolbar: Option<NodeId> = None;
        let mut scroll: Option<NodeId> = None;
        let mut text: Option<NodeId> = None;
        let mut heading: Option<NodeId> = None;
        let mut fold: Option<NodeId> = None;
        let mut behaviors = HashMap::new();
        let mut extents = HashMap::new();
        settle_layout(&mut core, |item| match item {
            MountItem::ViewProps { id, props } => match props.test_id.as_deref() {
                Some("texzi.rich.sticky-toolbar") => toolbar = Some(id),
                Some("rich-editor-document-scroll") => scroll = Some(id),
                Some("rich-editor-leading-fold") => fold = Some(id),
                _ => {}
            },
            MountItem::Text { id, text: line, .. } if line.text == TOOLBAR_SCROLL_MARKER => {
                text = Some(id)
            }
            MountItem::Text { id, text: line, .. } if line.text == TOOLBAR_FOLD_MARKER => {
                heading = Some(id)
            }
            MountItem::ScrollBehavior { id, behavior } => {
                behaviors.insert(id, *behavior);
            }
            MountItem::ScrollContent { id, size } => {
                extents.insert(id, size);
            }
            _ => {}
        });
        let toolbar = toolbar.expect("mounted workbench toolbar");
        let scroll = scroll.expect("mounted document scroller");
        let text = text.expect("measured first line");
        let heading = heading.expect("measured heading");
        let fold = fold.expect("mounted leading fold button");
        let (_, doc) = MOUNTED.with(|fixture| fixture.take().unwrap());
        let inspect_doc = doc.clone();
        let (initial, selection, revision) = inspect(&mut core, move || {
            let api = inspect_doc.rich_reference.api::<RichEditorApi>().unwrap();
            (
                api.viewport_caret_top(),
                api.selection(),
                inspect_doc.source.snapshot().unwrap().revision,
            )
        });

        let fixed = core.measure(toolbar).unwrap();
        let viewport = core.measure(scroll).unwrap();
        let first = core.measure(text).unwrap();
        let heading_y = core.measure(heading).unwrap().page.y;
        assert_eq!(fixed.frame.size.height, px(39.0));
        assert_eq!(viewport.page.y, fixed.page.y, "{width} DIP");
        let initial_gap = first.page.y - fixed.page.y - fixed.frame.size.height;
        assert!(
            (initial_gap.0 - 16.0).abs() <= 1.0,
            "scrolling document padding: {initial_gap:?}"
        );
        assert!(initial.is_some());

        let mut scrollbar = nsh_core::scroll::ScrollState::default();
        scrollbar.content = extents[&scroll];
        scrollbar.behavior = behaviors.remove(&scroll).unwrap();
        scrollbar.indicator = true;
        let viewport_size = viewport.frame.size;
        let (thumb, _) = scrollbar
            .thumb(viewport_size)
            .expect("vertical thumb on a long document");
        assert_eq!(thumb.size.height, px(32.0));
        assert!(thumb.origin.y >= fixed.frame.size.height);
        let grab = Point::new(
            thumb.origin.x + thumb.size.width * 0.5,
            thumb.origin.y + thumb.size.height * 0.5,
        );
        assert!(scrollbar.grabs_thumb(viewport_size, grab));

        let scroll_to = first.page.y - fixed.page.y - px(10.0);
        let inspect_doc = doc.clone();
        inspect(&mut core, move || {
            inspect_doc
                .rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .set_scroll_top(scroll_to.0);
        });
        core.set_scroll_offset(scroll, Point::new(px(0.0), scroll_to), u32::MAX);
        settle_layout(&mut core, |_| {});

        let after = core.measure(toolbar).unwrap();
        let crossing = core.measure(text).unwrap();
        assert_eq!(after.page, fixed.page);
        assert_eq!(after.frame.size, fixed.frame.size);
        assert!((crossing.page.y.0 - fixed.page.y.0 - 10.0).abs() <= 1.0);
        let inspect_doc = doc.clone();
        let (anchor, covered, kept, source_revision) = inspect(&mut core, move || {
            let api = inspect_doc.rich_reference.api::<RichEditorApi>().unwrap();
            (
                api.reading_anchor().unwrap(),
                api.viewport_caret_top(),
                api.selection(),
                inspect_doc.source.snapshot().unwrap().revision,
            )
        });
        assert!(covered.is_none());
        assert_eq!(kept, selection);
        assert_eq!(source_revision, revision);

        let fold_covered_at = heading_y - fixed.page.y;
        let inspect_doc = doc.clone();
        inspect(&mut core, move || {
            inspect_doc
                .rich_reference
                .api::<RichEditorApi>()
                .unwrap()
                .set_scroll_top(fold_covered_at.0);
        });
        core.set_scroll_offset(scroll, Point::new(px(0.0), fold_covered_at), u32::MAX);
        settle_layout(&mut core, |_| {});
        assert!(
            core.measure(fold).is_none(),
            "covered gutter action remains mounted"
        );

        let (restored, caret, requested) = inspect(&mut core, move || {
            let api = doc.rich_reference.api::<RichEditorApi>().unwrap();
            api.set_scroll_top(scroll_to.0 + 80.0);
            assert!(api.restore_reading_anchor(anchor));
            let restored = api.scroll_top();
            api.reveal_primary_caret(Some(4.0));
            (restored, api.viewport_caret_top(), api.scroll_top())
        });
        assert!((restored - scroll_to.0).abs() <= 1.0);
        assert!(caret.is_some_and(|top| (top - 4.0).abs() <= 1.0));
        assert!(requested < restored);
    }
}

#[test]
fn mounted_heading_weights_follow_level_across_font_changes() {
    MOUNTED.with(|fixture| fixture.take());
    let size = Size::new(px(960.0), px(1280.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<VerticalRhythmFixture>(|| ()));
    let mut prefs = None::<Rc<Shell>>;
    let mut results = Vec::new();
    for size in [None, Some(10), Some(24)] {
        if let (Some(shell), Some(size)) = (prefs.clone(), size) {
            inspect(&mut core, move || {
                assert!(
                    shell
                        .settings
                        .apply(settings::FONT_SIZE, None, Some(size.into()))
                );
            });
        }
        let mut markers = HashMap::new();
        settle_layout(&mut core, |item| {
            if let MountItem::Text { text, .. } = item
                && text.text.starts_with("Rhythm ")
            {
                let span = &text.span_at(0).unwrap().style;
                markers.insert(text.text.to_string(), (span.font_size.0, span.font_weight));
            }
        });
        if prefs.is_none() {
            prefs = Some(MOUNTED.with(|fixture| fixture.take().unwrap().0));
        }
        let headings = ["first", "child", "three", "four", "five", "six"]
            .map(|name| markers[&format!("Rhythm {name}")]);
        eprintln!("headings {size:?}: {headings:?}");
        results.push(headings);
    }
    for row in &results {
        assert_eq!(row.map(|(_, w)| w), [700, 700, 600, 600, 600, 600]);
    }
    for level in 0..6 {
        assert!(
            results[1][level].0 < results[0][level].0 && results[0][level].0 < results[2][level].0
        );
    }
}

#[test]
fn rich_vertical_rhythm_uses_the_first_and_adjacent_blocks_without_changing_source() {
    MOUNTED.with(|fixture| fixture.take());
    let size = Size::new(px(960.0), px(720.0));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<VerticalRhythmFixture>(|| ()));
    let mut toolbar = None;
    let mut markers = HashMap::new();
    settle_layout(&mut core, |item| match item {
        MountItem::ViewProps { id, props }
            if props.test_id.as_deref() == Some("texzi.rich.sticky-toolbar") =>
        {
            toolbar = Some(id);
        }
        MountItem::Text { id, text, .. } if text.text.starts_with("Rhythm ") => {
            markers.insert(text.text.to_string(), id);
        }
        _ => {}
    });
    let toolbar = core.measure(toolbar.unwrap()).unwrap();
    let at = |marker: &str| core.measure(markers[marker]).unwrap();
    let gap = |above: &str, below: &str| {
        let above = at(above);
        at(below).page.y.0 - (above.page.y.0 + above.frame.size.height.0)
    };
    let top = at("Rhythm first").page.y.0 - toolbar.page.y.0 - toolbar.frame.size.height.0;
    assert!((top - 16.0).abs() <= 1.0, "heading inset {top}");
    let heading_gaps = [
        gap("Rhythm first", "Rhythm child"),
        gap("Rhythm body", "Rhythm standalone"),
    ];
    assert!(heading_gaps[0] + 5.0 < heading_gaps[1], "{heading_gaps:?}");
    let item_gap = gap("Rhythm item one", "Rhythm item two");
    assert!(
        (item_gap - 5.0).abs() <= 1.0,
        "list item separation {item_gap}"
    );
    let smaller = ["Rhythm three", "Rhythm four", "Rhythm five", "Rhythm six"]
        .map(|marker| at(marker).frame.size.height.0);
    assert!(
        smaller.windows(2).all(|pair| pair[0] >= pair[1]),
        "{smaller:?}"
    );
    let (shell, doc) = MOUNTED.with(|fixture| fixture.take().unwrap());
    let initial_x = at("Rhythm first").page.x;
    let prefs = shell.settings.clone();
    let before = doc.clone();
    let revision = inspect(&mut core, move || {
        let initial = before.source.snapshot().unwrap().revision;
        assert!(prefs.apply(settings::HEADING_NUMBERS, None, Some(true.into())));
        initial
    });
    let mut labels = Vec::new();
    settle_layout(&mut core, |item| {
        if let MountItem::Text { id, text, .. } = item {
            if text.text.starts_with("Rhythm ") {
                markers.insert(text.text.to_string(), id);
            }
            if text.text == "1" || text.text == "1.1" || text.text == "1.2" {
                labels.push(text.text.to_string());
            }
        }
    });
    for expected in ["1", "1.1", "1.2"] {
        assert!(labels.iter().any(|label| label == expected), "{labels:?}");
    }
    assert!(core.measure(markers["Rhythm first"]).unwrap().page.x > initial_x);
    let prefs = shell.settings.clone();
    inspect(&mut core, move || {
        assert!(prefs.apply(settings::HEADING_NUMBERS, None, Some(false.into())))
    });
    settle_layout(&mut core, |_| {});
    assert_eq!(
        core.measure(markers["Rhythm first"]).unwrap().page.x,
        initial_x
    );
    let snapshot = inspect(&mut core, move || doc.source.snapshot().unwrap());
    assert_eq!(snapshot.revision, revision);
    assert_eq!(snapshot.rope.to_string(), RHYTHM_SOURCE);
}

#[test]
fn loose_list_rhythm_only_spaces_adjacent_paragraphs() {
    use nsh_platform_windows::DWriteTextEngine;

    MOUNTED.with(|fixture| fixture.take());
    let window = Size::new(px(960.0), px(1100.0));
    let mut core = Core::new(DWriteTextEngine::default(), window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<ListRhythmFixture>(|| ()));
    let mut markers = HashMap::new();
    let mut wrapped = Vec::new();
    let mut measure_layout = |core: &mut Core<DWriteTextEngine>| {
        settle_layout(core, |item| match item {
            MountItem::Text { id, text, .. } if text.text.starts_with("QA114 ") => {
                markers.insert(text.text.to_string(), id);
            }
            MountItem::Delete { id } => markers.retain(|_, marker| *marker != id),
            _ => {}
        });
        let at = |marker: &str| core.measure(markers[marker]).unwrap();
        let wrap = markers
            .keys()
            .find(|s| s.starts_with("QA114 wrap"))
            .unwrap();
        let long = at(wrap);
        let single = at("QA114 end");
        assert!(long.frame.size.height > single.frame.size.height);
        wrapped.push((
            long.frame.size.height.0,
            single.frame.size.height.0,
            single.page.y.0 - long.page.y.0 - long.frame.size.height.0,
        ));
        let vertical = |above: &str, below: &str| {
            let above = at(above);
            at(below).page.y.0 - (above.page.y.0 + above.frame.size.height.0)
        };
        [
            vertical("QA114 tight first", "QA114 tight second"),
            vertical("QA114 direct first", "QA114 direct second"),
            vertical("QA114 mixed first", "QA114 nested child"),
            vertical("QA114 nested child", "QA114 mixed second"),
            vertical("QA114 mixed second", "QA114 mixed third"),
            at("QA114 nested child").page.x.0 - at("QA114 mixed first").page.x.0,
        ]
    };

    let normal = measure_layout(&mut core);
    let (shell, doc) = MOUNTED.with(|fixture| fixture.take().expect("mounted list workbench"));
    let initial_revision = inspect(&mut core, {
        let doc = doc.clone();
        move || doc.source.snapshot().unwrap().revision
    });
    let percent = inspect(&mut core, {
        let doc = doc.clone();
        move || {
            doc.page_zoom.restore_percent(150);
            doc.page_zoom.percent()
        }
    });
    assert_eq!(percent, 150);
    let enlarged = measure_layout(&mut core);
    let prefs = shell.settings.clone();
    inspect(&mut core, move || {
        assert!(prefs.apply(settings::LIST_SPACING, None, Some("compact".into())))
    });
    let compact = measure_layout(&mut core);
    // One level is as wide as the setting says, at once (#349).
    for (tab, step) in [(1, 20.), (4, 38.), (2, 26.)] {
        let prefs = shell.settings.clone();
        inspect(&mut core, move || {
            assert!(prefs.apply(settings::TAB_DISPLAY_WIDTH, None, Some(tab.into())))
        });
        let indent = measure_layout(&mut core)[5];
        assert!((indent - step * 1.5).abs() <= 0.5, "{tab}: {indent}");
    }
    assert!(compact[0] < enlarged[0] && compact[1] < enlarged[1] && compact[2] < enlarged[2]);
    assert_eq!(compact[5], enlarged[5]);
    assert!(
        wrapped[2].0 < wrapped[1].0 && wrapped[2].1 < wrapped[1].1,
        "{wrapped:?}"
    );
    assert!((wrapped[2].2 - compact[0]).abs() <= 1., "{wrapped:?}");
    assert!((wrapped[1].2 - enlarged[0]).abs() <= 1., "{wrapped:?}");
    let snapshot = inspect(&mut core, move || doc.source.snapshot().unwrap());
    assert_eq!(snapshot.revision, initial_revision);
    assert_eq!(snapshot.rope.to_string(), LIST_RHYTHM_SOURCE);

    for (percent, actual) in [(100, normal), (150, enlarged)] {
        eprintln!(
            "list_rhythm zoom={percent} tight={} adjacent={} nested_top={} nested_bottom={} next_adjacent={} nested_indent={}",
            actual[0], actual[1], actual[2], actual[3], actual[4], actual[5],
        );
    }
    for (scale, actual) in [(1.0, normal), (1.5, enlarged)] {
        for (feature, (actual, expected)) in [
            "tight item gap",
            "adjacent paragraph gap",
            "nested list top gap",
            "nested list bottom gap",
            "adjacent paragraph gap after mixed blocks",
            "nested list left indent",
        ]
        .into_iter()
        .zip(actual.into_iter().zip([5.0, 11.0, 6.0, 0.0, 11.0, 26.0]))
        {
            assert!(
                (actual - expected * scale).abs() <= 0.5,
                "{feature} at zoom {scale}: got {actual}, expected {}",
                expected * scale
            );
        }
    }
}

#[test]
fn rich_column_honors_the_persisted_width_and_source_remains_full_width() {
    let [rich, smaller] = mounted_widths(1280.0, true, [720, 600]);
    assert!((788.0..=808.5).contains(&rich), "{rich}");
    assert!((rich - smaller - 120.0).abs() < 1.0, "{rich} → {smaller}");
    let [source, source_after] = mounted_widths(1280.0, false, [600, 720]);
    assert!(source > rich + 100.0, "{source}");
    assert!(
        (source - source_after).abs() < 1.0,
        "{source} → {source_after}"
    );
    let [narrow, narrow_after] = mounted_widths(335.0, true, [720, 600]);
    assert!(narrow <= 335.0 && narrow > 260.0, "{narrow}");
    assert!(
        (narrow - narrow_after).abs() < 1.0,
        "{narrow} → {narrow_after}"
    );
}

const WRAP_TABLE: &str = "# Table options\n\n| name | link | note | tail |\n| --- | --- | --- | --- |\n| 甲 | https://example.invalid/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | é 甲乙丙丁戊己庚辛壬癸 | right |\n";

#[component]
fn TableOptionsFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture(WRAP_TABLE),
        Some("table-options.md".into()),
        Some(true),
    );
    MOUNTED.with(|fixture| fixture.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

#[test]
fn table_width_and_heading_numbers_reflow_independently_in_one_workbench() {
    let window = Size::new(px(960.), px(640.));
    let mut core = Core::new(ApproxTextEngine, window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<TableOptionsFixture>(|| ()));
    let mut table = None;
    let mut heading = None;
    let mut name = None;
    let mut sizes = HashMap::new();
    let mut sample = |core: &mut Core<ApproxTextEngine>| {
        settle_layout(core, |item| match item {
            MountItem::ViewProps { id, props }
                if props.test_id.as_deref() == Some("rich-editor-table-scroll") =>
            {
                table = Some(id)
            }
            MountItem::Text { id, text, .. } if text.text == "Table options" => heading = Some(id),
            MountItem::Text { id, text, .. } if text.text == "name" => name = Some(id),
            MountItem::ScrollContent { id, size } => {
                sizes.insert(id, size);
            }
            _ => {}
        });
        let table = table.unwrap();
        (
            core.measure(table).unwrap().frame.size.width.0,
            sizes[&table].width.0,
            core.measure(heading.unwrap()).unwrap().page.x,
            core.measure(name.unwrap()).unwrap().frame.size.width,
        )
    };
    let original = sample(&mut core);
    let (shell, doc) = MOUNTED.take().unwrap();
    let change = |core: &mut Core<ApproxTextEngine>, id: &'static str, on: bool| {
        let settings = shell.settings.clone();
        assert!(inspect(core, move || settings.apply(
            id,
            None,
            Some(on.into())
        )));
    };
    change(&mut core, settings::FIT_TABLES, false);
    let natural = sample(&mut core);
    assert_eq!(original.0, natural.0);
    assert_ne!(original.3, natural.3, "{original:?} {natural:?}");
    change(&mut core, settings::HEADING_NUMBERS, true);
    let numbered = sample(&mut core);
    assert!(numbered.2 > natural.2);
    assert_eq!(numbered.3, natural.3);
    change(&mut core, settings::FIT_TABLES, true);
    core.set_viewport(Size::new(px(335.), px(640.)));
    let narrow = sample(&mut core);
    assert!(narrow.1 > narrow.0 && narrow.0 <= 335., "{narrow:?}");
    assert_eq!(
        inspect(&mut core, move || doc
            .source
            .snapshot()
            .unwrap()
            .rope
            .to_string()),
        WRAP_TABLE
    );
}

mod source_layout;

#[test]
fn editor_status_stays_clear_of_first_line_and_releases_its_space() {
    const MESSAGE: &str = "选区暂不能保真映射，请切换到纯文本后编辑此范围";
    for width in [960., 335.] {
        let size = Size::new(px(width), px(640.));
        let mut core = Core::new(ApproxTextEngine, size);
        core.set_environment(Environment {
            os: Os::Windows,
            window: size,
            ..Default::default()
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let _entered = rt.enter();
        core.set_task_runtime(rt.handle().clone());
        core.mount_root(&Root::new::<StickyToolbarFixture>(|| ()));
        let mut first = None;
        let mut toolbar = None;
        let mut scroll = None;
        settle_layout(&mut core, |item| match item {
            MountItem::Text { id, text, .. } if text.text == TOOLBAR_SCROLL_MARKER => {
                first = Some(id)
            }
            MountItem::ViewProps { id, props } => match props.test_id.as_deref() {
                Some("texzi.rich.sticky-toolbar") => toolbar = Some(id),
                Some("rich-editor-document-scroll") => scroll = Some(id),
                _ => {}
            },
            _ => {}
        });
        let first = first.unwrap();
        let original = core.measure(first).unwrap().page.y;
        let (_, doc) = MOUNTED.with(|m| m.take().unwrap());
        let target = doc.clone();
        inspect(&mut core, move || target.gate.status.set(MESSAGE.into()));
        let mut notice = None;
        settle_layout(&mut core, |item| {
            if let MountItem::Text { id, text, .. } = item
                && text.text == MESSAGE
            {
                notice = Some(id);
            }
        });
        let notice = core.measure(notice.unwrap()).unwrap();
        let line = core.measure(first).unwrap();
        let bar = core.measure(toolbar.unwrap()).unwrap();
        let viewport = core.measure(scroll.unwrap()).unwrap();
        let bottom = notice.page.y + notice.frame.size.height;
        eprintln!(
            "width={width} status={:?}..{bottom:?} first={:?} scroll={:?}",
            notice.page.y, line.page.y, viewport.page.y
        );
        assert!(
            notice.frame.size.height.0 > 0. && notice.page.y >= bar.page.y + bar.frame.size.height
        );
        assert!(bottom <= line.page.y && bottom <= viewport.page.y);
        inspect(&mut core, move || doc.gate.status.set(String::new()));
        settle_layout(&mut core, |_| {});
        assert_eq!(core.measure(first).unwrap().page.y, original);
    }
}

#[cfg(windows)]
mod first_width;

#[component]
fn InlinePaperFixture() -> impl IntoElement {
    let shell = Shell::new();
    shell.add_with_mode(
        NativeView::fixture("左 `inline266` 右\n\n```rust\nfence266\n```\n"),
        Some("inline-paper.md".into()),
        Some(true),
    );
    render_shell(shell)
}

#[test]
fn inline_code_paper_reaches_the_rich_leaf_but_not_the_fence() {
    let size = Size::new(px(960.), px(640.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(&Root::new::<InlinePaperFixture>(|| ()));
    let pairs = crate::origami::inline_code_edges();
    let mut inline = None;
    let mut fence = false;
    settle_layout(&mut core, |item| {
        if let MountItem::Text { text, .. } = item {
            for (needle, code) in [("inline266", true), ("fence266", false)] {
                let Some((before, _)) = text.text.split_once(needle) else {
                    continue;
                };
                let index = before.encode_utf16().count() as u32;
                let bg = text.background_at(index);
                if code {
                    assert!(text.background_at(0).is_none());
                    inline = Some(bg);
                } else {
                    assert!(!bg.is_some_and(|b| pairs.iter().any(|(c, _)| *c == b.color)));
                    fence = true;
                }
            }
        }
    });
    let paper = inline.expect("marked text mounted").expect("chip fill");
    eprintln!("mounted code paper {paper:?} fence={fence}");
    assert!(fence);
    assert_eq!(
        (paper.radius, paper.top, paper.bottom),
        (px(4.), px(1.), px(1.))
    );
    assert!(pairs.iter().any(|(c, _)| *c == paper.color));
}

#[test]
fn partial_heading_selection_restores_the_original_ink_on_collapse() {
    use nsh_base::rich_editor::state::TextSelection;
    let size = Size::new(px(960.), px(640.));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(Environment {
        os: Os::Windows,
        window: size,
        ..Default::default()
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    core.set_task_runtime(runtime.handle().clone());
    START_RICH.set(true);
    core.mount_root(&Root::new::<ReadingColumnFixture>(|| ()));
    let mut ink = None;
    let mut collect = |core: &mut Core<ApproxTextEngine>| {
        settle_layout(core, |item| {
            if let MountItem::Text { text, .. } = item
                && text.text == "正文"
                && text.spans[0].style.font_size.0 > 22.
            {
                assert_eq!(text.span_at(0).unwrap().style.font_weight, 700);
                assert_eq!(text.span_at(1).unwrap().style.font_weight, 700);
                ink = Some((
                    text.span_at(0).unwrap().style.color,
                    text.span_at(1).unwrap().style.color,
                ));
            }
        });
        ink.expect("rich title")
    };
    let before = collect(&mut core);
    let (_shell, doc) = MOUNTED.with(|fixture| fixture.take().unwrap());
    let select = |core: &mut Core<ApproxTextEngine>, head| {
        let doc = doc.clone();
        inspect(core, move || {
            let session = doc.gate.session();
            let state = session.state();
            let mut tr = state.tr();
            tr.set_selection(TextSelection::create(state.doc(), 1, Some(head)));
            session.dispatch(tr).unwrap();
        });
    };
    select(&mut core, 2);
    let partial = collect(&mut core);
    assert_ne!(partial.0, before.0);
    assert_eq!(partial.0, partial.1);
    select(&mut core, 1);
    assert_eq!(collect(&mut core), before);
}
