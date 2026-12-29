use super::*;
use nsh_core::{
    AccessibilityRole, ApproxTextEngine, Core, EventKind, MountItem, NodeId, platform::Os,
};
use std::collections::{HashMap, HashSet};

const PIXEL: f32 = 0.8;

const LABELS: [&str; 5] = ["资源管理器", "当前文件搜索", "文字工具箱", "闪写", "设置"];

thread_local! {
    static BOOKSHELF: Cell<bool> = const { Cell::new(false) };
    static RESIZE: Cell<bool> = const { Cell::new(false) };
    static STRIP: Cell<Option<ElementRef>> = const { Cell::new(None) };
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
    if RESIZE.get() {
        for index in 1..6 {
            shell.add_with_mode(
                NativeView::fixture("More tabs for horizontal scrolling.\n"),
                Some(format!("short-activity-scroll-{index}.md").into()),
                Some(false),
            );
        }
        STRIP.set(Some(shell.tab_drag.strip));
    }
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
        (false, 335.2, 286.0, 76.0),
        (true, 335.2, 286.0, 71.0),
        (false, 335.2, 274.0, 40.0),
        (false, 335.2, 275.0, 76.0),
        (true, 335.2, 269.0, 40.0),
        (true, 335.2, 270.0, 71.0),
        (false, 479.2, 640.0, 76.0),
        (false, 480.0, 640.0, 76.0),
        (false, 960.0, 285.0, 40.0),
        (false, 960.0, 286.0, 40.0),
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
        let compact = width < 480.0 || height < 286.0;
        let expected = if compact { 34.0 } else { 44.0 };
        if compact {
            assert!(
                boxes
                    .iter()
                    .all(|&(_, _, w, h)| (w - 34.).abs() <= PIXEL && (h - 34.).abs() <= PIXEL),
                "compact hit target: {context}"
            );
        }
        for pair in boxes[..4].windows(2) {
            // The hit target is centered in each slot.
            let spacing = pair[1].1 + pair[1].3 / 2.0 - pair[0].1 - pair[0].3 / 2.0;
            assert!(
                (spacing - expected).abs() <= PIXEL + 0.001,
                "activity slot spacing drift: {context}"
            );
        }
    }
}

fn resize_batches(core: &mut Core<ApproxTextEngine>) -> Vec<MountItem> {
    let mut items = Vec::new();
    for _ in 0..8 {
        core.run_component_tasks();
        if let Some(batch) = core.commit() {
            items.extend(batch.items);
        }
    }
    items
}

fn probe_header_node(items: &[MountItem], bookshelf: bool) -> NodeId {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.focus_stop(true)
                    && props.accessibility.label.as_deref().is_some_and(|label| {
                        if bookshelf {
                            label == "打开的文件"
                        } else {
                            label.starts_with("short-activity.md（")
                        }
                    }) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("focusable original header control")
}

#[test]
fn mounted_second_header_keeps_controls_and_scroll_at_the_rail_breakpoint() {
    use nsh_core::{
        Op,
        element::{RustCall, RustOp, ToJs},
    };

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _runtime = runtime.enter();

    let mut retired_profiles = Vec::new();
    for bookshelf in [false, true] {
        let width = 335.2;
        let environment = |height| nsh_core::element::Environment {
            os: Os::Windows,
            window: Size::new(px(width), px(height)),
            pixel_ratio: 1.25,
            ..Default::default()
        };
        let first = environment(285.0);
        BOOKSHELF.set(bookshelf);
        RESIZE.set(true);
        let mut core = Core::new(ApproxTextEngine, first.window);
        core.set_environment(first);
        core.set_task_runtime(runtime.handle().clone());
        core.mount_root(&nsh_core::element::Root::new::<ActivityWorkbench>(|| ()));
        let items = resize_batches(&mut core);
        RESIZE.set(false);
        let header = probe_header_node(&items, bookshelf);

        let strip = if bookshelf {
            None
        } else {
            let strip_ref = STRIP.take().expect("the original scroll ElementRef");
            let node = Rc::new(Cell::new(None));
            let slot = node.clone();
            core.apply(Op::Rust(RustOp {
                call: 1,
                run: RustCall::Op(Box::new(move |_| {
                    slot.set(strip_ref.node());
                    Ok(Box::new(()) as Box<dyn ToJs>)
                })),
            }))
            .unwrap();
            Some(node.get().expect("the original native scroll node"))
        };
        let offset = |core: &Core<ApproxTextEngine>, strip| {
            core.measure(header).unwrap().page.x.0 - core.measure(strip).unwrap().page.x.0
        };
        let initial_offset = strip.map(|id| {
            let start = offset(&core, id);
            core.set_scroll_offset(id, point(px(24.0), px(0.0)), 0);
            resize_batches(&mut core);
            let scrolled = offset(&core, id);
            assert!(
                (start - scrolled - 24.0).abs() <= PIXEL,
                "scroll probe reached the tab content"
            );
            scrolled
        });
        let original = core.measure(header).expect("mounted control").page;
        // 40 title + 26 status + five 34 DIP slots + 3 padding + second row.
        let threshold = if bookshelf { 270.0 } else { 275.0 };
        for height in [286.0, threshold, threshold - 1., 240.0, threshold, 285.0] {
            let env = environment(height);
            core.set_viewport(env.window);
            core.set_environment(env);
            let changes = resize_batches(&mut core);
            let retired = changes.iter().any(|item| match item {
                MountItem::Remove { id } | MountItem::Delete { id } => {
                    *id == header || Some(*id) == strip
                }
                _ => false,
            });
            let current = core.measure(header);
            eprintln!(
                "bookshelf={bookshelf} height={height} header={header:?} strip={strip:?} retired={retired} current={current:?}"
            );
            if retired || current.is_none() {
                retired_profiles.push((bookshelf, height));
                break;
            }
            let shift = if height >= threshold || bookshelf {
                0.0
            } else {
                44.0
            };
            assert!(
                (current.unwrap().page.x.0 - original.x.0 - shift).abs() <= PIXEL,
                "the same header control should follow its layout area"
            );
            if let Some(strip) = strip {
                assert!(
                    (offset(&core, strip) - initial_offset.unwrap()).abs() <= PIXEL,
                    "the same native scroll node should keep the horizontal offset"
                );
            }
        }
    }
    assert!(
        retired_profiles.is_empty(),
        "resizing across the activity rail breakpoint retired the header control or scroll view: {retired_profiles:?}"
    );
}
