use super::*;
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Core, EventKind, MountItem, NodeId, platform::Os,
};
use std::collections::{HashMap, HashSet};

const PIXEL: f32 = 0.8;

const LABELS: [&str; 5] = ["资源管理器", "当前文件搜索", "文字工具箱", "闪写", "设置"];

thread_local! {
    static BOOKSHELF: Cell<bool> = const { Cell::new(false) };
}

#[component]
fn ActivityWorkbench() -> impl IntoElement {
    let shell = Shell::new();
    if BOOKSHELF.get() {
        assert!(
            shell
                .settings
                .apply(settings::WORKBENCH_LAYOUT, None, Some("bookshelf".into()))
        );
    }
    let doc = shell.add_with_mode(
        NativeView::fixture("# Active rail\n\nSecond paragraph.\n"),
        Some("short-activity.md".into()),
        Some(false),
    );
    shell.activate_primary(doc.id);
    render_shell(shell)
}

type Rect = (f32, f32, f32, f32);

fn measure_workbench(
    runtime: &tokio::runtime::Runtime,
    bookshelf: bool,
    width: f32,
    height: f32,
) -> (Vec<Rect>, Option<Rect>) {
    BOOKSHELF.set(bookshelf);
    let size = Size::new(px(width), px(height));
    let mut core = Core::new(ApproxTextEngine, size);
    core.set_environment(nsh_core::element::Environment {
        os: Os::Windows,
        window: size,
        pixel_ratio: 1.25,
        ..Default::default()
    });
    core.set_task_runtime(runtime.handle().clone());
    core.set_tree_order_tracking(true);
    core.mount_root(&nsh_core::element::Root::new::<ActivityWorkbench>(|| ()));
    let mut buttons = HashMap::new();
    let mut row = None;
    let row_id = if bookshelf {
        "texzi.breadcrumbs.slot"
    } else {
        "texzi.frame.tabs"
    };
    let mut press = HashSet::new();
    let mut order = Vec::new();
    for _ in 0..8 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            for item in batch.items {
                match item {
                    MountItem::ViewProps { id, props } => {
                        if props.test_id.as_deref() == Some(row_id) {
                            row = Some(id);
                        }
                        if props.accessibility.role == AccessibilityRole::Button
                            && let Some(label) = props.accessibility.label.as_deref()
                            && LABELS.contains(&label)
                        {
                            buttons.insert(id, (label.to_owned(), props.focus_stop(true)));
                        }
                    }
                    MountItem::Events { id, events } if events.contains(EventKind::Press) => {
                        press.insert(id);
                    }
                    MountItem::TreeOrder(ids) => order = ids,
                    MountItem::Delete { id } => {
                        buttons.remove(&id);
                        press.remove(&id);
                    }
                    _ => {}
                }
            }
        }
    }
    let mut measured = Vec::new();
    let mut actual_labels = Vec::new();
    for id in order {
        if let Some((name, focusable)) = buttons.get(&id)
            && let Some(rect) = core.measure(id)
            && rect.page.x.0 < metric("rail")
        {
            assert!(
                press.contains(&id) && *focusable,
                "{name} must be pressable and a keyboard stop"
            );
            actual_labels.push(name.as_str());
            measured.push((
                rect.page.x.0,
                rect.page.y.0,
                rect.frame.size.width.0,
                rect.frame.size.height.0,
            ));
        }
    }
    assert_eq!(actual_labels, LABELS);
    let row = row.and_then(|id| core.measure(id)).map(|rect| {
        (
            rect.page.x.0,
            rect.page.y.0,
            rect.frame.size.width.0,
            rect.frame.size.height.0,
        )
    });
    eprintln!(
        "bookshelf={bookshelf} client={width}x{height} buttons={measured:?} header_row={row:?}"
    );
    (measured, row)
}

#[test]
fn mounted_activity_buttons_fit_above_status_in_short_and_normal_windows() {
    let profiles = [
        (false, 335.2, 240.0, 40.0),
        (true, 335.2, 240.0, 40.0),
        (false, 335.2, 285.0, 76.0),
        (false, 335.2, 286.0, 40.0),
        (true, 335.2, 286.0, 40.0),
        (false, 960.0, 240.0, 40.0),
        (false, 960.0, 640.0, 40.0),
        (false, 335.2, 640.0, 76.0),
        (true, 335.2, 640.0, 71.0),
    ];
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let samples = profiles.map(|(bookshelf, width, height, top)| {
        (
            bookshelf,
            width,
            height,
            top,
            measure_workbench(&runtime, bookshelf, width, height),
        )
    });
    for (bookshelf, width, height, top, (boxes, row)) in samples {
        let status_top = height - metric("status");
        let context = format!("bookshelf={bookshelf} client={width}x{height} boxes={boxes:?}");
        assert!(
            boxes.iter().all(|&(x, y, w, h)| {
                x >= 0.0
                    && x + w <= metric("rail") + PIXEL + 0.001
                    && y + PIXEL + 0.001 >= top
                    && y + h <= status_top + PIXEL + 0.001
            }),
            "activity leaves its reserved title-to-status area: {context}"
        );
        assert!(
            boxes
                .windows(2)
                .all(|pair| pair[0].1 + pair[0].3 <= pair[1].1 + PIXEL + 0.001),
            "activity targets overlap or keyboard order differs: {context}"
        );
        if width < 400.0 {
            let (x, y, w, _) = row.expect("the second header row remains mounted");
            let left = if top < 50.0 { metric("rail") } else { 0.0 };
            let inset = if bookshelf { 8.0 } else { 0.0 };
            assert!(
                (x - left - inset).abs() <= PIXEL,
                "second header row shifted: {context}, {row:?}"
            );
            assert!(
                y + PIXEL >= metric("title") && w > 0.0 && x + w <= width + PIXEL,
                "second header row lost its layout area: {context}, {row:?}"
            );
        }
        let expected = if height < 286.0 { 34.0 } else { 44.0 };
        for pair in boxes[..4].windows(2) {
            // The 32 DIP toolbox target is centered in the same slot as the others.
            let spacing = pair[1].1 + pair[1].3 / 2.0 - pair[0].1 - pair[0].3 / 2.0;
            assert!(
                (spacing - expected).abs() <= PIXEL + 0.001,
                "activity slot spacing drift: {context}"
            );
        }
    }
}
