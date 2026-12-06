use super::*;
use nsh_core::{
    ApproxTextEngine, Core, MountItem, Op,
    element::{JsEvent, Root, RustCall, RustOp, ToJs},
    platform::Os,
};
use std::time::Instant;

thread_local! {
    static START_RICH: Cell<bool> = const { Cell::new(true) };
    static MOUNTED: RefCell<Option<(Rc<Shell>, Rc<Document>)>> = const { RefCell::new(None) };
}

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

fn inspect<T: 'static>(
    core: &mut Core<ApproxTextEngine>,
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
        for _ in 0..12 {
            core.run_component_tasks();
            core.run_frame(Instant::now());
            if let Some(batch) = core.commit() {
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props }
                            if props.test_id.as_deref() == Some("texzi.editor.reading-column") =>
                        {
                            column = Some(id);
                        }
                        MountItem::Delete { id } if column == Some(id) => column = None,
                        _ => {}
                    }
                }
            }
            let mut events = Vec::new();
            core.take_events(&mut events);
            for event in events {
                match event {
                    JsEvent::Event(
                        id,
                        kind @ (EventKind::Layout | EventKind::TextLayout),
                        payload,
                    ) => {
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
