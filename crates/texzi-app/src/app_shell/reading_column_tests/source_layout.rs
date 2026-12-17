use super::*;
use nsh_core::TextEngine;
use nsh_platform_windows::DWriteTextEngine;

thread_local! {
    static COUNT: Cell<usize> = const { Cell::new(0) };
}

#[component]
fn CodeGutterFixture() -> impl IntoElement {
    let shell = Shell::new();
    let source = (1..=COUNT.get())
        .map(|row| match row {
            137 => "class Demo {",
            138 => "    int value;",
            139 => "}",
            _ => "// body",
        })
        .collect::<Vec<_>>()
        .join("\n");
    let doc = shell.add_with_mode(
        NativeView::fixture(&source),
        Some("Digits.java".into()),
        Some(false),
    );
    MOUNTED.with(|fixture| fixture.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

#[test]
fn source_gutter_keeps_active_digits_on_one_line_beside_fold_slot_after_zoom() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    for (count, targets) in [(999, &[99, 100, 137, 138][..]), (1001, &[999, 1000][..])] {
        COUNT.set(count);
        let window = Size::new(px(960.0), px(640.0));
        let mut core = Core::new(DWriteTextEngine::default(), window);
        core.set_environment(Environment {
            os: Os::Windows,
            window,
            ..Default::default()
        });
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&Root::new::<CodeGutterFixture>(|| ()));
        let engine = DWriteTextEngine::default();
        let mut labels = HashMap::new();
        let mut observe = |core: &mut Core<DWriteTextEngine>, target: u32| {
            settle_layout(core, |item| match item {
                MountItem::Text {
                    id,
                    text,
                    layout,
                    content,
                } => {
                    labels.insert(id, (text, layout, content));
                }
                MountItem::Delete { id } => {
                    labels.remove(&id);
                }
                _ => {}
            });
            if target == 0 {
                return;
            }
            let label = target.to_string();
            let (id, (text, layout, content)) = labels
                .iter()
                .find(|(_, (text, _, _))| {
                    text.text == label && text.spans[0].style.font_weight == 600
                })
                .unwrap_or_else(|| panic!("missing active {target}"));
            let lines = engine.lines(layout);
            assert_eq!(lines.len(), 1, "{label} {lines:?}");
            assert_eq!(lines[0].end, label.len() as u32);
            assert!(
                lines[0].x.0 >= -0.01
                    && lines[0].x.0 + lines[0].width.0 <= content.size.width.0 + 0.01,
                "{label} {lines:?} {content:?}"
            );
            let number = core.measure(*id).unwrap();
            let body_x = labels
                .iter()
                .filter(|(_, (text, _, _))| text.text.contains("// body"))
                .filter_map(|(id, _)| core.measure(*id))
                .map(|b| b.page.x.0)
                .reduce(f32::min)
                .unwrap();
            assert!(
                body_x - (number.page.x.0 + number.frame.size.width.0)
                    >= text.spans[0].style.font_size.0,
                "no fold slot beside {target}"
            );
        };
        observe(&mut core, 0);
        let (_, doc) = MOUNTED.with(|fixture| fixture.take().unwrap());
        for zoom in [100, 150, 90] {
            for &row in targets {
                inspect(&mut core, {
                    let doc = doc.clone();
                    move || {
                        doc.page_zoom.restore_percent(zoom);
                        doc.reference
                            .api::<EditorApi>()
                            .unwrap()
                            .go_to_line(row - 1);
                    }
                });
                observe(&mut core, row);
            }
        }
    }
}

const START: &str = "1-4. 参考资料：【示例一】【示例二】";

#[component]
fn SourcePunctuationFixture() -> impl IntoElement {
    let shell = Shell::new();
    let doc = shell.add_with_mode(
        NativeView::fixture(START),
        Some("Punctuation.md".into()),
        Some(false),
    );
    MOUNTED.with(|fixture| fixture.replace(Some((shell.clone(), doc))));
    render_shell(shell)
}

#[test]
fn source_punctuation_glyphs_survive_a_tight_second_layout_on_the_first_commit() {
    use nsh_base::editor::{EditorPosition, EditorSelection};
    use nsh_core::{EventPayload, ViewKind};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let window = Size::new(px(960.0), px(640.0));
    let mut core = Core::new(DWriteTextEngine::default(), window);
    core.set_environment(Environment {
        os: Os::Windows,
        window,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.mount_root(
        &Root::new::<SourcePunctuationFixture>(|| ()).tokens(crate::origami::initial_tokens()),
    );
    let mut inputs = std::collections::HashSet::new();
    let mut rows = HashMap::new();
    let mut collect = |core: &mut Core<DWriteTextEngine>| {
        settle_layout(core, |item| match item {
            MountItem::Create {
                id,
                kind: ViewKind::Input,
            } => {
                inputs.insert(id);
            }
            MountItem::Text {
                id, text, layout, ..
            } if text.text.starts_with(START) => {
                rows.insert(id, (text, layout));
            }
            MountItem::Delete { id } => {
                inputs.remove(&id);
                rows.remove(&id);
            }
            _ => {}
        });
        assert_eq!(inputs.len(), 1);
        assert_eq!(rows.len(), 1);
        (
            *inputs.iter().next().unwrap(),
            rows.values().next().unwrap().clone(),
        )
    };
    let (input, _) = collect(&mut core);
    let (_, doc) = MOUNTED.with(|f| f.take().unwrap());
    core.set_states(input, nsh_core::tailwind::state::FOCUSED);
    assert!(core.component_event(input, EventKind::Focus, &EventPayload::None));
    let pos = |value: &str| EditorPosition::new(0, value.encode_utf16().count() as u32);
    inspect(&mut core, {
        let doc = doc.clone();
        move || {
            doc.reference
                .api::<EditorApi>()
                .unwrap()
                .set_selections(vec![EditorSelection::caret(pos(START))])
        }
    });
    let engine = DWriteTextEngine::default();
    let mut typed = String::new();
    for (index, ch) in "、、，。！？".chars().enumerate() {
        typed.push(ch);
        assert!(core.component_event(
            input,
            EventKind::ChangeText,
            &EventPayload::Text {
                text: typed.clone(),
                count: index as u32 + 1
            }
        ));
        let (same, (text, layout)) = collect(&mut core);
        assert_eq!(same, input);
        let expected = format!("{START}{typed}");
        assert_eq!(text.text, expected);
        let end = pos(&expected).column;
        let prepared = engine.prepare(&text);
        let mut tight = engine.measure(&prepared, None);
        // Reproduce the final typeset pass when rounding loses a fraction of
        // the last glyph. Even then no cluster can move to a discarded line.
        tight.width = tight.width - px(1.);
        for actual in [layout, engine.layout(&prepared, tight)] {
            let lines = engine.lines(&actual);
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0].end, end, "{expected} {lines:?}");
            for at in pos(START).column..end {
                let mut glyph = Vec::new();
                engine.range_rects(&actual, at..at + 1, &mut glyph);
                assert_eq!(glyph.len(), 1, "{expected} {at}");
                let bounds = glyph[0];
                assert!(bounds.size.width.0 > 0.);
                let hit = engine.hit_test(
                    &actual,
                    nsh_core::geometry::point(
                        bounds.origin.x + bounds.size.width * 0.85,
                        bounds.origin.y + bounds.size.height / 2.,
                    ),
                );
                assert_eq!(hit.offset, at + 1);
            }
        }
        let doc = doc.clone();
        inspect(&mut core, move || {
            let api = doc.reference.api::<EditorApi>().unwrap();
            assert_eq!(api.selections(), [EditorSelection::caret(pos(&expected))]);
            assert_eq!(api.value(), expected);
        });
    }
}
