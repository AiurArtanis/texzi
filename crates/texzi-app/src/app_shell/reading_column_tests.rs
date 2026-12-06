use super::*;
use nsh_core::{
    ApproxTextEngine, Core, MountItem,
    element::{JsEvent, Root},
    platform::Os,
};

thread_local! {
    static FIXTURE: Cell<(bool, u32)> = const { Cell::new((true, 720)) };
}

#[component]
fn ReadingColumnFixture() -> impl IntoElement {
    let (rich, limit) = FIXTURE.get();
    let shell = Shell::new();
    assert!(
        shell
            .settings
            .apply(settings::MARKDOWN_CONTENT_WIDTH, None, Some(limit.into()),)
    );
    shell.add_with_mode(
        NativeView::fixture("# 正文\n\nA long reading line.\n"),
        Some("reading-column.md".into()),
        Some(rich),
    );
    render_shell(shell)
}

fn mounted_width(client_width: f32, rich: bool, limit: u32) -> f32 {
    FIXTURE.set((rich, limit));
    let size = Size::new(px(client_width), px(640.0));
    let mut environment = Environment::default();
    environment.os = Os::Windows;
    environment.window = size;
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(environment);
    core.mount_root(&Root::new::<ReadingColumnFixture>(|| ()));
    let mut column = None;
    for _ in 0..12 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                if let MountItem::ViewProps { id, props } = item
                    && props.test_id.as_deref() == Some("texzi.editor.reading-column")
                {
                    column = Some(id);
                }
            }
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
    core.measure(column.expect("the production workbench reading column"))
        .unwrap()
        .frame
        .size
        .width
        .0
}

#[test]
fn rich_column_honors_the_persisted_width_and_source_remains_full_width() {
    let rich = mounted_width(1280.0, true, 720);
    assert!((788.0..=808.5).contains(&rich), "{rich}");
    let smaller = mounted_width(1280.0, true, 600);
    assert!((rich - smaller - 120.0).abs() < 1.0, "{rich} → {smaller}");
    let source = mounted_width(1280.0, false, 600);
    assert!(source > rich + 100.0, "{source}");
    let narrow = mounted_width(335.0, true, 720);
    assert!(narrow <= 335.0 && narrow > 260.0, "{narrow}");
    assert!((narrow - mounted_width(335.0, true, 600)).abs() < 1.0);
}
