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
